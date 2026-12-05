use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Instant,
};

use axum::{
    body::Body,
    extract::{
        ws::{Message, WebSocket},
        Path, Request, State, WebSocketUpgrade,
    },
    http::header,
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use tauri_plugin_log::log::{debug, error, info, warn};
use tokio::sync::broadcast;
use tower_http::cors::CorsLayer;

const OBS_HTML: &str = include_str!("../statics/obs.html");
const OBS_JS: &str = include_str!("../statics/obs.js");
const DEFAULT_HARVESTSONA: &[u8] = include_bytes!("../statics/default_harvestsona.png");
const EXPRESSION_GIF: &[u8] = include_bytes!("../statics/expression.gif");

struct OverlayState {
    sender: broadcast::Sender<Message>,
    receiver: broadcast::Receiver<Message>,
    default_image: Arc<RwLock<PathBuf>>,
    mapping: Arc<RwLock<HashMap<String, String>>>,
}

impl Clone for OverlayState {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            receiver: self.receiver.resubscribe(),
            default_image: self.default_image.clone(),
            mapping: self.mapping.clone(),
        }
    }
}

async fn log_request(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    debug!("overlay: --> {method} {path}");
    let started = Instant::now();
    let response = next.run(request).await;
    debug!(
        "overlay: <-- {method} {path} -> {} in {:?}",
        response.status(),
        started.elapsed()
    );
    response
}

async fn obs_html() -> impl IntoResponse {
    debug!("overlay: obs_html handler entered ({} bytes)", OBS_HTML.len());
    Html(OBS_HTML)
}

async fn obs_js() -> impl IntoResponse {
    debug!("overlay: obs_js handler entered ({} bytes)", OBS_JS.len());
    ([(header::CONTENT_TYPE, "application/javascript")], OBS_JS)
}

async fn default_harvestsona() -> impl IntoResponse {
    debug!(
        "overlay: default_harvestsona handler entered ({} bytes)",
        DEFAULT_HARVESTSONA.len()
    );
    ([(header::CONTENT_TYPE, "image/png")], DEFAULT_HARVESTSONA)
}

async fn expression_gif() -> impl IntoResponse {
    debug!(
        "overlay: expression_gif handler entered ({} bytes)",
        EXPRESSION_GIF.len()
    );
    ([(header::CONTENT_TYPE, "image/gif")], EXPRESSION_GIF)
}

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<OverlayState>) -> impl IntoResponse {
    info!("overlay: websocket upgrade requested");
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(mut socket: WebSocket, state: OverlayState) {
    info!("overlay: websocket connected");
    let mut receiver = state.receiver.resubscribe();
    loop {
        tokio::select! {
            Ok(msg) = receiver.recv() => {
                debug!("overlay: forwarding broadcast message to websocket client");
                if let Err(e) = socket.send(msg).await {
                    error!("Error while attempting to echo message from WS: {}", e);
                    continue;
                }
            }

            msg = socket.recv() => {
                match msg {
                    Some(Ok(data)) => {
                        match data {
                            Message::Close(_) => {
                                warn!("Remote closed, we're ignoring this and only closing on our side");
                                break;
                            },
                            other_msg => {
                                debug!(
                                    "overlay: received websocket message ({} bytes)",
                                    match &other_msg {
                                        Message::Text(text) => text.len(),
                                        Message::Binary(bytes)
                                        | Message::Ping(bytes)
                                        | Message::Pong(bytes) => bytes.len(),
                                        Message::Close(_) => 0,
                                    }
                                );
                                if let Err(e) = state.sender.send(other_msg) {
                                    error!("Unable to send WS data through internal channel: {}", e);
                                }
                            }
                        }
                    }
                    Some(Err(e)) => {
                        error!("Error receiving message from WS: {}", e);
                    }
                    None => {
                        info!("WebSocket client disconnected");
                        break;
                    }
                }
            }
        }
    }
    info!("overlay: websocket handler finished");
}

async fn get_file_if_exists(username: &str, state: OverlayState) -> Option<(Vec<u8>, String)> {
    debug!("overlay: get_file_if_exists entered for username={username}");
    let path = {
        let mapping = state.mapping.read().unwrap();
        let default_path = state.default_image.read().unwrap().clone();
        match mapping.get(username) {
            Some(filename) => {
                info!("mapping lookup: username={} -> resolved={}", username, filename);
                let resolved_path = PathBuf::from(filename);
                if resolved_path.exists() {
                    debug!("overlay: found file {:?} for username={}", resolved_path, username);
                    resolved_path
                } else {
                    warn!(
                        "Can't find the file {} associated with username {}. Falling back to default.",
                        filename, username
                    );
                    default_path
                }
            }
            None => {
                info!("mapping lookup: username={} -> not found, using default", username);
                default_path
            }
        }
    };

    debug!("overlay: reading harvestsona file from {:?}", path);
    let bytes = match tokio::fs::read(&path).await {
        Ok(b) => {
            debug!(
                "overlay: read {} bytes from {:?} for username={}",
                b.len(),
                path,
                username
            );
            b
        }
        Err(e) => {
            warn!("Can't open file {:?}: {}", path, e);
            return None;
        }
    };

    let mime_type = match infer::get(&bytes[..bytes.len().min(3072)]) {
        Some(kind) => {
            debug!("overlay: inferred mime type {} for {:?}", kind.mime_type(), path);
            kind.mime_type().to_string()
        }
        None => {
            debug!("overlay: could not infer mime type for {:?}", path);
            "application/octet-stream".to_string()
        }
    };

    Some((bytes, mime_type))
}

async fn handle_get_harvestona(
    Path(username): Path<String>,
    State(state): State<OverlayState>,
) -> impl IntoResponse {
    debug!("overlay: handle_get_harvestona entered for username={username}");
    let (body, mime_type) = match get_file_if_exists(&username, state).await {
        Some((bytes, mime_type)) => {
            debug!(
                "overlay: returning {} bytes with mime type {} for username={}",
                bytes.len(),
                mime_type,
                username
            );
            (Body::from(bytes), mime_type)
        }
        None => {
            debug!("overlay: using embedded default harvestsona for username={username}");
            (Body::from(DEFAULT_HARVESTSONA), "image/png".into())
        }
    };

    (
        [
            (header::CONTENT_TYPE, mime_type),
            (header::CONTENT_DISPOSITION, "inline".to_string()),
        ],
        body,
    )
        .into_response()
}

pub fn overlay(default_image: Arc<RwLock<PathBuf>>, mapping: Arc<RwLock<HashMap<String, String>>>) {
    info!("overlay: starting axum overlay server task");
    let (tx, rx) = broadcast::channel(100);
    let state = OverlayState {
        sender: tx,
        receiver: rx,
        default_image,
        mapping,
    };

    tauri::async_runtime::spawn(async move {
        let routes = Router::new()
            .route("/obs.html", get(obs_html))
            .route("/obs.js", get(obs_js))
            .route("/ws", get(ws_handler))
            .route("/harvestsona/{username}", get(handle_get_harvestona))
            .route("/harvestsona.png", get(default_harvestsona))
            .route("/expression.gif", get(expression_gif))
            .layer(middleware::from_fn(log_request))
            .layer(CorsLayer::permissive())
            .with_state(state);
        debug!("overlay: routes configured");

        let addr = SocketAddr::from(([127, 0, 0, 1], 8987));
        info!("overlay: binding axum server to http://{addr}");
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => {
                info!("overlay: axum server listening on http://{addr}");
                listener
            }
            Err(e) => {
                error!("overlay: failed to bind axum server to {addr}: {e}");
                return;
            }
        };

        let result = axum::serve(listener, routes).await;
        match result {
            Ok(()) => info!("overlay: axum server stopped"),
            Err(e) => error!("overlay: axum server stopped with error: {e}"),
        }
    });
}
