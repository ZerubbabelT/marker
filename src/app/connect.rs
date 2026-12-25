//! "Connect your agent": how to point Claude Code, Codex, Cursor, OpenCode or any MCP client at
//! marker's MCP server, with a one-click install where the agent has a CLI for it.
use super::{Workspace, left::icon};
use crate::server;
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    list::ListItem,
    v_flex,
};
use gpui_kit::{
    App, ClipboardItem, Entity, IntoElement, ParentElement, SharedString, Styled, Window,
    assets::IconName as Lucide, div, prelude::FluentBuilder, px,
};

struct Agent {
    name: &'static str,
    /// Its logo (svgl.app), drawn in the text colour.
    icon: &'static str,
    /// A shell command that installs marker, if the agent has a CLI for it.
    install: Option<fn(&str) -> String>,
    /// What to paste by hand, and where.
    manual: fn(&str) -> String,
    where_: &'static str,
}

const AGENTS: &[Agent] = &[
    Agent {
        name: "Claude",
        icon: "icons/logo-claude.svg",
        install: Some(|url| format!("claude mcp add --transport http -s user marker {url}")),
        manual: |url| format!("claude mcp add --transport http -s user marker {url}"),
        where_: "Run in a terminal",
    },
    Agent {
        name: "Codex",
        icon: "icons/logo-openai.svg",
        install: Some(|url| format!("codex mcp add marker --url {url}")),
        manual: |url| format!("codex mcp add marker --url {url}"),
        where_: "Run in a terminal",
    },
    Agent {
        name: "Cursor",
        icon: "icons/logo-cursor.svg",
        install: None,
        manual: |url| format!("{{ \"mcpServers\": {{ \"marker\": {{ \"url\": \"{url}\" }} }} }}"),
        where_: "Add to ~/.cursor/mcp.json",
    },
    Agent {
        name: "OpenCode",
        icon: "icons/logo-opencode.svg",
        install: None,
        manual: |url| {
            format!(
                "{{ \"mcp\": {{ \"marker\": {{ \"type\": \"remote\", \"url\": \"{url}\" }} }} }}"
            )
        },
        where_: "Add to opencode.json",
    },
    Agent {
        name: "Antigravity",
        icon: "icons/logo-antigravity.svg",
        install: None,
        manual: |url| {
            format!("{{ \"mcpServers\": {{ \"marker\": {{ \"serverUrl\": \"{url}\" }} }} }}")
        },
        where_: "Add to ~/.gemini/antigravity/mcp_config.json",
    },
    Agent {
        name: "GitHub Copilot",
        icon: "icons/logo-copilot.svg",
        install: None,
        manual: |url| {
            format!(
                "{{ \"mcpServers\": {{ \"marker\": {{ \"type\": \"http\", \"url\": \"{url}\", \"tools\": [\"*\"] }} }} }}"
            )
        },
        where_: "Add to ~/.copilot/mcp-config.json",
    },
    Agent {
        name: "VS Code",
        icon: "icons/logo-vscode.svg",
        install: Some(|url| {
            format!("code --add-mcp '{{\"name\":\"marker\",\"type\":\"http\",\"url\":\"{url}\"}}'")
        }),
        manual: |url| {
            format!(
                "{{ \"servers\": {{ \"marker\": {{ \"type\": \"http\", \"url\": \"{url}\" }} }} }}"
            )
        },
        where_: "Add to .vscode/mcp.json",
    },
    Agent {
        name: "Other agents",
        icon: "icons/ellipsis.svg",
        install: None,
        manual: |url| url.to_string(),
        where_: "Add a streamable HTTP MCP server at",
    },
];

const PROMPTS: [&str; 3] = [
    "Create a basic Hello World frame in marker",
    "Create 3 color tokens and make a swatch in marker",
    "Make the selected layer feel more premium in marker",
];

fn step(n: usize, title: &str, done: bool, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_3()
        .child(
            div()
                .size(px(22.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .when(done, |d| {
                    d.bg(gpui_kit::rgb(0x4D94FC))
                        .child(icon(Lucide::Check).xsmall().text_color(gpui_kit::white()))
                })
                .when(!done, |d| {
                    d.border_1()
                        .border_color(cx.theme().border)
                        .child(n.to_string())
                }),
        )
        .child(div().text_sm().child(title.to_string()))
}

pub fn copy(
    text: String,
    what: &'static str,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + use<> {
    move |_, window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        window.push_notification(format!("{what} copied"), cx);
    }
}

/// Run an install command off the UI thread and say how it went.
fn install(cmd: String, name: &'static str, window: &mut Window, cx: &mut App) {
    let task = cx
        .background_executor()
        .spawn(async move { std::process::Command::new("sh").args(["-c", &cmd]).output() });
    window
        .spawn(cx, async move |cx| {
            let msg = match task.await {
                Ok(o) if o.status.success() => format!("marker added to {name}"),
                Ok(o) => format!("{name}: {}", String::from_utf8_lossy(&o.stderr).trim()),
                Err(e) => format!("Couldn't run {name}: {e}"),
            };
            let _ = cx.update(|window, cx| window.push_notification(msg, cx));
        })
        .detach();
}

/// Shown when another marker already has the port agents connect to.
pub const NO_SERVER: &str = "Agents are linked to the marker window you opened first. Connect them from there, or close it and reopen this one.";

/// The address agents connect to, if this window has it.
pub fn url() -> Option<String> {
    let addr = server::ADDR.lock().unwrap();
    (!addr.is_empty()).then(|| format!("http://{addr}/mcp"))
}

pub fn open(ws: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let Some(url) = url() else {
        return window.push_notification(NO_SERVER, cx);
    };
    let ws = ws.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let i = ws.read(cx).connect_agent;
        let agent = &AGENTS[i];
        let theme = cx.theme().clone();
        // Keep the command folded away when there's a one-click install.
        let open_manual = agent.install.is_none() || ws.read(cx).connect_manual;
        let mut list = v_flex()
            .w(px(180.))
            .flex_none()
            .gap_0p5()
            .p_2()
            .border_r_1()
            .border_color(theme.border);
        for (n, a) in AGENTS.iter().enumerate() {
            list = list.child(
                ListItem::new(SharedString::from(format!("agent-{n}")))
                    .selected(n == i)
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(Icon::empty().path(a.icon).small())
                            .child(a.name),
                    )
                    .on_click(window.listener_for(&ws, move |ws, _, window, cx| {
                        ws.connect_agent = n;
                        window.refresh();
                        cx.notify();
                    })),
            );
        }
        let manual = (agent.manual)(&url);
        let mut connect = v_flex().gap_2().pl(px(34.));
        if let Some(cmd) = agent.install {
            let (cmd, name) = (cmd(&url), agent.name);
            connect = connect.child(
                h_flex()
                    .p_3()
                    .gap_3()
                    .justify_between()
                    .rounded_lg()
                    .bg(theme.muted)
                    .child(
                        div()
                            .min_w_0()
                            .text_sm()
                            .child(format!("Add marker to {name}")),
                    )
                    .child(
                        Button::new("install")
                            .small()
                            .flex_none()
                            .icon(Icon::empty().path(agent.icon))
                            .label(format!("Add to {name}"))
                            .on_click(move |_, window, cx| install(cmd.clone(), name, window, cx)),
                    ),
            );
        }
        connect = connect.child(
            v_flex()
                .p_3()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .justify_between()
                        .child(div().text_sm().text_color(theme.muted_foreground).child(
                            if agent.install.is_some() {
                                format!("Or by hand. {}", agent.where_)
                            } else {
                                agent.where_.into()
                            },
                        ))
                        .when(open_manual, |h| {
                            h.child(
                                Button::new("copy-manual")
                                    .ghost()
                                    .xsmall()
                                    .icon(icon(Lucide::Copy))
                                    .on_click(copy(manual.clone(), "Config")),
                            )
                        })
                        .when(agent.install.is_some(), |h| {
                            h.child(
                                Button::new("toggle-manual")
                                    .ghost()
                                    .xsmall()
                                    .icon(icon(if open_manual {
                                        Lucide::Minus
                                    } else {
                                        Lucide::Plus
                                    }))
                                    .on_click(window.listener_for(&ws, |ws, _, window, cx| {
                                        ws.connect_manual = !ws.connect_manual;
                                        window.refresh();
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .when(open_manual, |v| {
                    v.child(
                        div()
                            .min_w_0()
                            .text_xs()
                            .whitespace_normal()
                            .font_family(theme.mono_font_family.clone())
                            .child(manual),
                    )
                }),
        );
        let mut prompts = v_flex().gap_1p5().pl(px(34.)).items_start();
        for (n, p) in PROMPTS.iter().enumerate() {
            prompts = prompts.child(
                Button::new(SharedString::from(format!("prompt-{n}")))
                    .outline()
                    .small()
                    .rounded(gpui_kit::component::button::ButtonRounded::Size(px(999.)))
                    .icon(icon(Lucide::Copy))
                    .label(*p)
                    .on_click(copy(p.to_string(), "Prompt")),
            );
        }
        let steps = v_flex()
            .flex_1()
            .min_w_0()
            .p_5()
            .gap_4()
            .child(step(1, "Open marker", true, cx))
            .child(step(2, &format!("Connect to {}", agent.name), true, cx))
            .child(connect)
            .child(step(3, "Run your first prompt", true, cx))
            .child(
                div()
                    .pl(px(34.))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "Run one of these example prompts in {} to test the connection:",
                        agent.name
                    )),
            )
            .child(prompts);
        dialog
            .title("Connect your agent")
            .w(px(760.))
            .child(
                h_flex()
                    .items_stretch()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(list)
                    .child(steps),
            )
            .footer(
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(
                        Button::new("learn-more")
                            .ghost()
                            .label("Learn more")
                            .on_click(|_, _, cx| {
                                cx.open_url("https://github.com/ZerubbabelT/marker#readme")
                            }),
                    )
                    .child(
                        Button::new("done")
                            .primary()
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}
