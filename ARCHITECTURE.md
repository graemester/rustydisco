# Architecture

## Components

```
rustydisco        Axum binary. WebSocket server, HTTP API, audio streaming, static frontend.
music source      Provides track metadata (artist, title, album, duration, cover art) and audio files.
reverse proxy     TLS termination, WebSocket upgrade forwarding. Apache or nginx.
```

## Music source options

### A. Navidrome (current)

`src/navidrome.rs` calls the Subsonic API (`search3.view`, `getPlaylists.view`, `getSong.view`, `stream.view`, `getCoverArt.view`). rustydisco proxies the audio stream to clients so Navidrome credentials stay server-side.

Env vars: `NAVIDROME_URL`, `NAVIDROME_USER`, `NAVIDROME_PASSWORD`.

### B. Local filesystem

Replace `src/navidrome.rs` with a module that:

1. On startup, walks a directory tree (`MUSIC_DIR` env var)
2. Reads ID3v2 / Vorbis / FLAC tags (crate: `lofty`)
3. Builds an in-memory index: `Vec<TrackMeta>` behind `RwLock`
4. Serves audio via `ServeFile` or `tokio::fs` streaming
5. Serves cover art from embedded tag images or `cover.jpg` / `folder.jpg` in album directories
6. Search: substring match against artist/title/album in the index

No Navidrome dependency. No proxy. The stream endpoint returns the file directly.

The rest of the system (`state.rs`, `ws.rs`, frontend) is unchanged — it only knows about `QueueTrack` structs and URL paths.

### C. Navidrome as metadata, filesystem for streaming

Use Navidrome for search and playlist management. Serve audio files directly from the filesystem instead of proxying `stream.view`. Requires knowing Navidrome's music library path.

## Topology options

### 1. rustydisco on icculus, Apache on oh (current)

```
client → oh:443 (Apache, TLS) → 10.66.0.20:3080 (WireGuard) → rustydisco (icculus)
                                                                  ↓
                                                              Navidrome (localhost:4533)
                                                                  ↓
                                                              music files (local disk)
```

Audio path: disk → Navidrome → rustydisco → WireGuard → Apache → client.

### 2. rustydisco on oh, music via NFS

```
client → oh:443 (rustydisco, TLS directly or behind reverse proxy)
           ↓
       music files (NFS mount from icculus over WireGuard)
```

NFS export on icculus:

```
/etc/exports:
/path/to/music  10.66.0.20(ro,sync,no_subtree_check)
```

Mount on oh:

```
/etc/fstab:
10.66.0.20:/path/to/music  /mnt/music  nfs  ro,hard,intr,nfsvers=4,_netdev  0 0
```

Audio path: disk (icculus) → NFS (WireGuard) → rustydisco (oh) → client.

One fewer proxy hop. TLS termination and application are on the same host. Apache is optional — rustydisco can bind :443 directly with `axum-server` + `rustls` if no other sites share the port, or stay behind Apache as a vhost.

Music source: option B (local filesystem, reading from the NFS mount) or option C (Navidrome on icculus accessed at `http://10.66.0.20:4533`, files served from NFS).

### 3. rustydisco on oh, Navidrome on oh

Both on the VPS. Music files either local to oh or NFS-mounted. All traffic is local. Simplest topology. Requires storage on the VPS or an NFS mount.

## Decision matrix

| Concern | Topology 1 (icculus) | Topology 2 (oh + NFS) | Topology 3 (oh + local) |
|---|---|---|---|
| Audio latency | WG + Apache proxy | NFS + direct | Direct |
| Music files live on | icculus | icculus (NFS) | oh |
| Navidrome required | Yes | No (option B) | Optional |
| VPS disk usage | None | None (NFS) | Full library |
| Failure if WG drops | Total | Audio stalls | None |
| Complexity | 2 proxies | NFS mount | Simplest |
| icculus can be off | No | No (NFS) | Yes |

## Module boundaries

```
src/
  main.rs         Router. No music-source knowledge.
  state.rs        Room/queue/playback types. No music-source knowledge.
  ws.rs           Room logic. Calls music source to resolve track IDs → QueueTrack.
  api.rs          HTTP routes. Calls music source for search/playlists/stream/cover.
  navidrome.rs    Music source A. Subsonic API client.
                  ↕ swap with:
  library.rs      Music source B. Filesystem scanner + tag reader + file server.
```

`ws.rs` and `api.rs` call the music source through methods on `AppState`. Swapping the source means implementing the same method signatures on `AppState` from a different module.

Methods the music source must provide:

```rust
async fn search_tracks(&self, client: &Client, query: &str) -> Result<Vec<SearchResult>>
async fn get_playlists(&self, client: &Client) -> Result<Vec<PlaylistResult>>
async fn get_playlist_songs(&self, client: &Client, id: &str) -> Result<Vec<SearchResult>>
async fn get_song(&self, client: &Client, id: &str) -> Result<Option<SearchResult>>
fn song_to_queue_track(&self, song: SearchResult, added_by: &str) -> QueueTrack
```

Plus two HTTP handlers: stream audio, serve cover art. These can be Axum handlers or methods that return response bodies.

## NFS considerations

- `ro` mount. rustydisco never writes to the music library.
- `hard,intr` so NFS hangs block but can be interrupted, rather than returning errors to clients mid-stream.
- `_netdev` ensures mount waits for network (WireGuard) before attempting.
- If WireGuard drops, NFS hangs. Audio playback stalls for connected clients. Reconnection is automatic when WG recovers.
- NFSv4 over WireGuard. Already encrypted at the tunnel layer. No Kerberos needed.
- Inotify does not work over NFS. If library changes need to be detected, use periodic rescan or a webhook/signal from icculus.

## TLS options on oh

### A. Behind Apache (current pattern)

Apache on :443, rustydisco on :3080. Vhost in `deploy/disco.higrae.me.conf`. Requires `ProxyTimeout 86400` for WebSocket.

### B. Direct TLS

Add `axum-server` and `rustls-pemfile` to Cargo.toml. rustydisco binds :443 directly. Reads cert/key from LE paths. No Apache needed for this vhost. Requires `cap_net_bind_service` on the binary or running behind a port redirect.

### C. Behind nginx

Same pattern as Apache. `proxy_read_timeout 86400s` for WebSocket. `proxy_set_header Upgrade $http_upgrade` and `proxy_set_header Connection "upgrade"`.

## State persistence (future)

Room state is in-memory. Options if persistence is needed:

- SQLite (single file, `rusqlite`). Store queue, chat history, room config.
- Serde JSON file. Dump state on shutdown, reload on startup.
- None. Current design. Rooms are ephemeral.
