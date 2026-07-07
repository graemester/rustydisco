# CLAUDE.md

## Project

rustydisco — shared listening room. Single Rust binary (Axum + Tokio) serving a vanilla JS SPA frontend. No frontend build step.

## Target topology

rustydisco runs on **oh** (VPS, 64.20.56.227, Debian 12). Music library lives on **icculus** (192.168.12.20, Ubuntu 24.04), exposed to oh via NFSv4 over WireGuard (10.66.0.0/24). rustydisco reads audio files and metadata directly from the NFS mount at `MUSIC_DIR`.

```
client → oh:443 (Apache or direct TLS) → rustydisco (oh, :3080)
                                            ↓
                                        /mnt/music (NFS ro mount)
                                            ↓
                                        icculus:/path/to/music (WireGuard)
```

Domain: `disco.higrae.me`. TLS: per-subdomain Let's Encrypt cert (HTTP-01).

## Current state

`src/navidrome.rs` implements music source via Subsonic API. This is being replaced with `src/library.rs` — a filesystem scanner that reads tags (crate: `lofty`), builds an in-memory index, and serves files directly. See `ARCHITECTURE.md` for the music source interface contract and swap details.

## Layout

```
src/
  main.rs         Axum router, WebSocket upgrade at /ws, API routes, ServeDir SPA fallback
  state.rs        AppState, RoomState, protocol types (ClientEvent/ServerEvent enums), quota logic
  ws.rs           WebSocket handler — room lifecycle, playback, queue, chat, hearts, rename
  api.rs          HTTP routes — auth, search, playlists, stream, cover, disco control, knock
  navidrome.rs    Music source: Subsonic API client (being replaced)
  library.rs      Music source: filesystem scanner + tag reader (planned replacement)
static/
  index.html      Entire frontend — SPA router, all components, inline CSS
deploy/
  rustydisco.service   systemd unit for oh
  disco.higrae.me.conf Apache reverse proxy vhost (if using Apache for TLS)
```

## Dependencies

axum 0.7 (ws), tokio, serde/serde_json, reqwest (rustls-tls, for ntfy only after Navidrome swap), tower-http (fs, cors), uuid, rand, urlencoding. Add `lofty` when implementing library.rs.

## Build / Run

```sh
cargo build --release
cp .env.example .env
./target/release/rustydisco
```

## Environment variables

| Variable | Default | Description |
|---|---|---|
| `MUSIC_DIR` | — | Path to music library (NFS mount point on oh) |
| `NAVIDROME_URL` | `http://localhost:4533` | Subsonic API base URL (current, pre-swap) |
| `NAVIDROME_USER` | `admin` | Subsonic API username (current, pre-swap) |
| `NAVIDROME_PASSWORD` | — | Subsonic API password (current, pre-swap) |
| `RUSTYDISCO_ADMIN_PASSWORD` | — | Required to open/close the disco |
| `RUSTYDISCO_CONTACT_EMAIL` | `ten9_eminent@icloud.com` | Shown on closed page; updatable at runtime |
| `RUSTYDISCO_NTFY_URL` | `https://ntfy.sh` | ntfy server base URL |
| `RUSTYDISCO_NTFY_TOPIC` | — | Enables knock button on closed page |
| `PORT` | `3080` | Listen port |
| `STATIC_DIR` | `./static` | Path to static frontend files |

`NAVIDROME_*` vars are removed once `library.rs` replaces `navidrome.rs`. `MUSIC_DIR` becomes required at that point.

## Disco open/close

Service runs continuously. Disco defaults to **closed** on startup.

- `GET /api/disco/status` → `{ open, emailCodes, knockAvailable }`
- `POST /api/disco/open` → `{ password }`
- `POST /api/disco/close` → `{ password }`, broadcasts `discoEnded`, clears rooms
- `POST /api/disco/contact` → `{ password, email }`, runtime email update
- `POST /api/disco/knock` → POSTs to ntfy, 5-minute global cooldown

State: `AtomicBool` on `AppState`. WebSocket `roomJoin` refuses if closed.

## WebSocket protocol

Native `WebSocket` at `/ws`. JSON messages with `type` field.

Client → server: `roomJoin`, `playbackPause`, `playbackResume`, `playbackSkip`, `playbackTrackEnded`, `queueAdd`, `queueAddPlaylist`, `queueRemove`, `chatSend`, `reactHeart`, `userRename`.

Server → client: `roomState`, `playbackUpdate`, `queueUpdate`, `chatNew`, `presenceUpdate`, `reactHeart`, `quotaStatus`, `authFail`, `discoEnded`, `discoClosed`.

Serde-tagged enums in `state.rs`.

## Playback sync

Server tracks `startedAt` (ms timestamp). Clients compute `clockOffset = serverNow - Date.now()`. Position: `(Date.now() + clockOffset - startedAt) / 1000`. Drift correction every 3s; seeks if > 0.6s off.

## Room state

In-memory. `HashMap<String, RoomState>` behind `RwLock`. `broadcast::Sender` per room. Created on first join, deleted when empty. No persistence.

## Frontend

Single `index.html`. Client-side routing via `history.pushState`. Axum `ServeDir` falls back to `index.html`. No framework. localStorage keys prefixed `rustydisco:`. Bunny Fonts (Geist + Geist Mono). Zinc palette, cyan-600 accents.

## Rate limiting

Per-user queue add quota in `RoomState.add_log`. 10 / 5 min, 40 / hour.

## Editing notes

- `ServerEvent` uses `#[serde(tag = "type")]`. New event = new variant + frontend `handleServerEvent` case.
- Audio stream: `Body::from_stream` (Navidrome proxy) or `ServeFile` (filesystem).
- Frontend `emit()` auto-injects `roomId` from current route.
- `#[serde(rename_all = "camelCase")]` maps snake_case → camelCase.
- Music source swap: implement same methods on `AppState` from `library.rs` instead of `navidrome.rs`. See `ARCHITECTURE.md` for method signatures.
