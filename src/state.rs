use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock};

pub type SharedState = Arc<AppState>;

pub struct AppState {
    pub rooms: RwLock<HashMap<String, RoomState>>,
    pub navidrome_url: String,
    pub navidrome_user: String,
    pub navidrome_password: String,
    pub admin_password: Option<String>,
    pub disco_open: AtomicBool,
    pub contact_email: RwLock<String>,
    pub ntfy_url: String,
    pub ntfy_topic: Option<String>,
    pub last_knock: AtomicU64,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            rooms: RwLock::new(HashMap::new()),
            navidrome_url: std::env::var("NAVIDROME_URL")
                .unwrap_or_else(|_| "http://localhost:4533".into()),
            navidrome_user: std::env::var("NAVIDROME_USER").unwrap_or_else(|_| "admin".into()),
            navidrome_password: std::env::var("NAVIDROME_PASSWORD")
                .unwrap_or_else(|_| "admin".into()),
            admin_password: std::env::var("RUSTYDISCO_ADMIN_PASSWORD").ok(),
            disco_open: AtomicBool::new(false),
            contact_email: RwLock::new(
                std::env::var("RUSTYDISCO_CONTACT_EMAIL")
                    .unwrap_or_else(|_| "ten9_eminent@icloud.com".into()),
            ),
            ntfy_url: std::env::var("RUSTYDISCO_NTFY_URL")
                .unwrap_or_else(|_| "https://ntfy.sh".into()),
            ntfy_topic: std::env::var("RUSTYDISCO_NTFY_TOPIC").ok(),
            last_knock: AtomicU64::new(0),
        }
    }

    pub fn is_open(&self) -> bool {
        self.disco_open.load(Ordering::Relaxed)
    }

    pub fn set_open(&self, open: bool) {
        self.disco_open.store(open, Ordering::Relaxed);
    }
}

pub struct RoomState {
    pub id: String,
    pub name: String,
    pub host_name: String,
    pub users: HashMap<String, User>,
    pub queue: Vec<QueueTrack>,
    pub playback: PlaybackState,
    pub messages: Vec<ChatMessage>,
    pub tx: broadcast::Sender<ServerEvent>,
    pub add_log: Vec<AddLogEntry>,
}

pub struct AddLogEntry {
    pub user_id: String,
    pub timestamp: u64,
}

impl RoomState {
    pub fn new(id: String) -> Self {
        let (tx, _) = broadcast::channel(256);
        Self {
            name: id.clone(),
            id,
            host_name: String::new(),
            users: HashMap::new(),
            queue: Vec::new(),
            playback: PlaybackState::default(),
            messages: Vec::new(),
            tx,
            add_log: Vec::new(),
        }
    }

    pub fn presence_list(&self) -> Vec<String> {
        self.users.values().map(|u| u.name.clone()).collect()
    }

    pub fn check_quota(&self, user_id: &str) -> QuotaStatus {
        let now = now_ms();
        let five_min = 5 * 60 * 1000;
        let one_hour = 60 * 60 * 1000;
        let max_5m: usize = 10;
        let max_1h: usize = 40;

        let count_5m = self
            .add_log
            .iter()
            .filter(|e| e.user_id == user_id && now - e.timestamp < five_min)
            .count();
        let count_1h = self
            .add_log
            .iter()
            .filter(|e| e.user_id == user_id && now - e.timestamp < one_hour)
            .count();

        let remaining_5m = max_5m.saturating_sub(count_5m);
        let remaining_1h = max_1h.saturating_sub(count_1h);

        let next_available_ms = if remaining_5m == 0 {
            self.add_log
                .iter()
                .filter(|e| e.user_id == user_id && now - e.timestamp < five_min)
                .map(|e| e.timestamp + five_min - now)
                .min()
                .unwrap_or(0)
        } else {
            0
        };

        QuotaStatus {
            added_count: 0,
            requested_count: 0,
            remaining_5m,
            remaining_1h,
            next_available_ms,
        }
    }
}

#[derive(Clone)]
pub struct User {
    pub id: String,
    pub name: String,
    pub is_admin: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_art: Option<String>,
    pub duration: f64,
    pub added_by: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackState {
    pub track_id: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub cover_art: Option<String>,
    pub duration: f64,
    pub started_at: Option<u64>,
    pub paused_at: Option<u64>,
    pub paused: bool,
    pub server_now: u64,
}

impl PlaybackState {
    pub fn with_server_now(&self) -> Self {
        let mut p = self.clone();
        p.server_now = now_ms();
        p
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub name: String,
    pub text: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaStatus {
    pub added_count: usize,
    pub requested_count: usize,
    pub remaining_5m: usize,
    pub remaining_1h: usize,
    pub next_available_ms: u64,
}

// --- Protocol ---

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerEvent {
    #[serde(rename_all = "camelCase")]
    RoomState {
        name: String,
        host_name: String,
        playback: PlaybackState,
        queue: Vec<QueueTrack>,
        messages: Vec<ChatMessage>,
        users: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    PlaybackUpdate {
        #[serde(flatten)]
        playback: PlaybackState,
    },
    #[serde(rename_all = "camelCase")]
    QueueUpdate {
        queue: Vec<QueueTrack>,
    },
    #[serde(rename_all = "camelCase")]
    ChatNew {
        #[serde(flatten)]
        message: ChatMessage,
    },
    #[serde(rename_all = "camelCase")]
    PresenceUpdate {
        users: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    QuotaStatus {
        #[serde(flatten)]
        status: QuotaStatus,
    },
    ReactHeart,
    AuthFail,
    DiscoEnded,
    DiscoClosed,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ClientEvent {
    #[serde(rename_all = "camelCase")]
    RoomJoin {
        room_id: String,
        user_name: String,
        admin_password: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    PlaybackPause { room_id: String },
    #[serde(rename_all = "camelCase")]
    PlaybackResume { room_id: String },
    #[serde(rename_all = "camelCase")]
    PlaybackSkip { room_id: String },
    #[serde(rename_all = "camelCase")]
    PlaybackTrackEnded {
        room_id: String,
        track_id: String,
    },
    #[serde(rename_all = "camelCase")]
    QueueAdd {
        room_id: String,
        track_id: String,
    },
    #[serde(rename_all = "camelCase")]
    QueueAddPlaylist {
        room_id: String,
        playlist_id: String,
    },
    #[serde(rename_all = "camelCase")]
    QueueRemove {
        room_id: String,
        track_id: String,
    },
    #[serde(rename_all = "camelCase")]
    ChatSend {
        room_id: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    ReactHeart { room_id: String },
    #[serde(rename_all = "camelCase")]
    UserRename {
        room_id: String,
        new_name: String,
        password: Option<String>,
    },
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
