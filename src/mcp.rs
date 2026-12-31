//! MCP over Streamable HTTP (JSON responses).
//! Tools turn into the same JSON-pointer edits the editor sends, so open tabs update live.
use crate::canvas::PageLayout;
use crate::geom::{Pos2, Rect, Vec2};
use crate::{doc, fonts, html, render, rich, server::App};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    rc::Rc,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn new_id() -> String {
    let ms = crate::server::now_ms();
    format!("mcp-{ms:x}-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed))
}

/// What each outside agent works on, by its MCP session.
// ponytail: never cleared, a few bytes per agent until marker closes.
static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(Default::default);
const SESSION: &str = "mcp-session-id";

struct Session {
    file: String,
    /// The file last seen in front, so the agent hears once when that changes.
    front: String,
}

/// The file an outside agent's call is about: the one it names, else the one it has been working on, else the one
/// in front. So it stays on its file while the user, or another agent, opens a different one.
fn file_for(app: &App, session: Option<&str>, args: &Value) -> Result<String, String> {
    if let Some(id) = args["fileId"].as_str() {
        return match crate::server::valid_id(id) && app.exists(id) {
            true => Ok(id.into()),
            false => Err(format!("No file {id}. list_files has the ids.")),
        };
    }
    let sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    let known = session
        .and_then(|s| sessions.get(s))
        .map(|s| s.file.clone());
    Ok(known.unwrap_or_else(crate::server::active_file))
}

/// Remembers the file the agent's call was about. If the user has opened another one meanwhile, returns a note
/// about it: the next task may be for that file.
fn remember(app: &App, session: &str, file: &str) -> Option<String> {
    let front = crate::server::active_file();
    let mut sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    let s = sessions.entry(session.into()).or_insert_with(|| Session {
        file: file.into(),
        front: front.clone(),
    });
    s.file = file.into();
    let moved = s.front != front && front != file;
    s.front = front.clone();
    drop(sessions);
    let name = |f: &str| app.doc(f)["name"].as_str().unwrap_or("").to_string();
    moved.then(|| {
        format!(
            "You're working on \"{}\" ({file}). The user now has \"{}\" ({front}) open. Keep going here, unless \
             they ask about that one: then pass its fileId once to switch.",
            name(file),
            name(&front)
        )
    })
}

pub async fn handle(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: String,
) -> Response {
    respond(&app, method, &headers, &body, 0, None)
}

/// The built-in agent's endpoint: its edits come from the agent's client, and `fileId` defaults to the open file.
pub async fn handle_agent(
    State(app): State<App>,
    Path(file): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: String,
) -> Response {
    respond(
        &app,
        method,
        &headers,
        &body,
        crate::agent::CLIENT,
        Some(&file),
    )
}

fn respond(
    app: &App,
    method: Method,
    headers: &HeaderMap,
    body: &str,
    from: u64,
    file: Option<&str>,
) -> Response {
    // Guards: no browsers (Origin / preflight), no DNS rebinding (Host).
    if method == Method::OPTIONS || headers.contains_key("origin") {
        return (StatusCode::FORBIDDEN, "Browser requests not allowed").into_response();
    }
    let host = headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !(host.starts_with("127.0.0.1:") || host.starts_with("localhost:")) {
        return (StatusCode::FORBIDDEN, "Invalid host").into_response();
    }
    if method != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Ok(req) = serde_json::from_str::<Value>(body) else {
        return Json(
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
        )
        .into_response();
    };
    let Some(id) = req.get("id").cloned() else {
        return StatusCode::ACCEPTED.into_response(); // notification
    };
    let method = req["method"].as_str().unwrap_or("");
    let session = headers.get(SESSION).and_then(|s| s.to_str().ok());
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "marker", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "Design tool. Before you design something new, call get_guide once and follow it. \
                A file has pages; artboards are Frames whose parent is a page. \
                Nodes are CSS boxes: styles are camelCase CSS properties (numbers become px). \
                Build layouts with flexbox (display:flex, flexDirection, gap, padding, flexWrap, flexGrow, width:'100%') \
                and, where things line up in rows and columns, grid (display:grid, gridTemplateColumns:'repeat(3, 1fr)', \
                gridColumn:'span 2') so frames reflow when resized; use position:absolute only for overlapping decoration. \
                New artboards get a free place in rows of about four, so don't set their left or top. If you do arrange \
                them, use rows instead of one long line, and check get_basic_info so none overlap. \
                To build a design in a codebase, find it with get_basic_info (or get_selection for what the user has \
                selected), read it with get_screenshot, and work from the code get_jsx gives. \
                Omit fileId to use the file open in the app when you start; you stay on it if the user opens another. \
                To switch, pass a fileId once (list_files has them). If the file is still called Untitled, name it with rename_file."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => {
            let mut tools = tools();
            if file.is_some()
                && let Some(t) = tools.as_array_mut()
            {
                t.retain(|t| t["name"] != "list_files");
            }
            Ok(json!({ "tools": tools }))
        }
        "tools/call" => {
            let mut args = req["params"]["arguments"].clone();
            if !args.is_object() {
                args = json!({});
            }
            let name = req["params"]["name"].as_str().unwrap_or("");
            // The built-in agent can only touch its chat's file.
            let on = match file {
                Some(f) => Ok(f.to_string()),
                None => file_for(app, session, &args),
            };
            let done = on.and_then(|f| {
                args["fileId"] = json!(f);
                let mut content = match name {
                    "list_files" if file.is_none() => list_files(app),
                    _ => call(app, from, name, &args)?,
                };
                if let (None, Some(s)) = (file, session)
                    && let Some(note) = remember(app, s, &f)
                    && let Some(c) = content.as_array_mut()
                {
                    c.push(json!({ "type": "text", "text": note }));
                }
                Ok(content)
            });
            Ok(match done {
                Ok(content) => {
                    if from == crate::agent::CLIENT {
                        crate::agent::point_at(app, &args, &content);
                    }
                    json!({ "content": content })
                }
                Err(e) => {
                    json!({ "content": [{ "type": "text", "text": e }], "isError": true })
                }
            })
        }
        m => Err(json!({ "code": -32601, "message": format!("Method not found: {m}") })),
    };
    let mut resp = json!({ "jsonrpc": "2.0", "id": id });
    match result {
        Ok(r) => resp["result"] = r,
        Err(e) => resp["error"] = e,
    }
    let mut resp = Json(resp).into_response();
    if method == "initialize"
        && file.is_none()
        && let Ok(id) = uuid::Uuid::new_v4().to_string().parse()
    {
        resp.headers_mut().insert(SESSION, id);
    }
    resp
}

/// Every file, the last edited first, and which one is in front.
fn list_files(app: &App) -> Value {
    let front = crate::server::active_file();
    let mut ids = crate::server::list_files();
    // A new file isn't on disk until its first edit.
    if !ids.contains(&front) && app.exists(&front) {
        ids.insert(0, front.clone());
    }
    let files: Vec<Value> = ids
        .iter()
        .map(|id| json!({ "fileId": id, "name": app.doc(id)["name"], "open": *id == front, "edited": crate::server::ago(id, false) }))
        .collect();
    json!([{ "type": "text", "text": json!(files).to_string() }])
}

pub fn tools() -> Value {
    let file =
        json!({ "type": "string", "description": "File id (default: the file you're working on)" });
    let styles = json!({ "type": "object", "description": "camelCase CSS properties" });
    let ids = json!({ "type": "array", "items": { "type": "string" } });
    // Asked for with the design: reminded to use rename_file, agents often don't.
    let file_name = json!({ "type": "string", "description": "What the whole file is about, in a few words. Names it if it's still Untitled; ignored if it has a name" });
    let tool = |name: &str, desc: &str, props: Value, req: &[&str]| {
        let mut p = props;
        p["fileId"] = file.clone();
        json!({ "name": name, "description": desc, "inputSchema": { "type": "object", "properties": p, "required": req } })
    };
    json!([
        { "name": "list_files", "description": "The user's files: id, name, when each was edited, and which is open in the app.",
          "inputSchema": { "type": "object", "properties": {} } },
        { "name": "get_guide", "description": "How to make a design in marker that looks good: read it once before your first one.",
          "inputSchema": { "type": "object", "properties": {} } },
        tool(
            "get_basic_info",
            "The file's name, its pages and their artboards with sizes and places, and the style it has so far: fonts, \
             sizes, colors, corner radii and tokens, most used first.",
            json!({}),
            &[]
        ),
        tool(
            "get_tree_summary",
            "Indented tree of a node (or whole page).",
            json!({ "nodeId": { "type": "string" } }),
            &[]
        ),
        tool(
            "get_html",
            "HTML/CSS for a node subtree.",
            json!({ "nodeId": { "type": "string" } }),
            &["nodeId"]
        ),
        tool(
            "create_artboard",
            "Create a top-level artboard (Frame) on a page (default: the first). Leave out left and top: marker puts it in the next free place, in rows.",
            json!({ "name": { "type": "string" }, "styles": styles, "pageId": { "type": "string" }, "fileName": file_name }),
            &["fileName"]
        ),
        tool(
            "create_node",
            "Append a Frame or Text node to a parent.",
            json!({ "parentId": { "type": "string" }, "component": { "enum": ["Frame", "Text"] }, "styles": styles, "text": { "type": "string" } }),
            &["parentId", "component"]
        ),
        tool(
            "update_styles",
            "Merge styles into nodes. A null value removes the property. A text style on a Frame (fontFamily, color…) \
             reaches the texts in it that don't have their own.",
            json!({ "nodeIds": ids, "styles": styles, "words": { "type": "string", "description": "Style only these words of a Text node" } }),
            &["nodeIds", "styles"]
        ),
        tool(
            "set_text_content",
            "Set a Text node's text. Words that stay keep their own style.",
            json!({ "nodeId": { "type": "string" }, "text": { "type": "string" } }),
            &["nodeId", "text"]
        ),
        tool(
            "delete_nodes",
            "Delete nodes and their subtrees.",
            json!({ "nodeIds": ids }),
            &["nodeIds"]
        ),
        tool(
            "get_screenshot",
            "PNG of a node as rendered on the canvas, with what looks wrong in it: cut off, overlapping or hard to read text.",
            json!({ "nodeId": { "type": "string" }, "scale": { "type": "number", "description": "Default 1" } }),
            &["nodeId"]
        ),
        tool(
            "write_html",
            "Create nodes from HTML with inline styles (one artboard per top-level element when there is no parentId). \
             Lay out with flexbox (display:flex, gap, padding, margin, flexWrap, flex:1, width:'100%', maxWidth), and \
             with grid (grid-template-columns, grid-column:span 2, grid-template-areas…) where things line up in rows \
             and columns, not with absolute positions, so the design reflows when its frame is resized. Icons and drawings are \
             inline <svg> (currentColor works), photos are <img src='https://…'> (PNG or JPG). Words in a \
             sentence can have their own text styles with <span style>, <b>, <i>, <u> or <s>: that stays one text \
             layer. fontFamily can be any Google font \
             (or one installed here), also italic: pick one that suits the design.",
            json!({ "html": { "type": "string" }, "parentId": { "type": "string" }, "fileName": file_name }),
            &["html", "fileName"]
        ),
        tool(
            "duplicate_nodes",
            "Copy nodes (with their subtrees) right after themselves; artboards go beside the original, or in the next free place.",
            json!({ "nodeIds": ids }),
            &["nodeIds"]
        ),
        tool(
            "move_nodes",
            "Move nodes into a parent at an index (default: the end).",
            json!({ "nodeIds": ids, "parentId": { "type": "string" }, "index": { "type": "integer" } }),
            &["nodeIds", "parentId"]
        ),
        tool(
            "rename_nodes",
            "Rename nodes (their layer names).",
            json!({ "updates": { "type": "array", "items": { "type": "object", "properties": { "nodeId": { "type": "string" }, "name": { "type": "string" } } } } }),
            &["updates"]
        ),
        tool(
            "rename_file",
            "Name the file after what's being designed, in a few words. Keep a name it already has unless asked to change it.",
            json!({ "name": { "type": "string" } }),
            &["name"]
        ),
        tool(
            "find_nodes",
            "Find nodes whose name or text contains `query` (case-insensitive), optionally of one component type.",
            json!({ "query": { "type": "string" }, "component": { "type": "string" } }),
            &[]
        ),
        tool(
            "list_comment_threads",
            "Comments people left on the file: id, text, page, the node it's on (if any), resolved. Address open ones, then resolve them.",
            json!({ "includeResolved": { "type": "boolean" } }),
            &[]
        ),
        tool(
            "set_comment_thread_status",
            "Resolve (or reopen) a comment once you've addressed it.",
            json!({ "threadId": { "type": "string" }, "resolved": { "type": "boolean" } }),
            &["threadId", "resolved"]
        ),
        tool(
            "get_selection",
            "The layers selected in the desktop app.",
            json!({}),
            &[]
        ),
        tool(
            "get_computed_styles",
            "Laid-out box (x/y relative to the parent, width, height) and resolved styles per node.",
            json!({ "nodeIds": ids }),
            &["nodeIds"]
        ),
        tool(
            "get_font_info",
            "Whether fonts can be used, by family name: any Google font, or one installed here. Lists each one's weights.",
            json!({ "familyNames": { "type": "array", "items": { "type": "string" } } }),
            &["familyNames"]
        ),
        tool(
            "get_jsx",
            "A design as code for the user's codebase: a React module of a node and all in it, with Tailwind classes \
             (or inline styles, for a project without Tailwind), and the theme colors, fonts and pictures it needs. \
             Sizes, colors and icons are exact, so work from this, not from a screenshot.",
            json!({ "nodeId": { "type": "string" }, "styles": { "enum": ["tailwind", "inline"], "description": "Default tailwind" } }),
            &["nodeId"]
        ),
    ])
}

/// MCP tool result content: text for most tools, an image for get_screenshot.
/// `from` is the client the edits come from (0 = an MCP agent; the built-in agent has its own).
pub fn call(app: &App, from: u64, name: &str, a: &Value) -> Result<Value, String> {
    if name == "get_screenshot" {
        let d = open(app, a)?.1;
        let id = a["nodeId"]
            .as_str()
            .filter(|id| d["nodes"].get(*id).is_some())
            .ok_or("No such nodeId")?;
        let scale = a["scale"].as_f64().unwrap_or(1.0).clamp(0.05, 8.0) as f32;
        let png = render::screenshot(&d, id, scale, 4096.0).ok_or("Node is not on a page")?;
        let mut content =
            vec![json!({ "type": "image", "data": render::base64(&png), "mimeType": "image/png" })];
        let sub = doc::subtree(&d, id);
        let found = artboard_of(&d, id).map(|root| crate::check::problems(&d, &root));
        let here = found.into_iter().flatten();
        let here = here.filter(|((id, kind), _)| *kind == "ignored" || sub.contains(id));
        content.extend(crate::check::note(here.map(|p| p.1).collect()).map(text));
        let used = d["nodes"].to_string();
        for f in fonts::failed().iter().filter(|f| used.contains(f.family)) {
            content.push(text(format!(
                "{} {} couldn't be downloaded just now, so that text shows in another weight or font. Keep it: marker tries again.",
                f.family, f.weight
            )));
        }
        return Ok(json!(content));
    }
    if name == "get_jsx" {
        let d = open(app, a)?.1;
        let id = a["nodeId"].as_str().unwrap_or("");
        if d["nodes"].get(id).is_none() {
            return Err(format!("No node {id}"));
        }
        let code = crate::code::react(&d, id, a["styles"] != "inline");
        return Ok(json!([
            text(code.module),
            text(format!("{}{IN_A_PROJECT}", code.needs))
        ]));
    }
    if name == "get_guide" {
        return Ok(json!([text(GUIDE.into())]));
    }
    let styling = matches!(name, "create_node" | "write_html" | "update_styles");
    let missing = |a: &Value| open(app, a).map(|(_, d)| missing_fonts(&d));
    let before = styling.then(|| missing(a)).transpose()?;
    let drawing = styling || matches!(name, "set_text_content" | "move_nodes");
    let was = drawing.then(|| open(app, a)).transpose()?;
    let done = call_text(app, from, name, a)?;
    let mut content = vec![text(done.clone())];
    if let Some((file, was)) = was {
        let (edits, failed) = crate::images::fetch(&file, &open(app, a)?.1, &a.to_string());
        if !edits.is_empty() {
            app.apply_synced(&file, from, edits);
        }
        content.extend(failed.into_iter().map(text));
        let now = open(app, a)?.1;
        let new = touched(&now, a, &done).into_iter().flat_map(|root| {
            let old = crate::check::problems(&was, &root);
            let new = crate::check::problems(&now, &root).into_iter();
            new.filter(move |(k, _)| !old.contains_key(k))
        });
        content.extend(crate::check::note(new.map(|p| p.1).collect()).map(text));
    }
    if let Some(before) = before {
        for (name, shown) in missing(a)?.difference(&before) {
            let note = format!(
                "There's no font called {name}, so that text shows in {shown}. Any Google font works, and the ones installed here: check a name with get_font_info."
            );
            content.push(text(note));
        }
    }
    if matches!(name, "create_artboard" | "create_node" | "write_html") {
        let (file, d) = open(app, a)?;
        if d["name"] == doc::UNTITLED {
            if let Some(name) = clean_name(&a["fileName"]) {
                app.apply(&file, from, &[doc_name(&name)]);
            } else {
                let hint = "This file is still called Untitled. Name it after what you're designing with rename_file.";
                content.push(text(hint.into()));
            }
        }
    }
    Ok(json!(content))
}

/// How to design in marker, for `get_guide` and the built-in agent.
pub const GUIDE: &str = include_str!("../assets/design-guide.md");

/// What an agent does with a design's code.
const IN_A_PROJECT: &str = "To put this in the project: follow how its code is written. Use its own components, \
    theme colors and fonts where they match, and real tags (button, a, h1, ul). Turn layers that repeat into one \
    component and a list of data. The outermost width and height are the artboard's: let the page fill its window, \
    and make it work on narrower ones. Keep every other size, space and color as it is here. Then compare the page \
    with get_screenshot of the design.";

fn text(t: String) -> Value {
    json!({ "type": "text", "text": t })
}

/// The top-level layer `id` is in.
fn artboard_of(d: &Value, id: &str) -> Option<String> {
    d["nodes"].get(id)?;
    let mut at = id.to_string();
    while let Some(p) = crate::canvas::parent_of(d, &at).filter(|p| d["nodes"].get(p).is_some()) {
        at = p;
    }
    Some(at)
}

/// The artboards a call changed: those of the layers it names, and of the ones it says it made.
fn touched(d: &Value, a: &Value, done: &str) -> std::collections::BTreeSet<String> {
    let made: Value = serde_json::from_str(done).unwrap_or_default();
    let lists = [&a["nodeIds"], &made["created"]].map(|l| l.as_array().into_iter().flatten());
    let ids = lists
        .into_iter()
        .flatten()
        .chain([&a["nodeId"], &a["parentId"]]);
    ids.filter_map(|id| artboard_of(d, id.as_str()?)).collect()
}

/// Fonts the file asks for that can't be had, and what's shown instead.
fn missing_fonts(d: &Value) -> std::collections::BTreeSet<(String, &'static str)> {
    let tokens = crate::canvas::tokens(d);
    let nodes = d["nodes"].as_object().into_iter().flatten();
    nodes
        .flat_map(|(id, n)| {
            let runs = rich::spans(n).into_iter().map(|r| r.styles);
            runs.chain([crate::canvas::styles(d, id)])
        })
        .filter_map(|s| {
            let s = crate::canvas::resolve(s, &tokens);
            let list = s.get("fontFamily")?.as_str()?;
            let first = list.split(',').next()?.trim().trim_matches(['"', '\'']);
            (fonts::family(first).is_none() && !first.is_empty())
                .then(|| (first.to_string(), fonts::pick(list).name.as_str()))
        })
        .collect()
}

fn doc_name(name: &str) -> Value {
    json!({ "type": "add", "path": "/name", "value": name })
}

/// A file name on one line, None if there's nothing in it.
fn clean_name(v: &Value) -> Option<String> {
    let words: Vec<&str> = v.as_str()?.split_whitespace().collect();
    Some(words.join(" ")).filter(|n| !n.is_empty())
}

/// The file a call is about, and its document.
fn open(app: &App, a: &Value) -> Result<(String, Value), String> {
    let file = a["fileId"]
        .as_str()
        .map_or_else(crate::server::active_file, String::from);
    if !crate::server::valid_id(&file) {
        return Err("Invalid fileId".into());
    }
    if let Some(why) = app.problem(&file) {
        return Err(why);
    }
    let d = app.doc(&file);
    Ok((file, d))
}

fn call_text(app: &App, from: u64, name: &str, a: &Value) -> Result<String, String> {
    // One call at a time: each works out its edits from the document it reads here, so two at once
    // would give their layers the same place.
    static BUSY: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let (file, d) = &open(app, a)?;
    let is_page = |id: &str| {
        let mut pages = d["pages"].as_array().into_iter().flatten();
        pages.any(|p| p["id"] == id)
    };
    let node = |key: &str| -> Result<String, String> {
        let id = a[key].as_str().ok_or(format!("{key} is required"))?;
        d["nodes"]
            .get(id)
            .map(|_| id.to_string())
            .ok_or(format!("No node {id}"))
    };
    // A node or a page.
    let place = |key: &str| match a[key].as_str() {
        Some(id) if is_page(id) => Ok(id.to_string()),
        _ => node(key),
    };
    let id_list = || -> Result<Vec<String>, String> {
        let mut ids: Vec<String> = vec![];
        for v in a["nodeIds"].as_array().ok_or("nodeIds must be an array")? {
            let id = v.as_str().ok_or("nodeIds must be strings")?;
            if d["nodes"].get(id).is_none() {
                return Err(format!("No node {id}"));
            }
            if !ids.iter().any(|x| x == id) {
                ids.push(id.to_string());
            }
        }
        Ok(ids)
    };
    let page = d["pages"][0]["id"].as_str().unwrap_or("").to_string();
    // Each page is laid out once, when a node on it is first asked for.
    let mut layouts = HashMap::new();
    let mut layout_of = |id: &str| -> Rc<PageLayout> {
        let page = render::page_of(d, id);
        let laid_out = layouts.entry(page);
        laid_out
            .or_insert_with_key(|p| Rc::new(fonts::settled(|| crate::canvas::layout_page(d, p))))
            .clone()
    };

    let apply = |mut edits: Vec<Value>| {
        crate::images::keep(file, d, &mut edits);
        app.apply_synced(file, from, edits)
    };

    let edits = match name {
        "get_basic_info" => {
            let pages: Vec<Value> = d["pages"].as_array().into_iter().flatten().map(|p| {
                let pid = p["id"].as_str().unwrap_or("");
                let boards: Vec<Value> = doc::children(&d, pid).iter().map(|c| {
                    let n = &d["nodes"][c];
                    let mut board = json!({ "id": c, "name": n["label"], "width": n["styles"]["width"], "height": n["styles"]["height"] });
                    if let Some(r) = layout_of(c).rect(c) {
                        board["left"] = json!(r.left().round());
                        board["top"] = json!(r.top().round());
                    }
                    board
                }).collect();
                json!({ "id": pid, "name": p["label"], "artboards": boards })
            }).collect();
            let mut info = json!({ "fileId": file, "name": d["name"], "pages": pages });
            if let Some(style) = crate::check::style(d) {
                info["style"] = style;
            }
            return Ok(info.to_string());
        }
        "get_tree_summary" => {
            let root = a["nodeId"]
                .as_str()
                .map(|_| place("nodeId"))
                .transpose()?
                .unwrap_or(page);
            let mut out = String::new();
            tree(&d, &root, 0, &mut out);
            return Ok(out);
        }
        "get_html" => return Ok(doc::to_html(&d, &node("nodeId")?)),
        "create_artboard" => {
            let page = match a["pageId"].as_str() {
                Some(id) if is_page(id) => id.to_string(),
                Some(id) => return Err(format!("No page {id}")),
                None => page,
            };
            let mut styles = json!({ "width": 1440, "height": 900,
                "background": "#ffffff", "display": "flex", "flexDirection": "column" });
            merge(&mut styles, &a["styles"]);
            let id = new_id();
            let mut e = doc::add_node_edits(&d, &id, &page, "Frame", styles, None);
            if let Some(label) = a["name"].as_str() {
                e[0]["value"]["label"] = json!(label);
            }
            let at = &e[0]["value"]["styles"];
            let at = at["left"].as_f64().zip(at["top"].as_f64());
            let at = at.map(|(x, y)| Pos2::new(x as f32, y as f32));
            place_artboards(&d, &page, &mut e, &[(id.clone(), at)]);
            apply(e);
            return Ok(format!("Created artboard {id}"));
        }
        "create_node" => {
            let parent = place("parentId")?;
            let component = a["component"]
                .as_str()
                .filter(|c| matches!(*c, "Frame" | "Text"))
                .ok_or("component must be Frame or Text")?;
            let text = (component == "Text").then(|| a["text"].as_str().unwrap_or(""));
            let styles = if a["styles"].is_object() {
                a["styles"].clone()
            } else {
                json!({})
            };
            let id = new_id();
            apply(doc::add_node_edits(
                &d, &id, &parent, component, styles, text,
            ));
            return Ok(format!("Created {component} {id}"));
        }
        "update_styles" => {
            let styles = a["styles"].as_object().ok_or("styles must be an object")?;
            if let Some(words) = a["words"].as_str().filter(|w| !w.is_empty()) {
                let mut edits = vec![];
                for id in id_list()? {
                    edits.extend(style_words(&d, &id, words, styles)?);
                }
                edits
            } else {
                let mut edits = vec![];
                for id in id_list()? {
                    for (k, v) in styles {
                        let key = k.replace('~', "~0").replace('/', "~1");
                        let mut on = vec![id.clone()];
                        if html::INHERITED.contains(&k.as_str()) && !v.is_null() {
                            on.extend(inheriting(d, &id, k));
                        }
                        edits.extend(on.iter().map(|id| {
                            json!({ "type": "add", "path": format!("/nodes/{id}/styles/{key}"), "value": v })
                        }));
                    }
                }
                edits
            }
        }
        "set_text_content" => {
            let id = node("nodeId")?;
            let was = &d["nodes"][&id];
            let (mut now, mut spans) = (was.clone(), rich::spans(was));
            rich::retext(&mut spans, a["text"].as_str().ok_or("text is required")?);
            rich::write(&mut now, spans);
            rich::edits(&id, was, &now)
        }
        "delete_nodes" => id_list()?
            .iter()
            .flat_map(|id| doc::remove_node_edits(&d, id))
            .collect(),
        "write_html" => {
            let parent = match a["parentId"].as_str() {
                Some(_) => place("parentId")?,
                None => page,
            };
            let tree = html::parse(a["html"].as_str().ok_or("html is required")?);
            let (mut edits, roots) =
                html::to_edits(&d, &tree, &parent, &mut new_id, &html::inline_styles);
            if roots.is_empty() {
                return Err("No elements in html".into());
            }
            if is_page(&parent) {
                let new: Vec<_> = roots.iter().map(|r| (r.clone(), None)).collect();
                place_artboards(&d, &parent, &mut edits, &new);
            }
            let n = apply(edits);
            return Ok(json!({ "created": roots, "edits": n }).to_string());
        }
        "duplicate_nodes" => {
            let (mut edits, mut created) = (vec![], vec![]);
            let mut boards: HashMap<String, Vec<_>> = HashMap::new();
            for id in id_list()? {
                let Some(parent) = crate::canvas::parent_of(&d, &id) else {
                    continue;
                };
                let sibs = doc::children(&d, &parent);
                let next = sibs
                    .iter()
                    .position(|s| *s == id)
                    .and_then(|i| sibs.get(i + 1))
                    .and_then(|s| doc::sort_key(&d, s));
                let key = doc::key_between(doc::sort_key(&d, &id).as_deref(), next.as_deref());
                created.push(doc::copy_subtree(
                    &d,
                    &id,
                    &parent,
                    key,
                    &mut new_id,
                    &mut edits,
                ));
                if is_page(&parent)
                    && let Some(r) = layout_of(&id).rect(&id)
                {
                    let beside = Pos2::new((r.right() + GAP).round(), r.top().round());
                    let copy = created.last().unwrap().clone();
                    boards.entry(parent).or_default().push((copy, Some(beside)));
                }
            }
            for (page, new) in boards {
                place_artboards(&d, &page, &mut edits, &new);
            }
            let n = apply(edits);
            return Ok(json!({ "created": created, "edits": n }).to_string());
        }
        "move_nodes" => {
            let parent = a["parentId"]
                .as_str()
                .filter(|p| d["nodes"].get(*p).is_some() || is_page(p))
                .ok_or("No such parentId")?;
            let ids = id_list()?;
            if ids.iter().any(|id| doc::is_inside(&d, id, parent)) {
                return Err("Can't move a node into itself".into());
            }
            let kids: Vec<String> = doc::children(&d, parent)
                .into_iter()
                .filter(|k| !ids.contains(k))
                .collect();
            let at = a["index"]
                .as_u64()
                .map_or(kids.len(), |i| (i as usize).min(kids.len()));
            let mut before = at.checked_sub(1).and_then(|i| doc::sort_key(&d, &kids[i]));
            let after = kids.get(at).and_then(|k| doc::sort_key(&d, k));
            ids.iter().map(|id| {
                let k = doc::key_between(before.as_deref(), after.as_deref());
                before = Some(k.clone());
                json!({ "type": "add", "path": format!("/nodeRelationships/{id}"), "value": format!("{parent}{}{k}", doc::SEP) })
            }).collect()
        }
        "rename_nodes" => {
            let ups = a["updates"].as_array().ok_or("updates must be an array")?;
            let mut edits = vec![];
            for u in ups {
                let id = u["nodeId"]
                    .as_str()
                    .filter(|id| d["nodes"].get(*id).is_some())
                    .ok_or("Each update needs an existing nodeId")?;
                edits.push(json!({ "type": "add", "path": format!("/nodes/{id}/label"), "value": u["name"].as_str().ok_or("Each update needs a name")? }));
            }
            edits
        }
        "rename_file" => {
            vec![doc_name(&clean_name(&a["name"]).ok_or("name is required")?)]
        }
        "find_nodes" => {
            let q = a["query"].as_str().unwrap_or("").to_lowercase();
            let found: Vec<Value> = d["nodes"].as_object().into_iter().flatten().filter(|(_, n)| {
                let hit = |k: &str| n[k].as_str().is_some_and(|s| s.to_lowercase().contains(&q));
                (hit("label") || hit("textValue")) && a["component"].as_str().is_none_or(|c| n["component"] == c)
            }).map(|(id, n)| json!({ "id": id, "name": n["label"], "component": n["component"], "parentId": crate::canvas::parent_of(&d, id),
                "text": n["textValue"].as_str().map(|t| t.chars().take(80).collect::<String>()) })).collect();
            return Ok(Value::Array(found).to_string());
        }
        "list_comment_threads" => {
            let all = a["includeResolved"].as_bool().unwrap_or(false);
            let list: Vec<Value> = d["comments"].as_object().into_iter().flatten()
                .filter(|(_, c)| all || c["resolved"] != true)
                .map(|(id, c)| json!({ "id": id, "text": c["text"], "author": c["author"].as_str().unwrap_or("You"), "pageId": c["page"], "nodeId": c["node"],
                    "nodeName": c["node"].as_str().map(|n| d["nodes"][n]["label"].clone()), "resolved": c["resolved"] }))
                .collect();
            return Ok(json!({ "fileId": file, "threads": list }).to_string());
        }
        "set_comment_thread_status" => {
            let id = a["threadId"]
                .as_str()
                .filter(|id| d["comments"].get(*id).is_some())
                .ok_or("Unknown threadId")?;
            vec![
                json!({ "type": "add", "path": format!("/comments/{id}/resolved"), "value": a["resolved"].as_bool().unwrap_or(true) }),
            ]
        }
        "get_selection" => {
            let sel: Vec<Value> = app.selection(file).iter().filter(|id| d["nodes"].get(id.as_str()).is_some())
                .map(|id| json!({ "id": id, "name": d["nodes"][id]["label"], "component": d["nodes"][id]["component"] })).collect();
            return Ok(json!({ "fileId": file, "nodes": sel }).to_string());
        }
        "get_computed_styles" => {
            let ids = id_list()?;
            let mut out = serde_json::Map::new();
            for id in ids {
                let layout = layout_of(&id);
                let Some(r) = layout.rect(&id) else {
                    out.insert(id, json!({ "visible": false }));
                    continue;
                };
                let base = crate::canvas::parent_of(&d, &id)
                    .map_or(crate::geom::Pos2::ZERO, |p| layout.inside(&p));
                let mut s = Value::Object(layout.styles(&id).cloned().unwrap_or_default());
                for (k, v) in [
                    ("x", r.min.x - base.x),
                    ("y", r.min.y - base.y),
                    ("width", r.width()),
                    ("height", r.height()),
                ] {
                    s[k] = json!(v);
                }
                out.insert(id, s);
            }
            return Ok(Value::Object(out).to_string());
        }
        "get_font_info" => {
            let names = a["familyNames"]
                .as_array()
                .ok_or("familyNames must be an array")?;
            let line = |name: &str| {
                let Some(f) = fonts::family(name) else {
                    return format!("{name}: no such font");
                };
                let weights = |italic: bool| {
                    let of = f.styles.iter().filter(|s| s.1 == italic);
                    of.map(|s| s.0.to_string()).collect::<Vec<_>>().join(" ")
                };
                let from = if f.installed {
                    "installed"
                } else {
                    "Google Fonts"
                };
                let slanted = match weights(true) {
                    w if w.is_empty() => "none".to_string(),
                    w => w,
                };
                format!(
                    "{}: {from}. Weights: {}. Italic: {slanted}.",
                    f.name,
                    weights(false)
                )
            };
            let lines: Vec<String> = names.iter().filter_map(|n| n.as_str()).map(line).collect();
            return Ok(lines.join("\n"));
        }
        _ => return Err(format!("Unknown tool {name}")),
    };
    let n = apply(edits);
    Ok(format!("Applied {n} edits"))
}

/// The layers in frame `id` that take its text style `key`, as in CSS: texts that have none, or the one the frame
/// had until now.
fn inheriting(d: &Value, id: &str, key: &str) -> Vec<String> {
    let was = &d["nodes"][id]["styles"][key];
    let mut inside = doc::subtree(d, id);
    inside.retain(|n| {
        let own = &d["nodes"][n]["styles"][key];
        let text = d["nodes"][n]["textValue"].is_string();
        n != id && (own.is_null() && text || !own.is_null() && own == was)
    });
    inside
}

/// Edits that style `words`, everywhere they are in text layer `id`.
fn style_words(
    d: &Value,
    id: &str,
    words: &str,
    styles: &rich::Styles,
) -> Result<Vec<Value>, String> {
    let was = &d["nodes"][id];
    let text = was["textValue"].as_str().unwrap_or("");
    if let Some(k) = styles.keys().find(|k| !rich::KEYS.contains(&k.as_str())) {
        let keys = rich::KEYS.join(", ");
        return Err(format!("Words can't have {k}, only {keys}"));
    }
    let layer = was["styles"].as_object().cloned().unwrap_or_default();
    let (mut now, mut spans) = (was.clone(), rich::spans(was));
    let len = words.chars().count();
    let found: Vec<usize> = text
        .match_indices(words)
        .map(|(b, _)| text[..b].chars().count())
        .collect();
    if found.is_empty() {
        return Err(format!("{id} doesn't have the words \"{words}\""));
    }
    for at in found {
        for (k, v) in styles {
            let v = Some(v.clone()).filter(|v| !v.is_null());
            rich::style(&mut spans, at..at + len, &layer, k, v);
        }
    }
    rich::write(&mut now, spans);
    Ok(rich::edits(id, was, &now))
}

fn merge(into: &mut Value, from: &Value) {
    if let Some(m) = from.as_object() {
        for (k, v) in m {
            into[k] = v.clone();
        }
    }
}

fn tree(d: &Value, id: &str, depth: usize, out: &mut String) {
    let n = &d["nodes"][id];
    if !n.is_null() {
        let text = n["textValue"]
            .as_str()
            .map(|t| format!(" \"{t}\""))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}{} {} [{}]{text}\n",
            "  ".repeat(depth),
            n["component"].as_str().unwrap_or(""),
            n["label"].as_str().unwrap_or(""),
            id
        ));
    }
    for c in doc::children(d, id) {
        tree(d, &c, depth + usize::from(!n.is_null()), out);
    }
}

/// Between artboards in a row.
const GAP: f32 = 80.0;
/// Between rows, with room for the names above them.
const ROW_GAP: f32 = 200.0;

/// Gives the artboards `edits` creates a place: the one asked for if it's free, else the next in the last row,
/// else a new row. So a page fills like a grid, and nothing lands on something else.
fn place_artboards(d: &Value, page: &str, edits: &mut [Value], new: &[(String, Option<Pos2>)]) {
    let mut after = d.clone();
    for e in edits.iter() {
        doc::apply_edit(&mut after, e);
    }
    let layout = fonts::settled(|| crate::canvas::layout_page(&after, page));
    let mut taken: Vec<Rect> = doc::children(d, page)
        .iter()
        .filter_map(|c| layout.rect(c))
        .collect();
    for (id, asked) in new {
        let Some(size) = layout.rect(id).map(|r| r.size()) else {
            continue;
        };
        let free = |at: &Pos2| {
            let r = Rect::from_min_size(*at, size);
            !taken.iter().any(|t| {
                r.left() < t.right()
                    && t.left() < r.right()
                    && r.top() < t.bottom()
                    && t.top() < r.bottom()
            })
        };
        let at = asked
            .filter(free)
            .unwrap_or_else(|| next_spot(&taken, size));
        taken.push(Rect::from_min_size(at, size));
        let path = format!("/nodes/{id}");
        if let Some(e) = edits.iter_mut().find(|e| e["path"] == path) {
            e["value"]["styles"]["left"] = json!(at.x);
            e["value"]["styles"]["top"] = json!(at.y);
        }
    }
}

fn next_spot(taken: &[Rect], size: Vec2) -> Pos2 {
    let Some(last) = taken
        .iter()
        .copied()
        .reduce(|a, b| if b.top() > a.top() { b } else { a })
    else {
        return Pos2::ZERO;
    };
    let start = taken.iter().map(|r| r.left()).fold(f32::MAX, f32::min);
    let bottom = taken.iter().map(|r| r.bottom()).fold(f32::MIN, f32::max);
    // The last row: everything the new one would stand beside.
    let row = taken
        .iter()
        .filter(|r| r.top() < last.top() + size.y && last.top() < r.bottom());
    let left = row.map(|r| r.right()).fold(f32::MIN, f32::max) + GAP;
    // Four of the widest make a row, or as many as fit in what's already there.
    let widest = taken.iter().map(|r| r.width()).fold(size.x, f32::max);
    let end = taken.iter().map(|r| r.right()).fold(f32::MIN, f32::max);
    let end = end.max(start + 4.0 * widest + 3.0 * GAP);
    if left + size.x <= end {
        Pos2::new(left.round(), last.top().round())
    } else {
        Pos2::new(start.round(), (bottom + ROW_GAP).round())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One JSON-RPC request through the real HTTP handler.
    fn rpc(app: &App, method: &str, params: Value) -> Value {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("host", "127.0.0.1:29980".parse().unwrap());
        let body =
            json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }).to_string();
        let resp = rt.block_on(handle(State(app.clone()), Method::POST, headers, body));
        let bytes = rt
            .block_on(axum::body::to_bytes(resp.into_body(), usize::MAX))
            .unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["id"], 7);
        v
    }

    /// Call a tool on file "f" and return its first content item (text parsed as JSON when it is JSON).
    fn tool(app: &App, name: &str, mut args: Value) -> Value {
        args["fileId"] = json!("f");
        let v = rpc(
            app,
            "tools/call",
            json!({ "name": name, "arguments": args }),
        );
        assert!(v["result"]["isError"].is_null(), "{name}: {v}");
        let c = v["result"]["content"][0].clone();
        match c["text"].as_str() {
            Some(t) => serde_json::from_str(t).unwrap_or(json!(t)),
            None => c,
        }
    }

    fn setup(tag: &str) -> (App, crate::server::TestData) {
        let guard = crate::server::test_data(tag);
        let app = App::default();
        let w = doc::welcome_file("f");
        let edits: Vec<Value> = ["nodes", "nodeRelationships", "theme"]
            .iter()
            .map(|k| json!({ "type": "add", "path": format!("/{k}"), "value": w[k] }))
            .collect();
        app.apply("f", 0, &edits);
        (app, guard)
    }

    #[test]
    fn screenshot_tool_returns_a_png() {
        let (app, _g) = setup("mcp-shot");
        let c = tool(
            &app,
            "get_screenshot",
            json!({ "nodeId": "dot", "scale": 2 }),
        );
        assert_eq!(
            (c["type"].as_str(), c["mimeType"].as_str()),
            (Some("image"), Some("image/png"))
        );
        assert!(
            c["data"].as_str().unwrap().starts_with("iVBORw0KGgo"),
            "PNG signature in base64"
        );
        let v = rpc(
            &app,
            "tools/call",
            json!({ "name": "get_screenshot", "arguments": { "fileId": "f", "nodeId": "nope" } }),
        );
        assert_eq!(v["result"]["isError"], true);
    }

    #[test]
    fn write_html_then_find_rename_move_duplicate() {
        let (app, _g) = setup("mcp-html");
        let r = tool(
            &app,
            "write_html",
            json!({ "html": "<div data-label='Card' style='width: 300px; padding: 16px; background: #fff'><p style='font-size: 20px'>Hello <b>there</b></p></div>", "fileName": "Shop" }),
        );
        assert_eq!(app.doc("f")["name"], "Shop", "it was Untitled");
        let none = json!({});
        remember(&app, "agent", "f");
        assert_eq!(file_for(&app, Some("agent"), &none).unwrap(), "f");
        assert!(file_for(&app, None, &json!({ "fileId": "nope" })).is_err());
        let card = r["created"][0].as_str().unwrap().to_string();
        let d = app.doc("f");
        assert_eq!(
            d["nodes"][&card]["styles"]["left"],
            json!(2160.0),
            "beside the existing artboards"
        );
        let text = doc::children(&d, &card)[0].clone();
        assert_eq!(d["nodes"][&text]["textValue"], "Hello there");

        let found = tool(
            &app,
            "find_nodes",
            json!({ "query": "hello", "component": "Text" }),
        );
        let ids: Vec<&str> = found
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|n| n["id"].as_str())
            .collect();
        assert!(
            ids.contains(&text.as_str()) && ids.contains(&"hello-text"),
            "{found}"
        );

        tool(
            &app,
            "rename_nodes",
            json!({ "updates": [{ "nodeId": text, "name": "Greeting" }] }),
        );
        assert_eq!(app.doc("f")["nodes"][&text]["label"], "Greeting");

        tool(&app, "rename_file", json!({ "name": " Shop\n home " }));
        assert_eq!(app.doc("f")["name"], "Shop home");

        tool(
            &app,
            "move_nodes",
            json!({ "nodeIds": [text], "parentId": "hello", "index": 0 }),
        );
        assert_eq!(doc::children(&app.doc("f"), "hello")[0], text);

        let dup = tool(&app, "duplicate_nodes", json!({ "nodeIds": ["dot"] }));
        let copy = dup["created"][0].as_str().unwrap().to_string();
        assert_eq!(
            doc::children(&app.doc("f"), "headline"),
            ["hello-text".to_string(), "dot".into(), copy]
        );
    }

    #[test]
    fn agents_read_and_resolve_comments() {
        let (app, _g) = setup("mcp-comments");
        let c = json!({ "page": "p", "x": 1, "y": 2, "text": "Bigger title", "node": "dot", "at": 1, "resolved": false });
        app.apply(
            "f",
            0,
            &[json!({ "type": "add", "path": "/comments/c1", "value": c })],
        );
        let l = tool(&app, "list_comment_threads", json!({}));
        assert_eq!(l["threads"][0]["text"], "Bigger title");
        assert_eq!(l["threads"][0]["nodeName"], "Dot");
        tool(
            &app,
            "set_comment_thread_status",
            json!({ "threadId": "c1", "resolved": true }),
        );
        assert_eq!(
            tool(&app, "list_comment_threads", json!({}))["threads"],
            json!([])
        );
    }

    #[test]
    fn selection_computed_styles_and_jsx() {
        let (app, _g) = setup("mcp-read");
        app.set_selection("f", vec!["dot".into(), "label".into()]);
        let s = tool(&app, "get_selection", json!({}));
        assert_eq!(
            s["nodes"][0],
            json!({ "id": "dot", "name": "Dot", "component": "Frame" })
        );
        assert_eq!(s["nodes"].as_array().unwrap().len(), 2);

        let c = tool(
            &app,
            "get_computed_styles",
            json!({ "nodeIds": ["hello", "sw-deep"] }),
        );
        assert_eq!(
            (c["hello"]["width"].clone(), c["hello"]["height"].clone()),
            (json!(1440.0), json!(900.0))
        );
        assert_eq!(
            c["sw-deep"]["background"], "#1F3D26",
            "var(--token) resolved"
        );
        assert_eq!(
            (c["sw-deep"]["x"].clone(), c["sw-deep"]["width"].clone()),
            (json!(40.0), json!(480.0)),
            "Fill width computed"
        );

        let jsx = tool(&app, "get_jsx", json!({ "nodeId": "headline" }));
        let code = jsx.as_str().unwrap();
        assert!(
            code.starts_with("export default function Headline() {"),
            "{code}"
        );
        assert!(code.contains("Hello, World"), "{code}");
    }
}
