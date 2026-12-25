//! A small HTML reader for MCP `write_html` and pasting HTML: elements with inline `style`, text and `<img>`
//! become nodes. Not a browser: no style sheets or scripts, and only the common entities.
use crate::doc;
use serde_json::{Map, Value, json};

#[derive(Debug, PartialEq)]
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
const INHERITED: &[&str] = &[
    "color",
    "fontSize",
    "fontWeight",
    "fontFamily",
    "lineHeight",
    "letterSpacing",
    "textAlign",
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
    for decl in css.split(';') {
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

/// Text of an element whose content is only text and inline elements, with whitespace collapsed like HTML.
fn inline_text(kids: &[Html]) -> Option<String> {
    fn raw(kids: &[Html], s: &mut String) -> Option<()> {
        for k in kids {
            match k {
                Html::Text(t) => s.push_str(t),
                Html::El { tag, .. } if tag == "br" => s.push(' '),
                Html::El { tag, kids, .. } if INLINE.contains(&tag.as_str()) => raw(kids, s)?,
                Html::El { .. } => return None,
            }
        }
        Some(())
    }
    let mut s = String::new();
    raw(kids, &mut s)?;
    Some(s.split_whitespace().collect::<Vec<_>>().join(" "))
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
    let mut key = last;
    let mut roots = vec![];
    for h in html {
        let k = doc::key_between(key.as_deref(), None);
        if let Some(id) = build(h, parent, &k, &Map::new(), new_id, styles_of, &mut edits) {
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
    let (tag, attrs, kids, text) = match h {
        Html::Text(t) => {
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            ("", &[][..], &[][..], Some(t).filter(|t| !t.is_empty())?)
        }
        Html::El { tag, attrs, kids } => (
            tag.as_str(),
            &attrs[..],
            &kids[..],
            inline_text(kids).unwrap_or_default(),
        ),
    };
    let mut styles = styles_of(attrs);
    let mut node = json!({ "id": "", "component": "Frame" });
    let id = new_id();
    node["id"] = json!(id);
    let is_text = !matches!(h, Html::El { .. })
        || (tag != "img" && !text.is_empty() && inline_text(kids).is_some());
    if tag == "img" {
        let src = attr(attrs, "src").unwrap_or("");
        styles.insert("backgroundImage".into(), json!(format!("url({src})")));
        let fit = styles
            .remove("objectFit")
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or("cover".into());
        styles.insert("backgroundSize".into(), json!(fit));
        for k in ["width", "height"] {
            if let Some(v) = attr(attrs, k).filter(|_| !styles.contains_key(k)) {
                styles.insert(k.into(), value(k, v));
            }
        }
    }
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
        node["component"] = json!("Text");
        node["textValue"] = json!(text);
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
            _ if is_text => text.chars().take(32).collect(),
            _ if tag == "img" => "Image".into(),
            _ => "Frame".into(),
        });
    node["label"] = json!(label);
    node["styles"] = Value::Object(styles);
    edits.push(json!({ "type": "add", "path": format!("/nodes/{id}"), "value": node }));
    edits.push(json!({ "type": "add", "path": format!("/nodeRelationships/{id}"), "value": format!("{parent}{}{key}", doc::SEP) }));
    if !is_text {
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
            json!({ "display": "flex", "flexDirection": "column", "gap": 8.0 }),
            "text styles moved to the text"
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
