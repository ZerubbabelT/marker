//! Left side: file header, sidebar tabs (agent, layers, components, theme), and the tool rail.
use super::{COMPONENT, Side, Workspace, hsla};
use crate::{
    canvas,
    editor::{is_linked, tab::Tool, token_names},
};
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    color_picker::{ColorPickerEvent, ColorPickerState},
    h_flex,
    input::Input,
    menu::ContextMenuExt,
    menu::DropdownMenu as _,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    assets::IconName as Lucide, div, prelude::FluentBuilder, px,
};
use serde_json::{Map, Value, json};

/// Drag payload: a main component dragged from the Components tab onto the canvas.
#[derive(Clone)]
pub struct AssetDrag(pub String);

struct DragLabel(SharedString);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(hsla(COMPONENT))
            .text_color(cx.theme().background)
            .child(self.0.clone())
    }
}

pub fn icon(name: Lucide) -> Icon {
    Icon::new(name)
}

impl Workspace {
    /// Place image files on the canvas from `at` on, and say which ones aren't images.
    pub fn add_files(
        &mut self,
        paths: &[std::path::PathBuf],
        mut at: crate::geom::Pos2,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let srv = self.server.clone();
        let Some(tab) = self.tab_mut() else { return };
        for p in paths {
            if tab.add_file(&srv, p, at) {
                at += crate::geom::Vec2::splat(40.0);
            } else {
                let name = p.file_name().unwrap_or_default().to_string_lossy();
                let why = format!("Couldn't add {name}: it isn't a working PNG, JPG or SVG");
                window.push_notification(why, cx);
            }
        }
        cx.notify();
    }

    /// A retained color picker for `key`. Returns the color the user just picked, if any.
    pub fn color_picker(
        &mut self,
        key: &str,
        current: crate::geom::Color32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<ColorPickerState>, Option<crate::geom::Color32>) {
        let key = format!("color:{key}");
        let state = match self.pickers.get(&key) {
            Some(s) => s.clone(),
            None => {
                let s = cx.new(|cx| ColorPickerState::new(window, cx).default_value(hsla(current)));
                let k = key.clone();
                self._subs.push(cx.subscribe_in(
                    &s,
                    window,
                    move |ws, _, e: &ColorPickerEvent, _, cx| {
                        let ColorPickerEvent::Change(Some(c)) = e else {
                            return;
                        };
                        let rgb = c.to_rgb();
                        let px = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                        ws.picked.insert(
                            k.clone(),
                            crate::geom::Color32::from_rgba_unmultiplied(
                                px(rgb.r),
                                px(rgb.g),
                                px(rgb.b),
                                px(rgb.a),
                            ),
                        );
                        cx.notify();
                    },
                ));
                self.pickers.insert(key.clone(), s.clone());
                s
            }
        };
        let picked = self.picked.remove(&key).filter(|c| *c != current);
        if picked.is_none()
            && !state.read(cx).is_open()
            && state.read(cx).value() != Some(hsla(current))
        {
            state.update(cx, |s, cx| s.set_value(hsla(current), window, cx));
        }
        (state, picked)
    }

    /// A label that turns into a text field on double-click. Keys: "file", "page:<id>", "node:<id>", "token:<name>".
    pub fn rename_label(
        &mut self,
        key: String,
        current: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let srv = self.server.clone();
        let renaming = self
            .tab()
            .and_then(|t| t.renaming.as_ref())
            .is_some_and(|(k, _)| *k == key);
        if renaming {
            let field = format!("rename:{key}");
            // Enter or a click elsewhere, even with the name unchanged.
            if let Some(buf) = self.committed.remove(&field) {
                let tab = self.tab_mut().unwrap();
                tab.renaming = None;
                let buf = buf.trim().to_string();
                if let Some(old) = key.strip_prefix("token:") {
                    if !buf.is_empty() && buf != current {
                        tab.rename_token(&srv, old, &buf);
                    }
                } else if !buf.is_empty() && buf != current {
                    let path = if key == "file" {
                        "/name".to_string()
                    } else if let Some(p) = key.strip_prefix("page:") {
                        let i = tab.doc["pages"]
                            .as_array()
                            .and_then(|ps| ps.iter().position(|x| x["id"] == p))
                            .unwrap_or(0);
                        format!("/pages/{i}/label")
                    } else {
                        format!("/nodes/{}/label", key.trim_start_matches("node:"))
                    };
                    tab.commit(
                        &srv,
                        vec![json!({ "type": "add", "path": path, "value": buf })],
                    );
                }
                cx.notify();
            } else {
                let (state, _) = self.field(&field, &current, window, cx);
                return Input::new(&state).xsmall().into_any_element();
            }
        }
        let k = key.clone();
        div()
            .id(SharedString::from(format!("label-{key}")))
            .flex_1()
            .min_w_0()
            .truncate()
            .child(current.clone())
            .on_click(
                cx.listener(move |ws, e: &gpui_kit::ClickEvent, window, cx| {
                    if e.click_count() < 2 {
                        return;
                    }
                    let Some(tab) = ws.tab_mut() else { return };
                    // A layer's row would take the focus back to the canvas.
                    cx.stop_propagation();
                    tab.renaming = Some((k.clone(), current.clone()));
                    let (state, _) = ws.field(&format!("rename:{k}"), &current, window, cx);
                    state.update(cx, |s, cx| {
                        s.set_value(current.clone(), window, cx);
                        s.focus(window, cx)
                    });
                    cx.notify();
                }),
            )
            .into_any_element()
    }
}

pub fn left_panel(
    ws: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let name = ws.tab().map(|t| t.name()).unwrap_or_default();
    let title = ws.rename_label("file".into(), name, window, cx);
    let side = ws.side;
    // The header: the 13 px marker mark at half white, the name 13 px in from it.
    let header = h_flex()
        .h(px(40.))
        .pl(px(14.))
        .pr(px(8.))
        .gap(px(13.))
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            gpui_kit::component::Icon::empty()
                .path("icons/marker-mark.svg")
                .size(px(13.))
                .text_color(gpui_kit::white().opacity(0.5)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            Button::new("hide-left")
                .ghost()
                .xsmall()
                .size(px(28.))
                .child(
                    icon(Lucide::PanelLeft)
                        .size(px(18.))
                        .text_color(cx.theme().foreground.opacity(0.72)),
                )
                .tooltip("Hide sidebar")
                .on_click(cx.listener(|ws, _, _, cx| {
                    ws.show_left = false;
                    cx.notify();
                })),
        );
    let tabs = [
        (Side::Agent, Lucide::Sparkles, "Agent"),
        (Side::Layers, Lucide::Layers, "Design"),
        (Side::Theme, Lucide::Palette, "Theme"),
    ];
    let selected = tabs.iter().position(|t| t.0 == side).unwrap_or(1);
    let bar = segmented(
        "side-tabs",
        &tabs.iter().map(|t| t.2).collect::<Vec<_>>(),
        selected,
        cx,
        move |ws, i, cx| {
            ws.side = tabs[i].0;
            cx.notify();
        },
    );
    let body: AnyElement = match side {
        Side::Agent => super::agent::agent_tab(ws, window, cx).into_any_element(),
        Side::Layers => layers(ws, window, cx).into_any_element(),
        Side::Theme => theme(ws, window, cx).into_any_element(),
    };
    v_flex()
        .size_full()
        .bg(cx.theme().sidebar)
        .border_r_1()
        .border_color(cx.theme().border)
        .child(header)
        .child(div().px(px(11.)).pt(px(13.)).pb(px(8.)).child(bar))
        .child(div().flex_1().min_h_0().child(body))
}

fn list_header(
    id: &'static str,
    title: &'static str,
    open: bool,
    cx: &App,
) -> gpui_kit::Stateful<Div> {
    h_flex()
        .id(id)
        .h(px(24.))
        .pl(px(6.))
        .pr(px(8.))
        .gap(px(6.))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .cursor_pointer()
        .child(chevron(open, cx))
        .child(div().flex_1().child(title))
}

fn layers(
    ws: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let comps = components(ws, cx);
    let Some(tab) = ws.tab() else { return v_flex() };
    let pages_open = tab.pages_open;
    let page = tab.page.clone();
    let pages: Vec<(String, String)> = tab.doc["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            (
                p["id"].as_str().unwrap_or("").to_string(),
                p["label"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    // One pass over the doc for the whole panel; `children` per row would rescan it every time.
    let index = crate::doc::child_index(&tab.doc);
    let roots = index.get(&page).cloned().unwrap_or_default();
    let mut list = v_flex().gap_px().child(
        list_header("pages-header", "Pages", pages_open, cx)
            .on_click(cx.listener(|ws, _, _, cx| {
                if let Some(t) = ws.tab_mut() {
                    t.pages_open = !t.pages_open;
                }
                cx.notify();
            }))
            .child(
                Button::new("add-page")
                    .ghost()
                    .xsmall()
                    .icon(icon(Lucide::Plus))
                    .tooltip("Add page")
                    .on_click(cx.listener(|ws, _, _, cx| {
                        cx.stop_propagation();
                        ws.with_tab(cx, |tab, srv| {
                            let n = tab.doc["pages"].as_array().map_or(0, |p| p.len());
                            let id = format!("page-{}", tab.new_id());
                            let canvas_color = tab.doc["pages"][0]["canvasColor"].clone();
                            tab.commit(srv, vec![json!({ "type": "add", "path": format!("/pages/{n}"), "value": { "id": id, "label": format!("Page {}", n + 1), "canvasColor": canvas_color } })]);
                            tab.page = id;
                            tab.select(None);
                            tab.cam = None;
                        })
                    })),
            ),
    );
    if pages_open {
        for (id, label) in pages {
            let active = id == page;
            let name = ws.rename_label(format!("page:{id}"), label, window, cx);
            let pid = id.clone();
            list = list.child(
                row(SharedString::from(format!("page-{id}")), false)
                    .pl(px(18.))
                    .child(
                        icon(Lucide::File)
                            .size(px(16.))
                            .mr(px(6.))
                            .text_color(ROW_ICON),
                    )
                    .child(name)
                    .when(active, |r| {
                        r.child(
                            Icon::empty()
                                .path("icons/mk-check.svg")
                                .size(px(10.))
                                .mr(px(9.)),
                        )
                    })
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.with_tab(cx, |tab, _| {
                            if tab.page != pid {
                                tab.page = pid.clone();
                                tab.select(None);
                                tab.cam = None;
                            }
                        })
                    })),
            );
        }
    }
    // `inside`: under a selected layer, tinted a shade lighter than the panel.
    let mut stack: Vec<(String, usize, bool)> =
        roots.into_iter().rev().map(|r| (r, 0, false)).collect();
    let Some(tab) = ws.tab() else { return v_flex() };
    let mut rows = vec![];
    while let Some((id, depth, inside)) = stack.pop() {
        let (open, selected) = (tab.expanded.contains(&id), tab.is_selected(&id));
        let kids = index.get(&id).map_or(&[][..], |k| k);
        if open {
            let inside = inside || selected;
            stack.extend(kids.iter().rev().map(|k| (k.clone(), depth + 1, inside)));
        }
        rows.push((id, depth, !kids.is_empty(), open, inside && !selected));
    }
    // Only the rows in view are built, or a big file's thousands would slow every frame. The view is at most the
    // window's height, and a list that just got shorter still shows its end.
    let rows_in = |y: gpui_kit::Pixels| (y / px(ROW)).max(0.0) as usize;
    let shown = rows_in(window.viewport_size().height) + 2;
    let first = rows_in(-ws.layers_scroll.offset().y).min(rows.len().saturating_sub(shown));
    let last = (first + shown).min(rows.len());
    // A layer's typed name is saved as its label is built, so that one is built out of view too.
    if let Some(tab) = ws.tab()
        && let Some((key, name)) = tab.renaming.clone()
        && let Some(id) = key.strip_prefix("node:")
        && tab.doc["nodes"][id].is_object()
        && !rows[first..last].iter().any(|row| row.0 == id)
    {
        ws.rename_label(key, name, window, cx);
    }
    let space = |rows: usize| div().flex_none().h(px(ROW * rows as f32));
    let mut tree = v_flex().py_1().child(space(first));
    let below = space(rows.len() - last);
    for (id, depth, has_kids, open, inside) in rows.drain(first..last) {
        tree = tree.child(layer_row(
            ws, &id, depth, has_kids, open, inside, window, cx,
        ));
    }
    let tree = tree.child(below);
    v_flex()
        .size_full()
        .child(list)
        .child(div().h_px().my(px(6.)).bg(cx.theme().border))
        .child(
            div()
                .id("layers")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&ws.layers_scroll)
                .on_hover(cx.listener(|ws, hovered: &bool, _, cx| {
                    if !hovered && let Some(t) = ws.tab_mut() {
                        t.hover = None;
                        cx.notify();
                    }
                }))
                .child(tree)
                .children(comps),
        )
}

/// A sidebar list row's height.
const ROW: f32 = 28.0;

/// A sidebar list row: full width, hover and selected backgrounds from the theme.
/// The 10 px tree caret.
fn chevron(open: bool, cx: &App) -> impl IntoElement {
    Icon::empty()
        .path(if open {
            "icons/mk-caret-down.svg"
        } else {
            "icons/mk-caret-right.svg"
        })
        .size(px(10.))
        .text_color(cx.theme().muted_foreground)
}

/// Page and layer icons: 60% of the 0.9 white.
const ROW_ICON: gpui_kit::Hsla = gpui_kit::Hsla {
    h: 0.,
    s: 0.,
    l: 1.,
    a: 0.54,
};

/// A sidebar row: 28 px, full width, square selection.
fn row(id: impl Into<gpui_kit::ElementId>, selected: bool) -> gpui_kit::Stateful<Div> {
    h_flex()
        .id(id)
        .h(px(ROW))
        .flex_none()
        .w_full()
        .pr(px(8.))
        .cursor_pointer()
        // Greys: #3C3C3C selected, #333333 under the pointer.
        .when(selected, |r| r.bg(gpui_kit::rgb(0x3c3c3c)))
        .when(!selected, |r| r.hover(|s| s.bg(gpui_kit::rgb(0x333333))))
}

#[allow(clippy::too_many_arguments)]
fn layer_row(
    ws: &mut Workspace,
    id: &str,
    depth: usize,
    has_kids: bool,
    open: bool,
    inside: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let tab = ws.tab().unwrap();
    let selected = tab.is_selected(id);
    let hidden = tab.doc["nodes"][id]["isVisible"].as_bool() == Some(false);
    let locked = tab.doc["nodes"][id]["isLocked"].as_bool() == Some(true);
    let kind = canvas::layer_icon(&tab.doc, id);
    let linked = is_linked(tab, id);
    let rain = tab
        .working_alpha(id)
        .map(|a| (a, super::canvas::rain_clock(), cx.reduce_motion()));
    let label = tab.doc["nodes"][id]["label"]
        .as_str()
        .unwrap_or("Layer")
        .to_string();
    let name = ws.rename_label(format!("node:{id}"), label, window, cx);
    let muted = cx.theme().muted_foreground;
    let (a, b, c, d, e, l) = (
        id.to_string(),
        id.to_string(),
        id.to_string(),
        id.to_string(),
        id.to_string(),
        id.to_string(),
    );
    let entity = cx.entity();
    let focus = ws.canvas_focus.clone();
    row(SharedString::from(format!("layer-{id}")), selected)
        .pl(px(6.0 + depth as f32 * 16.0))
        .when(inside, |r| r.bg(gpui_kit::rgb(0x333333)))
        .when(hidden, |r| r.text_color(muted))
        .child(
            div()
                .id(SharedString::from(format!("caret-{id}")))
                .w(px(10.))
                .flex_none()
                .when(has_kids, |d| {
                    d.child(chevron(open, cx))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(t) = ws.tab_mut()
                                && !t.expanded.remove(&a)
                            {
                                t.expanded.insert(a.clone());
                            }
                            cx.notify();
                        }))
                }),
        )
        .child(
            div()
                .ml(px(2.))
                .mr(px(6.))
                .w(px(16.))
                .flex_none()
                .flex()
                .justify_center()
                .when(rain.is_none(), |d| {
                    d.child(Icon::empty().path(kind).size(px(16.)).text_color(if linked {
                        hsla(COMPONENT)
                    } else {
                        ROW_ICON
                    }))
                })
                // An agent is working on this artboard: Paper's 3x2 rain in place of the icon.
                .when_some(rain, |d, (a, t, still)| {
                    d.h(px(16.)).items_center().child(h_flex().gap(px(3.)).children((0..3).map(|c| {
                        v_flex().gap(px(3.)).children((0..2).map(|row| {
                            let o = super::canvas::rain(id, c, row, t, still) * 0.6 * a;
                            div().size(px(3.)).rounded_full().bg(gpui_kit::white().opacity(o))
                        }))
                    })))
                }),
        )
        .group(SharedString::from(format!("row-{id}")))
        .child(div().flex_1().min_w_0().child(name))
        // The hover lock and eye; each stays up while it's on.
        .child(
            div()
                .id(SharedString::from(format!("lock-{id}")))
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .when(!locked, |d| {
                    d.opacity(0.)
                        .group_hover(SharedString::from(format!("row-{id}")), |s| s.opacity(1.))
                })
                .child(
                    Icon::empty()
                        .path(if locked { "icons/mk-lock.svg" } else { "icons/mk-lock-open.svg" })
                        .w(px(10.))
                        .h(px(12.)),
                )
                .on_click(cx.listener(move |ws, _, _, cx| {
                    cx.stop_propagation();
                    let edit = json!({ "type": "add", "path": format!("/nodes/{l}/isLocked"), "value": !locked });
                    ws.with_tab(cx, |t, s| t.commit(s, vec![edit]));
                })),
        )
        .child(
            div()
                .id(SharedString::from(format!("eye-{id}")))
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .when(!hidden, |d| {
                    d.opacity(0.)
                        .group_hover(SharedString::from(format!("row-{id}")), |s| s.opacity(1.))
                })
                .child(
                    Icon::empty()
                        .path(if hidden { "icons/eye-off.svg" } else { "icons/eye.svg" })
                        .size(px(14.)),
                )
                .on_click(cx.listener(move |ws, _, _, cx| {
                    cx.stop_propagation();
                    let edit = json!({ "type": "add", "path": format!("/nodes/{e}/isVisible"), "value": hidden });
                    ws.with_tab(cx, |t, s| t.commit(s, vec![edit]));
                })),
        )
        .on_hover(cx.listener(move |ws, hovered: &bool, _, cx| {
            if *hovered && let Some(t) = ws.tab_mut() {
                t.hover = Some(b.clone());
                cx.notify();
            }
        }))
        .on_mouse_down(
            gpui_kit::MouseButton::Right,
            cx.listener(move |ws, _, _, cx| {
                if let Some(t) = ws.tab_mut()
                    && !t.is_selected(&d)
                {
                    t.select(Some(d.clone()));
                    cx.notify();
                }
            }),
        )
        .on_click(
            cx.listener(move |ws, e: &gpui_kit::ClickEvent, window, cx| {
                window.focus(&ws.canvas_focus, cx);
                let shift = e.modifiers().shift;
                ws.with_tab(cx, |t, _| {
                    if shift {
                        t.toggle_selected(c.clone())
                    } else {
                        t.select(Some(c.clone()))
                    }
                });
            }),
        )
        .context_menu(move |menu, window, cx| super::canvas_menu(menu, &entity, &focus, window, cx))
}

/// Components in the file. Click selects the main; drag one onto the canvas to place an instance.
/// The file's components, under the layers: click selects the main, drag onto the canvas places an instance.
fn components(ws: &mut Workspace, cx: &mut Context<Workspace>) -> Option<Div> {
    let tab = ws.tab()?;
    let mut comps: Vec<(String, String)> = tab.doc["nodes"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, n)| n["isComponent"] == true)
        .map(|(id, n)| {
            (
                n["label"].as_str().unwrap_or("Component").to_string(),
                id.clone(),
            )
        })
        .collect();
    if comps.is_empty() {
        return None;
    }
    comps.sort();
    let mut list = v_flex().gap_px().py_1();
    for (label, id) in comps {
        let (a, l) = (id.clone(), SharedString::from(label.clone()));
        list = list.child(
            row(SharedString::from(format!("comp-{id}")), false)
                .pl_3()
                .child(icon(Lucide::Component).small().text_color(hsla(COMPONENT)))
                .child(div().flex_1().truncate().child(label))
                .tooltip(|window, cx| {
                    Tooltip::new("Drag onto the canvas to add an instance").build(window, cx)
                })
                .on_drag(AssetDrag(id.clone()), move |_, _, _, cx| {
                    cx.new(|_| DragLabel(l.clone()))
                })
                .on_click(cx.listener(move |ws, _, _, cx| ws.with_tab(cx, |t, _| t.reveal(&a)))),
        );
    }
    Some(
        v_flex()
            .child(div().h_px().my(px(6.)).bg(cx.theme().border))
            .child(
                h_flex()
                    .h(px(32.))
                    .px_3()
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .child("Components"),
            )
            .child(list),
    )
}

/// The segmented control: a white-5% track, 24 px tall, with the chosen segment a further 5% lighter.
pub fn segmented(
    id: &'static str,
    labels: &[&str],
    selected: usize,
    cx: &mut Context<Workspace>,
    on_pick: impl Fn(&mut Workspace, usize, &mut Context<Workspace>) + 'static,
) -> Div {
    let on_pick = std::rc::Rc::new(on_pick);
    let theme = cx.theme().clone();
    let mut track = h_flex()
        .h(px(24.))
        .p_px()
        .rounded(px(7.))
        .border_1()
        .border_color(gpui_kit::black().opacity(0.12))
        .bg(gpui_kit::white().opacity(0.05));
    for (i, label) in labels.iter().enumerate() {
        let f = on_pick.clone();
        let on = i == selected;
        track = track.child(
            div()
                .id(SharedString::from(format!("{id}-{i}")))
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
                .when(on, |d| {
                    d.border_1()
                        .border_color(gpui_kit::white().opacity(0.13))
                        .bg(gpui_kit::white().opacity(0.05))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                })
                .child(label.to_string())
                .on_click(cx.listener(move |ws, _, _, cx| f(ws, i, cx))),
        );
    }
    track
}

/// A titled block in a side panel, with an optional + / − action.
pub fn section(title: impl Into<SharedString>, action: Option<AnyElement>, cx: &App) -> Div {
    v_flex()
        .w_full()
        .px_3()
        .pb(px(12.))
        .gap_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .h(px(32.))
                .mb(px(-4.))
                .justify_between()
                .child(
                    div()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .child(title.into()),
                )
                .children(action),
        )
}

/// The Theme tab: a token count with +, then a group per kind with one row per token.
fn theme(
    ws: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let Some(tab) = ws.tab() else {
        return div().id("theme");
    };
    let modes = tab.modes();
    let mode = tab.theme_mode.clone();
    let values = canvas::tokens_for(&tab.doc, mode.as_deref());
    let doc = tab.doc.clone();
    let count: usize = ["color", "number", "font"]
        .iter()
        .map(|k| token_names(&doc, k).len())
        .sum();
    let entity = cx.entity();
    let add = Button::new("add-token")
        .ghost()
        .xsmall()
        .child(Icon::empty().path("icons/plus.svg").size(px(10.)))
        .tooltip("Add token")
        .dropdown_menu(move |mut menu, window, _| {
            for (kind, label, prefix, default) in [
                ("color", "Color", "color", "#3D7BFF"),
                ("number", "Number", "space", "16"),
                ("font", "Font", "font", "Inter"),
            ] {
                menu = menu.item(gpui_kit::component::menu::PopupMenuItem::new(label).on_click(
                    window.listener_for(&entity, move |ws, _, _, cx| {
                        ws.with_tab(cx, |tab, srv| {
                            let n = (1..)
                                .find(|n| tab.doc["theme"]["tokens"].get(format!("{prefix}-{n}")).is_none())
                                .unwrap();
                            let value = if kind == "color" {
                                json!(default)
                            } else {
                                json!({ "type": kind, "value": default })
                            };
                            tab.commit(srv, vec![json!({ "type": "add", "path": format!("/theme/tokens/{prefix}-{n}"), "value": value })]);
                        })
                    }),
                ));
            }
            menu
        });
    let mut col = v_flex().child(
        h_flex()
            .h(px(32.))
            .pl(px(16.))
            .pr(px(8.))
            .justify_between()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().text_color(cx.theme().muted_foreground).child(format!(
                "{count} token{}",
                if count == 1 { "" } else { "s" }
            )))
            .child(add),
    );
    // Which mode's values the rows show, when the file has modes.
    if !modes.is_empty() {
        let labels: Vec<&str> = modes.iter().map(|m| m.1.as_str()).collect();
        let current = mode
            .as_deref()
            .map_or(0, |m| modes.iter().position(|x| x.0 == m).unwrap_or(0));
        let ids: Vec<String> = modes.iter().map(|m| m.0.clone()).collect();
        col = col.child(div().px(px(11.)).pt_2().child(segmented(
            "modes",
            &labels,
            current,
            cx,
            move |ws, i, cx| {
                let id = ids[i].clone();
                ws.with_tab(cx, |t, _| t.theme_mode = (i > 0).then_some(id));
            },
        )));
    }
    for (kind, title) in [("color", "Color"), ("number", "Number"), ("font", "Font")] {
        let names = token_names(&doc, kind);
        if names.is_empty() {
            continue;
        }
        let group = format!("tok-group:{kind}");
        let open = !ws.tab().unwrap().expanded.contains(&group);
        let g = group.clone();
        col = col.child(
            h_flex()
                .id(SharedString::from(group))
                .h(px(32.))
                .pl(px(6.))
                .gap(px(6.))
                .cursor_pointer()
                .child(chevron(open, cx))
                .child(title)
                .on_click(cx.listener(move |ws, _, _, cx| {
                    if let Some(t) = ws.tab_mut()
                        && !t.expanded.remove(&g)
                    {
                        t.expanded.insert(g.clone());
                    }
                    cx.notify();
                })),
        );
        if !open {
            continue;
        }
        for name in names {
            let value = match &values[&name] {
                Value::Number(n) => n.to_string(),
                v => v.as_str().unwrap_or("").to_string(),
            };
            let row_id = SharedString::from(format!("tok-{name}"));
            let mut r = h_flex()
                .id(row_id.clone())
                .group(row_id.clone())
                .h(px(28.))
                .pl(px(20.))
                .pr(px(8.))
                .gap(px(6.));
            if kind == "color" {
                let c =
                    canvas::color(&value, &Map::new()).unwrap_or(crate::geom::Color32::TRANSPARENT);
                let key = format!("tok:{name}:{}", mode.as_deref().unwrap_or(""));
                let (p, picked) = ws.color_picker(&key, c, window, cx);
                if let Some(c) = picked {
                    let (n, m) = (name.clone(), mode.clone());
                    ws.with_tab(cx, |t, s| t.set_token(s, &n, m.as_deref(), canvas::hex(c)));
                }
                r = r.child(super::props::swatch(&p, 16., cx));
            }
            let label = ws.rename_label(format!("token:{name}"), name.clone(), window, cx);
            r = r.child(div().flex_1().min_w_0().child(label));
            if kind != "color" {
                let key = format!("tok:{name}:{}", mode.as_deref().unwrap_or(""));
                let (input, typed) = ws.field(&key, &value, window, cx);
                if let Some(v) = typed {
                    let (n, m) = (name.clone(), mode.clone());
                    ws.with_tab(cx, |t, s| {
                        t.set_token(s, &n, m.as_deref(), v.trim().to_string())
                    });
                }
                r = r.child(
                    div()
                        .w(px(72.))
                        .text_color(cx.theme().muted_foreground)
                        .child(Input::new(&input).xsmall().appearance(false)),
                );
            }
            let n = name.clone();
            r = r.child(
                div().invisible().group_hover(row_id, |s| s.visible()).child(
                    Button::new(SharedString::from(format!("rm-{name}")))
                        .ghost()
                        .xsmall()
                        .child(Icon::empty().path("icons/minus.svg").size(px(10.)))
                        .tooltip("Delete token")
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.with_tab(cx, |t, s| {
                                t.commit(s, vec![json!({ "type": "remove", "path": format!("/theme/tokens/{n}") })])
                            })
                        })),
                ),
            );
            col = col.child(r);
        }
    }
    div().id("theme").size_full().overflow_y_scroll().child(col)
}

/// The vertical tool rail between the sidebar and the canvas.
pub fn tool_rail(ws: &mut Workspace, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let tool = ws.tab().map_or(Tool::Select, |t| t.tool);
    // The rail: 40x36 buttons, a 30x30 highlight, icons at their own sizes.
    let tools: [(Tool, &str, (f32, f32), &str); 7] = [
        (
            Tool::Select,
            "icons/mouse-pointer-2.svg",
            (20., 20.),
            "Move  V",
        ),
        (
            Tool::Hand,
            "icons/hand.svg",
            (20., 20.),
            "Hand  H (or hold Space)",
        ),
        (Tool::Frame, "icons/scan.svg", (20., 20.), "Frame  F"),
        (Tool::Rect, "icons/square.svg", (20., 20.), "Rectangle  R"),
        (Tool::Pen, "icons/pen-tool.svg", (20., 20.), "Pen  P"),
        (Tool::Text, "icons/a-large-small.svg", (20., 20.), "Text  T"),
        (
            Tool::Comment,
            "icons/message-circle-plus.svg",
            (20., 20.),
            "Comment  C",
        ),
    ];
    let theme = cx.theme().clone();
    let button =
        |id: SharedString, path: &'static str, (w, h): (f32, f32), on: bool, tip: &'static str| {
            div()
                .id(id)
                .w(px(40.))
                .h(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(30.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(if on {
                            theme.foreground
                        } else {
                            theme.foreground.opacity(0.72)
                        })
                        .when(on, |d| d.bg(gpui_kit::rgb(0x444444)))
                        .when(!on, |d| d.hover(|s| s.bg(theme.secondary)))
                        .child(
                            gpui_kit::component::Icon::empty()
                                .path(path)
                                .w(px(w))
                                .h(px(h)),
                        ),
                )
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        };
    let mut rail = v_flex()
        .w(px(42.))
        .h_full()
        .flex_none()
        .items_center()
        .pt(px(2.))
        .bg(cx.theme().sidebar)
        .border_r_1()
        .border_color(cx.theme().border);
    if !ws.show_left {
        rail = rail.child(
            button(
                "show-left".into(),
                "icons/panel-left.svg",
                (18., 18.),
                false,
                "Show sidebar",
            )
            .on_click(cx.listener(|ws, _, _, cx| {
                ws.show_left = true;
                cx.notify();
            })),
        );
    }
    for (i, (t, path, size, tip)) in tools.into_iter().enumerate() {
        if i == 2 {
            rail = rail.child(
                div()
                    .h(px(17.))
                    .flex()
                    .items_center()
                    .child(div().w(px(24.)).h_px().bg(cx.theme().border)),
            );
        }
        rail = rail.child(
            button(
                SharedString::from(format!("tool-{i}")),
                path,
                size,
                tool == t,
                tip,
            )
            .on_click(cx.listener(move |ws, _, window, cx| {
                window.focus(&ws.canvas_focus, cx);
                ws.with_tab(cx, |tab, _| tab.tool = t);
            })),
        );
    }
    // The third group: Insert, a PNG, JPG or SVG file.
    rail.child(
        div()
            .h(px(17.))
            .flex()
            .items_center()
            .child(div().w(px(24.)).h_px().bg(cx.theme().border)),
    )
    .child(
        button(
            "tool-insert".into(),
            "icons/image-plus.svg",
            (18., 18.),
            false,
            "Insert image or SVG",
        )
        .on_click(cx.listener(|_, _, window, cx| place_file(window, cx))),
    )
}

/// Pick a PNG, JPG or SVG and place it at the view's centre.
fn place_file(window: &mut Window, cx: &mut Context<Workspace>) {
    let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Insert".into()),
    });
    cx.spawn_in(window, async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else {
            return;
        };
        let _ = this.update_in(cx, |ws, window, cx| {
            let at = ws.tab().and_then(|t| t.screen_cam.zip(t.canvas_rect));
            let at = at.map_or(crate::geom::Pos2::ZERO, |(c, r)| c.world(r.center()));
            ws.add_files(&paths, at, window, cx);
        });
    })
    .detach();
}
