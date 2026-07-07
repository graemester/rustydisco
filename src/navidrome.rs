use crate::state::{AppState, QueueTrack};
use reqwest::Client;
use serde::Deserialize;

const API_VERSION: &str = "1.16.1";
const CLIENT_NAME: &str = "rustydisco";

impl AppState {
    fn subsonic_params(&self) -> Vec<(&str, String)> {
        vec![
            ("u", self.navidrome_user.clone()),
            ("p", self.navidrome_password.clone()),
            ("v", API_VERSION.into()),
            ("c", CLIENT_NAME.into()),
            ("f", "json".into()),
        ]
    }

    pub fn stream_url(&self, track_id: &str) -> String {
        let params: Vec<String> = self
            .subsonic_params()
            .into_iter()
            .map(|(k, v)| format!("{}={}", k, urlencoding::encode(&v)))
            .collect();
        format!(
            "{}/rest/stream.view?id={}&{}",
            self.navidrome_url,
            urlencoding::encode(track_id),
            params.join("&")
        )
    }

    pub fn cover_art_url(&self, cover_id: &str) -> String {
        let params: Vec<String> = self
            .subsonic_params()
            .into_iter()
            .map(|(k, v)| format!("{}={}", k, urlencoding::encode(&v)))
            .collect();
        format!(
            "{}/rest/getCoverArt.view?id={}&size=512&{}",
            self.navidrome_url,
            urlencoding::encode(cover_id),
            params.join("&")
        )
    }

    pub async fn search_tracks(
        &self,
        client: &Client,
        query: &str,
    ) -> Result<Vec<SearchResult>, reqwest::Error> {
        let mut params = self.subsonic_params();
        params.push(("query", query.into()));
        params.push(("songCount", "30".into()));
        params.push(("albumCount", "0".into()));
        params.push(("artistCount", "0".into()));

        let resp = client
            .get(format!("{}/rest/search3.view", self.navidrome_url))
            .query(&params)
            .send()
            .await?
            .json::<SubsonicResponse>()
            .await?;

        let songs = resp
            .subsonic_response
            .search_result3
            .map(|r| r.song.unwrap_or_default())
            .unwrap_or_default();

        Ok(songs
            .into_iter()
            .map(|s| SearchResult {
                id: s.id,
                title: s.title,
                artist: s.artist.unwrap_or_default(),
                album: s.album.unwrap_or_default(),
                cover_art: s.cover_art.map(|c| format!("/api/cover/{}", c)),
                duration: s.duration.unwrap_or(0) as f64,
            })
            .collect())
    }

    pub async fn get_playlists(
        &self,
        client: &Client,
    ) -> Result<Vec<PlaylistResult>, reqwest::Error> {
        let params = self.subsonic_params();

        let resp = client
            .get(format!("{}/rest/getPlaylists.view", self.navidrome_url))
            .query(&params)
            .send()
            .await?
            .json::<SubsonicResponse>()
            .await?;

        let playlists = resp
            .subsonic_response
            .playlists
            .map(|p| p.playlist.unwrap_or_default())
            .unwrap_or_default();

        Ok(playlists
            .into_iter()
            .map(|p| PlaylistResult {
                id: p.id,
                name: p.name,
                song_count: p.song_count.unwrap_or(0),
                duration: p.duration.unwrap_or(0) as f64,
                cover_art: p.cover_art.map(|c| format!("/api/cover/{}", c)),
                owner: p.owner,
            })
            .collect())
    }

    pub async fn get_playlist_songs(
        &self,
        client: &Client,
        playlist_id: &str,
    ) -> Result<Vec<SearchResult>, reqwest::Error> {
        let mut params = self.subsonic_params();
        params.push(("id", playlist_id.into()));

        let resp = client
            .get(format!("{}/rest/getPlaylist.view", self.navidrome_url))
            .query(&params)
            .send()
            .await?
            .json::<SubsonicResponse>()
            .await?;

        let songs = resp
            .subsonic_response
            .playlist
            .and_then(|p| p.entry)
            .unwrap_or_default();

        Ok(songs
            .into_iter()
            .map(|s| SearchResult {
                id: s.id,
                title: s.title,
                artist: s.artist.unwrap_or_default(),
                album: s.album.unwrap_or_default(),
                cover_art: s.cover_art.map(|c| format!("/api/cover/{}", c)),
                duration: s.duration.unwrap_or(0) as f64,
            })
            .collect())
    }

    pub async fn get_song(
        &self,
        client: &Client,
        song_id: &str,
    ) -> Result<Option<SearchResult>, reqwest::Error> {
        let mut params = self.subsonic_params();
        params.push(("id", song_id.into()));

        let resp = client
            .get(format!("{}/rest/getSong.view", self.navidrome_url))
            .query(&params)
            .send()
            .await?
            .json::<SubsonicResponse>()
            .await?;

        Ok(resp.subsonic_response.song.map(|s| SearchResult {
            id: s.id,
            title: s.title,
            artist: s.artist.unwrap_or_default(),
            album: s.album.unwrap_or_default(),
            cover_art: s.cover_art.map(|c| format!("/api/cover/{}", c)),
            duration: s.duration.unwrap_or(0) as f64,
        }))
    }

    pub fn song_to_queue_track(&self, song: SearchResult, added_by: &str) -> QueueTrack {
        QueueTrack {
            id: song.id,
            title: song.title,
            artist: song.artist,
            album: song.album,
            cover_art: song.cover_art,
            duration: song.duration,
            added_by: added_by.into(),
        }
    }
}

// --- Subsonic API response types ---

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct SubsonicResponse {
    subsonic_response: SubsonicInner,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubsonicInner {
    #[allow(dead_code)]
    status: Option<String>,
    search_result3: Option<SearchResult3>,
    playlists: Option<PlaylistsWrapper>,
    playlist: Option<PlaylistDetail>,
    song: Option<SubsonicSong>,
}

#[derive(Deserialize)]
struct SearchResult3 {
    song: Option<Vec<SubsonicSong>>,
}

#[derive(Deserialize)]
struct PlaylistsWrapper {
    playlist: Option<Vec<SubsonicPlaylist>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistDetail {
    entry: Option<Vec<SubsonicSong>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubsonicSong {
    id: String,
    title: String,
    artist: Option<String>,
    album: Option<String>,
    cover_art: Option<String>,
    duration: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubsonicPlaylist {
    id: String,
    name: String,
    song_count: Option<usize>,
    duration: Option<u64>,
    cover_art: Option<String>,
    owner: Option<String>,
    #[allow(dead_code)]
    public: Option<bool>,
}

// --- Public result types ---

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_art: Option<String>,
    pub duration: f64,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistResult {
    pub id: String,
    pub name: String,
    pub song_count: usize,
    pub duration: f64,
    pub cover_art: Option<String>,
    pub owner: Option<String>,
}
