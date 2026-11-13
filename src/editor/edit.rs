//! Canvas edits that don't depend on the UI toolkit: in-place text editing, resize handles, picking,
//! creating frames, and where a dragged layer lands.
use super::tab::*;
use crate::geom::{Pos2, Rect, Vec2};
use crate::{canvas, doc, server};
use serde_json::{Value, json};

pub fn start_editing(tab: &mut Tab, id: &str) {
    let buf = tab.doc["nodes"][id]["textValue"]
        .as_str()
        .unwrap_or("")
        .to_string();
    tab.selection = Some(id.to_string());
    tab.editing = Some(TextEditing {
        id: id.to_string(),
        buf,
        orig: tab.doc.clone(),
    });
}

pub fn finish_editing(tab: &mut Tab, srv: &server::App) {
    let Some(e) = tab.editing.take() else { return };
    if e.buf.trim().is_empty() {
        tab.doc = e.orig;
        tab.changed();
        tab.delete(srv, &e.id);
        tab.selection = None;
    } else {
        let edit =
            json!({ "type": "add", "path": format!("/nodes/{}/textValue", e.id), "value": e.buf });
        tab.commit_from(srv, Some(e.orig), vec![edit]);
    }
}

/// The resize handle of layer `id` under screen point `p`, read in the layer's own turned frame.
pub fn layer_handle_at(tab: &Tab, id: &str, sc: canvas::Cam, p: Pos2) -> Option<(i8, i8)> {
    let r = tab.layout.rect(id)?;
    let local = sc.pos(tab.layout.xf(id).inverse().apply(sc.world(p)));
    handle_at(sc.to_screen(r), local)
}

pub fn handle_at(r: Rect, p: Pos2) -> Option<(i8, i8)> {
    // Grab zones shrink on small elements so their middle still means "move".
    let axis = |v: f32, lo: f32, hi: f32| -> Option<i8> {
        let tol = 6.0f32.min((hi - lo) / 4.0);
        if (v - lo).abs() <= tol {
            Some(-1)
        } else if (v - hi).abs() <= tol {
            Some(1)
        } else if v > lo && v < hi {
            Some(0)
        } else {
            None
        }
    };
    let h = (
        axis(p.x, r.left(), r.right())?,
        axis(p.y, r.top(), r.bottom())?,
    );
    (h != (0, 0)).then_some(h)
}

/// Pick what a click on `path` (root → deepest) selects: siblings of the current selection, else top-level children.
pub fn pick(tab: &Tab, path: &[String], deep: bool) -> Option<String> {
    if deep {
        return path.last().cloned();
    }
    if let Some(parent) = tab
        .selection
        .as_ref()
        .and_then(|s| canvas::parent_of(&tab.doc, s))
        && let Some(i) = path.iter().position(|p| *p == parent)
        && let Some(n) = path.get(i + 1)
    {
        return Some(n.clone());
    }
    path.get(1).or(path.first()).cloned()
}

pub fn create_at(tab: &mut Tab, srv: &server::App, parent: &str, tool: Tool, r: Rect) {
    let mut r = r;
    if r.width() < 3.0 && r.height() < 3.0 {
        r = Rect::from_min_size(
            r.min,
            if tool == Tool::Rect {
                Vec2::splat(100.0)
            } else {
                Vec2::new(400.0, 300.0)
            },
        );
    }
    let root = parent == tab.page;
    let mut styles = json!({ "width": r.width().round(), "height": r.height().round() });
    if root {
        styles["left"] = json!(r.min.x.round());
        styles["top"] = json!(r.min.y.round());
    } else if canvas::styles(&tab.doc, parent)
        .get("display")
        .and_then(|v| v.as_str())
        != Some("flex")
    {
        let base = tab.layout.rect(parent).map_or(Pos2::ZERO, |p| p.min);
        styles["position"] = json!("absolute");
        styles["left"] = json!((r.min.x - base.x).round());
        styles["top"] = json!((r.min.y - base.y).round());
    }
    let (label, extra) = match tool {
        Tool::Rect => ("Rectangle", json!({ "background": "#D9D9D9" })),
        _ if root => (
            "Frame",
            json!({ "background": "#FFFFFF", "display": "flex", "flexDirection": "column" }),
        ),
        _ => (
            "Frame",
            json!({ "background": "#E8E8E8", "display": "flex", "flexDirection": "column" }),
        ),
    };
    for (k, v) in extra.as_object().unwrap() {
        styles[k] = v.clone();
    }
    tab.create(srv, parent, "Frame", label, styles, None);
    tab.tool = Tool::Select;
}

pub struct DropTarget {
    pub parent: String,
    pub index: usize,
    /// Insertion marker, world coordinates.
    pub line: (Pos2, Pos2),
}

/// Where dropping `id` at world point `w` would put it: the deepest flex frame under the pointer
/// (never `id` itself or its descendants) and the sibling index along that frame's main axis.
/// None means "on the canvas": the element becomes a new artboard.
pub fn drop_target(tab: &Tab, id: &str, w: Pos2) -> Option<DropTarget> {
    let path = tab.layout.hit_path(&tab.doc, w);
    let candidates = &path[..path.iter().position(|p| p == id).unwrap_or(path.len())];
    let parent = candidates.iter().rev().find(|p| {
        !tab.is_text(p)
            && canvas::styles(&tab.doc, p)
                .get("display")
                .and_then(|v| v.as_str())
                == Some("flex")
    })?;
    let s = canvas::styles(&tab.doc, parent);
    let row = !matches!(
        s.get("flexDirection").and_then(|v| v.as_str()),
        Some("column" | "column-reverse")
    );
    let pr = tab.layout.rect(parent)?;
    let [pt, pr_, pb, pl] = canvas::padding(&s);
    let content = Rect::from_min_max(pr.min + Vec2::new(pl, pt), pr.max - Vec2::new(pr_, pb));
    let kids: Vec<Rect> = doc::children(&tab.doc, parent)
        .iter()
        .filter(|k| *k != id)
        .filter_map(|k| tab.layout.rect(k))
        .collect();
    let axis = |p: Pos2| if row { p.x } else { p.y };
    let index = kids.iter().filter(|r| axis(r.center()) < axis(w)).count();
    // Marker halfway between neighbours (or at the content edge).
    let at = match (
        index.checked_sub(1).and_then(|i| kids.get(i)),
        kids.get(index),
    ) {
        (Some(a), Some(b)) => (axis(a.max) + axis(b.min)) / 2.0,
        (Some(a), None) => axis(a.max) + 2.0,
        (None, Some(b)) => axis(b.min) - 2.0,
        (None, None) => axis(content.min),
    };
    let line = if row {
        (
            Pos2::new(at, content.top()),
            Pos2::new(at, content.bottom()),
        )
    } else {
        (
            Pos2::new(content.left(), at),
            Pos2::new(content.right(), at),
        )
    };
    Some(DropTarget {
        parent: parent.clone(),
        index,
        line,
    })
}

/// Edits that move `id` to wherever it was dropped.
pub fn drop_edits(tab: &Tab, id: &str, w: Pos2, grab: Vec2) -> Vec<Value> {
    let key = |n: &str| {
        tab.doc["nodeRelationships"][n]
            .as_str()
            .and_then(|r| r.split_once(doc::SEP))
            .map(|r| r.1.to_string())
    };
    let rel = |parent: &str, k: String| json!({ "type": "add", "path": format!("/nodeRelationships/{id}"), "value": format!("{parent}{}{k}", doc::SEP) });
    match drop_target(tab, id, w) {
        Some(t) => {
            let kids: Vec<String> = doc::children(&tab.doc, &t.parent)
                .into_iter()
                .filter(|k| k != id)
                .collect();
            let before = t
                .index
                .checked_sub(1)
                .and_then(|i| kids.get(i))
                .and_then(|k| key(k));
            let after = kids.get(t.index).and_then(|k| key(k));
            let same_spot = canvas::parent_of(&tab.doc, id).as_deref() == Some(t.parent.as_str())
                && doc::children(&tab.doc, &t.parent)
                    .iter()
                    .position(|k| k == id)
                    == Some(t.index);
            if same_spot {
                return vec![];
            }
            vec![rel(
                &t.parent,
                doc::key_between(before.as_deref(), after.as_deref()),
            )]
        }
        None => {
            // Dropped on empty canvas: becomes an artboard where it was released.
            let last = doc::children(&tab.doc, &tab.page)
                .last()
                .and_then(|k| key(k));
            let p = w - grab;
            let path = |k: &str| format!("/nodes/{id}/styles/{k}");
            let mut edits = vec![
                rel(&tab.page, doc::key_between(last.as_deref(), None)),
                json!({ "type": "add", "path": path("left"), "value": p.x.round() }),
                json!({ "type": "add", "path": path("top"), "value": p.y.round() }),
            ];
            if let Some(r) = tab.layout.rect(id) {
                for (k, v) in [("width", r.width()), ("height", r.height())] {
                    if size_mode(canvas::styles(&tab.doc, id).get(k)) == SizeMode::Fill {
                        edits.push(json!({ "type": "add", "path": path(k), "value": v.round() }));
                    }
                }
            }
            if canvas::styles(&tab.doc, id).contains_key("position") {
                edits.push(json!({ "type": "remove", "path": path("position") }));
            }
            edits
        }
    }
}
