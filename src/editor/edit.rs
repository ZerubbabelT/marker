//! Canvas edits that don't depend on the UI toolkit: in-place text editing, resize handles, picking,
//! creating frames, and where a dragged layer lands.
use super::tab::*;
use crate::geom::{Pos2, Rect, Vec2};
use crate::text::{Align, Galley};
use crate::{canvas, doc, rich, server};
use serde_json::{Value, json};

pub fn start_editing(tab: &mut Tab, id: &str) {
    let text = tab.doc["nodes"][id]["textValue"].as_str().unwrap_or("");
    let end = text.chars().count();
    tab.select(Some(id.to_string()));
    tab.editing = Some(TextEditing {
        id: id.to_string(),
        orig: tab.doc.clone(),
        anchor: end,
        caret: end,
    });
}

/// The word around character `i`, or what's between two words.
pub fn word_at(text: &[char], i: usize) -> std::ops::Range<usize> {
    let kind = |c: &char| match c {
        '\n' => 0,
        c if c.is_whitespace() => 1,
        c if c.is_alphanumeric() || *c == '_' => 2,
        _ => 3,
    };
    // At a word's end, that word.
    let on = |i: usize| text.get(i).map(kind).filter(|k| *k >= 2);
    let before = i.checked_sub(1);
    let at = if on(i).is_none() && before.is_some_and(|b| on(b).is_some()) {
        i - 1
    } else {
        i
    };
    let Some(k) = text.get(at).map(kind).filter(|k| *k > 0) else {
        return at.min(text.len())..at.min(text.len());
    };
    let same = |c: &&char| kind(c) == k;
    let start = at - text[..at].iter().rev().take_while(same).count();
    start..at + text[at..].iter().take_while(same).count()
}

/// The text being edited as the canvas draws it, and the screen point it's drawn from.
pub fn editing_text(tab: &Tab) -> Option<(Pos2, std::sync::Arc<Galley>)> {
    let id = tab.editing.as_ref()?.id.as_str();
    let (sc, r, s) = (
        tab.screen_cam?,
        tab.layout.rect(id)?,
        tab.layout.styles(id)?,
    );
    let inner = canvas::content_box(s, r);
    let tokens = canvas::tokens(&tab.doc);
    let g = canvas::galley(
        s,
        &tab.doc["nodes"][id],
        inner.width() + 0.5,
        sc.zoom,
        &tokens,
        1.0,
    );
    let inner = sc.to_screen(inner);
    let x = match g.align {
        Align::Center => inner.center().x,
        Align::Max => inner.right(),
        Align::Min => inner.left(),
    };
    Some((Pos2::new(x, inner.top()), g))
}

/// The caret position at screen point `p` in the text being edited, and whether `p` is inside its layer.
pub fn text_index(tab: &Tab, p: Pos2) -> Option<(usize, bool)> {
    let id = tab.editing.as_ref()?.id.as_str();
    let (at, g) = editing_text(tab)?;
    let sc = tab.screen_cam?;
    let world = tab.layout.xf(id).inverse().apply(sc.world(p));
    let i = g.index_at(Pos2::ZERO + (sc.pos(world) - at));
    let empty = tab.doc["nodes"][id]["textValue"] == "";
    let inside = tab.layout.rect(id).is_some_and(|r| r.contains(world));
    Some((if empty { 0 } else { i }, inside))
}

/// Types `new` over the characters in `range` of the text being edited.
pub fn type_text(tab: &mut Tab, range: std::ops::Range<usize>, new: &str) {
    let Some(e) = &mut tab.editing else { return };
    let node = &mut tab.doc["nodes"][&e.id];
    let mut spans = rich::spans(node);
    e.caret = range.start + new.chars().count();
    e.anchor = e.caret;
    rich::replace(&mut spans, range, new);
    rich::write(node, spans);
    tab.rev += 1;
}

pub fn finish_editing(tab: &mut Tab, srv: &server::App) {
    let Some(e) = tab.editing.take() else { return };
    let now = &tab.doc["nodes"][&e.id];
    if now["textValue"].as_str().unwrap_or("").trim().is_empty() {
        tab.doc = e.orig;
        tab.changed();
        tab.delete(srv, &e.id);
        tab.select(None);
    } else {
        let edits = rich::edits(&e.id, &e.orig["nodes"][&e.id], now);
        tab.commit_from(srv, Some(e.orig), edits);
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
    } else if !tab.lays_out(parent) {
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

/// Where dropping `id` at world point `w` would put it: the deepest flex or grid frame under the
/// pointer (never `id` itself or its descendants) and the sibling index along that frame's main axis.
/// None means "on the canvas": the element becomes a new artboard.
pub fn drop_target(tab: &Tab, id: &str, w: Pos2) -> Option<DropTarget> {
    let path = tab.layout.hit_path(&tab.doc, w);
    let candidates = &path[..path.iter().position(|p| p == id).unwrap_or(path.len())];
    let parent = candidates
        .iter()
        .rev()
        .find(|p| !tab.is_text(p) && tab.lays_out(p))?;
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
    // Several rows: everything in a row above comes first, then what's to the left in this one.
    if crate::grid::is_grid(&s) || row && s.get("flexWrap").is_some_and(|v| v == "wrap") {
        let before = |r: &&Rect| r.max.y < w.y || r.min.y <= w.y && r.center().x < w.x;
        let index = kids.iter().filter(before).count();
        let beside = |r: &Rect, x: f32| (Pos2::new(x, r.min.y), Pos2::new(x, r.max.y));
        let last = index.checked_sub(1).and_then(|i| kids.get(i));
        return Some(DropTarget {
            parent: parent.clone(),
            index,
            line: match (last, kids.get(index)) {
                (Some(a), _) if a.min.y <= w.y && w.y <= a.max.y => beside(a, a.max.x + 2.0),
                (_, Some(b)) => beside(b, b.min.x - 2.0),
                (Some(a), None) => beside(a, a.max.x + 2.0),
                (None, None) => beside(&content, content.min.x),
            },
        });
    }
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
