//! MCP over Streamable HTTP (JSON responses).
//! Tools turn into the same JSON-pointer edits the editor sends, so open tabs update live.
use crate::canvas::PageLayout;
use crate::{doc, html, render, server::App};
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
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn new_id() -> String {
    let ms = crate::server::now_ms();
    format!("mcp-{ms:x}-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed))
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
    let result = match req["method"].as_str().unwrap_or("") {
        "initialize" => Ok(json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "marker", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "Design tool. A file has pages; artboards are Frames whose parent is a page. \
                Nodes are CSS boxes: styles are camelCase CSS properties (numbers become px). \
                Build layouts with flexbox (display:flex, flexDirection, gap, padding, flexWrap, flexGrow, width:'100%') \
                so frames reflow when resized; use position:absolute only for overlapping decoration. \
                Omit fileId to use the file open in the app."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => {
            let mut args = req["params"]["arguments"].clone();
            if !args.is_object() {
                args = json!({});
            }
            if let Some(f) = file.filter(|_| args["fileId"].is_null()) {
                args["fileId"] = json!(f);
            }
            Ok(
                match call(
                    app,
                    from,
                    req["params"]["name"].as_str().unwrap_or(""),
                    &args,
                ) {
                    Ok(content) => {
                        if from == crate::agent::CLIENT {
                            crate::agent::point_at(app, &args, &content);
                        }
                        json!({ "content": content })
                    }
                    Err(e) => {
                        json!({ "content": [{ "type": "text", "text": e }], "isError": true })
                    }
                },
            )
        }
        m => Err(json!({ "code": -32601, "message": format!("Method not found: {m}") })),
    };
    let mut resp = json!({ "jsonrpc": "2.0", "id": id });
    match result {
        Ok(r) => resp["result"] = r,
        Err(e) => resp["error"] = e,
    }
    Json(resp).into_response()
}

pub fn tools() -> Value {
    let file =
        json!({ "type": "string", "description": "File id (default: the file open in the app)" });
    let styles = json!({ "type": "object", "description": "camelCase CSS properties" });
    let ids = json!({ "type": "array", "items": { "type": "string" } });
    let tool = |name: &str, desc: &str, props: Value, req: &[&str]| {
        let mut p = props;
        p["fileId"] = file.clone();
        json!({ "name": name, "description": desc, "inputSchema": { "type": "object", "properties": p, "required": req } })
    };
    json!([
        tool(
            "get_basic_info",
            "List pages and their artboards with sizes.",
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
            "Create a top-level artboard (Frame) on a page (default: the first).",
            json!({ "name": { "type": "string" }, "styles": styles, "pageId": { "type": "string" } }),
            &[]
        ),
        tool(
            "create_node",
            "Append a Frame or Text node to a parent.",
            json!({ "parentId": { "type": "string" }, "component": { "enum": ["Frame", "Text"] }, "styles": styles, "text": { "type": "string" } }),
            &["parentId", "component"]
        ),
        tool(
            "update_styles",
            "Merge styles into nodes. A null value removes the property.",
            json!({ "nodeIds": ids, "styles": styles }),
            &["nodeIds", "styles"]
        ),
        tool(
            "set_text_content",
            "Set a Text node's text.",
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
            "PNG of a node as rendered on the canvas.",
            json!({ "nodeId": { "type": "string" }, "scale": { "type": "number", "description": "Default 1" } }),
            &["nodeId"]
        ),
        tool(
            "write_html",
            "Create nodes from HTML with inline styles (one artboard per top-level element when there is no parentId). \
             Lay out with flexbox (display:flex, gap, padding, flexWrap, flexGrow, width:'100%'), not absolute \
             positions, so the design reflows when its frame is resized.",
            json!({ "html": { "type": "string" }, "parentId": { "type": "string" } }),
            &["html"]
        ),
        tool(
            "duplicate_nodes",
            "Copy nodes (with their subtrees) right after themselves; artboards go beside the original.",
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
            "get_jsx",
            "React JSX with inline styles for a node subtree.",
            json!({ "nodeId": { "type": "string" } }),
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
        return Ok(
            json!([{ "type": "image", "data": render::base64(&png), "mimeType": "image/png" }]),
        );
    }
    call_text(app, from, name, a).map(|t| json!([{ "type": "text", "text": t }]))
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
            .or_insert_with_key(|p| Rc::new(crate::canvas::layout_page(d, p)))
            .clone()
    };

    let edits = match name {
        "get_basic_info" => {
            let pages: Vec<Value> = d["pages"].as_array().into_iter().flatten().map(|p| {
                let pid = p["id"].as_str().unwrap_or("");
                let boards: Vec<Value> = doc::children(&d, pid).iter().map(|c| {
                    let n = &d["nodes"][c];
                    json!({ "id": c, "name": n["label"], "width": n["styles"]["width"], "height": n["styles"]["height"] })
                }).collect();
                json!({ "id": pid, "name": p["label"], "artboards": boards })
            }).collect();
            return Ok(json!({ "fileId": file, "pages": pages }).to_string());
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
            let mut styles = json!({ "left": free_left(&d, &page), "top": 0, "width": 1440, "height": 900,
                "background": "#ffffff", "display": "flex", "flexDirection": "column" });
            merge(&mut styles, &a["styles"]);
            let id = new_id();
            let mut e = doc::add_node_edits(&d, &id, &page, "Frame", styles, None);
            if let Some(label) = a["name"].as_str() {
                e[0]["value"]["label"] = json!(label);
            }
            app.apply_synced(file, from, e);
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
            app.apply_synced(
                file,
                from,
                doc::add_node_edits(&d, &id, &parent, component, styles, text),
            );
            return Ok(format!("Created {component} {id}"));
        }
        "update_styles" => {
            let styles = a["styles"].as_object().ok_or("styles must be an object")?;
            id_list()?.iter().flat_map(|id| styles.iter().map(move |(k, v)| {
                json!({ "type": "add", "path": format!("/nodes/{id}/styles/{}", k.replace('~', "~0").replace('/', "~1")), "value": v })
            })).collect::<Vec<_>>()
        }
        "set_text_content" => {
            let id = node("nodeId")?;
            vec![
                json!({ "type": "add", "path": format!("/nodes/{id}/textValue"), "value": a["text"].as_str().ok_or("text is required")? }),
            ]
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
                let mut left = free_left(&d, &parent);
                for r in &roots {
                    let i = edits
                        .iter()
                        .position(|e| e["path"] == format!("/nodes/{r}"))
                        .unwrap();
                    let st = &mut edits[i]["value"]["styles"];
                    st["left"] = json!(left);
                    st["top"] = json!(0);
                    left += st["width"].as_f64().unwrap_or(1440.0) + 80.0;
                }
            }
            let n = app.apply_synced(file, from, edits);
            return Ok(json!({ "created": roots, "edits": n }).to_string());
        }
        "duplicate_nodes" => {
            let (mut edits, mut created) = (vec![], vec![]);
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
                let first = edits.len();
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
                    edits[first]["value"]["styles"]["left"] = json!((r.right() + 80.0).round());
                }
            }
            let n = app.apply_synced(file, from, edits);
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
                    .and_then(|p| layout.rect(&p))
                    .map_or(crate::geom::Pos2::ZERO, |p| p.min);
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
        "get_jsx" => return Ok(doc::to_jsx(&d, &node("nodeId")?, 0)),
        _ => return Err(format!("Unknown tool {name}")),
    };
    let n = app.apply_synced(file, from, edits);
    Ok(format!("Applied {n} edits"))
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

/// Where a new artboard goes: 80 px to the right of everything on the page.
fn free_left(d: &Value, page: &str) -> f64 {
    doc::children(d, page)
        .iter()
        .filter_map(|c| {
            let s = &d["nodes"][c]["styles"];
            Some(s["left"].as_f64()? + s["width"].as_f64().unwrap_or(1440.0) + 80.0)
        })
        .reduce(f64::max)
        .unwrap_or(0.0)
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
            json!({ "html": "<div data-label='Card' style='width: 300px; padding: 16px; background: #fff'><p style='font-size: 20px'>Hello <b>there</b></p></div>" }),
        );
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
        let jsx = jsx.as_str().unwrap();
        assert!(
            jsx.starts_with("<div style={{ alignItems: \"flex-end\", display: \"flex\""),
            "{jsx}"
        );
        assert!(
            jsx.contains("fontSize: 190")
                && jsx.contains("Hello, World")
                && jsx.contains("height: 34, width: 34 }} />"),
            "{jsx}"
        );
    }
}
