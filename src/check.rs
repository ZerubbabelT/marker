//! What an agent can't see in its own edits: text that's cut off, on top of other text or hard to read, and
//! styles that aren't drawn. Goes back to it with the edit, and with every screenshot.
use crate::canvas::{self, Item, PageLayout, Xf};
use crate::geom::{Color32, Pos2, Rect, Vec2};
use crate::{doc, fonts};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Problems by layer and kind, so those an edit made can be told from those that were there.
pub type Problems = BTreeMap<(String, &'static str), String>;

/// Styles that are drawn or laid out.
const DRAWN: &[&str] = &[
    "alignContent",
    "alignItems",
    "alignSelf",
    "aspectRatio",
    "background",
    "backgroundColor",
    "backgroundImage",
    "backgroundPosition",
    "backgroundSize",
    "border",
    "borderBottom",
    "borderBottomLeftRadius",
    "borderBottomRightRadius",
    "borderLeft",
    "borderRadius",
    "borderRight",
    "borderTop",
    "borderTopLeftRadius",
    "borderTopRightRadius",
    "bottom",
    "boxShadow",
    "color",
    "columnGap",
    "display",
    "fill",
    "flex",
    "flexBasis",
    "flexDirection",
    "flexGrow",
    "flexShrink",
    "flexWrap",
    "fontFamily",
    "fontSize",
    "fontStyle",
    "fontWeight",
    "gap",
    "gridArea",
    "gridAutoColumns",
    "gridAutoFlow",
    "gridAutoRows",
    "gridColumn",
    "gridColumnEnd",
    "gridColumnStart",
    "gridRow",
    "gridRowEnd",
    "gridRowStart",
    "gridTemplateAreas",
    "gridTemplateColumns",
    "gridTemplateRows",
    "height",
    "justifyContent",
    "justifyItems",
    "justifySelf",
    "left",
    "letterSpacing",
    "lineHeight",
    "margin",
    "marginBottom",
    "marginLeft",
    "marginRight",
    "marginTop",
    "maxHeight",
    "maxWidth",
    "minHeight",
    "minWidth",
    "opacity",
    "outline",
    "overflow",
    "padding",
    "paddingBottom",
    "paddingLeft",
    "paddingRight",
    "paddingTop",
    "placeContent",
    "placeItems",
    "placeSelf",
    "position",
    "right",
    "rotate",
    "rowGap",
    "scale",
    "stroke",
    "strokeWidth",
    "textAlign",
    "textDecoration",
    "textDecorationLine",
    "top",
    "whiteSpace",
    "width",
];
/// Styles that change nothing in a still picture, or that say what happens anyway.
const HARMLESS: &[&str] = &[
    "backgroundRepeat",
    "boxSizing",
    "cursor",
    "fontFeatureSettings",
    "fontOpticalSizing",
    "fontVariantNumeric",
    "listStyle",
    "outlineOffset",
    "pointerEvents",
    "textRendering",
    "textWrap",
    "transition",
    "userSelect",
    "verticalAlign",
    "willChange",
    "wordBreak",
];
const LENGTHS: &[&str] = &[
    "borderRadius",
    "bottom",
    "columnGap",
    "fontSize",
    "gap",
    "height",
    "left",
    "margin",
    "marginBottom",
    "marginLeft",
    "marginRight",
    "marginTop",
    "maxHeight",
    "maxWidth",
    "minHeight",
    "minWidth",
    "padding",
    "paddingBottom",
    "paddingLeft",
    "paddingRight",
    "paddingTop",
    "right",
    "rowGap",
    "top",
    "width",
];

/// What's wrong in artboard (or top-level layer) `root`.
pub fn problems(d: &Value, root: &str) -> Problems {
    let layout = fonts::settled(|| canvas::layout_artboard(d, root));
    let tokens = canvas::tokens_for(d, canvas::mode_of(d, root));
    let mut out = Problems::new();
    for it in &layout.items {
        for why in ignored(&it.styles, &tokens) {
            // One note for a style, on the first layer that has it.
            out.entry((why.clone(), "ignored")).or_insert(why);
        }
    }
    let texts: Vec<(usize, Rect)> = layout
        .items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.xf == Xf::ID && it.opacity > 0.05)
        .filter_map(|(i, it)| Some((i, words(d, it, &tokens)?)))
        .collect();
    for (n, &(i, r)) in texts.iter().enumerate() {
        let it = &layout.items[i];
        let name = |it: &Item| {
            let n = &d["nodes"][&it.id];
            let text = n["textValue"].as_str().or(n["label"].as_str());
            let text: String = text.unwrap_or("").chars().take(40).collect();
            format!("\"{}\" ({})", text.replace('\n', " "), it.id)
        };
        let mut add = |kind, why: String| out.insert((it.id.clone(), kind), why);
        if let Some(by) = past(r, it.clip) {
            add("cut", format!("{} is cut off: it goes {by}.", name(it)));
        } else if let Some((b, by)) =
            holder(d, &layout, it).and_then(|b| Some((b, past(r, b.rect)?)))
        {
            let b = name(b);
            add(
                "spill",
                format!("{} sticks out of {b}: it goes {by}.", name(it)),
            );
        }
        let over = texts[..n].iter().find(|(j, other)| {
            let both = r.intersect(*other);
            both.width() > 4.0
                && both.height() > r.height().min(other.height()) * 0.25
                && !covers(d, &layout, *j, i, &tokens)
        });
        if let Some((j, _)) = over {
            let other = name(&layout.items[*j]);
            add("overlap", format!("{} is on top of {other}.", name(it)));
        }
        let s = &it.styles;
        let ink = s.get("color").and_then(|v| v.as_str()).unwrap_or("#000");
        if let (Some(ink), Some(back)) =
            (canvas::color(ink, &tokens), behind(&layout, i, r, &tokens))
        {
            let ratio = contrast(mix(back, ink.gamma_multiply(it.opacity)), back);
            let size = s.get("fontSize").and_then(canvas::num).unwrap_or(16.0);
            let large = size >= 24.0 || size >= 18.5 && canvas::weight(s) >= 700;
            let least = if large { 3.0 } else { 4.5 };
            if ratio < least {
                add(
                    "contrast",
                    format!(
                        "{} is hard to read: {} on {} has a contrast of {ratio:.1}, text this size needs {least}.",
                        name(it),
                        canvas::hex(ink),
                        canvas::hex(back)
                    ),
                );
            }
        }
    }
    out
}

/// The problems as one note, or None if there are none.
pub fn note(found: Vec<String>) -> Option<String> {
    const MOST: usize = 10;
    let more = found.len().saturating_sub(MOST);
    let mut lines: Vec<String> = found.into_iter().take(MOST).collect();
    if more > 0 {
        lines.push(format!("And {more} more."));
    }
    (!lines.is_empty()).then(|| {
        format!(
            "Look at these, and fix what isn't on purpose:\n- {}",
            lines.join("\n- ")
        )
    })
}

/// The box around a text layer's letters; None for other layers and empty text.
fn words(d: &Value, it: &Item, tokens: &Map<String, Value>) -> Option<Rect> {
    let node = &d["nodes"][&it.id];
    node["textValue"]
        .as_str()
        .filter(|t| !t.trim().is_empty())?;
    let inner = canvas::content_box(&it.styles, it.rect);
    let g = canvas::galley(&it.styles, node, inner.width() + 0.5, 1.0, tokens, 1.0);
    let x = match g.align {
        crate::text::Align::Center => inner.center().x,
        crate::text::Align::Max => inner.right(),
        crate::text::Align::Min => inner.left(),
    };
    let left = g.rows.iter().map(|r| r.x).reduce(f32::min)?;
    let right = g.rows.iter().map(|r| r.x + r.width).reduce(f32::max)?;
    let at = Pos2::new(x + left, inner.top());
    Some(Rect::from_min_size(at, Vec2::new(right - left, g.size().y)))
}

/// How far `r` goes past the edges of `edge`, in words.
fn past(r: Rect, edge: Rect) -> Option<String> {
    // Letters rarely fill their line's height, so a little above or below shows nothing.
    let slack = (r.height() * 0.15).clamp(2.0, 8.0);
    let sides = [
        (r.right() - edge.right(), 2.0, "right"),
        (edge.left() - r.left(), 2.0, "left"),
        (r.bottom() - edge.bottom(), slack, "bottom"),
        (edge.top() - r.top(), slack, "top"),
    ];
    let (by, _, side) = sides.into_iter().find(|(by, most, _)| by > most)?;
    Some(format!("{by:.0}px past the {side} edge"))
}

/// The box a text visibly sits in: the nearest one around it that's painted, if the text is laid out in it.
fn holder<'a>(d: &Value, layout: &'a PageLayout, it: &'a Item) -> Option<&'a Item> {
    let mut at = it;
    while at.styles.get("position").is_none_or(|p| p != "absolute") {
        at = &layout.items[*layout.index.get(&canvas::parent_of(d, &at.id)?)?];
        let painted = ["background", "backgroundColor", "backgroundImage", "border"];
        if painted.iter().any(|k| at.styles.contains_key(*k)) {
            return Some(at);
        }
    }
    None
}

/// Whether text `b` has a box of its own that hides text `a` behind it, like a card on a stack.
fn covers(d: &Value, layout: &PageLayout, a: usize, b: usize, tokens: &Map<String, Value>) -> bool {
    let mut at = Some(layout.items[b].id.clone());
    while let Some(id) = at {
        let Some(&i) = layout.index.get(&id) else {
            break;
        };
        if doc::is_inside(d, &id, &layout.items[a].id) {
            break;
        }
        let s = &layout.items[i].styles;
        if canvas::background_image(s).is_some() || fill(s, tokens).is_some_and(|c| c.a() > 200) {
            return true;
        }
        at = canvas::parent_of(d, &id);
    }
    false
}

fn fill(s: &Map<String, Value>, tokens: &Map<String, Value>) -> Option<Color32> {
    let v = s.get("background").or(s.get("backgroundColor"))?;
    canvas::color(v.as_str()?, tokens)
}

/// The one color behind `r`, just before item `i` is painted. None if it's a picture, a gradient, more than one
/// color or nothing.
fn behind(layout: &PageLayout, i: usize, r: Rect, tokens: &Map<String, Value>) -> Option<Color32> {
    let mut back = None;
    for it in &layout.items[..=i] {
        let r = r.shrink(1.0);
        if !it.rect.intersects(r) {
            continue;
        }
        let whole = it.rect.contains_rect(r) && it.xf == Xf::ID;
        let c = fill(&it.styles, tokens).map(|c| c.gamma_multiply(it.opacity));
        if let Some(c) = c.filter(|c| c.a() > 0) {
            back = match back {
                _ if !whole => None,
                _ if c.a() == 255 => Some(c),
                Some(b) => Some(mix(b, c)),
                None => None,
            };
        }
        if canvas::background_image(&it.styles).is_some() || it.styles.contains_key("stroke") {
            back = None;
        }
    }
    back
}

/// `top` painted over an opaque `under`.
fn mix(under: Color32, top: Color32) -> Color32 {
    let (u, t) = (under.to_srgba_unmultiplied(), top.to_srgba_unmultiplied());
    let a = f32::from(t[3]) / 255.0;
    let c = |i: usize| (f32::from(u[i]) * (1.0 - a) + f32::from(t[i]) * a).round() as u8;
    Color32::from_rgb(c(0), c(1), c(2))
}

/// WCAG's contrast between two opaque colors, 1 to 21.
fn contrast(a: Color32, b: Color32) -> f32 {
    let light = |c: Color32| {
        let [r, g, b, _] = c.to_srgba_unmultiplied().map(|v| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

/// Styles of a layer that do nothing here, and what to use instead.
fn ignored(s: &Map<String, Value>, tokens: &Map<String, Value>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (k, v) in s.iter().filter(|(_, v)| !v.is_null()) {
        let text = v.as_str().unwrap_or("").trim();
        let instead = match (k.as_str(), text) {
            ("display", "none") => " Leave the layer out.",
            ("transform", _) => " Use rotate or scale, and left and top to move it.",
            ("filter" | "backdropFilter", _) => " Use a gradient, or a semi-transparent fill.",
            ("position", "fixed" | "sticky") => " Use position:absolute.",
            ("display" | "position", _) => continue,
            (k, _) if HARMLESS.contains(&k) || matches!(text, "none" | "normal" | "initial") => {
                continue;
            }
            (k, _) if !DRAWN.contains(&k) => "",
            ("gridTemplateColumns" | "gridTemplateRows", _)
                if crate::grid::template(v).is_none() =>
            {
                " Use px, %, fr, auto, minmax() and repeat() in a list."
            }
            ("gridTemplateAreas", _) if crate::grid::areas(v).is_none() => {
                " Quote each row, all as long, each area a rectangle."
            }
            (k, _) if LENGTHS.contains(&k) && !text.split_whitespace().all(length) => {
                " Use px, or % for a width or height."
            }
            ("color" | "background" | "backgroundColor" | "fill" | "stroke", c)
                if !c.contains("url(")
                    && !c.contains("gradient(")
                    && canvas::color(c, tokens).is_none() =>
            {
                " Use a #hex or rgba() color."
            }
            _ => continue,
        };
        let shown: String = match v {
            Value::String(t) => t.chars().take(60).collect(),
            v => v.to_string(),
        };
        out.insert(format!("marker doesn't draw {k}: {shown}.{instead}"));
    }
    out
}

fn length(v: &str) -> bool {
    let percent = v
        .strip_suffix('%')
        .is_some_and(|n| n.parse::<f32>().is_ok());
    percent
        || canvas::num(&v.into()).is_some()
        || matches!(v, "auto" | "fit-content" | "max-content" | "min-content")
}

/// The look a file already has, most used first: fonts, sizes, colors, corner radii and tokens. None if it's empty.
pub fn style(d: &Value) -> Option<Value> {
    let tokens = canvas::tokens(d);
    let mut seen: HashMap<&str, HashMap<String, usize>> = HashMap::new();
    let mut count = |kind, v: String| *seen.entry(kind).or_default().entry(v).or_default() += 1;
    for (id, n) in d["nodes"].as_object()? {
        let raw = canvas::styles(d, id);
        let s = canvas::resolve(raw.clone(), &tokens);
        for k in ["background", "backgroundColor", "color"] {
            let Some(v) = raw.get(k).and_then(|v| v.as_str()) else {
                continue;
            };
            if v.starts_with("var(") {
                count("colors", v.into());
            } else if let Some(c) = canvas::color(v, &tokens).filter(|c| c.a() > 0) {
                count("colors", canvas::hex(c));
            }
        }
        if n["textValue"].is_string() {
            count("fonts", canvas::face(&s).family.to_string());
            let size = s.get("fontSize").and_then(canvas::num).unwrap_or(16.0);
            count("fontSizes", size.to_string());
        } else if let Some(r) = s
            .get("borderRadius")
            .and_then(canvas::num)
            .filter(|r| *r > 0.0)
        {
            count("cornerRadii", r.to_string());
        }
    }
    let mut out = Map::new();
    for (kind, most) in [
        ("fonts", 4),
        ("fontSizes", 10),
        ("colors", 14),
        ("cornerRadii", 5),
    ] {
        let mut used: Vec<_> = seen.remove(kind).into_iter().flatten().collect();
        used.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let used = used
            .into_iter()
            .take(most)
            .map(|(v, n)| format!("{v} ×{n}"));
        out.insert(kind.into(), used.collect());
    }
    if out["colors"].as_array().is_some_and(|c| c.is_empty()) {
        return None;
    }
    if !tokens.is_empty() {
        out.insert("tokens".into(), Value::Object(tokens));
    }
    Some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_what_an_agent_cannot_see() {
        let mut d = doc::new_file("f");
        let html = r##"<div style="width:300px;height:200px;background:#fff;display:flex;flex-direction:column">
            <p style="font-size:16px;color:#777">Fine grey</p><p style="font-size:16px;color:#bbb">Too pale</p>
            <p style="font-size:16px;color:#000;backdrop-filter:blur(4px)">Good</p>
            <div style="width:60px;background:#eee;display:flex"><p style="white-space:nowrap;flex-shrink:0">Much too long for it</p></div>
            <div style="position:absolute;left:0;top:190px"><p>Low</p></div>
            <div style="position:absolute;left:0;top:2px"><p style="color:#000">Over</p></div>
            <div style="position:absolute;left:0;top:26px;background:#111"><p style="color:#fff">Card</p></div></div>"##;
        let mut n = 0;
        let mut id = || {
            n += 1;
            format!("n{n}")
        };
        let html = crate::html::parse(html);
        let (edits, roots) =
            crate::html::to_edits(&d, &html, "page-1", &mut id, &crate::html::inline_styles);
        for e in &edits {
            assert!(doc::apply_edit(&mut d, e));
        }
        let found = problems(&d, &roots[0]);
        let of = |kind| {
            let of = found.keys().filter(|k| k.1 == kind);
            of.map(|k| d["nodes"][&k.0]["textValue"].as_str().unwrap_or(""))
                .collect::<Vec<_>>()
        };
        assert_eq!(of("contrast"), ["Fine grey", "Too pale"], "{found:?}");
        assert_eq!(of("spill"), ["Much too long for it"], "{found:?}");
        assert_eq!(of("cut"), ["Low"], "{found:?}");
        assert_eq!(of("overlap"), ["Over"], "{found:?}");
        assert_eq!(of("ignored").len(), 1, "{found:?}");
        assert_eq!(
            contrast(Color32::from_rgb(0, 0, 0), Color32::from_rgb(255, 255, 255)).round(),
            21.0
        );
        assert_eq!(style(&d).unwrap()["colors"][0], json!("#000000 ×2"));
    }
}
