//! The desktop app on GPUI + GPUI Kit: title bar with file tabs, the sidebar (agent, layers, components, theme),
//! tool rail, canvas and properties, on top of the shared document and its server.
mod agent;
mod canvas;
mod comments;
mod connect;
pub mod cursor;
mod dashboard;
mod font_menu;
mod launcher;
mod left;
mod paint;
mod props;
#[cfg(test)]
mod tests;
mod update;

use crate::geom::Pos2;
use crate::{
    doc,
    editor::{
        edit::{finish_editing, start_editing},
        tab::{Align, Tab, Tool, clip_from_text, clip_text, clipboard},
    },
    files,
    rich::Toggle,
    server,
};
use canvas::CanvasState;
use gpui_kit::component::{
    ActiveTheme, IconName, Sizable, Theme, ThemeMode, TitleBar, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{InputEvent, InputState},
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    resizable::{h_resizable, resizable_panel},
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, ExternalPaths, FocusHandle, Hsla,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowBounds, WindowOptions, actions,
    div, prelude::FluentBuilder, px, size,
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};

pub use canvas::{ACCENT, COMPONENT};

actions!(
    marker,
    [
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
        PasteReplace,
        Duplicate,
        Delete,
        SelectAll,
        AlignLeft,
        AlignCenterX,
        AlignRight,
        AlignTop,
        AlignCenterY,
        AlignBottom,
        SpaceX,
        SpaceY,
        Bold,
        Italic,
        Underline,
        Group,
        FrameSelection,
        Ungroup,
        CreateComponent,
        DetachInstance,
        BringToFront,
        SendToBack,
        AddFlex,
        RemoveFlex,
        ZoomIn,
        ZoomOut,
        ZoomToFit,
        ZoomTo100,
        SelectTool,
        HandTool,
        FrameTool,
        RectTool,
        TextTool,
        CommentTool,
        PenTool,
        Escape,
        Enter,
        NudgeLeft,
        NudgeRight,
        NudgeUp,
        NudgeDown,
        NudgeLeftBig,
        NudgeRightBig,
        NudgeUpBig,
        NudgeDownBig,
        NewFile,
        Save,
        CtrlZoomIn,
        CtrlZoomOut,
        CtrlZoomReset,
    ]
);

const CANVAS: &str = "Canvas";

/// Ctrl (Cmd on macOS): what "secondary" shortcuts and deep-select clicks use.
pub fn cmd(m: &gpui_kit::Modifiers) -> bool {
    m.control || m.platform
}

fn key_bindings() -> Vec<KeyBinding> {
    let c = Some(CANVAS);
    let mut keys = vec![
        KeyBinding::new("ctrl-alt-g", FrameSelection, c),
        KeyBinding::new("ctrl-alt-k", CreateComponent, c),
        KeyBinding::new("ctrl-alt-b", DetachInstance, c),
        KeyBinding::new("ctrl-a", SelectAll, c),
        KeyBinding::new("ctrl-b", Bold, c),
        KeyBinding::new("ctrl-i", Italic, c),
        KeyBinding::new("ctrl-u", Underline, c),
        KeyBinding::new("alt-a", AlignLeft, c),
        KeyBinding::new("alt-h", AlignCenterX, c),
        KeyBinding::new("alt-d", AlignRight, c),
        KeyBinding::new("alt-w", AlignTop, c),
        KeyBinding::new("alt-v", AlignCenterY, c),
        KeyBinding::new("alt-s", AlignBottom, c),
        KeyBinding::new("alt-shift-h", SpaceX, c),
        KeyBinding::new("alt-shift-v", SpaceY, c),
        KeyBinding::new("ctrl-g", Group, c),
        KeyBinding::new("ctrl-backspace", Ungroup, c),
        KeyBinding::new("ctrl-shift-r", PasteReplace, c),
        KeyBinding::new("]", BringToFront, c),
        KeyBinding::new("[", SendToBack, c),
        KeyBinding::new("shift-a", AddFlex, c),
        KeyBinding::new("shift-alt-a", RemoveFlex, c),
        KeyBinding::new("ctrl-z", Undo, c),
        KeyBinding::new("ctrl-shift-z", Redo, c),
        KeyBinding::new("ctrl-y", Redo, c),
        KeyBinding::new("ctrl-d", Duplicate, c),
        KeyBinding::new("ctrl-c", Copy, c),
        KeyBinding::new("ctrl-x", Cut, c),
        KeyBinding::new("ctrl-v", Paste, c),
        KeyBinding::new("shift-0", ZoomTo100, c),
        KeyBinding::new("shift-1", ZoomToFit, c),
        KeyBinding::new("=", ZoomIn, c),
        KeyBinding::new("+", ZoomIn, c),
        KeyBinding::new("-", ZoomOut, c),
        // Canvas zoom from anywhere.
        KeyBinding::new("ctrl-=", CtrlZoomIn, None),
        KeyBinding::new("ctrl-+", CtrlZoomIn, None),
        KeyBinding::new("ctrl-shift-=", CtrlZoomIn, None),
        KeyBinding::new("ctrl--", CtrlZoomOut, None),
        KeyBinding::new("ctrl-0", CtrlZoomReset, None),
        KeyBinding::new("ctrl-1", ZoomToFit, None),
        KeyBinding::new("v", SelectTool, c),
        KeyBinding::new("h", HandTool, c),
        KeyBinding::new("f", FrameTool, c),
        KeyBinding::new("a", FrameTool, c),
        KeyBinding::new("r", RectTool, c),
        KeyBinding::new("t", TextTool, c),
        KeyBinding::new("c", CommentTool, c),
        KeyBinding::new("p", PenTool, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("backspace", Delete, c),
        KeyBinding::new("escape", Escape, c),
        KeyBinding::new("enter", Enter, c),
        KeyBinding::new("left", NudgeLeft, c),
        KeyBinding::new("right", NudgeRight, c),
        KeyBinding::new("up", NudgeUp, c),
        KeyBinding::new("down", NudgeDown, c),
        KeyBinding::new("shift-left", NudgeLeftBig, c),
        KeyBinding::new("shift-right", NudgeRightBig, c),
        KeyBinding::new("shift-up", NudgeUpBig, c),
        KeyBinding::new("shift-down", NudgeDownBig, c),
        KeyBinding::new("ctrl-n", NewFile, None),
        KeyBinding::new("ctrl-s", Save, None),
    ];
    for (i, key) in agent::PICK_KEYS.into_iter().enumerate() {
        keys.push(KeyBinding::new(
            key,
            agent::PickModel(i),
            Some(agent::PICKER),
        ));
    }
    keys
}

/// What the sidebar shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    Agent,
    Layers,
    Theme,
}

pub struct Workspace {
    server: server::App,
    rt: tokio::runtime::Handle,
    tabs: Vec<Tab>,
    active: Option<usize>,
    show_left: bool,
    side: Side,
    files: Vec<String>,
    has_trash: bool,
    /// The file whose name is being typed on the dashboard.
    renaming_file: Option<String>,
    /// A save failed and is being retried.
    save_failed: bool,
    /// The dashboard shows files as rows instead of cards.
    dash_list: bool,
    dash_scroll: ScrollHandle,
    layers_scroll: ScrollHandle,
    /// Where the mouse wheel is gliding the dashboard to, and when it last moved.
    dash_glide: Option<(f32, std::time::Instant)>,
    /// The comment composer or thread open on the canvas.
    comment: Option<comments::Popover>,
    /// The composer was open in the last frame.
    was_writing: bool,
    /// The file and whether the Comment tool was on when its public link was last checked for comments.
    comments_checked: (String, bool),
    wake: server::Wake,
    painter: paint::Images,
    canvas: CanvasState,
    canvas_focus: FocusHandle,
    /// Focused on the dashboard when nothing else is, so app-wide shortcuts (Ctrl +/-) have somewhere to land.
    root_focus: FocusHandle,
    /// Text fields by key, with the value each last committed (Enter or leaving the field).
    fields: HashMap<String, Entity<InputState>>,
    committed: HashMap<String, String>,
    /// The field with typed text that isn't committed yet.
    typing: Option<String>,
    /// Color pickers by key, and the color each last picked.
    pickers: HashMap<String, Entity<gpui_kit::component::color_picker::ColorPickerState>>,
    picked: HashMap<String, crate::geom::Color32>,
    /// Sliders by key, and the value each last moved to (true once released).
    sliders: HashMap<String, Entity<gpui_kit::component::slider::SliderState>>,
    slid: HashMap<String, (f32, bool)>,
    /// The doc before the current slider drag, so its undo step restores the pre-drag value.
    slide_base: Option<Value>,
    agent: agent::AgentPanel,
    fonts: font_menu::FontMenu,
    /// The agent picked in the Connect your agent dialog.
    connect_agent: usize,
    /// "Or, install manually" opened in the Connect dialog.
    connect_manual: bool,
    _subs: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        server: server::App,
        rt: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if server::list_files().is_empty() {
            let _ = std::fs::create_dir_all(server::data_dir());
            let _ = std::fs::write(
                server::data_dir().join("welcome.json"),
                doc::welcome_file("welcome").to_string(),
            );
        }
        // Background threads (server, agent) ask for a redraw through this. GPUI's test scheduler
        // rejects wakeups from other threads, so tests redraw by themselves instead.
        let wake: server::Wake = if cfg!(test) {
            Arc::new(|| {})
        } else {
            let notify = Arc::new(tokio::sync::Notify::new());
            let n = notify.clone();
            cx.spawn(async move |this, cx| {
                loop {
                    n.notified().await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
            .detach();
            Arc::new(move || notify.notify_one())
        };
        let w = wake.clone();
        crate::fonts::on_arrival(move || w());
        let agent = agent::AgentPanel::new(window, cx);
        let fonts = font_menu::FontMenu::new(window, cx);
        let mut ws = Workspace {
            server,
            rt,
            tabs: vec![],
            active: None,
            show_left: true,
            side: Side::Layers,
            files: server::list_files(),
            has_trash: !files::trashed().is_empty(),
            renaming_file: None,
            save_failed: false,
            dash_list: false,
            dash_scroll: ScrollHandle::new(),
            layers_scroll: ScrollHandle::new(),
            dash_glide: None,
            comment: None,
            was_writing: false,
            comments_checked: Default::default(),
            wake,
            painter: Default::default(),
            canvas: CanvasState::default(),
            canvas_focus: cx.focus_handle(),
            root_focus: cx.focus_handle(),
            fields: HashMap::new(),
            committed: HashMap::new(),
            typing: None,
            pickers: HashMap::new(),
            picked: HashMap::new(),
            sliders: HashMap::new(),
            slid: HashMap::new(),
            slide_base: None,
            agent,
            fonts,
            connect_agent: 0,
            connect_manual: false,
            _subs: vec![],
        };
        let ok = |f: &String| ws.server.problem(f).is_none();
        let start = server::list_files().into_iter().find(ok);
        if let Some(file) = start {
            ws.open(&file);
        }
        // Text still being typed is saved however the app goes away: quit, or its window closed.
        cx.on_app_quit(|ws, _| {
            ws.finish_typing();
            async {}
        })
        .detach();
        cx.on_release(|ws, _| ws.finish_typing()).detach();
        if !cfg!(test) {
            let entity = cx.weak_entity();
            let check = cx
                .background_executor()
                .spawn(async { update::available() });
            window
                .spawn(cx, async move |cx| {
                    if let Some(release) = check.await {
                        let _ = cx.update(|window, cx| update::show(release, entity, window, cx));
                    }
                })
                .detach();
        }
        ws
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active?)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active?)
    }

    fn open(&mut self, file: &str) {
        if let Some(i) = self.tabs.iter().position(|t| t.file == file) {
            self.active = Some(i);
            return;
        }
        // The dashboard says what's wrong with it.
        if self.server.problem(file).is_some() {
            return;
        }
        self.tabs
            .push(Tab::open(&self.server, &self.rt, self.wake.clone(), file));
        self.active = Some(self.tabs.len() - 1);
    }

    /// Nothing is saved until the first edit, so a file you only opened leaves no trace.
    fn new_file(&mut self) {
        self.open(&files::new_id());
    }

    /// What takes the keys when no text field does.
    fn home_focus(&self) -> &FocusHandle {
        match self.active {
            Some(_) => &self.canvas_focus,
            None => &self.root_focus,
        }
    }

    /// Save the text being typed in every open file.
    fn finish_typing(&mut self) {
        for t in &mut self.tabs {
            finish_editing(t, &self.server);
        }
    }

    fn close(&mut self, i: usize) {
        finish_editing(&mut self.tabs[i], &self.server);
        let t = self.tabs.remove(i);
        self.agent.forget(&t.file);
        t.waker.abort();
        self.active = match self.active {
            Some(a) if a > i => Some(a - 1),
            Some(a) if a == i => (!self.tabs.is_empty()).then(|| i.min(self.tabs.len() - 1)),
            a => a,
        };
    }

    /// A retained text field for `key`. Returns the value the user just committed, if any.
    pub fn field(
        &mut self,
        key: &str,
        current: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Option<String>) {
        let state = match self.fields.get(key) {
            Some(s) => s.clone(),
            None => {
                let s = cx.new(|cx| InputState::new(window, cx).default_value(current));
                let k = key.to_string();
                self._subs.push(cx.subscribe_in(
                    &s,
                    window,
                    move |ws, s, e: &InputEvent, window, cx| {
                        if matches!(e, InputEvent::Change) {
                            ws.typing = Some(k.clone());
                        }
                        if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            ws.typing.take_if(|t| *t == k);
                            ws.committed
                                .insert(k.clone(), s.read(cx).value().to_string());
                            cx.notify();
                        }
                        if matches!(e, InputEvent::Blur) {
                            // It comes at the end of a draw, where `notify` does nothing.
                            let k = k.clone();
                            cx.on_next_frame(window, |_, window, cx| {
                                cx.notify();
                                // Nobody took it: its layer is gone. It mustn't change that layer later.
                                cx.on_next_frame(window, move |ws, _, _| {
                                    ws.committed.remove(&k);
                                });
                            });
                        }
                    },
                ));
                self.fields.insert(key.to_string(), s.clone());
                s
            }
        };
        let typed = self.committed.remove(key).filter(|v| v != current);
        let focused = gpui_kit::Focusable::focus_handle(state.read(cx), cx).is_focused(window);
        // `Blur` comes a frame after the focus is gone; the typed text has to last until then.
        let typing = self.typing.as_deref() == Some(key);
        if !focused && !typing && typed.is_none() && state.read(cx).value() != current {
            let v = current.to_string();
            state.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        (state, typed)
    }

    /// Commits what's typed in a field, if anything, like Enter. The next draw applies it.
    fn commit_typed(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.typing.take() else {
            return false;
        };
        let text = self.fields[&key].read(cx).value().to_string();
        self.committed.insert(key, text);
        cx.notify();
        true
    }

    /// `factor` None = back to 100%.
    fn ctrl_zoom(&mut self, factor: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.pointer.is_some() {
            self.canvas.auto_fit = None;
            self.with_tab(cx, |t, _| match factor {
                Some(f) => t.zoom_by(f),
                None => t.zoom_by(1.0 / t.cam.map_or(1.0, |c| c.zoom)),
            });
        } else {
            self.app_zoom(
                factor.map_or(0.0, |f| if f > 1.0 { 1.1 } else { 1.0 / 1.1 }),
                window,
            );
        }
    }

    /// Scale the whole UI by `factor` (0 = reset), like an Electron app's View > Zoom.
    fn app_zoom(&mut self, factor: f32, window: &mut Window) {
        #[cfg(target_os = "linux")]
        {
            let z = if factor == 0.0 {
                DEFAULT_ZOOM
            } else {
                gpui_linux::ui_zoom() * factor
            };
            gpui_linux::set_ui_zoom(z);
            // Remembered, so the next launch opens at the zoom you left it at.
            #[cfg(not(test))]
            let _ = std::fs::write(server::data_dir().join("ui-zoom"), z.to_string());
        }
        let _ = factor;
        window.refresh();
    }

    fn copy_selection(&mut self, cut: bool, cx: &mut Context<Self>) {
        let srv = self.server.clone();
        let Some(tab) = self.tab_mut() else { return };
        if tab.copy() {
            let clip = clipboard().unwrap();
            // Cut layers are gone from the file, so theirs stays the whole design.
            let text = if cut {
                clip.to_string()
            } else {
                clip_text(&clip)
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            if cut {
                tab.delete_selected(&srv);
            }
        }
    }

    /// Paste the system clipboard: marker layers, HTML, an image file path, or plain text as a text layer.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let srv = self.server.clone();
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        let Some(tab) = self.tab_mut() else { return };
        match serde_json::from_str::<Value>(&text)
            .ok()
            .filter(|v| v["markerClip"] == 1)
            .or_else(|| clip_from_text(&srv, &text))
        {
            Some(c) => tab.paste(&srv, &c),
            None if text.trim_start().starts_with('<') && tab.paste_html(&srv, &text) => {}
            None if let Some(bytes) = image_file(&text) => {
                let at = tab
                    .screen_cam
                    .zip(tab.canvas_rect)
                    .map_or(Pos2::ZERO, |(c, r)| c.world(r.center()));
                tab.add_image(&srv, &bytes, at);
            }
            None if !text.trim().is_empty() => {
                let color = if tab.selection.is_some() {
                    "#000000"
                } else {
                    "#FFFFFF"
                };
                let node = json!({ "id": "t", "label": "Text", "component": "Text", "textValue": text.trim(), "styles": { "fontSize": 24, "color": color } });
                tab.paste(&srv, &json!({ "roots": ["t"], "nodes": { "t": node }, "nodeRelationships": {}, "rects": {} }));
            }
            None => {}
        }
        cx.notify();
    }

    /// Run `f` on the open tab and redraw: the body of most actions.
    fn with_tab(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Tab, &server::App)) {
        let srv = self.server.clone();
        if let Some(tab) = self.tab_mut() {
            f(tab, &srv);
            cx.notify();
        }
    }

    fn toggle_look(&mut self, t: Toggle, cx: &mut Context<Self>) {
        self.with_tab(cx, |tab, srv| tab.toggle_look(srv, t));
    }

    fn align(&mut self, how: Align, cx: &mut Context<Self>) {
        self.with_tab(cx, |tab, srv| tab.align(srv, how));
    }

    fn nudge(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        self.with_tab(cx, |tab, srv| {
            let (k, d) = if dx != 0.0 { ("left", dx) } else { ("top", dy) };
            let edits = tab.alignable().into_iter().map(|id| {
                let st = crate::canvas::styles(&tab.doc, &id);
                let v = st.get(k).and_then(crate::canvas::num).unwrap_or(0.0) + d;
                json!({ "type": "add", "path": format!("/nodes/{id}/styles/{k}"), "value": v })
            });
            let edits = edits.collect();
            tab.commit(srv, edits);
        });
    }

    /// The canvas with its key handling, drops and right-click menu.
    fn canvas_area(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let editing = self.tab().is_some_and(|t| t.editing.is_some());
        let writing = matches!(self.comment, Some(comments::Popover::New { .. }));
        let entity = cx.entity();
        let focus = self.canvas_focus.clone();
        div()
            .id("canvas")
            .relative()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .track_focus(&self.canvas_focus)
            // Canvas shortcuts (V, H, T …) stay off while text is being typed: in place or in a comment.
            .when(!editing && !writing, |d| d.key_context(CANVAS))
            .on_key_down(cx.listener(|ws, e: &gpui_kit::KeyDownEvent, _, cx| {
                if ws.edit_key(e, cx) {
                    cx.stop_propagation();
                } else if e.keystroke.key == "escape" && ws.comment.is_some() {
                    ws.comment = None;
                    cx.notify();
                } else if e.keystroke.key == "space" && !ws.canvas.space {
                    ws.canvas.space = true;
                    cx.notify();
                }
            }))
            .on_key_up(cx.listener(|ws, e: &gpui_kit::KeyUpEvent, _, cx| {
                if e.keystroke.key == "space" {
                    ws.canvas.space = false;
                    cx.notify();
                }
            }))
            .on_modifiers_changed(
                cx.listener(|ws, e: &gpui_kit::ModifiersChangedEvent, _, cx| {
                    ws.canvas.modifiers = e.modifiers;
                    cx.notify();
                }),
            )
            .on_action(cx.listener(|ws, _: &Undo, _, cx| ws.with_tab(cx, |t, s| t.undo(s))))
            .on_action(cx.listener(|ws, _: &Redo, _, cx| ws.with_tab(cx, |t, s| t.redo(s))))
            .on_action(cx.listener(|ws, _: &Copy, _, cx| ws.copy_selection(false, cx)))
            .on_action(cx.listener(|ws, _: &Cut, _, cx| ws.copy_selection(true, cx)))
            .on_action(cx.listener(|ws, _: &Paste, _, cx| ws.paste(cx)))
            .on_action(cx.listener(|ws, _: &PasteReplace, _, cx| {
                ws.with_tab(cx, |t, s| {
                    if let Some(c) = clipboard() {
                        t.paste_replace(s, &c)
                    }
                })
            }))
            .on_action(
                cx.listener(|ws, _: &Duplicate, _, cx| ws.with_tab(cx, |t, s| t.duplicate(s))),
            )
            .on_action(
                cx.listener(|ws, _: &Delete, _, cx| ws.with_tab(cx, |t, s| t.delete_selected(s))),
            )
            .on_action(
                cx.listener(|ws, _: &SelectAll, _, cx| ws.with_tab(cx, |t, _| t.select_all())),
            )
            .on_action(cx.listener(|ws, _: &Bold, _, cx| ws.toggle_look(Toggle::Bold, cx)))
            .on_action(cx.listener(|ws, _: &Italic, _, cx| ws.toggle_look(Toggle::Italic, cx)))
            .on_action(
                cx.listener(|ws, _: &Underline, _, cx| ws.toggle_look(Toggle::Underline, cx)),
            )
            .on_action(cx.listener(|ws, _: &AlignLeft, _, cx| ws.align(Align::Left, cx)))
            .on_action(cx.listener(|ws, _: &AlignCenterX, _, cx| ws.align(Align::CenterX, cx)))
            .on_action(cx.listener(|ws, _: &AlignRight, _, cx| ws.align(Align::Right, cx)))
            .on_action(cx.listener(|ws, _: &AlignTop, _, cx| ws.align(Align::Top, cx)))
            .on_action(cx.listener(|ws, _: &AlignCenterY, _, cx| ws.align(Align::CenterY, cx)))
            .on_action(cx.listener(|ws, _: &AlignBottom, _, cx| ws.align(Align::Bottom, cx)))
            .on_action(cx.listener(|ws, _: &SpaceX, _, cx| ws.align(Align::SpaceX, cx)))
            .on_action(cx.listener(|ws, _: &SpaceY, _, cx| ws.align(Align::SpaceY, cx)))
            .on_action(cx.listener(|ws, _: &Group, _, cx| ws.with_tab(cx, |t, s| t.wrap(s, false))))
            .on_action(
                cx.listener(|ws, _: &FrameSelection, _, cx| {
                    ws.with_tab(cx, |t, s| t.wrap(s, true))
                }),
            )
            .on_action(cx.listener(|ws, _: &Ungroup, _, cx| ws.with_tab(cx, |t, s| t.ungroup(s))))
            .on_action(cx.listener(|ws, _: &CreateComponent, _, cx| {
                ws.with_tab(cx, |t, s| t.create_component(s))
            }))
            .on_action(cx.listener(|ws, _: &DetachInstance, _, cx| {
                ws.with_tab(cx, |t, s| t.detach_instance(s))
            }))
            .on_action(
                cx.listener(|ws, _: &BringToFront, _, cx| {
                    ws.with_tab(cx, |t, s| t.restack(s, true))
                }),
            )
            .on_action(
                cx.listener(|ws, _: &SendToBack, _, cx| {
                    ws.with_tab(cx, |t, s| t.restack(s, false))
                }),
            )
            .on_action(
                cx.listener(|ws, _: &AddFlex, _, cx| ws.with_tab(cx, |t, s| t.set_flex(s, true))),
            )
            .on_action(
                cx.listener(|ws, _: &RemoveFlex, _, cx| {
                    ws.with_tab(cx, |t, s| t.set_flex(s, false))
                }),
            )
            .on_action(cx.listener(|ws, _: &SelectTool, _, cx| {
                ws.with_tab(cx, |t, _| t.tool = Tool::Select)
            }))
            .on_action(
                cx.listener(|ws, _: &HandTool, _, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Hand)),
            )
            .on_action(
                cx.listener(|ws, _: &FrameTool, _, cx| {
                    ws.with_tab(cx, |t, _| t.tool = Tool::Frame)
                }),
            )
            .on_action(
                cx.listener(|ws, _: &RectTool, _, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Rect)),
            )
            .on_action(
                cx.listener(|ws, _: &TextTool, _, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Text)),
            )
            .on_action(
                cx.listener(|ws, _: &PenTool, _, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Pen)),
            )
            .on_action(cx.listener(|ws, _: &CommentTool, _, cx| {
                ws.with_tab(cx, |t, _| t.tool = Tool::Comment)
            }))
            .on_action(cx.listener(|ws, _: &Escape, _, cx| {
                ws.comment = None;
                if ws.tab().is_some_and(|t| t.path_edit.is_some()) {
                    return ws.with_tab(cx, |t, _| t.path_edit = None);
                }
                if ws.tab().is_some_and(|t| !t.pen.is_empty()) {
                    return ws.with_tab(cx, |t, s| t.finish_pen(s, false));
                }
                ws.with_tab(cx, |tab, _| {
                    tab.tool = Tool::Select;
                    let up = if tab.also.is_empty() {
                        tab.selection
                            .as_ref()
                            .and_then(|s| crate::canvas::parent_of(&tab.doc, s))
                            .filter(|p| *p != tab.page)
                    } else {
                        None
                    };
                    tab.select(up);
                })
            }))
            .on_action(cx.listener(|ws, _: &Enter, _, cx| {
                if ws.tab().is_some_and(|t| !t.pen.is_empty()) {
                    return ws.with_tab(cx, |t, s| t.finish_pen(s, false));
                }
                ws.with_tab(cx, |tab, _| {
                    if let Some(s) = tab.selection.clone() {
                        if tab.is_text(&s) {
                            start_editing(tab, &s);
                        } else if let Some(c) = doc::children(&tab.doc, &s).first() {
                            tab.select(Some(c.clone()));
                        }
                    }
                });
            }))
            .on_action(cx.listener(|ws, _: &NudgeLeft, _, cx| ws.nudge(-1.0, 0.0, cx)))
            .on_action(cx.listener(|ws, _: &NudgeRight, _, cx| ws.nudge(1.0, 0.0, cx)))
            .on_action(cx.listener(|ws, _: &NudgeUp, _, cx| ws.nudge(0.0, -1.0, cx)))
            .on_action(cx.listener(|ws, _: &NudgeDown, _, cx| ws.nudge(0.0, 1.0, cx)))
            .on_action(cx.listener(|ws, _: &NudgeLeftBig, _, cx| ws.nudge(-10.0, 0.0, cx)))
            .on_action(cx.listener(|ws, _: &NudgeRightBig, _, cx| ws.nudge(10.0, 0.0, cx)))
            .on_action(cx.listener(|ws, _: &NudgeUpBig, _, cx| ws.nudge(0.0, -10.0, cx)))
            .on_action(cx.listener(|ws, _: &NudgeDownBig, _, cx| ws.nudge(0.0, 10.0, cx)))
            // Image files dropped on the window become image layers where they land.
            .on_drop(cx.listener(|ws, paths: &ExternalPaths, window, cx| {
                let Some(tab) = ws.tab() else { return };
                let at = tab.last_world.or(tab
                    .screen_cam
                    .zip(tab.canvas_rect)
                    .map(|(c, r)| c.world(r.center())));
                ws.add_files(paths.paths(), at.unwrap_or(Pos2::ZERO), window, cx);
            }))
            // A component dragged in from the Components tab: an instance where it's released.
            .on_drop(cx.listener(|ws, a: &left::AssetDrag, _, cx| {
                let srv = ws.server.clone();
                let at = ws
                    .canvas
                    .pointer
                    .and_then(|p| ws.tab()?.screen_cam.map(|c| c.world(p)));
                if let (Some(tab), Some(w)) = (ws.tab_mut(), at) {
                    tab.place_instance(&srv, &a.0, w);
                    cx.notify();
                }
            }))
            .child(self.canvas_element(window, cx))
            .children(self.comment_overlay(window, cx))
            .context_menu(move |menu, window, cx| canvas_menu(menu, &entity, &focus, window, cx))
    }

    fn title_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let active = self.active;
        let mut bar = h_flex().gap_1().items_center().text_size(px(12.)).child(
            Button::new("menu")
                .ghost()
                .xsmall()
                .mr(px(4.))
                .icon(IconName::Menu)
                .dropdown_menu(move |menu, window, _| {
                    menu.item(PopupMenuItem::new("New file").on_click(window.listener_for(
                        &entity,
                        |ws, _, _, cx| {
                            ws.new_file();
                            cx.notify()
                        },
                    )))
                    .item(
                        PopupMenuItem::new("Dashboard").on_click(window.listener_for(
                            &entity,
                            |ws, _, _, cx| {
                                ws.show_dashboard();
                                cx.notify()
                            },
                        )),
                    )
                    .item(
                        PopupMenuItem::new("Copy MCP URL").on_click(move |_, window, cx| {
                            let Some(url) = connect::url() else {
                                return window.push_notification(connect::NO_SERVER, cx);
                            };
                            cx.write_to_clipboard(ClipboardItem::new_string(url));
                            window.push_notification("MCP URL copied", cx);
                        }),
                    )
                    .separator()
                    .item(PopupMenuItem::new("Quit").on_click(|_, _, cx| cx.quit()))
                }),
        );
        bar = bar
            .child(
                file_tab(
                    "dashboard",
                    "icons/layout-dashboard.svg",
                    "Dashboard",
                    active.is_none(),
                    cx,
                )
                .on_click(cx.listener(|ws, _, _, cx| {
                    ws.show_dashboard();
                    cx.notify();
                })),
            )
            .child(div().w_px().h(px(16.)).mx(px(2.)).bg(cx.theme().border));
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .map(|t| (t.file.clone(), t.name()))
            .collect();
        for (i, (file, name)) in tabs.into_iter().enumerate() {
            let group = SharedString::from(format!("tab-{file}"));
            // Renaming happens in the tab in front, or on the dashboard's card.
            let label = if active == Some(i) {
                let renaming = self.renaming_file.as_ref() == Some(&file);
                let name = self.file_name(&file, name, window, cx);
                div().when(renaming, |d| d.w(px(160.))).child(name)
            } else {
                div().truncate().child(name)
            };
            let (ws, menu_file) = (cx.entity(), file.clone());
            bar = bar.child(
                file_tab(
                    group.clone(),
                    "icons/mk-file-tab.svg",
                    label,
                    active == Some(i),
                    cx,
                )
                .group(group.clone())
                .pr_0()
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.active = Some(i);
                    cx.notify();
                }))
                // A 28 px close slot in every tab with the × on hover or when active.
                .child(
                    div()
                        .id(SharedString::from(format!("close-{file}")))
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .hover(|s| s.bg(gpui_kit::white().opacity(0.05)))
                        .when(active != Some(i), |d| {
                            d.opacity(0.).group_hover(group, |s| s.opacity(1.))
                        })
                        .child(
                            gpui_kit::component::Icon::empty()
                                .path("icons/x.svg")
                                .size(px(8.)),
                        )
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            cx.stop_propagation();
                            ws.close(i);
                            cx.notify();
                        })),
                )
                .context_menu(move |menu, window, _| {
                    dashboard::tab_menu(menu, &ws, &menu_file, window)
                }),
            );
        }
        bar.child(
            div()
                .id("new-file")
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.5))
                .cursor_pointer()
                .text_color(gpui_kit::white().opacity(0.575))
                .hover(|s| s.bg(cx.theme().secondary_hover))
                .child(
                    gpui_kit::component::Icon::empty()
                        .path("icons/plus.svg")
                        .size(px(11.)),
                )
                .on_click(cx.listener(|ws, _, _, cx| {
                    ws.new_file();
                    cx.notify();
                })),
        )
    }
}

/// A file tab in the title bar, 28 px, 8 px padding, a 16 px icon, 12 px medium label.
fn file_tab(
    id: impl Into<gpui_kit::ElementId>,
    icon: &'static str,
    label: impl IntoElement,
    active: bool,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let t = cx.theme();
    h_flex()
        .id(id)
        .h(px(28.))
        .px_2()
        .gap(px(6.))
        .rounded(px(7.5))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .cursor_pointer()
        .text_color(if active {
            t.foreground
        } else {
            gpui_kit::white().opacity(0.575)
        })
        .when(active, |d| d.bg(t.secondary))
        .when(!active, |d| d.hover(|s| s.bg(t.secondary_hover)))
        .child(gpui_kit::component::Icon::empty().path(icon).size(px(16.)))
        .child(div().max_w(px(180.)).truncate().child(label))
}

fn copy_as(
    entity: &Entity<Workspace>,
    window: &Window,
    label: &'static str,
    kind: u8,
) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(window.listener_for(entity, move |ws, _, _, cx| {
        let Some(tab) = ws.tab() else { return };
        let text = match kind {
            0 => Some(
                tab.top_selected()
                    .iter()
                    .map(|id| doc::to_html(&tab.doc, id))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            1 => {
                let st = crate::canvas::styles(&tab.doc, tab.selection.as_deref().unwrap_or(""));
                Some(
                    doc::css(&st)
                        .split_terminator(';')
                        .map(|l| format!("{};", l.replacen(':', ": ", 1)))
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }
            2 => Some(
                tab.top_selected()
                    .iter()
                    .map(|id| {
                        let code = crate::code::react(&tab.doc, id, true);
                        match code.needs.as_str() {
                            "" => code.module,
                            needs => format!("/*\n{}*/\n\n{}", needs, code.module),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => tab
                .clip()
                .and_then(|c| serde_json::to_string_pretty(&c).ok()),
        };
        if let Some(t) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }))
}

/// The canvas right-click menu.
fn canvas_menu(
    menu: PopupMenu,
    entity: &Entity<Workspace>,
    focus: &FocusHandle,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (has, any_frame, ungroupable, instance, at) = {
        let Some(tab) = entity.read(cx).tab() else {
            return menu;
        };
        (
            !tab.selected().is_empty(),
            tab.selected().iter().any(|s| !tab.is_text(s)),
            tab.selection
                .as_ref()
                .is_some_and(|s| !tab.is_text(s) && !doc::children(&tab.doc, s).is_empty()),
            tab.selection
                .as_ref()
                .is_some_and(|s| tab.instance_root(s).is_some()),
            tab.menu_at,
        )
    };
    let clip = clipboard();
    let paste_here = PopupMenuItem::new("Paste here")
        .disabled(clip.is_none() || at.is_none())
        .on_click(window.listener_for(entity, move |ws, _, _, cx| {
            ws.with_tab(cx, |t, s| {
                if let (Some(c), Some(at)) = (clipboard(), at) {
                    t.paste_at(s, &c, at)
                }
            })
        }));
    let reset = PopupMenuItem::new("Reset overrides").on_click(
        window.listener_for(entity, |ws, _, _, cx| {
            ws.with_tab(cx, |t, s| t.reset_overrides(s))
        }),
    );
    let e = entity.clone();
    menu.action_context(focus.clone())
        .min_w(240.)
        .menu_with_disabled("Copy", Box::new(Copy), !has)
        .submenu("Copy as", window, cx, move |m, window, _| {
            m.item(copy_as(&e, window, "HTML", 0))
                .item(copy_as(&e, window, "CSS", 1))
                .item(copy_as(&e, window, "React + Tailwind", 2))
                .item(copy_as(&e, window, "JSON", 3))
        })
        .item(paste_here)
        .menu_with_disabled(
            "Paste to replace",
            Box::new(PasteReplace),
            clip.is_none() || !has,
        )
        .separator()
        .menu_with_disabled("Bring to Front", Box::new(BringToFront), !has)
        .menu_with_disabled("Send to Back", Box::new(SendToBack), !has)
        .separator()
        .menu_with_disabled("Group selection", Box::new(Group), !has)
        .menu_with_disabled("Frame selection", Box::new(FrameSelection), !has)
        .menu_with_disabled(
            "Create component",
            Box::new(CreateComponent),
            !has || instance,
        )
        .when(instance, |m| {
            m.item(reset)
                .menu("Detach instance", Box::new(DetachInstance))
        })
        .menu_with_disabled("Ungroup", Box::new(Ungroup), !ungroupable)
        .menu_with_disabled("Add flex layout", Box::new(AddFlex), !any_frame)
        .menu_with_disabled("Remove flex layout", Box::new(RemoveFlex), !any_frame)
        .separator()
        .menu_with_disabled("Delete", Box::new(Delete), !has)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let srv = self.server.clone();
        if let Some(tab) = self.tab_mut() {
            tab.poll(&srv);
            tab.poll_agent(&srv);
        }
        self.check_comment();
        if let Some(tab) = self.tab() {
            self.server.set_selection(&tab.file, tab.selected());
            let mut active = server::ACTIVE.lock().unwrap();
            if *active != tab.file {
                *active = tab.file.clone();
            }
            drop(active);
            // Opening or switching to a file, or picking the Comment tool, looks for viewers' comments.
            let now = (tab.file.clone(), tab.tool == Tool::Comment);
            if self.comments_checked != now {
                let opened = self.comments_checked.0 != now.0;
                self.comments_checked = now.clone();
                if opened || now.1 {
                    props::collect_comments(self.server.clone(), now.0, now.1, window, cx);
                }
            }
        }
        self.watch_saves(window, cx);
        // Another file came to the front, so the name being typed goes away.
        if let Some(tab) = self.tab()
            && self.renaming_file.as_ref().is_some_and(|f| *f != tab.file)
        {
            self.finish_rename(window, cx);
        }
        let body = if self.active.is_none() {
            self.dashboard(window, cx).into_any_element()
        } else {
            let rail = left::tool_rail(self, cx);
            let canvas = self.canvas_area(window, cx);
            let right = props::right_panel(self, window, cx);
            let center = h_flex().size_full().child(rail).child(canvas);
            let mut group = h_resizable("workspace");
            if self.show_left {
                let side = left::left_panel(self, window, cx);
                group = group.child(
                    resizable_panel()
                        .size(px(230.))
                        .size_range(px(200.)..px(480.))
                        .child(side),
                );
            }
            group
                .child(resizable_panel().child(center))
                .child(
                    resizable_panel()
                        .size(px(280.))
                        .size_range(px(220.)..px(440.))
                        .child(right),
                )
                .into_any_element()
        };
        // With a file open the canvas takes the keys, so its shortcuts work without clicking it first.
        // A closed comment composer still holds the focus for a frame.
        let writing = matches!(self.comment, Some(comments::Popover::New { .. }));
        let closed = std::mem::replace(&mut self.was_writing, writing) && !writing;
        if closed || window.focused(cx).is_none() || self.root_focus.is_focused(window) {
            window.focus(self.home_focus(), cx);
        }
        v_flex()
            .size_full()
            .track_focus(&self.root_focus)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // Everything is 12px; components keep their own sizes (relative to the 16px rem).
            .text_size(px(12.))
            // Ctrl +/-/0 and Ctrl+scroll: the canvas when the pointer is over it, the whole app anywhere else.
            .on_action(
                cx.listener(|ws, _: &CtrlZoomIn, window, cx| ws.ctrl_zoom(Some(1.25), window, cx)),
            )
            .on_action(
                cx.listener(|ws, _: &CtrlZoomOut, window, cx| ws.ctrl_zoom(Some(0.8), window, cx)),
            )
            .on_action(
                cx.listener(|ws, _: &CtrlZoomReset, window, cx| ws.ctrl_zoom(None, window, cx)),
            )
            .on_scroll(cx.listener(|ws, e: &gpui_kit::ScrollEvent, window, _| {
                if cmd(&e.modifiers) && ws.canvas.pointer.is_none() {
                    let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
                    if dy != 0.0 {
                        ws.app_zoom((dy * 0.01).exp(), window);
                    }
                }
            }))
            .on_action(cx.listener(|ws, _: &ZoomIn, _, cx| {
                ws.canvas.auto_fit = None;
                ws.with_tab(cx, |t, _| t.zoom_by(1.25))
            }))
            .on_action(cx.listener(|ws, _: &ZoomOut, _, cx| {
                ws.canvas.auto_fit = None;
                ws.with_tab(cx, |t, _| t.zoom_by(0.8))
            }))
            .on_action(cx.listener(|ws, _: &ZoomToFit, _, cx| ws.with_tab(cx, |t, _| t.cam = None)))
            .on_action(cx.listener(|ws, _: &ZoomTo100, _, cx| {
                ws.canvas.auto_fit = None;
                ws.with_tab(cx, |t, _| t.zoom_by(1.0 / t.cam.map_or(1.0, |c| c.zoom)))
            }))
            .on_action(cx.listener(|ws, _: &NewFile, _, cx| {
                ws.new_file();
                cx.notify();
            }))
            .on_action(cx.listener(|ws, _: &Save, window, cx| {
                if let Some(file) = ws.tab().map(|t| t.file.clone()) {
                    ws.save_file(&file, window, cx);
                }
            }))
            .child(
                TitleBar::new()
                    .h(px(40.))
                    .pl(px(10.))
                    .child(self.title_bar(window, cx)),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// Bytes of a PNG/JPG named by pasted text: a path, or a file:// URI.
fn image_file(text: &str) -> Option<Vec<u8>> {
    let t = text.trim();
    let path = t.strip_prefix("file://").unwrap_or(t);
    let ext = std::path::Path::new(path)
        .extension()?
        .to_str()?
        .to_ascii_lowercase();
    if t.lines().count() != 1 || !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        return None;
    }
    std::fs::read(path.replace("%20", " ")).ok()
}

pub use crate::editor::page_color;

pub fn hsla(c: crate::geom::Color32) -> Hsla {
    paint::color(c)
}

/// Inter in the canvas weights, so UI text, markdown bold and canvas text all use the same font.
fn load_fonts(cx: &mut App) {
    let fonts: Vec<std::borrow::Cow<'static, [u8]>> = vec![
        include_bytes!("../../assets/fonts/Inter-Regular.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/Inter-Medium.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/Inter-SemiBold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/Inter-Bold.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/Inter-Black.ttf")
            .as_slice()
            .into(),
        include_bytes!("../../assets/fonts/GeistMono-Medium.ttf")
            .as_slice()
            .into(),
    ];
    let _ = cx.text_system().add_fonts(fonts);
}

/// marker's theme (assets/theme.json, GPUI Kit's theme format): #2A2A2A panels, 12px Inter, 6px radius,
/// filled grey controls. Every component takes its colors from here.
fn marker_theme(cx: &mut App) {
    let set: gpui_kit::component::ThemeSet =
        serde_json::from_str(include_str!("../../assets/theme.json")).expect("valid theme");
    let config = std::rc::Rc::new(set.themes.into_iter().next().expect("one theme"));
    Theme::global_mut(cx).apply_config(&config);
}

/// marker's icons: our own set, agent logos (`logo-*`, from svgl.app) and Phosphor Light for the rest.
/// Files are named after the Lucide icon they stand in for, so GPUI Kit's built-in chevrons, checks and close
/// buttons use them too; marker-only ones are named `mk-*` / `logo-*` and used by path.
pub(crate) const ICONS: &[(&str, &[u8])] = &[
    (
        "icons/a-large-small.svg",
        include_bytes!("../../assets/icons/a-large-small.svg"),
    ),
    (
        "icons/angle.svg",
        include_bytes!("../../assets/icons/angle.svg"),
    ),
    (
        "icons/arrow-down.svg",
        include_bytes!("../../assets/icons/arrow-down.svg"),
    ),
    (
        "icons/arrow-right.svg",
        include_bytes!("../../assets/icons/arrow-right.svg"),
    ),
    (
        "icons/arrow-up.svg",
        include_bytes!("../../assets/icons/arrow-up.svg"),
    ),
    (
        "icons/asterisk.svg",
        include_bytes!("../../assets/icons/asterisk.svg"),
    ),
    (
        "icons/book-open.svg",
        include_bytes!("../../assets/icons/book-open.svg"),
    ),
    (
        "icons/case-sensitive.svg",
        include_bytes!("../../assets/icons/case-sensitive.svg"),
    ),
    (
        "icons/check.svg",
        include_bytes!("../../assets/icons/check.svg"),
    ),
    (
        "icons/chevron-down.svg",
        include_bytes!("../../assets/icons/chevron-down.svg"),
    ),
    (
        "icons/chevron-left.svg",
        include_bytes!("../../assets/icons/chevron-left.svg"),
    ),
    (
        "icons/chevron-right.svg",
        include_bytes!("../../assets/icons/chevron-right.svg"),
    ),
    (
        "icons/chevron-up.svg",
        include_bytes!("../../assets/icons/chevron-up.svg"),
    ),
    (
        "icons/chevrons-up-down.svg",
        include_bytes!("../../assets/icons/chevrons-up-down.svg"),
    ),
    (
        "icons/circle-alert.svg",
        include_bytes!("../../assets/icons/circle-alert.svg"),
    ),
    (
        "icons/circle-check.svg",
        include_bytes!("../../assets/icons/circle-check.svg"),
    ),
    (
        "icons/circle-x.svg",
        include_bytes!("../../assets/icons/circle-x.svg"),
    ),
    (
        "icons/close.svg",
        include_bytes!("../../assets/icons/close.svg"),
    ),
    (
        "icons/columns-3.svg",
        include_bytes!("../../assets/icons/columns-3.svg"),
    ),
    (
        "icons/component.svg",
        include_bytes!("../../assets/icons/component.svg"),
    ),
    (
        "icons/copy.svg",
        include_bytes!("../../assets/icons/copy.svg"),
    ),
    (
        "icons/diamond.svg",
        include_bytes!("../../assets/icons/diamond.svg"),
    ),
    (
        "icons/droplet.svg",
        include_bytes!("../../assets/icons/droplet.svg"),
    ),
    (
        "icons/ellipsis.svg",
        include_bytes!("../../assets/icons/ellipsis.svg"),
    ),
    (
        "icons/logo-claude.svg",
        include_bytes!("../../assets/icons/logo-claude.svg"),
    ),
    (
        "icons/logo-openai.svg",
        include_bytes!("../../assets/icons/logo-openai.svg"),
    ),
    (
        "icons/logo-cursor.svg",
        include_bytes!("../../assets/icons/logo-cursor.svg"),
    ),
    (
        "icons/logo-opencode.svg",
        include_bytes!("../../assets/icons/logo-opencode.svg"),
    ),
    (
        "icons/logo-vscode.svg",
        include_bytes!("../../assets/icons/logo-vscode.svg"),
    ),
    (
        "icons/logo-copilot.svg",
        include_bytes!("../../assets/icons/logo-copilot.svg"),
    ),
    (
        "icons/logo-antigravity.svg",
        include_bytes!("../../assets/icons/logo-antigravity.svg"),
    ),
    (
        "icons/expand.svg",
        include_bytes!("../../assets/icons/expand.svg"),
    ),
    (
        "icons/external-link.svg",
        include_bytes!("../../assets/icons/external-link.svg"),
    ),
    (
        "icons/eye.svg",
        include_bytes!("../../assets/icons/eye.svg"),
    ),
    (
        "icons/eye-off.svg",
        include_bytes!("../../assets/icons/eye-off.svg"),
    ),
    (
        "icons/file.svg",
        include_bytes!("../../assets/icons/file.svg"),
    ),
    (
        "icons/hand.svg",
        include_bytes!("../../assets/icons/hand.svg"),
    ),
    (
        "icons/hash.svg",
        include_bytes!("../../assets/icons/hash.svg"),
    ),
    (
        "icons/image.svg",
        include_bytes!("../../assets/icons/image.svg"),
    ),
    (
        "icons/image-plus.svg",
        include_bytes!("../../assets/icons/image-plus.svg"),
    ),
    (
        "icons/inbox.svg",
        include_bytes!("../../assets/icons/inbox.svg"),
    ),
    (
        "icons/info.svg",
        include_bytes!("../../assets/icons/info.svg"),
    ),
    (
        "icons/layers.svg",
        include_bytes!("../../assets/icons/layers.svg"),
    ),
    (
        "icons/layout-dashboard.svg",
        include_bytes!("../../assets/icons/layout-dashboard.svg"),
    ),
    (
        "icons/loader.svg",
        include_bytes!("../../assets/icons/loader.svg"),
    ),
    (
        "icons/menu.svg",
        include_bytes!("../../assets/icons/menu.svg"),
    ),
    (
        "icons/message-circle-plus.svg",
        include_bytes!("../../assets/icons/message-circle-plus.svg"),
    ),
    (
        "icons/minus.svg",
        include_bytes!("../../assets/icons/minus.svg"),
    ),
    (
        "icons/mouse-pointer-2.svg",
        include_bytes!("../../assets/icons/mouse-pointer-2.svg"),
    ),
    (
        "icons/mouse-pointer-click.svg",
        include_bytes!("../../assets/icons/mouse-pointer-click.svg"),
    ),
    (
        "icons/palette.svg",
        include_bytes!("../../assets/icons/palette.svg"),
    ),
    (
        "icons/panel-left.svg",
        include_bytes!("../../assets/icons/panel-left.svg"),
    ),
    (
        "icons/mk-check.svg",
        include_bytes!("../../assets/icons/mk-check.svg"),
    ),
    (
        "icons/mk-checker.svg",
        include_bytes!("../../assets/icons/mk-checker.svg"),
    ),
    (
        "icons/mk-chevron-down.svg",
        include_bytes!("../../assets/icons/mk-chevron-down.svg"),
    ),
    (
        "icons/mk-align-bottom.svg",
        include_bytes!("../../assets/icons/mk-align-bottom.svg"),
    ),
    (
        "icons/mk-align-center-x.svg",
        include_bytes!("../../assets/icons/mk-align-center-x.svg"),
    ),
    (
        "icons/mk-align-center-y.svg",
        include_bytes!("../../assets/icons/mk-align-center-y.svg"),
    ),
    (
        "icons/mk-align-left.svg",
        include_bytes!("../../assets/icons/mk-align-left.svg"),
    ),
    (
        "icons/mk-align-right.svg",
        include_bytes!("../../assets/icons/mk-align-right.svg"),
    ),
    (
        "icons/mk-align-top.svg",
        include_bytes!("../../assets/icons/mk-align-top.svg"),
    ),
    (
        "icons/mk-space-x.svg",
        include_bytes!("../../assets/icons/mk-space-x.svg"),
    ),
    (
        "icons/mk-space-y.svg",
        include_bytes!("../../assets/icons/mk-space-y.svg"),
    ),
    (
        "icons/mk-caret-down.svg",
        include_bytes!("../../assets/icons/mk-caret-down.svg"),
    ),
    (
        "icons/mk-caret-right.svg",
        include_bytes!("../../assets/icons/mk-caret-right.svg"),
    ),
    (
        "icons/mk-layer-artboard.svg",
        include_bytes!("../../assets/icons/mk-layer-artboard.svg"),
    ),
    (
        "icons/mk-layer-box.svg",
        include_bytes!("../../assets/icons/mk-layer-box.svg"),
    ),
    (
        "icons/mk-layer-column.svg",
        include_bytes!("../../assets/icons/mk-layer-column.svg"),
    ),
    (
        "icons/mk-italic.svg",
        include_bytes!("../../assets/icons/mk-italic.svg"),
    ),
    (
        "icons/mk-underline.svg",
        include_bytes!("../../assets/icons/mk-underline.svg"),
    ),
    (
        "icons/mk-strike.svg",
        include_bytes!("../../assets/icons/mk-strike.svg"),
    ),
    (
        "icons/mk-layer-image.svg",
        include_bytes!("../../assets/icons/mk-layer-image.svg"),
    ),
    (
        "icons/mk-layer-grid.svg",
        include_bytes!("../../assets/icons/mk-layer-grid.svg"),
    ),
    (
        "icons/mk-layer-row.svg",
        include_bytes!("../../assets/icons/mk-layer-row.svg"),
    ),
    (
        "icons/mk-layer-text.svg",
        include_bytes!("../../assets/icons/mk-layer-text.svg"),
    ),
    (
        "icons/mk-file-tab.svg",
        include_bytes!("../../assets/icons/mk-file-tab.svg"),
    ),
    (
        "icons/marker-mark.svg",
        include_bytes!("../../assets/icons/marker-mark.svg"),
    ),
    (
        "icons/mk-lock.svg",
        include_bytes!("../../assets/icons/mk-lock.svg"),
    ),
    (
        "icons/mk-lock-open.svg",
        include_bytes!("../../assets/icons/mk-lock-open.svg"),
    ),
    (
        "icons/mk-rotate-90.svg",
        include_bytes!("../../assets/icons/mk-rotate-90.svg"),
    ),
    (
        "icons/mk-flip-h.svg",
        include_bytes!("../../assets/icons/mk-flip-h.svg"),
    ),
    (
        "icons/mk-flip-v.svg",
        include_bytes!("../../assets/icons/mk-flip-v.svg"),
    ),
    (
        "icons/mk-grid.svg",
        include_bytes!("../../assets/icons/mk-grid.svg"),
    ),
    (
        "icons/mk-list.svg",
        include_bytes!("../../assets/icons/mk-list.svg"),
    ),
    (
        "icons/mk-pad-x.svg",
        include_bytes!("../../assets/icons/mk-pad-x.svg"),
    ),
    (
        "icons/mk-pad-y.svg",
        include_bytes!("../../assets/icons/mk-pad-y.svg"),
    ),
    (
        "icons/paperclip.svg",
        include_bytes!("../../assets/icons/paperclip.svg"),
    ),
    (
        "icons/pen-tool.svg",
        include_bytes!("../../assets/icons/pen-tool.svg"),
    ),
    (
        "icons/plus.svg",
        include_bytes!("../../assets/icons/plus.svg"),
    ),
    (
        "icons/replace.svg",
        include_bytes!("../../assets/icons/replace.svg"),
    ),
    (
        "icons/rows-3.svg",
        include_bytes!("../../assets/icons/rows-3.svg"),
    ),
    (
        "icons/scan.svg",
        include_bytes!("../../assets/icons/scan.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../../assets/icons/search.svg"),
    ),
    (
        "icons/shrink.svg",
        include_bytes!("../../assets/icons/shrink.svg"),
    ),
    (
        "icons/sparkles.svg",
        include_bytes!("../../assets/icons/sparkles.svg"),
    ),
    (
        "icons/square.svg",
        include_bytes!("../../assets/icons/square.svg"),
    ),
    (
        "icons/swatch-book.svg",
        include_bytes!("../../assets/icons/swatch-book.svg"),
    ),
    (
        "icons/terminal.svg",
        include_bytes!("../../assets/icons/terminal.svg"),
    ),
    (
        "icons/text-align-center.svg",
        include_bytes!("../../assets/icons/text-align-center.svg"),
    ),
    (
        "icons/text-align-end.svg",
        include_bytes!("../../assets/icons/text-align-end.svg"),
    ),
    (
        "icons/text-align-start.svg",
        include_bytes!("../../assets/icons/text-align-start.svg"),
    ),
    (
        "icons/text-wrap.svg",
        include_bytes!("../../assets/icons/text-wrap.svg"),
    ),
    (
        "icons/triangle-alert.svg",
        include_bytes!("../../assets/icons/triangle-alert.svg"),
    ),
    (
        "icons/user.svg",
        include_bytes!("../../assets/icons/user.svg"),
    ),
    (
        "icons/window-close.svg",
        include_bytes!("../../assets/icons/window-close.svg"),
    ),
    (
        "icons/window-maximize.svg",
        include_bytes!("../../assets/icons/window-maximize.svg"),
    ),
    (
        "icons/window-minimize.svg",
        include_bytes!("../../assets/icons/window-minimize.svg"),
    ),
    (
        "icons/window-restore.svg",
        include_bytes!("../../assets/icons/window-restore.svg"),
    ),
    ("icons/x.svg", include_bytes!("../../assets/icons/x.svg")),
];

/// Icons: marker's set (above), otherwise GPUI Kit's Lucide at a matching 1.5 px stroke.
struct Icons;

impl gpui_kit::AssetSource for Icons {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some((_, svg)) = ICONS.iter().find(|(p, _)| *p == path) {
            return Ok(Some((*svg).into()));
        }
        let svg = gpui_kit::assets::AllAssets.load(path)?;
        Ok(svg.map(|bytes| match std::str::from_utf8(&bytes) {
            Ok(text) if text.contains("stroke-width=\"2\"") => text
                .replace("stroke-width=\"2\"", "stroke-width=\"1.5\"")
                .into_bytes()
                .into(),
            _ => bytes,
        }))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

/// The app zoom marker opens at and Ctrl+0 returns to: three Ctrl− steps from 100%.
const DEFAULT_ZOOM: f32 = 0.7513148;

pub fn setup(cx: &mut App) {
    // Start at MARKER_ZOOM (e.g. 1.25), else the zoom the app was last left at.
    #[cfg(target_os = "linux")]
    if let Some(z) = std::env::var("MARKER_ZOOM")
        .ok()
        .or_else(|| std::fs::read_to_string(server::data_dir().join("ui-zoom")).ok())
        .and_then(|z| z.trim().parse::<f32>().ok())
        .filter(|z| (0.25..=4.0).contains(z))
        .or(Some(DEFAULT_ZOOM))
    {
        gpui_linux::set_ui_zoom(z);
    }
    gpui_kit::init(cx);
    // Grayscale like Chrome's: subpixel AA's colour fringes read heavier.
    cx.set_text_rendering_mode(gpui_kit::TextRenderingMode::Grayscale);
    load_fonts(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    marker_theme(cx);
    cx.bind_keys(key_bindings());
}

pub fn run(server: server::App, rt: tokio::runtime::Handle) {
    launcher::install();
    gpui_kit::application().with_assets(Icons).run(move |cx| {
        setup(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(1480.), px(920.)), cx)),
            window_min_size: Some(size(px(960.), px(600.))),
            app_id: Some("marker".into()),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("marker");
            cx.new(|cx| Workspace::new(server, rt, window, cx))
        })
        .expect("failed to open window");
    });
}
