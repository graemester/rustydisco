use crate::state::{now_ms, ServerEvent, SharedState};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Json},
};
use reqwest::Client;
use serde::Deserialize;

// --- Auth ---

#[derive(Deserialize)]
pub struct AuthRequest {
    pub name: String,
    pub password: Option<String>,
}

pub async fn auth_handler(
    State(state): State<SharedState>,
    Json(body): Json<AuthRequest>,
) -> impl IntoResponse {
    if body.name.trim().is_empty() || body.name.len() > 32 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "invalid name"})),
        )
            .into_response();
    }

    if let Some(ref required) = state.admin_password {
        match &body.password {
            Some(pw) if pw == required => {
                Json(serde_json::json!({"admin": true})).into_response()
            }
            Some(_) => (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({"wrongPassword": true})),
            )
                .into_response(),
            None => Json(serde_json::json!({"admin": false})).into_response(),
        }
    } else {
        Json(serde_json::json!({"admin": true})).into_response()
    }
}

// --- Navidrome proxy ---

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: String,
}

pub async fn search_handler(
    State(state): State<SharedState>,
    Query(params): Query<SearchQuery>,
) -> impl IntoResponse {
    let client = Client::new();
    match state.search_tracks(&client, &params.q).await {
        Ok(results) => Json(serde_json::to_value(results).unwrap()).into_response(),
        Err(e) => {
            tracing::error!("navidrome search error: {}", e);
            (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({"error": "search failed"})),
            )
                .into_response()
        }
    }
}

pub async fn playlists_handler(State(state): State<SharedState>) -> impl IntoResponse {
    let client = Client::new();
    match state.get_playlists(&client).await {
        Ok(results) => Json(serde_json::to_value(results).unwrap()).into_response(),
        Err(e) => {
            tracing::error!("navidrome playlists error: {}", e);
            (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({"error": "playlists failed"})),
            )
                .into_response()
        }
    }
}

pub async fn stream_handler(
    State(state): State<SharedState>,
    Path(track_id): Path<String>,
) -> impl IntoResponse {
    let url = state.stream_url(&track_id);
    let client = Client::new();

    match client.get(&url).send().await {
        Ok(resp) => {
            let status = resp.status();
            let content_type = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("audio/mpeg")
                .to_string();
            let content_length = resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.to_string());

            let stream = resp.bytes_stream();
            let body = Body::from_stream(stream);

            let mut builder = axum::http::Response::builder()
                .status(status.as_u16())
                .header(header::CONTENT_TYPE, content_type)
                .header(header::CACHE_CONTROL, "public, max-age=86400");

            if let Some(cl) = content_length {
                builder = builder.header(header::CONTENT_LENGTH, cl);
            }

            builder.body(body).unwrap().into_response()
        }
        Err(e) => {
            tracing::error!("stream proxy error: {}", e);
            StatusCode::BAD_GATEWAY.into_response()
        }
    }
}

pub async fn cover_handler(
    State(state): State<SharedState>,
    Path(cover_id): Path<String>,
) -> impl IntoResponse {
    let url = state.cover_art_url(&cover_id);
    let client = Client::new();

    match client.get(&url).send().await {
        Ok(resp) => {
            let content_type = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("image/jpeg")
                .to_string();

            let bytes = resp.bytes().await.unwrap_or_default();

            axum::http::Response::builder()
                .header(header::CONTENT_TYPE, content_type)
                .header(header::CACHE_CONTROL, "public, max-age=604800")
                .body(Body::from(bytes))
                .unwrap()
                .into_response()
        }
        Err(e) => {
            tracing::error!("cover proxy error: {}", e);
            StatusCode::BAD_GATEWAY.into_response()
        }
    }
}

// --- Disco control ---

fn check_admin(state: &crate::state::AppState, password: &Option<String>) -> bool {
    match &state.admin_password {
        Some(required) => password.as_deref() == Some(required.as_str()),
        None => true,
    }
}

pub async fn disco_status_handler(State(state): State<SharedState>) -> impl IntoResponse {
    let email = state.contact_email.read().await;
    let codes: Vec<u16> = email.encode_utf16().collect();
    Json(serde_json::json!({
        "open": state.is_open(),
        "emailCodes": codes,
        "knockAvailable": state.ntfy_topic.is_some(),
    }))
}

#[derive(Deserialize)]
pub struct DiscoControlRequest {
    pub password: Option<String>,
}

pub async fn disco_open_handler(
    State(state): State<SharedState>,
    Json(body): Json<DiscoControlRequest>,
) -> impl IntoResponse {
    if !check_admin(&state, &body.password) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({"error": "unauthorized"})),
        )
            .into_response();
    }
    state.set_open(true);
    tracing::info!("disco opened");
    Json(serde_json::json!({"open": true})).into_response()
}

pub async fn disco_close_handler(
    State(state): State<SharedState>,
    Json(body): Json<DiscoControlRequest>,
) -> impl IntoResponse {
    if !check_admin(&state, &body.password) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({"error": "unauthorized"})),
        )
            .into_response();
    }
    state.set_open(false);

    let mut rooms = state.rooms.write().await;
    for (_, room) in rooms.iter() {
        let _ = room.tx.send(ServerEvent::DiscoEnded);
    }
    rooms.clear();
    drop(rooms);

    tracing::info!("disco closed");
    Json(serde_json::json!({"open": false})).into_response()
}

#[derive(Deserialize)]
pub struct ContactUpdateRequest {
    pub password: Option<String>,
    pub email: String,
}

pub async fn disco_contact_handler(
    State(state): State<SharedState>,
    Json(body): Json<ContactUpdateRequest>,
) -> impl IntoResponse {
    if !check_admin(&state, &body.password) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({"error": "unauthorized"})),
        )
            .into_response();
    }
    let email = body.email.chars().take(200).collect::<String>();
    *state.contact_email.write().await = email;
    tracing::info!("contact email updated");
    Json(serde_json::json!({"ok": true})).into_response()
}

// --- Knock (ntfy) ---

const KNOCK_COOLDOWN_MS: u64 = 300_000; // 5 minutes

pub async fn disco_knock_handler(State(state): State<SharedState>) -> impl IntoResponse {
    let topic = match &state.ntfy_topic {
        Some(t) => t.clone(),
        None => {
            return Json(serde_json::json!({"error": "not configured"})).into_response()
        }
    };

    let now = now_ms();
    let last = state
        .last_knock
        .load(std::sync::atomic::Ordering::Relaxed);
    if now - last < KNOCK_COOLDOWN_MS {
        let wait = (KNOCK_COOLDOWN_MS - (now - last)) / 1000;
        return Json(serde_json::json!({"throttled": true, "waitSeconds": wait}))
            .into_response();
    }
    state
        .last_knock
        .store(now, std::sync::atomic::Ordering::Relaxed);

    let url = format!("{}/{}", state.ntfy_url.trim_end_matches('/'), topic);
    let client = Client::new();
    let res = client
        .post(&url)
        .header("Title", "rustydisco")
        .header("Tags", "musical_note")
        .body("Someone wants to disco!")
        .send()
        .await;

    match res {
        Ok(_) => {
            tracing::info!("knock sent to ntfy");
            Json(serde_json::json!({"sent": true})).into_response()
        }
        Err(e) => {
            tracing::error!("ntfy error: {}", e);
            Json(serde_json::json!({"error": "notification failed"})).into_response()
        }
    }
}
