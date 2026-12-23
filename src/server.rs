//! Sync + MCP server. Runs inside the desktop app.
use crate::{
    doc,
    files::{self, path},
    mcp,
};
use axum::{
    Router,
    extract::{Path, Request, State, WebSocketUpgrade, ws::Message},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::broadcast;

/// The client share-link viewers' comments come from. Not an agent's 0: Ctrl+Z must not delete them.
const VIEWER: u64 = u64::MAX - 1;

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
    /// Why the file can't be opened (damaged, or in the trash). Its doc is for show, and edits are refused.
    problem: Option<String>,
    /// Why the last save failed; the edits are only in memory.
    unsaved: Option<String>,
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
        // Look again: it may have been restored since.
        if rooms.get(file_id).is_some_and(|r| r.problem.is_some()) {
            rooms.remove(file_id);
        }
        let room = rooms.entry(file_id.to_string()).or_insert_with(|| {
            let (doc, problem) = files::load(file_id);
            Room {
                doc,
                problem,
                unsaved: None,
                tx: broadcast::channel(1024).0,
                next_client: 1,
                selection: vec![],
            }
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
            if room.problem.is_some() {
                return 0;
            }
            let applied: Vec<Value> = edits
                .iter()
                .filter(|e| doc::apply_edit(&mut room.doc, e))
                .cloned()
                .collect();
            if !applied.is_empty() {
                room.unsaved = files::save(file_id, &room.doc).err();
                let msg = json!({ T: FILE_EDIT_BATCH, "fileId": file_id, "edits": applied, "at": now_ms() });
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

    /// Why the file can't be opened or edited, if it can't.
    pub fn problem(&self, file_id: &str) -> Option<String> {
        self.with_room(file_id, |r| r.problem.clone())
    }

    /// A file whose last save failed: its name and why.
    pub fn unsaved(&self) -> Option<(String, String)> {
        let rooms = self.rooms.lock().unwrap();
        rooms.values().find_map(|r| {
            let name = r.doc["name"].as_str().unwrap_or("Untitled");
            Some((name.to_string(), r.unsaved.clone()?))
        })
    }

    pub fn retry_saves(&self) {
        for (id, r) in self.rooms.lock().unwrap().iter_mut() {
            if r.unsaved.is_some() {
                r.unsaved = files::save(id, &r.doc).err();
            }
        }
    }

    /// Moves the file to the trash. Not while it's shared: its page would stay online with nothing to stop it.
    pub fn delete_file(&self, file_id: &str) -> Result<(), String> {
        if hosted(file_id) {
            return Err("This file has a public link. Open it and stop sharing first".into());
        }
        let mut rooms = self.rooms.lock().unwrap();
        // Take edits that couldn't be saved along, or keep the file.
        if let Some(r) = rooms.get(file_id).filter(|r| r.unsaved.is_some()) {
            files::save(file_id, &r.doc)?;
        }
        files::trash(file_id)?;
        rooms.remove(file_id);
        Ok(())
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
    std::fs::metadata(path(file_id))
        .and_then(|m| if created { m.created() } else { m.modified() })
        .map_or("just now".into(), since)
}

pub fn since(t: std::time::SystemTime) -> String {
    let secs = t.elapsed().map_or(0, |d| d.as_secs());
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

/// Unix time in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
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

/// Deletes week-old images no file uses any more (removed layers, deleted files) and share links to missing files.
/// Run at startup only: during a session an undo can bring a removed image back. References are read from
/// every file's raw text, so a layer pasted from another file keeps that file's image. Any unreadable file
/// stops the sweep, so nothing is deleted on a partial picture.
pub fn sweep_unused() -> usize {
    let dir = data_dir();
    let (mut ids, mut used) = (HashSet::new(), HashSet::new());
    // The trash and backups too: a file restored from either still needs its images.
    let mut entries = vec![];
    for d in [dir.clone(), dir.join("trash"), dir.join("backups")] {
        match std::fs::read_dir(d) {
            Ok(files) => entries.extend(files.flatten()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return 0,
        }
    }
    for e in entries {
        let name = e.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            return 0;
        };
        ids.insert(id.to_string());
        for rest in text.split("/assets/").skip(1) {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "._-/".contains(c)))
                .unwrap_or(rest.len());
            used.insert(rest[..end].to_string());
        }
    }
    let mut removed = 0;
    for file in std::fs::read_dir(dir.join("assets"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Some(f) = file.file_name().to_str().map(String::from) else {
            continue;
        };
        for asset in std::fs::read_dir(file.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let Some(name) = asset.file_name().to_str().map(String::from) else {
                continue;
            };
            // A week's grace: a copied layer can still point at an image after its last use is deleted.
            let old = asset
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|a| a.as_secs() > 7 * 86400));
            if old
                && !used.contains(&format!("{f}/{name}"))
                && std::fs::remove_file(asset.path()).is_ok()
            {
                removed += 1;
            }
        }
        let _ = std::fs::remove_dir(file.path()); // only if now empty
    }
    for share in std::fs::read_dir(dir.join("shares"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = share.file_name();
        let id = name.to_str().and_then(|n| n.strip_suffix(".txt"));
        // A hosted page keeps its token: it's the only way to take the page down.
        let dead = id.is_some_and(|id| !ids.contains(id) && !hosted(id));
        if dead && std::fs::remove_file(share.path()).is_ok() {
            removed += 1;
        }
    }
    removed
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
        pump(socket, app, file_id, move |client, mut msg| {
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

fn text(v: Value) -> Message {
    Message::Text(v.to_string().into())
}

/// One sync socket: sends the file, relays the room's traffic (minus the client's own), answers pings and
/// hands every other message to `on_msg`.
async fn pump(
    socket: axum::extract::ws::WebSocket,
    app: App,
    file_id: String,
    mut on_msg: impl FnMut(u64, Value),
) {
    let (mut sink, mut stream) = socket.split();
    let (client, file, mut rx) = app.join(&file_id);
    let payload =
        json!({ T: FILE_PAYLOAD, "file": file, "clientIndex": client, "accessLevel": "edit" });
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
            on_msg(client, msg);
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

/// The file's share token: unguessable, and the same every time until `stop_sharing`.
fn share_token(file_id: &str) -> Option<String> {
    if !valid_id(file_id) {
        return None;
    }
    let dir = data_dir().join("shares");
    let path = dir.join(format!("{file_id}.txt"));
    let saved = std::fs::read_to_string(&path).unwrap_or_default();
    if uuid::Uuid::parse_str(saved.trim()).is_ok() {
        return Some(saved.trim().to_string());
    }
    let token = uuid::Uuid::new_v4().to_string();
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(path, &token).ok()?;
    Some(token)
}

fn hosted_flag(file_id: &str) -> PathBuf {
    data_dir().join("shares").join(format!("{file_id}.hosted"))
}

/// Tokens of the file's stopped links that may still have comments to collect, one per line.
fn stopped_links(file_id: &str) -> PathBuf {
    data_dir().join("shares").join(format!("{file_id}.stopped"))
}

/// Viewers may have left comments that aren't in the file yet.
pub fn may_have_comments(file_id: &str) -> bool {
    hosted(file_id) || valid_id(file_id) && stopped_links(file_id).exists()
}

/// Has a public copy on the share Worker; sharing again updates it.
pub fn hosted(file_id: &str) -> bool {
    valid_id(file_id) && hosted_flag(file_id).exists()
}

/// Shares and stops run one at a time, so a share that finishes late can't revive a stopped link.
static HOSTING: Mutex<()> = Mutex::new(());

/// Stops the file's link; sharing again makes a new one. Collects waiting comments, then deletes the public
/// page, and keeps everything if either fails, so stopping never leaves a page online. Blocks on the network.
pub fn stop_sharing(app: &App, file_id: &str) -> Result<&'static str, String> {
    let _one = HOSTING.lock().unwrap();
    if !hosted(file_id) {
        return Ok("This file isn't shared");
    }
    let host = crate::host::host()?;
    let token = share_token(file_id).ok_or("Could not read the share link")?;
    collect(app, &host, file_id, &token)?;
    host.delete(&token)?;
    // The Worker can take a minute to list a new comment, so `collect_comments` asks again later.
    let path = stopped_links(file_id);
    let older = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::write(path, format!("{older}{token}\n")).map_err(|e| e.to_string())?;
    for ext in ["hosted", "txt"] {
        let _ = std::fs::remove_file(data_dir().join("shares").join(format!("{file_id}.{ext}")));
    }
    Ok("Stopped sharing. The old link no longer works")
}

/// A link that works anywhere, even with marker closed: uploads the file's share page as it is now to
/// the share Worker (see `host`). Sharing again updates the same link. Blocks on the network.
pub fn public_share_url(app: &App, file_id: &str) -> Result<String, String> {
    let host = crate::host::host()?;
    let _one = HOSTING.lock().unwrap();
    let token = share_token(file_id).ok_or("Could not create share link")?;
    // Before the upload, so the new page already has them.
    let collected = if hosted(file_id) {
        collect(app, &host, file_id, &token)?.1
    } else {
        vec![]
    };
    host.put(&token, &share_page(&app.doc(file_id)))?;
    std::fs::write(hosted_flag(file_id), "").map_err(|e| e.to_string())?;
    // If this fails they are only offered again next time, and skipped.
    if !collected.is_empty() {
        let _ = host.delete_comments(&token, &collected);
    }
    Ok(format!("{}/s/{token}", host.base))
}

/// The file's public link as it is, without publishing anything. None if it isn't shared.
pub fn public_link(file_id: &str) -> Option<String> {
    let host = hosted(file_id).then(crate::host::host)?.ok()?;
    Some(format!("{}/s/{}", host.base, share_token(file_id)?))
}

/// Adds the comments viewers left on the file's public link, and on ones stopped since; how many were new.
/// Blocks on the network.
pub fn collect_comments(app: &App, file_id: &str) -> Result<usize, String> {
    let _one = HOSTING.lock().unwrap();
    // A deleted or damaged file can't take them: leave them on the Worker until it's back.
    if !may_have_comments(file_id) || app.problem(file_id).is_some() {
        return Ok(0);
    }
    let host = crate::host::host()?;
    let mut new = 0;
    if hosted(file_id) {
        let token = share_token(file_id).ok_or("Could not read the share link")?;
        new += collect(app, &host, file_id, &token)?.0;
    }
    let path = stopped_links(file_id);
    // By then the Worker has stopped taking comments on them and lists every one it took.
    let settled = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|a| a.as_secs() > 300));
    for token in std::fs::read_to_string(&path).unwrap_or_default().lines() {
        let (n, done) = collect(app, &host, file_id, token)?;
        new += n;
        if settled && !done.is_empty() {
            host.delete_comments(token, &done)?;
        }
    }
    if settled {
        let _ = std::fs::remove_file(path);
    }
    Ok(new)
}

/// (how many were new, ids on the Worker that are safe to delete). They stay on the Worker until the next
/// publish, so other viewers keep seeing them. `<file>.seen` remembers what was added, so a comment you
/// delete doesn't come back.
fn collect(
    app: &App,
    host: &crate::host::Host,
    file_id: &str,
    token: &str,
) -> Result<(usize, Vec<String>), String> {
    let path = data_dir().join("shares").join(format!("{file_id}.seen"));
    let mut seen = std::fs::read_to_string(&path).unwrap_or_default();
    let (mut new, mut done) = (0, vec![]);
    for c in host.comments(token)? {
        let Some(id) = c["id"].as_str().filter(|id| comment_id(id)) else {
            continue;
        };
        if !seen.lines().any(|l| l == id) {
            let Some(edit) = share_comment(&app.doc(file_id), id, &c) else {
                continue;
            };
            if app.apply(file_id, VIEWER, &[edit]) == 0 {
                continue; // deleted meanwhile: it stays on the Worker
            }
            new += 1;
            seen.push_str(id);
            seen.push('\n');
        }
        done.push(id.to_string());
    }
    if new > 0 {
        std::fs::write(path, seen).map_err(|e| e.to_string())?;
    }
    Ok((new, done))
}

/// Ids the Worker makes: `c` and a UUID's hex. Nothing else may become part of an edit's path.
fn comment_id(id: &str) -> bool {
    id.strip_prefix('c')
        .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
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

const MAX_COMMENTS: usize = 1000;

/// The one edit a share link may make: a new comment, built here from checked fields so a viewer
/// can't touch anything else in the file. None if the spot, text or name don't hold up, or the file is full.
/// The design may have changed since the page was published: a comment on a deleted page moves to the first one.
fn share_comment(doc: &Value, id: &str, msg: &Value) -> Option<Value> {
    let pages = doc["pages"].as_array()?;
    let page = pages
        .iter()
        .find(|p| p["id"].is_string() && p["id"] == msg["page"])
        .or(pages.first())?["id"]
        .as_str()?;
    let text = msg["text"].as_str()?.trim();
    let author = msg["author"].as_str()?.trim();
    let (x, y) = (msg["x"].as_f64()?, msg["y"].as_f64()?);
    if text.is_empty()
        || text.chars().count() > 2000
        || author.is_empty()
        || author.chars().count() > 60
        // The app shows its own comments as "You".
        || author.eq_ignore_ascii_case("you")
        || doc["comments"].as_object().map_or(0, |c| c.len()) >= MAX_COMMENTS
    {
        return None;
    }
    let mut value = json!({ "page": page, "x": x, "y": y, "text": text, "author": author, "at": msg["at"].as_u64()?, "resolved": false });
    // Kept even if the layer is gone, like comments made in the app.
    if let Some(node) = msg["node"].as_str().filter(|n| n.len() <= 64) {
        value["node"] = json!(node);
    }
    Some(json!({ "type": "add", "path": format!("/comments/{id}"), "value": value }))
}

/// Read-only viewer laid out like the desktop editor: each page's root frames as server-rendered SVG, plus
/// every laid-out node's box and styles as JSON so the page draws the layer tree, selection and properties.
fn share_page(doc: &Value) -> String {
    let tokens = crate::canvas::tokens(doc);
    let (mut art, mut pages) = (String::new(), Vec::new());
    let mut kinds = std::collections::HashSet::new();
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
                let kind = crate::canvas::layer_icon(doc, &it.id);
                kinds.insert(kind);
                let kind = kind.trim_start_matches("icons/").trim_end_matches(".svg");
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
    // The editor's own icon files, so rows and controls look the same: the ones the page names, and the layer kinds.
    let (html, js) = (include_str!("share.html"), include_str!("share.js"));
    let icons: serde_json::Map<String, Value> = crate::app::ICONS
        .iter()
        .filter_map(|&(path, svg)| {
            let name = path.strip_prefix("icons/")?.strip_suffix(".svg")?;
            let named = [format!("'{name}'"), format!("\"{name}\"")]
                .iter()
                .any(|q| html.contains(q.as_str()) || js.contains(q.as_str()));
            (named || kinds.contains(path)).then(|| {
                Some((
                    name.to_string(),
                    Value::from(std::str::from_utf8(svg).ok()?),
                ))
            })?
        })
        .collect();
    let title = crate::draw::esc(doc["name"].as_str().unwrap_or("Shared design"));
    // `<` only occurs inside JSON strings, so escaping it keeps `</script>` in a label harmless.
    let data = json!({ "pages": pages, "icons": icons, "comments": all_comments(doc) })
        .to_string()
        .replace('<', "\\u003c");
    // The canvas arrow the editor uses (`app::cursor`), tip at (4, 3).
    let css = format!(
        "{}.stage,.stage .flabel{{cursor:image-set(url(data:image/png;base64,{}) 2x) 4 3,default}}",
        include_str!("share.css"),
        crate::render::base64(include_bytes!("../assets/cursor-arrow.png"))
    );
    // Splice in order so user text containing a marker is never substituted twice.
    let mut out = String::new();
    let mut rest = include_str!("share.html");
    for (marker, value) in [
        ("__TITLE__", title.as_str()),
        (
            "__ICON__",
            &crate::render::base64(include_bytes!("../assets/marker.svg")),
        ),
        ("__CSS__", &css),
        ("__TITLE__", &title),
        ("__TITLE__", &title),
        ("__ART__", &art),
        ("__DATA__", &data),
        ("__JS__", include_str!("share.js")),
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

/// The main listener is for this machine only. Browsers don't apply CORS to WebSockets, so without this
/// any page you visit could open `/sync/<file>` and read or rewrite your designs; and a loopback Host
/// stops DNS rebinding. Non-browser clients send no Origin.
fn local_request(h: &HeaderMap) -> bool {
    let host = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let loopback = ["127.0.0.1:", "localhost:", "[::1]:"].iter().any(|p| {
        host.strip_prefix(p)
            .is_some_and(|port| port.parse::<u16>().is_ok())
    });
    loopback
        && h.get(header::ORIGIN)
            .is_none_or(|o| o.to_str().is_ok_and(|o| o == format!("http://{host}")))
}

async fn local_only(req: Request, next: Next) -> Response {
    if !local_request(req.headers()) {
        return (StatusCode::FORBIDDEN, "Local requests only").into_response();
    }
    next.run(req).await
}

pub async fn serve(app: App, addr: String) {
    let router = local_router(app);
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

fn local_router(app: App) -> Router {
    Router::new()
        .route("/sync/{file_id}", get(sync))
        .route("/mcp", axum::routing::any(mcp::handle))
        .route(
            "/mcp/agent/{file_id}",
            axum::routing::any(mcp::handle_agent),
        )
        .route("/files/{file_id}/html/{node_id}", get(export_html))
        .route("/assets/{file_id}/{name}", get(asset))
        .layer(axum::middleware::from_fn(local_only))
        .with_state(app)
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

    /// Status of one raw request to a running main listener.
    fn status(port: u16, path: &str, host: &str, extra: &str) -> u16 {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let close = if extra.contains("Connection:") {
            ""
        } else {
            "Connection: close\r\n"
        };
        write!(
            s,
            "GET {path} HTTP/1.1\r\nHost: {host}\r\n{extra}{close}\r\n"
        )
        .unwrap();
        let mut buf = [0u8; 12];
        s.read_exact(&mut buf).unwrap();
        std::str::from_utf8(&buf[9..12]).unwrap().parse().unwrap()
    }

    #[test]
    fn the_main_listener_refuses_other_sites_and_hosts() {
        let _guard = super::test_data("local-only");
        let rt = tokio::runtime::Runtime::new().unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.spawn(
            async move { axum::serve(listener, super::local_router(super::App::default())).await },
        );
        let local = format!("127.0.0.1:{port}");
        let html = "/files/demo/html/x";
        assert_eq!(status(port, html, &local, ""), 200);
        let same = format!("Origin: http://{local}\r\n");
        assert_eq!(status(port, html, &local, &same), 200, "its own address");
        let evil = "Origin: https://evil.example\r\n";
        assert_eq!(status(port, html, &local, evil), 403);
        assert_eq!(
            status(port, html, &format!("evil.example:{port}"), ""),
            403,
            "DNS rebinding"
        );
        // A cross-site page opening the sync socket is refused before the upgrade.
        let ws = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
        assert_eq!(
            status(port, "/sync/demo", &local, &format!("{ws}{evil}")),
            403
        );
        assert_eq!(status(port, "/sync/demo", &local, ws), 101);
    }

    #[test]
    fn startup_sweeps_unused_images_and_dead_share_links() {
        let _guard = super::test_data("sweep");
        let d = super::data_dir();
        let put = |p: &str, b: &str| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b).unwrap();
        };
        put(
            "a.json",
            r#"{"n":{"styles":{"backgroundImage":"url(/assets/a/11.png)","x":"url(/assets/gone/22.png)"}}}"#,
        );
        put("trash/t.json", r#"{"x":"url(/assets/t/66.png)"}"#);
        put("assets/t/66.png", "used by a file in the trash");
        put("assets/a/11.png", "used");
        put("assets/a/33.png", "removed layer");
        put("assets/gone/22.png", "pasted into a");
        put("assets/gone/44.png", "deleted file");
        put(
            "assets/a/55.png",
            "copied a minute ago, layer since deleted",
        );
        put("shares/a.txt", "token");
        put("shares/gone.txt", "token");
        let month_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86400);
        for p in [
            "assets/a/11.png",
            "assets/a/33.png",
            "assets/gone/22.png",
            "assets/gone/44.png",
            "assets/t/66.png",
        ] {
            let f = std::fs::File::options()
                .write(true)
                .open(d.join(p))
                .unwrap();
            f.set_modified(month_ago).unwrap();
        }
        assert_eq!(super::sweep_unused(), 3);
        for kept in [
            "assets/a/11.png",
            "assets/a/55.png",
            "assets/gone/22.png",
            "assets/t/66.png",
            "shares/a.txt",
        ] {
            assert!(d.join(kept).exists(), "{kept}");
        }
        for gone in ["assets/a/33.png", "assets/gone/44.png", "shares/gone.txt"] {
            assert!(!d.join(gone).exists(), "{gone}");
        }
    }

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
    fn share_comments_only_add_a_checked_comment() {
        let d = crate::doc::welcome_file("design");
        let id = format!("c{}", "0a".repeat(16));
        assert!(super::comment_id(&id));
        for bad in ["", "c", "c/../nodes/hello", &id[1..], &format!("{id}/text")] {
            assert!(!super::comment_id(bad), "{bad}");
        }
        let ok = json!({ "page": "page-1", "x": 10, "y": 20, "text": " Bigger logo? ", "author": "Sam", "node": "hello", "at": 5 });
        let add = |m: &Value| super::share_comment(&d, &id, m);
        let e = add(&ok).unwrap();
        assert_eq!(
            e,
            json!({ "type": "add", "path": format!("/comments/{id}"), "value": {
            "page": "page-1", "x": 10.0, "y": 20.0, "text": "Bigger logo?", "author": "Sam", "node": "hello", "at": 5, "resolved": false } })
        );
        let with = |k: &str, v: Value| {
            let mut m = ok.clone();
            m[k] = v;
            add(&m)
        };
        for (k, v) in [
            ("text", json!("   ")),
            ("text", json!("x".repeat(2001))),
            ("author", json!("")),
            ("author", json!("x".repeat(61))),
            ("author", json!(" you ")),
            ("x", json!("1")),
        ] {
            assert!(with(k, v.clone()).is_none(), "{k} {v}");
        }
        // Extra fields can't widen the edit, and a page deleted since publishing doesn't lose the comment.
        assert_eq!(with("path", json!("/nodes/hello")), Some(e.clone()));
        assert_eq!(with("resolved", json!(true)), Some(e.clone()));
        assert_eq!(with("page", json!("deleted")), Some(e));
    }

    #[test]
    fn the_share_page_has_every_icon_it_names_and_the_editors_layer_icons() {
        let d = crate::doc::welcome_file("design");
        let page = super::share_page(&d);
        let data = page.split_once("id=\"data\"").unwrap().1;
        let data: Value = serde_json::from_str(
            &data[data.find('{').unwrap()..data.find("</script>").unwrap()].replace("\\u003c", "<"),
        )
        .unwrap();
        let icons = data["icons"].as_object().unwrap();
        assert!(
            !["__CSS__", "__ART__", "__DATA__", "__JS__"]
                .iter()
                .any(|m| page.contains(m))
        );
        let src = [include_str!("share.html"), include_str!("share.js")].concat();
        let named = src
            .split(['\'', '"'])
            .skip(1)
            .step_by(2)
            .filter(|w| w.starts_with("mk-") || ["file", "hand", "x", "angle"].contains(w));
        for name in named {
            assert!(icons.contains_key(name), "{name}");
        }
        for n in data["pages"][0]["nodes"].as_array().unwrap() {
            let kind = n["kind"].as_str().unwrap();
            let id = n["id"].as_str().unwrap();
            assert_eq!(
                format!("icons/{kind}.svg"),
                crate::canvas::layer_icon(&d, id)
            );
            assert!(icons.contains_key(kind), "{kind}");
        }
    }
}
