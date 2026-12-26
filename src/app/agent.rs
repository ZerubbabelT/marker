//! The Agent tab: your local Claude Code, Codex or OpenCode, working on this file over MCP. Laid out like Pen's
//! agent: a chat picker and New button, suggestions and tips when empty, markdown replies, collapsible thoughts
//! and tool rows with live status and screenshots, and a floating composer with attach, model picker and send.
use super::{Workspace, left::icon, paint};
use crate::agent::{self, Attachment, Model, Provider, Role};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable,
    button::{Button, ButtonRounded, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    kbd::Kbd,
    menu::{DropdownMenu, PopupMenuItem},
    popover::Popover,
    spinner::Spinner,
    text::TextView,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, ExternalPaths, Focusable, ImageSource,
    InteractiveElement, IntoElement, Keystroke, ParentElement, PathPromptOptions, RenderImage,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window,
    assets::IconName as Lucide, div, img, prelude::FluentBuilder, px,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Starters: the chip's label, and the prompt it sends.
const SUGGESTIONS: [(&str, &str); 5] = [
    (
        "Solar startup landing page",
        "Landing page for a solar energy startup",
    ),
    (
        "Matcha café onboarding",
        "Mobile onboarding for a matcha café app",
    ),
    (
        "Robotics factory dashboard",
        "Dashboard for a robotics factory floor",
    ),
    (
        "Photographer portfolio",
        "Editorial portfolio for a fashion photographer",
    ),
    (
        "Make the selection premium",
        "Make the selection feel more premium",
    ),
];

pub struct AgentPanel {
    pub(super) input: Entity<TextareaState>,
    scroll: ScrollHandle,
    /// Log length when last drawn, to follow new messages.
    seen: usize,
    /// Expanded thoughts and tool rows, by "file:chat:index".
    open: HashSet<String>,
    /// Screenshots tools returned, decoded once, by file, chat and index.
    shots: HashMap<(String, usize, usize), Arc<RenderImage>>,
    /// What each CLI offers, once it has answered: its models, or None if it isn't installed.
    clis: HashMap<Provider, Option<Vec<Model>>>,
    /// The model picker: whether it's open, whose models it lists, its search, and "Show more".
    picking: bool,
    listed: Provider,
    search: Entity<InputState>,
    show_older: bool,
}

/// Key context of the open model picker.
pub(super) const PICKER: &str = "ModelPicker";
/// Picks one of the models it lists, counted from 0.
#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = marker, no_json)]
pub(super) struct PickModel(pub usize);

/// The keys for its first nine models.
pub(super) const PICK_KEYS: [&str; 9] = [
    "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9",
];

impl AgentPanel {
    /// A file's chats are gone: forget what was shown for them.
    pub fn forget(&mut self, file: &str) {
        self.open.retain(|k| !k.starts_with(&format!("{file}:")));
        self.shots.retain(|k, _| k.0 != file);
    }

    #[cfg(test)]
    pub fn has_shot(&self, chat: usize, i: usize) -> bool {
        self.shots.keys().any(|k| (k.1, k.2) == (chat, i))
    }

    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .placeholder("Design anything…")
                .submit_on_enter(true)
        });
        cx.subscribe_in(&input, window, |ws, _, e: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = e {
                ws.send(window, cx);
            }
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models\u{2026}"));
        cx.subscribe_in(&search, window, |ws, _, e: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = e
                && !ws.agent.shown(cx).is_empty()
            {
                ws.pick_listed(0, cx);
                ws.agent.picking = false;
            }
            cx.notify(); // the list follows the search
        })
        .detach();
        // Tests put in their own; asking takes the CLIs about a second.
        if !cfg!(test) {
            for p in Provider::ALL {
                let models = cx.background_executor().spawn(async move { p.models() });
                cx.spawn(async move |this, cx| {
                    let models = models.await;
                    let _ = this.update(cx, |ws, cx| {
                        ws.agent.clis.insert(p, models);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        AgentPanel {
            input,
            scroll: ScrollHandle::new(),
            seen: 0,
            open: HashSet::new(),
            shots: HashMap::new(),
            clis: HashMap::new(),
            picking: false,
            listed: Provider::default(),
            search,
            show_older: false,
        }
    }

    fn models(&self, p: Provider) -> &[Model] {
        self.clis.get(&p).and_then(|m| m.as_deref()).unwrap_or(&[])
    }

    /// The model `chat` uses: the one picked, else its CLI's first. None until the CLI has answered.
    fn model(&self, chat: &agent::Chat) -> Option<&Model> {
        let models = self.models(chat.provider);
        models
            .iter()
            .find(|m| m.id == chat.model)
            .or(models.first())
    }

    /// The rows the picker lists: one CLI's models, or matches from all of them while searching.
    fn shown(&self, cx: &App) -> Vec<(Provider, Model)> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let all = Provider::ALL
            .into_iter()
            .flat_map(|p| self.models(p).iter().map(move |m| (p, m)));
        all.filter(|(p, m)| {
            if query.is_empty() {
                *p == self.listed && (self.show_older || !m.older)
            } else {
                format!("{} {}", p.name(), m.name)
                    .to_lowercase()
                    .contains(&query)
            }
        })
        .map(|(p, m)| (p, m.clone()))
        .collect()
    }
}

fn logo(p: Provider, cx: &App) -> Icon {
    match p {
        Provider::Claude => Icon::empty()
            .path("icons/logo-claude.svg")
            .text_color(gpui_kit::rgb(0xD97757)),
        Provider::Codex => Icon::empty()
            .path("icons/logo-openai.svg")
            .text_color(cx.theme().foreground),
        Provider::OpenCode => Icon::empty()
            .path("icons/logo-opencode.svg")
            .text_color(cx.theme().foreground),
    }
}

/// A reasoning level as people read it: "xhigh" is "Extra High".
fn effort_name(e: &str) -> String {
    match e {
        "" => "Default".into(),
        "xhigh" => "Extra High".into(),
        _ => e[..1].to_uppercase() + &e[1..],
    }
}

fn chat_title(c: &agent::Chat) -> String {
    if c.title.is_empty() {
        "New Agent".into()
    } else {
        c.title.clone()
    }
}

fn tool_words(name: &str) -> (String, String) {
    let (a, b) = match name {
        "write html" => ("Writing layout", "Wrote layout"),
        "update styles" => ("Updating styles", "Updated styles"),
        "set text content" => ("Editing text", "Edited text"),
        "get screenshot" => ("Taking a screenshot", "Took a screenshot"),
        "get selection" => ("Reading the selection", "Read the selection"),
        "get basic info" => ("Reading the file", "Read the file"),
        "get tree summary" | "get html" | "get jsx" | "get computed styles" => {
            ("Inspecting layers", "Inspected layers")
        }
        "find nodes" => ("Finding layers", "Found layers"),
        "create artboard" => ("Adding an artboard", "Added an artboard"),
        "create node" => ("Adding a layer", "Added a layer"),
        "delete nodes" => ("Deleting layers", "Deleted layers"),
        "duplicate nodes" => ("Duplicating layers", "Duplicated layers"),
        "move nodes" => ("Moving layers", "Moved layers"),
        "rename nodes" => ("Renaming layers", "Renamed layers"),
        "rename file" => ("Naming the file", "Named the file"),
        other => return (other.to_string(), other.to_string()),
    };
    (a.into(), b.into())
}

impl Workspace {
    /// Send the composer's text as the next turn of the open chat.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.agent.input.read(cx).value().to_string();
        let (srv, wake) = (self.server.clone(), self.wake.clone());
        // What the composer shows is what runs, picked or not.
        let model = self
            .tab()
            .and_then(|t| self.agent.model(t.chat()))
            .map(|m| m.id.clone());
        let Some(tab) = self.tab_mut() else { return };
        if text.trim().is_empty() || tab.agent_busy() {
            return;
        }
        tab.chat_mut().input = text;
        if let Some(id) = model {
            tab.chat_mut().model = id;
        }
        tab.ask_agent(&srv, &wake);
        self.side = super::Side::Agent;
        self.agent
            .input
            .update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    /// Use model `m` of `p` from the next message on. A session can't move between CLIs, so switching to the
    /// other one mid-chat starts a new chat.
    fn pick_model(&mut self, p: Provider, m: &Model, cx: &mut Context<Self>) {
        self.with_tab(cx, |t, _| {
            if t.chat().provider != p {
                t.new_chat();
            }
            let c = t.chat_mut();
            c.provider = p;
            c.model = m.id.clone();
            if !m.efforts.contains(&c.effort) {
                c.effort.clear();
            }
        })
    }

    /// Pick the `n`th model the open picker lists.
    fn pick_listed(&mut self, n: usize, cx: &mut Context<Self>) {
        if let Some((p, m)) = self.agent.shown(cx).into_iter().nth(n) {
            self.pick_model(p, &m, cx);
        }
    }

    fn attach_files(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else { return };
        for p in paths {
            let name = p
                .file_name()
                .map_or("file".into(), |n| n.to_string_lossy().to_string());
            match std::fs::read(p)
                .map_err(|e| e.to_string())
                .and_then(|b| Attachment::new(&name, &b))
            {
                Ok(a) => tab.chat_mut().attachments.push(a),
                Err(e) => tab.chat_mut().log.push((Role::Error, e)),
            }
        }
        cx.notify();
    }
}

fn header(ws: &mut Workspace, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let tab = ws.tab().unwrap();
    let titles: Vec<String> = tab.chats.iter().map(chat_title).collect();
    let (current, empty) = (tab.chat_i, tab.chat().log.is_empty());
    let entity = cx.entity();
    h_flex()
        .gap_2()
        .px_3()
        .pb_2()
        .child(
            div().flex_1().min_w_0().child(
                Button::new("chat-picker")
                    .outline()
                    .xsmall()
                    .w_full()
                    .label(titles[current].clone())
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, window, _| {
                        menu = menu.min_w(260.).label("Chats");
                        for i in (0..titles.len()).rev() {
                            menu = menu.item(
                                PopupMenuItem::new(titles[i].clone())
                                    .checked(i == current)
                                    .on_click(window.listener_for(&entity, move |ws, _, _, cx| {
                                        ws.with_tab(cx, |t, _| t.chat_i = i)
                                    })),
                            );
                        }
                        menu.separator().item(
                            PopupMenuItem::element(|_, cx: &mut App| {
                                div()
                                    .text_color(cx.theme().danger)
                                    .child("Clear Agent History")
                            })
                            .on_click(window.listener_for(
                                &entity,
                                |ws, _, _, cx| {
                                    let Some(t) = ws.tab_mut().filter(|t| !t.agent_busy()) else {
                                        return;
                                    };
                                    t.chats = vec![t.chat().fresh()];
                                    t.chat_i = 0;
                                    let file = t.file.clone();
                                    ws.agent.forget(&file);
                                    cx.notify();
                                },
                            )),
                        )
                    }),
            ),
        )
        .child(
            Button::new("new-chat")
                .outline()
                .xsmall()
                .icon(icon(Lucide::Plus))
                .label("New")
                .disabled(empty)
                .on_click(cx.listener(|ws, _, _, cx| ws.with_tab(cx, |t, _| t.new_chat()))),
        )
}

/// How to get a CLI that isn't installed.
fn not_installed(p: Provider, cx: &App) -> Div {
    let theme = cx.theme();
    let (install, login) = p.setup();
    let mono = |s: &'static str| div().font_family(theme.mono_font_family.clone()).child(s);
    v_flex()
        .gap_1()
        .child(
            div()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(format!("{} isn't installed", p.name())),
        )
        .child(mono(install))
        .child(mono(login))
        .child(
            div()
                .text_color(theme.muted_foreground)
                .child("Run these in a terminal, then restart marker."),
        )
}

fn empty_state(ws: &Workspace, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let mut col = v_flex().gap_2().px_3().pt_2().items_start();
    let provider = ws.tab().unwrap().chat().provider;
    if let Some(None) = ws.agent.clis.get(&provider) {
        col = col.child(
            not_installed(provider, cx)
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border),
        );
    }
    col = col.child(
        div()
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .pt_1()
            .child("Ask me to design anything"),
    );
    for (i, (label, s)) in SUGGESTIONS.iter().enumerate() {
        col = col.child(
            Button::new(SharedString::from(format!("suggest-{i}")))
                .outline()
                .xsmall()
                .rounded(ButtonRounded::Size(px(999.)))
                .label(*label)
                .on_click(cx.listener(move |ws, _, window, cx| {
                    ws.agent
                        .input
                        .update(cx, |st, cx| st.set_value(*s, window, cx));
                    ws.send(window, cx);
                })),
        );
    }
    col = col.child(div().h(px(10.)));
    let runs_on = format!("Runs on your {}", provider.name());
    for (ic, title, body) in [
        (
            Lucide::MousePointerClick,
            "Point at things",
            "Select a layer and say \u{201C}this\u{201D}. The agent sees what you have selected.",
        ),
        (
            Lucide::Paperclip,
            "Attach context files",
            "Drop a PNG, JPG or text file here, or attach with +.",
        ),
        (
            Lucide::Terminal,
            runs_on.as_str(),
            match provider {
                Provider::OpenCode => {
                    "Free models or your own OpenCode logins. It can only touch this file."
                }
                _ => "It uses your login, not an API key, and can only touch this file.",
            },
        ),
    ] {
        col = col.child(
            h_flex()
                .w_full()
                .items_start()
                .gap_2p5()
                .py_1()
                .child(div().pt(px(2.)).child(icon(ic).small().text_color(muted)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .child(title.to_string()),
                        )
                        .child(div().text_color(muted).child(body)),
                ),
        );
    }
    col
}

fn conversation(ws: &mut Workspace, cx: &mut Context<Workspace>) -> Div {
    let theme = cx.theme().clone();
    let tab = ws.tab_mut().unwrap();
    let ci = tab.chat_i;
    let file = tab.file.clone();
    let chat = &mut tab.chats[ci];
    // Decode new screenshots once; the chat keeps only what's left to show.
    let fresh: Vec<(usize, image::RgbaImage)> = chat
        .tools
        .iter_mut()
        .filter_map(|(i, t)| Some((*i, t.image.take()?)))
        .collect();
    for (i, im) in fresh {
        ws.agent
            .shots
            .insert((file.clone(), ci, i), Arc::new(paint::render_image(&im)));
    }
    let tab = ws.tab().unwrap();
    let chat = tab.chat();
    let mut col = v_flex().gap_3().px_3().py_2();
    let mut i = 0;
    while i < chat.log.len() {
        let (role, text) = (&chat.log[i].0, &chat.log[i].1);
        let key = format!("{file}:{ci}:{i}");
        let el: AnyElement = match role {
            Role::User => h_flex()
                .justify_end()
                .child(
                    div()
                        .max_w(px(260.))
                        .px_3()
                        .py_2()
                        .rounded_2xl()
                        .bg(theme.secondary)
                        .child(text.clone()),
                )
                .into_any_element(),
            Role::Agent => div()
                .child(
                    TextView::markdown(SharedString::from(format!("md-{key}")), text.clone())
                        .selectable(true),
                )
                .into_any_element(),
            Role::Tool => {
                let start = i;
                while i + 1 < chat.log.len() && chat.log[i + 1].0 == Role::Tool {
                    i += 1;
                }
                let mut words: Vec<String> = vec![];
                let (mut running, mut failed) = (false, false);
                for j in start..=i {
                    let info = chat.tools.get(&j);
                    let done = info.is_none_or(|t| t.done);
                    running |= !done;
                    failed |= info.is_some_and(|t| t.failed);
                    let (doing, did) = tool_words(&chat.log[j].1);
                    let w = if done { did } else { doing };
                    if !words.contains(&w) {
                        words.push(w);
                    }
                }
                let title = match words.len() {
                    1 => words.remove(0),
                    n => format!("{} +{}", words[n - 1], n - 1),
                };
                let key = format!("{file}:{ci}:{start}");
                let open = ws.agent.open.contains(&key);
                let status: AnyElement = if running {
                    Spinner::new()
                        .xsmall()
                        .color(theme.muted_foreground)
                        .into_any_element()
                } else if failed {
                    icon(Lucide::CircleX)
                        .xsmall()
                        .text_color(theme.danger)
                        .into_any_element()
                } else {
                    icon(Lucide::CircleCheck)
                        .xsmall()
                        .text_color(theme.success)
                        .into_any_element()
                };
                let k = key.clone();
                let mut card = v_flex()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("tool-{key}")))
                            .gap_2()
                            .cursor_pointer()
                            .text_color(if running {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            })
                            .child(
                                icon(if open {
                                    Lucide::ChevronDown
                                } else {
                                    Lucide::ChevronRight
                                })
                                .xsmall(),
                            )
                            .child(div().flex_1().truncate().child(title))
                            .child(status)
                            .on_click(cx.listener(move |ws, _, _, cx| {
                                if !ws.agent.open.remove(&k) {
                                    ws.agent.open.insert(k.clone());
                                }
                                cx.notify();
                            })),
                    );
                if open {
                    for j in start..=i {
                        card = card.child(div().child(chat.log[j].1.clone()));
                        if let Some(t) = chat.tools.get(&j).filter(|t| t.input.len() > 2) {
                            let short: String = t.input.chars().take(240).collect();
                            card = card.child(
                                div()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .child(short),
                            );
                        }
                    }
                }
                // Screenshots stay visible when folded: they're the point of the call.
                for j in start..=i {
                    if let Some(shot) = ws.agent.shots.get(&(file.clone(), ci, j)) {
                        card = card.child(
                            img(ImageSource::Render(shot.clone()))
                                .max_h(px(240.))
                                .max_w_full()
                                .rounded_md(),
                        );
                    }
                }
                card.into_any_element()
            }
            Role::Thought => {
                let (head, body) = text.split_once('\n').unwrap_or((text, ""));
                let open = ws.agent.open.contains(&key);
                let k = key.clone();
                v_flex()
                    .gap_1()
                    .text_color(theme.muted_foreground)
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("thought-{key}")))
                            .gap_1p5()
                            .when(!body.is_empty(), |h| {
                                h.cursor_pointer()
                                    .child(
                                        icon(if open {
                                            Lucide::ChevronDown
                                        } else {
                                            Lucide::ChevronRight
                                        })
                                        .xsmall(),
                                    )
                                    .on_click(cx.listener(move |ws, _, _, cx| {
                                        if !ws.agent.open.remove(&k) {
                                            ws.agent.open.insert(k.clone());
                                        }
                                        cx.notify();
                                    }))
                            })
                            .child(head.to_string()),
                    )
                    .when(open, |v| v.child(div().pl_4().child(body.to_string())))
                    .into_any_element()
            }
            Role::Note => div()
                .text_color(theme.muted_foreground)
                .child(text.clone())
                .into_any_element(),
            Role::Attached => h_flex()
                .justify_end()
                .child(chip(Lucide::Paperclip, text.clone(), &theme))
                .into_any_element(),
            Role::Error => h_flex()
                .items_start()
                .gap_2()
                .p_2p5()
                .rounded_lg()
                .border_1()
                .border_color(theme.danger.opacity(0.4))
                .bg(theme.danger.opacity(0.08))
                .child(
                    div()
                        .pt(px(2.))
                        .child(icon(Lucide::CircleAlert).small().text_color(theme.danger)),
                )
                .child(div().flex_1().min_w_0().child(text.clone()))
                .into_any_element(),
        };
        col = col.child(el);
        i += 1;
    }
    if let Some(t) = chat.started {
        col = col.child(
            h_flex()
                .gap_2()
                .text_color(theme.muted_foreground)
                .child(Spinner::new().xsmall())
                .child(format!(
                    "Designing\u{2026} {}",
                    agent::duration(t.elapsed().as_secs())
                )),
        );
    } else if chat.busy {
        col = col.child(Spinner::new().xsmall());
    }
    col
}

fn chip(i: Lucide, text: String, theme: &gpui_kit::component::Theme) -> Div {
    h_flex()
        .gap_1p5()
        .h(px(24.))
        .px_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .child(icon(i).xsmall().text_color(theme.muted_foreground))
        .child(div().max_w(px(180.)).truncate().child(text))
}

/// The composer's model button, and the picker it opens: the CLIs, their models with a search, and the
/// chosen model's reasoning levels.
fn model_button(ws: &Workspace, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let chat = ws.tab().unwrap().chat();
    let provider = chat.provider;
    let mut label = match (ws.agent.model(chat), ws.agent.clis.get(&provider)) {
        (Some(m), _) => m.name.clone(),
        (None, Some(None)) => "Not installed".into(),
        _ => provider.name().into(),
    };
    if !chat.effort.is_empty() {
        label = format!("{label} · {}", effort_name(&chat.effort));
    }
    let (on_open, content) = (cx.entity(), cx.entity());
    Popover::new("model-picker")
        .trigger_style(gpui_kit::StyleRefinement::default().flex().min_w_0())
        .anchor(gpui_kit::Anchor::BottomLeft)
        .p_0()
        .bg(cx.theme().popover.alpha(1.))
        .open(ws.agent.picking)
        .track_focus(&ws.agent.search.focus_handle(cx))
        .on_open_change(move |open, window, cx| {
            on_open.update(cx, |ws, cx| {
                ws.agent.picking = *open;
                ws.agent.listed = provider;
                ws.agent.show_older = false;
                ws.agent
                    .search
                    .update(cx, |s, cx| s.set_value("", window, cx));
                cx.notify();
            })
        })
        .trigger(
            Button::new("model")
                .ghost()
                .xsmall()
                .flex_shrink(1.)
                .min_w_0()
                .icon(logo(provider, cx))
                .label(label)
                .dropdown_caret(true),
        )
        .content(move |_, _, cx| content.update(cx, model_picker))
}

fn model_picker(ws: &mut Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let theme = cx.theme().clone();
    let Some(tab) = ws.tab() else {
        return div().into_any_element();
    };
    let chat = tab.chat();
    let (provider, started) = (chat.provider, !chat.log.is_empty());
    let current = ws.agent.model(chat).cloned();
    let listed = ws.agent.listed;
    let shown = ws.agent.shown(cx);
    let searching = !ws.agent.search.read(cx).value().trim().is_empty();
    let row = |id: String| {
        h_flex()
            .id(SharedString::from(id))
            .h(px(32.))
            .flex_none()
            .px_2()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(theme.accent))
    };
    let quiet = || div().px_2().py_1().text_color(theme.muted_foreground);

    let mut rail = v_flex()
        .p_1p5()
        .gap_1()
        .border_r_1()
        .border_color(theme.border);
    for p in Provider::ALL {
        rail = rail.child(
            Button::new(SharedString::from(format!("cli-{}", p.name())))
                .ghost()
                .icon(logo(p, cx))
                .tooltip(p.name())
                .selected(p == listed && !searching)
                .on_click(cx.listener(move |ws, _, window, cx| {
                    ws.agent.listed = p;
                    ws.agent.show_older = false;
                    ws.agent.search.update(cx, |s, cx| {
                        s.set_value("", window, cx);
                        s.focus(window, cx);
                    });
                    cx.notify();
                })),
        );
    }

    let mut list = v_flex()
        .id("models")
        .p_1p5()
        .h(px(250.))
        .overflow_y_scroll();
    for (i, (p, m)) in shown.iter().enumerate() {
        let on = *p == provider && current.as_ref().is_some_and(|c| c.id == m.id);
        let (pick, p) = (m.clone(), *p);
        list = list.child(
            row(format!("model-{i}"))
                .when(on, |r| r.bg(theme.accent))
                .child(logo(p, cx).small())
                .child(div().flex_1().min_w_0().truncate().child(m.name.clone()))
                .when_some(
                    PICK_KEYS.get(i).and_then(|k| Keystroke::parse(k).ok()),
                    |r, key| r.child(Kbd::new(key)),
                )
                .on_click(cx.listener(move |ws, _, _, cx| ws.pick_model(p, &pick, cx))),
        );
    }
    if searching {
        if shown.is_empty() {
            list = list.child(quiet().child("No models match"));
        }
    } else {
        match ws.agent.clis.get(&listed) {
            None => list = list.child(quiet().child("Loading models\u{2026}")),
            Some(None) => list = list.child(not_installed(listed, cx).p_2()),
            Some(Some(models)) if models.iter().any(|m| m.older) => {
                let open = ws.agent.show_older;
                list = list.child(
                    row("older".into())
                        .text_color(theme.muted_foreground)
                        .child(if open { "Show less" } else { "Show more" })
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.agent.show_older = !open;
                            cx.notify();
                        })),
                );
            }
            _ => {}
        }
        if started && listed != provider {
            list = list.child(quiet().child(format!(
                "Picking a {} model starts a new chat.",
                listed.name()
            )));
        }
    }

    let levels = current.filter(|m| !m.efforts.is_empty()).map(|m| {
        // The level that runs when none is picked: marked if the CLI says, else a row of its own.
        let default = m.default_effort.clone().unwrap_or_default();
        let picked = Some(chat.effort.clone())
            .filter(|e| !e.is_empty())
            .unwrap_or(default.clone());
        let own_row = default.is_empty().then(String::new);
        let mut col = v_flex().p_1p5();
        for e in own_row.into_iter().chain(m.efforts) {
            let effort = e.clone();
            col = col.child(
                row(format!("effort-{e}"))
                    .child(div().flex_1().child(effort_name(&e)))
                    .when(e == default && !e.is_empty(), |r| {
                        r.child(div().text_color(theme.muted_foreground).child("Default"))
                    })
                    .when(e == picked, |r| r.child(icon(Lucide::Check).xsmall()))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.with_tab(cx, |t, _| t.chat_mut().effort = effort.clone())
                    })),
            );
        }
        v_flex()
            .w(px(190.))
            .flex_none()
            .border_l_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .h(px(36.))
                    .px_3p5()
                    .gap_2()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_color(theme.muted_foreground)
                    .child("Reasoning")
                    .child(div().min_w_0().truncate().child(m.name)),
            )
            .child(col)
    });

    h_flex()
        .key_context(PICKER)
        .items_stretch()
        .on_action(cx.listener(|ws, pick: &PickModel, _, cx| ws.pick_listed(pick.0, cx)))
        // Ctrl+1 is Zoom to fit everywhere, and app-wide keys win over a panel's own.
        .on_action(cx.listener(|ws, _: &super::ZoomToFit, _, cx| ws.pick_listed(0, cx)))
        .child(rail)
        .child(
            v_flex()
                .w(px(250.))
                .child(
                    h_flex()
                        .h(px(36.))
                        .px_1p5()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            Input::new(&ws.agent.search)
                                .appearance(false)
                                .prefix(icon(Lucide::Search).small()),
                        ),
                )
                .child(list),
        )
        .children(levels)
        .into_any_element()
}

fn composer(ws: &mut Workspace, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let theme = cx.theme().clone();
    let tab = ws.tab().unwrap();
    let selection = tab.selection.as_ref().map(|s| {
        tab.doc["nodes"][s.as_str()]["label"]
            .as_str()
            .unwrap_or("Selection")
            .to_string()
    });
    let names: Vec<String> = tab
        .chat()
        .attachments
        .iter()
        .map(|a| a.name.clone())
        .collect();
    let busy = tab.agent_busy();
    let has_sel = tab.selection.is_some();
    let entity = cx.entity();
    let mut chips = h_flex().gap_1().flex_wrap();
    if let Some(s) = selection {
        chips = chips.child(chip(Lucide::Hash, s, &theme));
    }
    for (i, n) in names.iter().enumerate() {
        chips = chips.child(
            chip(Lucide::Paperclip, n.clone(), &theme).child(
                Button::new(SharedString::from(format!("rm-att-{i}")))
                    .ghost()
                    .xsmall()
                    .icon(icon(Lucide::X))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.with_tab(cx, |t, _| {
                            t.chat_mut().attachments.remove(i);
                        })
                    })),
            ),
        );
    }
    let e = entity.clone();
    let attach = Button::new("attach")
        .ghost()
        .xsmall()
        .rounded(ButtonRounded::Size(px(999.)))
        .icon(icon(Lucide::Plus))
        .tooltip("Add to context")
        .dropdown_menu_with_anchor(gpui_kit::Anchor::BottomLeft, move |menu, window, _| {
            menu.min_w(240.)
                .label("ADD TO CONTEXT")
                .item(
                    PopupMenuItem::new("Add image or file")
                        .icon(icon(Lucide::Paperclip))
                        .on_click(window.listener_for(&e, |_, _, _, cx| {
                            let rx = cx.prompt_for_paths(PathPromptOptions {
                                files: true,
                                directories: false,
                                multiple: true,
                                prompt: Some("Attach".into()),
                            });
                            cx.spawn(async move |this, cx| {
                                if let Ok(Ok(Some(paths))) = rx.await {
                                    let _ = this.update(cx, |ws, cx| ws.attach_files(&paths, cx));
                                }
                            })
                            .detach();
                        })),
                )
                .item(
                    PopupMenuItem::new("Attach selection as image")
                        .icon(icon(Lucide::Image))
                        .disabled(!has_sel)
                        .on_click(window.listener_for(&e, |ws, _, _, cx| {
                            ws.with_tab(cx, |tab, _| {
                                let Some(id) = tab.selection.clone() else {
                                    return;
                                };
                                let name = format!(
                                    "{}.png",
                                    tab.doc["nodes"][id.as_str()]["label"]
                                        .as_str()
                                        .unwrap_or("selection")
                                );
                                let shot = crate::render::screenshot(&tab.doc, &id, 1.0, 4096.0)
                                    .ok_or("Nothing to render".to_string());
                                match shot.and_then(|png| Attachment::new(&name, &png)) {
                                    Ok(a) => tab.chat_mut().attachments.push(a),
                                    Err(e) => tab.chat_mut().log.push((Role::Error, e)),
                                }
                            })
                        })),
                )
        });
    let model_pick = model_button(ws, cx);
    let send = if busy {
        Button::new("stop")
            .primary()
            .xsmall()
            .rounded(ButtonRounded::Size(px(999.)))
            .icon(icon(Lucide::Square))
            .tooltip("Stop")
            .on_click(cx.listener(|ws, _, _, cx| {
                ws.with_tab(cx, |t, _| t.chats.iter_mut().for_each(|c| c.stop()))
            }))
    } else {
        Button::new("send")
            .primary()
            .xsmall()
            .rounded(ButtonRounded::Size(px(999.)))
            .icon(icon(Lucide::ArrowUp))
            .tooltip("Send")
            .on_click(cx.listener(|ws, _, window, cx| ws.send(window, cx)))
    };
    v_flex()
        .m_2()
        .p_2()
        .gap_1()
        .rounded_2xl()
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .shadow_md()
        .when(!names.is_empty() || has_sel, |v| v.child(chips))
        .child(Textarea::new(&ws.agent.input).appearance(false))
        .child(
            h_flex()
                .gap_1()
                .child(attach)
                // A long model name is cut short, so Send and Stop stay in reach.
                .child(h_flex().flex_1().min_w_0().child(model_pick))
                .child(send),
        )
}

pub fn agent_tab(
    ws: &mut Workspace,
    _: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let len = ws.tab().map_or(0, |t| t.chat().log.len());
    let empty = len == 0;
    if len != ws.agent.seen {
        ws.agent.seen = len;
        ws.agent.scroll.scroll_to_bottom();
    }
    let body: AnyElement = if empty {
        empty_state(ws, cx).into_any_element()
    } else {
        conversation(ws, cx).into_any_element()
    };
    v_flex()
        .id("agent")
        .size_full()
        .child(header(ws, cx))
        .child(
            div()
                .id("agent-log")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&ws.agent.scroll)
                .child(body),
        )
        .child(composer(ws, cx))
        .on_drop(cx.listener(|ws, paths: &ExternalPaths, _, cx| {
            let p: Vec<_> = paths.paths().to_vec();
            ws.attach_files(&p, cx);
        }))
}
