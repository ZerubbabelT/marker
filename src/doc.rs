//! The document model: a flat `nodes` map plus `nodeRelationships`
//! (childId -> parentId + "\0" + fractional sortKey), edited with JSON-pointer ops.
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub const SEP: char = '\0';

pub fn new_file(id: &str) -> Value {
    json!({
        "id": id,
        "name": "Untitled",
        "pages": [{ "id": "page-1", "label": "Page 1", "canvasColor": "#282828" }],
        "nodes": {},
        "nodeRelationships": {},
        "counter": { "pages": 1, "nodes": 0 },
        "labelCounter": {}
    })
}

/// The edit that undoes `edit` when applied right after it.
pub fn invert(doc: &Value, edit: &Value) -> Value {
    let path = edit["path"].as_str().unwrap_or("");
    let path = if edit["type"] == "splice" {
        &path[..path.rfind('/').unwrap_or(0)]
    } else {
        path
    };
    match doc.pointer(path) {
        Some(old) => json!({ "type": "add", "path": path, "value": old }),
        None => json!({ "type": "remove", "path": path }),
    }
}

/// A starter file, so the first launch shows an example.
pub fn welcome_file(id: &str) -> Value {
    let mut d = new_file(id);
    d["name"] = json!("Nice forest");
    d["theme"] = json!({ "tokens": {
        "color-forest-deep": "#1F3D26", "color-forest-mid": "#4A6C55", "color-forest-light": "#7FA98A" } });
    let mut add = |id: &str,
                   parent: &str,
                   component: &str,
                   label: &str,
                   styles: Value,
                   text: Option<&str>| {
        let mut edits = add_node_edits(&d, id, parent, component, styles, text);
        edits[0]["value"]["label"] = json!(label);
        for e in &edits {
            apply_edit(&mut d, e);
        }
    };
    add(
        "hello",
        "page-1",
        "Frame",
        "Hello World",
        json!({ "left": 0, "top": 0, "width": 1440, "height": 900,
        "background": "#FAFAF9", "display": "flex", "flexDirection": "column", "justifyContent": "center",
        "padding": "0px 120px", "gap": 20 }),
        None,
    );
    add(
        "label",
        "hello",
        "Text",
        "Label",
        json!({ "fontSize": 15, "letterSpacing": "0.08em", "color": "#6B6B6B" }),
        Some("ISSUE NO. 01 — FIRST WORDS"),
    );
    add(
        "headline",
        "hello",
        "Frame",
        "Headline",
        json!({ "display": "flex", "flexDirection": "row", "alignItems": "flex-end",
        "gap": 10, "width": "100%" }),
        None,
    );
    add(
        "hello-text",
        "headline",
        "Text",
        "Hello, World",
        json!({ "fontSize": 190, "fontWeight": 900,
        "letterSpacing": "-0.055em", "lineHeight": 1, "color": "#0A0A0A" }),
        Some("Hello, World"),
    );
    add(
        "dot",
        "headline",
        "Frame",
        "Dot",
        json!({ "width": 34, "height": 34, "borderRadius": 17,
        "background": "#1D4ED8" }),
        None,
    );
    add(
        "swatch",
        "page-1",
        "Frame",
        "Color swatch",
        json!({ "left": 1520, "top": 0, "width": 560,
        "background": "#F4F4EE", "display": "flex", "flexDirection": "column", "padding": 40, "gap": 14 }),
        None,
    );
    add(
        "sw-eyebrow",
        "swatch",
        "Text",
        "Eyebrow",
        json!({ "fontSize": 12, "letterSpacing": "0.1em", "color": "#6B6B6B" }),
        Some("COLOR TOKENS"),
    );
    add(
        "sw-title",
        "swatch",
        "Text",
        "Title",
        json!({ "fontSize": 40, "fontWeight": 600, "letterSpacing": "-0.02em",
        "color": "var(--color-forest-deep)" }),
        Some("Nice forest"),
    );
    add(
        "sw-desc",
        "swatch",
        "Text",
        "Description",
        json!({ "fontSize": 14, "color": "#555555" }),
        Some("Three-step green ramp, dark to light."),
    );
    for (key, name, hex) in [
        ("deep", "Deep", "#1F3D26"),
        ("mid", "Mid", "#4A6C55"),
        ("light", "Light", "#7FA98A"),
    ] {
        add(
            &format!("sw-{key}"),
            "swatch",
            "Frame",
            name,
            json!({ "width": "100%", "height": 110, "borderRadius": 8,
            "background": format!("var(--color-forest-{key})") }),
            None,
        );
        let row = format!("sw-{key}-row");
        add(
            &row,
            "swatch",
            "Frame",
            "Meta",
            json!({ "display": "flex", "flexDirection": "row",
            "justifyContent": "space-between", "width": "100%" }),
            None,
        );
        add(
            &format!("{row}-n"),
            &row,
            "Text",
            "Name",
            json!({ "fontSize": 13, "fontWeight": 600, "color": "#1A1A1A" }),
            Some(name),
        );
        add(
            &format!("{row}-h"),
            &row,
            "Text",
            "Hex",
            json!({ "fontSize": 12, "color": "#8A8A8A" }),
            Some(hex),
        );
    }
    add(
        "sw-usage",
        "swatch",
        "Text",
        "Usage",
        json!({ "fontSize": 13, "lineHeight": 1.5, "color": "#555555" }),
        Some(
            "Deep for body text and primary surfaces, Mid for hover states and secondary surfaces, Light for borders, dividers and muted accents.",
        ),
    );
    d
}

/// Apply one edit, same semantics as the editor's `rA()`.
/// Returns false if the edit didn't apply.
pub fn apply_edit(doc: &mut Value, edit: &Value) -> bool {
    let path = edit["path"].as_str().unwrap_or("");
    let parts: Vec<String> = path
        .trim_start_matches('/')
        .split('/')
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect();
    let (last, parents) = parts.split_last().unwrap();
    match edit["type"].as_str() {
        Some(t @ ("add" | "update")) => {
            let mut cur = doc;
            for (i, key) in parents.iter().enumerate() {
                if child(cur, key).is_none() {
                    if t == "update" {
                        return false;
                    }
                    let next = parts[i + 1].as_str();
                    let fresh = if next == "-" || next.parse::<usize>().is_ok() {
                        json!([])
                    } else {
                        json!({})
                    };
                    set(cur, key, fresh);
                }
                cur = child(cur, key).unwrap();
            }
            set(cur, last, edit["value"].clone())
        }
        Some("remove") => {
            let Some(cur) = walk(doc, parents) else {
                return false;
            };
            match cur {
                Value::Object(m) => m.remove(last).is_some(),
                Value::Array(a) => match last.parse::<usize>() {
                    Ok(i) if i < a.len() => {
                        a.remove(i);
                        true
                    }
                    _ => false,
                },
                _ => false,
            }
        }
        Some("splice") => {
            let Some(Value::Array(a)) = walk(doc, parents) else {
                return false;
            };
            let Ok(start) = last.parse::<usize>() else {
                return false;
            };
            if start > a.len() {
                return false;
            }
            let end = (start + edit["removedCount"].as_u64().unwrap_or(0) as usize).min(a.len());
            let added = edit["added"].as_array().cloned().unwrap_or_default();
            a.splice(start..end, added);
            true
        }
        _ => false,
    }
}

fn child<'a>(v: &'a mut Value, key: &str) -> Option<&'a mut Value> {
    match v {
        Value::Object(m) => m.get_mut(key),
        Value::Array(a) => a.get_mut(key.parse::<usize>().ok()?),
        _ => None,
    }
}

fn walk<'a>(mut v: &'a mut Value, keys: &[String]) -> Option<&'a mut Value> {
    for k in keys {
        v = child(v, k)?;
    }
    Some(v)
}

fn set(v: &mut Value, key: &str, val: Value) -> bool {
    match v {
        Value::Object(m) => {
            m.insert(key.to_string(), val);
            true
        }
        Value::Array(a) if key == "-" || key.parse() == Ok(a.len()) => {
            a.push(val);
            true
        }
        Value::Array(a) => match key.parse::<usize>() {
            Ok(i) if i < a.len() => {
                a[i] = val;
                true
            }
            _ => false,
        },
        _ => false,
    }
}

const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn idx(c: u8) -> usize {
    DIGITS.iter().position(|&d| d == c).unwrap_or(0)
}

/// Fractional index strictly between `a` and `b` (None = open end). Keys never end in '0'.
pub fn key_between(a: Option<&str>, b: Option<&str>) -> String {
    midpoint(a.unwrap_or(""), b)
}

fn midpoint(a: &str, b: Option<&str>) -> String {
    if let Some(b) = b {
        let (ab, bb) = (a.as_bytes(), b.as_bytes());
        let mut n = 0;
        while n < bb.len() && ab.get(n).copied().unwrap_or(b'0') == bb[n] {
            n += 1;
        }
        if n > 0 {
            return format!(
                "{}{}",
                &b[..n],
                midpoint(a.get(n..).unwrap_or(""), Some(&b[n..]))
            );
        }
    }
    let da = a.bytes().next().map(idx).unwrap_or(0);
    let db = b.map(|b| idx(b.as_bytes()[0])).unwrap_or(DIGITS.len());
    if db - da > 1 {
        return (DIGITS[(da + db) / 2] as char).to_string();
    }
    if let Some(b) = b.filter(|b| b.len() > 1) {
        return b[..1].to_string();
    }
    format!(
        "{}{}",
        DIGITS[da] as char,
        midpoint(a.get(1..).unwrap_or(""), None)
    )
}

/// Child ids of `parent`, in sort-key order. Scans every node: walks over the whole tree
/// use `child_index` instead, or they go quadratic (20k nodes took 14 s).
pub fn children(doc: &Value, parent: &str) -> Vec<String> {
    let mut kids: Vec<(&str, &str)> = doc["nodeRelationships"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, rel)| {
            let (p, key) = rel.as_str()?.split_once(SEP)?;
            (p == parent).then_some((key, id.as_str()))
        })
        .collect();
    kids.sort();
    kids.into_iter().map(|(_, id)| id.to_string()).collect()
}

/// Every parent's child ids in sort-key order, built in one pass (parents without children are absent).
pub fn child_index(doc: &Value) -> HashMap<String, Vec<String>> {
    let mut kids: HashMap<String, Vec<(&str, &str)>> = HashMap::new();
    for (id, rel) in doc["nodeRelationships"].as_object().into_iter().flatten() {
        if let Some((p, key)) = rel.as_str().and_then(|r| r.split_once(SEP)) {
            kids.entry(p.to_string()).or_default().push((key, id));
        }
    }
    kids.into_iter()
        .map(|(p, mut v)| {
            v.sort();
            (p, v.into_iter().map(|(_, id)| id.to_string()).collect())
        })
        .collect()
}

/// Edits that append a new node as the last child of `parent`.
pub fn add_node_edits(
    doc: &Value,
    id: &str,
    parent: &str,
    component: &str,
    styles: Value,
    text: Option<&str>,
) -> Vec<Value> {
    let last = children(doc, parent).last().and_then(|c| sort_key(doc, c));
    let key = key_between(last.as_deref(), None);
    let mut node =
        json!({ "id": id, "label": component, "component": component, "styles": styles });
    if let Some(t) = text {
        node["textValue"] = json!(t);
    }
    vec![
        json!({ "type": "add", "path": format!("/nodes/{id}"), "value": node }),
        json!({ "type": "add", "path": format!("/nodeRelationships/{id}"), "value": format!("{parent}{SEP}{key}") }),
    ]
}

/// Edits that copy `id`'s subtree from `src` under `parent` at `sort_key`, with fresh ids. Returns the copy's id.
pub fn copy_subtree(
    src: &Value,
    id: &str,
    parent: &str,
    sort_key: String,
    new_id: &mut dyn FnMut() -> String,
    edits: &mut Vec<Value>,
) -> String {
    let nid = new_id();
    let mut node = src["nodes"][id].clone();
    node["id"] = json!(nid);
    edits.push(json!({ "type": "add", "path": format!("/nodes/{nid}"), "value": node }));
    edits.push(json!({ "type": "add", "path": format!("/nodeRelationships/{nid}"), "value": format!("{parent}{SEP}{sort_key}") }));
    let mut last = None;
    for c in children(src, id) {
        let k = key_between(last.as_deref(), None);
        copy_subtree(src, &c, &nid, k.clone(), new_id, edits);
        last = Some(k);
    }
    nid
}

pub fn sort_key(doc: &Value, id: &str) -> Option<String> {
    Some(
        doc["nodeRelationships"][id]
            .as_str()?
            .split_once(SEP)?
            .1
            .to_string(),
    )
}

/// Edits that remove a node and its whole subtree.
pub fn remove_node_edits(doc: &Value, id: &str) -> Vec<Value> {
    let mut out = vec![];
    for c in children(doc, id) {
        out.extend(remove_node_edits(doc, &c));
    }
    out.push(json!({ "type": "remove", "path": format!("/nodes/{id}") }));
    out.push(json!({ "type": "remove", "path": format!("/nodeRelationships/{id}") }));
    out
}

// ---------- components and instances ----------
//
// A main component is a node with `isComponent: true`. An instance is a linked copy: each of its nodes has a
// `componentId`, the main-component node it mirrors (the instance root points at the main root). `overrides`
// lists what an instance node keeps as its own; everything else follows the main on every commit.

/// Instance fields that can be overridden: text, fill, visibility, lock.
pub const OVERRIDABLE: &[&str] = &[
    "textValue",
    "isVisible",
    "isLocked",
    "styles/background",
    "styles/backgroundImage",
    "styles/color",
];
/// Instance roots keep their own place, size and theme mode.
const ROOT_OWN: &[&str] = &[
    "styles/left",
    "styles/top",
    "styles/position",
    "styles/width",
    "styles/height",
    "themeMode",
];

fn parent(doc: &Value, id: &str) -> Option<String> {
    Some(
        doc["nodeRelationships"][id]
            .as_str()?
            .split_once(SEP)?
            .0
            .to_string(),
    )
}

/// `id` and its descendants, parents first.
pub fn subtree(doc: &Value, id: &str) -> Vec<String> {
    let index = child_index(doc);
    let mut out = vec![id.to_string()];
    let mut i = 0;
    while i < out.len() {
        out.extend(index.get(&out[i]).into_iter().flatten().cloned());
        i += 1;
    }
    out
}

pub fn is_inside(doc: &Value, ancestor: &str, id: &str) -> bool {
    let mut cur = Some(id.to_string());
    while let Some(c) = cur {
        if c == ancestor {
            return true;
        }
        cur = parent(doc, &c);
    }
    false
}

/// Copy `key` ("textValue", "styles/color", ...) from `from` into `to`, removing it when `from` has none.
fn copy_field(from: &Value, to: &mut Value, key: &str) {
    let (obj, k) = match key.split_once('/') {
        Some((a, k)) => (&mut to[a], k),
        None => (to, key),
    };
    let v = from.pointer(&format!("/{key}")).cloned();
    if let Some(m) = obj.as_object_mut() {
        match v {
            Some(v) => m.insert(k.to_string(), v),
            None => m.remove(k),
        };
    } else if let Some(v) = v {
        *obj = json!({ k: v });
    }
}

fn sync_instance(doc: &Value, root: &str, main: &str, out: &mut Vec<Value>) {
    // Instance nodes by the main node they mirror.
    let mut have: Map<String, Value> = subtree(doc, root)
        .into_iter()
        .skip(1)
        .filter_map(|n| {
            Some((
                doc["nodes"][&n]["componentId"].as_str()?.to_string(),
                json!(n),
            ))
        })
        .collect();
    have.insert(main.to_string(), json!(root));
    let mains = subtree(doc, main);
    for m in &mains {
        let id = have
            .get(m)
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("{root}_{m}"));
        have.insert(m.clone(), json!(id));
        let cur = &doc["nodes"][&id];
        let mut want = doc["nodes"][m].clone();
        want["id"] = json!(id);
        want["componentId"] = json!(m);
        want.as_object_mut().map(|o| o.remove("isComponent"));
        let own: Vec<String> = cur["overrides"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        if !own.is_empty() {
            want["overrides"] = json!(own);
        }
        let mut keys: Vec<&str> = own.iter().map(String::as_str).collect();
        if id == root {
            want["label"] = cur["label"].clone();
            keys.extend(ROOT_OWN);
        } else {
            let p = parent(doc, m)
                .and_then(|p| have.get(&p)?.as_str().map(String::from))
                .unwrap_or_default();
            let rel = format!("{p}{SEP}{}", sort_key(doc, m).unwrap_or_default());
            if doc["nodeRelationships"][&id] != rel.as_str() {
                out.push(json!({ "type": "add", "path": format!("/nodeRelationships/{id}"), "value": rel }));
            }
        }
        for k in keys {
            copy_field(cur, &mut want, k);
        }
        if *cur != want {
            out.push(json!({ "type": "add", "path": format!("/nodes/{id}"), "value": want }));
        }
    }
    // Mirrors of nodes the main no longer has.
    for (m, id) in &have {
        let id = id.as_str().unwrap_or("");
        if id != root && !mains.contains(m) && doc["nodes"].get(id).is_some() {
            out.push(json!({ "type": "remove", "path": format!("/nodes/{id}") }));
            out.push(json!({ "type": "remove", "path": format!("/nodeRelationships/{id}") }));
        }
    }
}

/// Edits that make every instance match its main component again, keeping overrides.
/// Runs until stable so instances nested in other components follow too.
pub fn sync_instances(doc: &Value) -> Vec<Value> {
    let mut scratch = doc.clone();
    let mut all = vec![];
    for _ in 0..4 {
        let mut out = vec![];
        let roots: Vec<(String, String)> = scratch["nodes"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, n)| {
                let main = n["componentId"].as_str()?;
                (scratch["nodes"][main]["isComponent"] == true && !is_inside(&scratch, main, id))
                    .then(|| (id.clone(), main.to_string()))
            })
            .collect();
        for (root, main) in roots {
            sync_instance(&scratch, &root, &main, &mut out);
        }
        if out.is_empty() {
            break;
        }
        for e in &out {
            apply_edit(&mut scratch, e);
        }
        all.extend(out);
    }
    all
}

/// `edits` plus what they imply for components: overrides recorded on edited instance nodes,
/// and every instance brought in line with its main.
pub fn with_component_sync(doc: &Value, mut edits: Vec<Value>) -> Vec<Value> {
    let mut own: Map<String, Value> = Map::new();
    for e in &edits {
        let Some((id, key)) = e["path"]
            .as_str()
            .and_then(|p| p.strip_prefix("/nodes/"))
            .and_then(|p| p.split_once('/'))
        else {
            continue;
        };
        if OVERRIDABLE.contains(&key) && doc["nodes"][id]["componentId"].is_string() {
            let list = own
                .entry(id)
                .or_insert_with(|| doc["nodes"][id]["overrides"].clone());
            if !list.is_array() {
                *list = json!([]);
            }
            if !list.as_array().unwrap().iter().any(|k| k == key) {
                list.as_array_mut().unwrap().push(json!(key));
            }
        }
    }
    for (id, list) in own {
        if doc["nodes"][&id]["overrides"] != list {
            edits.push(
                json!({ "type": "add", "path": format!("/nodes/{id}/overrides"), "value": list }),
            );
        }
    }
    let mut scratch = doc.clone();
    for e in &edits {
        apply_edit(&mut scratch, e);
    }
    let sync = sync_instances(&scratch);
    edits.extend(sync);
    edits
}

pub const UNITLESS: &[&str] = &[
    "opacity",
    "scale",
    "zIndex",
    "flexGrow",
    "flexShrink",
    "fontWeight",
    "lineHeight",
    "order",
];

/// A style map in key order. serde_json keeps insertion order when any dependency enables `preserve_order`,
/// so exports sort explicitly to stay the same whatever order the styles were written in.
pub fn sorted(styles: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut v: Vec<_> = styles.iter().collect();
    v.sort_by_key(|(k, _)| *k);
    v
}

pub fn css(styles: &Map<String, Value>) -> String {
    let mut out = String::new();
    for (k, v) in sorted(styles) {
        let val = match v {
            Value::Number(n) if !UNITLESS.contains(&k.as_str()) => format!("{n}px"),
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => continue,
        };
        for c in k.chars() {
            if c.is_ascii_uppercase() {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        }
        out += &format!(":{};", escape(&val));
    }
    out
}

/// Render a node subtree as HTML. Nodes are CSS boxes, so this is close to what the editor shows.
pub fn to_html(doc: &Value, id: &str) -> String {
    let n = &doc["nodes"][id];
    let empty = Map::new();
    let style = css(n["styles"].as_object().unwrap_or(&empty));
    let inner: String = match (n["textValue"].as_str(), n["pathData"].as_str()) {
        (Some(t), _) => escape(t),
        // A Path draws as inline SVG; its fill / stroke styles on the div reach the path by inheritance.
        (_, Some(d)) => format!(
            r#"<svg width="100%" height="100%" viewBox="{}" preserveAspectRatio="none" style="overflow:visible"><path d="{}" vector-effect="non-scaling-stroke"/></svg>"#,
            escape(n["viewBox"].as_str().unwrap_or("")),
            escape(d)
        ),
        _ => children(doc, id).iter().map(|c| to_html(doc, c)).collect(),
    };
    format!(
        r#"<div data-id="{}" data-component="{}" style="{style}">{inner}</div>"#,
        escape(id),
        escape(n["component"].as_str().unwrap_or(""))
    )
}

/// A node subtree as React JSX with inline style objects.
pub fn to_jsx(doc: &Value, id: &str, depth: usize) -> String {
    let n = &doc["nodes"][id];
    let pad = "  ".repeat(depth);
    let style: Vec<String> = n["styles"]
        .as_object()
        .map(sorted)
        .into_iter()
        .flatten()
        .filter(|(_, v)| !v.is_null())
        .map(|(k, v)| format!("{k}: {v}"))
        .collect();
    let attrs = if style.is_empty() {
        String::new()
    } else {
        format!(" style={{{{ {} }}}}", style.join(", "))
    };
    let tag = if n["textValue"].is_string() {
        "p"
    } else {
        "div"
    };
    let inner: Vec<String> = match n["textValue"].as_str() {
        Some(t) if t.chars().any(|c| "{}<>".contains(c)) => {
            vec![format!("{pad}  {{{}}}", json!(t))]
        }
        Some(t) => vec![format!("{pad}  {t}")],
        None => children(doc, id)
            .iter()
            .map(|c| to_jsx(doc, c, depth + 1))
            .collect(),
    };
    if inner.is_empty() {
        format!("{pad}<{tag}{attrs} />")
    } else {
        format!("{pad}<{tag}{attrs}>\n{}\n{pad}</{tag}>", inner.join("\n"))
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_html_escapes_every_value_from_the_file() {
        let mut d = welcome_file("f");
        let bad = r#""><script>alert(1)</script>"#;
        d["nodes"]["hello"]["component"] = json!(bad);
        d["nodes"]["hello"]["styles"]["background"] = json!(bad);
        let html = to_html(&d, "hello");
        assert!(!html.contains("<script>"), "{html}");
        assert!(
            html.contains(r#"data-component="&quot;&gt;&lt;script"#),
            "{html}"
        );
    }

    #[test]
    fn edits_and_tree() {
        let mut d = new_file("f");
        for e in add_node_edits(
            &d.clone(),
            "a",
            "page-1",
            "Frame",
            json!({"width": 100}),
            None,
        ) {
            assert!(apply_edit(&mut d, &e));
        }
        for e in add_node_edits(&d.clone(), "b", "page-1", "Frame", json!({}), None) {
            assert!(apply_edit(&mut d, &e));
        }
        for e in add_node_edits(
            &d.clone(),
            "t",
            "a",
            "Text",
            json!({"color": "red"}),
            Some("hi <3"),
        ) {
            assert!(apply_edit(&mut d, &e));
        }
        assert_eq!(children(&d, "page-1"), ["a", "b"]);
        assert_eq!(
            to_html(&d, "a"),
            r#"<div data-id="a" data-component="Frame" style="width:100px;"><div data-id="t" data-component="Text" style="color:red;">hi &lt;3</div></div>"#
        );

        // update must not create intermediates; add does
        assert!(!apply_edit(
            &mut d,
            &json!({"type":"update","path":"/nodes/zz/styles/x","value":1})
        ));
        assert!(apply_edit(
            &mut d,
            &json!({"type":"update","path":"/nodes/a/styles/height","value":5})
        ));
        assert!(apply_edit(
            &mut d,
            &json!({"type":"add","path":"/x/0","value":1})
        ));
        assert_eq!(d["x"], json!([1]));
        assert!(apply_edit(
            &mut d,
            &json!({"type":"splice","path":"/pages/0","removedCount":1,"added":[{"id":"p2"}]})
        ));
        assert_eq!(d["pages"][0]["id"], "p2");

        for e in remove_node_edits(&d.clone(), "a") {
            assert!(apply_edit(&mut d, &e));
        }
        assert_eq!(children(&d, "page-1"), ["b"]);
        assert!(d["nodes"].get("t").is_none());
    }

    #[test]
    fn child_index_matches_children() {
        let d = welcome_file("w");
        let index = child_index(&d);
        for id in d["nodes"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .chain(["page-1"])
        {
            assert_eq!(
                index.get(id).cloned().unwrap_or_default(),
                children(&d, id),
                "{id}"
            );
        }
        assert!(subtree(&d, "page-1").len() > 5);
    }

    #[test]
    fn invert_undoes() {
        let mut d = welcome_file("w");
        let before = d.clone();
        let edits = [
            json!({"type":"add","path":"/nodes/dot/styles/background","value":"red"}),
            json!({"type":"remove","path":"/nodes/label"}),
            json!({"type":"add","path":"/pages/1","value":{"id":"p2"}}),
            json!({"type":"splice","path":"/pages/0","removedCount":1,"added":[]}),
        ];
        let mut inv: Vec<Value> = edits
            .iter()
            .map(|e| {
                let i = invert(&d, e);
                assert!(apply_edit(&mut d, e));
                i
            })
            .collect();
        inv.reverse();
        for e in &inv {
            assert!(apply_edit(&mut d, e));
        }
        assert_eq!(d, before);
    }

    fn apply_all(d: &mut Value, edits: Vec<Value>) {
        for e in with_component_sync(&d.clone(), edits) {
            apply_edit(d, &e);
        }
    }

    #[test]
    fn instances_follow_their_main_except_overrides() {
        let mut d = new_file("f");
        let mut e = add_node_edits(
            &d,
            "card",
            "page-1",
            "Frame",
            json!({ "width": 200, "background": "#FFF" }),
            None,
        );
        e.extend(add_node_edits(
            &d,
            "title",
            "card",
            "Text",
            json!({ "color": "#000" }),
            Some("Hello"),
        ));
        e.push(json!({ "type": "add", "path": "/nodes/card/isComponent", "value": true }));
        apply_all(&mut d, e);
        // An instance root is enough: sync fills in the rest.
        let mut e = add_node_edits(&d, "i", "page-1", "Frame", json!({ "left": 400 }), None);
        e[0]["value"]["componentId"] = json!("card");
        apply_all(&mut d, e);
        let kids = children(&d, "i");
        assert_eq!(kids, ["i_title"]);
        assert_eq!(d["nodes"]["i_title"]["textValue"], "Hello");
        assert_eq!(
            d["nodes"]["i"]["styles"],
            json!({ "left": 400, "background": "#FFF" }),
            "own place, main's fill; no width (root size is its own)"
        );
        apply_all(
            &mut d,
            vec![json!({ "type": "add", "path": "/nodes/i/themeMode", "value": "dark" })],
        );
        apply_all(
            &mut d,
            vec![json!({ "type": "add", "path": "/nodes/card/themeMode", "value": "light" })],
        );
        assert_eq!(
            d["nodes"]["i"]["themeMode"], "dark",
            "the instance keeps its own mode"
        );

        // Main edits propagate; an instance text edit becomes an override and sticks.
        apply_all(
            &mut d,
            vec![json!({ "type": "add", "path": "/nodes/title/textValue", "value": "Hi" })],
        );
        assert_eq!(d["nodes"]["i_title"]["textValue"], "Hi");
        apply_all(
            &mut d,
            vec![json!({ "type": "add", "path": "/nodes/i_title/textValue", "value": "Mine" })],
        );
        assert_eq!(d["nodes"]["i_title"]["overrides"], json!(["textValue"]));
        apply_all(
            &mut d,
            vec![
                json!({ "type": "add", "path": "/nodes/title/textValue", "value": "Hey" }),
                json!({ "type": "add", "path": "/nodes/title/styles/color", "value": "#F00" }),
            ],
        );
        assert_eq!(d["nodes"]["i_title"]["textValue"], "Mine");
        assert_eq!(d["nodes"]["i_title"]["styles"]["color"], "#F00");
        // New and removed children in the main show up in the instance.
        let mut e = add_node_edits(&d, "sub", "card", "Text", json!({}), Some("Sub"));
        e.extend(remove_node_edits(&d, "title"));
        apply_all(&mut d, e);
        assert_eq!(children(&d, "i"), ["i_sub"]);
        assert!(d["nodes"].get("i_title").is_none());
        // Reset overrides = drop the list; sync restores the main's values.
        apply_all(
            &mut d,
            vec![json!({ "type": "add", "path": "/nodes/i/styles/background", "value": "#000" })],
        );
        assert_eq!(d["nodes"]["i"]["styles"]["background"], "#000");
        apply_all(
            &mut d,
            vec![json!({ "type": "remove", "path": "/nodes/i/overrides" })],
        );
        assert_eq!(d["nodes"]["i"]["styles"]["background"], "#FFF");
        // An instance dropped inside its own main is left alone (no infinite mirror).
        let mut e = add_node_edits(&d, "loop", "card", "Frame", json!({}), None);
        e[0]["value"]["componentId"] = json!("card");
        apply_all(&mut d, e);
        assert!(children(&d, "loop").is_empty());
    }

    #[test]
    fn sort_keys_stay_ordered() {
        let mut keys = vec![key_between(None, None)];
        for _ in 0..200 {
            let k = key_between(Some(keys.last().unwrap()), None);
            keys.push(k);
        }
        for _ in 0..200 {
            let k = key_between(None, Some(&keys[0]));
            keys.insert(0, k);
        }
        for _ in 0..50 {
            let k = key_between(Some(&keys[0]), Some(&keys[1]));
            keys.insert(1, k);
        }
        for w in keys.windows(2) {
            assert!(w[0] < w[1], "{:?} !< {:?}", w[0], w[1]);
            assert!(!w[1].ends_with('0'));
        }
    }
}
