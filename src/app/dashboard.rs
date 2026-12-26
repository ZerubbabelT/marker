//! The dashboard: every file as a card or a row, what you can do with one, and the trash.
use super::{Save, Workspace, left::icon, paint};
use crate::{files, server};
use gpui_kit::component::{
    ActiveTheme, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    notification::Notification,
    v_flex,
};
use gpui_kit::{
    AnyElement, Context, Entity, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window,
    assets::IconName as Lucide, div, point, prelude::FluentBuilder, px,
};
use serde_json::json;

/// Identifies the "couldn't save" toast, so the outcome replaces it.
struct SaveToast;

impl Workspace {
    pub(super) fn show_dashboard(&mut self) {
        self.active = None;
        self.refresh_files();
    }

    fn refresh_files(&mut self) {
        self.files = server::list_files();
        self.has_trash = !files::trashed().is_empty();
    }

    /// Open a file from its card, or say why it can't be.
    fn open_card(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming_file.as_deref() == Some(file) {
            return;
        }
        match self.server.problem(file) {
            Some(_) if files::backup_time(file).is_some() => {
                window.push_notification("Right-click this file to restore its backup", cx)
            }
            Some(why) => window.push_notification(format!("{why}, and it has no backup"), cx),
            None => self.open(file),
        }
        cx.notify();
    }

    /// Runs a change to the files on disk, then shows the result or its error.
    fn change_files(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&server::App) -> Result<(), String>,
    ) -> bool {
        let result = f(&self.server);
        self.refresh_files();
        cx.notify();
        let ok = result.is_ok();
        if let Err(e) = result {
            window.push_notification(Notification::error(e), cx);
        }
        ok
    }

    fn delete_file(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.server.doc(file);
        let name = doc["name"].as_str().unwrap_or("Untitled").to_string();
        if !self.change_files(window, cx, |s| s.delete_file(file)) {
            return;
        }
        if let Some(i) = self.tabs.iter().position(|t| t.file == file) {
            self.close(i);
        }
        let (ws, id) = (cx.entity(), file.to_string());
        let note = Notification::new()
            .message(format!("Moved “{name}” to the trash"))
            .content(move |_, _, cx| {
                let (ws, id) = (ws.clone(), id.clone());
                Button::new("undo-delete")
                    .small()
                    .mt_2()
                    .label("Undo")
                    .on_click(cx.listener(move |note, _, window, cx| {
                        ws.update(cx, |ws, cx| {
                            ws.change_files(window, cx, |_| files::untrash(&id));
                        });
                        note.dismiss(window, cx);
                    }))
                    .into_any_element()
            });
        window.push_notification(note, cx);
    }

    /// The name on a card or a tab: plain text, or a field while it's being renamed.
    pub(super) fn file_name(
        &mut self,
        file: &str,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.renaming_file.as_deref() != Some(file) {
            return div().truncate().child(name).into_any_element();
        }
        let key = format!("file-name:{file}");
        // Enter, or focus moved to another field.
        if self.committed.remove(&key).is_some() {
            self.finish_rename(window, cx);
            let doc = self.server.doc(file);
            let name = doc["name"].as_str().unwrap_or(&name).to_string();
            return div().truncate().child(name).into_any_element();
        }
        let (state, _) = self.field(&key, &name, window, cx);
        div()
            // Escape keeps the old name.
            .capture_key_down(cx.listener(|ws, e: &gpui_kit::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    ws.leave_fields(window, cx);
                    ws.renaming_file = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            // A click anywhere else on the dashboard saves; one in the field doesn't.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // The field has its own right-click menu.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(Input::new(&state).xsmall())
            .into_any_element()
    }

    /// Saves the name being typed. Also called when a file opens over the dashboard: the field goes away
    /// without reporting that it lost focus.
    pub(super) fn finish_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.renaming_file.take() else {
            return;
        };
        self.leave_fields(window, cx);
        let Some(state) = self.fields.get(&format!("file-name:{file}")) else {
            return;
        };
        let new = state.read(cx).value().trim().to_string();
        if new.is_empty() || self.server.doc(&file)["name"] == new.as_str() {
            return;
        }
        let edit = json!({ "type": "add", "path": "/name", "value": new });
        let srv = self.server.clone();
        match self.tabs.iter_mut().find(|t| t.file == file) {
            Some(tab) => tab.commit(&srv, vec![edit]),
            None => _ = srv.apply(&file, 0, &[edit]),
        }
    }

    fn start_rename(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = format!("file-name:{file}");
        self.committed.remove(&key);
        self.renaming_file = Some(file.to_string());
        let doc = self.server.doc(file);
        let name = doc["name"].as_str().unwrap_or("").to_string();
        let (state, _) = self.field(&key, &name, window, cx);
        state.update(cx, |s, cx| {
            s.set_value(name, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Takes the keys back from the text field being typed in, so shortcuts work again.
    fn leave_fields(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mut fields = self.fields.values();
        if fields.any(|f| f.read(cx).focus_handle(cx).is_focused(window)) {
            window.focus(self.home_focus(), cx);
        }
    }

    /// Ctrl+S. Finishes what's being typed, too.
    pub(super) fn save_file(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_typing();
        self.leave_fields(window, cx);
        let note = match self.server.save(file) {
            Ok(()) => Notification::success("Saved"),
            Err(why) => Notification::error(why).title("Couldn't save"),
        };
        window.push_notification(note.id::<SaveToast>(), cx);
        cx.notify();
    }

    /// Says when a save fails, and keeps trying until it works.
    pub(super) fn watch_saves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_failed {
            return;
        }
        let Some((name, why)) = self.server.unsaved() else {
            return;
        };
        self.save_failed = true;
        let srv = self.server.clone();
        cx.spawn_in(window, async move |ws, cx| {
            let _ = cx.update(|window, cx| {
                let note = Notification::error(why)
                    .id::<SaveToast>()
                    .title(format!("Couldn't save “{name}”"))
                    .content(|_, _, _| {
                        "Keep marker open: your latest edits are only here. It keeps trying."
                            .into_any_element()
                    })
                    .autohide(false);
                window.push_notification(note, cx);
            });
            while srv.unsaved().is_some() {
                let wait = std::time::Duration::from_secs(3);
                cx.background_executor().timer(wait).await;
                srv.retry_saves();
            }
            let _ = ws.update_in(cx, |ws, window, cx| {
                ws.save_failed = false;
                let note = Notification::success("Saved").id::<SaveToast>();
                window.push_notification(note, cx);
            });
        })
        .detach();
    }

    /// Mouse wheels move in notches, so glide to where they point; touchpads are already smooth.
    fn dashboard_wheel(&mut self, e: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let at = self.dash_scroll.offset();
        let by = f32::from(e.delta.pixel_delta(window.line_height()).y);
        let now = std::time::Instant::now();
        let (from, last) = self.dash_glide.unwrap_or((at.y.into(), now));
        if e.delta.precise() || cx.reduce_motion() {
            self.dash_glide = None;
            self.dash_scroll.set_offset(point(at.x, at.y + px(by)));
        } else {
            self.dash_glide = Some((from + by, last));
        }
        cx.notify();
    }

    pub(super) fn dashboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if let Some((to, last)) = self.dash_glide {
            let now = std::time::Instant::now();
            let at = self.dash_scroll.offset();
            // Every step, as switching to rows mid-glide moves the end.
            let end = -f32::from(self.dash_scroll.max_offset().y);
            let to = to.clamp(end.min(0.), 0.);
            let y = glide(at.y.into(), to, (now - last).as_secs_f32());
            self.dash_scroll.set_offset(point(at.x, px(y)));
            self.dash_glide = (y != to).then_some((to, now));
            if y != to {
                window.request_animation_frame();
            }
        }
        let files = self.files.clone();
        let current = self.active.map(|i| self.tabs[i].file.clone());
        let list = self.dash_list;
        let dim = gpui_kit::white().opacity(0.65);
        let mut grid = if list {
            // The list header: the rows' columns in 65% white.
            v_flex().child(
                h_flex()
                    .h(px(32.))
                    .my(px(10.))
                    .px(px(8.))
                    .text_color(dim)
                    .child(div().w(px(352.)).child("Name"))
                    .child(div().w(px(180.)).child("Edited"))
                    .child(div().child("Created")),
            )
        } else {
            h_flex().flex_wrap().gap(px(24.))
        };
        for f in files {
            let d = self.server.doc(&f);
            let name = d["name"].as_str().unwrap_or(&f).to_string();
            let problem = self.server.problem(&f);
            let edited = match &problem {
                Some(why) => div().text_color(cx.theme().danger).child(why.clone()),
                None if list => div().child(server::ago(&f, false)),
                None => div().child(format!("Edited {}", server::ago(&f, false))),
            };
            let name = self.file_name(&f, name, window, cx);
            let (entity, menu_file) = (cx.entity(), f.clone());
            let menu = move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
                file_menu(menu, &entity, &menu_file, window, cx)
            };
            let painter = self.painter.clone();
            let preview = gpui_kit::canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let r = paint::rect(bounds);
                    let page = d["pages"][0]["id"].as_str().unwrap_or("").to_string();
                    let layout = crate::canvas::layout_page(&d, &page);
                    let cam = crate::editor::fit(&layout, r, 12.0);
                    let p = crate::draw::Painter::new(r);
                    crate::canvas::paint(
                        &p,
                        &d,
                        &layout,
                        crate::canvas::Cam {
                            origin: r.min.to_vec2() + cam.origin,
                            zoom: cam.zoom,
                        },
                        None,
                    );
                    painter.paint(p.take(), window, cx);
                },
            )
            .size_full();
            let file = f.clone();
            let open = current.as_deref() == Some(f.as_str());
            if list {
                // A list row: 79 px, a 96×63 thumbnail, then name, edited and created.
                grid = grid.child(
                    h_flex()
                        .id(SharedString::from(format!("file-{f}")))
                        .h(px(79.))
                        .px(px(8.))
                        .rounded(px(7.5))
                        .cursor_pointer()
                        .when(open, |s| s.bg(gpui_kit::white().opacity(0.05)))
                        .hover(|s| s.bg(gpui_kit::white().opacity(0.05)))
                        .on_click(cx.listener(move |ws, _, window, cx| {
                            ws.open_card(&file, window, cx);
                        }))
                        .child(
                            div()
                                .w(px(96.))
                                .h(px(63.))
                                .flex_none()
                                .rounded(px(4.))
                                .overflow_hidden()
                                .bg(gpui_kit::rgb(0x282828))
                                .child(preview),
                        )
                        .child(div().w(px(256.)).pl(px(16.)).truncate().child(name))
                        .child(div().w(px(180.)).text_color(dim).child(edited))
                        .child(div().text_color(dim).child(server::ago(&f, true)))
                        .context_menu(menu),
                );
                continue;
            }
            // A card: 333×275, 10 px radius, title and "Edited …" at 12 px, preview inset 4 px.
            grid = grid.child(
                v_flex()
                    .id(SharedString::from(format!("file-{f}")))
                    .w(px(333.))
                    .h(px(275.))
                    .rounded(px(10.))
                    .border_1()
                    .when(open, |s| {
                        s.bg(gpui_kit::rgb(0x262e3b)).border_color(cx.theme().ring)
                    })
                    .when(!open, |s| {
                        s.bg(gpui_kit::rgb(0x2a2a2a))
                            .border_color(gpui_kit::white().opacity(0.05))
                            .hover(|s| s.border_color(gpui_kit::white().opacity(0.13)))
                    })
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        ws.open_card(&file, window, cx);
                    }))
                    .child(
                        v_flex()
                            .h(px(57.))
                            .px(px(11.))
                            .pt(px(11.))
                            .gap(px(2.))
                            .child(div().text_color(gpui_kit::white().opacity(0.9)).child(name))
                            .child(
                                div()
                                    .text_color(gpui_kit::white().opacity(0.575))
                                    .child(edited),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .mx(px(3.))
                            .mb(px(3.))
                            .rounded(px(4.))
                            .bg(gpui_kit::rgb(0x282828))
                            .overflow_hidden()
                            .child(preview),
                    )
                    .context_menu(menu),
            );
        }
        v_flex()
            .size_full()
            .bg(gpui_kit::rgb(0x222222))
            .on_scroll(cx.listener(|ws, e, window, cx| ws.dashboard_wheel(e, window, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ws, _, window, cx| {
                    ws.finish_rename(window, cx);
                    cx.notify();
                }),
            )
            .px(px(80.))
            .pt(px(20.))
            .child(
                h_flex()
                    .h(px(57.))
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(24.))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child("Recents"),
                    )
                    .when(self.has_trash, |d| d.child(trash_menu(cx)))
                    .child(
                        h_flex()
                            .id("dash-new")
                            .h(px(28.))
                            .pl(px(8.))
                            .pr(px(12.))
                            .gap(px(6.))
                            .rounded(px(7.5))
                            .bg(gpui_kit::rgb(0xf2f2f2))
                            .hover(|s| s.bg(gpui_kit::white()))
                            .text_color(gpui_kit::rgb(0x373737))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .cursor_pointer()
                            .child(
                                gpui_kit::component::Icon::empty()
                                    .path("icons/plus.svg")
                                    .size(px(10.)),
                            )
                            .child("New file")
                            .on_click(cx.listener(|ws, _, _, cx| {
                                ws.new_file();
                                cx.notify();
                            })),
                    )
                    .child(view_toggle(list, cx)),
            )
            .child(
                div()
                    .id("files")
                    .flex_1()
                    .pt(px(31.))
                    // Not `overflow_y_scroll`: that jumps a whole notch. `dashboard_wheel` moves it.
                    .overflow_hidden()
                    .track_scroll(&self.dash_scroll)
                    .child(grid),
            )
    }
}

/// A file's right-click menu.
fn file_menu(
    menu: PopupMenu,
    ws: &Entity<Workspace>,
    file: &str,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let item = |label: SharedString,
                f: fn(&mut Workspace, &str, &mut Window, &mut Context<Workspace>)| {
        let file = file.to_string();
        PopupMenuItem::new(label)
            .on_click(window.listener_for(ws, move |ws, _, window, cx| f(ws, &file, window, cx)))
    };
    let menu = menu.min_w(180.);
    let menu = if ws.read(cx).server.problem(file).is_none() {
        menu.item(item("Open".into(), Workspace::open_card))
            .item(item("Rename".into(), Workspace::start_rename))
            .item(item("Duplicate".into(), |ws, file, window, cx| {
                ws.change_files(window, cx, |s| files::duplicate(&s.doc(file)));
            }))
    } else if let Some(at) = files::backup_time(file) {
        let label = format!("Restore backup from {}", server::since(at));
        menu.item(item(label.into(), |ws, file, window, cx| {
            ws.change_files(window, cx, |_| files::restore_backup(file));
        }))
    } else {
        menu.label("No backup to restore")
    };
    menu.separator()
        .item(item("Delete".into(), Workspace::delete_file))
}

/// An open file's right-click menu, on its tab.
pub(super) fn tab_menu(
    menu: PopupMenu,
    ws: &Entity<Workspace>,
    file: &str,
    window: &mut Window,
) -> PopupMenu {
    let item = |label: &'static str,
                f: fn(&mut Workspace, usize, &mut Window, &mut Context<Workspace>)| {
        let file = file.to_string();
        PopupMenuItem::new(label).on_click(window.listener_for(ws, move |ws, _, window, cx| {
            if let Some(i) = ws.tabs.iter().position(|t| t.file == file) {
                f(ws, i, window, cx);
                cx.notify();
            }
        }))
    };
    menu.min_w(180.)
        .item(
            item("Save", |ws, i, window, cx| {
                let file = ws.tabs[i].file.clone();
                ws.save_file(&file, window, cx);
            })
            .action(Box::new(Save)),
        )
        .item(item("Rename", |ws, i, window, cx| {
            ws.active = Some(i);
            let file = ws.tabs[i].file.clone();
            ws.start_rename(&file, window, cx);
        }))
        .separator()
        .item(item("Close", |ws, i, _, _| ws.close(i)))
}

/// The trash: pick a file to put it back.
fn trash_menu(cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let ws = cx.entity();
    Button::new("trash")
        .ghost()
        .h(px(28.))
        .child(icon(Lucide::Trash).size(px(16.)))
        .tooltip("Trash")
        .dropdown_menu(move |mut menu, window, _| {
            menu = menu
                .label("Restore from trash")
                .max_h(px(420.))
                .scrollable(true);
            for (id, name, edited) in files::trashed() {
                let label = format!("{name} · edited {}", server::since(edited));
                menu = menu.item(PopupMenuItem::new(label).on_click(window.listener_for(
                    &ws,
                    move |ws, _, window, cx| {
                        ws.change_files(window, cx, |_| files::untrash(&id));
                    },
                )));
            }
            menu
        })
}

/// The grid / list switch: a 56×28 white-5% track, the active 26 px button raised.
fn view_toggle(list: bool, cx: &mut Context<Workspace>) -> gpui_kit::Div {
    let button = |id: &'static str, path: &'static str, on: bool, to_list: bool| {
        div()
            .id(id)
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.5))
            .cursor_pointer()
            .text_color(gpui_kit::white().opacity(if on { 0.9 } else { 0.575 }))
            .when(on, |d| {
                d.bg(gpui_kit::white().opacity(0.05)).shadow(vec![
                    gpui_kit::BoxShadow::new(px(0.), px(0.), gpui_kit::white().opacity(0.133))
                        .blur_radius(px(0.5))
                        .spread_radius(px(0.5)),
                    gpui_kit::BoxShadow::new(px(0.), px(0.), gpui_kit::black().opacity(0.667))
                        .blur_radius(px(1.5))
                        .spread_radius(px(-1.)),
                ])
            })
            .child(gpui_kit::component::Icon::empty().path(path).size(px(15.)))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.dash_list = to_list;
                cx.notify();
            }))
    };
    h_flex()
        .w(px(56.))
        .h(px(28.))
        .px_px()
        .rounded(px(8.5))
        .bg(gpui_kit::white().opacity(0.05))
        .child(button("view-grid", "icons/mk-grid.svg", !list, false))
        .child(button("view-list", "icons/mk-list.svg", list, true))
}

/// The next step from `at` towards `to` after `dt` seconds: fast at first, then easing in, the same at any
/// frame rate. Lands exactly on `to`.
fn glide(at: f32, to: f32, dt: f32) -> f32 {
    let next = to + (at - to) * (-dt / 0.07).exp();
    if (next - to).abs() < 0.5 { to } else { next }
}
