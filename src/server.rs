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
        while let Some(Ok(Message::Text(text))) = stream.next().await {
            if serde_json::from_str::<Value>(&text).is_ok_and(|msg| msg[T].as_u64() == Some(PING)) { let _ = out_tx.send(json!({ T: PONG }).to_string()); }
        }
        app.broadcast(&file_id, client, json!({ T: USER_LEFT, "clientId": client.to_string() }));
        relay.abort(); writer.abort();
    })
}

fn share_page(doc: &Value, token: &str) -> String {
    let pages = doc["pages"].as_array().cloned().unwrap_or_default();
    let mut nav = String::new();
    let mut layers = String::new();
    let mut content = String::new();
    for (i, page) in pages.iter().enumerate() {
        let id = page["id"].as_str().unwrap_or_default();
        let label = page["label"].as_str().unwrap_or("Page");
        nav.push_str(&format!(
            "<button class=page-link onclick=\"showPage({i})\"><span class=page-number>{:02}</span><span>{}</span></button>",
            i + 1,
            crate::draw::esc(label),
        ));
        let layout = crate::render::layout(doc, id);
        let roots = crate::doc::children(doc, id);
        let (w, h) = roots
            .iter()
            .filter_map(|root| layout.rect(root))
            .fold((1.0f32, 1.0f32), |(w, h), r| {
                (w.max(r.max.x), h.max(r.max.y))
            });
        let page_layers = roots
            .iter()
            .flat_map(|root| crate::doc::subtree(doc, root))
            .map(|id| {
                let node = &doc["nodes"][&id];
                format!(
                    "<div class=layer-row><span class=layer-dot></span><span>{}</span></div>",
                    crate::draw::esc(
                        node["label"]
                            .as_str()
                            .or(node["component"].as_str())
                            .unwrap_or("Layer")
                    )
                )
            })
            .collect::<String>();
        layers.push_str(&format!(
            "<div class=layers-page id=layers-{i}>{page_layers}</div>"
        ));
        let art = roots
            .iter()
            .filter_map(|root| {
                let rect = layout.rect(root)?;
                let svg = crate::render::svg(doc, root)?;
                Some(format!(
                    "<div style=\"position:absolute;left:{}px;top:{}px\">{svg}</div>",
                    rect.min.x, rect.min.y
                ))
            })
            .collect::<String>();
        let bg = page["canvasColor"]
            .as_str()
            .and_then(|s| crate::canvas::color(s, &crate::canvas::tokens(doc)))
            .map(crate::canvas::hex)
            .unwrap_or_else(|| "#282828".into());
        content.push_str(&format!(
            "<div class=page id=page-{i}><div class=canvas-frame><div class=canvas style=\"background:{bg};width:{w}px;height:{h}px\">{art}</div></div></div>"
        ));
    }
    if pages.is_empty() {
        content.push_str("<div class=empty>Nothing to show</div>");
    }

    let html = r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>__TITLE__</title>
<style>
*{box-sizing:border-box}:root{color-scheme:dark;font:13px Inter,ui-sans-serif,system-ui,-apple-system,sans-serif;color:#ececec;background:#1d1d1f}
body{margin:0;height:100vh;overflow:hidden}button{font:inherit;color:inherit}
.topbar{height:60px;display:flex;align-items:center;gap:16px;padding:0 20px;border-bottom:1px solid #353537;background:#202022}
.brand{width:28px;height:28px;display:grid;place-items:center;border:1px solid #555;border-radius:7px;color:#f2f2f2;font-size:12px;font-weight:650}
.file{min-width:0;display:flex;flex-direction:column;gap:3px}.file strong{font-size:13px;font-weight:550;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.file small{color:#929295;font-size:11px}.spacer{flex:1}
.toolbar{display:flex;align-items:center;gap:6px}.tool,.mobile-pages{height:30px;min-width:30px;display:inline-flex;align-items:center;justify-content:center;border:1px solid transparent;border-radius:6px;background:transparent;color:#c7c7c9;cursor:pointer}
.tool:hover,.mobile-pages:hover{background:#303033;border-color:#424245}.tool:focus-visible,.page-link:focus-visible,.mobile-pages:focus-visible{outline:2px solid #8ab4ff;outline-offset:2px}
.zoom-label{min-width:42px;text-align:center;color:#b5b5b8;font-size:11px;font-variant-numeric:tabular-nums}.divider{width:1px;height:20px;background:#3b3b3e;margin:0 5px}
.readonly{display:flex;align-items:center;gap:6px;padding:6px 9px;border:1px solid #3b3b3e;border-radius:6px;color:#bababe;font-size:11px;white-space:nowrap}.lock{width:12px;height:12px;border:1.5px solid #a5a5a8;border-radius:3px;position:relative}.lock:before{content:'';position:absolute;width:6px;height:5px;left:1.5px;top:-5px;border:1.5px solid #a5a5a8;border-bottom:0;border-radius:5px 5px 0 0}.mobile-pages{display:none}
.workspace{height:calc(100vh - 60px);display:grid;grid-template-columns:232px minmax(0,1fr)}aside{min-width:0;overflow:auto;padding:20px 12px 24px;border-right:1px solid #353537;background:#202022}
.section-title{display:flex;align-items:center;justify-content:space-between;padding:0 8px;margin:0 0 8px;color:#939397;font-size:10px;font-weight:600;letter-spacing:.04em;text-transform:uppercase}.count{font:10px ui-monospace,monospace;color:#77777c}
.page-list{display:grid;gap:2px;margin-bottom:24px}.page-link{width:100%;height:34px;display:flex;align-items:center;gap:10px;padding:0 9px;border:0;border-radius:5px;background:transparent;text-align:left;color:#c7c7ca;cursor:pointer}.page-link:hover{background:#2c2c2f}.page-link.active{background:#343438;color:#fff}.page-number{color:#85858a;font:10px ui-monospace,monospace}.page-link.active .page-number{color:#b8b8bd}
.layer-row{height:29px;display:flex;align-items:center;gap:9px;padding:0 10px;color:#b5b5b9;font-size:12px}.layer-row span:last-child{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.layer-dot{width:8px;height:8px;flex:none;border:1px solid #78787d;border-radius:2px}
.viewport{position:relative;min-width:0;min-height:0;display:grid;place-items:center;overflow:auto;padding:40px;background-color:#29292b;background-image:radial-gradient(#3b3b3d .7px,transparent .7px);background-size:18px 18px}
.page{display:none;align-items:center;justify-content:center;min-width:100%;min-height:100%}.page.active{display:flex}.canvas-frame{flex:none;position:relative}.canvas{position:relative;transform-origin:top left;box-shadow:0 8px 30px #0005;overflow:hidden}.empty{color:#98989c;font-size:12px}
@media(max-width:700px){.topbar{height:54px;padding:0 12px;gap:8px}.file small{display:none}.workspace{height:calc(100vh - 54px);display:block}aside{position:fixed;z-index:3;left:10px;right:10px;bottom:10px;max-height:42vh;padding:14px 12px;border:1px solid #414145;border-radius:10px;background:#202022;box-shadow:0 8px 30px #0007}aside.closed{display:none}.mobile-pages{display:inline-flex;border-color:#414145;padding:0 7px;font-size:10px;white-space:nowrap}.readonly{padding:5px 6px;font-size:10px}.zoom-label,.divider{display:none}.viewport{height:calc(100vh - 54px);padding:20px 12px 42vh}.page{min-height:100%}}
</style>
<header class="topbar"><div class="brand" aria-hidden="true">M</div><div class="file"><strong>__TITLE__</strong><small>Live preview</small></div><div class="spacer"></div><button class="mobile-pages" onclick="toggleLayers()" aria-label="Toggle pages and layers">Pages</button><div class="toolbar"><button class="tool" onclick="zoomBy(1.1)" aria-label="Zoom in">+</button><span class="zoom-label" id="zoom-label">Fit</span><button class="tool" onclick="zoomBy(.9)" aria-label="Zoom out">−</button><button class="tool" onclick="fit()" aria-label="Fit canvas"><svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M6 2H2v4M10 2h4v4M2 10v4h4m8-4v4h-4"/></svg></button><span class="divider"></span><span class="readonly"><i class="lock"></i>Read only</span></div></header>
<div class="workspace"><aside id="sidebar"><div class="section-title">Pages<span class="count">__PAGE_COUNT__</span></div><nav class="page-list" aria-label="Pages">__NAV__</nav><div class="section-title">Layers<span class="count" id="layer-count"></span></div>__LAYERS__</aside><main class="viewport" id="viewport">__CONTENT__</main></div>
<script>let scale=1,active=0;const pages=[...document.querySelectorAll('.page')];function fit(){const p=pages[active],c=p?.querySelector('.canvas');if(!c)return;const v=document.querySelector('#viewport'),w=parseFloat(c.style.width),h=parseFloat(c.style.height);scale=Math.max(.1,Math.min(1,(v.clientWidth-80)/w,(v.clientHeight-80)/h));applyScale()}function applyScale(){const p=pages[active],c=p?.querySelector('.canvas'),f=p?.querySelector('.canvas-frame');if(!c||!f)return;const w=parseFloat(c.style.width),h=parseFloat(c.style.height);f.style.width=(w*scale)+'px';f.style.height=(h*scale)+'px';c.style.transform='scale('+scale+')';document.querySelector('#zoom-label').textContent=Math.round(scale*100)+'%'}function zoomBy(d){scale=Math.max(.1,Math.min(3,scale*d));applyScale()}function showPage(i){active=i;pages.forEach((p,n)=>p.classList.toggle('active',n===i));document.querySelectorAll('.page-link').forEach((p,n)=>p.classList.toggle('active',n===i));document.querySelectorAll('.layers-page').forEach((p,n)=>p.hidden=n!==i);document.querySelector('#layer-count').textContent=document.querySelector('#layers-'+i)?.children.length||0;fit()}function toggleLayers(){document.querySelector('#sidebar').classList.toggle('closed')}window.addEventListener('resize',fit);showPage(0);new WebSocket('ws'+location.protocol.slice(4)+'//'+location.host+'/share-sync/__TOKEN__').onmessage=e=>{const m=JSON.parse(e.data);if(m['$t']===6||m['$t']===15)location.reload()}</script></html>"#;
    let title = crate::draw::esc(doc["name"].as_str().unwrap_or("Shared design"));
    html.replace("__TITLE__", &title)
        .replace("__PAGE_COUNT__", &format!("{:02}", pages.len()))
        .replace("__NAV__", &nav)
        .replace("__LAYERS__", &layers)
        .replace("__CONTENT__", &content)
        .replace("__TOKEN__", token)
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
        .route("/s/{token}", get(shared))
        .route("/share-sync/{token}", get(shared_sync))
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

/// Share links get a separate LAN listener with only token-scoped, read-only routes.
pub async fn serve_shared(app: App, port: u16) {
    let router = Router::new()
        .route("/s/{token}", get(shared))
        .route("/share-sync/{token}", get(shared_sync))
        .with_state(app);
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
    fn shared_page_renders_pages_and_uses_only_the_read_only_socket() {
        let d = crate::doc::welcome_file("design");
        let page = super::share_page(&d, "secret-token");
        assert!(page.contains("Hello, World"));
        assert!(page.contains("Read only"));
        assert!(page.contains("class=page-link"));
        assert!(page.contains("class=canvas-frame"));
        assert!(page.contains("function fit()"));
        assert!(page.contains("/share-sync/secret-token"));
        assert!(!page.contains("/sync/design"));
    }
}
