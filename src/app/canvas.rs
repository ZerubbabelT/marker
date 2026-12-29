//! The canvas: pan/zoom, selection, drags, drawing tools, in-place text editing and overlays.
use super::{Workspace, cmd, paint};
use crate::draw::{Align2, Painter, Shape, Stroke, StrokeKind};
use crate::geom::{Color32, Pos2, Rect, Vec2};
use crate::text::FontId;
use crate::{
    canvas::{self, Cam},
    editor::{
        edit::{
            DropTarget, create_at, drop_edits, drop_target, editing_text, finish_editing,
            layer_handle_at, pick, start_editing, text_index, type_text, word_at,
        },
        fit, fmt_num, is_linked, page_color, snap,
        tab::{Drag, SizeMode, Tab, Tool, size_mode},
        zoom_at,
    },
    rich::Toggle,
};
use gpui_kit::{
    App, Bounds, Context, CursorStyle, DispatchPhase, Entity, Hitbox, HitboxBehavior, IntoElement,
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent,
    Pixels, ScrollEvent, Styled, Window, canvas as gpui_canvas, px,
};
use serde_json::json;
use std::{cell::Cell, rc::Rc};

pub const ACCENT: Color32 = Color32::from_rgb(0x4D, 0x94, 0xFC);
pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xE6, 0xE6);
pub const DIM: Color32 = Color32::from_rgb(0x8C, 0x8C, 0x8C);
pub const GUIDE: Color32 = Color32::from_rgb(0xF2, 0x48, 0x3A);
pub const COMPONENT: Color32 = Color32::from_rgb(0xA4, 0x7B, 0xFF);
pub const SPACING: Color32 = Color32::from_rgb(0xE8, 0x3E, 0x8C);

/// Screen distance within which edges snap.
const SNAP_PX: f32 = 4.0;

/// A button held down on the canvas; it becomes a drag once the pointer moves a few pixels.
pub struct Press {
    pub at: Pos2,
    pub button: MouseButton,
    pub modifiers: Modifiers,
    pub dragging: bool,
    pub last: Pos2,
}

/// Canvas state that isn't part of the file: where it is on screen and what the pointer is doing.
pub struct CanvasState {
    pub bounds: Rc<Cell<Rect>>,
    pub press: Option<Press>,
    pub pointer: Option<Pos2>,
    pub modifiers: Modifiers,
    pub space: bool,
    /// This press took the focus from a field with a typed value, and that's being applied.
    pub committing: bool,
    /// Click count of the press in progress (2 = double-click).
    pub press_count: usize,
    /// The file whose camera was fit automatically, and the canvas size it was fit to: refit when the
    /// panels settle or the window resizes, until the user pans or zooms.
    pub auto_fit: Option<(String, Vec2)>,
}

impl Default for CanvasState {
    fn default() -> Self {
        CanvasState {
            bounds: Rc::new(Cell::new(Rect::ZERO)),
            press: None,
            committing: false,
            pointer: None,
            modifiers: Modifiers::default(),
            space: false,
            press_count: 0,
            auto_fit: None,
        }
    }
}

impl CanvasState {
    pub fn rect(&self) -> Rect {
        self.bounds.get()
    }
}

fn screen(cam: Cam, rect: Rect) -> Cam {
    Cam {
        origin: rect.min.to_vec2() + cam.origin,
        zoom: cam.zoom,
    }
}

/// Paper's "rain-dot-pulse" (copied from its CSS): lit, an eased fade from 18% of the cycle, dark from 60%.
const PULSE: [(f32, f32); 15] = [
    (0.0, 1.0),
    (0.06, 0.999),
    (0.12, 0.996),
    (0.18, 0.967),
    (0.21, 0.922),
    (0.24, 0.835),
    (0.27, 0.691),
    (0.30, 0.5),
    (0.33, 0.309),
    (0.36, 0.165),
    (0.39, 0.078),
    (0.42, 0.033),
    (0.48, 0.004),
    (0.60, 0.0),
    (1.0, 0.0),
];

/// Opacity of one dot in an agent's "working" rain at `t` seconds. Each column of `seed` gets its
/// own 740-870 ms cycle and phase; lower rows trail by a fifth of it, so the light falls down.
/// With reduced motion every dot holds still at 60%.
pub fn rain(seed: &str, col: usize, row: usize, t: f32, still: bool) -> f32 {
    if still {
        return 0.6;
    }
    // splitmix64 of (seed, col): stable per column across frames.
    let mut h = seed
        .bytes()
        .fold(col as u64 ^ 0x9E37_79B9_7F4A_7C15, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100_0000_01B3)
        });
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    let dur = 0.74 + 0.13 * ((h & 0xFFFF) as f32 / 65535.0);
    let phase = ((h >> 16) & 0xFFFF) as f32 / 65535.0;
    let p = (t / dur + phase - 0.2 * row as f32).rem_euclid(1.0);
    let i = PULSE
        .iter()
        .position(|&(o, _)| o > p)
        .unwrap_or(PULSE.len() - 1);
    let ((o0, a0), (o1, a1)) = (PULSE[i - 1], PULSE[i]);
    a0 + (a1 - a0) * (p - o0) / (o1 - o0)
}

/// Seconds on a clock shared by every rain, so the canvas and layers panel stay in step.
pub fn rain_clock() -> f32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f32()
}

/// An agent at work on an artboard: an accent outline, and a strip of raining dots on the
/// label row, right-aligned to the artboard's edge (Paper's "working" indicator).
fn working(painter: &Painter, tab: &Tab, sc: Cam, id: &str, label: Rect, still: bool) {
    let (Some(a), Some(art)) = (tab.working_alpha(id), tab.layout.rect(id)) else {
        return;
    };
    let art = sc.to_screen(art);
    painter.rect_stroke(
        art,
        0.0,
        Stroke::new(1.5, ACCENT.gamma_multiply(0.9 * a)),
        StrokeKind::Outside,
    );
    // 3 px dots on a 6 px pitch, two rows, as many columns as fit beside the label (max 40).
    let cols = (((art.right() - label.right() - 12.0) / 6.0).floor() as usize).min(40);
    if cols < 3 {
        return;
    }
    let (t, cy) = (rain_clock(), label.center().y);
    for c in 0..cols {
        let x = art.right() - 1.5 - 6.0 * (cols - 1 - c) as f32;
        for row in 0..2 {
            let o = rain(id, c, row, t, still) * 0.8 * a;
            if o > 0.01 {
                let y = cy - 3.0 + 6.0 * row as f32;
                painter.circle_filled(Pos2::new(x, y), 1.5, ACCENT.gamma_multiply(o));
            }
        }
    }
}

/// Artboard name labels above each artboard: (id, rect on screen, text).
fn labels(tab: &Tab, sc: Cam) -> Vec<(String, Rect, String)> {
    tab.layout
        .items
        .iter()
        .filter(|i| i.depth == 0 && !tab.is_text(&i.id))
        .map(|i| {
            let name = tab.doc["nodes"][i.id.as_str()]["label"]
                .as_str()
                .unwrap_or("");
            let measure = |s: &str| crate::text::line(s, FontId::proportional(13.0), DIM);
            let (mut label, mut g) = (name.to_string(), measure(name));
            let r = sc.to_screen(i.rect);
            // No wider than its artboard, or it runs into the next one's name.
            let mut fits = name.chars().count();
            while g.size().x > r.width() && fits > 0 {
                fits = (fits - 1).min((fits as f32 * r.width() / g.size().x) as usize);
                let cut: String = name.chars().take(fits).collect();
                label = format!("{}\u{2026}", cut.trim_end());
                g = measure(&label);
            }
            (
                i.id.clone(),
                Rect::from_min_size(Pos2::new(r.left(), r.top() - g.size().y - 7.0), g.size()),
                label,
            )
        })
        .collect()
}

impl Workspace {
    /// The canvas element. Painting reads the workspace; pointer events update it.
    pub fn canvas_element(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if let Some(tab) = self.tab_mut() {
            tab.ensure_layout();
        }
        let rect = self.canvas.rect();
        if let Some(tab) = self.tabs.get_mut(self.active.unwrap_or(usize::MAX))
            && rect.width() > 0.0
        {
            tab.canvas_size = rect.size();
            tab.canvas_rect = Some(rect);
            let refit = self
                .canvas
                .auto_fit
                .as_ref()
                .is_some_and(|(f, s)| *f == tab.file && *s != rect.size());
            if tab.cam.is_none() || refit {
                tab.cam = Some(fit(&tab.layout, rect, 64.0));
                self.canvas.auto_fit = Some((tab.file.clone(), rect.size()));
            }
            tab.screen_cam = tab.cam.map(|c| screen(c, rect));
        }
        let entity = cx.entity();
        let painter = self.painter.clone();
        let bounds_cell = self.canvas.bounds.clone();
        let cursor = self.canvas_cursor();
        let _ = window;
        gpui_canvas(
            move |bounds: Bounds<Pixels>, window, _| {
                let r = paint::rect(bounds);
                if bounds_cell.get() != r {
                    bounds_cell.set(r);
                    window.refresh(); // camera fit needs the real size
                }
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox: Hitbox, window, cx| {
                window.set_cursor_style(cursor, &hitbox);
                let still = cx.reduce_motion();
                let ws = entity.read(cx);
                // Keep the agent's working rain moving (and fading out) until it's gone.
                if !still && ws.tab().is_some_and(|t| t.is_working()) {
                    window.request_animation_frame();
                }
                let shapes = ws.record_canvas(paint::rect(bounds), still);
                painter.paint(shapes, window, cx);
                canvas_events(&entity, &hitbox, window);
            },
        )
        .size_full()
    }

    fn canvas_cursor(&self) -> CursorStyle {
        let Some(tab) = self.tab() else {
            return super::cursor::arrow();
        };
        let pan = self.canvas.space || tab.tool == Tool::Hand;
        if matches!(tab.drag, Some(Drag::Pan)) {
            return CursorStyle::ClosedHand;
        }
        if pan {
            return CursorStyle::OpenHand;
        }
        let handle = match &tab.drag {
            Some(Drag::Resize { handle, .. }) => Some(*handle),
            None if tab.tool == Tool::Select && tab.editing.is_none() => {
                match (&tab.selection, tab.screen_cam, self.canvas.pointer) {
                    (Some(s), Some(sc), Some(p)) if tab.also.is_empty() => {
                        layer_handle_at(tab, s, sc, p)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let pointer = self.canvas.pointer;
        let typing_here = pointer.is_some_and(|p| matches!(text_index(tab, p), Some((_, true))));
        match (handle, tab.tool) {
            (Some((-1, -1) | (1, 1)), _) => CursorStyle::ResizeUpLeftDownRight,
            (Some((1, -1) | (-1, 1)), _) => CursorStyle::ResizeUpRightDownLeft,
            (Some((_, 0)), _) => CursorStyle::ResizeLeftRight,
            (Some(_), _) => CursorStyle::ResizeUpDown,
            (None, Tool::Frame | Tool::Rect | Tool::Comment | Tool::Pen) => CursorStyle::Crosshair,
            (None, Tool::Text) => CursorStyle::IBeam,
            _ if typing_here => CursorStyle::IBeam,
            _ => super::cursor::arrow(),
        }
    }

    fn world(&self, p: Pos2) -> Option<Pos2> {
        self.tab()?.screen_cam.map(|sc| sc.world(p))
    }

    /// What a click at screen point `p` targets: an artboard label, else the layer `pick` chooses.
    fn target_at(&self, p: Pos2, deep: bool) -> Option<String> {
        let tab = self.tab()?;
        let sc = tab.screen_cam?;
        let hit = labels(tab, sc);
        if let Some((id, ..)) = hit.into_iter().find(|(_, r, _)| r.expand(3.0).contains(p)) {
            return Some(id);
        }
        let path = tab.layout.hit_path(&tab.doc, sc.world(p));
        pick(tab, &path, deep)
    }

    pub fn canvas_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.canvas_focus, cx);
        self.canvas.committing = self.commit_typed(cx);
        let p = paint::pos(e.position);
        self.canvas.pointer = Some(p);
        self.canvas.press = Some(Press {
            at: p,
            button: e.button,
            modifiers: e.modifiers,
            dragging: false,
            last: p,
        });
        if e.button == MouseButton::Right {
            // Right-click selects what's under the pointer (unless it's already selected); the menu opens on its own.
            let target = self.target_at(p, cmd(&e.modifiers));
            let w = self.world(p);
            if let Some(tab) = self.tab_mut() {
                if !target.as_ref().is_some_and(|t| tab.is_selected(t)) {
                    tab.select(target);
                }
                tab.menu_at = w;
            }
            self.canvas.press = None;
        }
        if e.button == MouseButton::Left && !self.canvas.space {
            self.mark_text(p, e.click_count, e.modifiers.shift);
        }
        cx.notify();
    }

    /// A press in the text being edited: the caret, or a selection when it's dragged or clicked again.
    fn mark_text(&mut self, p: Pos2, count: usize, extend: bool) {
        let Some(tab) = self.tab_mut() else { return };
        let Some((i, true)) = text_index(tab, p) else {
            return;
        };
        let ed = tab.editing.as_mut().unwrap();
        let text = tab.doc["nodes"][&ed.id]["textValue"].as_str().unwrap_or("");
        let chars: Vec<char> = text.chars().collect();
        let (anchor, caret) = match count {
            0 | 1 if extend => (ed.anchor, i),
            0 | 1 => (i, i),
            2 => {
                let word = word_at(&chars, i);
                (word.start, word.end)
            }
            _ => (0, chars.len()),
        };
        (ed.anchor, ed.caret) = (anchor, caret);
        if count < 2 {
            tab.drag = Some(Drag::Text);
        }
        // Not a click: that would pick a layer.
        if let Some(press) = &mut self.canvas.press {
            press.dragging = true;
        }
    }

    pub fn canvas_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let p = paint::pos(e.position);
        let inside = self.canvas.rect().contains(p);
        self.canvas.modifiers = e.modifiers;
        if inside || self.canvas.press.is_some() {
            self.canvas.pointer = Some(p);
        } else if self.canvas.pointer.take().is_none() {
            return;
        }
        let Some(i) = self.active else { return };
        let world = self.world(p);
        if let Some(w) = world.filter(|_| inside) {
            self.tabs[i].last_world = Some(w);
        }
        // Hover target
        let deep = cmd(&e.modifiers);
        if self.tabs[i].drag.is_none()
            && matches!(self.tabs[i].tool, Tool::Select | Tool::Comment)
            && self.canvas.press.is_none()
        {
            // The Comment tool points at the innermost layer.
            let deep = deep || self.tabs[i].tool == Tool::Comment;
            let h = if inside {
                self.target_at(p, deep)
            } else {
                None
            };
            self.tabs[i].hover = h;
        }
        let Some(press) = &mut self.canvas.press else {
            cx.notify();
            return;
        };
        let delta = p - press.last;
        press.last = p;
        if !press.dragging {
            if press.at.distance(p) < 3.0 {
                return;
            }
            press.dragging = true;
            let (at, button, m) = (press.at, press.button, press.modifiers);
            self.drag_start(at, button, m);
        }
        self.drag_update(p, delta);
        cx.notify();
    }

    fn drag_start(&mut self, start_screen: Pos2, button: MouseButton, m: Modifiers) {
        let srv = self.server.clone();
        let space = self.canvas.space;
        let label_target = self.target_at(start_screen, cmd(&m));
        let Some(tab) = self.tab_mut() else { return };
        let Some(sc) = tab.screen_cam else { return };
        let start = sc.world(start_screen);
        // A drag that starts inside a selected layer moves that layer (a click still picks what's inside it).
        let label_target = if cmd(&m) {
            label_target
        } else {
            tab.layout
                .hit_path(&tab.doc, start)
                .into_iter()
                .rev()
                .find(|n| tab.is_selected(n))
                .or(label_target)
        };
        finish_editing(tab, &srv);
        let panning = space || tab.tool == Tool::Hand || button == MouseButton::Middle;
        if panning {
            self.canvas.auto_fit = None;
        }
        let Some(tab) = self.tab_mut() else { return };
        tab.drag_orig = Some(tab.doc.clone());
        let sel_handle = tab
            .selection
            .as_ref()
            .filter(|_| tab.also.is_empty())
            .and_then(|s| layer_handle_at(tab, s, sc, start_screen));
        tab.drag = if panning {
            Some(Drag::Pan)
        } else {
            match tab.tool {
                Tool::Select => {
                    let anchor = tab.path_edit.clone().and_then(|id| {
                        let k = tab
                            .path_anchors(&id)
                            .iter()
                            .position(|a| (sc.pos(*a) - start_screen).length() < 6.0)?;
                        Some((id, k))
                    });
                    if let Some((id, k)) = anchor {
                        Some(Drag::PathPoint { id, k, start })
                    } else if let (Some(h), Some(id)) = (sel_handle, tab.selection.clone()) {
                        let parent =
                            canvas::parent_of(&tab.doc, &id).and_then(|p| tab.layout.rect(&p));
                        let others = tab.snap_targets(std::slice::from_ref(&id));
                        let xf = tab.layout.xf(&id);
                        Some(Drag::Resize {
                            rect: tab.layout.rect(&id).unwrap_or(Rect::ZERO),
                            id,
                            handle: h,
                            start: xf.inverse().apply(start),
                            parent,
                            others,
                            xf,
                        })
                    } else {
                        let target = label_target;
                        match &target {
                            None => {
                                let base = if m.shift { tab.selected() } else { vec![] };
                                tab.set_selected(base.clone());
                                Some(Drag::Marquee { start, base })
                            }
                            Some(t) if tab.is_selected(t) => None,
                            Some(t) if m.shift => {
                                tab.toggle_selected(t.clone());
                                None
                            }
                            Some(t) => {
                                tab.select(Some(t.clone()));
                                None
                            }
                        }
                        .or_else(|| {
                            target.and_then(|id| {
                                let movable = |n: &str| tab.is_free(n);
                                if movable(&id) {
                                    let group = if tab.is_selected(&id) {
                                        tab.selected()
                                    } else {
                                        vec![id.clone()]
                                    };
                                    let items: Vec<(String, Pos2)> = group
                                        .into_iter()
                                        .filter(|n| movable(n))
                                        .map(|n| {
                                            let st = canvas::styles(&tab.doc, &n);
                                            let orig = Pos2::new(
                                                st.get("left").and_then(canvas::num).unwrap_or(0.0),
                                                st.get("top").and_then(canvas::num).unwrap_or(0.0),
                                            );
                                            (n, orig)
                                        })
                                        .collect();
                                    let ids: Vec<String> =
                                        items.iter().map(|(n, _)| n.clone()).collect();
                                    let bounds = ids
                                        .iter()
                                        .filter_map(|n| tab.layout.rect(n))
                                        .reduce(|a, b| a.union(b))
                                        .unwrap_or(Rect::NOTHING);
                                    Some(Drag::Move {
                                        items,
                                        start,
                                        bounds,
                                        others: tab.snap_targets(&ids),
                                    })
                                } else {
                                    let r = tab.layout.rect(&id)?;
                                    Some(Drag::Reorder {
                                        grab: start - r.min,
                                        size: r.size(),
                                        id,
                                    })
                                }
                            })
                        })
                    }
                }
                // Pen: press places a point, dragging pulls out its curve handle.
                Tool::Pen
                    if tab.pen.len() >= 3
                        && (sc.pos(tab.pen[0].0) - start_screen).length() < 8.0 =>
                {
                    tab.finish_pen(&srv, true);
                    None
                }
                Tool::Pen => {
                    tab.pen.push((start, Vec2::ZERO));
                    Some(Drag::PenHandle)
                }
                Tool::Frame | Tool::Rect => {
                    let path = tab.layout.hit_path(&tab.doc, start);
                    let parent = path
                        .iter()
                        .rev()
                        .find(|id| !tab.is_text(id))
                        .cloned()
                        .unwrap_or(tab.page.clone());
                    Some(Drag::Create {
                        start,
                        parent,
                        tool: tab.tool,
                    })
                }
                _ => None,
            }
        };
    }

    fn drag_update(&mut self, p: Pos2, delta: Vec2) {
        let Some(tab) = self.tab_mut() else { return };
        let (Some(sc), Some(drag)) = (tab.screen_cam, &tab.drag) else {
            return;
        };
        let w = sc.world(p);
        match drag {
            Drag::PenHandle => {
                if let Some(last) = tab.pen.last_mut() {
                    last.1 = w - last.0;
                }
            }
            Drag::PathPoint { .. } => {}
            Drag::Text => {
                let i = text_index(tab, p);
                if let Some((ed, (i, _))) = tab.editing.as_mut().zip(i) {
                    ed.caret = i;
                }
            }
            Drag::Pan => {
                if let Some(c) = &mut tab.cam {
                    c.origin += delta;
                }
            }
            Drag::Move {
                items,
                start,
                bounds,
                others,
            } => {
                let d = w - *start;
                let d = d + snap::snap(
                    bounds.translate(d),
                    others,
                    SNAP_PX / sc.zoom,
                    snap::ALL,
                    snap::ALL,
                    true,
                );
                let ids: Vec<String> = items.iter().map(|(id, _)| id.clone()).collect();
                for (id, orig) in items.clone() {
                    let p = orig + d;
                    let n = &mut tab.doc["nodes"][id.as_str()]["styles"];
                    n["left"] = json!(p.x.round());
                    n["top"] = json!(p.y.round());
                }
                tab.layout.preview_translate(&tab.doc, &ids, d);
            }
            Drag::Marquee { start, base } => {
                let r = Rect::from_two_pos(*start, w);
                let mut ids = base.clone();
                for it in tab
                    .layout
                    .items
                    .iter()
                    .filter(|i| i.depth == 0 && i.rect.intersects(r))
                {
                    if !ids.contains(&it.id) {
                        ids.push(it.id.clone());
                    }
                }
                tab.set_selected(ids);
            }
            Drag::Resize {
                id,
                handle,
                start,
                rect: r0,
                parent,
                others,
                xf,
            } => {
                let turned = *xf != canvas::Xf::ID;
                let d = xf.inverse().apply(w) - *start;
                let mut r = *r0;
                match handle.0 {
                    -1 => r.min.x = (r0.min.x + d.x).min(r0.max.x - 1.0),
                    1 => r.max.x = (r0.max.x + d.x).max(r0.min.x + 1.0),
                    _ => {}
                }
                match handle.1 {
                    -1 => r.min.y = (r0.min.y + d.y).min(r0.max.y - 1.0),
                    1 => r.max.y = (r0.max.y + d.y).max(r0.min.y + 1.0),
                    _ => {}
                }
                // Only the edges being dragged snap (not on turned layers: their edges aren't the guides').
                let lines = |h: i8| [h == -1 && !turned, false, h == 1 && !turned];
                let s = snap::snap(
                    r,
                    others,
                    SNAP_PX / sc.zoom,
                    lines(handle.0),
                    lines(handle.1),
                    false,
                );
                if turned {
                    // It turns about its centre, which moves as it resizes: shift it so the corner (or edge)
                    // opposite the handle stays put on the canvas.
                    let st = canvas::styles(&tab.doc, id);
                    let pick = |h: i8, lo: f32, hi: f32, mid: f32| match h {
                        -1 => hi,
                        1 => lo,
                        _ => mid,
                    };
                    let anchor = |r: Rect| {
                        Pos2::new(
                            pick(handle.0, r.min.x, r.max.x, r.center().x),
                            pick(handle.1, r.min.y, r.max.y, r.center().y),
                        )
                    };
                    let parent_xf = xf.then(&canvas::Xf::local(&st, *r0).inverse());
                    let was = xf.apply(anchor(*r0));
                    let now = parent_xf.then(&canvas::Xf::local(&st, r)).apply(anchor(r));
                    let lin = canvas::Xf {
                        e: 0.0,
                        f: 0.0,
                        ..parent_xf
                    };
                    let t = lin.inverse().apply(was + (Pos2::ZERO - now));
                    r = r.translate(t.to_vec2());
                }
                match handle.0 {
                    -1 => r.min.x = (r.min.x + s.x).min(r.max.x - 1.0),
                    1 => r.max.x = (r.max.x + s.x).max(r.min.x + 1.0),
                    _ => {}
                }
                match handle.1 {
                    -1 => r.min.y = (r.min.y + s.y).min(r.max.y - 1.0),
                    1 => r.max.y = (r.max.y + s.y).max(r.min.y + 1.0),
                    _ => {}
                }
                let (id, handle, parent) = (id.clone(), *handle, *parent);
                let st = canvas::styles(&tab.doc, &id);
                let positioned = tab.is_root(&id)
                    || st.get("position").and_then(|v| v.as_str()) == Some("absolute");
                let n = &mut tab.doc["nodes"][id.as_str()]["styles"];
                if handle.0 != 0 {
                    n["width"] = json!(r.width().round());
                }
                if handle.1 != 0 {
                    n["height"] = json!(r.height().round());
                }
                if positioned {
                    let base = parent.map_or(Pos2::ZERO, |p| p.min);
                    n["left"] = json!((r.min.x - base.x).round());
                    n["top"] = json!((r.min.y - base.y).round());
                }
                // Resizing can reflow descendants and clips, but only inside its own top-level frame;
                // pure moves stay on the cheap preview path.
                let mut root = id;
                while let Some(p) = canvas::parent_of(&tab.doc, &root).filter(|p| *p != tab.page) {
                    root = p;
                }
                tab.rev += 1;
                let fonts = crate::fonts::count();
                tab.layout.relayout_root(&tab.doc, &root);
                tab.layout_key = Some((tab.rev, tab.page.clone(), fonts));
            }
            Drag::Create { .. } | Drag::Reorder { .. } => {}
        }
        // Smart guides follow the moved/resized layers.
        let tab = self.tab_mut().unwrap();
        tab.guides = match &tab.drag {
            Some(Drag::Move { items, others, .. }) => {
                let moving = items
                    .iter()
                    .filter_map(|(n, _)| tab.layout.rect(n))
                    .reduce(|a, b| a.union(b));
                moving.map(|r| snap::guides(r, others)).unwrap_or_default()
            }
            Some(Drag::Resize { id, others, .. }) => tab
                .layout
                .rect(id)
                .map(|r| snap::guides(r, others))
                .unwrap_or_default(),
            _ => Default::default(),
        };
    }

    pub fn canvas_up(
        &mut self,
        e: &MouseUpEvent,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The next draw gives a typed value to the selected layer, so keep the selection until after it.
        if std::mem::take(&mut self.canvas.committing) {
            // Without the press, moving on now doesn't start a drag.
            let (e, press) = (e.clone(), self.canvas.press.take());
            return cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |ws, window, cx| {
                    ws.canvas.press = press;
                    ws.canvas_up(&e, click_count, window, cx)
                });
            });
        }
        let Some(press) = self.canvas.press.take() else {
            return;
        };
        let p = paint::pos(e.position);
        let srv = self.server.clone();
        let world = self.world(p);
        if press.dragging {
            let Some(tab) = self.tab_mut() else { return };
            let orig = tab.drag_orig.take();
            tab.guides = Default::default();
            match tab.drag.take() {
                Some(d @ (Drag::Move { .. } | Drag::Resize { .. })) => {
                    let ids = match d {
                        Drag::Move { items, .. } => items.into_iter().map(|(id, _)| id).collect(),
                        Drag::Resize { id, .. } => vec![id],
                        _ => unreachable!(),
                    };
                    let mut edits = vec![];
                    for id in ids {
                        let st = canvas::styles(&tab.doc, &id);
                        edits.extend(
                            ["left", "top", "width", "height"]
                                .iter()
                                .filter(|k| orig.as_ref().map(|o| &o["nodes"][id.as_str()]["styles"][**k]) != st.get(**k))
                                .filter_map(|k| st.get(*k).map(|v| json!({ "type": "add", "path": format!("/nodes/{id}/styles/{k}"), "value": v }))),
                        );
                    }
                    tab.commit_from(&srv, orig, edits);
                }
                Some(Drag::Reorder { id, grab, .. }) => {
                    if let Some(w) = world {
                        let edits = drop_edits(tab, &id, w, grab);
                        tab.commit_from(&srv, orig, edits);
                    }
                }
                Some(Drag::Create {
                    start,
                    parent,
                    tool,
                }) => {
                    let r = Rect::from_two_pos(start, world.unwrap_or(start));
                    create_at(tab, &srv, &parent, tool, r);
                }
                Some(Drag::PathPoint { id, k, start }) => {
                    if let Some(w) = world {
                        tab.move_path_point(&srv, &id, k, w - start);
                    }
                }
                _ => {}
            }
        } else if press.button == MouseButton::Left && !self.canvas.space {
            self.click(p, press.modifiers, click_count);
        }
        cx.notify();
    }

    fn click(&mut self, p: Pos2, m: Modifiers, count: usize) {
        let srv = self.server.clone();
        let target = self.target_at(p, cmd(&m));
        let innermost = self.target_at(p, true);
        self.comment = None; // a click elsewhere closes it
        let Some(tab) = self.tab_mut() else { return };
        let Some(sc) = tab.screen_cam else { return };
        let w = sc.world(p);
        // Comments: a pin opens its thread in any tool; the Comment tool starts a new one elsewhere.
        let pin = super::comments::pin_at(tab, sc, p);
        if pin.is_some() || tab.tool == Tool::Comment {
            self.comment = Some(match pin {
                Some(id) => super::comments::Popover::Open(id),
                None => super::comments::Popover::New {
                    on: (tab.file.clone(), tab.page.clone()),
                    at: w,
                    node: innermost,
                    input: None,
                },
            });
            return;
        }
        if tab.tool == Tool::Pen {
            // Pen: each click adds a point; the first point closes the shape, a double-click ends it open.
            let close = tab.pen.len() >= 3 && (sc.pos(tab.pen[0].0) - p).length() < 8.0;
            if close {
                tab.finish_pen(&srv, true);
            } else if count >= 2 {
                tab.finish_pen(&srv, false);
            } else {
                tab.pen.push((w, Vec2::ZERO));
            }
            return;
        }
        if tab.tool != Tool::Select && tab.editing.is_some() {
            // Emptied text goes away, so do this before looking for the frame under the pointer.
            finish_editing(tab, &srv);
            tab.ensure_layout();
        }
        let path = tab.layout.hit_path(&tab.doc, w);
        if count >= 2
            && tab.tool == Tool::Select
            && let Some(id) = tab
                .selection
                .clone()
                .filter(|s| !tab.path_anchors(s).is_empty())
            && path.contains(&id)
        {
            tab.path_edit = Some(id);
            return;
        }
        if count >= 2 && tab.tool == Tool::Select {
            let sel = tab.selection.clone();
            match sel.as_ref().and_then(|s| path.iter().position(|x| x == s)) {
                Some(i) if tab.is_text(&path[i]) => start_editing(tab, &path[i].clone()),
                Some(i) if i + 1 < path.len() => {
                    let next = path[i + 1].clone();
                    if tab.is_text(&next) && path.len() == i + 2 {
                        start_editing(tab, &next);
                    } else {
                        tab.select(Some(next));
                    }
                }
                _ => {}
            }
            // The caret goes where the click was.
            if let Some((i, true)) = text_index(tab, p) {
                let ed = tab.editing.as_mut().unwrap();
                (ed.anchor, ed.caret) = (i, i);
            }
            return;
        }
        match tab.tool {
            Tool::Select => {
                if tab.editing.as_ref().is_some_and(|e| !path.contains(&e.id)) {
                    finish_editing(tab, &srv);
                }
                if tab.editing.is_none() {
                    match target {
                        Some(t) if m.shift => tab.toggle_selected(t),
                        t => tab.select(t),
                    }
                }
            }
            Tool::Frame | Tool::Rect => {
                let parent = path
                    .iter()
                    .rev()
                    .find(|id| !tab.is_text(id))
                    .cloned()
                    .unwrap_or(tab.page.clone());
                let size = if tab.tool == Tool::Rect {
                    Vec2::splat(100.0)
                } else if parent == tab.page {
                    Vec2::new(400.0, 300.0)
                } else {
                    Vec2::new(120.0, 80.0)
                };
                let tool = tab.tool;
                create_at(tab, &srv, &parent, tool, Rect::from_min_size(w, size));
            }
            Tool::Text => {
                let parent = path
                    .iter()
                    .rev()
                    .find(|id| !tab.is_text(id))
                    .cloned()
                    .unwrap_or(tab.page.clone());
                let styles = if parent == tab.page {
                    json!({ "left": w.x.round(), "top": w.y.round(), "fontSize": 32, "color": "#FFFFFF" })
                } else {
                    json!({ "fontSize": 24, "color": "#000000" })
                };
                let id = tab.create(&srv, &parent, "Text", "Text", styles, Some(""));
                start_editing(tab, &id);
                tab.tool = Tool::Select;
            }
            Tool::Hand | Tool::Comment | Tool::Pen => {}
        }
    }

    pub fn canvas_scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        self.canvas.auto_fit = None;
        let Some(tab) = self.tab_mut() else { return };
        let (Some(cam), Some(rect)) = (&mut tab.cam, tab.canvas_rect) else {
            return;
        };
        let d = e.delta.pixel_delta(px(20.));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if e.modifiers.control || e.modifiers.platform {
            // Ctrl+scroll (and a touchpad pinch, which arrives as Ctrl+scroll on many setups) zooms at the pointer.
            zoom_at(cam, paint::pos(e.position) - rect.min, (dy * 0.01).exp());
        } else if e.modifiers.shift && dx == 0.0 {
            cam.origin.x += dy;
        } else {
            cam.origin += Vec2::new(dx, dy);
        }
        cx.notify();
    }

    pub fn canvas_pinch(&mut self, e: &PinchEvent, cx: &mut Context<Self>) {
        self.canvas.auto_fit = None;
        let Some(tab) = self.tab_mut() else { return };
        let (Some(cam), Some(rect)) = (&mut tab.cam, tab.canvas_rect) else {
            return;
        };
        zoom_at(cam, paint::pos(e.position) - rect.min, 1.0 + e.delta);
        cx.notify();
    }

    /// Keys while a text layer is edited in place. Returns false for keys it leaves to the app.
    pub fn edit_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let srv = self.server.clone();
        let Some(tab) = self.tab_mut() else {
            return false;
        };
        let Some(ed) = &tab.editing else {
            return false;
        };
        let text = &tab.doc["nodes"][&ed.id]["textValue"];
        let chars: Vec<char> = text.as_str().unwrap_or("").chars().collect();
        let caret = ed.caret.min(chars.len());
        // An agent may have made the text shorter.
        let marked =
            ed.anchor.min(ed.caret).min(chars.len())..ed.anchor.max(ed.caret).min(chars.len());
        let (ks, m) = (&e.keystroke, e.keystroke.modifiers);
        let by_word = cmd(&m);
        let back = || match by_word {
            true => {
                let blank = chars[..caret]
                    .iter()
                    .rev()
                    .take_while(|c| c.is_whitespace());
                word_at(&chars, caret - blank.count())
                    .start
                    .min(caret.saturating_sub(1))
            }
            false => caret.saturating_sub(1),
        };
        let on = || match by_word {
            true => {
                let blank = chars[caret..].iter().take_while(|c| c.is_whitespace());
                word_at(&chars, caret + blank.count() + 1)
                    .end
                    .max(caret + 1)
            }
            false => caret + 1,
        };
        // Up and down keep the caret's place across; past the first or last line, they go to its end.
        let row = |down: bool| {
            let Some((_, g)) = editing_text(tab) else {
                return caret;
            };
            let (at, h) = g.caret(caret);
            let y = at.y + if down { h + 1.0 } else { -1.0 };
            match () {
                _ if y < 0.0 => 0,
                _ if y >= g.size().y => chars.len(),
                _ => g.index_at(Pos2::new(at.x, y)),
            }
        };
        let to = match ks.key.as_str() {
            "left" if !marked.is_empty() && !m.shift => Some(marked.start),
            "right" if !marked.is_empty() && !m.shift => Some(marked.end),
            "left" => Some(back()),
            "right" => Some(on().min(chars.len())),
            "up" => Some(row(false)),
            "down" => Some(row(true)),
            "home" if by_word => Some(0),
            "end" if by_word => Some(chars.len()),
            "home" => {
                let line = chars[..caret].iter().rev().take_while(|c| **c != '\n');
                Some(caret - line.count())
            }
            "end" => {
                let line = chars[caret..].iter().take_while(|c| **c != '\n');
                Some(caret + line.count())
            }
            _ => None,
        };
        if let Some(to) = to {
            let ed = tab.editing.as_mut().unwrap();
            ed.caret = to;
            if !m.shift {
                ed.anchor = to;
            }
            cx.notify();
            return true;
        }
        let looks = [
            ("b", Toggle::Bold),
            ("i", Toggle::Italic),
            ("u", Toggle::Underline),
        ];
        match ks.key.as_str() {
            "escape" => finish_editing(tab, &srv),
            "backspace" if marked.is_empty() => {
                let from = back();
                type_text(tab, from..caret, "");
            }
            "delete" if marked.is_empty() => {
                let to = on().min(chars.len());
                type_text(tab, caret..to, "");
            }
            "backspace" | "delete" => type_text(tab, marked, ""),
            "enter" => type_text(tab, marked, "\n"),
            "a" if cmd(&m) => {
                let ed = tab.editing.as_mut().unwrap();
                (ed.anchor, ed.caret) = (0, chars.len());
            }
            k @ ("c" | "x") if cmd(&m) => {
                if !marked.is_empty() {
                    let text: String = chars[marked.clone()].iter().collect();
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
                    if k == "x" {
                        type_text(tab, marked, "");
                    }
                }
            }
            "v" if cmd(&m) => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    type_text(tab, marked, &t.replace("\r\n", "\n"));
                }
            }
            k if cmd(&m) && looks.iter().any(|l| l.0 == k) => {
                let look = looks.iter().find(|l| l.0 == k).unwrap().1;
                tab.toggle_look(&srv, look);
            }
            _ => match &ks.key_char {
                Some(s) if !m.control && !m.platform && !m.function => type_text(tab, marked, s),
                _ => return !cmd(&m),
            },
        }
        cx.notify();
        true
    }

    /// Everything the canvas shows this frame, as shapes in window coordinates.
    pub fn record_canvas(&self, rect: Rect, still: bool) -> Vec<(Rect, Shape)> {
        let Some(tab) = self.tab() else { return vec![] };
        let Some(cam) = tab.cam else { return vec![] };
        let sc = screen(cam, rect);
        let world = self.canvas.pointer.map(|p| sc.world(p));
        let page = page_color(tab);
        let alt = self.canvas.modifiers.alt;
        let painter = &Painter::new(rect);
        {
            painter.rect_filled(rect, 0.0, page);
            canvas::paint(painter, &tab.doc, &tab.layout, sc, None);
            for (id, r, label) in labels(tab, sc) {
                let col = if is_linked(tab, &id) {
                    COMPONENT
                } else if tab.is_selected(&id) {
                    TEXT
                } else {
                    DIM
                };
                painter.text(
                    r.min,
                    Align2::LEFT_TOP,
                    label,
                    FontId::proportional(13.0),
                    col,
                );
                working(painter, tab, sc, &id, r, still);
            }
            overlays(painter, tab, sc, world, alt);
            super::comments::paint_pins(painter, tab, sc);
            caret_line(painter, tab, sc);
        }
        painter.take()
    }
}

/// Window-level pointer handlers for the canvas (a drag keeps going outside it).
fn canvas_events(entity: &Entity<Workspace>, hitbox: &Hitbox, window: &mut Window) {
    let (e, h) = (entity.clone(), hitbox.clone());
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx: &mut App| {
        if phase == DispatchPhase::Bubble && h.is_hovered(window) {
            e.update(cx, |ws, cx| {
                ws.canvas.press_count = ev.click_count;
                ws.canvas_down(ev, window, cx)
            });
        }
    });
    let e = entity.clone();
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx: &mut App| {
        if phase == DispatchPhase::Bubble {
            e.update(cx, |ws, cx| ws.canvas_move(ev, cx));
        }
    });
    let e = entity.clone();
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx: &mut App| {
        if phase == DispatchPhase::Bubble {
            e.update(cx, |ws, cx| {
                let n = ws.canvas.press_count;
                ws.canvas_up(ev, n, window, cx)
            });
        }
    });
    let (e, h) = (entity.clone(), hitbox.clone());
    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx: &mut App| {
        if phase == DispatchPhase::Bubble && h.is_hovered(window) {
            e.update(cx, |ws, cx| ws.canvas_scroll(ev, cx));
        }
    });
    let (e, h) = (entity.clone(), hitbox.clone());
    window.on_mouse_event(move |ev: &PinchEvent, phase, window, cx: &mut App| {
        if phase == DispatchPhase::Bubble && h.is_hovered(window) {
            e.update(cx, |ws, cx| ws.canvas_pinch(ev, cx));
        }
    });
}

/// The caret and selection of in-place text editing, from the same galley the canvas drew.
fn caret_line(painter: &Painter, tab: &Tab, sc: Cam) {
    let Some((ed, (at, g))) = tab.editing.as_ref().zip(editing_text(tab)) else {
        return;
    };
    for r in g.marked(ed.marked()) {
        painter.rect_filled(r.translate(at.to_vec2()), 0.0, ACCENT.gamma_multiply(0.3));
    }
    let (c, h) = g.caret(ed.caret);
    let top = at + c.to_vec2();
    let h = h.max(12.0 * sc.zoom);
    painter.line_segment([top, top + Vec2::new(0.0, h)], Stroke::new(1.5, ACCENT));
    if let Some(r) = tab.layout.rect(&ed.id) {
        painter.rect_stroke(
            sc.to_screen(r),
            0.0,
            Stroke::new(1.0, ACCENT.gamma_multiply(0.6)),
            StrokeKind::Outside,
        );
    }
}

/// Selection, hover, handles, size badge, marquee, drop targets, guides, measurements and cursors.
fn overlays(painter: &Painter, tab: &Tab, sc: Cam, world: Option<Pos2>, alt: bool) {
    let stroke = |r: Rect, w: f32, c: Color32| {
        painter.rect_stroke(r, 0.0, Stroke::new(w, c), StrokeKind::Outside)
    };
    // The Pen tool's path so far, with a segment to the pointer.
    if !tab.pen.is_empty() {
        let mut pts = tab.pen.clone();
        if let Some(w) = world.filter(|_| !matches!(tab.drag, Some(Drag::PenHandle))) {
            pts.push((w, Vec2::ZERO));
        }
        let d = canvas::path_data(&pts, Pos2::ZERO, false);
        for (line, _) in canvas::path_points(&d) {
            let line: Vec<Pos2> = line.into_iter().map(|q| sc.pos(q)).collect();
            painter.add(Shape::line(line, Stroke::new(1.0, ACCENT)));
        }
        if let Some(&(a, h)) = tab.pen.last().filter(|l| l.1 != Vec2::ZERO) {
            // The handle being pulled, mirrored through its point.
            painter.line_segment([sc.pos(a - h), sc.pos(a + h)], Stroke::new(1.0, ACCENT));
            for e in [a - h, a + h] {
                painter.circle_filled(sc.pos(e), 3.0, ACCENT);
            }
        }
        for (q, _) in &tab.pen {
            painter.circle(sc.pos(*q), 3.5, Color32::WHITE, Stroke::new(1.0, ACCENT));
        }
    }
    // Point editing: the path's anchors; the one being dragged follows the pointer.
    if let Some(id) = &tab.path_edit {
        let dragging = match (&tab.drag, world) {
            (Some(Drag::PathPoint { k, start, .. }), Some(w)) => Some((*k, w - *start)),
            _ => None,
        };
        for (i, a) in tab.path_anchors(id).into_iter().enumerate() {
            let a = match dragging {
                Some((k, d)) if k == i => a + d,
                _ => a,
            };
            let h = Rect::from_center_size(sc.pos(a), Vec2::splat(7.0));
            painter.rect_filled(h, 1.0, Color32::WHITE);
            painter.rect_stroke(h, 1.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        }
    }
    // A layer's outline, turned with it when it's rotated or flipped.
    let outline = |id: &str| {
        if let Some(c) = tab.layout.corners(id, sc) {
            painter.add(Shape::closed_line(c.to_vec(), Stroke::new(1.0, ACCENT)));
        }
    };
    if let Some(h) = tab.hover.as_ref().filter(|h| !tab.is_selected(h)) {
        outline(h);
    }
    for extra in &tab.also {
        outline(extra);
    }
    let badge = |text: String, center_top: Pos2| {
        // The size badge: mono at 11 px on a 20 px blue pill, 6 px under the selection.
        let g = crate::text::line(text, FontId::monospace(11.0), Color32::WHITE);
        let b = Rect::from_center_size(
            Pos2::new(center_top.x, center_top.y + 10.0),
            Vec2::new(g.size().x + 12.0, 20.0),
        );
        painter.rect_filled(b, 4.0, ACCENT);
        painter.galley(b.min + Vec2::new(6.0, (20.0 - g.size().y) / 2.0), g);
    };
    if !tab.also.is_empty()
        && let Some(all) = tab
            .selected()
            .iter()
            .filter_map(|s| tab.layout.rect(s))
            .reduce(|a, b| a.union(b))
    {
        let r = sc.to_screen(all);
        badge(
            format!("{} selected", tab.selected().len()),
            Pos2::new(r.center().x, r.bottom() + 8.0),
        );
    }
    if let (Some(Drag::Marquee { start, .. }), Some(w)) = (&tab.drag, world) {
        let r = sc.to_screen(Rect::from_two_pos(*start, w));
        painter.rect_filled(r, 0.0, ACCENT.gamma_multiply(0.10));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
    }
    if let Some(sel) = tab.selection.clone() {
        if let Some(parent) = canvas::parent_of(&tab.doc, &sel).filter(|p| *p != tab.page)
            && let Some(r) = tab.layout.rect(&parent)
        {
            let r = sc.to_screen(r);
            let pts = [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
                r.left_top(),
            ];
            painter.extend(Shape::dashed_line(
                &pts,
                Stroke::new(1.0, ACCENT.gamma_multiply(0.8)),
                4.0,
                3.0,
            ));
        }
        if let Some(wr) = tab.layout.rect(&sel) {
            let turned = tab.layout.xf(&sel) != canvas::Xf::ID;
            let r = if turned {
                Rect::from_points(&tab.layout.corners(&sel, sc).unwrap())
            } else {
                sc.to_screen(wr)
            };
            outline(&sel);
            if tab.editing.is_none() && tab.also.is_empty() {
                // Handles sit on the layer's corners, turned with it.
                for c in tab.layout.corners(&sel, sc).unwrap_or([
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                ]) {
                    let h = Rect::from_center_size(c, Vec2::splat(8.0));
                    painter.rect_filled(h, 1.0, Color32::WHITE);
                    painter.rect_stroke(h, 1.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
                }
                let s = canvas::styles(&tab.doc, &sel);
                let word = |k: &str| match size_mode(s.get(k)) {
                    SizeMode::Fill => "Fill ",
                    SizeMode::Fit => "Fit ",
                    SizeMode::Fixed => "",
                };
                badge(
                    format!(
                        "{}{} × {}{}",
                        word("width"),
                        fmt_num(wr.width()),
                        word("height"),
                        fmt_num(wr.height())
                    ),
                    Pos2::new(r.center().x, r.bottom() + 6.0),
                );
            }
        }
    }
    if let (Some(Drag::Reorder { id, grab, size }), Some(w)) = (&tab.drag, world) {
        let ghost = sc.to_screen(Rect::from_min_size(w - *grab, *size));
        painter.rect_filled(ghost, 2.0, ACCENT.gamma_multiply(0.10));
        painter.rect_stroke(ghost, 2.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        match drop_target(tab, id, w) {
            Some(DropTarget { parent, line, .. }) => {
                if let Some(r) = tab.layout.rect(&parent) {
                    stroke(sc.to_screen(r), 1.0, ACCENT);
                }
                painter.line_segment([sc.pos(line.0), sc.pos(line.1)], Stroke::new(3.0, ACCENT));
            }
            None => {
                let g =
                    crate::text::line("New artboard", FontId::proportional(12.0), Color32::WHITE);
                let b = Rect::from_min_size(
                    ghost.left_top() - Vec2::new(0.0, g.size().y + 10.0),
                    g.size() + Vec2::new(12.0, 6.0),
                );
                painter.rect_filled(b, 4.0, ACCENT);
                painter.galley(b.min + Vec2::new(6.0, 3.0), g);
            }
        }
    }
    if let (Some(Drag::Create { start, .. }), Some(w)) = (&tab.drag, world) {
        let r = sc.to_screen(Rect::from_two_pos(*start, w));
        painter.rect_filled(r, 0.0, ACCENT.gamma_multiply(0.12));
        painter.rect_stroke(r, 0.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    }
    for [a, b] in &tab.guides.lines {
        painter.line_segment([sc.pos(*a), sc.pos(*b)], Stroke::new(1.0, GUIDE));
    }
    for &[a, b] in &tab.guides.gaps {
        measure_line(painter, sc.pos(a), sc.pos(b), SPACING, a.distance(b));
    }
    // Alt + hover measures from the selection.
    if let (Some(s), Some(h)) = (
        tab.selection.as_ref().and_then(|s| tab.layout.rect(s)),
        tab.hover.as_ref().and_then(|h| tab.layout.rect(h)),
    ) && alt
        && tab.drag.is_none()
        && tab.hover != tab.selection
    {
        stroke(sc.to_screen(h), 1.0, GUIDE);
        for [a, b] in snap::measure(s, h) {
            measure_line(painter, sc.pos(a), sc.pos(b), GUIDE, a.distance(b));
        }
    }
    if let Some(p) = tab.agent_cursor {
        let p = sc.pos(p);
        painter.add(Shape::convex_polygon(
            vec![
                p,
                p + Vec2::new(0.0, 16.0),
                p + Vec2::new(4.5, 12.0),
                p + Vec2::new(11.0, 11.0),
            ],
            COMPONENT,
            Stroke::new(1.0, Color32::WHITE),
        ));
        let g = crate::text::line("Agent", FontId::proportional(12.0), Color32::WHITE);
        let r = Rect::from_min_size(p + Vec2::new(12.0, 14.0), g.size() + Vec2::new(12.0, 6.0));
        painter.rect_filled(r, 5.0, COMPONENT);
        painter.galley(r.min + Vec2::new(6.0, 3.0), g);
    }
}

/// A distance: a line with end ticks and its length (world units) in a pill at the middle.
fn measure_line(painter: &Painter, a: Pos2, b: Pos2, color: Color32, len: f32) {
    let stroke = Stroke::new(1.0, color);
    painter.line_segment([a, b], stroke);
    let n = (b - a).normalized().rot90() * 4.0;
    for p in [a, b] {
        painter.line_segment([p - n, p + n], stroke);
    }
    let g = crate::text::line(fmt_num(len), FontId::proportional(11.0), Color32::WHITE);
    let r = Rect::from_center_size(a + (b - a) / 2.0, g.size() + Vec2::new(8.0, 4.0));
    painter.rect_filled(r, 3.0, color);
    painter.galley(r.min + Vec2::new(4.0, 2.0), g);
}
