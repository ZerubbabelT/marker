//! The Agent tab: your local Claude Code, working on this file over MCP. Laid out like Pen's agent: a chat
//! picker and New button, suggestions and tips when empty, markdown replies, collapsible thoughts and tool
//! rows with live status and screenshots, and a floating composer with attach, model and send.
use super::{Workspace, left::icon, paint};
use crate::agent::{self, Attachment, Role};
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonRounded, ButtonVariants},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
    spinner::Spinner,
    text::TextView,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, ExternalPaths, ImageSource,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, RenderImage, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, assets::IconName as Lucide, div, img,
    prelude::FluentBuilder, px,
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
    /// Expanded thoughts and tool rows, by "chat:index".
    open: HashSet<String>,
    /// Screenshots tools returned, decoded once.
    shots: HashMap<(usize, usize), Arc<RenderImage>>,
}

impl AgentPanel {
    #[cfg(test)]
    pub fn has_shot(&self, chat: usize, i: usize) -> bool {
        self.shots.contains_key(&(chat, i))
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
        AgentPanel {
            input,
            scroll: ScrollHandle::new(),
            seen: 0,
            open: HashSet::new(),
            shots: HashMap::new(),
        }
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
        other => return (other.to_string(), other.to_string()),
    };
    (a.into(), b.into())
}

impl Workspace {
    /// Send the composer's text as the next turn of the open chat.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.agent.input.read(cx).value().to_string();
        let (srv, wake) = (self.server.clone(), self.wake.clone());
        let Some(tab) = self.tab_mut() else { return };
        if text.trim().is_empty() || tab.agent_busy() {
            return;
        }
        tab.chat_mut().input = text;
        tab.ask_agent(&srv, &wake);
        self.side = super::Side::Agent;
        self.agent
            .input
            .update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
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
                                    ws.agent.open.clear();
                                    ws.agent.shots.clear();
                                    ws.with_tab(cx, |t, _| {
                                        if !t.agent_busy() {
                                            t.chats = vec![Default::default()];
                                            t.chat_i = 0;
                                        }
                                    })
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

fn empty_state(cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let mut col = v_flex().gap_2().px_3().pt_2().items_start();
    if !agent::Provider::Claude.available() && !agent::Provider::Codex.available() {
        col = col.child(
            v_flex()
                .gap_1()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child("No agent CLI is installed"),
                )
                .child(
                    div()
                        .text_color(muted)
                        .child("Install Claude Code or Codex CLI, then log in."),
                ),
        );
    } else if !agent::Provider::Claude.available() {
        col = col.child(
            v_flex()
                .gap_1()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child("Claude Code isn't installed"),
                )
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child("npm i -g @anthropic-ai/claude-code"),
                )
                .child(
                    div()
                        .text_color(muted)
                        .child("Then run `claude` once to log in."),
                ),
        );
    } else if !agent::Provider::Codex.available() {
        col = col.child(
            v_flex()
                .gap_1()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().text_color(muted).child("Codex CLI isn't installed")),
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
            "Runs on your Claude Code",
            "It uses your login, not an API key, and can only touch this file.",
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
                        .child(div().font_weight(gpui_kit::FontWeight::MEDIUM).child(title))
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
            .insert((ci, i), Arc::new(paint::render_image(&im)));
    }
    let tab = ws.tab().unwrap();
    let chat = tab.chat();
    let mut col = v_flex().gap_3().px_3().py_2();
    let mut i = 0;
    while i < chat.log.len() {
        let (role, text) = (&chat.log[i].0, &chat.log[i].1);
        let key = format!("{ci}:{i}");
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
                let key = format!("{ci}:{start}");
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
                    if let Some(shot) = ws.agent.shots.get(&(ci, j)) {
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
                .child(div().flex_1().child(text.clone()))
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

fn composer(ws: &mut Workspace, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let theme = cx.theme().clone();
    let tab = ws.tab().unwrap();
    let provider = tab.chat().provider;
    let provider_name = provider.name();
    let models = provider.models();
    let model = tab.agent_opts.model.min(models.len().saturating_sub(1));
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
                                let shot = crate::render::screenshot(&tab.doc, &id, 1.0)
                                    .ok_or("Nothing to render".to_string());
                                match shot.and_then(|png| Attachment::new(&name, &png)) {
                                    Ok(a) => tab.chat_mut().attachments.push(a),
                                    Err(e) => tab.chat_mut().log.push((Role::Error, e)),
                                }
                            })
                        })),
                )
        });
    let e = entity.clone();
    let provider_pick = Button::new("provider")
        .ghost()
        .xsmall()
        .label(provider_name)
        .dropdown_caret(true)
        .dropdown_menu_with_anchor(gpui_kit::Anchor::BottomRight, move |mut menu, window, _| {
            menu = menu.min_w(160.).label("PROVIDER");
            for p in agent::Provider::ALL {
                let p = *p;
                menu = menu.item(
                    PopupMenuItem::new(p.name())
                        .checked(p == provider)
                        .disabled(!p.available())
                        .on_click(window.listener_for(&e, move |ws, _, _, cx| {
                            ws.with_tab(cx, |t, _| {
                                t.chat_mut().provider = p;
                                t.agent_opts.model = 0;
                            })
                        })),
                );
            }
            menu
        });
    let e = entity.clone();
    let model_pick = Button::new("model")
        .ghost()
        .xsmall()
        .label(models[model].1)
        .dropdown_caret(true)
        .dropdown_menu_with_anchor(gpui_kit::Anchor::BottomRight, move |mut menu, window, _| {
            menu = menu.min_w(160.);
            for (i, (_, label)) in models.iter().enumerate() {
                menu = menu.item(PopupMenuItem::new(*label).checked(i == model).on_click(
                    window.listener_for(&e, move |ws, _, _, cx| {
                        ws.with_tab(cx, |t, _| t.agent_opts.model = i)
                    }),
                ));
            }
            menu
        });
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
                .child(div().flex_1())
                .child(provider_pick)
                .child(model_pick)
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
        empty_state(cx).into_any_element()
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
