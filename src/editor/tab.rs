//! One open file: its doc, selection, camera, undo stack, and the edit operations on it.
use super::edit::word_at;
use super::*;
use crate::geom::{Pos2, Rect, Vec2};
use crate::{
    canvas::{self, Cam, PageLayout},
    doc, rich, server,
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Select,
    Hand,
    Frame,
    Rect,
    Text,
    Comment,
    Pen,
}

#[derive(Clone, Copy, PartialEq)]
pub enum SizeMode {
    Fixed,
    Fit,
    Fill,
}

pub fn size_mode(v: Option<&Value>) -> SizeMode {
    match v {
        Some(Value::String(s)) if s.trim() == "100%" => SizeMode::Fill,
        Some(v) if canvas::num(v).is_some() => SizeMode::Fixed,
        _ => SizeMode::Fit,
    }
}

/// Line layers up on an edge or their middle, or even out the gaps between them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align {
    Left,
    CenterX,
    Right,
    Top,
    CenterY,
    Bottom,
    SpaceX,
    SpaceY,
}

pub enum Drag {
    Pan,
    /// Selecting in the text being edited.
    Text,
    /// Move artboards / absolute elements (several at once when multi-selected).
    /// `bounds` is their union at the start; `others` what they snap to.
    Move {
        items: Vec<(String, Pos2)>,
        start: Pos2,
        bounds: Rect,
        others: Vec<Rect>,
    },
    /// Selection box on empty canvas; `base` is what was selected before (kept with Shift).
    Marquee {
        start: Pos2,
        base: Vec<String>,
    },
    /// `start` is in the layer's own (unturned) space; `xf` its rotation / flips when the drag began.
    Resize {
        id: String,
        handle: (i8, i8),
        start: Pos2,
        rect: Rect,
        parent: Option<Rect>,
        others: Vec<Rect>,
        xf: crate::canvas::Xf,
    },
    Create {
        start: Pos2,
        parent: String,
        tool: Tool,
    },
    /// Pulling the curve handle out of the Pen point just placed.
    PenHandle,
    /// Dragging anchor `k` of a path being edited; `start` in world space.
    PathPoint {
        id: String,
        k: usize,
        start: Pos2,
    },
    /// Dragging a laid-out (flex) child: reorder, move into another frame, or drop on the canvas.
    Reorder {
        id: String,
        grab: Vec2,
        size: Vec2,
    },
}

pub struct TextEditing {
    pub id: String,
    pub orig: Value,
    /// Where the selection started and where the caret is, in characters.
    pub anchor: usize,
    pub caret: usize,
}

impl TextEditing {
    /// The selected characters.
    pub fn marked(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
}

/// One open file.
pub struct Tab {
    pub file: String,
    pub client: u64,
    pub doc: Value,
    pub rx: server::Rx,
    pub waker: tokio::task::JoinHandle<()>,
    pub page: String,
    /// Camera with origin relative to the canvas' top-left corner. None = fit content on next frame.
    pub cam: Option<Cam>,
    /// Last on-screen camera (screen = origin + world * zoom), for hit-testing outside the canvas pass.
    pub screen_cam: Option<Cam>,
    pub canvas_size: Vec2,
    /// Canvas area on screen last frame; Ctrl+scroll outside it zooms the whole app.
    pub canvas_rect: Option<Rect>,
    /// Where the context menu was opened (world), for "Paste here".
    pub menu_at: Option<Pos2>,
    /// Last pointer position over the canvas (world); the pointer can be gone on the release frame.
    pub last_world: Option<Pos2>,
    /// Primary selection: drives handles and the properties panel.
    pub selection: Option<String>,
    /// Further selected nodes (Shift+click, marquee).
    pub also: Vec<String>,
    /// Points placed so far with the Pen tool (world space), each with its outgoing curve handle.
    pub pen: Vec<(Pos2, Vec2)>,
    /// The path layer whose points are being edited (double-click a path).
    pub path_edit: Option<String>,
    pub hover: Option<String>,
    pub tool: Tool,
    pub rev: u64,
    pub layout: PageLayout,
    pub layout_key: Option<(u64, String, u64)>,
    pub undo: Vec<Vec<Value>>,
    pub redo: Vec<Vec<Value>>,
    pub drag: Option<Drag>,
    pub drag_orig: Option<Value>,
    /// Smart guides of the current move/resize (world), as last drawn.
    pub guides: super::snap::Guides,
    pub editing: Option<TextEditing>,
    pub renaming: Option<(String, String)>,
    pub expanded: HashSet<String>,
    /// Agent chats in this file (the dropdown in the Agent tab), and the one shown.
    pub chats: Vec<crate::agent::Chat>,
    pub chat_i: usize,
    /// Export section: chosen format (index into `EXPORTS`) and where the last export went.
    pub export_format: usize,
    pub last_export: Option<String>,
    /// While an agent turn runs: the doc before it and the agent's edits so far (one undo step at the end).
    pub agent_turn: Option<(Value, Vec<Value>)>,
    /// Theme mode whose token values the Theme tab edits (None = the default mode).
    pub theme_mode: Option<String>,
    pub pages_open: bool,
    /// Where the built-in agent is working, while a turn of its runs.
    pub agent_cursor: Option<Pos2>,
    pub next_id: u64,
    /// What the undo step on top may still take in.
    pub last_commit: Option<Last>,
    /// Artboards an agent (MCP or the built-in chat) edited, and when it last did; drawn as "working".
    pub working: HashMap<String, Instant>,
}

/// How long an artboard stays "working" after an agent's last edit to it, then how long it fades.
const WORKING_HOLD: f32 = 2.0;
const WORKING_FADE: f32 = 0.4;

/// The node an edit touches (`/nodes/<id>/…` or `/nodeRelationships/<id>`).
fn edited_node(edit: &Value) -> Option<&str> {
    let path = edit["path"].as_str()?;
    let rest = path
        .strip_prefix("/nodes/")
        .or_else(|| path.strip_prefix("/nodeRelationships/"))?;
    rest.split('/').next().filter(|id| !id.is_empty())
}

/// The artboard holding `id` (itself if it is one): the ancestor whose parent is a page.
fn artboard_of(doc: &Value, id: &str) -> Option<String> {
    let mut cur = id.to_string();
    loop {
        let parent = canvas::parent_of(doc, &cur)?;
        if canvas::parent_of(doc, &parent).is_none() {
            return Some(cur);
        }
        cur = parent;
    }
}

/// How soon a repeat of the same edit must follow to join the previous undo step.
const COALESCE: Duration = Duration::from_secs(1);

/// How soon an agent's next edit must follow to join its undo step. MCP doesn't say when a request ends,
/// so a pause this long counts as the end.
const AGENT_PAUSE_MS: u64 = 10_000;

/// The undo step on top, if later edits can still join it.
pub enum Last {
    /// Pushed by `commit`: when, and the paths it edited. Rapid repeats of the same edit
    /// (color-picker drags, slider scrubs, typing) fold into it.
    Mine(Instant, Vec<String>),
    /// An MCP agent's: when its latest edit reached the server, in Unix ms.
    Agent(u64),
}

fn edit_paths(edits: &[Value]) -> Vec<String> {
    edits
        .iter()
        .map(|e| {
            format!(
                "{} {}",
                e["type"].as_str().unwrap_or(""),
                e["path"].as_str().unwrap_or("")
            )
        })
        .collect()
}

impl Tab {
    pub fn open(
        srv: &server::App,
        rt: &tokio::runtime::Handle,
        wake: server::Wake,
        file: &str,
    ) -> Self {
        let (client, doc, rx) = srv.join(file);
        // Wake the UI whenever someone else (browser tab, MCP agent) changes the file.
        let mut rx_wake = rx.resubscribe();
        let waker = rt.spawn(async move {
            while !matches!(rx_wake.recv().await, Err(RecvError::Closed)) {
                wake();
            }
        });
        let page = doc["pages"][0]["id"]
            .as_str()
            .unwrap_or("page-1")
            .to_string();
        let expanded = doc::children(&doc, &page).into_iter().collect();
        Tab {
            file: file.to_string(),
            client,
            doc,
            rx,
            waker,
            page,
            cam: None,
            screen_cam: None,
            canvas_size: Vec2::new(800.0, 600.0),
            canvas_rect: None,
            menu_at: None,
            last_world: None,
            selection: None,
            also: vec![],
            pen: vec![],
            path_edit: None,
            hover: None,
            tool: Tool::Select,
            rev: 0,
            layout: PageLayout::default(),
            layout_key: None,
            undo: vec![],
            redo: vec![],
            drag: None,
            drag_orig: None,
            guides: Default::default(),
            editing: None,
            renaming: None,
            expanded,
            chats: vec![Default::default()],
            chat_i: 0,
            export_format: 0,
            last_export: None,
            agent_turn: None,
            theme_mode: None,
            pages_open: true,
            agent_cursor: None,
            next_id: 0,
            last_commit: None,
            working: HashMap::new(),
        }
    }

    pub fn name(&self) -> String {
        self.doc["name"].as_str().unwrap_or(&self.file).to_string()
    }

    pub fn new_id(&mut self) -> String {
        self.next_id += 1;
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        format!("{}-{ms:x}-{}", self.client, self.next_id)
    }

    /// How strongly to show `artboard` as being worked on by an agent: 1 while it edits, fading
    /// to nothing once it has been quiet for a moment (agents don't say when they're done).
    pub fn working_alpha(&self, artboard: &str) -> Option<f32> {
        let quiet = self.working.get(artboard)?.elapsed().as_secs_f32() - WORKING_HOLD;
        (quiet < WORKING_FADE).then(|| 1.0 - (quiet / WORKING_FADE).max(0.0))
    }

    /// Whether the canvas should keep animating: an artboard shows as worked on, or just stopped
    /// (a few frames past the fade, so the last faint dots get painted over).
    pub fn is_working(&self) -> bool {
        let until = WORKING_HOLD + WORKING_FADE + 0.2;
        self.working
            .values()
            .any(|at| at.elapsed().as_secs_f32() < until)
    }

    /// Pull in edits, and the agent's cursor, from other clients.
    pub fn poll(&mut self, srv: &server::App) {
        let done: Vec<String> = self
            .working
            .keys()
            .filter(|a| self.working_alpha(a).is_none())
            .cloned()
            .collect();
        for a in done {
            self.working.remove(&a);
        }
        loop {
            let (from, msg) = match self.rx.try_recv() {
                Ok(m) => m,
                // Too far behind, and the missed edits are gone: take the document as it is now.
                Err(TryRecvError::Lagged(_)) => {
                    (self.client, self.doc, self.rx) = srv.join(&self.file);
                    self.changed();
                    continue;
                }
                Err(_) => break,
            };
            if from == self.client {
                continue;
            }
            let Ok(m) = serde_json::from_str::<Value>(&msg) else {
                continue;
            };
            match m[server::T].as_u64() {
                Some(server::FILE_EDIT_BATCH) => {
                    let mut inverse = vec![];
                    for e in m["edits"].as_array().into_iter().flatten() {
                        if from == 0 {
                            inverse.push(doc::invert(&self.doc, e));
                        }
                        doc::apply_edit(&mut self.doc, e);
                    }
                    if !inverse.is_empty() {
                        inverse.reverse();
                        self.push_agent_step(inverse, m["at"].as_u64().unwrap_or(0));
                    }
                    if let (true, Some((_, turn))) =
                        (from == crate::agent::CLIENT, &mut self.agent_turn)
                    {
                        turn.extend(m["edits"].as_array().into_iter().flatten().cloned());
                    }
                    // MCP clients send as 0, the built-in agent as its own client.
                    if from == 0 || from == crate::agent::CLIENT {
                        let now = Instant::now();
                        for e in m["edits"].as_array().into_iter().flatten() {
                            if let Some(a) = edited_node(e).and_then(|n| artboard_of(&self.doc, n))
                            {
                                self.working.insert(a, now);
                            }
                        }
                    }
                    self.changed();
                }
                Some(server::CURSOR_MOVE) => {
                    if let (Some(x), Some(y)) = (m["x"].as_f64(), m["y"].as_f64()) {
                        self.agent_cursor = Some(Pos2::new(x as f32, y as f32));
                    }
                }
                Some(server::USER_LEFT) => self.agent_cursor = None,
                _ => {}
            }
        }
    }

    /// An MCP agent's edits: they join the step on top while it's still at it. `at` is when they were made;
    /// a hidden window picks them up much later, all at once.
    fn push_agent_step(&mut self, mut inverse: Vec<Value>, at: u64) {
        match (&self.last_commit, self.undo.last_mut()) {
            (Some(Last::Agent(prev)), Some(step)) if at.saturating_sub(*prev) < AGENT_PAUSE_MS => {
                inverse.append(step); // newest first
                *step = inverse;
            }
            _ => self.undo.push(inverse),
        }
        self.redo.clear();
        self.last_commit = Some(Last::Agent(at));
    }

    pub fn changed(&mut self) {
        self.rev += 1;
        let doc = &self.doc;
        self.also.retain(|s| doc["nodes"].get(s).is_some());
        if self
            .selection
            .as_ref()
            .is_some_and(|s| self.doc["nodes"].get(s).is_none())
        {
            self.selection = self.also.pop();
        }
        if !self.doc["pages"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p["id"] == self.page.as_str())
        {
            self.page = self.doc["pages"][0]["id"]
                .as_str()
                .unwrap_or("")
                .to_string();
        }
    }

    /// Apply edits locally and on the server; returns the edits that undo them.
    /// `base` is the doc the inverse is computed against (the pre-gesture snapshot for drags).
    pub fn run(&mut self, srv: &server::App, base: Option<Value>, edits: &[Value]) -> Vec<Value> {
        let mut scratch = base.unwrap_or_else(|| self.doc.clone());
        let mut inverse: Vec<Value> = edits
            .iter()
            .map(|e| {
                let i = doc::invert(&scratch, e);
                doc::apply_edit(&mut scratch, e);
                i
            })
            .collect();
        inverse.reverse();
        for e in edits {
            doc::apply_edit(&mut self.doc, e);
        }
        srv.apply(&self.file, self.client, edits);
        self.changed();
        inverse
    }

    pub fn commit(&mut self, srv: &server::App, edits: Vec<Value>) {
        self.commit_from(srv, None, edits);
    }

    pub fn commit_from(&mut self, srv: &server::App, base: Option<Value>, edits: Vec<Value>) {
        if edits.is_empty() {
            return;
        }
        // Instances follow their main component in the same undo step.
        let edits = doc::with_component_sync(&self.doc, edits);
        // Gestures with their own snapshot (drags) are always their own step.
        let paths = base.is_none().then(|| edit_paths(&edits));
        let inv = self.run(srv, base, &edits);
        // The same paths again within a second: the step on top already restores what they held
        // before the first edit (inverses are snapshots of each path), so keep it as is.
        let repeat = matches!((&self.last_commit, &paths), (Some(Last::Mine(at, prev)), Some(p))
            if prev == p && at.elapsed() < COALESCE && !self.undo.is_empty());
        if !repeat {
            self.undo.push(inv);
        }
        self.redo.clear();
        self.last_commit = paths.map(|p| Last::Mine(Instant::now(), p));
    }

    pub fn chat(&self) -> &crate::agent::Chat {
        &self.chats[self.chat_i]
    }

    pub fn chat_mut(&mut self) -> &mut crate::agent::Chat {
        &mut self.chats[self.chat_i]
    }

    /// Whether any chat in this file has a turn running (one at a time, so each is one undo step).
    pub fn agent_busy(&self) -> bool {
        self.chats.iter().any(|c| c.busy)
    }

    /// Start a fresh chat (reusing the current one if it's still empty).
    pub fn new_chat(&mut self) {
        if !self.chat().log.is_empty() {
            self.chats.push(self.chat().fresh());
            self.chat_i = self.chats.len() - 1;
        }
    }

    /// Start an agent turn from the current chat's input; the conversation shows in the Agent tab.
    pub fn ask_agent(&mut self, srv: &server::App, wake: &server::Wake) {
        if self.agent_busy() || self.chat().input.trim().is_empty() {
            return;
        }
        self.agent_turn = Some((self.doc.clone(), vec![]));
        let file = self.file.clone();
        self.chat_mut().send(srv, wake, &file);
    }

    /// Pick up the agent's progress; when its turn ends, everything it changed becomes one undo step.
    pub fn poll_agent(&mut self, srv: &server::App) {
        let mut done = false;
        for c in &mut self.chats {
            done |= c.poll(); // every chat, not just the first that finished
        }
        if !done {
            return;
        }
        self.poll(srv); // edits applied before the turn ended are already queued
        let Some((base, edits)) = self.agent_turn.take() else {
            return;
        };
        if edits.is_empty() {
            return;
        }
        let mut scratch = base;
        let mut inverse: Vec<Value> = edits
            .iter()
            .map(|e| {
                let i = doc::invert(&scratch, e);
                doc::apply_edit(&mut scratch, e);
                i
            })
            .collect();
        inverse.reverse();
        self.undo.push(inverse);
        self.redo.clear();
        self.last_commit = None;
    }

    pub fn undo(&mut self, srv: &server::App) {
        if let Some(e) = self.undo.pop() {
            let r = self.run(srv, None, &e);
            self.redo.push(r);
            self.last_commit = None;
        }
    }

    pub fn redo(&mut self, srv: &server::App) {
        if let Some(e) = self.redo.pop() {
            let u = self.run(srv, None, &e);
            self.undo.push(u);
            self.last_commit = None;
        }
    }

    pub fn set_style(&mut self, srv: &server::App, id: &str, key: &str, value: Option<Value>) {
        if self.is_text(id) && rich::KEYS.contains(&key) {
            let marked = self.editing.as_ref().map_or(0..0, |e| e.marked());
            return self.set_text_style(srv, &[id.to_string()], marked, key, value);
        }
        let path = format!("/nodes/{id}/styles/{key}");
        let edit = match value {
            Some(v) => json!({ "type": "add", "path": path, "value": v }),
            None if self.doc.pointer(&path).is_some() => json!({ "type": "remove", "path": path }),
            None => return,
        };
        self.commit(srv, vec![edit]);
    }

    /// Styles the characters in `marked` of the text being edited, or whole layers if that's nothing.
    fn set_text_style(
        &mut self,
        srv: &server::App,
        ids: &[String],
        marked: std::ops::Range<usize>,
        key: &str,
        value: Option<Value>,
    ) {
        let mut edits = vec![];
        for id in ids {
            let was = &self.doc["nodes"][id.as_str()];
            let mut now = was.clone();
            let mut spans = rich::spans(was);
            let all = 0..rich::text(&spans).chars().count();
            if marked.is_empty() || marked == all || key == "lineHeight" {
                rich::style(&mut spans, all, &Default::default(), key, None);
                match &value {
                    Some(v) => now["styles"][key] = v.clone(),
                    None => {
                        now["styles"].as_object_mut().map(|s| s.remove(key));
                    }
                }
            } else {
                let layer = was["styles"].as_object().cloned().unwrap_or_default();
                rich::style(&mut spans, marked.clone(), &layer, key, value.clone());
            }
            rich::write(&mut now, spans);
            if self.editing.as_ref().is_some_and(|e| e.id == *id) {
                // Saved with the typing.
                self.doc["nodes"][id.as_str()] = now;
                self.rev += 1;
            } else {
                edits.extend(rich::edits(id, was, &now));
            }
        }
        self.commit(srv, edits);
    }

    /// Bold, italic or a line, on or off: for the selected characters or the word at the caret while a text is
    /// edited, else for the selected text layers.
    pub fn toggle_look(&mut self, srv: &server::App, t: rich::Toggle) {
        let (ids, marked) = match &self.editing {
            Some(e) => {
                let mut marked = e.marked();
                if marked.is_empty() {
                    let text = rich::text(&rich::spans(&self.doc["nodes"][&e.id]));
                    marked = word_at(&text.chars().collect::<Vec<_>>(), e.caret);
                }
                (vec![e.id.clone()], marked)
            }
            None => {
                let texts = self.selected().into_iter().filter(|id| self.is_text(id));
                (texts.collect(), 0..0)
            }
        };
        let Some(first) = ids.first() else { return };
        let (key, value) = rich::toggled(&self.text_styles(first, marked.start), t);
        if self.editing.is_none() || !marked.is_empty() {
            self.set_text_style(srv, &ids, marked, key, value);
        }
    }

    /// A text layer's styles as they are at character `at`.
    fn text_styles(&self, id: &str, at: usize) -> rich::Styles {
        let mut s = canvas::styles(&self.doc, id);
        s.extend(rich::styles_at(&rich::spans(&self.doc["nodes"][id]), at));
        s
    }

    /// The styles to show for `id`: those of the selected characters while it's edited.
    pub fn shown_styles(&self, id: &str) -> rich::Styles {
        match &self.editing {
            Some(e) if e.id == id && !e.marked().is_empty() => {
                self.text_styles(id, e.marked().start)
            }
            _ => canvas::styles(&self.doc, id),
        }
    }

    pub fn ensure_layout(&mut self) {
        let key = (self.rev, self.page.clone(), crate::fonts::count());
        if self.layout_key.as_ref() != Some(&key) {
            self.layout = canvas::layout_page(&self.doc, &self.page);
            self.layout_key = Some(key);
        }
    }

    /// Zoom around the middle of the canvas (keyboard / menu zoom).
    pub fn zoom_by(&mut self, factor: f32) {
        let mid = self.canvas_size / 2.0;
        if let Some(c) = &mut self.cam {
            zoom_at(c, mid, factor);
        }
    }

    pub fn selected(&self) -> Vec<String> {
        self.selection.iter().chain(&self.also).cloned().collect()
    }

    pub fn is_selected(&self, id: &str) -> bool {
        self.selection.as_deref() == Some(id) || self.also.iter().any(|a| a == id)
    }

    /// Replace the selection with one node (or nothing).
    pub fn select(&mut self, id: Option<String>) {
        if self.path_edit != id {
            self.path_edit = None;
        }
        self.selection = id;
        self.also.clear();
    }

    /// Shift+click: add or remove one node.
    pub fn toggle_selected(&mut self, id: String) {
        if self.selection.as_deref() == Some(id.as_str()) {
            self.selection = self.also.pop();
        } else if let Some(i) = self.also.iter().position(|a| *a == id) {
            self.also.remove(i);
        } else if self.selection.is_none() {
            self.selection = Some(id);
        } else {
            self.also.push(id);
        }
    }

    pub fn set_selected(&mut self, mut ids: Vec<String>) {
        self.selection = (!ids.is_empty()).then(|| ids.remove(0));
        self.also = ids;
    }

    pub fn is_text(&self, id: &str) -> bool {
        self.doc["nodes"][id]["textValue"].is_string()
    }

    pub fn is_root(&self, id: &str) -> bool {
        canvas::parent_of(&self.doc, id).as_deref() == Some(self.page.as_str())
    }

    /// Placed by its own left / top, not by its parent's layout.
    pub fn is_free(&self, id: &str) -> bool {
        let st = canvas::styles(&self.doc, id);
        self.is_root(id) || st.get("position").and_then(|v| v.as_str()) == Some("absolute")
    }

    /// Everything beside the selection in its frame, or every artboard. Not locked or hidden layers.
    pub fn select_all(&mut self) {
        let parent = self
            .selection
            .as_ref()
            .and_then(|s| canvas::parent_of(&self.doc, s))
            .unwrap_or(self.page.clone());
        let all = doc::children(&self.doc, &parent)
            .into_iter()
            .filter(|c| self.layout.rect(c).is_some() && self.doc["nodes"][c]["isLocked"] != true)
            .collect();
        self.path_edit = None;
        self.set_selected(all);
    }

    /// Where a layer is on the page. A hidden one isn't laid out: its own left / top inside its parent.
    fn world_rect(&self, id: &str) -> Rect {
        self.layout.rect(id).unwrap_or_else(|| {
            let st = canvas::styles(&self.doc, id);
            let px = |k: &str| st.get(k).and_then(canvas::num).unwrap_or(0.0);
            let parent = canvas::parent_of(&self.doc, id).filter(|p| *p != self.page);
            let base = parent.map_or(Pos2::ZERO, |p| self.world_rect(&p).min);
            Rect::from_min_size(
                base + Vec2::new(px("left"), px("top")),
                Vec2::new(px("width"), px("height")),
            )
        })
    }

    /// The selected layers `align` and the arrow keys can move.
    pub fn alignable(&self) -> Vec<String> {
        let mut ids = self.top_selected();
        ids.retain(|id| self.is_free(id));
        ids
    }

    /// Several layers line up with each other; one lines up with the frame it's in.
    pub fn align(&mut self, srv: &server::App, how: Align) {
        self.ensure_layout();
        let mut items: Vec<(String, Rect)> = self
            .alignable()
            .into_iter()
            .filter_map(|id| Some((id.clone(), self.layout.rect(&id)?)))
            .collect();
        let frame = match items.as_slice() {
            [] => None,
            [(id, _)] => canvas::parent_of(&self.doc, id).and_then(|p| self.layout.rect(&p)),
            all => all.iter().map(|i| i.1).reduce(|a, b| a.union(b)),
        };
        let Some(b) = frame else { return };
        let mut moves: Vec<(String, &str, f32)> = vec![];
        if matches!(how, Align::SpaceX | Align::SpaceY) {
            if items.len() < 3 {
                return;
            }
            let x = how == Align::SpaceX;
            let span = |r: &Rect| {
                if x {
                    (r.min.x, r.width())
                } else {
                    (r.min.y, r.height())
                }
            };
            items.sort_by(|a, b| span(&a.1).0.total_cmp(&span(&b.1).0));
            let (start, len) = span(&b);
            let used: f32 = items.iter().map(|i| span(&i.1).1).sum();
            let gap = (len - used) / (items.len() - 1) as f32;
            let mut at = start;
            for (id, r) in items {
                let (from, size) = span(&r);
                moves.push((id, if x { "left" } else { "top" }, at - from));
                at += size + gap;
            }
        } else {
            for (id, r) in items {
                let (key, by) = match how {
                    Align::Left => ("left", b.min.x - r.min.x),
                    Align::CenterX => ("left", b.center().x - r.center().x),
                    Align::Right => ("left", b.max.x - r.max.x),
                    Align::Top => ("top", b.min.y - r.min.y),
                    Align::CenterY => ("top", b.center().y - r.center().y),
                    _ => ("top", b.max.y - r.max.y),
                };
                moves.push((id, key, by));
            }
        }
        let edits = moves
            .into_iter()
            .filter(|m| m.2.abs() > 0.01)
            .map(|(id, key, by)| {
                let st = canvas::styles(&self.doc, &id);
                let at = st.get(key).and_then(canvas::num).unwrap_or_else(|| {
                    // No position of its own yet: where it is in its frame now.
                    let of = |id: &str| self.layout.rect(id).unwrap_or(Rect::ZERO).min;
                    let d = of(&id) - canvas::parent_of(&self.doc, &id).map_or(Pos2::ZERO, |p| of(&p));
                    if key == "left" { d.x } else { d.y }
                });
                json!({ "type": "add", "path": format!("/nodes/{id}/styles/{key}"), "value": (at + by).round() })
            })
            .collect();
        self.last_commit = None; // each alignment is its own undo step
        self.commit(srv, edits);
    }

    pub fn create(
        &mut self,
        srv: &server::App,
        parent: &str,
        component: &str,
        label: &str,
        styles: Value,
        text: Option<&str>,
    ) -> String {
        let id = self.new_id();
        let mut edits = doc::add_node_edits(&self.doc, &id, parent, component, styles, text);
        edits[0]["value"]["label"] = json!(label);
        self.commit(srv, edits);
        self.expanded.insert(parent.to_string());
        self.select(Some(id.clone()));
        id
    }

    /// End the Pen tool's path: a `Path` layer through the placed points, filled when `closed`.
    /// It lands in the frame under its first point (absolutely placed), else on the page.
    pub fn finish_pen(&mut self, srv: &server::App, closed: bool) {
        let pts = std::mem::take(&mut self.pen);
        if pts.len() < 2 {
            return;
        }
        // Bounds over anchors and handles: curves never leave their control polygon.
        let r = Rect::from_points(
            &pts.iter()
                .flat_map(|(p, h)| [*p, *p + *h, *p - *h])
                .collect::<Vec<_>>(),
        );
        let parent = self
            .layout
            .hit_path(&self.doc, pts[0].0)
            .into_iter()
            .rev()
            .find(|id| !self.is_text(id))
            .unwrap_or(self.page.clone());
        let inside = parent != self.page;
        let origin = if inside {
            self.layout.rect(&parent).map_or(Pos2::ZERO, |p| p.min)
        } else {
            Pos2::ZERO
        };
        let (w, h) = (r.width().max(1.0), r.height().max(1.0));
        let mut styles = json!({
            "left": (r.min.x - origin.x).round(), "top": (r.min.y - origin.y).round(),
            "width": w.round(), "height": h.round(),
            "stroke": if inside { "#000000" } else { "#FFFFFF" }, "strokeWidth": 1,
            "fill": if closed { "#D9D9D9" } else { "none" },
        });
        if inside {
            styles["position"] = json!("absolute");
        }
        let id = self.new_id();
        let mut edits = doc::add_node_edits(&self.doc, &id, &parent, "Path", styles, None);
        edits[0]["value"]["label"] = json!("Path");
        edits[0]["value"]["pathData"] = json!(crate::canvas::path_data(&pts, r.min, closed));
        edits[0]["value"]["viewBox"] = json!(format!(
            "0 0 {} {}",
            crate::editor::fmt_num(w),
            crate::editor::fmt_num(h)
        ));
        self.commit(srv, edits);
        self.expanded.insert(parent);
        self.select(Some(id));
        self.tool = Tool::Select;
    }

    /// The path's editable commands and how its viewBox maps onto the canvas (world = xf(min + p·k)).
    fn path_frame(
        &self,
        id: &str,
    ) -> Option<(Vec<crate::canvas::PathCmd>, Rect, Vec2, crate::canvas::Xf)> {
        let n = &self.doc["nodes"][id];
        let cmds = crate::canvas::path_cmds(n["pathData"].as_str()?)?;
        let r = self.layout.rect(id)?;
        let vb: Vec<f32> = n["viewBox"]
            .as_str()?
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        let (vw, vh) = match vb[..] {
            [_, _, w, h] if w > 0.0 && h > 0.0 => (w, h),
            _ => return None,
        };
        Some((
            cmds,
            r,
            Vec2::new(r.width() / vw, r.height() / vh),
            self.layout.xf(id),
        ))
    }

    /// A path's anchor points in world space (empty if its data isn't editable).
    pub fn path_anchors(&self, id: &str) -> Vec<Pos2> {
        let Some((cmds, r, k, xf)) = self.path_frame(id) else {
            return vec![];
        };
        cmds.iter()
            .filter_map(|c| c.pts.last())
            .map(|p| xf.apply(r.min + Vec2::new(p.x * k.x, p.y * k.y)))
            .collect()
    }

    /// Move a path's anchor `k` by `d` (world), then refit the layer's box and viewBox to the new shape.
    pub fn move_path_point(&mut self, srv: &server::App, id: &str, k: usize, d: Vec2) {
        let Some((mut cmds, _, s, xf)) = self.path_frame(id) else {
            return;
        };
        let lin = crate::canvas::Xf {
            e: 0.0,
            f: 0.0,
            ..xf
        }
        .inverse();
        let local = lin.apply(Pos2::ZERO + d).to_vec2();
        crate::canvas::move_anchor(&mut cmds, k, Vec2::new(local.x / s.x, local.y / s.y));
        let all: Vec<Pos2> = cmds.iter().flat_map(|c| c.pts.iter().copied()).collect();
        let bounds = Rect::from_points(&all);
        for c in &mut cmds {
            for p in &mut c.pts {
                *p -= bounds.min.to_vec2();
            }
        }
        let size = bounds.size().max(Vec2::splat(1.0));
        let path = format!("/nodes/{id}");
        let mut edits = vec![
            json!({ "type": "add", "path": format!("{path}/pathData"), "value": crate::canvas::write_cmds(&cmds) }),
            json!({ "type": "add", "path": format!("{path}/viewBox"),
                "value": format!("0 0 {} {}", crate::editor::fmt_num(size.x), crate::editor::fmt_num(size.y)) }),
            json!({ "type": "add", "path": format!("{path}/styles/width"), "value": (size.x * s.x).round() }),
            json!({ "type": "add", "path": format!("{path}/styles/height"), "value": (size.y * s.y).round() }),
        ];
        let st = crate::canvas::styles(&self.doc, id);
        if self.is_root(id) || st.get("position").and_then(|v| v.as_str()) == Some("absolute") {
            for (key, shift) in [("left", bounds.min.x * s.x), ("top", bounds.min.y * s.y)] {
                let v = st.get(key).and_then(crate::canvas::num).unwrap_or(0.0) + shift;
                edits.push(json!({ "type": "add", "path": format!("{path}/styles/{key}"), "value": v.round() }));
            }
        }
        self.commit(srv, edits);
    }

    pub fn delete_selected(&mut self, srv: &server::App) {
        let all = self.selected();
        self.select(None);
        let edits = all
            .iter()
            .flat_map(|s| doc::remove_node_edits(&self.doc, s))
            .collect();
        self.commit(srv, edits);
    }

    pub fn delete(&mut self, srv: &server::App, id: &str) {
        let edits = doc::remove_node_edits(&self.doc, id);
        self.commit(srv, edits);
    }

    /// Copy each selected subtree right after the original (artboards go beside them all).
    pub fn duplicate(&mut self, srv: &server::App) {
        let src = self.doc.clone();
        let ids = self.top_selected();
        let rects: Vec<Rect> = ids.iter().filter_map(|id| self.layout.rect(id)).collect();
        let all = rects.iter().copied().reduce(|a, b| a.union(b));
        let mut beside = all.map_or(0.0, |all| all.width() + 80.0);
        // Copies of artboards go beside them, past any that are in the way.
        let boards = doc::children(&src, &self.page);
        let boards: Vec<Rect> = boards.iter().filter_map(|b| self.layout.rect(b)).collect();
        while let Some(hit) = boards.iter().find(|b| {
            let at = |r: &Rect| r.translate(Vec2::new(beside, 0.0)).shrink(0.5);
            rects.iter().any(|r| at(r).intersects(**b))
        }) {
            beside = hit.right() + 80.0 - all.map_or(0.0, |a| a.left());
        }
        let (mut edits, mut copies) = (vec![], vec![]);
        for id in &ids {
            let Some(parent) = canvas::parent_of(&src, id) else {
                continue;
            };
            let sibs = doc::children(&src, &parent);
            let next = sibs.iter().skip_while(|s| *s != id).nth(1);
            let key = doc::key_between(
                self.sort_key(id).as_deref(),
                next.and_then(|n| self.sort_key(n)).as_deref(),
            );
            let first = edits.len();
            copies.push(self.copy_subtree(&src, id, &parent, key, &mut edits));
            if self.is_root(id) {
                let left = self.world_rect(id).left() + beside;
                edits[first]["value"]["styles"]["left"] = json!(left.round());
            }
        }
        self.commit(srv, edits);
        self.set_selected(copies);
    }

    pub fn copy_subtree(
        &mut self,
        src: &Value,
        id: &str,
        parent: &str,
        sort_key: String,
        edits: &mut Vec<Value>,
    ) -> String {
        doc::copy_subtree(src, id, parent, sort_key, &mut || self.new_id(), edits)
    }

    // ---------- context-menu operations ----------

    pub fn sort_key(&self, id: &str) -> Option<String> {
        self.doc["nodeRelationships"][id]
            .as_str()
            .and_then(|r| r.split_once(doc::SEP))
            .map(|r| r.1.to_string())
    }

    pub fn is_flex(&self, id: &str) -> bool {
        canvas::styles(&self.doc, id)
            .get("display")
            .and_then(|v| v.as_str())
            == Some("flex")
    }

    /// What `ids` snap to while moving or resizing: their siblings, and their parent unless it's the page.
    pub fn snap_targets(&self, ids: &[String]) -> Vec<Rect> {
        let Some(parent) = ids.first().and_then(|i| canvas::parent_of(&self.doc, i)) else {
            return vec![];
        };
        let mut out: Vec<Rect> = doc::children(&self.doc, &parent)
            .iter()
            .filter(|c| !ids.contains(c))
            .filter_map(|c| self.layout.rect(c))
            .collect();
        out.extend(self.layout.rect(&parent).filter(|_| parent != self.page));
        out
    }

    // ---------- theme tokens ----------

    /// Theme modes as (id, label); the first is the default. Empty when the file has none.
    pub fn modes(&self) -> Vec<(String, String)> {
        let modes = self.doc["theme"]["modes"].as_array().into_iter().flatten();
        modes
            .map(|m| {
                (
                    m["id"].as_str().unwrap_or("").to_string(),
                    m["label"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    }

    /// Set a token's value in `mode` (None = default), keeping plain-string color tokens plain when possible.
    pub fn set_token(&mut self, srv: &server::App, name: &str, mode: Option<&str>, value: String) {
        let path = format!("/theme/tokens/{name}");
        let edit = match (mode, &self.doc["theme"]["tokens"][name]) {
            (None, Value::String(_)) => json!({ "type": "add", "path": path, "value": value }),
            (None, _) => json!({ "type": "add", "path": format!("{path}/value"), "value": value }),
            (Some(m), Value::String(old)) => {
                json!({ "type": "add", "path": path, "value": { "type": "color", "value": old, "values": { m: value } } })
            }
            (Some(m), _) => {
                json!({ "type": "add", "path": format!("{path}/values/{m}"), "value": value })
            }
        };
        self.commit(srv, vec![edit]);
    }

    /// Rename a token and every `var(--old)` that uses it.
    pub fn rename_token(&mut self, srv: &server::App, old: &str, new: &str) {
        let new: String = new
            .trim()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        if new.is_empty() || self.doc["theme"]["tokens"].get(&new).is_some() {
            return;
        }
        let mut edits = vec![
            json!({ "type": "remove", "path": format!("/theme/tokens/{old}") }),
            json!({ "type": "add", "path": format!("/theme/tokens/{new}"), "value": self.doc["theme"]["tokens"][old] }),
        ];
        let (a, b) = (format!("var(--{old})"), format!("var(--{old},"));
        let renamed = |v: &Value| {
            let s = v.as_str().filter(|s| s.contains(&a) || s.contains(&b))?;
            Some(
                s.replace(&a, &format!("var(--{new})"))
                    .replace(&b, &format!("var(--{new},")),
            )
        };
        for (i, p) in self.doc["pages"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(s) = renamed(&p["canvasColor"]) {
                edits.push(
                    json!({ "type": "add", "path": format!("/pages/{i}/canvasColor"), "value": s }),
                );
            }
        }
        for (id, n) in self.doc["nodes"].as_object().into_iter().flatten() {
            for (k, v) in n["styles"].as_object().into_iter().flatten() {
                if let Some(s) = renamed(v) {
                    edits.push(json!({ "type": "add", "path": format!("/nodes/{id}/styles/{k}"), "value": s }));
                }
            }
            for (i, run) in n["spans"].as_array().into_iter().flatten().enumerate() {
                for (k, v) in run["styles"].as_object().into_iter().flatten() {
                    if let Some(s) = renamed(v) {
                        edits.push(json!({ "type": "add", "path": format!("/nodes/{id}/spans/{i}/styles/{k}"), "value": s }));
                    }
                }
            }
        }
        self.commit(srv, edits);
    }

    // ---------- components ----------

    pub fn is_component(&self, id: &str) -> bool {
        self.doc["nodes"][id]["isComponent"] == true
    }

    /// The root of the instance `id` belongs to (the topmost linked node above it), if any.
    pub fn instance_root(&self, id: &str) -> Option<String> {
        canvas::instance_root(&self.doc, id)
    }

    /// Select `id`, switching to its page first.
    pub fn reveal(&mut self, id: &str) {
        let mut page = id.to_string();
        while let Some(p) = canvas::parent_of(&self.doc, &page) {
            page = p;
        }
        if page != self.page {
            self.page = page;
            self.cam = None;
        }
        self.select(Some(id.to_string()));
    }

    /// Ctrl+Alt+K: make the selection a main component (several layers are grouped first).
    pub fn create_component(&mut self, srv: &server::App) {
        if self.top_selected().len() > 1 {
            self.wrap(srv, false);
        }
        let edits = self
            .top_selected()
            .iter()
            .filter(|id| !self.is_component(id) && self.instance_root(id).is_none())
            .map(|id| json!({ "type": "add", "path": format!("/nodes/{id}/isComponent"), "value": true }))
            .collect();
        self.commit(srv, edits);
    }

    /// Add an instance of `main` with its top-left at `at` (world): in the frame there, or on the canvas.
    pub fn place_instance(&mut self, srv: &server::App, main: &str, at: Pos2) {
        let path = self.layout.hit_path(&self.doc, at);
        // Never inside its own main (it would mirror itself) or inside another instance (that one owns its content).
        let ok = |id: &&String| {
            !self.is_text(id)
                && !doc::is_inside(&self.doc, main, id)
                && self.instance_root(id).is_none()
        };
        let parent = path
            .iter()
            .rev()
            .find(ok)
            .cloned()
            .unwrap_or(self.page.clone());
        let s = canvas::styles(&self.doc, main);
        let styles: Map<String, Value> = ["width", "height"]
            .iter()
            .filter_map(|k| Some((k.to_string(), s.get(*k)?.clone())))
            .collect();
        let node = json!({ "id": "i", "label": self.doc["nodes"][main]["label"], "component": "Frame", "componentId": main, "styles": styles });
        let clip =
            json!({ "roots": ["i"], "nodes": { "i": node }, "nodeRelationships": {}, "rects": {} });
        let after = doc::children(&self.doc, &parent)
            .last()
            .and_then(|k| self.sort_key(k));
        let (edits, new) = self.paste_edits(&clip, &parent, after, None, Some(at));
        self.commit(srv, edits);
        self.set_selected(new);
    }

    /// Drop the selected instance's overrides so it matches its main again.
    pub fn reset_overrides(&mut self, srv: &server::App) {
        let Some(root) = self.selection.as_ref().and_then(|s| self.instance_root(s)) else {
            return;
        };
        let edits = doc::subtree(&self.doc, &root)
            .iter()
            .filter(|n| self.doc["nodes"][n.as_str()].get("overrides").is_some())
            .map(|n| json!({ "type": "remove", "path": format!("/nodes/{n}/overrides") }))
            .collect();
        self.commit(srv, edits);
    }

    /// Ctrl+Alt+B: turn the selected instance into plain layers.
    pub fn detach_instance(&mut self, srv: &server::App) {
        let Some(root) = self.selection.as_ref().and_then(|s| self.instance_root(s)) else {
            return;
        };
        let mut edits = vec![];
        for n in doc::subtree(&self.doc, &root) {
            for k in ["componentId", "overrides"]
                .iter()
                .filter(|k| self.doc["nodes"][n.as_str()].get(**k).is_some())
            {
                edits.push(json!({ "type": "remove", "path": format!("/nodes/{n}/{k}") }));
            }
        }
        self.commit(srv, edits);
        self.select(Some(root));
    }

    /// Selected nodes without the ones whose ancestor is also selected, in layer order.
    pub fn top_selected(&self) -> Vec<String> {
        let sel = self.selected();
        let mut out: Vec<String> = sel
            .iter()
            .filter(|id| {
                let mut p = canvas::parent_of(&self.doc, id);
                while let Some(x) = p {
                    if sel.contains(&x) {
                        return false;
                    }
                    p = canvas::parent_of(&self.doc, &x);
                }
                true
            })
            .cloned()
            .collect();
        out.sort_by_key(|id| self.layout.index.get(id).copied().unwrap_or(usize::MAX));
        out
    }

    /// The selection as a self-contained mini file (nodes + relationships + world rects of the roots).
    pub fn clip(&self) -> Option<Value> {
        let roots = self.top_selected();
        (!roots.is_empty()).then(|| clip_of(&self.file, &self.doc, &roots, |r| self.world_rect(r)))
    }

    /// Edits that insert `clip` under `parent` between sort keys `after`/`before`.
    /// On the page or a non-flex frame the copies are placed freely: their top-left at `at` (world),
    /// else where they were plus an offset. In a flex frame they just join the flow.
    pub fn paste_edits(
        &mut self,
        clip: &Value,
        parent: &str,
        after: Option<String>,
        before: Option<String>,
        at: Option<Pos2>,
    ) -> (Vec<Value>, Vec<String>) {
        let roots: Vec<String> = clip["roots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str().map(String::from))
            .collect();
        let rect_of = |r: &str| {
            let v = &clip["rects"][r];
            Rect::from_min_size(
                Pos2::new(
                    v[0].as_f64().unwrap_or(0.0) as f32,
                    v[1].as_f64().unwrap_or(0.0) as f32,
                ),
                Vec2::new(
                    v[2].as_f64().unwrap_or(0.0) as f32,
                    v[3].as_f64().unwrap_or(0.0) as f32,
                ),
            )
        };
        let origin = roots.first().map(|r| rect_of(r).min).unwrap_or(Pos2::ZERO);
        let on_page = parent == self.page;
        let free = on_page || !self.is_flex(parent);
        let parent_min = if on_page {
            Pos2::ZERO
        } else {
            self.layout.rect(parent).map_or(Pos2::ZERO, |r| r.min)
        };
        let (mut edits, mut new) = (vec![], vec![]);
        let mut last = after;
        for r in &roots {
            let key = doc::key_between(last.as_deref(), before.as_deref());
            last = Some(key.clone());
            let first = edits.len();
            let nid = self.copy_subtree(clip, r, parent, key, &mut edits);
            let styles = &mut edits[first]["value"]["styles"];
            if !styles.is_object() {
                *styles = json!({});
            }
            let st = styles.as_object_mut().unwrap();
            if free {
                let p = at.map_or(rect_of(r).min + Vec2::splat(40.0), |a| {
                    a + (rect_of(r).min - origin)
                });
                let p = p - parent_min.to_vec2();
                st.insert("left".into(), json!(p.x.round()));
                st.insert("top".into(), json!(p.y.round()));
                if on_page {
                    st.remove("position");
                } else {
                    st.insert("position".into(), json!("absolute"));
                }
            } else {
                for k in ["position", "left", "top"] {
                    st.remove(k);
                }
            }
            new.push(nid);
        }
        (edits, new)
    }

    pub fn copy(&mut self) -> bool {
        let Some(c) = self.clip() else { return false };
        *CLIPBOARD.lock().unwrap() = Some(c);
        true
    }

    /// Place an image file (PNG, JPG or SVG) with its top-left at `at`. False if it isn't one.
    pub fn add_file(&mut self, srv: &server::App, path: &std::path::Path, at: Pos2) -> bool {
        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        let svg = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let label = path.file_stem().and_then(|s| s.to_str()).unwrap_or("SVG");
        if svg {
            self.add_svg(srv, &bytes, at, label)
        } else {
            self.add_image(srv, &bytes, at)
        }
    }

    /// Save a PNG/JPG as an asset of this file and add an image layer with its top-left at `at` (world),
    /// in the frame under that point or on the canvas. False if the bytes aren't a PNG/JPG.
    pub fn add_image(&mut self, srv: &server::App, bytes: &[u8], at: Pos2) -> bool {
        self.add_image_as(srv, bytes, at, 1.0, "Image")
    }

    /// An SVG file as an image layer: drawn at 2× for sharpness, placed at its own size.
    pub fn add_svg(&mut self, srv: &server::App, svg: &[u8], at: Pos2, label: &str) -> bool {
        let Ok(tree) = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()) else {
            return false;
        };
        let k = svg_scale(tree.size().width(), tree.size().height());
        let size = tree.size().to_int_size().scale_by(k);
        let Some(mut pixmap) =
            size.and_then(|s| resvg::tiny_skia::Pixmap::new(s.width(), s.height()))
        else {
            return false;
        };
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(k, k),
            &mut pixmap.as_mut(),
        );
        pixmap
            .encode_png()
            .is_ok_and(|png| self.add_image_as(srv, &png, at, 1.0 / k, label))
    }

    /// `scale`: layer size per image pixel (½ for a 2× raster).
    fn add_image_as(
        &mut self,
        srv: &server::App,
        bytes: &[u8],
        at: Pos2,
        scale: f32,
        label: &str,
    ) -> bool {
        let ext = match image::guess_format(bytes) {
            Ok(image::ImageFormat::Png) => "png",
            Ok(image::ImageFormat::Jpeg) => "jpg",
            _ => return false,
        };
        let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format();
        let Some((w, h)) = reader.ok().and_then(|r| r.into_dimensions().ok()) else {
            return false;
        };
        let Some(url) = server::save_asset(&self.file, bytes, ext) else {
            return false;
        };
        // Natural size, scaled down to fit 1600px.
        let k = (1600.0 / (w.max(h) as f32 * scale)).min(1.0) * scale;
        let styles = json!({ "width": (w as f32 * k).round(), "height": (h as f32 * k).round(),
            "backgroundImage": format!("url({url})"), "backgroundSize": "cover", "backgroundPosition": "center" });
        let node = json!({ "id": "img", "label": label, "component": "Frame", "styles": styles });
        self.paste_at(srv, &json!({ "roots": ["img"], "nodes": { "img": node }, "nodeRelationships": {}, "rects": {} }), at);
        true
    }

    /// Paste HTML (inline styles and/or Tailwind classes) as layers: into the selected frame (or a selected
    /// text's frame), else onto the canvas in view. False if it has no elements.
    pub fn paste_html(&mut self, srv: &server::App, text: &str) -> bool {
        let tree = crate::html::parse(text);
        if !tree
            .iter()
            .any(|h| matches!(h, crate::html::Html::El { .. }))
        {
            return false;
        }
        let parent = match self.selection.clone() {
            Some(s) if !self.is_text(&s) => s,
            Some(s) => canvas::parent_of(&self.doc, &s).unwrap_or(self.page.clone()),
            None => self.page.clone(),
        };
        let d = self.doc.clone();
        let (mut edits, roots) = crate::html::to_edits(
            &d,
            &tree,
            &parent,
            &mut || self.new_id(),
            &crate::tailwind::attrs_styles,
        );
        if parent == self.page {
            let mut at = self
                .screen_cam
                .zip(self.canvas_rect)
                .map_or(Pos2::ZERO, |(c, r)| c.world(r.center()));
            for r in &roots {
                if let Some(e) = edits
                    .iter_mut()
                    .find(|e| e["path"] == format!("/nodes/{r}"))
                {
                    e["value"]["styles"]["left"] = json!(at.x.round());
                    e["value"]["styles"]["top"] = json!(at.y.round());
                }
                at += Vec2::splat(40.0);
            }
        }
        self.commit(srv, edits);
        self.expanded.insert(parent);
        self.set_selected(roots);
        true
    }

    /// Paste where a click landed: into the frame under the pointer, else onto the canvas.
    pub fn paste_at(&mut self, srv: &server::App, clip: &Value, at: Pos2) {
        let path = self.layout.hit_path(&self.doc, at);
        let parent = path
            .iter()
            .rev()
            .find(|id| !self.is_text(id))
            .cloned()
            .unwrap_or(self.page.clone());
        let after = doc::children(&self.doc, &parent)
            .last()
            .and_then(|k| self.sort_key(k));
        let (edits, new) = self.paste_edits(clip, &parent, after, None, Some(at));
        self.commit(srv, edits);
        self.set_selected(new);
    }

    /// Ctrl+V: into the selected frame, after a selected text, or onto the canvas.
    pub fn paste(&mut self, srv: &server::App, clip: &Value) {
        let (parent, after, before) = match self.selection.clone() {
            Some(s) if !self.is_text(&s) => {
                let last = doc::children(&self.doc, &s)
                    .last()
                    .and_then(|k| self.sort_key(k));
                (s, last, None)
            }
            Some(s) => {
                let parent = canvas::parent_of(&self.doc, &s).unwrap_or(self.page.clone());
                let sibs = doc::children(&self.doc, &parent);
                let next = sibs
                    .iter()
                    .position(|x| *x == s)
                    .and_then(|i| sibs.get(i + 1))
                    .and_then(|k| self.sort_key(k));
                (parent, self.sort_key(&s), next)
            }
            None => {
                let page = self.page.clone();
                let last = doc::children(&self.doc, &page)
                    .last()
                    .and_then(|k| self.sort_key(k));
                (page, last, None)
            }
        };
        let (edits, new) = self.paste_edits(clip, &parent, after, before, None);
        self.commit(srv, edits);
        self.set_selected(new);
    }

    /// Replace each selected layer with the clipboard contents, in the same place.
    pub fn paste_replace(&mut self, srv: &server::App, clip: &Value) {
        let mut edits = vec![];
        let mut new = vec![];
        for s in self.top_selected() {
            let Some(parent) = canvas::parent_of(&self.doc, &s) else {
                continue;
            };
            let sibs = doc::children(&self.doc, &parent);
            let next = sibs
                .iter()
                .position(|x| *x == s)
                .and_then(|i| sibs.get(i + 1))
                .and_then(|k| self.sort_key(k));
            let at = self.layout.rect(&s).map(|r| r.min);
            let (e, n) = self.paste_edits(clip, &parent, self.sort_key(&s), next, at);
            edits.extend(e);
            edits.extend(doc::remove_node_edits(&self.doc, &s));
            new.extend(n);
        }
        self.commit(srv, edits);
        self.set_selected(new);
    }

    /// Bring to front = last among siblings (painted on top); send to back = first.
    pub fn restack(&mut self, srv: &server::App, front: bool) {
        let mut scratch = self.doc.clone();
        let mut edits = vec![];
        for id in self.top_selected() {
            let Some(parent) = canvas::parent_of(&scratch, &id) else {
                continue;
            };
            let sibs: Vec<String> = doc::children(&scratch, &parent)
                .into_iter()
                .filter(|s| *s != id)
                .collect();
            let key_of = |n: &str| {
                scratch["nodeRelationships"][n]
                    .as_str()
                    .and_then(|r| r.split_once(doc::SEP))
                    .map(|r| r.1.to_string())
            };
            let key = if front {
                doc::key_between(sibs.last().and_then(|s| key_of(s)).as_deref(), None)
            } else {
                doc::key_between(None, sibs.first().and_then(|s| key_of(s)).as_deref())
            };
            let e = json!({ "type": "add", "path": format!("/nodeRelationships/{id}"), "value": format!("{parent}{}{key}", doc::SEP) });
            doc::apply_edit(&mut scratch, &e);
            edits.push(e);
        }
        self.commit(srv, edits);
    }

    /// Wrap selected siblings in a new frame. `frame` = "Frame selection" (white fill), else a plain group.
    /// Free-positioned layers keep their place (absolute inside the wrapper); flex children keep the flow.
    pub fn wrap(&mut self, srv: &server::App, frame: bool) {
        let Some(primary) = self.selection.clone() else {
            return;
        };
        let Some(parent) = canvas::parent_of(&self.doc, &primary) else {
            return;
        };
        let sibs = doc::children(&self.doc, &parent);
        let ids: Vec<String> = sibs
            .iter()
            .filter(|s| self.is_selected(s))
            .cloned()
            .collect();
        let Some(first) = ids.first() else { return };
        let i = sibs.iter().position(|s| s == first).unwrap_or(0);
        let prev = i
            .checked_sub(1)
            .and_then(|j| sibs.get(j))
            .and_then(|k| self.sort_key(k));
        let wkey = doc::key_between(prev.as_deref(), self.sort_key(first).as_deref());
        let on_page = parent == self.page;
        let free = on_page || !self.is_flex(&parent);
        let bounds = ids
            .iter()
            .filter_map(|id| self.layout.rect(id))
            .reduce(|a, b| a.union(b))
            .unwrap_or_else(|| self.world_rect(first));
        let w = self.new_id();
        let mut styles = Map::new();
        if free {
            let base = if on_page {
                Pos2::ZERO
            } else {
                self.layout.rect(&parent).map_or(Pos2::ZERO, |r| r.min)
            };
            styles.insert("left".into(), json!((bounds.min.x - base.x).round()));
            styles.insert("top".into(), json!((bounds.min.y - base.y).round()));
            styles.insert("width".into(), json!(bounds.width().round()));
            styles.insert("height".into(), json!(bounds.height().round()));
            if !on_page {
                styles.insert("position".into(), json!("absolute"));
            }
            if !frame {
                styles.insert("overflow".into(), json!("visible"));
            }
        } else {
            let ps = canvas::styles(&self.doc, &parent);
            styles.insert("display".into(), json!("flex"));
            styles.insert(
                "flexDirection".into(),
                ps.get("flexDirection").cloned().unwrap_or(json!("row")),
            );
            if let Some(g) = ps.get("gap") {
                styles.insert("gap".into(), g.clone());
            }
        }
        if frame {
            styles.insert("background".into(), json!("#FFFFFF"));
        }
        let label = if frame { "Frame" } else { "Group" };
        let mut edits = vec![
            json!({ "type": "add", "path": format!("/nodes/{w}"), "value": { "id": w, "label": label, "component": "Frame", "styles": styles } }),
            json!({ "type": "add", "path": format!("/nodeRelationships/{w}"), "value": format!("{parent}{}{wkey}", doc::SEP) }),
        ];
        let mut last = None;
        for id in &ids {
            let k = doc::key_between(last.as_deref(), None);
            edits.push(json!({ "type": "add", "path": format!("/nodeRelationships/{id}"), "value": format!("{w}{}{k}", doc::SEP) }));
            last = Some(k);
            if free {
                let r = self.world_rect(id);
                for (k, v) in [
                    ("position", json!("absolute")),
                    ("left", json!((r.min.x - bounds.min.x).round())),
                    ("top", json!((r.min.y - bounds.min.y).round())),
                ] {
                    edits.push(json!({ "type": "add", "path": format!("/nodes/{id}/styles/{k}"), "value": v }));
                }
            }
        }
        self.commit(srv, edits);
        self.expanded.insert(w.clone());
        self.select(Some(w));
    }

    /// Move a frame's children up into its parent, in its place, then remove the frame.
    pub fn ungroup(&mut self, srv: &server::App) {
        let Some(w) = self.selection.clone().filter(|s| !self.is_text(s)) else {
            return;
        };
        let Some(parent) = canvas::parent_of(&self.doc, &w) else {
            return;
        };
        let kids = doc::children(&self.doc, &w);
        if kids.is_empty() {
            return;
        }
        let sibs = doc::children(&self.doc, &parent);
        let next = sibs
            .iter()
            .position(|x| *x == w)
            .and_then(|i| sibs.get(i + 1))
            .and_then(|k| self.sort_key(k));
        let on_page = parent == self.page;
        let parent_flex = !on_page && self.is_flex(&parent);
        let base = if on_page {
            Pos2::ZERO
        } else {
            self.layout.rect(&parent).map_or(Pos2::ZERO, |r| r.min)
        };
        let mut edits = vec![];
        let mut last = self.sort_key(&w);
        for k in &kids {
            let key = doc::key_between(last.as_deref(), next.as_deref());
            edits.push(json!({ "type": "add", "path": format!("/nodeRelationships/{k}"), "value": format!("{parent}{}{key}", doc::SEP) }));
            last = Some(key);
            let path = |p: &str| format!("/nodes/{k}/styles/{p}");
            let st = canvas::styles(&self.doc, k);
            if parent_flex {
                for p in ["position", "left", "top"]
                    .iter()
                    .filter(|p| st.contains_key(**p))
                {
                    edits.push(json!({ "type": "remove", "path": path(p) }));
                }
            } else {
                let r = self.world_rect(k);
                edits.push(json!({ "type": "add", "path": path("left"), "value": (r.min.x - base.x).round() }));
                edits.push(json!({ "type": "add", "path": path("top"), "value": (r.min.y - base.y).round() }));
                if on_page {
                    if st.contains_key("position") {
                        edits.push(json!({ "type": "remove", "path": path("position") }));
                    }
                } else {
                    edits.push(
                        json!({ "type": "add", "path": path("position"), "value": "absolute" }),
                    );
                }
            }
        }
        edits.push(json!({ "type": "remove", "path": format!("/nodes/{w}") }));
        edits.push(json!({ "type": "remove", "path": format!("/nodeRelationships/{w}") }));
        self.commit(srv, edits);
        self.set_selected(kids);
    }

    pub fn set_flex(&mut self, srv: &server::App, on: bool) {
        let mut edits = vec![];
        for id in self.selected().into_iter().filter(|s| !self.is_text(s)) {
            let path = |k: &str| format!("/nodes/{id}/styles/{k}");
            if on && !self.is_flex(&id) {
                edits.push(json!({ "type": "add", "path": path("display"), "value": "flex" }));
                if !canvas::styles(&self.doc, &id).contains_key("flexDirection") {
                    edits.push(
                        json!({ "type": "add", "path": path("flexDirection"), "value": "column" }),
                    );
                }
            } else if !on && self.is_flex(&id) {
                edits.push(json!({ "type": "remove", "path": path("display") }));
            }
        }
        self.commit(srv, edits);
    }
}

/// App-wide clipboard for layers. The system clipboard gets `clip_text` of it.
pub static CLIPBOARD: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

pub fn clipboard() -> Option<Value> {
    CLIPBOARD.lock().unwrap().clone()
}

fn clip_of(file: &str, doc: &Value, roots: &[String], rect: impl Fn(&str) -> Rect) -> Value {
    let (mut nodes, mut rels, mut rects) = (Map::new(), Map::new(), Map::new());
    let mut stack = roots.to_vec();
    while let Some(id) = stack.pop() {
        nodes.insert(id.clone(), doc["nodes"][id.as_str()].clone());
        if !roots.contains(&id) {
            rels.insert(id.clone(), doc["nodeRelationships"][id.as_str()].clone());
        }
        stack.extend(doc::children(doc, &id));
    }
    for r in roots {
        let rc = rect(r);
        rects.insert(
            r.clone(),
            json!([rc.min.x, rc.min.y, rc.width(), rc.height()]),
        );
    }
    json!({ "markerClip": 1, "fileId": file, "fileName": doc["name"], "roots": roots, "nodes": nodes,
        "nodeRelationships": rels, "rects": rects })
}

const CLIP_TEXT: &str = "Marker fileId ";

/// What other apps get when layers are copied: where they are, for an agent to look up with the MCP tools.
/// The whole design as JSON would fill its context.
pub fn clip_text(clip: &Value) -> String {
    let name = |v: &Value| {
        let words: Vec<&str> = v.as_str().unwrap_or("").split_whitespace().collect();
        words.join(" ").chars().take(60).collect::<String>()
    };
    let file = clip["fileId"].as_str().unwrap_or("");
    let mut out = format!(
        "{CLIP_TEXT}{file} \"{}\", nodeIds:",
        name(&clip["fileName"])
    );
    for id in clip["roots"].as_array().into_iter().flatten() {
        let id = id.as_str().unwrap_or("");
        out += &format!("\n{id} \"{}\"", name(&clip["nodes"][id]["label"]));
    }
    out
}

/// The layers `clip_text` wrote about: as they were when copied, or as they are now in their file if that copy
/// is gone (marker was restarted, or the text comes from a clipboard history).
pub fn clip_from_text(srv: &server::App, text: &str) -> Option<Value> {
    if let Some(c) = clipboard().filter(|c| clip_text(c) == text) {
        return Some(c);
    }
    let first = |line: &str| line.split_whitespace().next().unwrap_or("").to_string();
    let mut lines = text.strip_prefix(CLIP_TEXT)?.lines();
    let file = first(lines.next()?);
    if !server::valid_id(&file) || !srv.exists(&file) {
        return None;
    }
    let doc = srv.doc(&file);
    let mut roots: Vec<String> = lines.map(first).collect();
    roots.retain(|id| doc["nodes"][id.as_str()].is_object());
    let layout = crate::render::layout(&doc, roots.first()?);
    Some(clip_of(&file, &doc, &roots, |r| {
        layout.rect(r).unwrap_or(Rect::ZERO)
    }))
}

/// How much to scale an SVG when rasterizing it: 2× for sharpness, but no side past 8192 px, since a huge
/// viewBox would otherwise allocate gigabytes (or fail) on import.
fn svg_scale(w: f32, h: f32) -> f32 {
    (8192.0 / w.max(h).max(1.0)).min(2.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn huge_svgs_rasterize_at_a_capped_size() {
        assert_eq!(super::svg_scale(24.0, 24.0), 2.0);
        let k = super::svg_scale(100_000.0, 50.0);
        assert!(100_000.0 * k <= 8192.0, "{k}");
    }
}
