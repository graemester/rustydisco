use crate::state::*;
use axum::extract::ws::{Message, WebSocket};
use futures::{SinkExt, StreamExt};
use reqwest::Client;
use tracing::{info, warn};

pub async fn handle_socket(socket: WebSocket, state: SharedState) {
    let (mut sender, mut receiver) = socket.split();
    let user_id = uuid::Uuid::new_v4().to_string();
    let http = Client::new();

    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(64);

    let send_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if sender.send(Message::Text(msg.into())).await.is_err() {
                break;
            }
        }
    });

    let mut room_id: Option<String> = None;
    let mut broadcast_task: Option<tokio::task::JoinHandle<()>> = None;

    while let Some(Ok(msg)) = receiver.next().await {
        let text = match msg {
            Message::Text(t) => t.to_string(),
            Message::Close(_) => break,
            _ => continue,
        };

        let event: ClientEvent = match serde_json::from_str(&text) {
            Ok(e) => e,
            Err(e) => {
                warn!("bad message from {}: {}", user_id, e);
                continue;
            }
        };

        match event {
            ClientEvent::RoomJoin {
                room_id: rid,
                user_name,
                admin_password,
            } => {
                if !state.is_open() {
                    let _ = tx
                        .send(serde_json::to_string(&ServerEvent::DiscoClosed).unwrap())
                        .await;
                    continue;
                }

                if let Some(ref required) = state.admin_password {
                    let is_admin = admin_password.as_deref() == Some(required.as_str());
                    let _ = is_admin;
                }

                let mut rooms = state.rooms.write().await;
                let room = rooms
                    .entry(rid.clone())
                    .or_insert_with(|| RoomState::new(rid.clone()));

                let is_first = room.users.is_empty();
                let is_admin = if let Some(ref required) = state.admin_password {
                    admin_password.as_deref() == Some(required.as_str())
                } else {
                    is_first
                };

                if is_first {
                    room.host_name = user_name.clone();
                }

                room.users.insert(
                    user_id.clone(),
                    User {
                        id: user_id.clone(),
                        name: user_name.clone(),
                        is_admin,
                    },
                );

                let state_event = ServerEvent::RoomState {
                    name: room.name.clone(),
                    host_name: room.host_name.clone(),
                    playback: room.playback.with_server_now(),
                    queue: room.queue.clone(),
                    messages: room.messages.clone(),
                    users: room.presence_list(),
                };
                let _ = tx
                    .send(serde_json::to_string(&state_event).unwrap())
                    .await;

                let presence = ServerEvent::PresenceUpdate {
                    users: room.presence_list(),
                };
                let _ = room.tx.send(presence);

                let brx = room.tx.subscribe();
                room_id = Some(rid.clone());
                drop(rooms);

                let tx_clone = tx.clone();
                let uid = user_id.clone();
                let mut brx = brx;

                broadcast_task = Some(tokio::spawn(async move {
                    loop {
                        match brx.recv().await {
                            Ok(event) => {
                                if let Ok(json) = serde_json::to_string(&event) {
                                    if tx_clone.send(json).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                                warn!("client {} lagged {} messages", uid, n);
                            }
                            Err(_) => break,
                        }
                    }
                }));

                info!("{} joined room {} as {}", user_id, rid, user_name);
            }

            ClientEvent::PlaybackPause { room_id: rid } => {
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    if !room.playback.paused {
                        room.playback.paused = true;
                        room.playback.paused_at = Some(now_ms());
                        let update = ServerEvent::PlaybackUpdate {
                            playback: room.playback.with_server_now(),
                        };
                        let _ = room.tx.send(update);
                    }
                }
            }

            ClientEvent::PlaybackResume { room_id: rid } => {
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    if room.playback.paused {
                        if let (Some(started), Some(paused)) =
                            (room.playback.started_at, room.playback.paused_at)
                        {
                            let elapsed = paused - started;
                            room.playback.started_at = Some(now_ms() - elapsed);
                        }
                        room.playback.paused = false;
                        room.playback.paused_at = None;
                        let update = ServerEvent::PlaybackUpdate {
                            playback: room.playback.with_server_now(),
                        };
                        let _ = room.tx.send(update);
                    }
                }
            }

            ClientEvent::PlaybackSkip { room_id: rid } => {
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    advance_queue(room);
                    let update = ServerEvent::PlaybackUpdate {
                        playback: room.playback.with_server_now(),
                    };
                    let _ = room.tx.send(update);
                    let q_update = ServerEvent::QueueUpdate {
                        queue: room.queue.clone(),
                    };
                    let _ = room.tx.send(q_update);
                }
            }

            ClientEvent::PlaybackTrackEnded {
                room_id: rid,
                track_id,
            } => {
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    if room.playback.track_id.as_deref() == Some(&track_id) {
                        advance_queue(room);
                        let update = ServerEvent::PlaybackUpdate {
                            playback: room.playback.with_server_now(),
                        };
                        let _ = room.tx.send(update);
                        let q_update = ServerEvent::QueueUpdate {
                            queue: room.queue.clone(),
                        };
                        let _ = room.tx.send(q_update);
                    }
                }
            }

            ClientEvent::QueueAdd {
                room_id: rid,
                track_id,
            } => {
                let song = state.get_song(&http, &track_id).await;
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    let user_name = room
                        .users
                        .get(&user_id)
                        .map(|u| u.name.clone())
                        .unwrap_or_else(|| "Unknown".into());

                    let mut quota = room.check_quota(&user_id);
                    quota.requested_count = 1;

                    if quota.remaining_5m == 0 || quota.remaining_1h == 0 {
                        quota.added_count = 0;
                        let _ = tx
                            .send(
                                serde_json::to_string(&ServerEvent::QuotaStatus {
                                    status: quota,
                                })
                                .unwrap(),
                            )
                            .await;
                        continue;
                    }

                    if let Ok(Some(song)) = song {
                        let track = state.song_to_queue_track(song, &user_name);
                        room.queue.push(track);
                        room.add_log.push(AddLogEntry {
                            user_id: user_id.clone(),
                            timestamp: now_ms(),
                        });

                        if room.playback.track_id.is_none() {
                            start_current_track(room);
                            let update = ServerEvent::PlaybackUpdate {
                                playback: room.playback.with_server_now(),
                            };
                            let _ = room.tx.send(update);
                        }

                        let q_update = ServerEvent::QueueUpdate {
                            queue: room.queue.clone(),
                        };
                        let _ = room.tx.send(q_update);

                        quota.added_count = 1;
                        let new_quota = room.check_quota(&user_id);
                        quota.remaining_5m = new_quota.remaining_5m;
                        quota.remaining_1h = new_quota.remaining_1h;
                    }

                    let _ = tx
                        .send(
                            serde_json::to_string(&ServerEvent::QuotaStatus {
                                status: quota,
                            })
                            .unwrap(),
                        )
                        .await;
                }
            }

            ClientEvent::QueueAddPlaylist {
                room_id: rid,
                playlist_id,
            } => {
                let songs = state.get_playlist_songs(&http, &playlist_id).await;
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    let user_name = room
                        .users
                        .get(&user_id)
                        .map(|u| u.name.clone())
                        .unwrap_or_else(|| "Unknown".into());

                    if let Ok(songs) = songs {
                        let mut quota = room.check_quota(&user_id);
                        let max_add = quota.remaining_5m.min(quota.remaining_1h);
                        quota.requested_count = songs.len();
                        let to_add = songs.len().min(max_add);
                        quota.added_count = to_add;

                        for song in songs.into_iter().take(to_add) {
                            let track = state.song_to_queue_track(song, &user_name);
                            room.queue.push(track);
                            room.add_log.push(AddLogEntry {
                                user_id: user_id.clone(),
                                timestamp: now_ms(),
                            });
                        }

                        if room.playback.track_id.is_none() && !room.queue.is_empty() {
                            start_current_track(room);
                            let update = ServerEvent::PlaybackUpdate {
                                playback: room.playback.with_server_now(),
                            };
                            let _ = room.tx.send(update);
                        }

                        let q_update = ServerEvent::QueueUpdate {
                            queue: room.queue.clone(),
                        };
                        let _ = room.tx.send(q_update);

                        let new_quota = room.check_quota(&user_id);
                        quota.remaining_5m = new_quota.remaining_5m;
                        quota.remaining_1h = new_quota.remaining_1h;
                        quota.next_available_ms = new_quota.next_available_ms;

                        let _ = tx
                            .send(
                                serde_json::to_string(&ServerEvent::QuotaStatus {
                                    status: quota,
                                })
                                .unwrap(),
                            )
                            .await;
                    }
                }
            }

            ClientEvent::QueueRemove {
                room_id: rid,
                track_id,
            } => {
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    room.queue.retain(|t| t.id != track_id);
                    let q_update = ServerEvent::QueueUpdate {
                        queue: room.queue.clone(),
                    };
                    let _ = room.tx.send(q_update);
                }
            }

            ClientEvent::ChatSend {
                room_id: rid,
                text,
            } => {
                let trimmed = text.chars().take(1000).collect::<String>();
                if trimmed.is_empty() {
                    continue;
                }
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    let name = room
                        .users
                        .get(&user_id)
                        .map(|u| u.name.clone())
                        .unwrap_or_else(|| "Unknown".into());
                    let msg = ChatMessage {
                        id: uuid::Uuid::new_v4().to_string(),
                        name,
                        text: trimmed,
                    };
                    room.messages.push(msg.clone());
                    if room.messages.len() > 200 {
                        room.messages.drain(0..room.messages.len() - 200);
                    }
                    let _ = room.tx.send(ServerEvent::ChatNew { message: msg });
                }
            }

            ClientEvent::ReactHeart { room_id: rid } => {
                let rooms = state.rooms.read().await;
                if let Some(room) = rooms.get(&rid) {
                    let _ = room.tx.send(ServerEvent::ReactHeart);
                }
            }

            ClientEvent::UserRename {
                room_id: rid,
                new_name,
                password: _,
            } => {
                let mut rooms = state.rooms.write().await;
                if let Some(room) = rooms.get_mut(&rid) {
                    if let Some(user) = room.users.get_mut(&user_id) {
                        user.name = new_name.chars().take(32).collect();
                    }
                    let presence = ServerEvent::PresenceUpdate {
                        users: room.presence_list(),
                    };
                    let _ = room.tx.send(presence);
                }
            }
        }
    }

    // Cleanup
    if let Some(rid) = &room_id {
        let mut rooms = state.rooms.write().await;
        let should_remove = if let Some(room) = rooms.get_mut(rid) {
            room.users.remove(&user_id);
            let presence = ServerEvent::PresenceUpdate {
                users: room.presence_list(),
            };
            let _ = room.tx.send(presence);
            info!("{} left room {}", user_id, rid);
            room.users.is_empty()
        } else {
            false
        };
        if should_remove {
            rooms.remove(rid);
            info!("room {} removed (empty)", rid);
        }
    }

    if let Some(task) = broadcast_task {
        task.abort();
    }
    send_task.abort();
}

fn advance_queue(room: &mut RoomState) {
    if room.queue.is_empty() {
        room.playback = PlaybackState::default();
        return;
    }
    room.queue.remove(0);
    if room.queue.is_empty() {
        room.playback = PlaybackState::default();
    } else {
        let track = &room.queue[0];
        room.playback = PlaybackState {
            track_id: Some(track.id.clone()),
            title: Some(track.title.clone()),
            artist: Some(track.artist.clone()),
            album: Some(track.album.clone()),
            cover_art: track.cover_art.clone(),
            duration: track.duration,
            started_at: Some(now_ms()),
            paused_at: None,
            paused: false,
            server_now: now_ms(),
        };
    }
}

fn start_current_track(room: &mut RoomState) {
    if room.queue.is_empty() {
        return;
    }
    let track = &room.queue[0];
    room.playback = PlaybackState {
        track_id: Some(track.id.clone()),
        title: Some(track.title.clone()),
        artist: Some(track.artist.clone()),
        album: Some(track.album.clone()),
        cover_art: track.cover_art.clone(),
        duration: track.duration,
        started_at: Some(now_ms()),
        paused_at: None,
        paused: false,
        server_now: now_ms(),
    };
}
