//! The built-in design agent, connected to this app's MCP server. Its edits arrive through
//! `/mcp/agent/<file>` live, with an "Agent" cursor, and the desktop
//! collects them so each turn is one undo step.
use crate::{render, server};
use image::RgbaImage;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::Instant,
};

/// The client id the agent's edits and cursor come from.
pub const CLIENT: u64 = u64::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Provider {
    #[default]
    Claude,
    Codex,
    OpenCode,
}

/// A model a CLI offers, as the CLI itself reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// What `--model` takes; empty for the CLI's own default.
    pub id: String,
    pub name: String,
    /// Reasoning levels, lightest first.
    pub efforts: Vec<String>,
    /// The level it uses when none is picked, if the CLI says.
    pub default_effort: Option<String>,
    /// An older model, listed behind "Show more".
    pub older: bool,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Claude, Provider::Codex, Provider::OpenCode];

    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Codex => "Codex CLI",
            Provider::OpenCode => "OpenCode",
        }
    }

    /// The commands that install it and log in.
    pub fn setup(self) -> (&'static str, &'static str) {
        match self {
            Provider::Claude => ("npm i -g @anthropic-ai/claude-code", "claude auth login"),
            Provider::Codex => ("npm i -g @openai/codex", "codex login"),
            // Its free models need no login.
            Provider::OpenCode => ("npm i -g @opencode/cli", "opencode auth login"),
        }
    }

    /// The CLI to run: `MARKER_CLAUDE`, `MARKER_CODEX` or `MARKER_OPENCODE`, else the one on PATH.
    fn bin(self) -> String {
        let (var, name) = match self {
            Provider::Claude => ("MARKER_CLAUDE", "claude"),
            Provider::Codex => ("MARKER_CODEX", "codex"),
            Provider::OpenCode => ("MARKER_OPENCODE", "opencode"),
        };
        std::env::var(var).unwrap_or(name.into())
    }

    /// The models the CLI offers, or None if it isn't installed. Runs the CLI, so call it off the UI thread.
    pub fn models(self) -> Option<Vec<Model>> {
        if self == Provider::OpenCode {
            return opencode_models();
        }
        let mut cmd = Command::new(self.bin());
        match self {
            // The Agent SDK's handshake: Claude Code answers with its models, and no turn runs.
            Provider::Claude => cmd.args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--strict-mcp-config",
                "--setting-sources",
                "",
            ]),
            _ => cmd.args(["debug", "models"]),
        };
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        if let Some(mut stdin) = child.stdin.take() {
            let ask = json!({ "type": "control_request", "request_id": "models", "request": { "subtype": "initialize" } });
            let _ = writeln!(stdin, "{ask}");
        }
        let out = child.wait_with_output().ok()?;
        Some(or_default(parse_models(
            self,
            &String::from_utf8_lossy(&out.stdout),
        )))
    }
}

/// A version that can't list its models still runs with its own default.
fn or_default(mut models: Vec<Model>) -> Vec<Model> {
    if models.is_empty() {
        models.push(Model {
            id: String::new(),
            name: "Default".into(),
            efforts: vec![],
            default_effort: None,
            older: false,
        });
    }
    models
}

/// OpenCode answers through a server. This one is marker's own, and ends when its stdin closes.
fn opencode_models() -> Option<Vec<Model>> {
    let password = uuid::Uuid::new_v4().to_string();
    let ask = |args: &[&str]| {
        let mut cmd = opencode(&json!({}));
        cmd.args(args)
            .env("OPENCODE_PASSWORD", &password)
            .env("OPENCODE_SERVER_PASSWORD", &password)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd
    };
    let mut server = ask(&["serve", "--stdio", "--port", "0"]).spawn().ok()?;
    let mut line = String::new();
    let _ = BufReader::new(server.stdout.take()?).read_line(&mut line);
    let mut out = vec![];
    if let Some(url) = serde_json::from_str::<Value>(&line)
        .ok()
        .and_then(|v| v["url"].as_str().map(String::from))
    {
        // `models` waits until every provider has loaded, but prints only ids; the server has the rest.
        let _ = ask(&["models", "--server", &url]).output();
        if let Ok(o) = ask(&["api", "--server", &url, "GET", "/api/model"]).output() {
            out = o.stdout;
        }
    }
    let _ = server.kill();
    let _ = server.wait();
    let list = parse_models(Provider::OpenCode, &String::from_utf8_lossy(&out));
    Some(or_default(list))
}

/// `opencode` with `config` and nothing of the user's: no plugins, MCP servers, rules or instructions. Their
/// logins still count, as those aren't config.
/// ponytail: providers written by hand in the user's opencode.json are missing; copy its `providers` if asked for.
fn opencode(config: &Value) -> Command {
    let mut cmd = Command::new(Provider::OpenCode.bin());
    cmd.current_dir(server::data_dir())
        .env("XDG_CONFIG_HOME", server::data_dir().join("opencode"))
        .env("OPENCODE_CONFIG_CONTENT", config.to_string())
        .env_remove("OPENCODE_CONFIG")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env("OPENCODE_DISABLE_PROJECT_CONFIG", "1")
        .env("OPENCODE_DISABLE_CLAUDE_CODE", "1")
        .env("OPENCODE_DISABLE_AUTOUPDATE", "1");
    cmd
}

/// The agent OpenCode runs a turn as: marker's tools and nothing else, since share-link comments reach it.
fn opencode_config(url: &str, system: &str) -> Value {
    json!({
        "agents": { "marker": { "mode": "primary", "system": system, "permissions": [
            { "action": "*", "resource": "*", "effect": "deny" },
            { "action": "marker_*", "resource": "*", "effect": "allow" },
        ] } },
        // A turn starts after two seconds with whatever tools it has. "legacy" skips a probe, so marker's are there.
        "mcp": { "servers": { "marker": {
            "type": "remote", "url": url, "oauth": false, "codemode": false, "protocol": "legacy"
        } } },
    })
}

/// `opencode run` arguments; the prompt goes in on stdin.
fn opencode_args(
    session: Option<&str>,
    title: &str,
    model: &str,
    effort: &str,
    images: &[std::path::PathBuf],
) -> Vec<String> {
    // Archived: marker's chats stay out of the user's own session list.
    let mut a = ["run", "--standalone", "--archived", "--thinking"]
        .map(String::from)
        .to_vec();
    a.extend(["--format", "json", "--agent", "marker"].map(String::from));
    match session {
        Some(s) => a.push(format!("--session={s}")),
        // Without a title it asks the model for one.
        None => a.push(format!("--title={title}")),
    }
    if !model.is_empty() {
        let effort = if effort.is_empty() {
            String::new()
        } else {
            format!("#{effort}")
        };
        a.push(format!("--model={model}{effort}"));
    }
    a.extend(images.iter().map(|p| format!("--file={}", p.display())));
    a
}

/// The models in `claude`'s handshake reply, `codex debug models` or OpenCode's `/api/model`, best first.
fn parse_models(provider: Provider, out: &str) -> Vec<Model> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut models = vec![];
    for mut v in serde_json::Deserializer::from_str(out)
        .into_iter::<Value>()
        .map_while(Result::ok)
    {
        // OpenCode lists them in any order.
        if let Some(list) = v["data"].as_array_mut() {
            list.sort_by_key(|m| (!free(m), Reverse(m["time"]["released"].as_i64())));
        }
        let list = match provider {
            Provider::Claude => &v["response"]["response"]["models"],
            Provider::Codex => &v["models"],
            Provider::OpenCode => &v["data"],
        };
        for m in list.as_array().into_iter().flatten() {
            models.push(match provider {
                // "default" repeats one of the others.
                Provider::Claude if m["value"] == "default" => continue,
                Provider::Claude => Model {
                    id: text(&m["value"]),
                    name: text(&m["displayName"]),
                    efforts: m["supportedEffortLevels"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(text)
                        .collect(),
                    default_effort: None,
                    older: m["overflow"] == true,
                },
                Provider::Codex if m["visibility"] != "list" => continue,
                Provider::Codex => Model {
                    id: text(&m["slug"]),
                    name: text(&m["display_name"]),
                    efforts: m["supported_reasoning_levels"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|l| text(&l["effort"]))
                        .collect(),
                    default_effort: m["default_reasoning_level"].as_str().map(String::from),
                    older: false,
                },
                Provider::OpenCode
                    if m["enabled"] == false || m["capabilities"]["tools"] != true =>
                {
                    continue;
                }
                Provider::OpenCode => Model {
                    id: format!("{}/{}", text(&m["providerID"]), text(&m["id"])),
                    name: text(&m["name"]),
                    efforts: m["variants"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|l| text(&l["id"]))
                        .collect(),
                    default_effort: None,
                    older: !free(m) && !newest_of_its_kind(m, list),
                },
            });
        }
    }
    models
}

/// Whether an OpenCode model costs nothing.
fn free(m: &Value) -> bool {
    m["cost"]
        .as_array()
        .is_some_and(|c| !c.is_empty() && c.iter().all(|c| c["input"] == 0 && c["output"] == 0))
}

/// Whether `m` is the first paid one of its family in `list` (newest first), not counting versions of another model
/// such as "gpt-6-luna-fast".
fn newest_of_its_kind(m: &Value, list: &Value) -> bool {
    let list = || list.as_array().into_iter().flatten();
    let id = |m: &Value| format!("{}/{}", m["providerID"], m["id"]).replace('"', "");
    let version = |m: &Value| list().any(|o| id(m).starts_with(&format!("{}-", id(o))));
    list()
        .find(|o| {
            (&o["providerID"], &o["family"]) == (&m["providerID"], &m["family"])
                && !free(o)
                && !version(o)
        })
        .is_some_and(|o| o["id"] == m["id"])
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

/// One chat in one open file: one CLI session, resumed on every message.
#[derive(Default)]
pub struct Chat {
    /// Provider-specific sessions cannot be shared between CLIs.
    pub provider: Provider,
    /// The picked model's id and reasoning level; empty for the CLI's own default.
    pub model: String,
    pub effort: String,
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
         When the user says \"this\" or \"the selection\", call get_selection. If the file \
         is still called Untitled, name it with rename_file. Keep replies short.\n\n{}",
        crate::mcp::GUIDE
    )
}

impl Chat {
    /// An empty chat with this one's provider, model and reasoning level.
    pub fn fresh(&self) -> Chat {
        Chat {
            provider: self.provider,
            model: self.model.clone(),
            effort: self.effort.clone(),
            ..Default::default()
        }
    }

    /// Send the input as a new turn, resuming this chat's provider session.
    pub fn send(&mut self, app: &server::App, wake: &server::Wake, file: &str) {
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
        let provider = self.provider;
        let url = format!("http://{addr}/mcp/agent/{file}");
        let mut cmd = match provider {
            Provider::OpenCode => opencode(&opencode_config(&url, &system(file))),
            _ => Command::new(provider.bin()),
        };
        let mut images = vec![]; // temp files, deleted when the turn ends
        let message = if provider == Provider::Claude {
            let mcp = json!({ "mcpServers": { "marker": { "type": "http", "url": url } } });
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
            ]);
            if !self.model.is_empty() {
                cmd.args(["--model", &self.model]);
            }
            if !self.effort.is_empty() {
                cmd.args(["--effort", &self.effort]);
            }
            if let Some(s) = &self.session {
                cmd.args(["--resume", s]);
            }
            json!({ "type": "user", "message": { "role": "user", "content": content } }).to_string()
        } else {
            let mut prompt = match provider {
                Provider::OpenCode => String::new(), // its agent has it
                _ => system(file),
            };
            for block in &content {
                if let Some(t) = block["text"].as_str() {
                    prompt.push_str(&format!("\n\n{t}"));
                } else if let Some(bytes) =
                    block["source"]["data"].as_str().and_then(render::unbase64)
                {
                    // These two take images as files.
                    let ext = block["source"]["media_type"]
                        .as_str()
                        .unwrap_or("image/png");
                    let ext = ext.trim_start_matches("image/");
                    let name = format!("marker-{}.{ext}", uuid::Uuid::new_v4());
                    let path = std::env::temp_dir().join(name);
                    match std::fs::write(&path, bytes) {
                        Ok(()) => images.push(path),
                        Err(e) => self
                            .log
                            .push((Role::Error, format!("Couldn't attach the image: {e}"))),
                    }
                }
            }
            let session = self.session.as_deref();
            cmd.args(if provider == Provider::Codex {
                codex_args(session, &url, &self.model, &self.effort, &images)
            } else {
                opencode_args(session, &self.title, &self.model, &self.effort, &images)
            });
            prompt.trim_start().to_string()
        };
        let spawned = cmd
            .current_dir(server::data_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                self.log.push((
                    Role::Error,
                    format!(
                        "Couldn't start {} ({e}). Install it and log in, then try again.",
                        provider.name()
                    ),
                ));
                images.iter().for_each(|p| drop(std::fs::remove_file(p)));
                return;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = writeln!(stdin, "{message}"); // dropped here: EOF ends the run after this message
        }
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let child = Arc::new(Mutex::new(child));
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.child = Some(child.clone());
        self.busy = true;
        self.stopped = false;
        self.started = Some(Instant::now());
        let (app, wake, file) = (app.clone(), wake.clone(), file.to_string());
        std::thread::spawn(move || {
            let notify = |e: Event| {
                let _ = tx.send(e);
                wake();
            };
            let mut failed = false;
            let began = Instant::now();
            let mut last = began;
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if provider == Provider::OpenCode {
                    let part = &v["part"];
                    let text = || part["text"].as_str().unwrap_or("").trim().to_string();
                    match v["type"].as_str() {
                        Some("step_start") => {
                            if let Some(s) = v["sessionID"].as_str() {
                                notify(Event::Session(s.into()));
                            }
                        }
                        Some("text") if !text().is_empty() => notify(Event::Text(text())),
                        Some("reasoning") if !text().is_empty() => {
                            let at = |k: &str| part["time"][k].as_u64().unwrap_or(0);
                            let secs = at("end").saturating_sub(at("start")) / 1000;
                            notify(Event::Thought(text(), secs.max(1)));
                        }
                        // Reported once, when it's over.
                        Some("tool_use") => {
                            let id = part["id"].as_str().unwrap_or("").to_string();
                            notify(Event::Tool {
                                id: id.clone(),
                                name: part["tool"]
                                    .as_str()
                                    .unwrap_or("tool")
                                    .trim_start_matches("marker_")
                                    .replace('_', " "),
                                input: part["state"]["input"].to_string(),
                            });
                            notify(Event::ToolDone {
                                id,
                                failed: part["state"]["status"] == "error",
                                image: part["state"]["metadata"]["content"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .find_map(|c| c["uri"].as_str()?.split_once(";base64,"))
                                    .and_then(|(_, data)| thumbnail(data)),
                            });
                        }
                        Some("step_finish") if part["reason"] != "tool-calls" => {
                            notify(Event::Took(began.elapsed().as_millis() as u64));
                        }
                        Some("error") => {
                            failed = true;
                            notify(Event::Error(error_text(
                                provider,
                                v["error"]["message"]
                                    .as_str()
                                    .unwrap_or("OpenCode stopped with an error."),
                            )));
                        }
                        _ => {}
                    }
                } else if provider == Provider::Codex {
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
                                        image: item["result"]["content"]
                                            .as_array()
                                            .into_iter()
                                            .flatten()
                                            .find_map(|c| c["data"].as_str())
                                            .and_then(thumbnail),
                                    });
                                }
                                _ => {}
                            }
                            last = Instant::now();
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
                            notify(Event::Took(began.elapsed().as_millis() as u64));
                        }
                        // Not "error": it also reports retries that go on to work.
                        Some("turn.failed") => {
                            failed = true;
                            notify(Event::Error(error_text(
                                provider,
                                v["error"]["message"]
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
                                provider,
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
                notify(Event::Error(error_text(provider, last)));
            }
            images.iter().for_each(|p| drop(std::fs::remove_file(p)));
            notify(Event::Done);
            app.broadcast(&file, CLIENT, json!({ server::T: server::USER_LEFT }));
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

/// `codex exec` arguments; the prompt goes in on stdin. Codex may use marker's tools without asking, and
/// nothing else that acts: no shell, no connected apps (GitHub, …), no plugins, no writing to disk. A
/// resumed turn gets the same limits, since share-link comments reach the agent.
fn codex_args(
    session: Option<&str>,
    url: &str,
    model: &str,
    effort: &str,
    images: &[std::path::PathBuf],
) -> Vec<String> {
    let mut a = vec!["exec".to_string()];
    if let Some(s) = session {
        a.extend(["resume".into(), s.into()]);
    }
    a.extend(images.iter().map(|p| format!("--image={}", p.display())));
    a.extend(["--json", "--ignore-user-config", "--skip-git-repo-check"].map(String::from));
    for c in [
        "sandbox_mode=\"read-only\"".to_string(),
        "approval_policy=\"never\"".into(),
        "features.apps=false".into(),
        "features.plugins=false".into(),
        "features.shell_tool=false".into(),
        "features.multi_agent=false".into(),
        format!("mcp_servers.marker.url={}", json!(url)),
        "mcp_servers.marker.enabled=true".into(),
        "mcp_servers.marker.default_tools_approval_mode=\"approve\"".into(),
    ] {
        a.extend(["-c".into(), c]);
    }
    if !model.is_empty() {
        a.extend(["--model".into(), model.into()]);
    }
    if !effort.is_empty() {
        a.extend(["--effort".into(), effort.into()]);
    }
    a.push("-".into());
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

/// A CLI's error, with the fix when it's the usual one.
fn error_text(provider: Provider, e: &str) -> String {
    let l = e.to_lowercase();
    if ["login", "log in", "api key", "authenticat", "unauthorized"]
        .iter()
        .any(|w| l.contains(w))
    {
        format!(
            "{} isn't logged in. Run `{}` in a terminal, then try again.",
            provider.name(),
            provider.setup().1
        )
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
        let msg =
            json!({ server::T: server::CURSOR_MOVE, "x": rect.center().x, "y": rect.center().y });
        app.broadcast(file, CLIENT, msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_stays_limited_to_marker_when_a_chat_is_resumed() {
        for session in [None, Some("thread-1")] {
            let a = codex_args(session, "http://127.0.0.1:1/mcp/agent/f", "", "", &[]);
            for limit in [
                "sandbox_mode=\"read-only\"",
                "features.apps=false",
                "features.shell_tool=false",
            ] {
                let set = a.windows(2).any(|w| w[0] == "-c" && w[1] == limit);
                assert!(set, "{limit} {session:?}: {a:?}");
            }
            assert_eq!(a.last().unwrap(), "-");
        }
        let resumed = codex_args(Some("thread-1"), "u", "", "", &[]);
        assert_eq!(resumed[..3], ["exec", "resume", "thread-1"]);
    }

    /// Shapes copied from OpenCode 2.6.7.
    #[test]
    fn opencode_lists_free_models_first_and_folds_away_versions() {
        let m = |released: u8, id: &str, family: &str, cost: u8, tools: bool| {
            json!({ "time": { "released": released }, "id": id, "name": id.to_uppercase(), "family": family, "enabled": true,
                "providerID": if cost == 0 { "opencode" } else { "openai" },
                "capabilities": { "tools": tools }, "cost": [{ "input": cost, "output": cost }],
                "variants": [{ "id": "low" }, { "id": "high" }] })
        };
        let list = json!({ "data": [
            m(1, "gpt-5.6-luna", "gpt-luna", 2, true), m(3, "gpt-6-luna-healthcare", "gpt-luna", 2, true),
            m(2, "gpt-6-luna", "gpt-luna", 2, true), m(4, "gpt-audio", "gpt-audio", 2, false),
            m(1, "big-pickle", "big-pickle", 0, true) ] });
        let got = parse_models(Provider::OpenCode, &list.to_string());
        let got: Vec<_> = got.iter().map(|m| (&*m.id, m.older)).collect();
        let want = [
            ("opencode/big-pickle", false),
            ("openai/gpt-6-luna-healthcare", true),
            ("openai/gpt-6-luna", false),
            ("openai/gpt-5.6-luna", true),
        ];
        assert_eq!(got, want);
        let a = opencode_args(None, "Hi", "opencode/x", "high", &[]);
        assert!(a.contains(&"--model=opencode/x#high".into()), "{a:?}");
        let rules = &opencode_config("u", "s")["agents"]["marker"]["permissions"];
        assert_eq!(rules[0]["effect"], "deny");
    }

    /// Shapes copied from Claude Code 2.1.358 and Codex 0.180.0.
    #[test]
    fn models_are_read_from_what_each_cli_reports() {
        let claude = r#"{"type":"control_response","response":{"response":{"models":[
            {"value":"default","displayName":"Default (recommended)"},
            {"value":"opus","displayName":"Opus 5.6","supportedEffortLevels":["low","high"]},
            {"value":"claude-haiku-4-5","displayName":"Haiku 4.5","overflow":true}]}}}"#;
        let m = parse_models(Provider::Claude, claude);
        assert_eq!(m.len(), 2);
        assert_eq!(
            (&*m[0].id, &*m[0].name, m[0].older),
            ("opus", "Opus 5.6", false)
        );
        assert_eq!(m[0].efforts, ["low", "high"]);
        assert!(m[1].older && m[1].efforts.is_empty());

        let codex = r#"{"models":[{"slug":"hidden","visibility":"hide"},
            {"slug":"gpt-6-luna","display_name":"GPT-6-Luna","visibility":"list","default_reasoning_level":"medium",
             "supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]}]}"#;
        let m = parse_models(Provider::Codex, codex);
        assert_eq!(m.len(), 1);
        assert_eq!((&*m[0].id, &*m[0].name), ("gpt-6-luna", "GPT-6-Luna"));
        assert_eq!(m[0].efforts, ["low", "medium"]);
        assert_eq!(m[0].default_effort.as_deref(), Some("medium"));
        assert!(parse_models(Provider::Codex, "error: unknown command").is_empty());
    }
}
