//! Right side: who's here, zoom and share, then the properties of the selection.
use super::connect::copy;
use super::{
    ACCENT, COMPONENT, Workspace, hsla,
    left::{icon, section},
};
use crate::geom::{Pos2, Rect, Vec2};
use crate::{
    canvas, doc,
    editor::{
        fmt_num, parse_value,
        tab::{SizeMode, size_mode},
        token_names, {capitalize, weight_name},
    },
    rich::Toggle,
    server,
};
use gpui_kit::component::{
    ActiveTheme, Disableable, Selectable, Sizable, WindowExt,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    color_picker::{ColorPicker, ColorPickerState},
    h_flex,
    input::Input,
    menu::{DropdownMenu, PopupMenuItem},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    assets::IconName as Lucide, div, prelude::FluentBuilder, px,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

type Cx<'a> = Context<'a, Workspace>;

/// Export formats: label, file extension, PNG scale (0 = not a PNG).
const EXPORTS: &[(&str, &str, f32)] = &[
    ("PNG 1x", "png", 1.0),
    ("PNG 2x", "png", 2.0),
    ("SVG", "svg", 0.0),
    ("HTML", "html", 0.0),
];

/// A typed color: bare hex digits get their '#', anything else (rgb(), var(--x)) is kept as written.
fn typed_color(n: &str) -> String {
    let n = n.trim();
    if n.len() >= 3 && n.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("#{n}")
    } else {
        n.to_string()
    }
}

fn shown_color(c: &str) -> String {
    if c.starts_with('#') {
        c.trim_start_matches('#').to_uppercase()
    } else {
        c.to_string()
    }
}

/// An input: a filled 24 px box, a dim prefix (text, or an icon when it's an `icons/…` path), then the value.
pub(super) fn field_box(label: &str, value: AnyElement, cx: &Cx) -> Div {
    let dim = gpui_kit::white().opacity(0.4);
    let mut b = h_flex()
        .flex_1()
        .min_w_0()
        .h(px(24.))
        // The borderless Input pads its text by 4 px, so these add up to an 8 px inset and 6 px gap.
        .pl(px(if label.is_empty() { 4. } else { 8. }))
        .pr_1()
        .gap(px(2.))
        .rounded(px(6.))
        .bg(cx.theme().muted);
    if let Some(path) = label.strip_prefix("icons/").map(|_| label.to_string()) {
        b = b.child(
            gpui_kit::component::Icon::empty()
                .path(path)
                .size(px(12.))
                .text_color(dim),
        );
    } else if !label.is_empty() {
        b = b.child(div().text_color(dim).child(label.to_string()));
    }
    b.child(div().flex_1().min_w_0().child(value))
}

/// A field a popover can open from.
#[derive(IntoElement)]
pub(super) struct Pressable(pub AnyElement);

impl Selectable for Pressable {
    fn selected(self, _: bool) -> Self {
        self
    }
    fn is_selected(&self) -> bool {
        false
    }
}

impl gpui_kit::RenderOnce for Pressable {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().w_full().child(self.0)
    }
}

/// A family as CSS, with what to show where it can't be had.
pub(super) fn family_css(f: &crate::fonts::Family) -> String {
    let like = match f.kind {
        "serif" => "serif",
        "mono" => "monospace",
        "handwriting" => "cursive",
        _ => "sans-serif",
    };
    format!("'{}', {like}", f.name.replace('\'', ""))
}

fn prefix(label: impl Into<SharedString>, cx: &Cx) -> Div {
    div()
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}

fn small_icon_button(id: impl Into<SharedString>, i: Lucide) -> Button {
    // Section + / − are 10 px, the eye 16, its other inline icons 14.
    let size = match i {
        Lucide::Plus | Lucide::Minus => 10.,
        Lucide::Eye | Lucide::EyeOff => 16.,
        _ => 14.,
    };
    let quiet = size < 14.;
    Button::new(id.into()).ghost().xsmall().child(
        icon(i)
            .size(px(size))
            .when(quiet, |i| i.text_color(gpui_kit::white().opacity(0.5))),
    )
}

impl Workspace {
    /// A labelled text field (X, Y, W …). Returns the element and what was typed.
    fn input(
        &mut self,
        key: &str,
        label: &str,
        current: &str,
        window: &mut Window,
        cx: &mut Cx,
    ) -> (AnyElement, Option<String>) {
        let (state, typed) = self.field(key, current, window, cx);
        (
            field_box(
                label,
                Input::new(&state)
                    .xsmall()
                    .appearance(false)
                    .into_any_element(),
                cx,
            )
            .into_any_element(),
            typed,
        )
    }

    /// A retained slider for `key`: the value it was moved to and whether the drag ended (commit then).
    fn slider(
        &mut self,
        key: &str,
        current: f32,
        max: f32,
        window: &mut Window,
        cx: &mut Cx,
    ) -> (
        Entity<gpui_kit::component::slider::SliderState>,
        Option<(f32, bool)>,
    ) {
        use gpui_kit::AppContext as _;
        use gpui_kit::component::slider::{SliderEvent, SliderState};
        let state = match self.sliders.get(key) {
            Some(s) => s.clone(),
            None => {
                let s = cx.new(|_| {
                    SliderState::new()
                        .min(0.)
                        .max(max.max(1.))
                        .step(1.)
                        .default_value(current)
                });
                let k = key.to_string();
                self._subs.push(cx.subscribe_in(
                    &s,
                    window,
                    move |ws, _, e: &SliderEvent, _, cx| {
                        let (v, done) = match e {
                            SliderEvent::Change(v) => (v.start(), false),
                            SliderEvent::Release(v) => (v.start(), true),
                        };
                        ws.slid.insert(k.clone(), (v, done));
                        cx.notify();
                    },
                ));
                self.sliders.insert(key.to_string(), s.clone());
                s
            }
        };
        let moved = self.slid.remove(key);
        if moved.is_none() {
            state.update(cx, |s, cx| {
                if s.value().start() != current {
                    s.set_value(current, window, cx);
                }
            });
        }
        (state, moved)
    }

    /// The value half of a color field: a bare input that sits inside `color_box`.
    fn color_input(
        &mut self,
        key: &str,
        current: &str,
        window: &mut Window,
        cx: &mut Cx,
    ) -> (AnyElement, Option<String>) {
        let (state, typed) = self.field(key, current, window, cx);
        (
            Input::new(&state)
                .xsmall()
                .appearance(false)
                .into_any_element(),
            typed,
        )
    }

    fn set(&mut self, id: &str, key: &str, value: Option<Value>, cx: &mut Cx) {
        let (id, key) = (id.to_string(), key.to_string());
        self.with_tab(cx, |t, s| t.set_style(s, &id, &key, value));
    }

    /// The radius slider previews in the doc while dragging and commits once on release, undoing
    /// to the value from before the drag (not the last preview).
    pub(super) fn slide_radius(&mut self, id: &str, v: f32, done: bool, cx: &mut Cx) {
        if self.slide_base.is_none() {
            self.slide_base = self.tab().map(|t| t.doc.clone());
        }
        let Some(t) = self.tab_mut() else { return };
        if !done {
            t.doc["nodes"][id]["styles"]["borderRadius"] = json!(v);
            t.changed();
            cx.notify();
            return;
        }
        let base = self.slide_base.take();
        let edit = json!({ "type": "add", "path": format!("/nodes/{id}/styles/borderRadius"), "value": v });
        self.with_tab(cx, |t, s| t.commit_from(s, base, vec![edit]));
    }

    fn commit(&mut self, edits: Vec<Value>, cx: &mut Cx) {
        self.with_tab(cx, |t, s| t.commit(s, edits));
    }

    /// Swatch, value field, token menu and remove button for one color-bearing style.
    /// `build` turns a new color string into the full style value (e.g. a border shorthand).
    fn color_row(
        &mut self,
        id: &str,
        key: &str,
        color: &str,
        build: impl Fn(String) -> String,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let tab = self.tab().unwrap();
        let tokens = canvas::tokens(&tab.doc);
        let c = canvas::color(color, &tokens).unwrap_or(crate::geom::Color32::TRANSPARENT);
        let (picker, picked) = self.color_picker(&format!("{id}:{key}"), c, window, cx);
        let (field, typed) = self.color_input(
            &format!("{id}:{key}:color"),
            &shown_color(color),
            window,
            cx,
        );
        let token = self.take_token(&format!("{id}:{key}"));
        if let Some(v) = picked
            .map(canvas::hex)
            .or(typed.map(|t| typed_color(&t)))
            .or(token)
        {
            self.set(id, key, Some(json!(build(v))), cx);
        }
        let (i, k) = (id.to_string(), key.to_string());
        h_flex()
            .gap_1p5()
            .child(color_box(&picker, field, cx))
            .child(self.token_menu(&format!("{id}:{key}"), cx))
            .child(
                small_icon_button(format!("rm-{id}-{key}"), Lucide::Minus)
                    .on_click(cx.listener(move |ws, _, _, cx| ws.set(&i, &k, None, cx))),
            )
    }

    /// The swatches button listing the file's color tokens; the pick arrives through `take_token`.
    fn token_menu(&mut self, key: &str, cx: &mut Cx) -> impl IntoElement + use<> {
        let doc = &self.tab().unwrap().doc;
        let names = token_names(doc, "color");
        let tokens = canvas::tokens(doc);
        let entity = cx.entity();
        let key = key.to_string();
        Button::new(SharedString::from(format!("tok-{key}")))
            .ghost()
            .xsmall()
            .icon(icon(Lucide::SwatchBook))
            .tooltip("Use a color token")
            .disabled(names.is_empty())
            .dropdown_menu(move |mut menu, window, _| {
                for n in &names {
                    let c = tokens
                        .get(n)
                        .and_then(|v| v.as_str())
                        .and_then(|v| canvas::color(v, &tokens))
                        .unwrap_or(crate::geom::Color32::TRANSPARENT);
                    let (k, v) = (key.clone(), format!("var(--{n})"));
                    menu = menu.item(
                        PopupMenuItem::element({
                            let n = n.clone();
                            move |_, _| {
                                h_flex()
                                    .gap_2()
                                    .child(div().size(px(12.)).rounded_sm().bg(hsla(c)))
                                    .child(format!("--{n}"))
                            }
                        })
                        .on_click(window.listener_for(
                            &entity,
                            move |ws, _, _, cx| {
                                ws.committed.insert(format!("token:{k}"), v.clone());
                                cx.notify();
                            },
                        )),
                    );
                }
                menu
            })
    }

    fn take_token(&mut self, key: &str) -> Option<String> {
        self.committed.remove(&format!("token:{key}"))
    }
}

/// A color field: the swatch (opens the picker) and the value inside one filled 24 px box.
/// The swatch: a square of the color; GPUI Kit's picker opens from an invisible trigger on top of it.
pub fn swatch(picker: &Entity<ColorPickerState>, side: f32, cx: &Cx) -> Div {
    let color = picker.read(cx).value();
    div()
        .relative()
        .size(px(side))
        .flex_none()
        .rounded(px(side / 5.))
        .border_1()
        .border_color(gpui_kit::white().opacity(0.1))
        .when_some(color, |d, c| d.bg(c))
        .child(div().absolute().top_0().left_0().size_full().child(
            ColorPicker::new(picker).icon(gpui_kit::component::Icon::empty().size(px(side))),
        ))
}

pub fn color_box(picker: &Entity<ColorPickerState>, value: AnyElement, cx: &Cx) -> Div {
    let color = picker.read(cx).value();
    let alpha = color.map_or(100.0, |c| (c.a * 100.0).round());
    let swatch = swatch(picker, 14., cx);
    h_flex()
        .flex_1()
        .min_w_0()
        .h(px(24.))
        .pl(px(5.))
        .pr(px(8.))
        .gap_1()
        .rounded(px(6.))
        .bg(cx.theme().muted)
        .child(swatch)
        .child(div().flex_1().min_w_0().child(value))
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{alpha}%")),
        )
}

/// A section that may be unset: dim the title while it only offers +.
fn opt_section(title: &'static str, add: Option<AnyElement>, cx: &Cx) -> Div {
    let unset = add.is_some();
    section(title, add, cx).when(unset, |d| {
        d.pb(px(5.)).text_color(gpui_kit::white().opacity(0.5))
    })
}

/// A checkbox: a 16 px filled square (accent with a check when on) and its label.
fn check(id: String, label: &'static str, on: bool, cx: &Cx) -> gpui_kit::Stateful<Div> {
    h_flex()
        .id(SharedString::from(id))
        .h(px(24.))
        .gap(px(8.))
        .cursor_pointer()
        .child(
            div()
                .size(px(16.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .bg(if on { hsla(ACCENT) } else { cx.theme().muted })
                .when(on, |d| {
                    d.child(
                        gpui_kit::component::Icon::empty()
                            .path("icons/mk-check.svg")
                            .size(px(9.))
                            .text_color(gpui_kit::white()),
                    )
                }),
        )
        .child(label)
}

/// A button showing the current choice with a menu of the others.
fn choice(
    id: impl Into<SharedString>,
    current: &str,
    options: Vec<(String, String)>,
    on_pick: impl Fn(&mut Workspace, String, &mut Cx) + 'static,
    cx: &mut Cx,
) -> AnyElement {
    choice_with(id, current, options, on_pick, false, None, cx)
}

/// `chevron_only`: just the ▾, for a menu that sits inside a field (W / H).
/// `lead`: an icon before the label, like the droplet on the blend menu.
#[allow(clippy::too_many_arguments)]
fn choice_with(
    id: impl Into<SharedString>,
    current: &str,
    options: Vec<(String, String)>,
    on_pick: impl Fn(&mut Workspace, String, &mut Cx) + 'static,
    chevron_only: bool,
    lead: Option<&'static str>,
    cx: &mut Cx,
) -> AnyElement {
    let entity = cx.entity();
    let on_pick = std::rc::Rc::new(on_pick);
    let cur = current.to_string();
    let shown = options
        .iter()
        .find(|o| o.0 == cur)
        .map_or(cur.clone(), |o| o.1.clone());
    let button = if chevron_only {
        // A child, not `.icon()`: Button resizes its icon to the button's size.
        Button::new(id.into()).ghost().xsmall().child(
            gpui_kit::component::Icon::empty()
                .path("icons/mk-chevron-down.svg")
                .size(px(8.)),
        )
    } else {
        Button::new(id.into())
            .xsmall()
            .when_some(lead, |b, path| {
                b.icon(gpui_kit::component::Icon::empty().path(path))
            })
            .label(shown)
            .dropdown_caret(true)
    };
    button
        .dropdown_menu(move |mut menu, window, _| {
            for (value, label) in &options {
                let (v, f) = (value.clone(), on_pick.clone());
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(*value == cur)
                        .on_click(
                            window.listener_for(&entity, move |ws, _, _, cx| f(ws, v.clone(), cx)),
                        ),
                );
            }
            menu
        })
        .into_any_element()
}

pub fn right_panel(
    ws: &mut Workspace,
    window: &mut Window,
    cx: &mut Cx,
) -> impl IntoElement + use<> {
    let Some(tab) = ws.tab() else { return v_flex() };
    let entity = cx.entity();
    // Someone else is in the file while the built-in agent works on it.
    let agent_here = tab.agent_cursor.map(|_| {
        div()
            .id("face-agent")
            .child(
                Avatar::new()
                    .small()
                    .name("Agent")
                    .placeholder(icon(Lucide::Sparkles)),
            )
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("The agent is working here")
                    .build(window, cx)
            })
    });
    let zoom = tab.cam.map_or(100.0, |c| c.zoom * 100.0);
    let focus = ws.canvas_focus.clone();
    let share_entity = entity.clone();
    let header = h_flex()
        .h(px(48.))
        .px_3()
        .gap_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .children(agent_here)
        .child(div().flex_1())
        .child(
            Button::new("zoom")
                .ghost()
                .text_color(cx.theme().muted_foreground)
                .xsmall()
                .label(format!("{zoom:.0}%"))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, window, _| {
                    let to = |pct: f32| {
                        window.listener_for(&entity, move |ws: &mut Workspace, _, _, cx| {
                            ws.with_tab(cx, |t, _| {
                                t.zoom_by(pct / 100.0 / t.cam.map_or(1.0, |c| c.zoom))
                            })
                        })
                    };
                    menu.menu("Zoom in", Box::new(super::ZoomIn))
                        .menu("Zoom out", Box::new(super::ZoomOut))
                        .menu("Zoom to fit", Box::new(super::ZoomToFit))
                        .separator()
                        .item(PopupMenuItem::new("50%").on_click(to(50.0)))
                        .item(PopupMenuItem::new("100%").on_click(to(100.0)))
                        .item(PopupMenuItem::new("200%").on_click(to(200.0)))
                        .action_context(focus.clone())
                }),
        )
        .child(
            h_flex()
                .gap(px(2.))
                .child(
                    Button::new("share-file")
                        .xsmall()
                        .label("Share")
                        .on_click(move |_, window, cx| open_share(&share_entity, window, cx)),
                )
                .when(server::hosted(&tab.file), |d| {
                    let file = tab.file.clone();
                    d.child(
                        Button::new("share-copy")
                            .xsmall()
                            .icon(icon(Lucide::Link))
                            .tooltip("Copy the public link")
                            .on_click(move |e, window, cx| {
                                if let Some(url) = server::public_link(&file) {
                                    copy(url, "Public link")(e, window, cx);
                                }
                            }),
                    )
                }),
        );
    let body: AnyElement = if tab.tool == crate::editor::tab::Tool::Comment {
        ws.comment_list(cx).into_any_element()
    } else if !tab.also.is_empty() {
        let n = tab.selected().len();
        section(format!("{n} layers selected"), None, cx)
            .child(align_row(ws, cx))
            .child(div().text_color(cx.theme().muted_foreground).child(
                "Shift+click adds or removes layers. Drag any of them to move them together.",
            ))
            .child(
                Button::new("del-sel")
                    .outline()
                    .xsmall()
                    .label("Delete selected")
                    .on_click(
                        cx.listener(|ws, _, _, cx| ws.with_tab(cx, |t, s| t.delete_selected(s))),
                    ),
            )
            .into_any_element()
    } else {
        match tab
            .selection
            .clone()
            .filter(|s| tab.doc["nodes"].get(s).is_some())
        {
            Some(id) => properties(ws, &id, window, cx).into_any_element(),
            None => page_and_mcp(ws, window, cx).into_any_element(),
        }
    };
    v_flex()
        .size_full()
        .bg(cx.theme().sidebar)
        .border_l_1()
        .border_color(cx.theme().border)
        .child(header)
        .child(
            div()
                .id("props")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(body),
        )
}

/// Align and space buttons, for what's selected.
fn align_row(ws: &Workspace, cx: &mut Cx) -> Div {
    use crate::editor::tab::Align::*;
    let n = ws.tab().map_or(0, |t| t.alignable().len());
    let button = |how, name: &'static str, tip: &'static str| {
        Button::new(name)
            .ghost()
            .xsmall()
            .child(
                gpui_kit::component::Icon::empty()
                    .path(format!("icons/mk-{name}.svg"))
                    .size(px(16.)),
            )
            .tooltip(tip)
            .disabled(n == 0 || matches!(how, SpaceX | SpaceY) && n < 3)
            .on_click(cx.listener(move |ws, _, _, cx| ws.align(how, cx)))
    };
    h_flex()
        .h(px(24.))
        .justify_between()
        .rounded(px(7.))
        .bg(gpui_kit::white().opacity(0.05))
        .children([
            button(Left, "align-left", "Align left  Alt A"),
            button(CenterX, "align-center-x", "Align horizontal centers  Alt H"),
            button(Right, "align-right", "Align right  Alt D"),
            button(Top, "align-top", "Align top  Alt W"),
            button(CenterY, "align-center-y", "Align vertical centers  Alt V"),
            button(Bottom, "align-bottom", "Align bottom  Alt S"),
        ])
        .when(n > 1, |d| {
            d.children([
                button(SpaceX, "space-x", "Even horizontal gaps  Alt Shift H"),
                button(SpaceY, "space-y", "Even vertical gaps  Alt Shift V"),
            ])
        })
}

/// With nothing selected: the page's canvas color, and connecting outside agents.
fn page_and_mcp(ws: &mut Workspace, window: &mut Window, cx: &mut Cx) -> impl IntoElement + use<> {
    let tab = ws.tab().unwrap();
    let i = tab.doc["pages"]
        .as_array()
        .and_then(|ps| ps.iter().position(|p| p["id"] == tab.page.as_str()))
        .unwrap_or(0);
    let c = super::page_color(tab);
    let (picker, picked) = ws.color_picker("canvas", c, window, cx);
    let (el, typed) = ws.color_input("canvas", &shown_color(&canvas::hex(c)), window, cx);
    let token = ws.take_token("canvas");
    if let Some(v) = picked
        .map(canvas::hex)
        .or(typed.map(|t| typed_color(&t)))
        .or(token)
    {
        ws.commit(
            vec![json!({ "type": "add", "path": format!("/pages/{i}/canvasColor"), "value": v })],
            cx,
        );
    }
    let entity = cx.entity();
    v_flex()
        .child(
            section("Page", None, cx).child(
                h_flex()
                    .gap_1p5()
                    .child(color_box(&picker, el, cx))
                    .child(ws.token_menu("canvas", cx)),
            ),
        )
        .child(
            section("MCP", None, cx).child(
                Button::new("connect-agents")
                    .xsmall()
                    .w_full()
                    .label("Connect more agents")
                    .on_click(move |_, window, cx| super::connect::open(&entity, window, cx)),
            ),
        )
}

/// The Share dialog: publish the file at a public link, copy that link, publish later edits, or stop.
fn open_share(ws: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let Some(file) = ws.read(cx).tab().map(|t| t.file.clone()) else {
        return;
    };
    let srv = ws.read(cx).server.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let link = server::public_link(&file);
        let publish = |done: &'static str| {
            let (srv, file) = (srv.clone(), file.clone());
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                let (srv, file) = (srv.clone(), file.clone());
                window.close_dialog(cx);
                window.push_notification("Uploading…", cx);
                off_ui(window, cx, move || {
                    server::public_share_url(&srv, &file).map(|url| (Some(url), done))
                });
            }
        };
        let (srv, file) = (srv.clone(), file.clone());
        let theme = cx.theme().clone();
        let note = |text: &'static str| {
            div()
                .flex_1()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let row = || h_flex().items_center().justify_between().gap_3();
        let main = Button::new("share-main").primary().w_full().h(px(40.));
        let body = v_flex().gap_3().child(
            h_flex()
                .h(px(44.))
                .px_3()
                .gap_2()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .child(icon(Lucide::Globe).size(px(16.)))
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .child("Anyone with the link can view and comment"),
                ),
        );
        let body = match link {
            None => body
                .child(
                    main.label("Create public link")
                        .on_click(publish("Public link copied")),
                )
                .child(note(
                    "Publishes the design as it is now. Later edits stay private until you publish them.",
                )),
            Some(url) => {
                let copy = copy(url, "Public link");
                body.child(main.label("Copy link").on_click(move |e, window, cx| {
                    copy(e, window, cx);
                    window.close_dialog(cx);
                }))
                .child(div().w_full().h_px().bg(theme.border))
                .child(
                    row()
                        .child(note("Edits stay private until you publish them."))
                        .child(
                            Button::new("share-update")
                                .small()
                                .label("Publish edits")
                                .on_click(publish("Edits published. Link copied")),
                        ),
                )
                .child(
                    row()
                        .child(note("Take the page offline. Comments stay in your file."))
                        .child(
                            Button::new("share-stop")
                                .small()
                                .label("Stop sharing")
                                .on_click(move |_, window, cx| {
                                    let (srv, file) = (srv.clone(), file.clone());
                                    window.close_dialog(cx);
                                    // A comment left just before this can take a minute to arrive.
                                    let (late_srv, late_file) = (srv.clone(), file.clone());
                                    window
                                        .spawn(cx, async move |cx| {
                                            let wait = std::time::Duration::from_secs(90);
                                            cx.background_executor().timer(wait).await;
                                            let _ = cx.update(|window, cx| {
                                                collect_comments(
                                                    late_srv, late_file, false, window, cx,
                                                )
                                            });
                                        })
                                        .detach();
                                    off_ui(window, cx, move || {
                                        server::stop_sharing(&srv, &file).map(|m| (None, m))
                                    });
                                }),
                        ),
                )
            }
        };
        dialog.title("Share file").w(px(480.)).child(body)
    });
}

/// Add the comments viewers left on the file's public link, and say how many there were. `asked`: the
/// Comment tool was just picked, so a failure is worth showing; on opening a file it's only logged.
pub fn collect_comments(
    srv: server::App,
    file: String,
    asked: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if !server::may_have_comments(&file) {
        return;
    }
    let task = cx
        .background_executor()
        .spawn(async move { server::collect_comments(&srv, &file) });
    window
        .spawn(cx, async move |cx| {
            let msg = match task.await {
                Ok(0) => return,
                Ok(1) => "1 new comment from your public link".to_string(),
                Ok(n) => format!("{n} new comments from your public link"),
                Err(e) if asked => format!("Couldn't check for new comments. {e}"),
                Err(e) => return eprintln!("marker: couldn't check for new comments: {e}"),
            };
            let _ = cx.update(|window, cx| window.push_notification(msg, cx));
        })
        .detach();
}

/// Run a network call off the UI thread, then copy the link it returns (if any) and show its message or error.
fn off_ui(
    window: &mut Window,
    cx: &mut gpui_kit::App,
    work: impl FnOnce() -> Result<(Option<String>, &'static str), String> + Send + 'static,
) {
    let task = cx.background_executor().spawn(async move { work() });
    window
        .spawn(cx, async move |cx| {
            let result = task.await;
            let _ = cx.update(|window, cx| match result {
                Ok((url, msg)) => {
                    if let Some(url) = url {
                        cx.write_to_clipboard(ClipboardItem::new_string(url));
                    }
                    window.push_notification(msg, cx);
                }
                Err(e) => window.push_notification(e, cx),
            });
        })
        .detach();
}

fn properties(
    ws: &mut Workspace,
    id: &str,
    window: &mut Window,
    cx: &mut Cx,
) -> impl IntoElement + use<> {
    let tab = ws.tab().unwrap();
    let s = tab.shown_styles(id);
    let rect = tab.layout.rect(id).unwrap_or(Rect::ZERO);
    let root = tab.is_root(id);
    let text = tab.is_text(id);
    let absolute = s.get("position").and_then(|v| v.as_str()) == Some("absolute");
    let parent_rect = canvas::parent_of(&tab.doc, id).and_then(|p| tab.layout.rect(&p));
    let in_grid = !root
        && !absolute
        && canvas::parent_of(&tab.doc, id)
            .is_some_and(|p| crate::grid::is_grid(&canvas::styles(&tab.doc, &p)));
    let modes = tab.modes();
    let theme_mode = tab.doc["nodes"][id]["themeMode"].as_str().map(String::from);
    let visible = tab.doc["nodes"][id]["isVisible"].as_bool() != Some(false);
    let mut col = v_flex().children(component_section(ws, id, cx));

    // Layout
    let rel = rect.min - parent_rect.map_or(Pos2::ZERO, |p| p.min);
    let mut pos_row = h_flex().gap_2();
    for (k, label, v) in [("left", "X", rel.x), ("top", "Y", rel.y)] {
        let cur = fmt_num(s.get(k).and_then(canvas::num).unwrap_or(v));
        if root || absolute {
            let (el, typed) = ws.input(&format!("{id}:{k}"), label, &cur, window, cx);
            if let Some(n) = typed {
                ws.set(id, k, Some(parse_value(&n)), cx);
            }
            pos_row = pos_row.child(div().flex_1().child(el));
        } else {
            // Placed by its parent's layout: show the position, dimmed and read-only.
            let shown = div()
                .pl(px(4.))
                .text_color(gpui_kit::white().opacity(0.4))
                .child(fmt_num(v))
                .into_any_element();
            pos_row = pos_row.child(field_box(label, shown, cx));
        }
    }
    // The third column: the angle beside X / Y, rotate and flips beside W / H.
    let deg = canvas::rotate_of(&s);
    let (angle, typed) = ws.input(
        &format!("{id}:rotate"),
        "icons/angle.svg",
        &format!("{}°", fmt_num(deg)),
        window,
        cx,
    );
    if let Some(n) = typed {
        let v = n
            .trim()
            .trim_end_matches('°')
            .trim()
            .parse::<f32>()
            .unwrap_or(0.0)
            % 360.0;
        ws.set(
            id,
            "rotate",
            (v != 0.0).then(|| json!(format!("{}deg", fmt_num(v)))),
            cx,
        );
    }
    pos_row = pos_row.child(div().flex_1().child(angle));
    let (sx, sy) = canvas::scale_of(&s);
    let turn = |name: &'static str, path: &'static str, (w, h): (f32, f32), tip: &'static str| {
        div()
            .id(SharedString::from(format!("{id}-{name}")))
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(gpui_kit::white().opacity(0.65))
            .hover(|s| s.bg(gpui_kit::white().opacity(0.05)))
            .child(
                gpui_kit::component::Icon::empty()
                    .path(path)
                    .w(px(w))
                    .h(px(h)),
            )
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
            })
    };
    let (i1, i2, i3) = (id.to_string(), id.to_string(), id.to_string());
    let scale = |x: f32, y: f32| {
        (x != 1.0 || y != 1.0).then(|| json!(format!("{} {}", fmt_num(x), fmt_num(y))))
    };
    let turns = h_flex()
        .flex_1()
        .h(px(24.))
        .rounded(px(7.))
        .bg(gpui_kit::white().opacity(0.05))
        .child(
            turn(
                "rotate-90",
                "icons/mk-rotate-90.svg",
                (16., 16.),
                "Rotate 90°",
            )
            .on_click(cx.listener(move |ws, _, _, cx| {
                let v = (deg + 90.0) % 360.0;
                ws.set(
                    &i1,
                    "rotate",
                    (v != 0.0).then(|| json!(format!("{}deg", fmt_num(v)))),
                    cx,
                );
            })),
        )
        .child(
            turn(
                "flip-h",
                "icons/mk-flip-h.svg",
                (16., 16.),
                "Flip horizontal",
            )
            .on_click(cx.listener(move |ws, _, _, cx| ws.set(&i2, "scale", scale(-sx, sy), cx))),
        )
        .child(
            turn("flip-v", "icons/mk-flip-v.svg", (16., 16.), "Flip vertical").on_click(
                cx.listener(move |ws, _, _, cx| ws.set(&i3, "scale", scale(sx, -sy), cx)),
            ),
        );
    let mut size_row = h_flex().gap_2();
    for (k, label, v) in [("width", "W", rect.width()), ("height", "H", rect.height())] {
        let mode = size_mode(s.get(k));
        let cur = match mode {
            SizeMode::Fixed => fmt_num(v),
            SizeMode::Fill => "Fill".into(),
            SizeMode::Fit => "Fit".into(),
        };
        let (state, typed) = ws.field(&format!("{id}:{k}"), &cur, window, cx);
        if let Some(n) = typed {
            let value = match n.trim().to_lowercase().as_str() {
                "fill" => Some(json!("100%")),
                "fit" | "auto" | "" => None,
                _ => Some(parse_value(&n)),
            };
            ws.set(id, k, value, cx);
        }
        let i = id.to_string();
        let current = match mode {
            SizeMode::Fixed => "fixed",
            SizeMode::Fit => "fit",
            SizeMode::Fill => "fill",
        };
        let pick = choice_with(
            format!("{id}-{k}-mode"),
            current,
            vec![
                ("fixed".into(), "Fixed".into()),
                ("fit".into(), "Fit".into()),
                ("fill".into(), "Fill".into()),
            ],
            move |ws, m, cx| {
                let value = match m.as_str() {
                    "fixed" => Some(json!(v.round())),
                    "fill" => Some(json!("100%")),
                    _ => None,
                };
                ws.set(&i, k, value, cx);
            },
            true,
            None,
            cx,
        );
        let value = h_flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&state).xsmall().appearance(false)),
            )
            .child(pick)
            .into_any_element();
        size_row = size_row.child(field_box(label, value, cx));
    }
    // The Layout header: Resize to fit and Resize to fill, both axes at once.
    let resize =
        |name: &'static str, path: &'static str, tip: &'static str, value: Option<Value>| {
            let i = id.to_string();
            Button::new(SharedString::from(format!("{id}-{name}")))
                .ghost()
                .xsmall()
                .child(gpui_kit::component::Icon::empty().path(path).size(px(14.)))
                .tooltip(tip)
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.set(&i, "width", value.clone(), cx);
                    ws.set(&i, "height", value.clone(), cx);
                }))
        };
    let actions = h_flex()
        .child(resize("fit", "icons/shrink.svg", "Resize to fit", None))
        .child(resize(
            "fill",
            "icons/expand.svg",
            "Resize to fill",
            Some(json!("100%")),
        ))
        .into_any_element();
    let layout = section("Layout", Some(actions), cx)
        .when(absolute && !root, |d| d.child(align_row(ws, cx)))
        .child(pos_row)
        .child(size_row.child(turns))
        .children(in_grid.then(|| span_row(ws, id, &s, window, cx)));

    // Content / Position
    // Theme mode and the Absolute / Clip checkboxes sit under Layout's fields.
    let mut content = v_flex();
    if root && !modes.is_empty() {
        let cur = theme_mode.clone().unwrap_or(modes[0].0.clone());
        let first = modes[0].0.clone();
        let i = id.to_string();
        content = content.child(
            h_flex()
                .justify_between()
                .child(prefix("Theme mode", cx))
                .child(choice(
                    format!("{id}-theme-mode"),
                    &cur,
                    modes.clone(),
                    move |ws, m, cx| {
                        let path = format!("/nodes/{i}/themeMode");
                        let edit = if m == first {
                            json!({ "type": "remove", "path": path })
                        } else {
                            json!({ "type": "add", "path": path, "value": m })
                        };
                        let exists = ws.tab().is_some_and(|t| t.doc.pointer(&path).is_some());
                        if exists || edit["type"] == "add" {
                            ws.commit(vec![edit], cx);
                        }
                    },
                    cx,
                )),
        );
    }
    if !root {
        let (i, st) = (id.to_string(), s.clone());
        content = content.child(check(format!("{id}-abs"), "Absolute position", absolute, cx).on_click(cx.listener(move |ws, _, _, cx| {
            let on = &!absolute;
            let edits = if *on {
                vec![
                    json!({ "type": "add", "path": format!("/nodes/{i}/styles/position"), "value": "absolute" }),
                    json!({ "type": "add", "path": format!("/nodes/{i}/styles/left"), "value": rel.x.round() }),
                    json!({ "type": "add", "path": format!("/nodes/{i}/styles/top"), "value": rel.y.round() }),
                ]
            } else {
                ["position", "left", "top"].iter().filter(|k| st.contains_key(**k)).map(|k| json!({ "type": "remove", "path": format!("/nodes/{i}/styles/{k}") })).collect()
            };
            ws.commit(edits, cx);
        })));
    }
    if !text {
        let overflow = s.get("overflow").and_then(|v| v.as_str());
        let clip = overflow == Some("hidden") || (root && overflow.is_none());
        let i = id.to_string();
        content = content.child(
            check(format!("{id}-clip"), "Clip content", clip, cx).on_click(cx.listener(
                move |ws, _, _, cx| {
                    let on = &!clip;
                    ws.set(
                        &i,
                        "overflow",
                        Some(json!(if *on { "hidden" } else { "visible" })),
                        cx,
                    )
                },
            )),
        );
    }
    // End the Flex or Grid section with them on such frames; elsewhere they close Layout.
    if !text && crate::grid::lays_out(&s) {
        col = col
            .child(layout)
            .child(flex_section(ws, id, &s, window, cx).child(content));
    } else {
        col = col.child(layout.child(content));
        if !text {
            col = col.child(flex_section(ws, id, &s, window, cx));
        }
    }

    if text {
        col = col.child(typography(ws, id, &s, window, cx));
    } else {
        let cur = match s.get("borderRadius") {
            Some(Value::String(v)) if canvas::num(&json!(v)).is_none() => v.clone(), // "8px 8px 0 0", "50%"
            v => fmt_num(v.and_then(canvas::num).unwrap_or(0.0)),
        };
        let (el, typed) = ws.input(&format!("{id}:radius"), "", &cur, window, cx);
        if let Some(n) = typed {
            ws.set(id, "borderRadius", Some(parse_value(&n)), cx);
        }
        // A slider and the value; the slider previews live and commits once on release.
        let max = (rect.width().min(rect.height()) / 2.0).max(1.0);
        let r0 = s.get("borderRadius").and_then(canvas::num).unwrap_or(0.0);
        let (slider, moved) = ws.slider(&format!("{id}:radius"), r0, max, window, cx);
        if let Some((v, done)) = moved {
            ws.slide_radius(id, v.round(), done, cx);
        }
        col = col.child(
            section("Radius", None, cx).child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(gpui_kit::component::slider::Slider::new(&slider)),
                    )
                    .child(div().w(px(80.)).child(el)),
            ),
        );
    }

    // Blending
    let opacity = s.get("opacity").and_then(canvas::num).unwrap_or(1.0);
    let (op, typed) = ws.input(
        &format!("{id}:opacity"),
        "icons/mk-checker.svg",
        &format!("{}%", fmt_num(opacity * 100.0)),
        window,
        cx,
    );
    if let Some(n) = typed {
        let v = n
            .trim()
            .trim_end_matches('%')
            .parse::<f32>()
            .unwrap_or(100.0)
            .clamp(0.0, 100.0)
            / 100.0;
        ws.set(id, "opacity", (v < 1.0).then(|| json!(v)), cx);
    }
    let mode = s
        .get("mixBlendMode")
        .and_then(|v| v.as_str())
        .unwrap_or("normal")
        .to_string();
    let i = id.to_string();
    let blend = choice_with(
        format!("{id}-blend"),
        &mode,
        [
            "normal",
            "multiply",
            "screen",
            "overlay",
            "darken",
            "lighten",
            "difference",
        ]
        .iter()
        .map(|m| (m.to_string(), capitalize(m)))
        .collect(),
        move |ws, m, cx| ws.set(&i, "mixBlendMode", (m != "normal").then(|| json!(m)), cx),
        false,
        Some("icons/droplet.svg"),
        cx,
    );
    let i = id.to_string();
    let eye = small_icon_button(format!("{id}-eye"), if visible { Lucide::Eye } else { Lucide::EyeOff })
        .tooltip("Show / hide")
        .on_click(cx.listener(move |ws, _, _, cx| ws.commit(vec![json!({ "type": "add", "path": format!("/nodes/{i}/isVisible"), "value": !visible })], cx)));
    col = col.child(
        section("Blending", Some(eye.into_any_element()), cx).child(
            h_flex()
                .gap_2()
                .child(div().flex_1().child(op))
                .child(div().flex_1().child(blend)),
        ),
    );

    // Text fills its glyphs (`color`); a Pen path fills its shape (`fill`, "none" when open).
    let path = ws
        .tab()
        .is_some_and(|t| t.doc["nodes"][id]["pathData"].is_string());
    if text || path {
        let key = if text { "color" } else { "fill" };
        let fill = s
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|v| *v != "none")
            .map(String::from);
        let i = id.to_string();
        let add = fill.is_none().then(|| {
            small_icon_button(format!("{id}-add-{key}"), Lucide::Plus)
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.set(
                        &i,
                        key,
                        Some(json!(if text { "#000000" } else { "#D9D9D9" })),
                        cx,
                    )
                }))
                .into_any_element()
        });
        let mut sec = opt_section("Fill", add, cx);
        if let Some(f) = &fill {
            sec = sec.child(ws.color_row(id, key, f, |c| c, window, cx));
        }
        col = col.child(sec);
    } else {
        col = col.child(fill_section(ws, id, &s, window, cx));
    }

    if path {
        // A path's outline: its stroke colour and width (SVG's stroke / stroke-width).
        let stroke = s
            .get("stroke")
            .and_then(|v| v.as_str())
            .filter(|v| *v != "none")
            .map(String::from);
        let i = id.to_string();
        let add =
            stroke.is_none().then(|| {
                small_icon_button(format!("{id}-add-stroke"), Lucide::Plus)
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.set(&i, "stroke", Some(json!("#000000")), cx)
                    }))
                    .into_any_element()
            });
        let mut sec = opt_section("Stroke", add, cx);
        if let Some(c) = &stroke {
            let w = fmt_num(s.get("strokeWidth").and_then(canvas::num).unwrap_or(1.0));
            let (width, typed) = ws.input(
                &format!("{id}:strokeWidth"),
                "icons/columns-3.svg",
                &w,
                window,
                cx,
            );
            if let Some(n) = typed {
                ws.set(id, "strokeWidth", Some(parse_value(&n)), cx);
            }
            sec = sec
                .child(ws.color_row(id, "stroke", c, |c| c, window, cx))
                .child(div().w(px(120.)).child(width));
        }
        col = col.child(sec);
    }

    for (key, title, default) in [
        ("border", "Border", "1px solid #000000"),
        ("outline", "Outline", "1px solid #3D7BFF"),
    ] {
        let cur = s.get(key).and_then(|v| v.as_str()).map(String::from);
        let i = id.to_string();
        let add = cur.is_none().then(|| {
            small_icon_button(format!("{id}-add-{key}"), Lucide::Plus)
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.set(&i, key, Some(json!(default)), cx)),
                )
                .into_any_element()
        });
        let mut sec = opt_section(title, add, cx);
        if let Some(b) = &cur {
            let (width, color) = canvas::border(b);
            let recolor = |c: String| canvas::border_css(b, width, &c);
            let row = ws.color_row(id, key, &color, recolor, window, cx);
            let (w, typed) = ws.input(
                &format!("{id}:{key}w"),
                "Width",
                &fmt_num(width),
                window,
                cx,
            );
            if let Some(n) = typed.as_ref().and_then(|n| canvas::num(&json!(n))) {
                ws.set(id, key, Some(json!(canvas::border_css(b, n, &color))), cx);
            }
            sec = sec.child(row).child(w);
        }
        col = col.child(sec);
    }

    // The section edits the top layer; the ones under it are kept.
    let layers = s.get("boxShadow").and_then(|v| v.as_str());
    let layers = layers.map(canvas::shadows).unwrap_or_default();
    let sh = layers.first().cloned();
    let i = id.to_string();
    let add = sh.is_none().then(|| {
        small_icon_button(format!("{id}-add-shadow"), Lucide::Plus)
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.set(
                    &i,
                    "boxShadow",
                    Some(json!("0px 4px 16px 0px #00000040")),
                    cx,
                )
            }))
            .into_any_element()
    });
    let mut sec = opt_section("Shadow", add, cx);
    if let Some(mut sh) = sh {
        let css = |top: &canvas::Shadow| {
            let all: Vec<String> = [top]
                .into_iter()
                .chain(&layers[1..])
                .map(|l| l.css())
                .collect();
            all.join(", ")
        };
        let recolor = |color| {
            css(&canvas::Shadow {
                color,
                ..sh.clone()
            })
        };
        let row = ws.color_row(id, "boxShadow", &sh.color, recolor, window, cx);
        let mut changed = false;
        let mut r = h_flex().gap_1();
        for (n, label) in ["X", "Y", "B", "S"].iter().enumerate() {
            let (el, typed) = ws.input(
                &format!("{id}:sh{n}"),
                label,
                &fmt_num(sh.nums[n]),
                window,
                cx,
            );
            if let Some(v) = typed.and_then(|t| canvas::num(&json!(t))) {
                sh.nums[n] = v;
                changed = true;
            }
            r = r.child(div().flex_1().child(el));
        }
        if changed {
            ws.set(id, "boxShadow", Some(json!(css(&sh))), cx);
        }
        sec = sec.child(row).child(r);
    }
    col = col.child(sec);

    col = col.children(selection_colors(ws, id, window, cx));
    col.child(export_section(ws, id, cx))
}

/// How many columns and rows of its grid a layer covers.
fn span_row(
    ws: &mut Workspace,
    id: &str,
    s: &Map<String, Value>,
    window: &mut Window,
    cx: &mut Cx,
) -> Div {
    let mut row = h_flex().gap_2();
    for (k, label) in [("gridColumn", "Col span"), ("gridRow", "Row span")] {
        let cur = match s.get(k) {
            None => "1".into(),
            Some(Value::String(v)) => v.trim_start_matches("span ").to_string(),
            Some(v) => fmt_num(canvas::num(v).unwrap_or(1.0)),
        };
        let (el, typed) = ws.input(&format!("{id}:{k}"), label, &cur, window, cx);
        if let Some(t) = typed {
            let value = match t.trim() {
                "" | "0" | "1" | "auto" => None,
                "full" => Some("1 / -1".into()),
                n if n.parse::<u16>().is_ok() => Some(format!("span {n}")),
                lines => Some(lines.to_string()),
            };
            ws.set(id, k, value.map(|v| json!(v)), cx);
        }
        row = row.child(div().flex_1().child(el));
    }
    row
}

/// Edits that make a frame lay out in a `column`, a `row` or a `grid`, without what only the others use.
fn layout_edits(id: &str, s: &Map<String, Value>, to: &str) -> Vec<Value> {
    let path = |k: &str| format!("/nodes/{id}/styles/{k}");
    let add = |k: &str, v: &str| json!({ "type": "add", "path": path(k), "value": v });
    let grid = to == "grid";
    let mut edits = vec![add("display", if grid { "grid" } else { "flex" })];
    if !grid {
        edits.push(add("flexDirection", to));
    } else if !s.keys().any(|k| k.starts_with("gridTemplate")) {
        edits.push(add("gridTemplateColumns", "repeat(2, minmax(0, 1fr))"));
    }
    let only = |k: &str| match grid {
        true => matches!(k, "flexDirection" | "flexWrap"),
        false => k.starts_with("gridTemplate") || k.starts_with("gridAuto") || k == "justifyItems",
    };
    let old = s.keys().filter(|k| only(k));
    edits.extend(old.map(|k| json!({ "type": "remove", "path": path(k) })));
    edits
}

/// A frame's own layout: a flex row or column, or a grid.
fn flex_section(
    ws: &mut Workspace,
    id: &str,
    s: &Map<String, Value>,
    window: &mut Window,
    cx: &mut Cx,
) -> Div {
    let grid = crate::grid::is_grid(s);
    let on = crate::grid::lays_out(s);
    let (i, st) = (id.to_string(), s.clone());
    let icon = if on { Lucide::Minus } else { Lucide::Plus };
    let toggle =
        small_icon_button(format!("{id}-flex"), icon).on_click(cx.listener(move |ws, _, _, cx| {
            if on {
                ws.set(&i, "display", None, cx);
            } else {
                ws.commit(layout_edits(&i, &st, "column"), cx);
            }
        }));
    let title = if grid { "Grid" } else { "Flex" };
    let mut sec = section(title, Some(toggle.into_any_element()), cx);
    if !on {
        return sec;
    }
    let column = !grid && s.get("flexDirection").and_then(|v| v.as_str()) == Some("column");
    let wrap = s.get("flexWrap").and_then(|v| v.as_str()) == Some("wrap");
    let [between_rows, between_columns] = canvas::gaps(s).map(fmt_num);
    let gap = if between_rows == between_columns {
        between_rows
    } else {
        format!("{between_rows} {between_columns}")
    };
    let (gap_el, typed) = ws.input(
        &format!("{id}:gap"),
        "icons/columns-3.svg",
        &gap,
        window,
        cx,
    );
    if let Some(n) = typed {
        // One for both, or "rows columns".
        let two: Vec<f32> = n
            .split([' ', ','])
            .filter_map(|p| canvas::num(&p.into()))
            .collect();
        let value = match two[..] {
            [rows, columns] => json!(format!("{}px {}px", fmt_num(rows), fmt_num(columns))),
            _ => parse_value(&n),
        };
        let own = ["rowGap", "columnGap"].map(|k| (k, s.contains_key(k)));
        let mut edits = vec![
            json!({ "type": "add", "path": format!("/nodes/{id}/styles/gap"), "value": value }),
        ];
        edits.extend(
            own.iter().filter(|(_, has)| *has).map(
                |(k, _)| json!({ "type": "remove", "path": format!("/nodes/{id}/styles/{k}") }),
            ),
        );
        ws.commit(edits, cx);
    }
    let theme = cx.theme().clone();
    // The direction control: a segmented ↓ / → / grid with the chosen one lifted.
    let mut dirs = h_flex()
        .h(px(24.))
        .p_px()
        .rounded(px(7.))
        .bg(gpui_kit::white().opacity(0.05));
    for (n, path, tip, on, val) in [
        ("col", "icons/arrow-down.svg", "Vertical", column, "column"),
        (
            "row",
            "icons/arrow-right.svg",
            "Horizontal",
            !column && !grid,
            "row",
        ),
        ("grid", "icons/mk-layer-grid.svg", "Grid", grid, "grid"),
    ] {
        let (i, st) = (id.to_string(), s.clone());
        dirs = dirs.child(
            div()
                .id(SharedString::from(format!("{id}-{n}")))
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(if on {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .when(on, |d| d.bg(gpui_kit::white().opacity(0.05)))
                .child(
                    gpui_kit::component::Icon::empty()
                        .path(path)
                        .size(px(if val == "grid" { 12. } else { 9. })),
                )
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                })
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.commit(layout_edits(&i, &st, val), cx)),
                ),
        );
    }
    let i = id.to_string();
    let wrap_button = small_icon_button(format!("{id}-wrap"), Lucide::TextWrap)
        .selected(wrap)
        .tooltip("Wrap")
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.set(&i, "flexWrap", (!wrap).then(|| json!("wrap")), cx)
        }));
    sec = sec.child(
        h_flex()
            .gap_2()
            .items_start()
            .child(alignment_grid(id, s, column, cx))
            .child(v_flex().flex_1().gap_2().child(dirs).child(gap_el))
            .child(v_flex().w(px(24.)).children((!grid).then_some(wrap_button))),
    );
    if grid {
        let mut row = h_flex().gap_2();
        for (k, label) in [
            ("gridTemplateColumns", "Columns"),
            ("gridTemplateRows", "Rows"),
        ] {
            // Equal ones are shown and typed as their number, others as their CSS.
            let cur = s.get(k).map(|v| match (crate::grid::equal(v), v) {
                (Some(n), _) => n.to_string(),
                (None, Value::String(t)) => t.clone(),
                (None, v) => fmt_num(canvas::num(v).unwrap_or(0.0)),
            });
            let cur = cur.unwrap_or_else(|| "Auto".into());
            let (el, typed) = ws.input(&format!("{id}:{k}"), label, &cur, window, cx);
            if let Some(t) = typed {
                let css = match t.trim() {
                    "" | "0" => "none".into(),
                    t if t.eq_ignore_ascii_case("auto") => "none".into(),
                    t if t.parse::<u16>().is_ok() => format!("repeat({t}, minmax(0, 1fr))"),
                    t => t.to_string(),
                };
                if crate::grid::template(&json!(css)).is_some() {
                    ws.set(id, k, (css != "none").then(|| json!(css)), cx);
                }
            }
            row = row.child(div().flex_1().child(el));
        }
        sec = sec.child(row.child(div().w(px(24.))));
    }
    let [t, r, b, l] = canvas::padding(s);
    let h = fmt_num(if l == r { l } else { (l + r) / 2.0 });
    let v = fmt_num(if t == b { t } else { (t + b) / 2.0 });
    let (px_el, ph_) = ws.input(&format!("{id}:padx"), "icons/mk-pad-x.svg", &h, window, cx);
    let (py_el, pv) = ws.input(&format!("{id}:pady"), "icons/mk-pad-y.svg", &v, window, cx);
    if ph_.is_some() || pv.is_some() {
        let num = |x: Option<String>, d: &str| {
            x.as_deref()
                .unwrap_or(d)
                .trim()
                .trim_end_matches("px")
                .parse::<f32>()
                .unwrap_or(0.0)
        };
        // Only the sides that were typed change.
        let (t, b) = if pv.is_some() {
            (num(pv.clone(), &v), num(pv, &v))
        } else {
            (t, b)
        };
        let (l, r) = if ph_.is_some() {
            (num(ph_.clone(), &h), num(ph_, &h))
        } else {
            (l, r)
        };
        let css = if t == b && l == r {
            format!("{}px {}px", fmt_num(t), fmt_num(l))
        } else {
            let [t, r, b, l] = [t, r, b, l].map(fmt_num);
            format!("{t}px {r}px {b}px {l}px")
        };
        let mut edits = vec![
            json!({ "type": "add", "path": format!("/nodes/{id}/styles/padding"), "value": css }),
        ];
        for k in ["paddingTop", "paddingRight", "paddingBottom", "paddingLeft"] {
            if s.contains_key(k) {
                edits.push(json!({ "type": "remove", "path": format!("/nodes/{id}/styles/{k}") }));
            }
        }
        ws.commit(edits, cx);
    }
    sec.child(
        h_flex()
            .gap_2()
            .child(div().flex_1().child(px_el))
            .child(div().flex_1().child(py_el))
            .child(div().w(px(24.))),
    )
}

/// 3×3 picker that sets justifyContent / alignItems, or in a grid where its items sit in their cells: none until
/// picked, as they fill them, and again when the picked one is clicked.
fn alignment_grid(
    id: &str,
    s: &Map<String, Value>,
    column: bool,
    cx: &mut Cx,
) -> impl IntoElement + use<> {
    let idx = |v: Option<&Value>| match v.and_then(|v| v.as_str()) {
        Some("center") => 1,
        Some("flex-end" | "end") => 2,
        _ => 0,
    };
    let cells = crate::grid::is_grid(s);
    let along = if cells {
        "justifyItems"
    } else {
        "justifyContent"
    };
    let filled = cells && !s.contains_key("justifyItems") && !s.contains_key("alignItems");
    let (main, cross) = (idx(s.get(along)), idx(s.get("alignItems")));
    let (cx_, cy) = if column { (cross, main) } else { (main, cross) };
    let values = ["flex-start", "center", "flex-end"];
    let mut grid = v_flex()
        .flex_1()
        .h(px(56.))
        .p_1()
        .rounded(px(8.))
        .bg(cx.theme().muted);
    for y in 0..3 {
        let mut r = h_flex().flex_1();
        for x in 0..3 {
            let on = !filled && (x, y) == (cx_, cy);
            let i = id.to_string();
            let muted = cx.theme().muted_foreground;
            let fg = cx.theme().foreground;
            r = r.child(
                div()
                    .id(SharedString::from(format!("{id}-al-{x}-{y}")))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .rounded_sm()
                    .hover(|s| s.bg(cx.theme().secondary_hover))
                    .child(if on {
                        div().font_weight(gpui_kit::FontWeight::SEMIBOLD).text_color(hsla(ACCENT)).child("Aa").into_any_element()
                    } else {
                        div().size(px(3.)).rounded_full().bg(muted).group_hover("", |s| s.bg(fg)).into_any_element()
                    })
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        let (j, a) = if column { (values[y], values[x]) } else { (values[x], values[y]) };
                        let edit = |k: &str, v: &str| match cells && on {
                            true => json!({ "type": "remove", "path": format!("/nodes/{i}/styles/{k}") }),
                            false => json!({ "type": "add", "path": format!("/nodes/{i}/styles/{k}"), "value": v }),
                        };
                        ws.commit(vec![edit(along, j), edit("alignItems", a)], cx);
                    })),
            );
        }
        grid = grid.child(r);
    }
    grid
}

fn typography(
    ws: &mut Workspace,
    id: &str,
    s: &Map<String, Value>,
    window: &mut Window,
    cx: &mut Cx,
) -> impl IntoElement + use<> {
    let size = fmt_num(s.get("fontSize").and_then(canvas::num).unwrap_or(16.0));
    let (size_el, typed) = ws.input(&format!("{id}:fs"), "Size", &size, window, cx);
    if let Some(n) = typed {
        ws.set(id, "fontSize", Some(parse_value(&n)), cx);
    }
    let tokens = ws.tab().map(|t| canvas::tokens(&t.doc)).unwrap_or_default();
    let shown = canvas::resolve(s.clone(), &tokens);
    let list = shown
        .get("fontFamily")
        .and_then(|v| v.as_str())
        .unwrap_or("Inter");
    let family = crate::fonts::pick(list);
    let first = list
        .split(',')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(['"', '\'']);
    let missing = crate::fonts::family(first)
        .is_none()
        .then(|| first.to_string());
    let font = super::font_menu::font_button(ws, family, missing, cx);
    let italic = canvas::italic(s);
    let slanted = |i: bool| family.styles.iter().filter(move |s| s.1 == i);
    let has_italic = slanted(true).next().is_some();
    let mut weights: Vec<u32> = slanted(italic && has_italic).map(|s| s.0 as u32).collect();
    // What's drawn, when the family doesn't have the weight asked for.
    let weight = Some(canvas::weight(s))
        .filter(|w| weights.contains(w))
        .unwrap_or_else(|| crate::fonts::style(family, canvas::weight(s), italic).0 as u32);
    weights.dedup();
    let i = id.to_string();
    let weight_pick = choice(
        format!("{id}-weight"),
        &weight.to_string(),
        weights
            .iter()
            .map(|w| (w.to_string(), weight_name(*w).to_string()))
            .collect(),
        move |ws, w, cx| {
            let w: u32 = w.parse().unwrap_or(400);
            ws.set(&i, "fontWeight", (w != 400).then(|| json!(w)), cx)
        },
        cx,
    );
    let text_of = |k: &str, default: &str| {
        s.get(k)
            .map(|v| match v {
                Value::String(x) => x.clone(),
                v => fmt_num(canvas::num(v).unwrap_or(0.0)),
            })
            .unwrap_or_else(|| default.into())
    };
    let (lh_el, typed) = ws.input(
        &format!("{id}:lh"),
        "Line",
        &text_of("lineHeight", "Auto"),
        window,
        cx,
    );
    if let Some(n) = typed {
        let n = n.trim();
        // A number, or one with a unit; "Auto" or nothing clears it, anything else changes nothing.
        let number = n.starts_with(|c: char| c.is_ascii_digit() || c == '.');
        if number || n.is_empty() || n.eq_ignore_ascii_case("auto") {
            let v = number.then(|| crate::html::value("lineHeight", n));
            ws.set(id, "lineHeight", v, cx);
        }
    }
    let (ls_el, typed) = ws.input(
        &format!("{id}:ls"),
        "Spacing",
        &text_of("letterSpacing", "0"),
        window,
        cx,
    );
    if let Some(n) = typed {
        let n = n.trim().to_string();
        ws.set(
            id,
            "letterSpacing",
            (n != "0" && !n.is_empty()).then(|| {
                if n.ends_with("em") {
                    json!(n)
                } else {
                    parse_value(&n)
                }
            }),
            cx,
        );
    }
    let cur = s
        .get("textAlign")
        .and_then(|v| v.as_str())
        .unwrap_or("left")
        .to_string();
    let mut align = h_flex().gap_1();
    for (a, ic) in [
        ("left", Lucide::TextAlignStart),
        ("center", Lucide::TextAlignCenter),
        ("right", Lucide::TextAlignEnd),
    ] {
        let i = id.to_string();
        align = align.child(
            small_icon_button(format!("{id}-ta-{a}"), ic)
                .selected(cur == a)
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.set(&i, "textAlign", (a != "left").then(|| json!(a)), cx)
                })),
        );
    }
    let line = s.get("textDecoration").and_then(|v| v.as_str());
    let on = |word: &str| line.is_some_and(|l| l.contains(word));
    let toggle = |name: &'static str, on: bool, look: Toggle| {
        let (key, value) = crate::rich::toggled(s, look);
        let i = id.to_string();
        Button::new(SharedString::from(format!("{id}-{name}")))
            .ghost()
            .xsmall()
            .selected(on)
            .child(
                gpui_kit::component::Icon::empty()
                    .path(format!("icons/mk-{name}.svg"))
                    .size(px(14.)),
            )
            .on_click(cx.listener(move |ws, _, _, cx| ws.set(&i, key, value.clone(), cx)))
    };
    let looks = h_flex()
        .gap_1()
        .child(
            toggle("italic", italic, Toggle::Italic)
                .disabled(!has_italic && !italic)
                .tooltip(if has_italic {
                    "Italic  Ctrl I"
                } else {
                    "This font has no italic"
                }),
        )
        .child(toggle("underline", on("underline"), Toggle::Underline).tooltip("Underline  Ctrl U"))
        .child(toggle("strike", on("line-through"), Toggle::Strike).tooltip("Strikethrough"));
    let align = h_flex().justify_between().child(align).child(looks);
    section("Typography", None, cx)
        .child(font)
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_1().child(size_el))
                .child(weight_pick),
        )
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_1().child(lh_el))
                .child(div().flex_1().child(ls_el)),
        )
        .child(align)
}

/// Frame fill: a solid color (`background`), a linear/radial gradient or an image (`backgroundImage`).
fn fill_section(
    ws: &mut Workspace,
    id: &str,
    s: &Map<String, Value>,
    window: &mut Window,
    cx: &mut Cx,
) -> impl IntoElement + use<> {
    let image = canvas::background_image(s).map(String::from);
    let solid = s
        .get("background")
        .and_then(|v| v.as_str())
        .filter(|v| image.as_deref() != Some(*v))
        .map(String::from);
    // The section edits the top layer; the ones under it are kept.
    let mut layers = image.as_deref().map(canvas::split_args).unwrap_or_default();
    let first = (!layers.is_empty()).then(|| layers.remove(0));
    let under: String = layers.iter().map(|l| format!(", {l}")).collect();
    let grad = first.and_then(canvas::Gradient::parse);
    let url = first.and_then(canvas::image_url).map(String::from);
    let kind = match (&grad, &url, &solid) {
        (Some(g), _, _) if g.radial => "Radial",
        (Some(_), _, _) => "Linear",
        (_, Some(_), _) => "Image",
        (_, _, Some(_)) => "Solid",
        _ => "",
    };
    let has = |k: &str| s.contains_key(k);
    let (had_bg, had_img) = (has("background"), has("backgroundImage"));
    let path = |k: &str| format!("/nodes/{id}/styles/{k}");
    let (pbg, pimg) = (path("background"), path("backgroundImage"));
    // The whole fill in one step: `bg` is the solid color, `img` the top background image.
    let replace = move |bg: Option<String>, img: Option<String>| -> Vec<Value> {
        let one = |p: &str, had: bool, v: Option<String>| match v {
            Some(v) => Some(json!({ "type": "add", "path": p, "value": v })),
            None => had.then(|| json!({ "type": "remove", "path": p })),
        };
        let img = img.map(|top| top + &under);
        [one(&pbg, had_bg, bg), one(&pimg, had_img, img)]
            .into_iter()
            .flatten()
            .collect()
    };
    let tokens = canvas::tokens(&ws.tab().unwrap().doc);
    let r = replace.clone();
    let add = kind.is_empty().then(|| {
        small_icon_button(format!("{id}-add-fill"), Lucide::Plus)
            .on_click(
                cx.listener(move |ws, _, _, cx| ws.commit(r(Some("#FFFFFF".into()), None), cx)),
            )
            .into_any_element()
    });
    let mut sec = opt_section("Fill", add, cx);
    if kind.is_empty() {
        return sec;
    }
    let mut edits: Vec<Value> = vec![];
    let (r, g0, sol) = (replace.clone(), grad.clone(), solid.clone());
    let kind_pick = choice(
        format!("{id}-fill-kind"),
        kind,
        ["Solid", "Linear", "Radial", "Image"]
            .iter()
            .map(|k| (k.to_string(), k.to_string()))
            .collect(),
        move |ws, k, cx| {
            if k == kind {
                return;
            }
            let first = g0
                .as_ref()
                .map(|g| g.stops[0].0.clone())
                .or(sol.clone())
                .unwrap_or("#FFFFFF".into());
            let e = match k.as_str() {
                "Solid" => r(Some(first), None),
                "Image" => r(None, Some("url()".into())),
                _ => {
                    let mut g = g0.clone().unwrap_or(canvas::Gradient {
                        radial: false,
                        angle: 180.0,
                        stops: vec![(first, 0.0), ("#000000".into(), 1.0)],
                    });
                    g.radial = k == "Radial";
                    r(None, Some(g.css()))
                }
            };
            ws.commit(e, cx);
        },
        cx,
    );
    let mut top = h_flex().gap_2().child(kind_pick);
    if let Some(g) = grad.as_ref().filter(|g| !g.radial) {
        let (el, typed) = ws.input(
            &format!("{id}:angle"),
            "Angle",
            &format!("{}°", fmt_num(g.angle)),
            window,
            cx,
        );
        if let Some(n) = typed {
            let mut g = g.clone();
            g.angle = n
                .trim()
                .trim_end_matches(['°', 'g', 'e', 'd'])
                .parse()
                .unwrap_or(g.angle);
            edits = replace(solid.clone(), Some(g.css()));
        }
        top = top.child(div().flex_1().child(el));
    }
    if url.is_some() {
        let fit = s
            .get("backgroundSize")
            .and_then(|v| v.as_str())
            .unwrap_or("cover")
            .to_string();
        let i = id.to_string();
        top = top.child(choice(
            format!("{id}-fit"),
            &fit,
            vec![
                ("cover".into(), "Cover".into()),
                ("contain".into(), "Contain".into()),
                ("100% 100%".into(), "Stretch".into()),
            ],
            move |ws, f, cx| ws.set(&i, "backgroundSize", Some(json!(f)), cx),
            cx,
        ));
    }
    let r = replace.clone();
    top = top.child(div().flex_1()).child(
        small_icon_button(format!("{id}-rm-fill"), Lucide::Minus)
            .tooltip("Remove fill")
            .on_click(cx.listener(move |ws, _, _, cx| ws.commit(r(None, None), cx))),
    );
    sec = sec.child(top);
    match (kind, &grad, &url) {
        ("Solid", _, _) => {
            let c = solid.clone().unwrap_or_default();
            let col = canvas::color(&c, &tokens).unwrap_or(crate::geom::Color32::TRANSPARENT);
            let (picker, picked) = ws.color_picker(&format!("{id}:background"), col, window, cx);
            let (el, typed) = ws.color_input(
                &format!("{id}:background:color"),
                &shown_color(&c),
                window,
                cx,
            );
            let token = ws.take_token(&format!("{id}:background"));
            if let Some(v) = picked
                .map(canvas::hex)
                .or(typed.map(|t| typed_color(&t)))
                .or(token)
            {
                edits = replace(Some(v), None);
            }
            sec = sec.child(
                h_flex()
                    .gap_1p5()
                    .child(color_box(&picker, el, cx))
                    .child(ws.token_menu(&format!("{id}:background"), cx)),
            );
        }
        (_, Some(g), _) => {
            let mut ng = g.clone();
            let mut changed = false;
            for (n, (c, pos)) in g.stops.iter().enumerate() {
                let col = canvas::color(c, &tokens).unwrap_or(crate::geom::Color32::TRANSPARENT);
                let (picker, picked) = ws.color_picker(&format!("{id}:stop{n}"), col, window, cx);
                let (el, typed) =
                    ws.color_input(&format!("{id}:stop{n}"), &shown_color(c), window, cx);
                let token = ws.take_token(&format!("{id}:stop{n}"));
                if let Some(v) = picked
                    .map(canvas::hex)
                    .or(typed.map(|t| typed_color(&t)))
                    .or(token)
                {
                    ng.stops[n].0 = v;
                    changed = true;
                }
                let (pel, ptyped) = ws.input(
                    &format!("{id}:stop{n}:pos"),
                    "",
                    &format!("{}%", fmt_num(pos * 100.0)),
                    window,
                    cx,
                );
                if let Some(p) = ptyped {
                    ng.stops[n].1 = (p
                        .trim()
                        .trim_end_matches('%')
                        .parse::<f32>()
                        .unwrap_or(pos * 100.0)
                        / 100.0)
                        .clamp(0.0, 1.0);
                    changed = true;
                }
                let mut r = h_flex()
                    .gap_1p5()
                    .child(color_box(&picker, el, cx))
                    .child(ws.token_menu(&format!("{id}:stop{n}"), cx))
                    .child(div().w(px(64.)).child(pel));
                if g.stops.len() > 2 {
                    let (css, sol) = (g.clone(), solid.clone());
                    let rr = replace.clone();
                    r = r.child(
                        small_icon_button(format!("{id}-rm-stop{n}"), Lucide::Minus)
                            .tooltip("Remove stop")
                            .on_click(cx.listener(move |ws, _, _, cx| {
                                let mut g = css.clone();
                                g.stops.remove(n);
                                ws.commit(rr(sol.clone(), Some(g.css())), cx);
                            })),
                    );
                }
                sec = sec.child(r);
            }
            let (g2, sol, rr, toks) = (g.clone(), solid.clone(), replace.clone(), tokens.clone());
            sec = sec.child(
                Button::new(SharedString::from(format!("{id}-add-stop")))
                    .outline()
                    .xsmall()
                    .label("Add stop")
                    .icon(icon(Lucide::Plus))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        // Halfway along the widest gap, in the color the gradient already has there.
                        let (i, _) = g2
                            .stops
                            .windows(2)
                            .enumerate()
                            .map(|(i, w)| (i, w[1].1 - w[0].1))
                            .fold((0, -1.0), |a, b| if b.1 > a.1 { b } else { a });
                        let at = (g2.stops[i].1 + g2.stops[i + 1].1) / 2.0;
                        let mut g = g2.clone();
                        g.stops.push((canvas::hex(g2.color_at(at, &toks)), at));
                        g.stops.sort_by(|a, b| a.1.total_cmp(&b.1));
                        ws.commit(rr(sol.clone(), Some(g.css())), cx);
                    })),
            );
            if changed {
                ng.stops.sort_by(|a, b| a.1.total_cmp(&b.1));
                edits = replace(solid.clone(), Some(ng.css()));
            }
        }
        (_, _, Some(u)) => {
            let (el, typed) = ws.input(&format!("{id}:image"), "URL", u, window, cx);
            if let Some(n) = typed {
                edits = replace(solid.clone(), Some(format!("url({})", n.trim())));
            }
            sec = sec.child(el).child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("Drop a PNG or JPG on the canvas to add an image layer."),
            );
        }
        _ => {}
    }
    if !edits.is_empty() {
        ws.commit(edits, cx);
    }
    sec
}

/// Main component: instance count and Create instance. Instance: its main, overrides, reset and detach.
fn component_section(ws: &mut Workspace, id: &str, cx: &mut Cx) -> Option<Div> {
    let tab = ws.tab().unwrap();
    if tab.is_component(id) {
        let n = tab.doc["nodes"]
            .as_object()
            .map_or(0, |m| m.values().filter(|v| v["componentId"] == id).count());
        let i = id.to_string();
        return Some(
            section("Component", None, cx)
                .child(div().text_color(hsla(COMPONENT)).child(format!(
                    "Main component · {n} instance{}",
                    if n == 1 { "" } else { "s" }
                )))
                .child(
                    Button::new("create-instance")
                        .outline()
                        .xsmall()
                        .label("Create instance")
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.with_tab(cx, |t, s| {
                                let r = t.layout.rect(&i).unwrap_or(Rect::ZERO);
                                t.place_instance(s, &i, r.right_top() + Vec2::new(80.0, 0.0));
                            })
                        })),
                ),
        );
    }
    let root = tab.instance_root(id)?;
    let main = tab.doc["nodes"][root.as_str()]["componentId"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let main_label = tab.doc["nodes"][main.as_str()]["label"]
        .as_str()
        .unwrap_or("missing component")
        .to_string();
    let mut own: Vec<&str> = tab.doc["nodes"][id]["overrides"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| k.as_str())
        .map(|k| match k {
            "textValue" | "spans" => "Text",
            "isVisible" => "Visibility",
            "isLocked" => "Lock",
            _ => "Fill",
        })
        .collect();
    own.sort();
    own.dedup();
    let any = doc::subtree(&tab.doc, &root)
        .iter()
        .any(|n| tab.doc["nodes"][n.as_str()].get("overrides").is_some());
    let main_exists = tab.doc["nodes"].get(&main).is_some();
    let mut sec = section("Instance", None, cx).child(
        div()
            .text_color(hsla(COMPONENT))
            .child(format!("Instance of {main_label}")),
    );
    if !own.is_empty() {
        sec = sec.child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(format!("Overrides: {}", own.join(", "))),
        );
    }
    Some(
        sec.child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("go-main")
                        .outline()
                        .xsmall()
                        .label("Go to main")
                        .disabled(!main_exists)
                        .on_click(
                            cx.listener(move |ws, _, _, cx| {
                                ws.with_tab(cx, |t, _| t.reveal(&main))
                            }),
                        ),
                )
                .child(
                    Button::new("reset-ov")
                        .outline()
                        .xsmall()
                        .label("Reset overrides")
                        .disabled(!any)
                        .on_click(
                            cx.listener(|ws, _, _, cx| {
                                ws.with_tab(cx, |t, s| t.reset_overrides(s))
                            }),
                        ),
                )
                .child(
                    Button::new("detach")
                        .outline()
                        .xsmall()
                        .label("Detach")
                        .tooltip("Ctrl Alt B")
                        .on_click(
                            cx.listener(|ws, _, _, cx| {
                                ws.with_tab(cx, |t, s| t.detach_instance(s))
                            }),
                        ),
                ),
        ),
    )
}

/// Every color used in the selected subtree, editable in one place ("Selection colors").
fn selection_colors(ws: &mut Workspace, id: &str, window: &mut Window, cx: &mut Cx) -> Option<Div> {
    let tab = ws.tab().unwrap();
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut stack = vec![id.to_string()];
    while let Some(n) = stack.pop() {
        let s = canvas::styles(&tab.doc, &n);
        for key in ["background", "color"] {
            if let Some(c) = s.get(key).and_then(|v| v.as_str()) {
                found
                    .entry(c.to_string())
                    .or_default()
                    .push(format!("/nodes/{n}/styles/{key}"));
            }
        }
        let runs = tab.doc["nodes"][n.as_str()]["spans"].as_array();
        for (i, run) in runs.into_iter().flatten().enumerate() {
            if let Some(c) = run["styles"]["color"].as_str() {
                let uses = found.entry(c.to_string()).or_default();
                uses.push(format!("/nodes/{n}/spans/{i}/styles/color"));
            }
        }
        stack.extend(doc::children(&tab.doc, &n));
    }
    if found.is_empty() {
        return None;
    }
    let tokens = canvas::tokens(&tab.doc);
    let mut sec = section("Selection colors", None, cx);
    for (i, (value, uses)) in found.iter().enumerate() {
        let c = canvas::color(value, &tokens).unwrap_or(crate::geom::Color32::TRANSPARENT);
        let (picker, picked) = ws.color_picker(&format!("{id}:selcol{i}"), c, window, cx);
        let (el, typed) =
            ws.color_input(&format!("{id}:selcol{i}"), &shown_color(value), window, cx);
        let token = ws.take_token(&format!("{id}:selcol{i}"));
        if let Some(v) = picked
            .map(canvas::hex)
            .or(typed.map(|t| typed_color(&t)))
            .or(token)
        {
            let edits = uses
                .iter()
                .map(|path| json!({ "type": "add", "path": path, "value": v }))
                .collect();
            ws.commit(edits, cx);
        }
        sec = sec.child(
            h_flex()
                .gap_1p5()
                .child(color_box(&picker, el, cx))
                .child(ws.token_menu(&format!("{id}:selcol{i}"), cx))
                .child(
                    div()
                        .w(px(20.))
                        .text_color(cx.theme().muted_foreground)
                        .child(uses.len().to_string()),
                ),
        );
    }
    Some(sec)
}

/// Save the selection as PNG / SVG / HTML into the export folder (~/Downloads).
fn export_section(ws: &mut Workspace, id: &str, cx: &mut Cx) -> impl IntoElement + use<> {
    let tab = ws.tab().unwrap();
    let fmt = tab.export_format;
    let name = tab.doc["nodes"][id]["label"]
        .as_str()
        .unwrap_or("layer")
        .to_string();
    let last = tab.last_export.clone();
    let pick = choice(
        format!("{id}-export-format"),
        &fmt.to_string(),
        EXPORTS
            .iter()
            .enumerate()
            .map(|(i, e)| (i.to_string(), e.0.to_string()))
            .collect(),
        |ws, i, cx| ws.with_tab(cx, |t, _| t.export_format = i.parse().unwrap_or(0)),
        cx,
    );
    let i = id.to_string();
    let go = Button::new("export")
        .outline()
        .xsmall()
        .flex_1()
        .min_w_0()
        .child(div().truncate().child(format!("Export {name}")))
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.with_tab(cx, |tab, _| {
                let (_, ext, scale) = EXPORTS[tab.export_format];
                let bytes = match ext {
                    "png" => crate::render::screenshot(&tab.doc, &i, scale, f32::INFINITY),
                    "svg" => crate::render::svg(&tab.doc, &i, true).map(String::into_bytes),
                    _ => Some(crate::render::html_page(&tab.doc, &i).into_bytes()),
                };
                let label = tab.doc["nodes"][i.as_str()]["label"]
                    .as_str()
                    .unwrap_or("layer");
                let stem: String = label
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() || c == '-' {
                            c
                        } else {
                            '-'
                        }
                    })
                    .collect();
                let suffix = if scale == 2.0 { "@2x" } else { "" };
                let path = server::export_dir().join(format!("{stem}{suffix}.{ext}"));
                tab.last_export = Some(
                    match bytes.map(|b| {
                        std::fs::create_dir_all(server::export_dir())
                            .and_then(|_| std::fs::write(&path, b))
                    }) {
                        Some(Ok(())) => format!("Saved {}", path.display()),
                        Some(Err(e)) => format!("Couldn't save: {e}"),
                        None => "Nothing to export".into(),
                    },
                );
            })
        }));
    section("Export", None, cx)
        .child(h_flex().gap_2().child(pick).child(go))
        .children(last.map(|p| div().text_color(cx.theme().muted_foreground).child(p)))
}
