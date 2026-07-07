mod api;
mod navidrome;
mod state;
mod ws;

use axum::{
    extract::{State, WebSocketUpgrade},
    response::IntoResponse,
    routing::{get, post},
    Router,
};
use state::{AppState, SharedState};
use std::sync::Arc;
use tower_http::services::{ServeDir, ServeFile};
use tracing::info;

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<SharedState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| ws::handle_socket(socket, state))
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();

    let state: SharedState = Arc::new(AppState::new());
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3080);

    let api_routes = Router::new()
        .route("/api/auth", post(api::auth_handler))
        .route("/api/search", get(api::search_handler))
        .route("/api/playlists", get(api::playlists_handler))
        .route("/api/stream/{track_id}", get(api::stream_handler))
        .route("/api/cover/{cover_id}", get(api::cover_handler))
        .route("/api/disco/status", get(api::disco_status_handler))
        .route("/api/disco/open", post(api::disco_open_handler))
        .route("/api/disco/close", post(api::disco_close_handler))
        .route("/api/disco/contact", post(api::disco_contact_handler))
        .route("/api/disco/knock", post(api::disco_knock_handler))
        .route("/ws", get(ws_upgrade));

    let static_dir = std::env::var("STATIC_DIR").unwrap_or_else(|_| "static".into());
    let spa = ServeDir::new(&static_dir)
        .not_found_service(ServeFile::new(format!("{}/index.html", static_dir)));

    let app = api_routes.with_state(state).fallback_service(spa);

    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{}", port))
        .await
        .expect("failed to bind");

    info!("rustydisco listening on 0.0.0.0:{}", port);
    axum::serve(listener, app).await.unwrap();
}
