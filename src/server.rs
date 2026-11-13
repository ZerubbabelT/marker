//! Sync + MCP server. Runs inside the desktop app.
use crate::{doc, mcp};
use axum::{
    Router,
    extract::{Path, State, WebSocketUpgrade, ws::Message},
    response::{Html, IntoResponse},
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::broadcast;

// Message types. Key "$t" holds the type.
pub const T: &str = "$t";
pub const CURSOR_MOVE: u64 = 0;
pub const USER_JOINED: u64 = 1;
pub const USER_LEFT: u64 = 2;
pub const FILE_PAYLOAD: u64 = 4;
pub const FILE_EDIT: u64 = 6;
pub const USER_SELECT_NODE: u64 = 7;
pub const PING: u64 = 10;
pub const PONG: u64 = 11;
pub const FILE_EDIT_BATCH: u64 = 15;

/// Where the server listens (the built-in agent's MCP URL points here).
pub static ADDR: Mutex<String> = Mutex::new(String::new());

/// The file in front in the desktop app; MCP tools use it when no fileId is given.
pub static ACTIVE: Mutex<String> = Mutex::new(String::new());

pub fn active_file() -> String {
    Some(ACTIVE.lock().unwrap().clone())
        .filter(|f| !f.is_empty())
        .unwrap_or("demo".into())
}

pub type Rx = broadcast::Receiver<(u64, String)>;

/// Asks the UI to redraw; called from background threads when a file or an agent chat changes.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

struct Room {
    doc: Value,
    tx: broadcast::Sender<(u64, String)>,
    next_client: u64,
    /// What the desktop app has selected (MCP get_selection).
    selection: Vec<String>,
}

#[derive(Clone, Default)]
pub struct App {
    // ponytail: one global lock over all rooms; per-room locks if many files are busy at once.
    rooms: Arc<Mutex<HashMap<String, Room>>>,
}

impl App {
    fn with_room<R>(&self, file_id: &str, f: impl FnOnce(&mut Room) -> R) -> R {
        let mut rooms = self.rooms.lock().unwrap();
        let room = rooms.entry(file_id.to_string()).or_insert_with(|| Room {
            doc: load(file_id),
            tx: broadcast::channel(1024).0,
            next_client: 1,
            selection: vec![],
        });
        f(room)
    }

    /// Join a file's room: (client index, current doc, stream of room messages).
    pub fn join(&self, file_id: &str) -> (u64, Value, Rx) {
        self.with_room(file_id, |r| {
            let c = r.next_client;
            r.next_client += 1;
            let _ = r.tx.send((
                c,
                json!({ T: USER_JOINED, "clientId": c.to_string() }).to_string(),
            ));
            (c, r.doc.clone(), r.tx.subscribe())
        })
    }

    /// Send a message to everyone in the room except `from`.
    pub fn broadcast(&self, file_id: &str, from: u64, msg: Value) {
        self.with_room(file_id, |r| {
            let _ = r.tx.send((from, msg.to_string()));
        })
    }

    /// Apply edits on the server (the authority), persist, and broadcast to everyone except `from`.
    pub fn apply(&self, file_id: &str, from: u64, edits: &[Value]) -> usize {
        self.with_room(file_id, |room| {
            let applied: Vec<Value> = edits
                .iter()
                .filter(|e| doc::apply_edit(&mut room.doc, e))
                .cloned()
                .collect();
            if !applied.is_empty() {
                save(file_id, &room.doc);
                let msg = json!({ T: FILE_EDIT_BATCH, "fileId": file_id, "edits": applied });
                let _ = room.tx.send((from, msg.to_string()));
            }
            applied.len()
        })
    }

    pub fn set_selection(&self, file_id: &str, ids: Vec<String>) {
        self.with_room(file_id, |r| r.selection = ids)
    }

    pub fn selection(&self, file_id: &str) -> Vec<String> {
        self.with_room(file_id, |r| r.selection.clone())
    }

    pub fn doc(&self, file_id: &str) -> Value {
        self.with_room(file_id, |r| r.doc.clone())
    }
}

/// File ids saved on disk, newest first.
pub fn list_files() -> Vec<String> {
    let mut files: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(data_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.strip_suffix(".json")?.to_string();
            Some((e.metadata().ok()?.modified().ok()?, name))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.into_iter().map(|(_, n)| n).collect()
}

/// How long ago a file was last saved (`created` = false) or first written, worded like
/// Dashboard times: "just now", "3 hours ago".
pub fn ago(file_id: &str, created: bool) -> String {
    let secs = std::fs::metadata(path(file_id))
        .and_then(|m| if created { m.created() } else { m.modified() })
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map_or(0, |d| d.as_secs());
    let (n, unit) = match secs {
        0..60 => return "just now".into(),
        60..3600 => (secs / 60, "minute"),
        3600..86400 => (secs / 3600, "hour"),
        86400..2592000 => (secs / 86400, "day"),
        2592000..31536000 => (secs / 2592000, "month"),
        _ => (secs / 31536000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Where exports are saved: `$MARKER_EXPORT_DIR`, else ~/Downloads, else `exports/` in the data dir.
pub fn export_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("MARKER_EXPORT_DIR") {
        return PathBuf::from(d);
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Downloads"))
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| data_dir().join("exports"))
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("marker")
}

/// Save an image next to the doc (`<data>/assets/<fileId>/<hash>.<ext>`) and return its URL path,
/// which the app reads from disk.
pub fn save_asset(file_id: &str, bytes: &[u8], ext: &str) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    let name = format!("{:016x}.{ext}", h.finish());
    let dir = data_dir().join("assets").join(file_id);
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(dir.join(&name), bytes).ok()?;
    Some(format!("/assets/{file_id}/{name}"))
}

/// Disk path of an image asset URL (`/assets/<fileId>/<name>`, files kept next to the doc); None for anything else (no `..`, no other dirs).
pub fn asset_path(url: &str) -> Option<PathBuf> {
    let (file, name) = url.strip_prefix("/assets/")?.split_once('/')?;
    let ok = valid_id(file)
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
    ok.then(|| data_dir().join("assets").join(file).join(name))
}

fn path(file_id: &str) -> PathBuf {
    data_dir().join(format!("{file_id}.json"))
}

fn load(file_id: &str) -> Value {
    std::fs::read(path(file_id))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| doc::new_file(file_id))
}

// ponytail: rewrites the whole file on every edit; debounce/append-log if files get large.
fn save(file_id: &str, doc: &Value) {
    let _ = std::fs::create_dir_all(data_dir());
    let tmp = path(file_id).with_extension("json.tmp");
    if std::fs::write(&tmp, doc.to_string()).is_ok() {
        let _ = std::fs::rename(tmp, path(file_id));
    }
}

async fn sync(
    ws: WebSocketUpgrade,
    Path(file_id): Path<String>,
    State(app): State<App>,
) -> impl IntoResponse {
    if !valid_id(&file_id) {
        return (axum::http::StatusCode::BAD_REQUEST, "bad file id").into_response();
    }
    ws.on_upgrade(move |socket| async move {
        let (mut sink, mut stream) = socket.split();
        let (client, file, mut rx) = app.join(&file_id);
        let payload =
            json!({ T: FILE_PAYLOAD, "file": file, "clientIndex": client, "accessLevel": "edit" });
        if sink
            .send(Message::Text(payload.to_string().into()))
            .await
            .is_err()
        {
            return;
        }

        // Fan out room traffic to this socket, skipping what it sent itself.
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let fwd = out_tx.clone();
        let relay = tokio::spawn(async move {
            while let Ok((from, msg)) = rx.recv().await {
                if from != client && fwd.send(msg).is_err() {
                    break;
                }
            }
        });
        let writer = tokio::spawn(async move {
            while let Some(m) = out_rx.recv().await {
                if sink.send(Message::Text(m.into())).await.is_err() {
                    break;
                }
            }
        });

        while let Some(Ok(Message::Text(text))) = stream.next().await {
            let Ok(mut msg) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            match msg[T].as_u64() {
                Some(PING) => {
                    let _ = out_tx.send(json!({ T: PONG }).to_string());
                }
                Some(FILE_EDIT) => {
                    app.apply(&file_id, client, &[msg["edit"].take()]);
                }
                Some(FILE_EDIT_BATCH) => {
                    let edits = msg["edits"].as_array().cloned().unwrap_or_default();
                    app.apply(&file_id, client, &edits);
                }
                // Presence: just relay, stamped with the sender.
                Some(CURSOR_MOVE | USER_SELECT_NODE) => {
                    msg["clientId"] = json!(client.to_string());
                    app.broadcast(&file_id, client, msg);
                }
                _ => {}
            }
        }

        app.broadcast(
            &file_id,
            client,
            json!({ T: USER_LEFT, "clientId": client.to_string() }),
        );
        relay.abort();
        writer.abort();
    })
}

async fn export_html(
    Path((file_id, node_id)): Path<(String, String)>,
    State(app): State<App>,
) -> impl IntoResponse {
    if !valid_id(&file_id) {
        return (axum::http::StatusCode::BAD_REQUEST, "bad file id").into_response();
    }
    Html(doc::to_html(&app.doc(&file_id), &node_id)).into_response()
}

async fn asset(Path((file_id, name)): Path<(String, String)>) -> impl IntoResponse {
    let Some(bytes) =
        asset_path(&format!("/assets/{file_id}/{name}")).and_then(|p| std::fs::read(p).ok())
    else {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    };
    let mime = if name.ends_with(".png") {
        "image/png"
    } else {
        "image/jpeg"
    };
    ([(axum::http::header::CONTENT_TYPE, mime)], bytes).into_response()
}

pub async fn serve(app: App, addr: String) {
    *ADDR.lock().unwrap() = addr.clone();
    let router = Router::new()
        .route("/sync/{file_id}", get(sync))
        .route("/mcp", axum::routing::any(mcp::handle))
        .route(
            "/mcp/agent/{file_id}",
            axum::routing::any(mcp::handle_agent),
        )
        .route("/files/{file_id}/html/{node_id}", get(export_html))
        .route("/assets/{file_id}/{name}", get(asset))
        .with_state(app);
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            println!("marker server on http://{addr} (MCP: http://{addr}/mcp)");
            let _ = axum::serve(listener, router).await;
        }
        Err(e) => {
            eprintln!("marker: could not bind {addr}: {e}. Desktop runs without sync/MCP server.")
        }
    }
}

/// Tests that touch files get their own data dir, one at a time (the env var is process-wide).
#[cfg(test)]
pub type TestData = std::sync::MutexGuard<'static, ()>;

#[cfg(test)]
pub fn test_data(tag: &str) -> TestData {
    static ENV: Mutex<()> = Mutex::new(());
    let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let data = std::env::temp_dir().join(format!("marker-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    unsafe {
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("MARKER_EXPORT_DIR", data.join("exports"));
    }
    guard
}

#[cfg(test)]
mod tests {
    #[test]
    fn asset_paths_stay_in_the_asset_dir() {
        assert!(
            super::asset_path("/assets/demo/0123abcd.png")
                .unwrap()
                .ends_with("assets/demo/0123abcd.png")
        );
        for bad in [
            "/assets/demo/../x.png",
            "/assets/../demo/x.png",
            "/assets/demo/.x",
            "/etc/passwd",
            "assets/demo/x.png",
        ] {
            assert!(super::asset_path(bad).is_none(), "{bad}");
        }
    }
}
