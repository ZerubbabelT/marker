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
/// Share links' only write: `{ page, x, y, text, author, node? }`, checked by `share_comment`.
pub const COMMENT_ADD: u64 = 20;

/// Where the server listens (the built-in agent's MCP URL points here).
pub static ADDR: Mutex<String> = Mutex::new(String::new());
static SHARE_PORT: Mutex<u16> = Mutex::new(0);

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

    /// `apply`, plus what the edits imply for components, worked out against the room's current doc.
    pub fn apply_synced(&self, file_id: &str, from: u64, edits: Vec<Value>) -> usize {
        let edits = self.with_room(file_id, |room| doc::with_component_sync(&room.doc, edits));
        self.apply(file_id, from, &edits)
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
    ws.on_upgrade(move |socket| {
        let (a, f) = (app.clone(), file_id.clone());
        pump(socket, app, file_id, "edit", move |client, mut msg, _| {
            match msg[T].as_u64() {
                Some(FILE_EDIT) => {
                    a.apply(&f, client, &[msg["edit"].take()]);
                }
                Some(FILE_EDIT_BATCH) => {
                    let edits = msg["edits"].as_array().cloned().unwrap_or_default();
                    a.apply(&f, client, &edits);
                }
                // Presence: just relay, stamped with the sender.
                Some(CURSOR_MOVE | USER_SELECT_NODE) => {
                    msg["clientId"] = json!(client.to_string());
                    a.broadcast(&f, client, msg);
                }
                _ => {}
            }
        })
    })
}

type Out = tokio::sync::mpsc::UnboundedSender<Message>;

fn text(v: Value) -> Message {
    Message::Text(v.to_string().into())
}

/// One sync socket: sends the file, relays the room's traffic (minus the client's own), answers pings and
/// hands every other message to `on_msg`.
async fn pump(
    socket: axum::extract::ws::WebSocket,
    app: App,
    file_id: String,
    access: &'static str,
    mut on_msg: impl FnMut(u64, Value, &Out),
) {
    let (mut sink, mut stream) = socket.split();
    let (client, file, mut rx) = app.join(&file_id);
    let payload =
        json!({ T: FILE_PAYLOAD, "file": file, "clientIndex": client, "accessLevel": access });
    if sink.send(text(payload)).await.is_err() {
        return;
    }
    let (out, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let fwd = out.clone();
    let relay = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok((from, msg)) => {
                    if from != client && fwd.send(Message::Text(msg.into())).is_err() {
                        break;
                    }
                }
                // It missed edits: close, so it reconnects and gets the whole file again.
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let _ = fwd.send(Message::Close(None));
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let writer = tokio::spawn(async move {
        while let Some(m) = out_rx.recv().await {
            let close = matches!(m, Message::Close(_));
            if sink.send(m).await.is_err() || close {
                break;
            }
        }
    });
    while let Some(Ok(Message::Text(t))) = stream.next().await {
        let Ok(msg) = serde_json::from_str::<Value>(&t) else {
            continue;
        };
        if msg[T].as_u64() == Some(PING) {
            let _ = out.send(text(json!({ T: PONG })));
        } else {
            on_msg(client, msg, &out);
        }
    }
    app.broadcast(
        &file_id,
        client,
        json!({ T: USER_LEFT, "clientId": client.to_string() }),
    );
    relay.abort();
    writer.abort();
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

/// The file's share token: unguessable, and the same every time until `reset_share`.
fn share_token(file_id: &str) -> Option<String> {
    if !valid_id(file_id) {
        return None;
    }
    let dir = data_dir().join("shares");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{file_id}.txt"));
    let token = std::fs::read_to_string(&path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| uuid::Uuid::parse_str(s).is_ok())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    std::fs::write(path, &token).ok()?;
    Some(token)
}

/// Stops every link to the file (local and public); the next share makes a new one.
// ponytail: viewers already connected keep their live socket until they reload.
pub fn reset_share(file_id: &str) -> bool {
    valid_id(file_id)
        && std::fs::remove_file(data_dir().join("shares").join(format!("{file_id}.txt"))).is_ok()
}

/// A share link that works outside the local network, through a tunnel (see `tunnel`). Slow the first
/// time; call it off the UI thread. `stable`: the address will be the same next time.
pub fn public_share_url(file_id: &str) -> Result<(String, bool), String> {
    let token = share_token(file_id).ok_or("Could not create share link")?;
    let port = *SHARE_PORT.lock().unwrap();
    if port == 0 {
        return Err("The share server isn't running".into());
    }
    let p = crate::tunnel::open(port)?;
    Ok((format!("{}/s/{token}", p.base), p.stable))
}

/// Link for read-only viewing on the local network.
pub fn share_url(file_id: &str) -> Option<String> {
    let token = share_token(file_id)?;
    let port = *SHARE_PORT.lock().ok()?;
    if port == 0 {
        return None;
    }
    let ip = std::net::UdpSocket::bind("0.0.0.0:0")
        .ok()
        .and_then(|s| {
            s.connect("8.8.8.8:80").ok()?;
            s.local_addr().ok().map(|a| a.ip())
        })
        .unwrap_or(std::net::Ipv4Addr::LOCALHOST.into());
    Some(format!("http://{ip}:{port}/s/{token}"))
}

async fn shared(Path(token): Path<String>, State(app): State<App>) -> impl IntoResponse {
    let Some(file_id) = shared_file_id(&token) else {
        return (axum::http::StatusCode::NOT_FOUND, "share not found").into_response();
    };
    let doc = app.doc(&file_id);
    Html(share_page(&doc, &token)).into_response()
}

fn shared_file_id(token: &str) -> Option<String> {
    std::fs::read_dir(data_dir().join("shares"))
        .into_iter()
        .flatten()
        .flatten()
        .find_map(|e| {
            let id = e.file_name().to_str()?.strip_suffix(".txt")?.to_owned();
            (valid_id(&id)
                && std::fs::read_to_string(e.path())
                    .ok()
                    .is_some_and(|stored| stored.trim() == token))
            .then_some(id)
        })
}

async fn shared_sync(
    ws: WebSocketUpgrade,
    Path(token): Path<String>,
    State(app): State<App>,
) -> impl IntoResponse {
    let Some(file_id) = shared_file_id(&token) else {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    };
    ws.on_upgrade(move |socket| async move {
        let (mut sink, mut stream) = socket.split();
        let (client, file, mut rx) = app.join(&file_id);
        if sink.send(Message::Text(json!({ T: FILE_PAYLOAD, "file": file, "clientIndex": client, "accessLevel": "view" }).to_string().into())).await.is_err() { return; }
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let fwd = out_tx.clone();
        let relay = tokio::spawn(async move { while let Ok((from, msg)) = rx.recv().await { if from != client && fwd.send(msg).is_err() { break; } } });
        let writer = tokio::spawn(async move { while let Some(msg) = out_rx.recv().await { if sink.send(Message::Text(msg.into())).await.is_err() { break; } } });
        let mut last = None;
        while let Some(Ok(Message::Text(text))) = stream.next().await {
            let Ok(msg) = serde_json::from_str::<Value>(&text) else { continue };
            match msg[T].as_u64() {
                Some(PING) => { let _ = out_tx.send(json!({ T: PONG }).to_string()); }
                // ponytail: one comment per 2 s per socket; a shared quota if links get abused.
                Some(COMMENT_ADD) if last.is_none_or(|t: std::time::Instant| t.elapsed().as_secs() >= 2) => {
                    if let Some(edit) = share_comment(&app.doc(&file_id), &msg) {
                        // From client 0, so the commenter's own page gets the edit back too.
                        app.apply(&file_id, 0, &[edit]);
                        last = Some(std::time::Instant::now());
                    }
                }
                _ => {}
            }
        }
        app.broadcast(&file_id, client, json!({ T: USER_LEFT, "clientId": client.to_string() }));
        relay.abort(); writer.abort();
    })
}

/// Every comment, oldest first; the share page numbers them like the editor (resolved ones keep their number).
fn all_comments(doc: &Value) -> Vec<Value> {
    let mut list: Vec<Value> = doc["comments"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, c)| {
            json!({ "id": id, "page": c["page"], "x": c["x"], "y": c["y"], "node": c["node"],
                "text": c["text"], "author": c["author"], "at": c["at"], "resolved": c["resolved"] })
        })
        .collect();
    list.sort_by_key(|c| c["at"].as_u64());
    list
}

/// The one edit a share link may make: a new comment, built here from checked fields so a viewer
/// can't touch anything else in the file. None if the page, layer, spot, text or name don't hold up.
fn share_comment(doc: &Value, msg: &Value) -> Option<Value> {
    let page = msg["page"].as_str().filter(|p| {
        doc["pages"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|q| q["id"] == *p)
    })?;
    let text = msg["text"].as_str()?.trim();
    let author = msg["author"].as_str()?.trim();
    let (x, y) = (msg["x"].as_f64()?, msg["y"].as_f64()?);
    if text.is_empty()
        || text.chars().count() > 2000
        || author.is_empty()
        || author.chars().count() > 60
    {
        return None;
    }
    if !(x.is_finite() && y.is_finite()) {
        return None;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut value = json!({ "page": page, "x": x, "y": y, "text": text, "author": author, "at": now, "resolved": false });
    if let Some(node) = msg["node"].as_str() {
        doc["nodes"].get(node)?;
        value["node"] = json!(node);
    }
    let id = format!("c{}", uuid::Uuid::new_v4().simple());
    Some(json!({ "type": "add", "path": format!("/comments/{id}"), "value": value }))
}

/// Read-only viewer laid out like the desktop editor: each page's root frames as server-rendered SVG, plus
/// every laid-out node's box and styles as JSON so the page draws the layer tree, selection and properties.
fn share_page(doc: &Value, token: &str) -> String {
    let tokens = crate::canvas::tokens(doc);
    let (mut art, mut pages) = (String::new(), Vec::new());
    for (i, page) in doc["pages"].as_array().into_iter().flatten().enumerate() {
        let id = page["id"].as_str().unwrap_or_default();
        let layout = crate::render::layout(doc, id);
        let frames: String = doc::children(doc, id)
            .iter()
            .filter_map(|root| {
                let r = layout.rect(root)?;
                let svg = crate::render::svg(doc, root)?;
                Some(format!(
                    "<div class=art style=\"left:{}px;top:{}px\">{svg}</div>",
                    r.min.x, r.min.y
                ))
            })
            .collect();
        art.push_str(&format!(
            "<div class=world id=world-{i} hidden>{frames}</div>"
        ));
        let nodes: Vec<Value> = layout
            .items
            .iter()
            .map(|it| {
                let parent = crate::canvas::parent_of(doc, &it.id).filter(|p| p != id);
                let origin = parent
                    .as_deref()
                    .and_then(|p| layout.rect(p))
                    .map_or((0.0, 0.0), |p| (p.min.x, p.min.y));
                let n = &doc["nodes"][&it.id];
                let raw = &n["styles"];
                // Same icon choice as the editor's layer list (`app::left::node_icon`).
                let linked = n["componentId"].is_string()
                    && parent.as_ref().is_none_or(|p| !doc["nodes"][p]["componentId"].is_string());
                let kind = match (raw["display"].as_str(), raw["flexDirection"].as_str()) {
                    _ if n["isComponent"] == true => "component",
                    _ if linked => "diamond",
                    _ if n["textValue"].is_string() => "text",
                    _ if n["pathData"].is_string() => "pen-tool",
                    (Some("flex"), Some("column")) => "rows-3",
                    (Some("flex"), _) => "columns-3",
                    _ if parent.is_none() => "scan",
                    _ => "square",
                };
                json!({
                    "id": it.id, "parent": parent, "depth": it.depth, "kind": kind,
                    "label": n["label"].as_str().unwrap_or("Layer"),
                    "locked": n["isLocked"] == true,
                    "x": it.rect.min.x, "y": it.rect.min.y, "w": it.rect.width(), "h": it.rect.height(),
                    "rx": it.rect.min.x - origin.0, "ry": it.rect.min.y - origin.1,
                    // As written (tokens stay `var(--…)`, like the editor shows them) and resolved, for swatches.
                    "styles": raw, "resolved": it.styles,
                })
            })
            .collect();
        let bg = page["canvasColor"]
            .as_str()
            .and_then(|s| crate::canvas::color(s, &tokens))
            .map(crate::canvas::hex)
            .unwrap_or_else(|| "#282828".into());
        pages.push(
            json!({ "id": id, "label": page["label"].as_str().unwrap_or("Page"), "bg": bg, "nodes": nodes }),
        );
    }
    // The editor's own icon files, so rows and controls look the same.
    let icons: serde_json::Map<String, Value> = [
        (
            "a-large-small",
            include_str!("../assets/icons/a-large-small.svg"),
        ),
        ("angle", include_str!("../assets/icons/angle.svg")),
        ("check", include_str!("../assets/icons/mk-check.svg")),
        (
            "chevron-down",
            include_str!("../assets/icons/mk-chevron-down.svg"),
        ),
        (
            "chevron-right",
            include_str!("../assets/icons/mk-chevron-right.svg"),
        ),
        ("columns-3", include_str!("../assets/icons/columns-3.svg")),
        ("component", include_str!("../assets/icons/component.svg")),
        ("diamond", include_str!("../assets/icons/diamond.svg")),
        ("droplet", include_str!("../assets/icons/droplet.svg")),
        ("file", include_str!("../assets/icons/file.svg")),
        ("hand", include_str!("../assets/icons/hand.svg")),
        ("lock", include_str!("../assets/icons/mk-lock.svg")),
        ("checker", include_str!("../assets/icons/mk-checker.svg")),
        ("pad-x", include_str!("../assets/icons/mk-pad-x.svg")),
        ("pad-y", include_str!("../assets/icons/mk-pad-y.svg")),
        ("panel-left", include_str!("../assets/icons/panel-left.svg")),
        ("pen-tool", include_str!("../assets/icons/pen-tool.svg")),
        (
            "pointer",
            include_str!("../assets/icons/mouse-pointer-2.svg"),
        ),
        (
            "comment",
            include_str!("../assets/icons/message-circle-plus.svg"),
        ),
        ("x", include_str!("../assets/icons/x.svg")),
        ("rows-3", include_str!("../assets/icons/rows-3.svg")),
        ("scan", include_str!("../assets/icons/scan.svg")),
        ("square", include_str!("../assets/icons/square.svg")),
        (
            "align-start",
            include_str!("../assets/icons/text-align-start.svg"),
        ),
        (
            "align-center",
            include_str!("../assets/icons/text-align-center.svg"),
        ),
        (
            "align-end",
            include_str!("../assets/icons/text-align-end.svg"),
        ),
        ("arrow-down", include_str!("../assets/icons/arrow-down.svg")),
        (
            "arrow-right",
            include_str!("../assets/icons/arrow-right.svg"),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), Value::from(v)))
    .collect();
    let title = crate::draw::esc(doc["name"].as_str().unwrap_or("Shared design"));
    // `<` only occurs inside JSON strings, so escaping it keeps `</script>` in a label harmless.
    let data = json!({ "pages": pages, "icons": icons, "comments": all_comments(doc) })
        .to_string()
        .replace('<', "\\u003c");
    // Splice in order so user text containing a marker is never substituted twice.
    let mut out = String::new();
    let mut rest = include_str!("share.html");
    for (marker, value) in [
        ("__TITLE__", title.as_str()),
        ("__CSS__", include_str!("share.css")),
        ("__TITLE__", &title),
        ("__TITLE__", &title),
        ("__ART__", &art),
        ("__DATA__", &data),
        ("__JS__", include_str!("share.js")),
        ("__TOKEN__", token),
    ] {
        let (head, tail) = rest.split_once(marker).expect("share.html marker");
        out.push_str(head);
        out.push_str(value);
        rest = tail;
    }
    out + rest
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

/// The editor's own fonts for the share page, so its chrome and canvas text match the app. Fixed list, no paths.
async fn share_font(Path(name): Path<String>) -> impl IntoResponse {
    let bytes: &'static [u8] = match name.as_str() {
        "Inter-Regular.ttf" => include_bytes!("../assets/fonts/Inter-Regular.ttf"),
        "Inter-Medium.ttf" => include_bytes!("../assets/fonts/Inter-Medium.ttf"),
        "Inter-SemiBold.ttf" => include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
        "Inter-Bold.ttf" => include_bytes!("../assets/fonts/Inter-Bold.ttf"),
        "Inter-Black.ttf" => include_bytes!("../assets/fonts/Inter-Black.ttf"),
        "GeistMono-Medium.ttf" => include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
        _ => return axum::http::StatusCode::NOT_FOUND.into_response(),
    };
    use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
    (
        [
            (CONTENT_TYPE, "font/ttf"),
            (CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    )
        .into_response()
}

fn share_routes() -> Router<App> {
    Router::new()
        .route("/s/{token}", get(shared))
        .route("/share-sync/{token}", get(shared_sync))
        .route("/share-font/{name}", get(share_font))
}

pub async fn serve(app: App, addr: String) {
    let router = Router::new()
        .route("/sync/{file_id}", get(sync))
        .route("/mcp", axum::routing::any(mcp::handle))
        .route(
            "/mcp/agent/{file_id}",
            axum::routing::any(mcp::handle_agent),
        )
        .route("/files/{file_id}/html/{node_id}", get(export_html))
        .route("/assets/{file_id}/{name}", get(asset))
        .merge(share_routes())
        .with_state(app);
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            // Only once bound: if another marker holds the port, the agent mustn't drive that one's files.
            *ADDR.lock().unwrap() = addr.clone();
            println!("marker server on http://{addr} (MCP: http://{addr}/mcp)");
            let _ = axum::serve(listener, router).await;
        }
        Err(e) => {
            eprintln!("marker: could not bind {addr}: {e}. Desktop runs without sync/MCP server.")
        }
    }
}

/// Share links get a separate LAN listener with only token-scoped, read-only routes.
pub async fn serve_shared(app: App, port: u16) {
    let router = share_routes().with_state(app);
    match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(listener) => {
            *SHARE_PORT.lock().unwrap() = listener.local_addr().map_or(port, |a| a.port());
            println!("marker read-only sharing on port {port}");
            let _ = axum::serve(listener, router).await;
        }
        Err(e) => eprintln!("marker: could not bind share server on port {port}: {e}"),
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
    use serde_json::{Value, json};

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

    #[test]
    fn share_links_are_persisted_and_resolve_only_to_their_file() {
        let _guard = super::test_data("share-token");
        *super::ADDR.lock().unwrap() = "127.0.0.1:29980".into();
        *super::SHARE_PORT.lock().unwrap() = 29981;
        let first = super::share_url("design").unwrap();
        assert_eq!(first, super::share_url("design").unwrap());
        let token = first.rsplit('/').next().unwrap();
        assert_ne!(token, "design");
        assert_eq!(super::shared_file_id(token).as_deref(), Some("design"));
        assert!(super::shared_file_id("not-a-token").is_none());
        // Resetting kills the old link and the next share gets a new one.
        assert!(super::reset_share("design"));
        assert!(super::shared_file_id(token).is_none());
        let next = super::share_url("design").unwrap();
        assert_ne!(next, first);
        assert!(!super::reset_share("../design"));
    }

    #[test]
    fn share_comments_only_add_a_checked_comment() {
        let d = crate::doc::welcome_file("design");
        let ok = json!({ "page": "page-1", "x": 10, "y": 20, "text": " Bigger logo? ", "author": "Sam", "node": "hello" });
        let e = super::share_comment(&d, &ok).unwrap();
        assert!(e["path"].as_str().unwrap().starts_with("/comments/c"));
        assert_eq!(e["value"]["text"], "Bigger logo?");
        assert_eq!(e["value"]["author"], "Sam");
        assert_eq!(e["value"]["node"], "hello");
        assert_eq!(e["value"]["resolved"], false);
        let bad = |k: &str, v: Value| {
            let mut m = ok.clone();
            m[k] = v;
            assert!(super::share_comment(&d, &m).is_none(), "{k}");
        };
        bad("page", json!("nope"));
        bad("node", json!("nope"));
        bad("text", json!("   "));
        bad("text", json!("x".repeat(2001)));
        bad("author", json!(""));
        bad("author", json!("x".repeat(61)));
        bad("x", json!("1"));
        // Extra fields can't widen the edit.
        let mut sneaky = ok.clone();
        sneaky["path"] = json!("/nodes/hello");
        sneaky["resolved"] = json!(true);
        let e = super::share_comment(&d, &sneaky).unwrap();
        assert!(e["path"].as_str().unwrap().starts_with("/comments/"));
        assert_eq!(e["value"]["resolved"], false);
    }

    #[test]
    fn shared_page_renders_pages_and_uses_only_the_read_only_socket() {
        let d = crate::doc::welcome_file("design");
        let page = super::share_page(&d, "secret-token");
        assert!(page.contains("Hello, World"));
        assert!(page.contains("Read only"));
        assert!(page.contains("class=world"));
        assert!(page.contains("function fit()"));
        assert!(
            !["__CSS__", "__ART__", "__DATA__", "__JS__", "__TOKEN__"]
                .iter()
                .any(|m| page.contains(m))
        );
        assert!(page.contains("/share-sync/secret-token"));
        assert!(!page.contains("/sync/design"));
    }
}
