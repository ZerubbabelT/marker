//! The built-in design agent, connected to this app's MCP server. Its edits arrive through
//! `/mcp/agent/<file>` like any multiplayer client's (live, with an "Agent" cursor), and the desktop
//! collects them so each turn is one undo step.
use crate::{render, server};
use image::RgbaImage;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::Instant,
};

/// The client id the agent's edits and cursor come from.
pub const CLIENT: u64 = u64::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Provider {
    #[default]
    Claude,
    Codex,
}

impl Provider {
    pub const ALL: &[Provider] = &[Provider::Claude, Provider::Codex];

    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Codex => "Codex CLI",
        }
    }

    pub fn models(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Provider::Claude => &[("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")],
            Provider::Codex => &[("", "Default")],
        }
    }

    pub fn available(self) -> bool {
        match self {
            Provider::Claude => available(),
            Provider::Codex => codex_available(),
        }
    }
}

/// Per-turn settings from the prompt box.
#[derive(Clone, Copy, Default)]
pub struct Options {
    /// Index into the selected provider's model list.
    pub model: usize,
}

/// The Claude Code binary: `MARKER_CLAUDE`, else `claude` on PATH.
fn claude_bin() -> String {
    std::env::var("MARKER_CLAUDE").unwrap_or("claude".into())
}

fn codex_bin() -> String {
    std::env::var("MARKER_CODEX").unwrap_or("codex".into())
}

/// Whether Claude Code is installed (checked once).
pub fn available() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        Command::new(claude_bin())
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

fn codex_available() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        Command::new(codex_bin())
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// A file attached to the next message: its name and the content block sent with it.
pub struct Attachment {
    pub name: String,
    block: Value,
}

impl Attachment {
    /// PNG/JPG become image blocks, UTF-8 text a text block; anything else is refused.
    pub fn new(name: &str, bytes: &[u8]) -> Result<Attachment, String> {
        let media = match image::guess_format(bytes) {
            Ok(image::ImageFormat::Png) => Some("image/png"),
            Ok(image::ImageFormat::Jpeg) => Some("image/jpeg"),
            _ => None,
        };
        let block = match (media, std::str::from_utf8(bytes)) {
            (Some(m), _) => {
                json!({ "type": "image", "source": { "type": "base64", "media_type": m, "data": render::base64(bytes) } })
            }
            (None, Ok(t)) if t.len() <= 200_000 => {
                json!({ "type": "text", "text": format!("<file name=\"{name}\">\n{t}\n</file>") })
            }
            _ => {
                return Err(format!(
                    "{name}: only PNG, JPG and text files (up to 200 KB) can be attached"
                ));
            }
        };
        Ok(Attachment {
            name: name.to_string(),
            block,
        })
    }
}

enum Event {
    Session(String),
    /// Text as it's typed; `Text` then replaces it with the finished block.
    Delta(String),
    Text(String),
    Thought(String, u64),
    Tool {
        id: String,
        name: String,
        input: String,
    },
    ToolDone {
        id: String,
        failed: bool,
        image: Option<RgbaImage>,
    },
    Took(u64),
    Error(String),
    Done,
}

/// What a tool call did, for its row in the chat.
#[derive(Default)]
pub struct ToolInfo {
    pub input: String,
    pub done: bool,
    pub failed: bool,
    /// A screenshot it returned, until the UI takes it to draw.
    pub image: Option<RgbaImage>,
}

/// One chat in one open file; a Claude Code session, resumed on every message.
#[derive(Default)]
pub struct Chat {
    /// Provider-specific sessions cannot be shared between CLIs.
    pub provider: Provider,
    /// Named after its first message.
    pub title: String,
    pub log: Vec<(Role, String)>,
    pub input: String,
    pub attachments: Vec<Attachment>,
    pub busy: bool,
    /// Tool calls, by their position in `log`.
    pub tools: HashMap<usize, ToolInfo>,
    /// When the running turn started.
    pub started: Option<Instant>,
    tool_ids: HashMap<String, usize>,
    streaming: bool,
    stopped: bool,
    session: Option<String>,
    rx: Option<mpsc::Receiver<Event>>,
    child: Option<Arc<Mutex<Child>>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    User,
    Agent,
    Tool,
    /// "Thought for 3s", then what it thought after a newline.
    Thought,
    /// A quiet line: "Designed for 33s", "Stopped".
    Note,
    Attached,
    Error,
}

fn system(file: &str) -> String {
    format!(
        "You are the design agent inside marker, a native design tool. You edit the open file \
         ({file}) with the marker MCP tools; the user watches your edits appear live on the canvas. Nodes are CSS boxes: \
         styles are camelCase CSS (numbers are px), artboards are Frames whose parent is a page. Use write_html for new \
         layouts, update_styles and set_text_content for changes, and get_screenshot to check your work when it matters. \
         When the user says \"this\" or \"the selection\", call get_selection. Keep replies short."
    )
}

impl Chat {
    /// Send the input as a new turn, resuming this chat's provider session.
    pub fn send(&mut self, app: &server::App, wake: &server::Wake, file: &str, opts: Options) {
        let text = std::mem::take(&mut self.input).trim().to_string();
        if text.is_empty() || self.busy {
            return;
        }
        if self.title.is_empty() {
            self.title = text.chars().take(40).collect();
        }
        self.log.push((Role::User, text.clone()));
        let mut content: Vec<Value> = vec![];
        for a in self.attachments.drain(..) {
            self.log.push((Role::Attached, a.name));
            content.push(a.block);
        }
        content.push(json!({ "type": "text", "text": text }));

        let addr = server::ADDR.lock().unwrap().clone();
        let mcp = json!({ "mcpServers": { "marker": { "type": "http", "url": format!("http://{addr}/mcp/agent/{file}") } } });
        let mut cmd = Command::new(match self.provider {
            Provider::Claude => claude_bin(),
            Provider::Codex => codex_bin(),
        });
        if self.provider == Provider::Claude {
            // Only marker's tools: no shell, no file access, no user settings or hooks.
            cmd.args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
            ])
            .args([
                "--mcp-config",
                &mcp.to_string(),
                "--strict-mcp-config",
                "--tools",
                "",
                "--allowedTools",
                "mcp__marker",
            ])
            .args([
                "--setting-sources",
                "",
                "--disable-slash-commands",
                "--append-system-prompt",
                &system(file),
            ])
            .current_dir(server::data_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
            if let Some(m) = Provider::Claude
                .models()
                .get(opts.model)
                .map(|m| m.0)
                .filter(|m| !m.is_empty())
            {
                cmd.args(["--model", m]);
            }
            if let Some(s) = &self.session {
                cmd.args(["--resume", s]);
            }
        } else {
            let url = format!("http://{addr}/mcp/agent/{file}");
            let prompt = format!("{}\n\nUser request:\n{}", system(file), text);
            let model = Provider::Codex.models().get(opts.model).map_or("", |m| m.0);
            cmd.args(codex_args(self.session.as_deref(), &url, model, &prompt))
                .current_dir(server::data_dir());
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.log.push((
                    Role::Error,
                    format!(
                        "Couldn't start {} ({e}). Install it and log in, then try again.",
                        self.provider.name()
                    ),
                ));
                return;
            }
        };
        if self.provider == Provider::Claude {
            let msg = json!({ "type": "user", "message": { "role": "user", "content": content } });
            if let Some(mut stdin) = child.stdin.take() {
                let _ = writeln!(stdin, "{msg}"); // dropped here: EOF ends the run after this message
            }
        } else if let Some(stdin) = child.stdin.take() {
            drop(stdin);
        }
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let child = Arc::new(Mutex::new(child));
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.child = Some(child.clone());
        self.busy = true;
        self.stopped = false;
        self.started = Some(Instant::now());
        let (app, wake, file, provider) =
            (app.clone(), wake.clone(), file.to_string(), self.provider);
        std::thread::spawn(move || {
            let notify = |e: Event| {
                let _ = tx.send(e);
                wake();
            };
            let mut failed = false;
            let mut last = Instant::now();
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if provider == Provider::Codex {
                    match v["type"].as_str() {
                        Some("thread.started") => {
                            if let Some(s) = v["thread_id"].as_str() {
                                notify(Event::Session(s.into()));
                            }
                        }
                        Some("item.completed") => {
                            let item = &v["item"];
                            match item["type"].as_str() {
                                Some("agent_message") => {
                                    let text = item["text"].as_str().unwrap_or("").trim();
                                    if !text.is_empty() {
                                        notify(Event::Text(text.into()));
                                    }
                                }
                                Some("reasoning") => {
                                    let text = item["text"].as_str().unwrap_or("").trim();
                                    if !text.is_empty() {
                                        notify(Event::Thought(
                                            text.into(),
                                            last.elapsed().as_secs().max(1),
                                        ));
                                    }
                                }
                                Some("command_execution") | Some("mcp_tool_call") => {
                                    let id = item["id"].as_str().unwrap_or("").into();
                                    notify(Event::ToolDone {
                                        id,
                                        failed: item["status"].as_str() == Some("failed"),
                                        image: None,
                                    });
                                }
                                _ => {}
                            }
                        }
                        Some("item.started") => {
                            let item = &v["item"];
                            let kind = item["type"].as_str();
                            if kind == Some("command_execution") || kind == Some("mcp_tool_call") {
                                let id = item["id"].as_str().unwrap_or("").into();
                                let name = if kind == Some("mcp_tool_call") {
                                    item["tool"].as_str().unwrap_or("tool").replace('_', " ")
                                } else {
                                    "run command".into()
                                };
                                notify(Event::Tool {
                                    id,
                                    name,
                                    input: item["arguments"]
                                        .as_object()
                                        .map(|_| item["arguments"].to_string())
                                        .unwrap_or_else(|| {
                                            item["command"].as_str().unwrap_or("").into()
                                        }),
                                });
                            }
                        }
                        Some("turn.completed") => {
                            notify(Event::Took(v["turn"]["duration_ms"].as_u64().unwrap_or(0)));
                        }
                        Some("error") => {
                            failed = true;
                            notify(Event::Error(error_text(
                                v["message"]
                                    .as_str()
                                    .unwrap_or("Codex stopped with an error."),
                            )));
                        }
                        _ => {}
                    }
                } else {
                    match v["type"].as_str() {
                        Some("system") if v["subtype"] == "init" => {
                            if let Some(s) = v["session_id"].as_str() {
                                notify(Event::Session(s.into()));
                            }
                        }
                        Some("assistant") => {
                            for b in v["message"]["content"].as_array().into_iter().flatten() {
                                match b["type"].as_str() {
                                    Some("text") => notify(Event::Text(
                                        b["text"].as_str().unwrap_or("").trim().into(),
                                    )),
                                    Some("thinking") => notify(Event::Thought(
                                        b["thinking"].as_str().unwrap_or("").trim().into(),
                                        last.elapsed().as_secs().max(1),
                                    )),
                                    Some("tool_use") => notify(Event::Tool {
                                        id: b["id"].as_str().unwrap_or("").into(),
                                        name: b["name"]
                                            .as_str()
                                            .unwrap_or("")
                                            .trim_start_matches("mcp__marker__")
                                            .replace('_', " "),
                                        input: b["input"].to_string(),
                                    }),
                                    _ => {}
                                }
                            }
                            last = Instant::now();
                        }
                        Some("stream_event") if v["event"]["delta"]["type"] == "text_delta" => {
                            notify(Event::Delta(
                                v["event"]["delta"]["text"].as_str().unwrap_or("").into(),
                            ));
                        }
                        Some("user") => {
                            for b in v["message"]["content"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter(|b| b["type"] == "tool_result")
                            {
                                let image = b["content"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .find_map(|c| c["source"]["data"].as_str())
                                    .and_then(thumbnail);
                                notify(Event::ToolDone {
                                    id: b["tool_use_id"].as_str().unwrap_or("").into(),
                                    failed: b["is_error"] == true,
                                    image,
                                });
                            }
                            last = Instant::now();
                        }
                        Some("result") if v["is_error"] != true => {
                            notify(Event::Took(v["duration_ms"].as_u64().unwrap_or(0)))
                        }
                        Some("result") if v["is_error"] == true => {
                            failed = true;
                            notify(Event::Error(error_text(
                                v["result"]
                                    .as_str()
                                    .unwrap_or("Claude Code stopped with an error."),
                            )));
                        }
                        _ => {}
                    }
                }
            }
            let ok = child.lock().unwrap().wait().is_ok_and(|s| s.success());
            if !ok && !failed {
                let mut e = String::new();
                let _ = std::io::Read::read_to_string(&mut BufReader::new(err), &mut e);
                let last = e
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("Stopped.");
                notify(Event::Error(error_text(last)));
            }
            notify(Event::Done);
            app.broadcast(
                &file,
                CLIENT,
                json!({ server::T: server::USER_LEFT, "clientId": "agent" }),
            );
        });
    }

    /// Stop the running turn (its edits so far stay, as one undo step).
    pub fn stop(&mut self) {
        self.stopped = true;
        if let Some(c) = &self.child {
            let _ = c.lock().unwrap().kill();
        }
    }

    /// Take what the agent did since last frame. Returns true when the turn just ended.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let mut done = false;
        while let Ok(e) = rx.try_recv() {
            match e {
                Event::Session(s) => self.session = Some(s),
                Event::Delta(d) => {
                    if !self.streaming {
                        self.log.push((Role::Agent, String::new()));
                        self.streaming = true;
                    }
                    self.log.last_mut().unwrap().1.push_str(&d);
                }
                Event::Text(t) => {
                    if std::mem::take(&mut self.streaming) {
                        self.log.last_mut().unwrap().1 = t;
                    } else if !t.is_empty() {
                        self.log.push((Role::Agent, t));
                    }
                }
                Event::Thought(t, secs) => self
                    .log
                    .push((Role::Thought, format!("Thought for {secs}s\n{t}"))),
                Event::Tool { id, name, input } => {
                    self.streaming = false;
                    self.tool_ids.insert(id, self.log.len());
                    self.tools.insert(
                        self.log.len(),
                        ToolInfo {
                            input,
                            ..Default::default()
                        },
                    );
                    self.log.push((Role::Tool, name));
                }
                Event::ToolDone { id, failed, image } => {
                    if let Some(t) = self.tool_ids.get(&id).and_then(|i| self.tools.get_mut(i)) {
                        (t.done, t.failed, t.image) = (true, failed, image);
                    }
                }
                Event::Took(ms) if ms >= 1000 => self
                    .log
                    .push((Role::Note, format!("Designed for {}", duration(ms / 1000)))),
                Event::Took(_) => {}
                Event::Error(_) if self.stopped => self.log.push((Role::Note, "Stopped".into())),
                Event::Error(t) => self.log.push((Role::Error, t)),
                Event::Done => done = true,
            }
        }
        if done {
            self.busy = false;
            self.streaming = false;
            self.started = None;
            self.rx = None;
            self.child = None;
            self.tools.values_mut().for_each(|t| t.done = true); // a stopped turn's calls never report back
        }
        done
    }
}

/// `codex exec` arguments. The sandbox goes in as config on every run: `exec resume` has no `--sandbox`
/// flag, and a resumed turn must stay read-only too, since share-link comments reach the agent.
fn codex_args(session: Option<&str>, url: &str, model: &str, prompt: &str) -> Vec<String> {
    let mut a = vec!["exec".to_string()];
    if let Some(s) = session {
        a.extend(["resume".into(), s.into()]);
    }
    a.extend(["--json", "--ignore-user-config", "--skip-git-repo-check"].map(String::from));
    for c in [
        "sandbox_mode=\"read-only\"".to_string(),
        "approval_policy=\"never\"".into(),
        format!(
            "mcp_servers.marker.url={}",
            serde_json::to_string(url).unwrap()
        ),
        "mcp_servers.marker.enabled=true".into(),
    ] {
        a.extend(["-c".into(), c]);
    }
    if !model.is_empty() {
        a.extend(["--model".into(), model.into()]);
    }
    a.push(prompt.into());
    a
}

/// "33s", "1m 12s".
pub fn duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {}s", secs / 60, secs % 60)
    }
}

/// A tool's base64 screenshot, shrunk for the chat. Runs on the reader thread, so decoding never hitches the UI.
fn thumbnail(b64: &str) -> Option<RgbaImage> {
    let img = image::load_from_memory(&render::unbase64(b64)?)
        .ok()?
        .thumbnail(720, 720)
        .to_rgba8();
    Some(img)
}

/// Claude Code's errors, with the fix when it's the usual one.
fn error_text(e: &str) -> String {
    let l = e.to_lowercase();
    if l.contains("login") || l.contains("api key") || l.contains("authenticat") {
        "Claude Code isn't logged in. Run `claude` in a terminal and use /login, then try again."
            .into()
    } else {
        e.trim().to_string()
    }
}

/// Move the Agent cursor to what a tool call just touched: the first node it created or named.
pub fn point_at(app: &server::App, args: &Value, content: &Value) {
    let Some(file) = args["fileId"].as_str() else {
        return;
    };
    let created = content[0]["text"]
        .as_str()
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
        .and_then(|v| v["created"][0].as_str().map(String::from));
    let Some(id) = created
        .or_else(|| {
            ["nodeId", "parentId"]
                .iter()
                .find_map(|k| args[*k].as_str().map(String::from))
        })
        .or_else(|| args["nodeIds"][0].as_str().map(String::from))
    else {
        return;
    };
    let d = app.doc(file);
    if let Some(rect) = render::layout(&d, &id).rect(&id) {
        let msg = json!({ server::T: server::CURSOR_MOVE, "x": rect.center().x, "y": rect.center().y, "clientId": "agent" });
        app.broadcast(file, CLIENT, msg);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn codex_stays_read_only_when_a_chat_is_resumed() {
        for session in [None, Some("thread-1")] {
            let a = super::codex_args(session, "http://127.0.0.1:1/mcp/agent/f", "", "hi");
            let sandbox = a
                .windows(2)
                .any(|w| w[0] == "-c" && w[1] == "sandbox_mode=\"read-only\"");
            assert!(sandbox, "{session:?}: {a:?}");
            assert_eq!(a.last().unwrap(), "hi");
        }
        let resumed = super::codex_args(Some("thread-1"), "u", "", "hi");
        assert_eq!(resumed[..3], ["exec", "resume", "thread-1"]);
    }
}
