//! Several styles in one text layer. `textValue` is always the whole text; `spans` cuts it into runs with styles over
//! the layer's own. Spans that don't add up to the text are ignored, so anything that only knows `textValue` stays right.
use crate::canvas;
use serde_json::{Map, Value, json};
use std::ops::Range;

pub type Styles = Map<String, Value>;

/// What a run can have for itself; the rest belongs to the whole layer.
pub const KEYS: &[&str] = &[
    "color",
    "fontFamily",
    "fontSize",
    "fontStyle",
    "fontWeight",
    "letterSpacing",
    "lineHeight",
    "textDecoration",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub styles: Styles,
}

/// The runs of a text layer: one without styles when it has none.
pub fn spans(node: &Value) -> Vec<Span> {
    let text = node["textValue"].as_str().unwrap_or("");
    let list: Vec<Span> = node["spans"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| Span {
            text: s["text"].as_str().unwrap_or("").into(),
            styles: s["styles"].as_object().cloned().unwrap_or_default(),
        })
        .collect();
    let mut left = text;
    let fits = list.iter().all(|s| {
        left.strip_prefix(s.text.as_str())
            .inspect(|l| left = l)
            .is_some()
    });
    if !list.is_empty() && fits && left.is_empty() {
        return list;
    }
    vec![Span {
        text: text.into(),
        styles: Styles::new(),
    }]
}

pub fn text(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// Puts the runs in a node: the text, and `spans` if any run has styles.
pub fn write(node: &mut Value, spans: Vec<Span>) {
    node["textValue"] = json!(text(&spans));
    let mut out: Vec<Span> = vec![];
    for s in spans.into_iter().filter(|s| !s.text.is_empty()) {
        match out.last_mut() {
            Some(last) if last.styles == s.styles => last.text += &s.text,
            _ => out.push(s),
        }
    }
    if out.iter().any(|s| !s.styles.is_empty()) {
        let list = out
            .iter()
            .map(|s| json!({ "text": s.text, "styles": s.styles }));
        node["spans"] = list.collect();
    } else if let Some(n) = node.as_object_mut() {
        n.remove("spans");
    }
}

/// Edits that turn text layer `id` from `was` into `now`: its text, runs and styles.
pub fn edits(id: &str, was: &Value, now: &Value) -> Vec<Value> {
    let mut out = vec![];
    let mut field = |key: &str, a: Option<&Value>, b: Option<&Value>| {
        let path = format!("/nodes/{id}/{key}");
        match b {
            _ if a == b => {}
            Some(v) => out.push(json!({ "type": "add", "path": path, "value": v })),
            None => out.push(json!({ "type": "remove", "path": path })),
        }
    };
    for k in ["textValue", "spans"] {
        field(k, was.get(k), now.get(k));
    }
    for k in KEYS {
        let key = format!("styles/{k}");
        field(&key, was["styles"].get(k), now["styles"].get(k));
    }
    out
}

/// Cuts the runs so that one starts at character `at`; its index.
fn cut(spans: &mut Vec<Span>, at: usize) -> usize {
    let mut left = at;
    for i in 0..spans.len() {
        if left == 0 {
            return i;
        }
        let s = &mut spans[i];
        let n = s.text.chars().count();
        if left < n {
            let b = s.text.char_indices().nth(left).map_or(0, |(b, _)| b);
            let rest = Span {
                text: s.text.split_off(b),
                styles: s.styles.clone(),
            };
            spans.insert(i + 1, rest);
            return i + 1;
        }
        left -= n;
    }
    spans.len()
}

/// The style a run gets when `key` goes back to normal but the layer has another value.
fn plain(key: &str) -> Option<Value> {
    match key {
        "fontWeight" => Some(json!(400)),
        "fontStyle" => Some(json!("normal")),
        "fontFamily" => Some(json!("Inter")),
        "textDecoration" => Some(json!("none")),
        "letterSpacing" => Some(json!(0)),
        _ => None,
    }
}

/// Styles the characters in `range`. `layer` is the layer's own styles; None is the default value.
pub fn style(
    spans: &mut Vec<Span>,
    range: Range<usize>,
    layer: &Styles,
    key: &str,
    value: Option<Value>,
) {
    let value = value
        .or_else(|| plain(key).filter(|_| layer.contains_key(key)))
        .filter(|v| layer.get(key) != Some(v));
    let (from, to) = (cut(spans, range.start), cut(spans, range.end));
    for s in &mut spans[from..to] {
        match &value {
            Some(v) => s.styles.insert(key.into(), v.clone()),
            None => s.styles.remove(key),
        };
    }
}

/// The run styles at the first character of `range`.
pub fn styles_at(spans: &[Span], at: usize) -> Styles {
    let mut left = at;
    for s in spans {
        let n = s.text.chars().count();
        if left < n {
            return s.styles.clone();
        }
        left -= n;
    }
    spans.last().map(|s| s.styles.clone()).unwrap_or_default()
}

/// Puts `new` in place of the characters in `range`. It looks like what it replaces, or what's before it.
pub fn replace(spans: &mut Vec<Span>, range: Range<usize>, new: &str) {
    let like = if range.is_empty() {
        range.start.saturating_sub(1)
    } else {
        range.start
    };
    let styles = styles_at(spans, like);
    let from = cut(spans, range.start);
    let to = cut(spans, range.end);
    let new = Span {
        text: new.into(),
        styles,
    };
    spans.splice(from..to, [new]);
}

/// The runs with another text: words that stay keep their style.
pub fn retext(spans: &mut Vec<Span>, new: &str) {
    let word = |c: char| c.is_alphanumeric();
    let words = |t: &str| {
        let chars: Vec<char> = t.chars().collect();
        let words = chars.chunk_by(|a, b| word(*a) && word(*b));
        words.map(|w| w.iter().collect()).collect::<Vec<String>>()
    };
    let (a, b) = (words(&text(spans)), words(new));
    // The longest list of words both have, in order. ponytail: a text of thousands of words that's all different
    // keeps no styles; compare line by line if that comes up.
    let fits = a.len() * b.len() <= 4_000_000;
    let wide = b.len() + 1;
    let mut same = vec![0u32; if fits { (a.len() + 1) * wide } else { 0 }];
    if fits {
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                same[i * wide + j] = if a[i] == b[j] {
                    same[(i + 1) * wide + j + 1] + 1
                } else {
                    same[(i + 1) * wide + j].max(same[i * wide + j + 1])
                };
            }
        }
    }
    let (mut i, mut j, mut at) = (0, 0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            at += a[i].chars().count();
            (i, j) = (i + 1, j + 1);
            continue;
        }
        // Everything up to the next word that stays.
        let (mut gone, mut put) = (0, String::new());
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] && fits {
                break;
            }
            let drop = j == b.len()
                || i < a.len() && (!fits || same[(i + 1) * wide + j] >= same[i * wide + j + 1]);
            if drop {
                gone += a[i].chars().count();
                i += 1;
            } else {
                put += &b[j];
                j += 1;
            }
        }
        replace(spans, at..at + gone, &put);
        at += put.chars().count();
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Toggle {
    Bold,
    Italic,
    Underline,
    Strike,
}

/// The style that turns a look on, or off if the text has it.
pub fn toggled(s: &Styles, t: Toggle) -> (&'static str, Option<Value>) {
    let line = |word: &str| {
        let has = s.get("textDecoration").and_then(|v| v.as_str());
        let mut words: Vec<&str> = has.unwrap_or("").split_whitespace().collect();
        words.retain(|w| *w != "none");
        let had = words.len();
        words.retain(|w| *w != word);
        if words.len() == had {
            words.push(word);
        }
        (!words.is_empty()).then(|| json!(words.join(" ")))
    };
    match t {
        Toggle::Bold => ("fontWeight", (canvas::weight(s) < 600).then(|| json!(700))),
        Toggle::Italic => ("fontStyle", (!canvas::italic(s)).then(|| json!("italic"))),
        Toggle::Underline => ("textDecoration", line("underline")),
        Toggle::Strike => ("textDecoration", line("line-through")),
    }
}

/// A layer's styles and runs for HTML. A line under the whole text would also be under words that turn it off
/// in CSS, so then each run brings its own.
pub fn for_html(node: &Value) -> (Styles, Vec<Span>) {
    let mut layer = node["styles"].as_object().cloned().unwrap_or_default();
    let mut spans = spans(node);
    let key = "textDecoration";
    if spans.iter().any(|s| s.styles.contains_key(key))
        && let Some(line) = layer.remove(key)
    {
        for s in &mut spans {
            s.styles.entry(key).or_insert(line.clone());
        }
    }
    (layer, spans)
}

/// The runs as markup: `attrs` writes a run's styles, `text` its words.
pub fn markup(
    spans: &[Span],
    attrs: impl Fn(&Styles) -> String,
    text: impl Fn(&str) -> String,
) -> String {
    let one = |s: &Span| match s.styles.is_empty() {
        true => text(&s.text),
        false => format!("<span{}>{}</span>", attrs(&s.styles), text(&s.text)),
    };
    spans.iter().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_their_style_as_the_text_changes() {
        let mut n = json!({ "textValue": "Big sale today", "styles": { "fontWeight": 700 } });
        let layer = n["styles"].as_object().unwrap().clone();
        let mut s = spans(&n);
        style(&mut s, 4..8, &layer, "color", Some(json!("red")));
        style(&mut s, 4..8, &layer, "fontWeight", None);
        write(&mut n, s);
        let red = json!({ "color": "red", "fontWeight": 400 });
        let look = |n: &Value| {
            let of = |s: Span| (s.text, !s.styles.is_empty());
            spans(n).into_iter().map(of).collect::<Vec<_>>()
        };
        assert_eq!(n["spans"][1], json!({ "text": "sale", "styles": red }));

        let mut s = spans(&n);
        retext(&mut s, "Big party today");
        write(&mut n, s);
        let want = |a: &str, b: &str, c: &str| {
            vec![(a.into(), false), (b.into(), true), (c.into(), false)]
        };
        assert_eq!(look(&n), want("Big ", "party", " today"));
        // Two places at once: what's between them stays.
        let mut s = spans(&n);
        retext(&mut s, "Our party today only");
        write(&mut n, s);
        assert_eq!(look(&n), want("Our ", "party", " today only"));
        let mut s = spans(&n);
        retext(&mut s, "Big party today");
        write(&mut n, s);
        assert_eq!(look(&n), want("Big ", "party", " today"));
        // Typed right after a word, and é is one character.
        let mut s = spans(&n);
        replace(&mut s, 9..9, "é!");
        write(&mut n, s);
        assert_eq!(look(&n), want("Big ", "partyé!", " today"));
        let mut s = spans(&n);
        for key in ["color", "fontWeight"] {
            style(&mut s, 0..17, &layer, key, layer.get(key).cloned());
        }
        write(&mut n, s);
        assert!(n.get("spans").is_none(), "{n}");
        // Changed by something that doesn't know about spans.
        n["spans"] = json!([{ "text": "old", "styles": { "color": "red" } }]);
        assert_eq!(look(&n), [("Big partyé! today".to_string(), false)]);
    }
}
