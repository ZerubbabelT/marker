//! A small HTML reader for MCP `write_html` and pasting HTML: elements with inline `style`, text and `<img>`
//! become nodes. Not a browser: no style sheets or scripts, and only the common entities.
use crate::doc;
use crate::rich::{self, Span, Styles};
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, PartialEq)]
pub enum Html {
    El {
        tag: String,
        attrs: Vec<(String, String)>,
        kids: Vec<Html>,
    },
    Text(String),
}

/// An element still open while parsing: tag, attributes, children so far.
type Open = (String, Vec<(String, String)>, Vec<Html>);
/// Turns an element's attributes into styles.
pub type StylesOf<'a> = &'a dyn Fn(&[(String, String)]) -> Map<String, Value>;

const VOID: &[&str] = &[
    "img", "br", "hr", "input", "meta", "link", "source", "area", "col", "wbr",
];
const INLINE: &[&str] = &[
    "span", "b", "strong", "i", "em", "a", "small", "code", "u", "s", "mark", "label", "br",
];
/// Text styles children inherit, like CSS.
pub const INHERITED: &[&str] = &[
    "color",
    "fontSize",
    "fontWeight",
    "fontFamily",
    "fontStyle",
    "textDecoration",
    "lineHeight",
    "letterSpacing",
    "textAlign",
    "textTransform",
];

fn decode(s: &str) -> String {
    s.replace("&nbsp;", "\u{a0}")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Parse a fragment into a forest of elements and text.
pub fn parse(s: &str) -> Vec<Html> {
    let mut stack: Vec<Open> = vec![(String::new(), vec![], vec![])];
    let close = |stack: &mut Vec<Open>| {
        let (tag, attrs, kids) = stack.pop().unwrap();
        stack
            .last_mut()
            .unwrap()
            .2
            .push(Html::El { tag, attrs, kids });
    };
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if let Some(r) = rest.strip_prefix("<!--") {
            i += 4 + r.find("-->").map_or(r.len(), |e| e + 3);
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>').unwrap_or(r.len());
            let tag = r[..end].trim().to_ascii_lowercase();
            if let Some(pos) = stack
                .iter()
                .rposition(|(t, _, _)| *t == tag)
                .filter(|&p| p > 0)
            {
                while stack.len() > pos {
                    close(&mut stack);
                }
            }
            i += 2 + end + 1;
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            i += rest.find('>').map_or(rest.len(), |e| e + 1);
        } else if rest.starts_with('<') && rest[1..].starts_with(|c: char| c.is_ascii_alphabetic())
        {
            // <tag attr="v" attr2='v' attr3=v flag>
            let b = rest.as_bytes();
            let mut j = 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-') {
                j += 1;
            }
            let tag = rest[1..j].to_ascii_lowercase();
            let mut attrs = vec![];
            let mut self_closing = false;
            loop {
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                match b.get(j) {
                    None => break,
                    Some(b'>') => {
                        j += 1;
                        break;
                    }
                    Some(b'/') => {
                        self_closing = true;
                        j += 1;
                        continue;
                    }
                    _ => {}
                }
                let start = j;
                while j < b.len()
                    && !b[j].is_ascii_whitespace()
                    && !matches!(b[j], b'=' | b'>' | b'/')
                {
                    j += 1;
                }
                let name = rest[start..j].to_ascii_lowercase();
                let mut value = String::new();
                if b.get(j) == Some(&b'=') {
                    j += 1;
                    match b.get(j) {
                        Some(&q @ (b'"' | b'\'')) => {
                            let end = rest[j + 1..]
                                .find(q as char)
                                .map_or(rest.len(), |e| j + 1 + e);
                            value = decode(&rest[j + 1..end]);
                            j = end + 1;
                        }
                        _ => {
                            let start = j;
                            while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'>' {
                                j += 1;
                            }
                            value = decode(&rest[start..j]);
                        }
                    }
                }
                if name.is_empty() {
                    j += 1;
                } else {
                    attrs.push((name, value));
                }
            }
            i += j.min(rest.len());
            if tag == "svg" && !self_closing {
                // As it's written: names in there are case-sensitive, and it's kept as one drawing.
                let start = s.len() - rest.len();
                let len = rest
                    .find("</svg>")
                    .map_or(rest.len(), |e| e + "</svg>".len());
                let kids = vec![Html::Text(s[start..start + len].into())];
                stack
                    .last_mut()
                    .unwrap()
                    .2
                    .push(Html::El { tag, attrs, kids });
                i = start + len;
                continue;
            }
            if matches!(tag.as_str(), "script" | "style") {
                let end = format!("</{tag}");
                i += s[i..]
                    .to_ascii_lowercase()
                    .find(&end)
                    .map_or(s.len() - i, |e| {
                        e + s[i + e..].find('>').map_or(0, |g| g + 1)
                    });
                continue;
            }
            stack.push((tag.clone(), attrs, vec![]));
            if self_closing || VOID.contains(&tag.as_str()) {
                close(&mut stack);
            }
        } else {
            let first = rest.chars().next().map_or(1, char::len_utf8);
            let end = rest[first..].find('<').map_or(rest.len(), |e| e + first);
            stack
                .last_mut()
                .unwrap()
                .2
                .push(Html::Text(decode(&rest[..end])));
            i += end;
        }
    }
    while stack.len() > 1 {
        close(&mut stack);
    }
    stack.pop().unwrap().2
}

/// `style="font-size: 16px; background-color: #fff"` → camelCase styles; plain and px numbers become numbers.
pub fn css_styles(css: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for decl in crate::canvas::split_top(css, |c| c == ';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim().trim_end_matches("!important").trim());
        if k.is_empty() || v.is_empty() || k.starts_with('-') {
            continue;
        }
        let mut key = String::new();
        let mut up = false;
        for c in k.chars() {
            if c == '-' {
                up = true;
            } else {
                key.push(if up { c.to_ascii_uppercase() } else { c });
                up = false;
            }
        }
        out.insert(key.clone(), value(&key, v));
    }
    out
}

/// A CSS value as the doc stores it: numbers for plain numbers and px lengths (px only where px is the unit).
pub fn value(key: &str, v: &str) -> Value {
    // Nothing here has a root font size, so a rem is a browser's 16px.
    let rem = |w: &str| Some(w.strip_suffix("rem")?.parse::<f64>().ok()? * 16.0);
    let px: Vec<String> = v
        .split(' ')
        .map(|w| rem(w).map_or(w.into(), |n| format!("{n}px")))
        .collect();
    let v = px.join(" ");
    let v = v.as_str();
    let unitless = doc::UNITLESS.contains(&key);
    let n = if unitless {
        v.parse::<f64>().ok()
    } else {
        v.strip_suffix("px").unwrap_or(v).trim().parse::<f64>().ok()
    };
    n.filter(|n| n.is_finite())
        .map_or_else(|| json!(v), |n| json!(n))
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Whether anything in here is more than words in another style: a box of its own, or a layer with a name.
fn boxed(kids: &[Html], styles_of: StylesOf) -> bool {
    let text = |k: &String| INHERITED.contains(&k.as_str());
    kids.iter().any(|k| {
        matches!(k, Html::El { attrs, kids, .. } if attr(attrs, "data-label").is_some()
            || !styles_of(attrs).keys().all(text) || boxed(kids, styles_of))
    })
}

/// What an element's tag alone does to its text.
fn tag_style(tag: &str) -> Option<(&'static str, Value)> {
    match tag {
        "b" | "strong" => Some(("fontWeight", json!(700))),
        "i" | "em" => Some(("fontStyle", json!("italic"))),
        "u" => Some(("textDecoration", json!("underline"))),
        "s" => Some(("textDecoration", json!("line-through"))),
        _ => None,
    }
}

fn is_blank(h: &Html) -> bool {
    matches!(h, Html::Text(t) if t.trim().is_empty())
}

fn is_flex(s: &Map<String, Value>) -> bool {
    matches!(
        s.get("display").and_then(|v| v.as_str()),
        Some("flex" | "grid")
    )
}

/// How a browser lays out what our boxes have no word for: `inline-flex` and `inline-grid`, a button's centred label, and
/// inline boxes side by side (a badge, then a name), which become a row.
fn flex_like_a_browser(
    tag: &str,
    kids: &[Html],
    s: &mut Map<String, Value>,
    align: Option<&Value>,
    styles_of: StylesOf,
) {
    for kind in ["flex", "grid"] {
        if s.get("display") == Some(&json!(format!("inline-{kind}"))) {
            s.insert("display".into(), json!(kind));
        }
    }
    if tag == "button" && !is_flex(s) && s.get("display") != Some(&json!("none")) {
        for (k, v) in [
            ("display", "flex"),
            ("alignItems", "center"),
            ("justifyContent", "center"),
        ] {
            s.insert(k.into(), json!(v));
        }
        s.entry("textAlign").or_insert(json!("center"));
    }
    // ponytail: a box inside a sentence keeps only its text styles, as splitting would break the sentence's lines.
    let only_elements = kids
        .iter()
        .all(|k| is_blank(k) || matches!(k, Html::El { .. }));
    if is_flex(s)
        || inline_text(kids, styles_of).is_none()
        || !only_elements
        || !boxed(kids, styles_of)
    {
        return;
    }
    let blocks = kids.iter().any(|k| {
        matches!(k, Html::El { attrs, .. } if styles_of(attrs).get("display").is_some_and(|d| d == "block" || d == "flex" || d == "grid"))
    });
    s.insert("display".into(), json!("flex"));
    let align = s.get("textAlign").or(align).and_then(|v| v.as_str());
    let side = match align {
        Some("center") => "center",
        Some("right" | "end") => "flex-end",
        _ => "flex-start",
    };
    let br = |k: &Html| matches!(k, Html::El { tag, .. } if tag == "br");
    let mut set = |k: &str, v: Value| {
        s.entry(k).or_insert(v);
    };
    if blocks || kids.iter().any(br) {
        set("flexDirection", json!("column"));
        if !blocks {
            set("alignItems", json!(side));
        }
    } else {
        set("flexWrap", json!("wrap"));
        set("alignItems", json!("baseline"));
        set("justifyContent", json!(side));
        // The space between two words.
        let mut inner = kids
            .iter()
            .skip_while(|k| is_blank(k))
            .skip_while(|k| !is_blank(k));
        if inner.any(|k| !is_blank(k)) {
            set("columnGap", json!(4));
        }
    }
}

/// Text of an element whose content is only text and inline elements, with whitespace collapsed like HTML.
/// Each run comes with the styles its elements give it.
fn inline_text(kids: &[Html], styles_of: StylesOf) -> Option<Vec<Span>> {
    const BR: char = '\u{b}'; // so it isn't collapsed with the source's own line breaks
    fn raw(kids: &[Html], styles: &Styles, of: StylesOf, out: &mut Vec<Span>) -> Option<()> {
        for k in kids {
            let text = match k {
                Html::Text(t) => t.clone(),
                Html::El { tag, .. } if tag == "br" => BR.into(),
                Html::El { tag, attrs, kids } if INLINE.contains(&tag.as_str()) => {
                    let mut own = of(attrs);
                    if let Some((k, v)) = tag_style(tag) {
                        own.entry(k).or_insert(v);
                    }
                    // Lines add up: crossed out inside underlined is both.
                    let line = |s: &Styles| Some(s.get("textDecoration")?.as_str()?.to_string());
                    if let (Some(a), Some(b)) = (line(styles), line(&own))
                        && b != "none"
                        && !a.contains(&b)
                    {
                        own.insert("textDecoration".into(), json!(format!("{a} {b}")));
                    }
                    let mut all = styles.clone();
                    all.extend(own);
                    raw(kids, &all, of, out)?;
                    continue;
                }
                Html::El { .. } => return None,
            };
            out.push(Span {
                text,
                styles: styles.clone(),
            });
        }
        Some(())
    }
    let mut spans = vec![];
    raw(kids, &Styles::new(), styles_of, &mut spans)?;
    // A space counts once there's a word after it in the same line; it belongs where it was written.
    let (mut out, mut space, mut start) = (vec![String::new(); spans.len()], None, true);
    let mut breaks = 0;
    for (i, s) in spans.iter().enumerate() {
        for c in s.text.chars() {
            if c == BR {
                (space, start, breaks) = (None, true, breaks + 1);
            } else if c.is_whitespace() {
                if !start && space.is_none() {
                    space = Some(i);
                }
            } else {
                if let Some(at) = space.take() {
                    out[at].push(' ');
                }
                // Not before the first word.
                if out.iter().any(|o| !o.is_empty()) {
                    out[i].extend(std::iter::repeat_n('\n', breaks));
                }
                (start, breaks) = (false, 0);
                out[i].push(c);
            }
        }
    }
    let spans = spans.into_iter().zip(out);
    let spans = spans.map(|(s, text)| Span { text, ..s });
    Some(spans.filter(|s| !s.text.is_empty()).collect())
}

/// Edits that add `html` under `parent`, appended after its last child. `styles_of` turns an element's attributes into
/// styles (inline CSS, plus Tailwind classes for pasted markup). Returns the edits and the new root ids.
pub fn to_edits(
    d: &Value,
    html: &[Html],
    parent: &str,
    new_id: &mut dyn FnMut() -> String,
    styles_of: StylesOf,
) -> (Vec<Value>, Vec<String>) {
    let mut edits = vec![];
    let last = doc::children(d, parent).last().and_then(|c| {
        d["nodeRelationships"][c]
            .as_str()?
            .split_once(doc::SEP)
            .map(|r| r.1.to_string())
    });
    // Text styles set around the new layers count for them too.
    let mut around = Map::new();
    let mut at = Some(parent.to_string());
    while let Some(id) = at {
        for k in INHERITED {
            if let Some(v) = d["nodes"][&id]["styles"].get(*k).filter(|v| !v.is_null()) {
                around.entry(*k).or_insert(v.clone());
            }
        }
        at = crate::canvas::parent_of(d, &id);
    }
    let mut key = last;
    let mut roots = vec![];
    for h in html {
        let k = doc::key_between(key.as_deref(), None);
        if let Some(id) = build(h, parent, &k, &around, new_id, styles_of, &mut edits) {
            // The outermost layers keep theirs, for what's added to them later.
            let of_text = styles_of(match h {
                Html::El { attrs, .. } => attrs,
                Html::Text(_) => &[],
            });
            let path = format!("/nodes/{id}");
            if let Some(e) = edits.iter_mut().find(|e| e["path"] == path) {
                for (k, v) in of_text {
                    if INHERITED.contains(&k.as_str()) && e["value"]["textValue"].is_null() {
                        e["value"]["styles"][k] = v;
                    }
                }
            }
            roots.push(id);
            key = Some(k);
        }
    }
    (edits, roots)
}

fn build(
    h: &Html,
    parent: &str,
    key: &str,
    inherit: &Map<String, Value>,
    new_id: &mut dyn FnMut() -> String,
    styles_of: StylesOf,
    edits: &mut Vec<Value>,
) -> Option<String> {
    let (tag, attrs, kids, mut spans) = match h {
        Html::Text(t) => {
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            let one = |text| Span {
                text,
                ..Default::default()
            };
            let t = Some(t).filter(|t| !t.is_empty())?;
            ("", &[][..], &[][..], vec![one(t)])
        }
        Html::El { tag, .. } if tag == "br" => return None,
        Html::El { tag, attrs, kids } => (
            tag.as_str(),
            &attrs[..],
            &kids[..],
            Some(&kids[..])
                .filter(|_| tag != "svg")
                .and_then(|k| inline_text(k, styles_of))
                .unwrap_or_default(),
        ),
    };
    let mut styles = styles_of(attrs);
    if let Some((k, v)) = tag_style(tag) {
        styles.entry(k).or_insert(v);
    }
    flex_like_a_browser(tag, kids, &mut styles, inherit.get("textAlign"), styles_of);
    let mut node = json!({ "id": "", "component": "Frame" });
    let id = new_id();
    node["id"] = json!(id);
    let is_text =
        !matches!(h, Html::El { .. }) || (tag != "img" && !spans.is_empty() && !is_flex(&styles));
    if tag == "img" {
        let src = attr(attrs, "src").unwrap_or("");
        styles.insert("backgroundImage".into(), json!(format!("url({src})")));
        let fit = styles
            .remove("objectFit")
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or("cover".into());
        styles.insert("backgroundSize".into(), json!(fit));
        if let Some(at) = styles.remove("objectPosition") {
            styles.insert("backgroundPosition".into(), at);
        }
        for k in ["width", "height"] {
            if let Some(v) = attr(attrs, k).filter(|_| !styles.contains_key(k)) {
                styles.insert(k.into(), value(k, v));
            }
        }
    }
    if let ("svg", [Html::Text(markup)]) = (tag, kids) {
        let color = inherit.get("color").and_then(|v| v.as_str());
        crate::images::drawing(markup, attrs, &mut styles, color);
    }
    // A picture with a size keeps it in a tight row, as in a browser.
    if matches!(tag, "img" | "svg") && crate::images::fixed(&styles, "width") {
        styles.entry("flexShrink").or_insert(json!(0));
    }
    let kids = if tag == "svg" { &[] } else { kids };
    let mut passed = inherit.clone();
    for k in INHERITED {
        if let Some(v) = styles.get(*k) {
            passed.insert(k.to_string(), v.clone());
        }
    }
    if is_text {
        for (k, v) in inherit {
            styles.entry(k.clone()).or_insert(v.clone());
        }
        let case = styles.remove("textTransform");
        for s in &mut spans {
            let own = s.styles.remove("textTransform");
            match own.as_ref().or(case.as_ref()).and_then(|v| v.as_str()) {
                Some("uppercase") => s.text = s.text.to_uppercase(),
                Some("lowercase") => s.text = s.text.to_lowercase(),
                _ => {}
            }
            // "1.5em" and "80%" are of the text around it.
            let size = s.styles.get("fontSize").and_then(|v| v.as_str());
            let times = size.and_then(|v| {
                let em = v.strip_suffix("em").and_then(|n| n.parse::<f64>().ok());
                em.or_else(|| Some(v.strip_suffix('%')?.parse::<f64>().ok()? / 100.0))
            });
            if let Some(times) = times {
                let around = styles.get("fontSize").and_then(crate::canvas::num);
                let px = times * f64::from(around.unwrap_or(16.0));
                s.styles.insert("fontSize".into(), json!(px));
            }
            s.styles.retain(|k, v| {
                rich::KEYS.contains(&k.as_str()) && styles.get(k.as_str()) != Some(v)
            });
        }
        node["component"] = json!("Text");
        rich::write(&mut node, std::mem::take(&mut spans));
    } else {
        // Text styles only apply to text nodes.
        for k in INHERITED {
            styles.remove(*k);
        }
    }
    let label = attr(attrs, "data-label")
        .or(attr(attrs, "aria-label"))
        .or(attr(attrs, "alt"))
        .map(String::from)
        .unwrap_or_else(|| match () {
            _ if is_text => node["textValue"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(32)
                .collect(),
            _ if tag == "img" => "Image".into(),
            _ if tag == "svg" => match crate::canvas::num(&styles["width"]) {
                Some(w) if w <= 48.0 => "Icon".into(),
                _ => "Drawing".into(),
            },
            _ => "Frame".into(),
        });
    node["label"] = json!(label);
    node["styles"] = Value::Object(styles);
    edits.push(json!({ "type": "add", "path": format!("/nodes/{id}"), "value": node }));
    edits.push(json!({ "type": "add", "path": format!("/nodeRelationships/{id}"), "value": format!("{parent}{}{key}", doc::SEP) }));
    if !is_text {
        // A button's words are one label, however they're marked up.
        let one = tag == "button" && !spans.is_empty() && !boxed(kids, styles_of);
        let label = [Html::El {
            tag: "span".into(),
            attrs: vec![],
            kids: if one { kids.to_vec() } else { vec![] },
        }];
        let kids = if one { &label[..] } else { kids };
        let mut last: Option<String> = None;
        for k in kids {
            let key = doc::key_between(last.as_deref(), None);
            if build(k, &id, &key, &passed, new_id, styles_of, edits).is_some() {
                last = Some(key);
            }
        }
    }
    Some(id)
}

/// Inline `style` only (MCP `write_html`).
pub fn inline_styles(attrs: &[(String, String)]) -> Map<String, Value> {
    attr(attrs, "style").map(css_styles).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_markup() {
        let h = parse(
            r#"<!doctype html><div class="a" style='color: red'>Hi &amp; <b>bye</b><br/><img src=x.png alt="X"></div><!-- c --><script>no()</script>tail"#,
        );
        assert_eq!(h.len(), 2);
        let Html::El { tag, attrs, kids } = &h[0] else {
            panic!()
        };
        assert_eq!((tag.as_str(), attrs.len(), kids.len()), ("div", 2, 4));
        assert_eq!(kids[0], Html::Text("Hi & ".into()));
        assert_eq!(h[1], Html::Text("tail".into()));
        assert_eq!(
            parse("<p>é ü</p>"),
            [Html::El {
                tag: "p".into(),
                attrs: vec![],
                kids: vec![Html::Text("é ü".into())]
            }]
        );
        assert_eq!(css_styles("font-size: 16px; line-height: 24px; opacity:.5; padding: 8px 16px; -webkit-x: 1"),
            *json!({ "fontSize": 16.0, "lineHeight": "24px", "opacity": 0.5, "padding": "8px 16px" }).as_object().unwrap());
    }

    #[test]
    fn builds_nodes_with_inherited_text_styles() {
        let mut d = doc::new_file("f");
        let html = parse(
            r#"<section data-label="Card" style="display:flex; flex-direction:column; gap:8px; color:#333; font-size:14px">
            <h1 style="font-size:32px">Title <em>here</em></h1>
            <p>Body text</p>
            <img src="/assets/f/a.png" style="width:100px; height:50px; object-fit: contain">
        </section>"#,
        );
        let mut n = 0;
        let (edits, roots) = to_edits(
            &d,
            &html,
            "page-1",
            &mut || {
                n += 1;
                format!("n{n}")
            },
            &inline_styles,
        );
        for e in &edits {
            assert!(doc::apply_edit(&mut d, e));
        }
        assert_eq!(roots, ["n1"]);
        let card = &d["nodes"]["n1"];
        assert_eq!(
            (card["label"].clone(), card["component"].clone()),
            (json!("Card"), json!("Frame"))
        );
        assert_eq!(
            card["styles"],
            json!({ "display": "flex", "flexDirection": "column", "gap": 8.0, "color": "#333", "fontSize": 14.0 }),
            "kept for what's added later"
        );
        let kids = doc::children(&d, "n1");
        assert_eq!(kids.len(), 3);
        let h1 = &d["nodes"][&kids[0]];
        assert_eq!(
            (
                h1["textValue"].clone(),
                h1["styles"]["fontSize"].clone(),
                h1["styles"]["color"].clone()
            ),
            (json!("Title here"), json!(32.0), json!("#333"))
        );
        assert_eq!(d["nodes"][&kids[1]]["styles"]["fontSize"], 14.0);
        // Inline boxes stay apart; a button centres its label; <br> breaks the line.
        let mut build = |html: &str| {
            let mut d = doc::new_file("g");
            let id = &mut || {
                n += 1;
                format!("n{n}")
            };
            let (edits, roots) = to_edits(&d, &parse(html), "page-1", id, &inline_styles);
            for e in &edits {
                assert!(doc::apply_edit(&mut d, e));
            }
            let kids = doc::children(&d, &roots[0]);
            let kids: Vec<Value> = kids.iter().map(|k| d["nodes"][k].clone()).collect();
            (d["nodes"][&roots[0]].clone(), kids)
        };
        let (row, texts) = build(
            r#"<div style="color:#111"><span style="font-size:40px;color:#fff;padding:2px">$9</span> <span>/month</span></div>"#,
        );
        assert_eq!(row["styles"]["display"], "flex");
        assert_eq!(texts.len(), 2);
        assert_eq!(
            texts[0]["styles"],
            json!({ "fontSize": 40.0, "color": "#fff", "padding": 2.0 })
        );
        assert_eq!(texts[1]["styles"]["color"], "#111");
        // Words in another style are part of the sentence.
        let (p, _) = build(
            r#"<p style="font-size:20px"> Only <b>two <i style="color:red">left</i></b>,<br><u>so <s>go</s></u> <span style="font-size:.5em;text-transform:uppercase">now</span></p>"#,
        );
        assert_eq!(p["textValue"], "Only two left,\nso go NOW");
        let line = "textDecoration";
        assert_eq!(
            p["spans"],
            json!([
                { "text": "Only ", "styles": {} },
                { "text": "two ", "styles": { "fontWeight": 700 } },
                { "text": "left", "styles": { "fontWeight": 700, "fontStyle": "italic", "color": "red" } },
                { "text": ",", "styles": {} },
                { "text": "\nso ", "styles": { line: "underline" } },
                { "text": "go", "styles": { line: "underline line-through" } },
                { "text": " ", "styles": {} },
                { "text": "NOW", "styles": { "fontSize": 10.0 } },
            ])
        );
        let (button, label) = build("<button style='text-transform:uppercase'>Buy</button>");
        assert_eq!(button["styles"]["justifyContent"], "center");
        assert_eq!(label[0]["textValue"], "BUY");
        assert_eq!(
            build("<p>One<br> two\nthree</p>").0["textValue"],
            "One\ntwo three"
        );
        let img = &d["nodes"][&kids[2]]["styles"];
        assert_eq!(
            (
                img["backgroundImage"].clone(),
                img["backgroundSize"].clone(),
                img["width"].clone()
            ),
            (
                json!("url(/assets/f/a.png)"),
                json!("contain"),
                json!(100.0)
            )
        );
    }
}
