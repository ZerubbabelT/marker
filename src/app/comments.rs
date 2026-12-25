//! Comments: pins on the canvas, a composer where you click, a thread popover, and the list
//! the right panel shows while the Comment tool is on. Stored in the file under `comments/{id}`:
//! `{ page, x, y, text, at, resolved, node? }`. With `node` (the layer it was left on),
//! x / y are offsets from that layer's top-left, so the pin moves with it; else world space.
use super::Workspace;
use crate::draw::{Align2, CornerRadius, Painter};
use crate::editor::tab::{Tab, Tool};
use crate::geom::{Color32, Pos2, Rect, Vec2};
use crate::text::FontId;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use serde_json::{Value, json};

/// Pins sit with their bottom-left corner on the spot: a 24 px bubble, square at that corner.
const PIN: f32 = 24.0;

/// The page's open comments, oldest first: (id, world point, number, text).
pub fn open_on_page(t: &Tab) -> Vec<(String, Pos2, usize, String)> {
    let (doc, page) = (&t.doc, t.page.as_str());
    let mut all: Vec<(String, &Value)> = doc["comments"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v)).collect())
        .unwrap_or_default();
    all.sort_by(|a, b| a.1["at"].as_u64().cmp(&b.1["at"].as_u64()));
    all.iter()
        .enumerate()
        .filter(|(_, (_, c))| c["page"].as_str() == Some(page) && c["resolved"] != true)
        .map(|(i, (id, c))| {
            let p = Pos2::new(
                c["x"].as_f64().unwrap_or(0.0) as f32,
                c["y"].as_f64().unwrap_or(0.0) as f32,
            );
            // On a layer: offset from its current top-left (a deleted layer leaves the offset as is).
            let p = match c["node"].as_str().and_then(|n| t.layout.rect(n)) {
                Some(r) => r.min + p.to_vec2(),
                None => p,
            };
            (
                id.clone(),
                p,
                i + 1,
                c["text"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// Who left a comment: the name a share-link viewer gave, or "You" for comments made in the app.
pub fn author(c: &Value) -> String {
    c["author"].as_str().map_or("You".into(), str::to_string)
}

fn pin_rect(screen: Pos2) -> Rect {
    Rect::from_min_size(screen - Vec2::new(0.0, PIN), Vec2::splat(PIN))
}

/// Draw the pins (the canvas overlay painter, screen space).
pub fn paint_pins(painter: &Painter, t: &Tab, cam: crate::canvas::Cam) {
    for (_, w, n, _) in open_on_page(t) {
        let r = pin_rect(cam.pos(w));
        let corner = CornerRadius {
            nw: 12.0,
            ne: 12.0,
            se: 12.0,
            sw: 0.0,
        };
        painter.rect_filled(r.expand(1.0), corner, Color32::from_black_alpha(90));
        painter.rect_filled(r, corner, Color32::WHITE);
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            n.to_string(),
            FontId::proportional(11.0),
            Color32::from_gray(30),
        );
    }
}

/// The open comment under screen point `p`, if any.
pub fn pin_at(t: &Tab, cam: crate::canvas::Cam, p: Pos2) -> Option<String> {
    open_on_page(t)
        .into_iter()
        .rev()
        .find(|(_, w, _, _)| pin_rect(cam.pos(*w)).contains(p))
        .map(|c| c.0)
}

/// What the Comment tool is showing at a spot: a new comment being written, or an existing thread.
pub enum Popover {
    /// `on`: the file and page it's for. `node`: the layer under the pointer when it was placed.
    New {
        on: (String, String),
        at: Pos2,
        node: Option<String>,
        input: Option<Entity<InputState>>,
    },
    Open(String),
}

impl Workspace {
    /// Forget the open comment once its page, or the tool that writes new ones, isn't in front any more.
    pub(super) fn check_comment(&mut self) {
        let keep = match (&self.comment, self.tab()) {
            (Some(Popover::New { on, .. }), Some(t)) => {
                t.tool == Tool::Comment && (&on.0, &on.1) == (&t.file, &t.page)
            }
            (Some(Popover::Open(id)), Some(t)) => open_on_page(t).iter().any(|c| c.0 == *id),
            _ => false,
        };
        if !keep {
            self.comment = None;
        }
    }

    fn post_comment(&mut self, cx: &mut Context<Self>) {
        let Some(Popover::New {
            at,
            node,
            input: Some(input),
            ..
        }) = &self.comment
        else {
            return;
        };
        let text = input.read(cx).value().trim().to_string();
        let (at, node) = (*at, node.clone());
        self.comment = None;
        if text.is_empty() {
            return cx.notify();
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let id = format!("c{now:x}{:x}", rand_suffix());
        self.with_tab(cx, |t, s| {
            let on = node.and_then(|n| Some((t.layout.rect(&n)?.min, n)));
            let p = on.as_ref().map_or(at, |(min, _)| Pos2::ZERO + (at - *min));
            let mut value = json!({ "page": t.page, "x": p.x, "y": p.y, "text": text, "at": now, "resolved": false });
            if let Some((_, n)) = on {
                value["node"] = json!(n);
            }
            t.commit(s, vec![json!({ "type": "add", "path": format!("/comments/{id}"), "value": value })]);
        });
    }

    fn comment_edit(&mut self, id: &str, edit: Value, cx: &mut Context<Self>) {
        let path = format!("/comments/{id}");
        let e = if edit.is_null() {
            json!({ "type": "remove", "path": path })
        } else {
            json!({ "type": "add", "path": format!("{path}/resolved"), "value": edit })
        };
        self.comment = None;
        self.with_tab(cx, |t, s| t.commit(s, vec![e]));
    }

    /// The composer or thread floating beside its pin, in canvas coordinates.
    pub fn comment_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let (cam, rect) = {
            let t = self.tab()?;
            (t.screen_cam?, t.canvas_rect?)
        };
        let (world, body) = match &mut self.comment {
            Some(Popover::New { at, input, .. }) => {
                let at = *at;
                let state = match input {
                    Some(s) => s.clone(),
                    None => {
                        let s =
                            cx.new(|cx| InputState::new(window, cx).placeholder("Leave a comment"));
                        self._subs.push(cx.subscribe_in(
                            &s,
                            window,
                            |ws, _, e: &InputEvent, _, cx| {
                                if matches!(e, InputEvent::PressEnter { .. }) {
                                    ws.post_comment(cx);
                                }
                            },
                        ));
                        s.update(cx, |s, cx| s.focus(window, cx));
                        *input = Some(s.clone());
                        s
                    }
                };
                let body = v_flex()
                    .p(px(8.))
                    .gap(px(8.))
                    .child(Input::new(&state).small())
                    .child(
                        h_flex().justify_end().child(
                            Button::new("comment-send")
                                .xsmall()
                                .label("Send")
                                .on_click(cx.listener(|ws, _, _, cx| ws.post_comment(cx))),
                        ),
                    )
                    .into_any_element();
                (at, body)
            }
            Some(Popover::Open(id)) => {
                let id = id.clone();
                let tab = self.tab()?;
                let c = tab.doc["comments"][&id].clone();
                let at = open_on_page(tab).into_iter().find(|o| o.0 == id)?.1;
                let when = c["at"].as_u64().map_or(String::new(), ago);
                let who = author(&c);
                let (a, b) = (id.clone(), id.clone());
                let body = v_flex()
                    .p(px(12.))
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(div().font_weight(gpui_kit::FontWeight::MEDIUM).child(who))
                            .child(div().text_color(gpui_kit::white().opacity(0.5)).child(when)),
                    )
                    .child(div().child(c["text"].as_str().unwrap_or("").to_string()))
                    .child(
                        h_flex()
                            .pt(px(4.))
                            .gap(px(6.))
                            .justify_end()
                            .child(
                                Button::new("comment-delete")
                                    .xsmall()
                                    .ghost()
                                    .label("Delete")
                                    .on_click(cx.listener(move |ws, _, _, cx| {
                                        ws.comment_edit(&a, Value::Null, cx)
                                    })),
                            )
                            .child(
                                Button::new("comment-resolve")
                                    .xsmall()
                                    .label("Resolve")
                                    .on_click(cx.listener(move |ws, _, _, cx| {
                                        ws.comment_edit(&b, json!(true), cx)
                                    })),
                            ),
                    )
                    .into_any_element();
                (at, body)
            }
            None => return None,
        };
        // The popover: 340 wide, 11 px right of the pin, its 32 px header level with it.
        let p = cam.pos(world) - rect.min.to_vec2();
        Some(
            v_flex()
                .id("comment-popover")
                .absolute()
                .left(px(p.x + 11.))
                .top(px(p.y - 35.))
                .w(px(340.))
                .rounded(px(12.))
                .bg(gpui_kit::rgb(0x2a2a2a))
                .border_1()
                .border_color(gpui_kit::rgb(0x444444))
                .shadow_lg()
                .occlude()
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation()
                })
                .child(
                    h_flex()
                        .h(px(32.))
                        .px(px(6.))
                        .justify_end()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .id("comment-close")
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .cursor_pointer()
                                .text_color(gpui_kit::white().opacity(0.5))
                                .hover(|s| s.bg(gpui_kit::white().opacity(0.05)))
                                .child(Icon::empty().path("icons/x.svg").size(px(8.)))
                                .on_click(cx.listener(|ws, _, _, cx| {
                                    ws.comment = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(body)
                .into_any_element(),
        )
    }

    /// The right panel while the Comment tool is on: the page's open comments, or how to add one.
    pub fn comment_list(&mut self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let Some(tab) = self.tab() else {
            return v_flex();
        };
        let list = open_on_page(tab);
        let authors: Vec<String> = list
            .iter()
            .map(|(id, ..)| author(&tab.doc["comments"][id]))
            .collect();
        let mut col = v_flex().p(px(12.)).gap(px(4.));
        if list.is_empty() {
            return col.child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .text_color(gpui_kit::white().opacity(0.5))
                    .child("Click anywhere on the canvas to place a new comment"),
            );
        }
        for ((id, _, n, text), who) in list.into_iter().zip(authors) {
            let open = matches!(&self.comment, Some(Popover::Open(o)) if *o == id);
            let i = id.clone();
            col = col.child(
                h_flex()
                    .id(SharedString::from(format!("comment-row-{id}")))
                    .gap(px(8.))
                    .p(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(open, |d| d.bg(gpui_kit::rgb(0x3c3c3c)))
                    .hover(|s| s.bg(gpui_kit::rgb(0x333333)))
                    .child(
                        div()
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .bg(gpui_kit::white())
                            .text_color(gpui_kit::rgb(0x1e1e1e))
                            .text_size(px(11.))
                            .child(n.to_string()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(who),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.comment = Some(Popover::Open(i.clone()));
                        cx.notify();
                    })),
            );
        }
        col
    }
}

fn rand_suffix() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u8(0);
    h.finish() as u32
}

fn ago(at: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let secs = now.saturating_sub(at);
    match secs {
        0..60 => "Just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}
