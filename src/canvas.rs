//! Lays out a page's CSS-styled nodes with flexbox and grid (taffy) and paints them as `draw` shapes.
//! Nodes are CSS boxes; this renders them natively for the subset of CSS the editor writes.
use crate::doc;
use crate::draw::{CornerRadius, Painter, Shape, Stroke, StrokeKind};
use crate::fonts::Face;
use crate::geom::{Color32, Pos2, Rect, Vec2};
use crate::text::{Align, FontId, Galley, Look};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use taffy::prelude::*;

/// One laid-out node, in world coordinates, in paint order (parents before children).
pub struct Item {
    pub id: String,
    pub rect: Rect,
    pub clip: Rect,
    pub depth: usize,
    pub opacity: f32,
    /// Styles with `var(--token)` resolved for the artboard's theme mode.
    pub styles: Map<String, Value>,
    /// Rotation and flips (CSS `rotate` / `scale`) of this node and its ancestors, in world space.
    /// Layout ignores them, as CSS transforms do; painting and hit-testing apply them.
    pub xf: Xf,
}

/// A 2D affine map: `(a·x + c·y + e, b·x + d·y + f)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Xf {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Default for Xf {
    fn default() -> Self {
        Xf::ID
    }
}

impl Xf {
    pub const ID: Xf = Xf {
        a: 1.,
        b: 0.,
        c: 0.,
        d: 1.,
        e: 0.,
        f: 0.,
    };

    pub fn apply(&self, p: Pos2) -> Pos2 {
        Pos2::new(
            self.a * p.x + self.c * p.y + self.e,
            self.b * p.x + self.d * p.y + self.f,
        )
    }

    /// `self` after `o`: apply `o` first.
    pub fn then(&self, o: &Xf) -> Xf {
        Xf {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }

    pub fn inverse(&self) -> Xf {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-9 {
            return Xf::ID;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Xf {
            a,
            b,
            c,
            d,
            e: -(a * self.e + c * self.f),
            f: -(b * self.e + d * self.f),
        }
    }

    /// Rotation in radians (of the x axis).
    pub fn angle(&self) -> f32 {
        self.b.atan2(self.a)
    }

    /// The same map seen through the camera: screen = cam(self(world)).
    pub fn on_screen(&self, cam: Cam) -> Xf {
        let o = cam.origin;
        Xf {
            e: o.x - (self.a * o.x + self.c * o.y) + cam.zoom * self.e,
            f: o.y - (self.b * o.x + self.d * o.y) + cam.zoom * self.f,
            ..*self
        }
    }

    /// A node's own transform: CSS `rotate` (deg) then `scale` (flips), about its centre.
    pub fn local(s: &Map<String, Value>, rect: Rect) -> Xf {
        let deg = rotate_of(s);
        let (sx, sy) = scale_of(s);
        if deg == 0.0 && sx == 1.0 && sy == 1.0 {
            return Xf::ID;
        }
        let (sin, cos) = deg.to_radians().sin_cos();
        let m = Xf {
            a: cos * sx,
            b: sin * sx,
            c: -sin * sy,
            d: cos * sy,
            e: 0.,
            f: 0.,
        };
        let c = rect.center();
        let moved = m.apply(c);
        Xf {
            e: c.x - moved.x,
            f: c.y - moved.y,
            ..m
        }
    }
}

/// SVG path data through Pen points (anchor, outgoing handle offset), relative to `origin`.
/// Corners give "L"; a point with a handle curves both its segments ("C"), mirrored.
pub fn path_data(pts: &[(Pos2, Vec2)], origin: Pos2, closed: bool) -> String {
    let xy = |p: Pos2| format!("{} {}", fmt2(p.x - origin.x), fmt2(p.y - origin.y));
    let seg = |(a, ha): (Pos2, Vec2), (b, hb): (Pos2, Vec2)| {
        if ha == Vec2::ZERO && hb == Vec2::ZERO {
            format!("L{}", xy(b))
        } else {
            format!("C{} {} {}", xy(a + ha), xy(b - hb), xy(b))
        }
    };
    let Some(&first) = pts.first() else {
        return String::new();
    };
    let mut d = vec![format!("M{}", xy(first.0))];
    d.extend(pts.windows(2).map(|w| seg(w[0], w[1])));
    if closed {
        d.push(seg(*pts.last().unwrap(), first));
        d.push("Z".into());
    }
    d.join(" ")
}

/// One command of editable path data: M / L / C with absolute points (C: two controls, then the end).
#[derive(Clone, Debug, PartialEq)]
pub struct PathCmd {
    pub c: char,
    pub pts: Vec<Pos2>,
}

/// Path data the point editor can work on: M, L, C and Z only (what the Pen tool writes).
pub fn path_cmds(d: &str) -> Option<Vec<PathCmd>> {
    let spaced: String = d
        .chars()
        .flat_map(|c| match c {
            c if c.is_ascii_alphabetic() => vec![' ', c, ' '],
            ',' => vec![' '],
            c => vec![c],
        })
        .collect();
    let mut out: Vec<PathCmd> = vec![];
    let mut nums: Vec<f32> = vec![];
    let mut cmd: Option<char> = None;
    let flush = |cmd: Option<char>, nums: &mut Vec<f32>, out: &mut Vec<PathCmd>| -> Option<()> {
        let Some(c) = cmd else {
            return nums.is_empty().then_some(());
        };
        let per = match c {
            'M' | 'L' => 2,
            'C' => 6,
            'Z' => 0,
            _ => return None,
        };
        if per == 0 {
            out.push(PathCmd { c, pts: vec![] });
            return nums.is_empty().then_some(());
        }
        if nums.is_empty() || !nums.len().is_multiple_of(per) {
            return None;
        }
        for (i, chunk) in nums.chunks(per).enumerate() {
            let c = if c == 'M' && i > 0 { 'L' } else { c };
            out.push(PathCmd {
                c,
                pts: chunk.chunks(2).map(|p| Pos2::new(p[0], p[1])).collect(),
            });
        }
        nums.clear();
        Some(())
    };
    for t in spaced.split_whitespace() {
        if let Some(c) = t.chars().next().filter(|c| c.is_ascii_alphabetic()) {
            flush(cmd, &mut nums, &mut out)?;
            cmd = Some(c);
        } else {
            nums.push(t.parse().ok()?);
        }
    }
    flush(cmd, &mut nums, &mut out)?;
    Some(out)
}

pub fn write_cmds(cmds: &[PathCmd]) -> String {
    cmds.iter()
        .map(|c| {
            let pts: Vec<String> = c
                .pts
                .iter()
                .map(|p| format!("{} {}", fmt2(p.x), fmt2(p.y)))
                .collect();
            format!("{}{}", c.c, pts.join(" "))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Move anchor `k` (the k-th M / L / C end point) by `d`, its curve handles with it. A closing segment
/// that ends where its subpath began moves with that first point.
pub fn move_anchor(cmds: &mut [PathCmd], k: usize, d: Vec2) {
    let anchors: Vec<usize> = (0..cmds.len())
        .filter(|&i| !cmds[i].pts.is_empty())
        .collect();
    let Some(&i) = anchors.get(k) else { return };
    let at = *cmds[i].pts.last().unwrap();
    let mut moved = vec![i];
    if cmds[i].c == 'M' {
        // The segment that closes back onto this point, if any.
        let end = (i + 1..cmds.len()).find(|&j| cmds[j].c == 'M' || cmds[j].c == 'Z');
        if let Some(z) = end.filter(|&z| cmds[z].c == 'Z' && z > i + 1)
            && cmds[z - 1]
                .pts
                .last()
                .is_some_and(|p| (*p - at).length() < 1e-3)
        {
            moved.push(z - 1);
        }
    }
    for j in moved {
        let n = cmds[j].pts.len();
        cmds[j].pts[n - 1] += d;
        if cmds[j].c == 'C' {
            cmds[j].pts[1] += d; // the handle coming in
        }
        if let Some(next) = cmds.get_mut(j + 1).filter(|c| c.c == 'C') {
            next.pts[0] += d; // the handle going out
        }
    }
}

/// A cubic Bézier from `a` to `b` as 16 straight steps (`a` itself excluded).
pub fn cubic(a: Pos2, c1: Pos2, c2: Pos2, b: Pos2) -> impl Iterator<Item = Pos2> {
    (1..=16).map(move |i| {
        let t = i as f32 / 16.0;
        let u = 1.0 - t;
        let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        Pos2::new(
            w[0] * a.x + w[1] * c1.x + w[2] * c2.x + w[3] * b.x,
            w[0] * a.y + w[1] * c1.y + w[2] * c2.y + w[3] * b.y,
        )
    })
}

fn fmt2(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The subpaths of SVG path data, curves flattened: points and whether each closes.
/// ponytail: absolute commands; S / T / A are drawn to their end points.
pub fn path_points(d: &str) -> Vec<(Vec<Pos2>, bool)> {
    let mut out: Vec<(Vec<Pos2>, bool)> = vec![];
    let spaced: String = d
        .chars()
        .flat_map(|c| match c {
            c if c.is_ascii_alphabetic() => vec![' ', c, ' '],
            ',' => vec![' '],
            c => vec![c],
        })
        .collect();
    let mut tokens = spaced
        .split_whitespace()
        .map(String::from)
        .collect::<Vec<_>>()
        .into_iter()
        .peekable();
    let mut cmd = 'M';
    let mut at = Pos2::ZERO;
    let num = |t: &mut std::iter::Peekable<std::vec::IntoIter<String>>| {
        t.next().and_then(|s| s.parse::<f32>().ok())
    };
    while let Some(tok) = tokens.peek().cloned() {
        if let Some(c) = tok.chars().next().filter(|c| c.is_ascii_alphabetic()) {
            tokens.next();
            cmd = c.to_ascii_uppercase();
            if cmd == 'Z' {
                if let Some(last) = out.last_mut() {
                    last.1 = true;
                }
                continue;
            }
        }
        match cmd {
            'M' => {
                let (Some(x), Some(y)) = (num(&mut tokens), num(&mut tokens)) else {
                    break;
                };
                at = Pos2::new(x, y);
                out.push((vec![at], false));
                cmd = 'L';
            }
            'H' => {
                let Some(x) = num(&mut tokens) else { break };
                at.x = x;
                if let Some(l) = out.last_mut() {
                    l.0.push(at)
                }
            }
            'V' => {
                let Some(y) = num(&mut tokens) else { break };
                at.y = y;
                if let Some(l) = out.last_mut() {
                    l.0.push(at)
                }
            }
            _ => {
                // L, and the end point of anything else (C, Q, S, T, A): skip its control values.
                let n = match cmd {
                    'C' => 6,
                    'S' | 'Q' => 4,
                    'A' => 7,
                    _ => 2,
                };
                let vals: Vec<f32> = (0..n).filter_map(|_| num(&mut tokens)).collect();
                if vals.len() < n {
                    break;
                }
                let end = Pos2::new(vals[n - 2], vals[n - 1]);
                if let Some(l) = out.last_mut() {
                    match cmd {
                        'C' => l.0.extend(cubic(
                            at,
                            Pos2::new(vals[0], vals[1]),
                            Pos2::new(vals[2], vals[3]),
                            end,
                        )),
                        'Q' => {
                            // A quadratic as the cubic with the same shape.
                            let q = Pos2::new(vals[0], vals[1]);
                            l.0.extend(cubic(
                                at,
                                at + (q - at) * (2.0 / 3.0),
                                end + (q - end) * (2.0 / 3.0),
                                end,
                            ))
                        }
                        _ => l.0.push(end),
                    }
                }
                at = end;
            }
        }
    }
    out
}

/// CSS `rotate` in degrees: "12deg" (how marker stores it) or a plain number.
pub fn rotate_of(s: &Map<String, Value>) -> f32 {
    match s.get("rotate") {
        Some(Value::String(t)) => t
            .trim()
            .trim_end_matches("deg")
            .trim()
            .parse()
            .unwrap_or(0.0),
        Some(v) => num(v).unwrap_or(0.0),
        None => 0.0,
    }
}

/// CSS `scale`: "-1 1", "-1", or a number.
pub fn scale_of(s: &Map<String, Value>) -> (f32, f32) {
    match s.get("scale") {
        Some(Value::Number(n)) => {
            let v = n.as_f64().unwrap_or(1.0) as f32;
            (v, v)
        }
        Some(Value::String(t)) => {
            let mut it = t.split_whitespace().filter_map(|p| p.parse::<f32>().ok());
            let x = it.next().unwrap_or(1.0);
            (x, it.next().unwrap_or(x))
        }
        _ => (1.0, 1.0),
    }
}

#[derive(Default)]
pub struct PageLayout {
    pub items: Vec<Item>,
    pub index: HashMap<String, usize>,
    preview_offsets: HashMap<String, Vec2>,
    /// The last frame `paint` drew from this layout, replayed while the camera and view stay put (hover, cursor
    /// moves, overlays). Anything that changes the layout drops it; a new layout starts without one.
    frame: std::sync::Mutex<Option<Frame>>,
}

/// A recorded frame: drawn at `origin` over `area`, the view plus half a view of margin on every side, so a
/// scroll that stays inside the margin only shifts it.
struct Frame {
    /// Zoom, view and hidden text: when any changes, the frame is redrawn.
    key: ([u32; 5], Option<String>),
    origin: Vec2,
    area: Rect,
    shapes: Vec<(Rect, Shape)>,
}

impl PageLayout {
    pub fn rect(&self, id: &str) -> Option<Rect> {
        self.index.get(id).map(|&i| self.items[i].rect)
    }

    /// Where `left: 0; top: 0` is in a layer: past its border. The page's own is its origin.
    pub fn inside(&self, id: &str) -> Pos2 {
        self.index.get(id).map_or(Pos2::ZERO, |&i| {
            let [top, _, _, left] = borders(&self.items[i].styles);
            self.items[i].rect.min + Vec2::new(left, top)
        })
    }

    /// Updates moved/selected subtrees without rebuilding the whole Taffy layout.
    /// The document layout is rebuilt after the gesture commits.
    pub fn preview_translate(&mut self, doc: &Value, ids: &[String], delta: Vec2) {
        *self.frame.get_mut().unwrap_or_else(|e| e.into_inner()) = None;
        let mut preview: HashSet<String> = HashSet::new();
        let index = doc::child_index(doc);
        for id in ids {
            preview.insert(id.clone());
            let mut i = 0;
            let mut queued = vec![id.clone()];
            while i < queued.len() {
                let children = index.get(&queued[i]).into_iter().flatten();
                for child in children {
                    preview.insert(child.clone());
                    queued.push(child.clone());
                }
                i += 1;
            }
        }
        for item in &mut self.items {
            if preview.contains(&item.id) {
                let previous = self
                    .preview_offsets
                    .get(&item.id)
                    .copied()
                    .unwrap_or(Vec2::ZERO);
                let step = delta - previous;
                item.rect = item.rect.translate(step);
                item.clip = item.clip.translate(step);
                self.preview_offsets.insert(item.id.clone(), delta);
            }
        }
    }

    /// Re-lays out only the top-level layer `root` (e.g. while resizing inside it); the other top-level
    /// layers can't be affected, since each is laid out on its own.
    pub fn relayout_root(&mut self, doc: &Value, root: &str) {
        let Some(&start) = self.index.get(root) else {
            return;
        };
        let end = self.items[start + 1..]
            .iter()
            .position(|it| it.depth == 0)
            .map_or(self.items.len(), |n| start + 1 + n);
        let mut fresh = PageLayout::default();
        layout_root(doc, &doc::child_index(doc), root, &mut fresh);
        *self.frame.get_mut().unwrap_or_else(|e| e.into_inner()) = None;
        self.items.splice(start..end, fresh.items);
        self.index = self
            .items
            .iter()
            .enumerate()
            .map(|(i, it)| (it.id.clone(), i))
            .collect();
    }

    /// The node's rotation and flips (identity when it has none).
    pub fn xf(&self, id: &str) -> Xf {
        self.index.get(id).map_or(Xf::ID, |&i| self.items[i].xf)
    }

    /// The node's outline on screen: its rect's corners through its transform.
    pub fn corners(&self, id: &str, cam: Cam) -> Option<[Pos2; 4]> {
        let r = self.rect(id)?;
        let m = self.xf(id);
        Some(
            [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ]
            .map(|p| cam.pos(m.apply(p))),
        )
    }

    pub fn styles(&self, id: &str) -> Option<&Map<String, Value>> {
        self.index.get(id).map(|&i| &self.items[i].styles)
    }

    /// Ids from the root down to the deepest visible node under `p`.
    pub fn hit_path(&self, doc: &Value, p: Pos2) -> Vec<String> {
        let Some(hit) = self
            .items
            .iter()
            .rev()
            .find(|it| it.rect.contains(it.xf.inverse().apply(p)) && it.clip.contains(p))
        else {
            return vec![];
        };
        let mut path = vec![hit.id.clone()];
        while let Some(parent) =
            parent_of(doc, path.last().unwrap()).filter(|p| self.index.contains_key(p))
        {
            path.push(parent);
        }
        path.reverse();
        // A locked layer and everything in it can't be picked on the canvas; the click lands on its parent.
        if let Some(i) = path
            .iter()
            .position(|id| doc["nodes"][id]["isLocked"].as_bool() == Some(true))
        {
            path.truncate(i);
        }
        path
    }
}

pub fn parent_of(doc: &Value, id: &str) -> Option<String> {
    Some(
        doc["nodeRelationships"][id]
            .as_str()?
            .split_once(doc::SEP)?
            .0
            .to_string(),
    )
}

/// The root of the instance `id` belongs to (the topmost linked node above it), if any.
pub fn instance_root(doc: &Value, id: &str) -> Option<String> {
    let mut found = None;
    let mut cur = Some(id.to_string());
    while let Some(c) = cur {
        if doc["nodes"][c.as_str()]["componentId"].is_string() {
            found = Some(c.clone());
        }
        cur = parent_of(doc, &c);
    }
    found
}

/// The layer kind's icon, for the editor's layer list and the share page: thin-line 16 px glyphs that show a
/// frame's layout direction, as Paper does. The plain box is left for shapes with nothing in them.
pub fn layer_icon(doc: &Value, id: &str) -> &'static str {
    let n = &doc["nodes"][id];
    if n["isComponent"] == true {
        return "icons/component.svg";
    }
    if n["componentId"].is_string() && instance_root(doc, id).as_deref() == Some(id) {
        return "icons/diamond.svg";
    }
    if n["textValue"].is_string() {
        return "icons/mk-layer-text.svg";
    }
    if n["pathData"].is_string() {
        return "icons/pen-tool.svg";
    }
    let s = &n["styles"];
    let is_page = |p: &str| {
        let mut pages = doc["pages"].as_array().into_iter().flatten();
        pages.any(|q| q["id"] == p)
    };
    let has_kids = || {
        let mut rels = doc["nodeRelationships"].as_object().into_iter().flatten();
        rels.any(|(_, r)| {
            r.as_str()
                .and_then(|r| r.split_once(doc::SEP))
                .is_some_and(|(p, _)| p == id)
        })
    };
    let picture = || {
        ["backgroundImage", "background"]
            .iter()
            .any(|k| s[k].as_str().is_some_and(|v| v.contains("url(")))
    };
    match (s["display"].as_str(), s["flexDirection"].as_str()) {
        (Some("flex"), Some("column" | "column-reverse")) => "icons/mk-layer-column.svg",
        (Some("flex"), _) => "icons/mk-layer-row.svg",
        (Some("grid"), _) => "icons/mk-layer-grid.svg",
        _ if has_kids() => "icons/mk-layer-artboard.svg",
        _ if picture() => "icons/mk-layer-image.svg",
        _ if parent_of(doc, id).is_some_and(|p| is_page(&p)) => "icons/mk-layer-artboard.svg",
        _ => "icons/mk-layer-box.svg",
    }
}

pub fn styles(doc: &Value, id: &str) -> Map<String, Value> {
    doc["nodes"][id]["styles"]
        .as_object()
        .cloned()
        .unwrap_or_default()
}

// ---------- CSS value parsing ----------

pub fn num(v: &Value) -> Option<f32> {
    match v {
        Value::Number(n) => n.as_f64().map(|n| n as f32),
        Value::String(s) => s.trim().trim_end_matches("px").trim().parse().ok(),
        _ => None,
    }
}

fn dim(v: Option<&Value>) -> Dimension {
    match v {
        Some(Value::String(s)) if s.trim().ends_with('%') => s
            .trim()
            .trim_end_matches('%')
            .parse::<f32>()
            .map(|p| Dimension::percent(p / 100.0))
            .unwrap_or(Dimension::auto()),
        Some(Value::String(s)) if s.trim() == "fit-content" => Dimension::fit_content(),
        Some(Value::String(s)) if s.trim() == "max-content" => Dimension::max_content(),
        Some(Value::String(s)) if s.trim() == "min-content" => Dimension::min_content(),
        Some(v) => num(v).map(Dimension::length).unwrap_or(Dimension::auto()),
        None => Dimension::auto(),
    }
}

/// How wide each border is: top, right, bottom, left. They take up room, as in a browser.
pub fn borders(s: &Map<String, Value>) -> [f32; 4] {
    ["borderTop", "borderRight", "borderBottom", "borderLeft"].map(|side| {
        let css = s.get(side).or(s.get("border")).and_then(|v| v.as_str());
        css.map_or(0.0, |b| border(b).0)
    })
}

/// Padding and border together: from a layer's edge to what's in it.
pub fn insets(s: &Map<String, Value>) -> [f32; 4] {
    let (p, b) = (padding(s), borders(s));
    std::array::from_fn(|i| p[i] + b[i])
}

/// Where a text layer's text goes: its box less the border and padding.
pub fn content_box(s: &Map<String, Value>, r: Rect) -> Rect {
    let [t, right, b, l] = insets(s);
    Rect::from_min_max(r.min + Vec2::new(l, t), r.max - Vec2::new(right, b))
}

/// The parts of a shorthand like `padding: 8px 16px` (one to four of them), as top, right, bottom, left.
pub fn four(v: &Value) -> Option<[Value; 4]> {
    let parts: Vec<Value> = match v {
        Value::String(t) => t.split_whitespace().map(|x| x.into()).collect(),
        v => vec![v.clone()],
    };
    let at = |i: usize| parts[i].clone();
    Some(match parts.len() {
        1 => [at(0), at(0), at(0), at(0)],
        2 => [at(0), at(1), at(0), at(1)],
        3 => [at(0), at(1), at(2), at(1)],
        4 => [at(0), at(1), at(2), at(3)],
        _ => return None,
    })
}

/// CSS `padding` shorthand (1–4 values) plus per-side overrides. Order: top, right, bottom, left.
pub fn padding(s: &Map<String, Value>) -> [f32; 4] {
    let all = s.get("padding").and_then(four).unwrap_or_default();
    let sides = ["paddingTop", "paddingRight", "paddingBottom", "paddingLeft"];
    std::array::from_fn(|i| {
        let side = s.get(sides[i]).and_then(num);
        side.or_else(|| num(&all[i])).unwrap_or(0.0)
    })
}

/// A length or percentage, else `auto`.
fn side(v: Option<&Value>) -> LengthPercentageAuto {
    let v = v.unwrap_or(&Value::Null);
    let percent = v.as_str().and_then(|s| s.trim().strip_suffix('%'));
    match percent.and_then(|p| p.parse::<f32>().ok()) {
        Some(p) => LengthPercentageAuto::percent(p / 100.0),
        None => num(v).map_or(LengthPercentageAuto::auto(), LengthPercentageAuto::length),
    }
}

/// The space between rows and between columns: CSS `gap` is "row column", or one for both.
pub fn gaps(s: &Map<String, Value>) -> [f32; 2] {
    let both = s.get("gap").and_then(four).unwrap_or_default();
    let gap = |k: &str, i: usize| s.get(k).and_then(num).or_else(|| num(&both[i]));
    [("rowGap", 0), ("columnGap", 1)].map(|(k, i)| gap(k, i).unwrap_or(0.0))
}

/// CSS `margin`, like `padding`; `auto` takes the space that's left.
fn margin(s: &Map<String, Value>) -> taffy::Rect<LengthPercentageAuto> {
    let all = s.get("margin").and_then(four).unwrap_or_default();
    let sides = ["marginTop", "marginRight", "marginBottom", "marginLeft"];
    let [top, right, bottom, left] = std::array::from_fn(|i| {
        let v = s.get(sides[i]).filter(|v| !v.is_null()).unwrap_or(&all[i]);
        match v {
            Value::Null => LengthPercentageAuto::length(0.0),
            v => side(Some(v)),
        }
    });
    taffy::Rect {
        left,
        right,
        top,
        bottom,
    }
}

/// `aspectRatio`: 1.5, "16/9" or "16 / 9".
fn ratio(v: &Value) -> Option<f32> {
    let r = match v.as_str().and_then(|s| s.split_once('/')) {
        Some((w, h)) => w.trim().parse::<f32>().ok()? / h.trim().parse::<f32>().ok()?,
        None => num(v)?,
    };
    Some(r).filter(|r| r.is_finite() && *r > 0.0)
}

/// `flex: 1`, `flex: 0 0 240px`, `flex: none` → grow, shrink, basis.
fn flex_parts(v: &Value) -> Option<(f32, f32, Dimension)> {
    let text = match v {
        Value::String(s) => s.trim().to_string(),
        v => num(v)?.to_string(),
    };
    match text.as_str() {
        "none" => return Some((0.0, 0.0, Dimension::auto())),
        "auto" => return Some((1.0, 1.0, Dimension::auto())),
        _ => {}
    }
    // Plain numbers are grow and shrink; what has a unit is the basis, 0 if it isn't there.
    let (mut factors, mut basis) = (vec![], None);
    for part in text.split_whitespace() {
        match part.parse::<f32>() {
            Ok(n) if factors.len() < 2 => factors.push(n),
            _ => basis = Some(dim(Some(&part.into()))),
        }
    }
    let grow = factors.first().copied().unwrap_or(1.0);
    let shrink = factors.get(1).copied().unwrap_or(1.0);
    Some((grow, shrink, basis.unwrap_or(Dimension::percent(0.0))))
}

pub fn align(v: Option<&Value>) -> Option<AlignItems> {
    Some(match v?.as_str()? {
        "flex-start" | "start" => AlignItems::FLEX_START,
        "flex-end" | "end" => AlignItems::FLEX_END,
        "center" => AlignItems::CENTER,
        "stretch" => AlignItems::STRETCH,
        "baseline" => AlignItems::BASELINE,
        _ => return None,
    })
}

pub fn justify(v: Option<&Value>) -> Option<JustifyContent> {
    Some(match v?.as_str()? {
        "flex-start" | "start" => JustifyContent::FLEX_START,
        "flex-end" | "end" => JustifyContent::FLEX_END,
        "center" => JustifyContent::CENTER,
        "space-between" => JustifyContent::SPACE_BETWEEN,
        "space-around" => JustifyContent::SPACE_AROUND,
        "space-evenly" => JustifyContent::SPACE_EVENLY,
        _ => return None,
    })
}

/// Token values in the default theme mode.
pub fn tokens(doc: &Value) -> Map<String, Value> {
    tokens_for(doc, None)
}

/// Token values (name → CSS value) in theme mode `mode` (None = the default, first mode).
/// A token is a plain string (a color) or `{ "type", "value", "values": { modeId: value } }`,
/// where `value` is the default mode's value.
pub fn tokens_for(doc: &Value, mode: Option<&str>) -> Map<String, Value> {
    let tokens = doc["theme"]["tokens"].as_object().into_iter().flatten();
    tokens
        .map(|(k, t)| {
            let v = match t {
                Value::Object(_) => mode
                    .and_then(|m| t["values"].get(m))
                    .filter(|v| !v.is_null())
                    .unwrap_or(&t["value"]),
                v => v,
            };
            (k.clone(), v.clone())
        })
        .collect()
}

/// The theme mode an artboard is shown in (None = default).
pub fn mode_of<'a>(doc: &'a Value, root: &str) -> Option<&'a str> {
    doc["nodes"][root]["themeMode"].as_str()
}

/// Substitute `var(--name)` / `var(--name, fallback)` with token values (unknown names keep their fallback).
pub fn subst(s: &str, tokens: &Map<String, Value>) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find("var(") {
        out += &rest[..i];
        let after = &rest[i + 4..];
        let mut depth = 1;
        let Some(end) = after.char_indices().find_map(|(j, c)| {
            depth += (c == '(') as i32 - (c == ')') as i32;
            (depth == 0).then_some(j)
        }) else {
            return out + &rest[i..];
        };
        let inner = &after[..end];
        let (name, fallback) = inner
            .split_once(',')
            .map_or((inner, None), |(a, b)| (a, Some(b.trim())));
        let value = match tokens.get(name.trim().trim_start_matches("--")) {
            Some(Value::String(v)) if !v.contains("var(") => Some(v.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => fallback.map(String::from),
        };
        out += &value.unwrap_or_else(|| rest[i..i + 5 + end].to_string());
        rest = &after[end + 1..];
    }
    out + rest
}

/// Styles with every `var()` resolved.
pub fn resolve(mut s: Map<String, Value>, tokens: &Map<String, Value>) -> Map<String, Value> {
    for v in s.values_mut() {
        if let Value::String(t) = v
            && t.contains("var(")
        {
            *t = subst(t, tokens);
        }
    }
    s
}

/// CSS color: hex, rgb()/rgba(), a few names, and `var(--token)` resolved from the file's theme.
pub fn color(s: &str, tokens: &Map<String, Value>) -> Option<Color32> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix("var(").and_then(|r| r.strip_suffix(')')) {
        let (name, fallback) = inner
            .split_once(',')
            .map(|(a, b)| (a, Some(b)))
            .unwrap_or((inner, None));
        let name = name.trim().trim_start_matches("--");
        return match tokens.get(name).and_then(|v| v.as_str()) {
            Some(v) if !v.contains("var(") => color(v, tokens),
            _ => fallback.and_then(|f| color(f, tokens)),
        };
    }
    if let Some(hex) = s.strip_prefix('#') {
        let h = |i: usize, n: usize| u8::from_str_radix(&hex.get(i..i + n)?.repeat(3 - n), 16).ok();
        return match hex.len() {
            3 => Some(Color32::from_rgb(h(0, 1)?, h(1, 1)?, h(2, 1)?)),
            4 => Some(Color32::from_rgba_unmultiplied(
                h(0, 1)?,
                h(1, 1)?,
                h(2, 1)?,
                h(3, 1)?,
            )),
            6 => Some(Color32::from_rgb(h(0, 2)?, h(2, 2)?, h(4, 2)?)),
            8 => Some(Color32::from_rgba_unmultiplied(
                h(0, 2)?,
                h(2, 2)?,
                h(4, 2)?,
                h(6, 2)?,
            )),
            _ => None,
        };
    }
    if let Some(args) = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let v: Vec<f32> = args
            .split([',', ' ', '/'])
            .filter(|x| !x.is_empty())
            .enumerate()
            .filter_map(|(i, x)| match x.strip_suffix('%') {
                Some(p) => Some(p.parse::<f32>().ok()? / 100.0 * if i < 3 { 255.0 } else { 1.0 }),
                None => x.parse().ok(),
            })
            .collect();
        let a = v.get(3).copied().unwrap_or(1.0);
        return (v.len() >= 3).then(|| {
            Color32::from_rgba_unmultiplied(v[0] as u8, v[1] as u8, v[2] as u8, (a * 255.0) as u8)
        });
    }
    Some(match s {
        "transparent" => Color32::TRANSPARENT,
        "white" => Color32::WHITE,
        "black" => Color32::BLACK,
        "red" => Color32::from_rgb(255, 0, 0),
        "blue" => Color32::from_rgb(0, 0, 255),
        "green" => Color32::from_rgb(0, 128, 0),
        "gray" | "grey" => Color32::from_rgb(128, 128, 128),
        _ => return None,
    })
}

// ---------- background images: gradients and url() ----------

/// Split CSS where `sep` holds, but not inside brackets like `rgba(...)`.
pub fn split_top(s: &str, sep: fn(char) -> bool) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (vec![], 0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if depth == 0 && sep(c) => {
                out.push(s[start..i].trim());
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out
}

/// CSS arguments or layers: split on commas.
pub fn split_args(s: &str) -> Vec<&str> {
    split_top(s, |c| c == ',')
}

/// The words of a CSS shorthand: split on spaces.
pub fn words(s: &str) -> impl Iterator<Item = &str> {
    split_top(s, char::is_whitespace)
        .into_iter()
        .filter(|w| !w.is_empty())
}

/// `linear-gradient(...)` / `radial-gradient(...)`, the subset the Fill panel writes and reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub radial: bool,
    /// Linear only, CSS degrees: 0 = to top, 90 = to right.
    pub angle: f32,
    /// Color and position (0..1), positions filled in when the CSS omits them.
    pub stops: Vec<(String, f32)>,
}

impl Gradient {
    pub fn parse(s: &str) -> Option<Gradient> {
        let s = s.trim();
        let (radial, inner) = match s.strip_prefix("linear-gradient(") {
            Some(r) => (false, r),
            None => (true, s.strip_prefix("radial-gradient(")?),
        };
        let mut args = split_args(inner.strip_suffix(')')?);
        let mut angle = 180.0;
        let first = args.first().copied().unwrap_or("");
        if radial
            && (first.starts_with("circle")
                || first.starts_with("ellipse")
                || first.starts_with("at ")
                || first.contains("-side")
                || first.contains("-corner"))
        {
            args.remove(0);
        } else if let Some(deg) = first
            .strip_suffix("deg")
            .and_then(|d| d.trim().parse::<f32>().ok())
            .filter(|_| !radial)
        {
            angle = deg;
            args.remove(0);
        } else if let Some(to) = first.strip_prefix("to ").filter(|_| !radial) {
            let has = |w: &str| to.split_whitespace().any(|x| x == w);
            let (x, y) = (
                has("right") as i32 - has("left") as i32,
                has("bottom") as i32 - has("top") as i32,
            );
            angle = (x as f32).atan2(-y as f32).to_degrees().rem_euclid(360.0);
            args.remove(0);
        }
        let mut stops: Vec<(String, Option<f32>)> = args
            .iter()
            .map(|a| match a.rsplit_once(' ') {
                Some((c, p)) if p.ends_with('%') => (
                    c.trim().to_string(),
                    p.trim_end_matches('%')
                        .parse::<f32>()
                        .ok()
                        .map(|p| p / 100.0),
                ),
                _ => (a.to_string(), None),
            })
            .collect();
        if stops.len() < 2 {
            return None;
        }
        // CSS fix-up: first/last default to 0/1, missing ones spread evenly between known neighbours.
        let n = stops.len();
        stops[0].1.get_or_insert(0.0);
        stops[n - 1].1.get_or_insert(1.0);
        let mut i = 1;
        while i < n {
            if stops[i].1.is_none() {
                let j = (i..n).find(|&j| stops[j].1.is_some()).unwrap();
                let (a, b) = (stops[i - 1].1.unwrap(), stops[j].1.unwrap());
                for (k, stop) in stops.iter_mut().enumerate().take(j).skip(i) {
                    stop.1 = Some(a + (b - a) * (k - i + 1) as f32 / (j - i + 1) as f32);
                }
                i = j;
            }
            i += 1;
        }
        let mut last = 0.0f32;
        let stops = stops
            .into_iter()
            .map(|(c, p)| {
                last = p.unwrap().max(last);
                (c, last)
            })
            .collect();
        Some(Gradient {
            radial,
            angle,
            stops,
        })
    }

    pub fn css(&self) -> String {
        let stops: Vec<String> = self
            .stops
            .iter()
            .map(|(c, p)| format!("{c} {}%", (p * 1000.0).round() / 10.0))
            .collect();
        if self.radial {
            format!("radial-gradient({})", stops.join(", "))
        } else {
            format!(
                "linear-gradient({}deg, {})",
                self.angle.round(),
                stops.join(", ")
            )
        }
    }

    pub fn color_at(&self, t: f32, tokens: &Map<String, Value>) -> Color32 {
        let col = |i: usize| color(&self.stops[i].0, tokens).unwrap_or(Color32::TRANSPARENT);
        let i = self
            .stops
            .iter()
            .position(|(_, p)| *p >= t)
            .unwrap_or(self.stops.len());
        if i == 0 {
            return col(0);
        }
        if i == self.stops.len() {
            return col(i - 1);
        }
        let (a, b) = (self.stops[i - 1].1, self.stops[i].1);
        let f = if b > a { (t - a) / (b - a) } else { 1.0 };
        col(i - 1).lerp_to_gamma(col(i), f)
    }

    /// Gradient position (0..1 along the gradient line or radius) of screen point `p` inside `r`.
    fn t(&self, r: Rect, p: Pos2) -> f32 {
        let d = p - r.center();
        if self.radial {
            // ellipse, farthest-corner (the CSS default)
            let (rx, ry) = (
                r.width() / 2.0 * std::f32::consts::SQRT_2,
                r.height() / 2.0 * std::f32::consts::SQRT_2,
            );
            ((d.x / rx.max(1e-3)).powi(2) + (d.y / ry.max(1e-3)).powi(2)).sqrt()
        } else {
            let a = self.angle.to_radians();
            let len = (r.width() * a.sin()).abs() + (r.height() * a.cos()).abs();
            (d.x * a.sin() - d.y * a.cos()) / len.max(1e-3) + 0.5
        }
    }
}

/// `url(...)` → the URL inside.
pub fn image_url(s: &str) -> Option<&str> {
    Some(
        s.trim()
            .strip_prefix("url(")?
            .strip_suffix(')')?
            .trim()
            .trim_matches(['"', '\'']),
    )
}

/// The background image layers of a node: `backgroundImage`, or a `background` shorthand holding one.
pub fn background_image(s: &Map<String, Value>) -> Option<&str> {
    let is_image = |v: &&str| v.contains("gradient(") || v.trim_start().starts_with("url(");
    s.get("backgroundImage")
        .and_then(|v| v.as_str())
        .or_else(|| {
            s.get("background")
                .and_then(|v| v.as_str())
                .filter(is_image)
        })
}

/// Fill a (rounded) rect with a gradient: rendered once into a small texture (cached per gradient, aspect and
/// opacity), then drawn like an image fill. Any number of stops, linear or radial, and it clips to the corners.
fn paint_gradient(
    p: &Painter,
    g: &Gradient,
    rect: Rect,
    r: CornerRadius,
    tokens: &Map<String, Value>,
    opacity: f32,
) {
    // ponytail: 128 px on the long side, smooth enough for gradients; raise it if banding shows.
    const MAX: f32 = 128.0;
    let (w, h, opacity) = gradient_texture(rect, opacity, MAX);
    let key = format!("gradient:{}:{w}x{h}:{opacity}:{}", g.css(), tokens.len());
    let Some(img) = crate::draw::cached(&key, || {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32));
        let img = image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
            let q = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
            image::Rgba(
                g.color_at(g.t(area, q), tokens)
                    .gamma_multiply(opacity)
                    .to_srgba_unmultiplied(),
            )
        });
        Some(crate::draw::Source::Made(img))
    }) else {
        return;
    };
    p.add(Shape::Image {
        rect,
        uv: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        radius: r,
        image: img,
        opacity: 1.0,
    });
}

/// A gradient texture's size and baked-in opacity. Sides snap to 4 px and opacity to 1%, so a resize drag or
/// opacity slide reuses a few textures instead of caching a new one per frame (on the CPU and GPU, never evicted).
fn gradient_texture(rect: Rect, opacity: f32, max: f32) -> (usize, usize, f32) {
    let k = max / rect.width().max(rect.height()).max(1.0);
    let side = |v: f32| ((v * k / 4.0).round() * 4.0).clamp(4.0, max) as usize;
    let opacity = (opacity * 100.0).round() / 100.0;
    (side(rect.width()), side(rect.height()), opacity)
}

/// The image at an asset URL (None if it can't be read).
fn texture(url: &str) -> Option<std::sync::Arc<crate::draw::Image>> {
    crate::draw::cached(url, || {
        crate::draw::Source::file(crate::server::asset_path(url)?)
    })
}

/// `backgroundPosition`: which part of an image shows, 0 (left, top) to 1 (right, bottom). The middle if it isn't set.
pub fn image_position(s: &Map<String, Value>) -> Vec2 {
    let mut at = [None, None];
    let words = s.get("backgroundPosition").and_then(|v| v.as_str());
    for w in words.unwrap_or("").split_whitespace() {
        let (axis, v) = match w {
            "left" => (Some(0), 0.0),
            "right" => (Some(0), 1.0),
            "top" => (Some(1), 0.0),
            "bottom" => (Some(1), 1.0),
            "center" => (None, 0.5),
            w => match w.strip_suffix('%').and_then(|p| p.parse::<f32>().ok()) {
                Some(p) => (None, p / 100.0),
                None => continue,
            },
        };
        // "50% 20%" goes by order, and "top center" by name.
        let axis = axis.unwrap_or(usize::from(at[0].is_some()));
        at[axis] = Some(v);
    }
    Vec2::new(at[0].unwrap_or(0.5), at[1].unwrap_or(0.5))
}

/// Draw an image fill with `backgroundSize` cover (default), contain, or anything else = stretch.
fn paint_image(
    p: &Painter,
    url: &str,
    fit: &str,
    at: Vec2,
    rect: Rect,
    r: CornerRadius,
    opacity: f32,
) {
    let Some(tex) = texture(url) else {
        p.rect_filled(rect, r, Color32::from_gray(200).gamma_multiply(opacity));
        return;
    };
    let [w, h] = tex.size();
    let size = Vec2::new(w as f32, h as f32);
    let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let (dest, uv) = match fit {
        "contain" => {
            let k = (rect.width() / size.x).min(rect.height() / size.y);
            let room = rect.size() - size * k;
            let min = rect.min + Vec2::new(room.x * at.x, room.y * at.y);
            (Rect::from_min_size(min, size * k), full)
        }
        "cover" | "" => {
            let k = (rect.width() / size.x).max(rect.height() / size.y);
            let shown = Vec2::new(rect.width() / (size.x * k), rect.height() / (size.y * k));
            let min = Pos2::new((1.0 - shown.x) * at.x, (1.0 - shown.y) * at.y);
            (rect, Rect::from_min_size(min, shown))
        }
        _ => (rect, full),
    };
    p.add(Shape::Image {
        rect: dest,
        uv,
        radius: r,
        image: tex,
        opacity,
    });
}

fn paint_background_image(
    p: &Painter,
    s: &Map<String, Value>,
    rect: Rect,
    r: CornerRadius,
    tokens: &Map<String, Value>,
    opacity: f32,
) {
    let Some(v) = background_image(s) else { return };
    // CSS paints the first layer on top.
    for layer in split_args(v).into_iter().rev() {
        if let Some(g) = Gradient::parse(layer) {
            paint_gradient(p, &g, rect, r, tokens, opacity);
        } else if let Some(url) = image_url(layer) {
            paint_image(
                p,
                url,
                s.get("backgroundSize")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                image_position(s),
                rect,
                r,
                opacity,
            );
        }
    }
}

pub fn hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

/// `border: 1px solid #000` → (width, color string). `none` is no width.
pub fn border(v: &str) -> (f32, String) {
    let mut width = 1.0;
    let mut color = String::from("#000000");
    for part in words(v) {
        if let Some(n) = num(&Value::String(part.into())) {
            width = n;
        } else if matches!(part, "none" | "hidden") {
            return (0.0, color);
        } else if !matches!(part, "solid" | "dashed" | "dotted" | "double") {
            color = part.to_string();
        }
    }
    (width, color)
}

/// The lines of `borderTop` and the other sides inside `r`, each with its color.
// ponytail: straight to the corner, also on a rounded box.
pub fn side_borders(s: &Map<String, Value>, r: Rect, zoom: f32) -> Vec<(Rect, String)> {
    let line = |k: &str| {
        let (w, c) = border(s.get(k)?.as_str()?);
        Some((w * zoom, c)).filter(|(w, _)| *w > 0.0)
    };
    let mut out = vec![];
    let mut add = |k: &str, at: &dyn Fn(f32) -> Rect| out.extend(line(k).map(|(w, c)| (at(w), c)));
    let (min, max) = (r.min, r.max);
    add("borderTop", &|w| {
        Rect::from_min_max(min, Pos2::new(max.x, min.y + w))
    });
    add("borderRight", &|w| {
        Rect::from_min_max(Pos2::new(max.x - w, min.y), max)
    });
    add("borderBottom", &|w| {
        Rect::from_min_max(Pos2::new(min.x, max.y - w), max)
    });
    add("borderLeft", &|w| {
        Rect::from_min_max(min, Pos2::new(min.x + w, max.y))
    });
    out
}

/// `old` with another width and color, keeping its line style.
pub fn border_css(old: &str, width: f32, color: &str) -> String {
    let style = words(old)
        .find(|w| matches!(*w, "dashed" | "dotted" | "double"))
        .unwrap_or("solid");
    format!("{width}px {style} {color}")
}

/// One layer of a `box-shadow`: x, y, blur and spread, and its color.
#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    pub nums: [f32; 4],
    pub color: String,
    pub inset: bool,
}

impl Shadow {
    pub fn css(&self) -> String {
        let [x, y, blur, spread] = self.nums;
        let inset = if self.inset { "inset " } else { "" };
        format!("{inset}{x}px {y}px {blur}px {spread}px {}", self.color)
    }

    /// The layer as cast by a box at `rect` with corners `r`, in color `c`. None when nothing shows.
    pub fn shape(&self, rect: Rect, r: CornerRadius, zoom: f32, c: Color32) -> Option<Shape> {
        let [x, y, blur, spread] = self.nums.map(|n| n * zoom);
        let grow = if self.inset { -spread } else { spread };
        let mut at = rect.translate(Vec2::new(x, y)).expand(grow);
        if at.width() <= 0.0 || at.height() <= 0.0 {
            if !self.inset {
                return None;
            }
            at = Rect::from_center_size(at.center(), Vec2::ZERO);
        }
        Some(Shape::Shadow {
            rect: at,
            // Square corners stay square, however wide the spread.
            radius: CornerRadius::same(if r.nw > 0.0 {
                (r.nw + grow).max(0.0)
            } else {
                0.0
            }),
            blur,
            color: c,
            inside: self.inset.then_some((rect, r)),
        })
    }
}

/// The layers of a `box-shadow`, topmost first.
pub fn shadows(v: &str) -> Vec<Shadow> {
    split_args(v)
        .into_iter()
        .filter(|l| !matches!(*l, "" | "none"))
        .map(|layer| {
            let (mut nums, mut color, mut inset) = (vec![], String::from("#00000040"), false);
            for part in words(layer) {
                match num(&Value::String(part.into())) {
                    Some(n) => nums.push(n),
                    None if part == "inset" => inset = true,
                    None => color = part.to_string(),
                }
            }
            nums.resize(4, 0.0);
            Shadow {
                nums: [nums[0], nums[1], nums[2], nums[3]],
                color,
                inset,
            }
        })
        .collect()
}

pub fn weight(s: &Map<String, Value>) -> u32 {
    match s.get("fontWeight") {
        Some(Value::String(w)) if w == "bold" => 700,
        Some(v) => num(v).unwrap_or(400.0) as u32,
        None => 400,
    }
}

pub fn italic(s: &Map<String, Value>) -> bool {
    matches!(
        s.get("fontStyle").and_then(|v| v.as_str()),
        Some("italic" | "oblique")
    )
}

/// The fonts a text layer is drawn in: its own, and those of its runs.
pub fn faces(s: &Map<String, Value>, node: &Value, tokens: &Map<String, Value>) -> Vec<Face> {
    let own = |x: crate::rich::Span| {
        let mut s = s.clone();
        s.extend(resolve(x.styles, tokens));
        face(&s)
    };
    crate::rich::spans(node).into_iter().map(own).collect()
}

/// The font a text gets.
pub fn face(s: &Map<String, Value>) -> Face {
    let list = s.get("fontFamily").and_then(|v| v.as_str());
    crate::fonts::face(list, weight(s), italic(s))
}

/// The lines under or through a laid-out text (CSS `textDecoration`) and their colors, from the point it's drawn at.
pub fn text_lines(g: &Galley) -> Vec<(Rect, Color32)> {
    let mut out = vec![];
    for row in &g.rows {
        for run in g.runs(row).filter(|r| r.width > 0.0) {
            let size = run.look.font.size;
            for (on, up) in [(run.look.underline, -0.11), (run.look.strike, 0.27)] {
                if on {
                    let min = Pos2::new(row.x + run.x, row.baseline - up * size);
                    // Thinner than a pixel it comes and goes with the zoom.
                    let high = (size * 0.065).max(1.0);
                    let line = Rect::from_min_size(min, Vec2::new(run.width, high));
                    out.push((line, run.look.color));
                }
            }
        }
    }
    out
}

/// How text with these styles looks.
fn look(s: &Map<String, Value>, tokens: &Map<String, Value>, opacity: f32) -> Look {
    let size = s.get("fontSize").and_then(num).unwrap_or(16.0);
    let line = s.get("textDecoration").or(s.get("textDecorationLine"));
    let line = line.and_then(|v| v.as_str()).unwrap_or("");
    let col = s
        .get("color")
        .and_then(|c| c.as_str())
        .and_then(|c| color(c, tokens))
        .unwrap_or(Color32::BLACK);
    Look {
        font: FontId::new(size, face(s)),
        color: col.gamma_multiply(opacity),
        line_height: match s.get("lineHeight") {
            Some(Value::String(l)) if l.ends_with("px") => num(&Value::String(l.clone())),
            Some(v) => num(v).map(|m| m * size),
            None => None,
        },
        letter_spacing: match s.get("letterSpacing") {
            Some(Value::String(l)) if l.ends_with("em") => {
                l.trim_end_matches("em").parse::<f32>().unwrap_or(0.0) * size
            }
            Some(v) => num(v).unwrap_or(0.0),
            None => 0.0,
        },
        underline: line.contains("underline"),
        strike: line.contains("line-through"),
    }
}

/// Laid-out text of a Text node at `scale` (canvas zoom), wrapped to `wrap` world units.
pub fn galley(
    s: &Map<String, Value>,
    node: &Value,
    wrap: f32,
    scale: f32,
    tokens: &Map<String, Value>,
    opacity: f32,
) -> std::sync::Arc<Galley> {
    let text = node["textValue"].as_str().unwrap_or("");
    let layer = look(s, tokens, opacity);
    let one_line = s.get("whiteSpace").is_some_and(|v| v == "nowrap");
    let wrap = if one_line { f32::INFINITY } else { wrap };
    let mut runs = vec![];
    if node["spans"].is_array() {
        for run in crate::rich::spans(node) {
            let mut all = s.clone();
            all.extend(resolve(run.styles.clone(), tokens));
            let mut l = look(&all, tokens, opacity);
            if !run.styles.contains_key("letterSpacing") {
                l.letter_spacing = layer.letter_spacing; // an `em` is of the text it was set on
            }
            runs.push((run.text.len(), l));
        }
    }
    // Shaped once at the layer's own size; zooming only scales it, so a pinch never reshapes.
    let g = crate::text::layout(crate::text::Job {
        text: if text.is_empty() { " " } else { text }.to_string(),
        look: layer,
        runs: if text.is_empty() { vec![] } else { runs },
        wrap,
        align: match s.get("textAlign").and_then(|v| v.as_str()) {
            Some("center") => Align::Center,
            Some("right" | "end") => Align::Max,
            _ => Align::Min,
        },
    });
    crate::text::scaled(&g, scale)
}

fn is_text(doc: &Value, id: &str) -> bool {
    doc["nodes"][id]["textValue"].is_string()
}

fn taffy_style(s: &Map<String, Value>, root: bool, text: bool) -> Style {
    let mut st = Style::default();
    st.display = match s.get("display").and_then(|v| v.as_str()) {
        Some("flex") if !text => Display::Flex,
        Some("grid") if !text => Display::Grid,
        _ => Display::Block,
    };
    st.flex_direction = match s.get("flexDirection").and_then(|v| v.as_str()) {
        Some("column") => FlexDirection::Column,
        Some("row-reverse") => FlexDirection::RowReverse,
        Some("column-reverse") => FlexDirection::ColumnReverse,
        _ => FlexDirection::Row, // CSS default
    };
    st.flex_wrap = if s.get("flexWrap").and_then(|v| v.as_str()) == Some("wrap") {
        FlexWrap::Wrap
    } else {
        FlexWrap::NoWrap
    };
    let [row, column] = gaps(s);
    st.gap = Size {
        width: LengthPercentage::length(column),
        height: LengthPercentage::length(row),
    };
    if !root {
        st.margin = margin(s);
    }
    let sides = |[t, r, b, l]: [f32; 4]| taffy::Rect {
        top: LengthPercentage::length(t),
        right: LengthPercentage::length(r),
        bottom: LengthPercentage::length(b),
        left: LengthPercentage::length(l),
    };
    st.padding = sides(padding(s));
    st.border = sides(borders(s));
    st.size = Size {
        width: dim(s.get("width")),
        height: dim(s.get("height")),
    };
    st.min_size = Size {
        width: side(s.get("minWidth")),
        height: side(s.get("minHeight")),
    };
    st.max_size = Size {
        width: side(s.get("maxWidth")),
        height: side(s.get("maxHeight")),
    };
    st.aspect_ratio = s.get("aspectRatio").and_then(ratio);
    let (grow, shrink, basis) =
        s.get("flex")
            .and_then(flex_parts)
            .unwrap_or((0.0, 1.0, Dimension::auto()));
    st.flex_grow = s.get("flexGrow").and_then(num).unwrap_or(grow);
    st.flex_shrink = s.get("flexShrink").and_then(num).unwrap_or(shrink);
    st.flex_basis = s.get("flexBasis").map_or(basis, |v| dim(Some(v)));
    crate::grid::style(&mut st, s);
    // Absolute layers go by the layer they're in, not by the nearest one that isn't `static`.
    st.position = Position::Relative;
    if !root && s.get("position").and_then(|v| v.as_str()) == Some("absolute") {
        st.position = Position::Absolute;
        let inset = |k: &str| side(s.get(k));
        st.inset = taffy::Rect {
            left: inset("left"),
            top: inset("top"),
            right: inset("right"),
            bottom: inset("bottom"),
        };
    }
    st
}

fn visible(doc: &Value, id: &str) -> bool {
    doc["nodes"][id]["isVisible"].as_bool() != Some(false) && doc["nodes"][id].is_object()
}

/// Lay out one top-level node.
pub fn layout_artboard(doc: &Value, root: &str) -> PageLayout {
    let mut out = PageLayout::default();
    layout_root(doc, &doc::child_index(doc), root, &mut out);
    out
}

/// Lay out every top-level node on `page` (artboards are positioned by their left/top).
pub fn layout_page(doc: &Value, page: &str) -> PageLayout {
    let mut out = PageLayout::default();
    let kids = doc::child_index(doc);
    for root in kids.get(page).into_iter().flatten() {
        layout_root(doc, &kids, root, &mut out);
    }
    out
}

/// Lays out one top-level layer (each gets its own Taffy tree) and appends its subtree to `out`.
fn layout_root(doc: &Value, kids: &HashMap<String, Vec<String>>, root: &str, out: &mut PageLayout) {
    {
        if !visible(doc, root) {
            return;
        }
        let tokens = tokens_for(doc, mode_of(doc, root));
        let mut tree: TaffyTree<String> = TaffyTree::new();
        let mut ids = HashMap::new();
        let Some(node) = build(doc, kids, root, true, &tokens, &mut tree, &mut ids) else {
            return;
        };
        let _ = tree.compute_layout_with_measure(
            node,
            Size {
                width: AvailableSpace::MaxContent,
                height: AvailableSpace::MaxContent,
            },
            |known, _, ctx, style| {
                let Some(id) = ctx else {
                    return taffy::compute_leaf_layout(known, style, |_, _| 0.0, |_, _| Size::ZERO);
                };
                let s = resolve(styles(doc, id), &tokens);
                let baseline = std::cell::Cell::new(0.0);
                let top = insets(&s)[0];
                let mut out = taffy::compute_leaf_layout(
                    known,
                    style,
                    |_, _| 0.0,
                    |known, avail| {
                        // The room inside the padding; `known` includes it.
                        let node = &doc["nodes"][id.as_str()];
                        let at = |wrap: f32| galley(&s, node, wrap.max(1.0), 1.0, &tokens, 1.0);
                        let g = match avail.width {
                            AvailableSpace::Definite(w) => at(w),
                            AvailableSpace::MinContent => {
                                at(at(f32::INFINITY).widest_word().ceil())
                            }
                            AvailableSpace::MaxContent => at(f32::INFINITY),
                        };
                        baseline.set(g.rows.first().map_or(0.0, |r| r.baseline));
                        // Text that wraps takes all the width it may, not just its longest line's.
                        let lines = doc["nodes"][id.as_str()]["textValue"].as_str();
                        let lines = lines.map_or(1, |t| t.split('\n').count());
                        let wide = match avail.width {
                            AvailableSpace::Definite(w) if g.rows.len() > lines => w,
                            _ => g.size().x.ceil(),
                        };
                        Size {
                            width: known.width.unwrap_or(wide),
                            height: known.height.unwrap_or(g.size().y.ceil()),
                        }
                    },
                );
                out.baselines.first = Some(top + baseline.get());
                out
            },
        );
        let s = styles(doc, root);
        let origin = Vec2::new(
            s.get("left").and_then(num).unwrap_or(0.0),
            s.get("top").and_then(num).unwrap_or(0.0),
        );
        collect(
            doc,
            &tree,
            node,
            &ids,
            &tokens,
            origin,
            Rect::EVERYTHING,
            0,
            1.0,
            Xf::ID,
            out,
        );
    }
}

fn build(
    doc: &Value,
    index: &HashMap<String, Vec<String>>,
    id: &str,
    root: bool,
    tokens: &Map<String, Value>,
    tree: &mut TaffyTree<String>,
    ids: &mut HashMap<NodeId, String>,
) -> Option<NodeId> {
    let s = resolve(styles(doc, id), tokens);
    let node = if is_text(doc, id) {
        tree.new_leaf_with_context(taffy_style(&s, root, true), id.to_string())
            .ok()?
    } else {
        let kids: Vec<NodeId> = index
            .get(id)
            .into_iter()
            .flatten()
            .filter(|c| visible(doc, c))
            .filter_map(|c| build(doc, index, c, false, tokens, tree, ids))
            .collect();
        tree.new_with_children(taffy_style(&s, root, false), &kids)
            .ok()?
    };
    ids.insert(node, id.to_string());
    Some(node)
}

#[allow(clippy::too_many_arguments)]
fn collect(
    doc: &Value,
    tree: &TaffyTree<String>,
    node: NodeId,
    ids: &HashMap<NodeId, String>,
    tokens: &Map<String, Value>,
    origin: Vec2,
    clip: Rect,
    depth: usize,
    opacity: f32,
    parent_xf: Xf,
    out: &mut PageLayout,
) {
    let Ok(l) = tree.layout(node) else { return };
    let id = &ids[&node];
    let s = resolve(styles(doc, id), tokens);
    let min = Pos2::new(origin.x + l.location.x, origin.y + l.location.y);
    let rect = Rect::from_min_size(min, Vec2::new(l.size.width, l.size.height));
    let opacity = opacity * s.get("opacity").and_then(num).unwrap_or(1.0);
    out.index.insert(id.clone(), out.items.len());
    let clips = s.get("overflow").and_then(|v| v.as_str()) == Some("hidden")
        || (depth == 0 && s.get("overflow").is_none() && !is_text(doc, id));
    let xf = parent_xf.then(&Xf::local(&s, rect));
    out.items.push(Item {
        id: id.clone(),
        rect,
        clip,
        depth,
        opacity,
        styles: s,
        xf,
    });
    // Artboards clip by default; other frames only with overflow: hidden.
    let child_clip = if clips { clip.intersect(rect) } else { clip };
    for &c in tree.children(node).unwrap_or_default().iter() {
        collect(
            doc,
            tree,
            c,
            ids,
            tokens,
            min.to_vec2(),
            child_clip,
            depth + 1,
            opacity,
            xf,
            out,
        );
    }
}

/// Canvas camera: screen = origin + world * zoom.
#[derive(Clone, Copy)]
pub struct Cam {
    pub origin: Vec2,
    pub zoom: f32,
}

impl Cam {
    pub fn to_screen(self, r: Rect) -> Rect {
        Rect::from_min_max(self.pos(r.min), self.pos(r.max))
    }
    pub fn pos(self, p: Pos2) -> Pos2 {
        Pos2::new(
            self.origin.x + p.x * self.zoom,
            self.origin.y + p.y * self.zoom,
        )
    }
    pub fn world(self, p: Pos2) -> Pos2 {
        Pos2::new(
            (p.x - self.origin.x) / self.zoom,
            (p.y - self.origin.y) / self.zoom,
        )
    }
}

pub fn radius(s: &Map<String, Value>, zoom: f32, rect: Rect) -> CornerRadius {
    let most = rect.width().min(rect.height()) / 2.0;
    let px = |v: &Value| {
        let r = match v.as_str().and_then(|v| v.trim().strip_suffix('%')) {
            // ponytail: CSS makes an ellipse of a percentage; this is a circle's corner, the same on a square.
            Some(p) => p.parse::<f32>().ok()? / 100.0 * most * 2.0,
            None => num(v)? * zoom,
        };
        Some(r.min(most).max(0.0))
    };
    let all = s.get("borderRadius").and_then(four).unwrap_or_default();
    let corner = |k: &str, i: usize| s.get(k).and_then(px).or_else(|| px(&all[i])).unwrap_or(0.0);
    CornerRadius {
        nw: corner("borderTopLeftRadius", 0),
        ne: corner("borderTopRightRadius", 1),
        se: corner("borderBottomRightRadius", 2),
        sw: corner("borderBottomLeftRadius", 3),
    }
}

/// Paint the laid-out page. `hide_text` skips one text node (it's being edited in place).
/// On-screen font size (px) below which text is drawn as bars, as Pencil does.
const LOW_DETAIL_TEXT: f32 = 2.0;

pub fn paint(
    painter: &Painter,
    doc: &Value,
    layout: &PageLayout,
    cam: Cam,
    hide_text: Option<&str>,
) {
    let view = painter.clip_rect();
    let key = (
        [cam.zoom, view.min.x, view.min.y, view.max.x, view.max.y].map(f32::to_bits),
        hide_text.map(str::to_string),
    );
    let mut frame = layout.frame.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = frame.as_ref()
        && f.key == key
    {
        let d = cam.origin - f.origin;
        if f.area.contains_rect(view.translate(-d)) {
            replay(painter, &f.shapes, d);
            return;
        }
    }
    let area = view.expand2(view.size() * 0.5);
    let rec = Painter::new(area);
    draw_items(&rec, doc, layout, cam, hide_text);
    let shapes = rec.take();
    replay(painter, &shapes, Vec2::ZERO);
    *frame = Some(Frame {
        key,
        origin: cam.origin,
        area,
        shapes,
    });
}

/// Paints recorded shapes shifted by `d`, clipped to the painter's view.
fn replay(painter: &Painter, shapes: &[(Rect, Shape)], d: Vec2) {
    let view = painter.clip_rect();
    for (clip, shape) in shapes {
        let clip = clip.translate(d);
        if !view.intersects(clip) {
            continue;
        }
        let mut shape = shape.clone();
        if d != Vec2::ZERO {
            shift(&mut shape, d);
        }
        painter.with_clip_rect(clip).add(shape);
    }
}

fn shift(shape: &mut Shape, d: Vec2) {
    match shape {
        Shape::Vec(v) => v.iter_mut().for_each(|s| shift(s, d)),
        Shape::Rect { rect, .. } | Shape::Image { rect, .. } => *rect = rect.translate(d),
        Shape::Shadow { rect, inside, .. } => {
            *rect = rect.translate(d);
            if let Some((r, _)) = inside {
                *r = r.translate(d);
            }
        }
        Shape::Circle { center, .. } => *center += d,
        Shape::Path { points, .. } => points.iter_mut().for_each(|p| *p += d),
        Shape::Text { pos, .. } => *pos += d,
    }
}

fn draw_items(
    painter: &Painter,
    doc: &Value,
    layout: &PageLayout,
    cam: Cam,
    hide_text: Option<&str>,
) {
    let view = painter.clip_rect();
    let tokens = tokens(doc);
    for it in &layout.items {
        // Off screen: its clip can't show anything. Plain boxes also cull by their own rect; turned layers,
        // shadows, outlines and text can paint outside it.
        let plain = it.xf == Xf::ID
            && !it.styles.contains_key("boxShadow")
            && !it.styles.contains_key("outline")
            && doc["nodes"][it.id.as_str()]["textValue"].is_null();
        if !view.intersects(cam.to_screen(it.clip))
            || (plain && !view.intersects(cam.to_screen(it.rect)))
        {
            continue;
        }
        let start = painter.len();
        paint_item(painter, doc, it, cam, hide_text, &tokens);
        if it.xf != Xf::ID {
            let m = it.xf.on_screen(cam);
            painter.edit_from(start, |s| transform_shape(s, &m));
        }
    }
}

/// Map a painted shape through `m`. Quads become polygons; text turns with it (it can't mirror);
/// images and blurred shadows only move. ponytail: rotated clips stay axis-aligned.
pub fn transform_shape(shape: &mut Shape, m: &Xf) {
    match shape {
        Shape::Vec(v) => v.iter_mut().for_each(|s| transform_shape(s, m)),
        Shape::Shadow { rect, .. } | Shape::Image { rect, .. } => {
            let c = rect.center();
            shift(shape, m.apply(c) - c);
        }
        Shape::Rect {
            rect,
            radius,
            fill,
            stroke,
            kind,
        } => {
            let poly = |rect: Rect| -> Vec<Pos2> {
                rounded_rect_points(rect, *radius)
                    .into_iter()
                    .map(|p| m.apply(p))
                    .collect()
            };
            let mut out = vec![];
            if fill.a() > 0 {
                out.push(Shape::convex_polygon(poly(*rect), *fill, Stroke::NONE));
            }
            if stroke.width > 0.0 && stroke.color.a() > 0 {
                let outline = crate::draw::stroke_rect(*rect, stroke.width, *kind);
                out.push(Shape::closed_line(poly(outline), *stroke));
            }
            *shape = Shape::Vec(out);
        }
        Shape::Path { points, .. } => points.iter_mut().for_each(|q| *q = m.apply(*q)),
        Shape::Circle { center, .. } => *center = m.apply(*center),
        Shape::Text { pos, galley, angle } if m.a * m.d - m.b * m.c < 0.0 => {
            // Flipped: glyphs can't mirror, so the text stays readable in its mirrored box,
            // starting from what was its right end, with the same "down".
            *pos = m.apply(*pos + Vec2::new(galley.size().x, 0.0));
            *angle += (-m.c).atan2(m.d);
        }
        Shape::Text { pos, angle, .. } => {
            *pos = m.apply(*pos);
            *angle += m.angle();
        }
    }
}

/// The outline of a rounded rect, clockwise from the top-left, 6 segments per corner.
fn rounded_rect_points(r: Rect, cr: CornerRadius) -> Vec<Pos2> {
    let max = r.width().min(r.height()) / 2.0;
    let corners = [
        (r.left_top(), cr.nw, std::f32::consts::PI, 1.0, 1.0),
        (
            r.right_top(),
            cr.ne,
            -std::f32::consts::FRAC_PI_2,
            -1.0,
            1.0,
        ),
        (r.right_bottom(), cr.se, 0.0, -1.0, -1.0),
        (
            r.left_bottom(),
            cr.sw,
            std::f32::consts::FRAC_PI_2,
            1.0,
            -1.0,
        ),
    ];
    let mut pts = vec![];
    for (p, rad, start, dx, dy) in corners {
        let rad = rad.min(max);
        if rad <= 0.0 {
            pts.push(p);
            continue;
        }
        let c = Pos2::new(p.x + dx * rad, p.y + dy * rad);
        for i in 0..=6 {
            let a = start + std::f32::consts::FRAC_PI_2 * i as f32 / 6.0;
            pts.push(Pos2::new(c.x + rad * a.cos(), c.y + rad * a.sin()));
        }
    }
    pts
}

/// A Path layer's shapes: its viewBox stretched over `rect`, filled and stroked like SVG. None for other layers.
pub fn path_shapes(
    it: &Item,
    node: &Value,
    rect: Rect,
    zoom: f32,
    tokens: &Map<String, Value>,
) -> Vec<Shape> {
    let Some(d) = node["pathData"].as_str() else {
        return vec![];
    };
    let col = |k: &str| {
        let c = it.styles.get(k).and_then(|v| v.as_str())?;
        Some(color(c, tokens)?.gamma_multiply(it.opacity))
    };
    let vb: Vec<f32> = node["viewBox"]
        .as_str()
        .unwrap_or("")
        .split_whitespace()
        .filter_map(|v| v.parse().ok())
        .collect();
    let (vw, vh) = match vb[..] {
        [_, _, w, h] if w > 0.0 && h > 0.0 => (w, h),
        _ => (it.rect.width().max(1.0), it.rect.height().max(1.0)),
    };
    let map = |q: Pos2| {
        Pos2::new(
            rect.min.x + q.x * rect.width() / vw,
            rect.min.y + q.y * rect.height() / vh,
        )
    };
    let width = it.styles.get("strokeWidth").and_then(num).unwrap_or(1.0) * zoom;
    let mut out = vec![];
    for (pts, closed) in path_points(d) {
        let pts: Vec<Pos2> = pts.into_iter().map(map).collect();
        if closed && let Some(f) = col("fill") {
            out.push(Shape::convex_polygon(pts.clone(), f, Stroke::NONE));
        }
        if let Some(c) = col("stroke") {
            let stroke = Stroke::new(width, c);
            out.push(if closed {
                Shape::closed_line(pts, stroke)
            } else {
                Shape::line(pts, stroke)
            });
        }
    }
    out
}

fn paint_item(
    painter: &Painter,
    doc: &Value,
    it: &Item,
    cam: Cam,
    hide_text: Option<&str>,
    tokens: &Map<String, Value>,
) {
    {
        let s = &it.styles;
        let rect = cam.to_screen(it.rect);
        let p = painter.with_clip_rect(painter.clip_rect().intersect(cam.to_screen(it.clip)));
        let r = radius(s, cam.zoom, rect);
        let col = |k: &str| {
            s.get(k)
                .and_then(|v| v.as_str())
                .and_then(|c| color(c, tokens))
                .map(|c| c.gamma_multiply(it.opacity))
        };
        let layers = s.get("boxShadow").and_then(|v| v.as_str()).map(shadows);
        let paint_shadows = |inset: bool| {
            let of_kind = layers.iter().flatten().rev().filter(|l| l.inset == inset);
            p.extend(of_kind.filter_map(|l| {
                let c = color(&l.color, tokens)?.gamma_multiply(it.opacity);
                l.shape(rect, r, cam.zoom, c)
            }));
        };
        paint_shadows(false);
        if let Some(bg) = col("background").or_else(|| col("backgroundColor")) {
            p.rect_filled(rect, r, bg);
        }
        let node = &doc["nodes"][it.id.as_str()];
        p.extend(path_shapes(it, node, rect, cam.zoom, tokens));
        paint_background_image(&p, s, rect, r, tokens, it.opacity);
        paint_shadows(true);
        if node["textValue"].is_string() && hide_text != Some(it.id.as_str()) {
            let inner = content_box(s, it.rect);
            let g = galley(s, node, inner.width() + 0.5, cam.zoom, tokens, it.opacity);
            let rect = cam.to_screen(inner);
            let x = match g.align {
                Align::Center => rect.center().x,
                Align::Max => rect.right(),
                Align::Min => rect.left(),
            };
            if g.look().font.size < LOW_DETAIL_TEXT {
                // Unreadably small: one bar across each line's x-height instead of glyphs.
                let k = g.look().font.size;
                for row in g.rows.iter().filter(|r| r.width > 0.0) {
                    let (x0, y) = (x + row.x, rect.top() + row.baseline);
                    let bar = Rect::from_min_max(
                        Pos2::new(x0, y - k * 0.45),
                        Pos2::new(x0 + row.width, y - k * 0.2),
                    );
                    p.rect_filled(bar, 0.0, g.look().color);
                }
            } else {
                let at = Pos2::new(x, rect.top());
                for (l, c) in text_lines(&g) {
                    p.rect_filled(l.translate(at.to_vec2()), 0.0, c);
                }
                p.galley(at, g);
            }
        }
        for (line, c) in side_borders(s, rect, cam.zoom) {
            if let Some(c) = color(&c, tokens) {
                p.rect_filled(line, 0.0, c.gamma_multiply(it.opacity));
            }
        }
        for (key, kind) in [
            ("border", StrokeKind::Inside),
            ("outline", StrokeKind::Outside),
        ] {
            if let Some(b) = s.get(key).and_then(|v| v.as_str()) {
                let (w, c) = border(b);
                if let Some(c) = color(&c, tokens) {
                    p.rect_stroke(
                        rect,
                        r,
                        Stroke::new(w * cam.zoom, c.gamma_multiply(it.opacity)),
                        kind,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resize_drag_or_opacity_slide_reuses_a_few_gradient_textures() {
        let mut keys = std::collections::HashSet::new();
        for w in 100..1100 {
            let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, 300.0));
            let (w, h, _) = super::gradient_texture(r, 1.0, 128.0);
            keys.insert((w, h));
        }
        assert!(keys.len() <= 64, "{} textures for one resize", keys.len());
        let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let slides: std::collections::HashSet<_> = (0..=1000)
            .map(|o| {
                super::gradient_texture(r, o as f32 / 1000.0, 128.0)
                    .2
                    .to_bits()
            })
            .collect();
        assert!(
            slides.len() <= 101,
            "{} textures for one slide",
            slides.len()
        );
    }

    use serde_json::json;

    #[test]
    fn repainted_frames_replay_until_the_layout_moves() {
        let doc = json!({
            "nodes": { "a": { "styles": { "width": 10.0, "height": 10.0, "background": "#f00" } } },
            "nodeRelationships": { "a": "p\0a" }
        });
        let mut layout = layout_page(&doc, "p");
        let rects = |layout: &PageLayout| {
            let p = crate::draw::Painter::new(Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0)));
            paint(
                &p,
                &doc,
                layout,
                Cam {
                    origin: Vec2::ZERO,
                    zoom: 1.0,
                },
                None,
            );
            p.take()
                .into_iter()
                .filter_map(|(_, s)| match s {
                    Shape::Rect { rect, .. } => Some(rect.min),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(rects(&layout), vec![Pos2::ZERO]);
        assert_eq!(rects(&layout), vec![Pos2::ZERO], "replayed");
        layout.preview_translate(&doc, &["a".to_string()], Vec2::new(5.0, 0.0));
        assert_eq!(rects(&layout), vec![Pos2::new(5.0, 0.0)], "a move repaints");
    }

    #[test]
    fn scrolling_shifts_the_recorded_frame_like_a_fresh_paint() {
        let doc = json!({
            "nodes": {
                "a": { "styles": { "width": 300.0, "height": 900.0, "background": "#fff" } },
                "t": { "textValue": "Hi", "styles": { "position": "absolute", "top": 500.0, "fontSize": 20.0 } },
                "b": { "styles": { "left": 400.0, "top": 1200.0, "width": 50.0, "height": 50.0, "background": "#f00" } }
            },
            "nodeRelationships": { "a": "p\0a", "t": "a\0a", "b": "p\0b" }
        });
        let view = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(600.0, 400.0));
        let draw = |layout: &PageLayout, y: f32| {
            let p = crate::draw::Painter::new(view);
            paint(
                &p,
                &doc,
                layout,
                Cam {
                    origin: Vec2::new(10.0, y),
                    zoom: 1.0,
                },
                None,
            );
            let mut out: Vec<String> = p
                .take()
                .into_iter()
                .map(|(clip, s)| {
                    let at = match s {
                        Shape::Rect { rect, .. } => rect.min,
                        Shape::Text { pos, .. } => pos,
                        _ => Pos2::ZERO,
                    };
                    format!("{clip:?} {at:?}")
                })
                .collect();
            out.sort();
            out
        };
        let scrolled = layout_page(&doc, "p");
        for y in [20.0, -150.0, -400.0, -900.0] {
            assert_eq!(
                draw(&scrolled, y),
                draw(&layout_page(&doc, "p"), y),
                "scrolled to {y}"
            );
        }
    }

    #[test]
    fn tiny_text_paints_as_bars() {
        let doc = json!({
            "nodes": { "t": { "textValue": "Hello world", "styles": { "fontSize": 16.0 } } },
            "nodeRelationships": { "t": "p\0a" }
        });
        let layout = layout_page(&doc, "p");
        let shapes = |zoom: f32| {
            let p = crate::draw::Painter::new(Rect::from_min_size(Pos2::ZERO, Vec2::splat(500.0)));
            paint(
                &p,
                &doc,
                &layout,
                Cam {
                    origin: Vec2::ZERO,
                    zoom,
                },
                None,
            );
            p.take().into_iter().map(|(_, s)| s).collect::<Vec<_>>()
        };
        assert!(
            matches!(shapes(1.0)[..], [Shape::Text { .. }]),
            "readable text keeps its glyphs"
        );
        assert!(
            matches!(shapes(0.1)[..], [Shape::Rect { .. }]),
            "1.6px text is one bar"
        );
    }

    #[test]
    fn relayout_root_matches_a_full_page_layout() {
        let mut doc = json!({
            "nodes": {
                "a": { "styles": { "width": 100.0, "height": 50.0, "display": "flex" } },
                "a1": { "styles": { "flexGrow": 1.0, "height": 10.0 } },
                "b": { "styles": { "left": 300.0, "width": 40.0, "height": 40.0 } },
                "b1": { "styles": { "width": 10.0, "height": 10.0 } }
            },
            "nodeRelationships": { "a": "p\0a", "a1": "a\0a", "b": "p\0b", "b1": "b\0a" }
        });
        let mut layout = layout_page(&doc, "p");
        doc["nodes"]["a"]["styles"]["width"] = json!(240.0);
        layout.relayout_root(&doc, "a");
        let full = layout_page(&doc, "p");
        let ids = |l: &PageLayout| l.items.iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&layout), ids(&full));
        for it in &full.items {
            assert_eq!(layout.rect(&it.id), Some(it.rect), "{}", it.id);
        }
        assert_eq!(
            layout.rect("a1").unwrap().width(),
            240.0,
            "the child reflowed"
        );
    }

    #[test]
    fn page_layout_preview_translate_is_lightweight_and_includes_descendants() {
        let doc = json!({
            "nodes": { "a": {}, "b": {}, "c": {} },
            "nodeRelationships": {
                "b": "a\0b",
                "c": "other\0c"
            }
        });
        let mut layout = PageLayout {
            index: HashMap::from([
                ("a".to_string(), 0),
                ("b".to_string(), 1),
                ("c".to_string(), 2),
            ]),
            preview_offsets: HashMap::new(),
            frame: Default::default(),
            items: vec![
                Item {
                    id: "a".to_string(),
                    rect: Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(100.0, 50.0)),
                    clip: Rect::EVERYTHING,
                    depth: 0,
                    opacity: 1.0,
                    styles: Map::new(),
                    xf: Xf::ID,
                },
                Item {
                    id: "b".to_string(),
                    rect: Rect::from_min_size(Pos2::new(20.0, 30.0), Vec2::new(20.0, 10.0)),
                    clip: Rect::EVERYTHING,
                    depth: 1,
                    opacity: 1.0,
                    styles: Map::new(),
                    xf: Xf::ID,
                },
                Item {
                    id: "c".to_string(),
                    rect: Rect::from_min_size(Pos2::new(200.0, 300.0), Vec2::new(20.0, 10.0)),
                    clip: Rect::EVERYTHING,
                    depth: 0,
                    opacity: 1.0,
                    styles: Map::new(),
                    xf: Xf::ID,
                },
            ],
        };

        layout.preview_translate(&doc, &["a".to_string()], Vec2::new(5.0, -3.0));

        assert_eq!(layout.rect("a").unwrap().min, Pos2::new(15.0, 17.0));
        assert_eq!(layout.rect("b").unwrap().min, Pos2::new(25.0, 27.0));
        assert_eq!(layout.rect("c").unwrap().min, Pos2::new(200.0, 300.0));

        layout.preview_translate(&doc, &["a".to_string()], Vec2::new(10.0, -6.0));

        assert_eq!(layout.rect("a").unwrap().min, Pos2::new(20.0, 14.0));
        assert_eq!(layout.rect("b").unwrap().min, Pos2::new(30.0, 24.0));
        assert_eq!(layout.rect("c").unwrap().min, Pos2::new(200.0, 300.0));
    }

    #[test]
    fn path_data_round_trips_and_reads_svg_commands() {
        let z = Vec2::ZERO;
        let pts = [
            (Pos2::new(10.0, 10.0), z),
            (Pos2::new(30.5, 10.0), z),
            (Pos2::new(10.0, 40.0), z),
        ];
        let d = path_data(&pts, Pos2::new(10.0, 10.0), true);
        assert_eq!(d, "M0 0 L20.5 0 L0 30 L0 0 Z");
        let p = path_points(&d);
        assert_eq!(
            p[0].0[..3],
            [Pos2::ZERO, Pos2::new(20.5, 0.0), Pos2::new(0.0, 30.0)]
        );
        assert!(p[0].1, "closed");
        // A handle makes both of its segments curves.
        let curved = [
            (Pos2::ZERO, z),
            (Pos2::new(10.0, 0.0), Vec2::new(0.0, 5.0)),
            (Pos2::new(20.0, 0.0), z),
        ];
        assert_eq!(
            path_data(&curved, Pos2::ZERO, false),
            "M0 0 C0 0 10 -5 10 0 C10 5 20 0 20 0"
        );
        // H / V, a flattened curve ending on its end point, and a second open subpath.
        let p = path_points("M0,0 H10 V5 C1 1 2 2 3 4 M7 7 L8 8");
        assert_eq!(
            p[0].0[..3],
            [Pos2::ZERO, Pos2::new(10.0, 0.0), Pos2::new(10.0, 5.0)]
        );
        assert_eq!(p[0].0.len(), 3 + 16);
        assert!((*p[0].0.last().unwrap() - Pos2::new(3.0, 4.0)).length() < 1e-4);
        assert_eq!(
            p[1],
            (vec![Pos2::new(7.0, 7.0), Pos2::new(8.0, 8.0)], false)
        );
    }

    #[test]
    fn moving_an_anchor_carries_its_handles_and_closing_segment() {
        let mut c = path_cmds("M0 0 C0 0 10 -5 10 0 C10 5 20 0 20 0 L0 0 Z").unwrap();
        move_anchor(&mut c, 1, Vec2::new(0.0, 2.0)); // the curved middle point
        assert_eq!(
            write_cmds(&c),
            "M0 0 C0 0 10 -3 10 2 C10 7 20 0 20 0 L0 0 Z"
        );
        move_anchor(&mut c, 0, Vec2::new(1.0, 1.0)); // the first point drags the closing L along
        assert_eq!(
            write_cmds(&c),
            "M1 1 C1 1 10 -3 10 2 C10 7 20 0 20 0 L1 1 Z"
        );
        assert!(
            path_cmds("M0 0 Q1 1 2 2").is_none(),
            "only what the Pen writes is editable"
        );
    }

    #[test]
    fn rotation_and_flips_map_about_the_centre() {
        let r = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(100.0, 50.0));
        let s = json!({ "rotate": "90deg" });
        let m = Xf::local(s.as_object().unwrap(), r);
        let p = m.apply(Pos2::new(100.0, 25.0)); // right-middle turns to bottom-middle
        assert!((p - Pos2::new(50.0, 75.0)).length() < 1e-3, "{p:?}");
        assert!((m.inverse().apply(p) - Pos2::new(100.0, 25.0)).length() < 1e-3);
        let flip = json!({ "scale": "-1 1" });
        let f = Xf::local(flip.as_object().unwrap(), r);
        assert_eq!(f.apply(Pos2::new(0.0, 10.0)), Pos2::new(100.0, 10.0));
        assert_eq!(
            rotate_of(json!({ "rotate": 45 }).as_object().unwrap()),
            45.0
        );
        assert_eq!(scale_of(json!({}).as_object().unwrap()), (1.0, 1.0));
        assert_eq!(Xf::local(&Map::new(), r), Xf::ID);
    }

    #[test]
    fn parses_css() {
        let t = json!({ "brand": "#ff0000", "alias": "var(--brand)" });
        let t = t.as_object().unwrap();
        assert_eq!(color("#0f0", t), Some(Color32::from_rgb(0, 255, 0)));
        assert_eq!(color("var(--brand)", t), Some(Color32::from_rgb(255, 0, 0)));
        assert_eq!(color("var(--nope, #000)", t), Some(Color32::BLACK));
        assert_eq!(color("var(--alias)", t), None); // no nested vars, keeps cycles impossible
        assert_eq!(
            color("rgba(0, 0, 0, 0.5)", t),
            Some(Color32::from_rgba_unmultiplied(0, 0, 0, 127))
        );
        assert_eq!(hex(Color32::from_rgb(31, 61, 38)), "#1F3D26");
        assert_eq!(border("2px solid #123456"), (2.0, "#123456".into()));
        assert_eq!(border("none").0, 0.0);
        assert_eq!(
            border_css("1px dashed rgba(0, 0, 0, 0.1)", 2.5, "#fff"),
            "2.5px dashed #fff"
        );
        assert_eq!(
            border("1px solid rgba(0, 0, 0, 0.1)").1,
            "rgba(0, 0, 0, 0.1)"
        );
        let two = "0px 1px 2px 0px rgba(0, 0, 0, 0.1), inset 0px 4px 16px -1px #00000040";
        let layers = shadows(two);
        assert_eq!(layers[0].color, "rgba(0, 0, 0, 0.1)");
        assert!(layers[1].inset && layers[1].nums == [0.0, 4.0, 16.0, -1.0]);
        let back: Vec<_> = layers.iter().map(Shadow::css).collect();
        assert_eq!(back.join(", "), two);
        assert!(shadows("none").is_empty());
        assert_eq!(color("rgb(0 0 0 / 10%)", t), color("rgba(0, 0, 0, 0.1)", t));
        let s = json!({ "padding": "8px 16px", "paddingLeft": 2 });
        assert_eq!(padding(s.as_object().unwrap()), [8.0, 16.0, 8.0, 2.0]);
    }

    #[test]
    fn tokens_resolve_per_mode() {
        let d = json!({ "theme": { "modes": [{ "id": "light" }, { "id": "dark" }], "tokens": {
            "legacy": "#111111",
            "bg": { "type": "color", "value": "#FFFFFF", "values": { "dark": "#000000" } },
            "space": { "type": "number", "value": "16", "values": { "dark": 24 } },
            "font": { "type": "font", "value": "Inter" } } } });
        assert_eq!(tokens_for(&d, None)["bg"], "#FFFFFF");
        assert_eq!(tokens_for(&d, Some("dark"))["bg"], "#000000");
        assert_eq!(
            tokens_for(&d, Some("dark"))["font"],
            "Inter",
            "no per-mode value: the default"
        );
        assert_eq!(tokens_for(&d, Some("dark"))["legacy"], "#111111");
        let t = tokens_for(&d, Some("dark"));
        assert_eq!(
            subst("var(--space) var(--nope, 2px) 1px solid var(--bg)", &t),
            "24 2px 1px solid #000000"
        );
        assert_eq!(
            subst("linear-gradient(var(--bg), rgba(0, 0, 0, 0.5))", &t),
            "linear-gradient(#000000, rgba(0, 0, 0, 0.5))"
        );
        assert_eq!(subst("var(--nope)", &t), "var(--nope)");
        let s = resolve(
            json!({ "gap": "var(--space)", "width": 10 })
                .as_object()
                .unwrap()
                .clone(),
            &t,
        );
        assert_eq!(num(&s["gap"]), Some(24.0));
    }

    #[test]
    fn parses_gradients() {
        let g = Gradient::parse(
            "linear-gradient(90deg, rgba(0, 0, 0, 0.5), #FFFFFF 40%, var(--brand))",
        )
        .unwrap();
        assert!(!g.radial);
        assert_eq!(g.angle, 90.0);
        assert_eq!(
            g.stops,
            [
                ("rgba(0, 0, 0, 0.5)".into(), 0.0),
                ("#FFFFFF".into(), 0.4),
                ("var(--brand)".into(), 1.0)
            ]
        );
        assert_eq!(
            g.css(),
            "linear-gradient(90deg, rgba(0, 0, 0, 0.5) 0%, #FFFFFF 40%, var(--brand) 100%)"
        );
        assert_eq!(Gradient::parse(&g.css()), Some(g));
        assert_eq!(
            Gradient::parse("linear-gradient(to right, red, blue)")
                .unwrap()
                .angle,
            90.0
        );
        assert_eq!(
            Gradient::parse("linear-gradient(to top left, red, blue)")
                .unwrap()
                .angle,
            315.0
        );
        assert_eq!(
            Gradient::parse("linear-gradient(red, white, blue)")
                .unwrap()
                .stops[1]
                .1,
            0.5
        );
        let r = Gradient::parse("radial-gradient(circle at center, #000 0%, #FFF 100%)").unwrap();
        assert!(r.radial);
        let t = Map::new();
        assert_eq!(
            r.color_at(0.5, &t),
            Color32::from_rgb(0, 0, 0).lerp_to_gamma(Color32::WHITE, 0.5)
        );
        assert_eq!(r.color_at(2.0, &t), Color32::WHITE);
        // Linear 90deg: left edge is the first stop, right edge the last.
        let l = Gradient::parse("linear-gradient(90deg, #000, #FFF)").unwrap();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        assert!(
            (l.t(rect, Pos2::new(0.0, 50.0))).abs() < 1e-4
                && (l.t(rect, Pos2::new(200.0, 0.0)) - 1.0).abs() < 1e-4
        );
        assert_eq!(Gradient::parse("#fff"), None);
        assert_eq!(image_url("url('/assets/f/a.png')"), Some("/assets/f/a.png"));
        let s = json!({ "background": "linear-gradient(red, blue)" });
        assert_eq!(
            background_image(s.as_object().unwrap()),
            Some("linear-gradient(red, blue)")
        );
    }
}
