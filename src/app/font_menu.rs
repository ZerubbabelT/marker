//! The font list in the Typography section: every font a design can use, each name written in its own font.
use super::{
    Workspace,
    left::icon,
    paint,
    props::{family_css, field_box},
};
use crate::fonts::{self, Family};
use gpui_kit::component::{
    ActiveTheme, Sizable, h_flex,
    input::{Input, InputEvent, InputState},
    popover::Popover,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, RenderImage, SharedString, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, assets::IconName as Lucide, div, img, prelude::FluentBuilder,
    px, uniform_list,
};
use std::{collections::HashMap, sync::Arc};

/// The groups above the list, and what each holds.
const GROUPS: [(&str, &str); 7] = [
    ("All", ""),
    ("Sans", "sans"),
    ("Serif", "serif"),
    ("Display", "display"),
    ("Script", "handwriting"),
    ("Mono", "mono"),
    ("Mine", "installed"),
];

/// A row, and the height of the name's picture in it.
const ROW: f32 = 32.;
const SAMPLE: f32 = 24.;

pub struct FontMenu {
    open: bool,
    search: Entity<InputState>,
    group: &'static str,
    scroll: UniformListScrollHandle,
    /// Names written in their own font.
    samples: HashMap<String, Arc<RenderImage>>,
}

impl FontMenu {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search fonts\u{2026}"));
        cx.subscribe_in(&search, window, |ws, _, e: &InputEvent, _, cx| {
            match e {
                InputEvent::PressEnter { .. } => {
                    let query = ws.fonts.search.read(cx).value().trim().to_string();
                    let first = ws.fonts.shown(&[], cx).first().copied();
                    if let Some(f) = first.filter(|_| !query.is_empty()) {
                        ws.set_font(f, cx);
                    }
                    ws.fonts.open = false;
                }
                InputEvent::Change => ws.fonts.to_top(),
                _ => {}
            }
            cx.notify(); // the list follows the search
        })
        .detach();
        FontMenu {
            open: false,
            search,
            group: "",
            scroll: UniformListScrollHandle::new(),
            samples: HashMap::new(),
        }
    }

    fn to_top(&self) {
        self.scroll.scroll_to_item(0, gpui_kit::ScrollStrategy::Top);
    }

    /// The rows: names that start with the search come first. Without one, the fonts the file uses do.
    fn shown(&self, used: &[&'static Family], cx: &App) -> Vec<&'static Family> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let all = fonts::families().iter().filter(|f| {
            let group = self.group;
            group.is_empty() || f.kind == group || group == "installed" && f.installed
        });
        if query.is_empty() {
            let first = used.iter().copied().filter(|_| self.group.is_empty());
            let first: Vec<_> = first.collect();
            let rest = all.filter(|f| !first.iter().any(|u| u.name == f.name));
            let mut rows: Vec<_> = first.iter().copied().chain(rest).collect();
            if self.group == "installed" {
                // Ones you can only have from here, before the system's many Notos.
                rows.sort_by_key(|f| !f.kind.is_empty());
            }
            return rows;
        }
        // Searching looks everywhere.
        let mut found: Vec<_> = fonts::families()
            .iter()
            .filter(|f| f.name.to_lowercase().contains(&query))
            .collect();
        found.sort_by_key(|f| !f.name.to_lowercase().starts_with(&query));
        found
    }
}

impl Workspace {
    fn set_font(&mut self, f: &Family, cx: &mut Context<Self>) {
        let css = (f.name != "Inter").then(|| family_css(f).into());
        self.with_tab(cx, |t, s| {
            if let Some(id) = t.selection.clone() {
                t.set_style(s, &id, "fontFamily", css);
            }
        });
    }
}

/// The font's name as a field; opens the list.
pub fn font_button(
    ws: &Workspace,
    current: &'static Family,
    missing: Option<String>,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let (on_open, content) = (cx.entity(), cx.entity());
    let label = missing.clone().unwrap_or(current.name.clone());
    let value = h_flex()
        .justify_between()
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(missing.is_some(), |d| d.text_color(cx.theme().warning))
                .child(label),
        )
        .child(
            icon(Lucide::ChevronDown)
                .xsmall()
                .text_color(cx.theme().muted_foreground),
        )
        .into_any_element();
    let field = field_box("", value, cx)
        .id("font")
        .pl(px(8.))
        .cursor_pointer()
        .when_some(missing, |d, name| {
            let tip = format!(
                "{name} isn't installed or on Google Fonts. Shown in {}.",
                current.name
            );
            d.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
        });
    Popover::new("fonts")
        .trigger_style(gpui_kit::StyleRefinement::default().flex().w_full())
        .anchor(gpui_kit::Anchor::TopRight)
        .p_0()
        .bg(cx.theme().popover.alpha(1.))
        .open(ws.fonts.open)
        .track_focus(&ws.fonts.search.focus_handle(cx))
        .on_open_change(move |open, window, cx| {
            on_open.update(cx, |ws, cx| {
                ws.fonts.open = *open;
                ws.fonts.to_top();
                ws.fonts
                    .search
                    .update(cx, |s, cx| s.set_value("", window, cx));
                cx.notify();
            })
        })
        .trigger(super::props::Pressable(field.into_any_element()))
        .content(move |_, _, cx| content.update(cx, list))
}

fn list(ws: &mut Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let theme = cx.theme().clone();
    let Some(tab) = ws.tab() else {
        return div().into_any_element();
    };
    let tokens = crate::canvas::tokens(&tab.doc);
    let of = |s: crate::rich::Styles| {
        let s = crate::canvas::resolve(s, &tokens);
        fonts::pick(
            s.get("fontFamily")
                .and_then(|v| v.as_str())
                .unwrap_or("Inter"),
        )
    };
    let current = tab.selection.as_deref().map(|id| of(tab.shown_styles(id)));
    let mut used: Vec<&'static Family> = vec![];
    for (id, n) in tab.doc["nodes"].as_object().into_iter().flatten() {
        if n["textValue"].is_string() {
            let runs = crate::rich::spans(n).into_iter().map(|r| r.styles);
            let own = runs.filter(|s| s.contains_key("fontFamily"));
            for f in own.chain([crate::canvas::styles(&tab.doc, id)]).map(of) {
                if !used.iter().any(|u| u.name == f.name) {
                    used.push(f);
                }
            }
        }
    }
    used.sort_by_key(|f| &f.name);
    for (name, picture) in fonts::take_samples() {
        ws.fonts
            .samples
            .insert(name, Arc::new(paint::render_image(&picture)));
    }
    let shown = ws.fonts.shown(&used, cx);
    let searching = !ws.fonts.search.read(cx).value().trim().is_empty();
    let empty = shown.is_empty();

    let mut groups = h_flex().px_1p5().py_1().gap(px(2.));
    for (label, group) in GROUPS {
        let on = ws.fonts.group == group && !searching;
        groups = groups.child(
            div()
                .id(label)
                .px(px(5.5))
                .h(px(20.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .text_color(if on {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .when(on, |d| d.bg(theme.accent))
                .when(!on, |d| d.hover(|s| s.text_color(theme.foreground)))
                .child(label)
                .on_click(cx.listener(move |ws, _, window, cx| {
                    ws.fonts.group = group;
                    ws.fonts.to_top();
                    ws.fonts
                        .search
                        .update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                })),
        );
    }

    let (entity, look) = (cx.entity(), theme.clone());
    let rows = uniform_list("font-list", shown.len(), move |range, _, cx| {
        entity.update(cx, |ws, cx| {
            let row = |f: &'static Family, cx: &mut Context<Workspace>| {
                let on = current.is_some_and(|c| c.name == f.name);
                let name: SharedString = f.name.clone().into();
                let ours = matches!(f.name.as_str(), "Inter" | "Geist Mono");
                let sample = match ws.fonts.samples.get(&f.name) {
                    Some(picture) => {
                        let size = picture.size(0);
                        let wide = size.width.0 as f32 / size.height.0 as f32 * SAMPLE;
                        img(picture.clone())
                            .h(px(SAMPLE))
                            .w(px(wide))
                            .into_any_element()
                    }
                    None if f.installed || ours => div()
                        .text_size(px(15.))
                        .font_family(name.clone())
                        .child(name)
                        .into_any_element(),
                    None => {
                        fonts::ask_sample(&f.name);
                        div()
                            .text_color(look.muted_foreground)
                            .child(name)
                            .into_any_element()
                    }
                };
                div().px_1p5().w_full().child(
                    h_flex()
                        .id(SharedString::from(format!("font-{}", f.name)))
                        .h(px(ROW))
                        .px_2()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(on, |r| r.bg(look.accent))
                        .hover(|s| s.bg(look.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(sample),
                        )
                        .when(on, |r| r.child(icon(Lucide::Check).xsmall()))
                        // The list stays open, to try one after another on the canvas.
                        .on_click(cx.listener(move |ws, _, _, cx| ws.set_font(f, cx))),
                )
            };
            shown[range].iter().map(|f| row(f, cx)).collect()
        })
    })
    .track_scroll(&ws.fonts.scroll)
    .h(px(ROW * 10.));

    v_flex()
        .w(px(308.))
        .child(
            h_flex()
                .h(px(36.))
                .px_1p5()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    Input::new(&ws.fonts.search)
                        .appearance(false)
                        .prefix(icon(Lucide::Search).small()),
                ),
        )
        .child(groups)
        .child(if empty {
            div()
                .h(px(ROW * 10.))
                .px_3p5()
                .py_1()
                .text_color(theme.muted_foreground)
                .child("No fonts match. One you just installed shows up when Marker starts again.")
                .into_any_element()
        } else {
            rows.into_any_element()
        })
        .pb_1p5()
        .into_any_element()
}
