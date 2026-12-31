//! A design as code for someone's project: one React module, with Tailwind classes or inline styles, and what it needs
//! beside it (pictures, fonts, theme colors).

use crate::fonts::{self, Face};
use crate::html::INHERITED;
use crate::{canvas, doc, rich, server, tailwind};
use resvg::usvg::roxmltree;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

type Styles = Map<String, Value>;

pub struct Code {
    pub module: String,
    /// What the module needs, for whoever puts it in a project. Empty when nothing.
    pub needs: String,
}

struct Module<'a> {
    d: &'a Value,
    tokens: Styles,
    tailwind: bool,
    kids: HashMap<String, Vec<String>>,
    /// Drawings as components, each once however often it's used: what's in it, its name.
    icons: Vec<(String, String)>,
    /// Pictures: the address in the design, the name it gets in the project.
    pictures: Vec<(String, String)>,
    faces: BTreeSet<(&'static str, bool, u16)>,
    /// What texts have in common, said once by the outermost layer.
    common: Styles,
}

/// The React module for layer `id`.
pub fn react(d: &Value, id: &str, tailwind: bool) -> Code {
    let mut root = id.to_string();
    while let Some(p) = canvas::parent_of(d, &root).filter(|p| d["nodes"].get(p).is_some()) {
        root = p;
    }
    let mut m = Module {
        d,
        tokens: canvas::tokens_for(d, canvas::mode_of(d, &root)),
        tailwind,
        kids: doc::child_index(d),
        icons: vec![],
        pictures: vec![],
        faces: BTreeSet::new(),
        common: Styles::new(),
    };
    m.common = m.common_text(id);
    let body = m.layer(id, 2, true);
    let label = d["nodes"][id]["label"].as_str().unwrap_or("");
    let mut name = pascal(label);
    if name.is_empty() || m.icons.iter().any(|(_, n)| *n == name) {
        name += "Design";
    }
    let mut module = String::new();
    for (svg, name) in &m.icons {
        let _ = write!(
            module,
            "function {name}({{ className{} }}: {{ className?: string{} }}) {{\n  return (\n    {svg}\n  );\n}}\n\n",
            if tailwind { "" } else { ", style" },
            if tailwind {
                ""
            } else {
                "; style?: React.CSSProperties"
            },
        );
    }
    let _ = write!(
        module,
        "export default function {name}() {{\n  return (\n{body}\n  );\n}}\n"
    );
    let needs = m.needs(&module);
    Code { module, needs }
}

/// `Order list` → `OrderList`; empty when there's no name in it.
fn pascal(label: &str) -> String {
    let words = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(5);
    let name: String = words
        .map(|w| w[..1].to_uppercase() + &w[1..])
        .collect::<String>();
    match name.starts_with(|c: char| c.is_ascii_digit()) {
        true => format!("Design{name}"),
        false => name,
    }
}

/// A layer's name, unless it's only what every new layer is called.
fn named(n: &Value) -> Option<&str> {
    let l = n["label"].as_str()?.trim();
    let plain = [
        "",
        "Frame",
        "Group",
        "Rectangle",
        "Image",
        "Text",
        "SVG",
        "Path",
        "Vector",
        "Icon",
        "Drawing",
    ];
    (!plain.contains(&l)).then_some(l)
}

/// A layer with what a browser needs told: nothing it has no value for, and the parent its absolute layers sit in.
pub fn styles(d: &Value, n: &Value, kids: &[String]) -> (Styles, Vec<rich::Span>) {
    let (mut s, spans) = rich::for_html(n);
    s.retain(|_, v| !v.is_null());
    let absolute = |s: &Value| s["position"] == "absolute";
    if !absolute(&n["styles"]) && kids.iter().any(|k| absolute(&d["nodes"][k]["styles"])) {
        s.insert("position".into(), json!("relative"));
    }
    (s, spans)
}

pub fn shown(d: &Value, id: &str) -> bool {
    d["nodes"][id].is_object() && d["nodes"][id]["isVisible"] != false
}

fn same(a: &Value, b: &Value) -> bool {
    let plain = |v: &Value| match v {
        Value::String(s) => s.trim().replace('"', "'").to_ascii_lowercase(),
        v => v.to_string(),
    };
    a == b || plain(a) == plain(b)
}

impl Module<'_> {
    fn kids(&self, id: &str) -> Vec<String> {
        let kids = self.kids.get(id).into_iter().flatten();
        kids.filter(|k| shown(self.d, k)).cloned().collect()
    }

    /// The font and color most of the text has.
    fn common_text(&self, id: &str) -> Styles {
        let mut seen: BTreeMap<(&str, String), usize> = BTreeMap::new();
        let mut at = vec![id.to_string()];
        while let Some(id) = at.pop() {
            let n = &self.d["nodes"][&id];
            if let Some(t) = n["textValue"].as_str() {
                for (k, v) in text_basics(&n["styles"]) {
                    *seen.entry((k, v)).or_default() += t.len().min(60) + 1;
                }
            }
            at.extend(self.kids(&id));
        }
        let most = |key: &str| {
            let of_key = seen.iter().filter(|((k, _), _)| *k == key);
            of_key.max_by_key(|(_, n)| **n).map(|((_, v), _)| v.clone())
        };
        ["fontFamily", "color"]
            .into_iter()
            .filter_map(|k| Some((k.to_string(), json!(most(k)?))))
            .collect()
    }

    fn attrs(&self, s: &Styles, root: bool, extra: &str) -> String {
        let (mut classes, rest) = if self.tailwind {
            tailwind::classes(s, root)
        } else {
            let mut s = s.clone();
            if root {
                s.retain(|k, _| !matches!(k.as_str(), "left" | "top" | "position"));
            }
            (vec![], s)
        };
        classes.extend(extra.split_whitespace().map(String::from));
        let mut out = String::new();
        if !classes.is_empty() {
            let _ = write!(out, " className=\"{}\"", classes.join(" "));
        }
        if !rest.is_empty() {
            let style: Vec<String> = doc::sorted(&rest)
                .into_iter()
                .map(|(k, v)| match v.as_f64() {
                    Some(n) => format!("{k}: {}", tailwind::fmt(n as f32)),
                    None => format!("{k}: {v}"),
                })
                .collect();
            let _ = write!(out, " style={{{{ {} }}}}", style.join(", "));
        }
        out
    }

    fn layer(&mut self, id: &str, depth: usize, root: bool) -> String {
        let d = self.d;
        let n = &d["nodes"][id];
        let pad = "  ".repeat(depth);
        let kids = self.kids(id);
        let (mut s, spans) = styles(d, n, &kids);
        if s.get("position").is_some_and(|v| v == "absolute") && root {
            s.remove("position");
            if kids
                .iter()
                .any(|k| d["nodes"][k]["styles"]["position"] == "absolute")
            {
                s.insert("position".into(), json!("relative"));
            }
        }
        if let Some(text) = n["textValue"].as_str() {
            let own = canvas::resolve(s.clone(), &self.tokens);
            for f in canvas::faces(&own, n, &self.tokens) {
                self.faces.insert((f.family, f.italic, f.weight));
            }
            for (k, v) in text_basics(&n["styles"]) {
                match self.common.get(k) {
                    Some(c) if same(c, &json!(v)) && !root => s.remove(k),
                    _ => s.insert(k.into(), json!(v)),
                };
            }
            if root {
                s.entry("lineHeight").or_insert(json!("normal"));
            }
            if s.get("textAlign")
                .is_some_and(|v| v == "left" || v == "start")
            {
                s.remove("textAlign");
            }
            let words = rich::markup(&spans, |s| self.attrs(s, false, ""), doc::jsx_text);
            let attrs = self.attrs(&s, root, "");
            return if words.len() < 90 && !text.contains('\n') {
                format!("{pad}<p{attrs}>{words}</p>")
            } else {
                format!("{pad}<p{attrs}>\n{pad}  {words}\n{pad}</p>")
            };
        }
        // A frame's own text styles show nowhere: its texts have theirs. The outermost says what they share.
        s.retain(|k, _| !INHERITED.contains(&k.as_str()));
        if root && !kids.is_empty() {
            s.extend(self.common.clone());
            s.insert("lineHeight".into(), json!("normal"));
        }
        if let Some(svg) = doc::path_svg(n, true) {
            let attrs = self.attrs(&s, root, "");
            return format!("{pad}<div{attrs}>\n{pad}  {svg}\n{pad}</div>");
        }
        if kids.is_empty()
            && let Some(el) = self.picture(n, &mut s, root)
        {
            return format!("{pad}{el}");
        }
        for k in ["background", "backgroundImage"] {
            if let Some(css) = s.get(k).and_then(|v| v.as_str())
                && css.contains("/assets/")
            {
                let css = canvas::split_args(css).into_iter().map(|l| {
                    let url = canvas::image_url(l).filter(|u| u.starts_with("/assets/"));
                    url.map_or(l.to_string(), |u| format!("url({})", self.address(u, n)))
                });
                let css = css.collect::<Vec<_>>().join(", ");
                s.insert(k.into(), json!(css));
            }
        }
        let attrs = self.attrs(&s, root, "");
        if kids.is_empty() {
            return format!("{pad}<div{attrs} />");
        }
        let inner: Vec<String> = kids
            .iter()
            .map(|k| {
                let kid = self.layer(k, depth + 1, false);
                let n = &d["nodes"][k];
                match named(n).filter(|_| n["textValue"].is_null()) {
                    Some(name) => {
                        let name = name.replace("*/", "");
                        format!("{pad}  {{/* {name} */}}\n{kid}")
                    }
                    None => kid,
                }
            })
            .collect();
        format!("{pad}<div{attrs}>\n{}\n{pad}</div>", inner.join("\n"))
    }

    /// The address a picture gets in the project.
    fn address(&mut self, url: &str, n: &Value) -> String {
        let known = self.pictures.iter().find(|(u, _)| u == url);
        let name = known.map(|(_, n)| n.clone()).unwrap_or_else(|| {
            let ext = url.rsplit('.').next().unwrap_or("png");
            let words = pascal(named(n).unwrap_or("Picture"));
            let mut slug = String::new();
            for c in words.chars() {
                if c.is_uppercase() && !slug.is_empty() {
                    slug.push('-');
                }
                slug.push(c.to_ascii_lowercase());
            }
            let taken = |name: &str| self.pictures.iter().any(|(_, n)| n == name);
            let mut name = format!("{slug}.{ext}");
            for i in 2.. {
                if !taken(&name) {
                    break;
                }
                name = format!("{slug}-{i}.{ext}");
            }
            self.pictures.push((url.to_string(), name.clone()));
            name
        });
        format!("/images/{name}")
    }

    /// A layer that is only a picture: its drawing as a component, or an `<img>`.
    fn picture(&mut self, n: &Value, s: &mut Styles, root: bool) -> Option<String> {
        let key = ["backgroundImage", "background"]
            .into_iter()
            .find(|k| s.contains_key(*k))?;
        let url = canvas::image_url(s[key].as_str()?).filter(|u| u.starts_with("/assets/"))?;
        let url = url.to_string();
        let fit = s.get("backgroundSize").and_then(|v| v.as_str());
        let fit = match fit? {
            "contain" => "contain",
            "cover" => "cover",
            "100% 100%" => "fill",
            _ => return None,
        };
        let svg = server::asset_path(&url).map(|p| p.with_extension("svg"));
        let svg = svg
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| drawing(&t, self.tailwind, fit == "cover"));
        for k in [key, "backgroundSize", "backgroundRepeat"] {
            s.remove(k);
        }
        let at = s.remove("backgroundPosition");
        if let Some((markup, color)) = svg {
            if let Some(c) = color {
                s.insert("color".into(), json!(c));
            }
            let known = self.icons.iter().find(|(m, _)| *m == markup);
            let name = known.map(|(_, n)| n.clone()).unwrap_or_else(|| {
                let small = |k: &str| s.get(k).and_then(canvas::num).is_some_and(|v| v <= 48.0);
                let plain = if small("width") { "Icon" } else { "Drawing" };
                let base = named(n).map(pascal).filter(|n| !n.is_empty());
                let base = base.unwrap_or_else(|| plain.into());
                let taken = |name: &str| self.icons.iter().any(|(_, n)| n == name);
                let mut name = base.clone();
                for i in 2.. {
                    if !taken(&name) {
                        break;
                    }
                    name = format!("{base}{i}");
                }
                self.icons.push((markup.clone(), name.clone()));
                name
            });
            return Some(format!("<{name}{} />", self.attrs(s, root, "")));
        }
        let src = self.address(&url, n);
        let alt = named(n).unwrap_or("").replace('"', "'");
        let at = at.and_then(|v| v.as_str().map(String::from));
        let at = at.filter(|v| v != "center");
        let extra = if self.tailwind {
            let at = at.map(|v| format!(" object-[{}]", v.replace(' ', "_")));
            format!("object-{fit}{}", at.unwrap_or_default())
        } else {
            s.insert("objectFit".into(), json!(fit));
            if let Some(v) = at {
                s.insert("objectPosition".into(), json!(v));
            }
            String::new()
        };
        let attrs = self.attrs(s, root, &extra);
        Some(format!("<img src=\"{src}\" alt=\"{alt}\"{attrs} />"))
    }

    fn needs(&self, module: &str) -> String {
        let mut out = String::new();
        let tokens = self.d["theme"]["tokens"].as_object();
        let used = |k: &str| {
            let name = k.strip_prefix("color-").unwrap_or(k);
            module.contains(&format!("var(--{k})")) || module.contains(&format!("-{name}"))
        };
        let of_mode = |mode: Option<&str>| -> String {
            let tokens = tokens.into_iter().flatten().filter(|(k, _)| used(k));
            let values = canvas::tokens_for(self.d, mode);
            tokens
                .filter_map(|(k, t)| {
                    let v = values.get(k)?;
                    let text = v.as_str().map_or(v.to_string(), String::from);
                    let px = t["type"] == "number" && text.parse::<f64>().is_ok();
                    Some(format!("  --{k}: {text}{};\n", if px { "px" } else { "" }))
                })
                .collect()
        };
        let base = of_mode(None);
        if !base.is_empty() {
            let (at, why) = match self.tailwind {
                true => (
                    "@theme",
                    "Theme, for the CSS file that imports tailwindcss (Tailwind 3: theme.extend in its config)",
                ),
                false => (":root", "Theme, for the global CSS"),
            };
            let _ = write!(out, "{why}:\n{at} {{\n{base}}}\n");
            let modes = self.d["theme"]["modes"].as_array().into_iter().flatten();
            for m in modes.skip(1) {
                let css = of_mode(m["id"].as_str());
                if css != base {
                    let name = m["label"].as_str().unwrap_or("").to_ascii_lowercase();
                    let _ = write!(out, "[data-theme=\"{name}\"] {{\n{css}}}\n");
                }
            }
        }
        let faces: Vec<Face> = self
            .faces
            .iter()
            .map(|&(family, italic, weight)| Face {
                family,
                weight,
                italic,
            })
            .collect();
        if !faces.is_empty() {
            let mut lists: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            for f in &faces {
                let slant = if f.italic { " italic" } else { "" };
                let of = lists.entry(f.family).or_default();
                of.push(format!("{}{slant}", f.weight));
            }
            let lists: Vec<String> = lists
                .iter()
                .map(|(f, w)| format!("{f} {}", w.join(", ")))
                .collect();
            let _ = write!(out, "Fonts: {}.", lists.join("; "));
            if let Some(url) = fonts::google_css(&faces) {
                let _ = write!(out, " {url}");
            }
            out.push('\n');
        }
        if !self.pictures.is_empty() {
            out += "Pictures, to copy into the project's public folder:\n";
            for (url, name) in &self.pictures {
                if let Some(p) = server::asset_path(url) {
                    let _ = writeln!(out, "{} -> public/images/{name}", p.display());
                }
            }
        }
        out
    }
}

/// The font and color a text is drawn with, said or not.
fn text_basics(s: &Value) -> [(&'static str, String); 2] {
    let of = |k: &str, or: &str| {
        let own = s[k].as_str().filter(|v| !v.trim().is_empty());
        own.unwrap_or(or).to_string()
    };
    [
        ("fontFamily", of("fontFamily", "Inter")),
        ("color", of("color", "#000000")),
    ]
}

/// SVG markup as JSX that takes its size and color from where it's used, and the color it had. None if it isn't an
/// SVG or has a stylesheet, which would reach the rest of the page. Only what draws: no scripts, no other files.
/// `cover`: it fills its box, cut off where the shape differs.
fn drawing(svg: &str, tailwind: bool, cover: bool) -> Option<(String, Option<String>)> {
    let tree = roxmltree::Document::parse(svg).ok()?;
    let root = tree.root_element();
    let has = |tag: &str| tree.descendants().any(|n| n.tag_name().name() == tag);
    if root.tag_name().name() != "svg" || has("style") {
        return None;
    }
    let ids = tree.descendants().any(|n| n.attribute("id").is_some());
    // Two drawings on a page may both call something `a`.
    let mark = ids.then(|| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        svg.hash(&mut h);
        format!("d{:x}-", h.finish() & 0xff_ffff)
    });
    let mut out = String::new();
    element(root, mark.as_deref().unwrap_or(""), &mut out);
    let mut own = String::from(" className={className}");
    if !tailwind {
        own += " style={style}";
    }
    if cover && root.attribute("preserveAspectRatio").is_none() {
        own += " preserveAspectRatio=\"xMidYMid slice\"";
    }
    out.insert_str("<svg".len(), &own);
    let color = root
        .attribute("color")
        .filter(|_| svg.contains("currentColor"));
    Some((out, color.map(String::from)))
}

fn element(n: roxmltree::Node, mark: &str, out: &mut String) {
    let tag = n.tag_name().name();
    let root = n.parent().is_some_and(|p| p.is_root());
    if matches!(
        tag,
        "script" | "foreignObject" | "metadata" | "title" | "desc"
    ) {
        return;
    }
    let _ = write!(out, "<{tag}");
    if root {
        // Its size and color come from the layer, like any box's.
        let (w, h) = (n.attribute("width"), n.attribute("height"));
        if n.attribute("viewBox").is_none()
            && let (Some(w), Some(h)) = (w, h)
        {
            let px = |v: &str| v.trim_end_matches("px").to_string();
            let _ = write!(out, " viewBox=\"0 0 {} {}\"", px(w), px(h));
        }
    }
    for a in n.attributes() {
        let (name, v) = (a.name(), a.value());
        let own_size = root && matches!(name, "width" | "height" | "color" | "class" | "style");
        let link = name == "href" && !(v.starts_with('#') || v.starts_with("data:image/"));
        if own_size || link || name.starts_with("on") || matches!(name, "space" | "xmlns" | "role")
        {
            continue;
        }
        let v = match name {
            "id" => format!("{mark}{v}"),
            "href" => v.replacen('#', &format!("#{mark}"), usize::from(v.starts_with('#'))),
            _ => v.replace("url(#", &format!("url(#{mark}")),
        };
        if name == "style" {
            let s = crate::html::css_styles(&v);
            let s: Vec<String> = s.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let _ = write!(out, " style={{{{ {} }}}}", s.join(", "));
            continue;
        }
        let v = v.split_whitespace().collect::<Vec<_>>().join(" ");
        let _ = write!(out, " {}=\"{}\"", camel(name), v.replace('"', "&quot;"));
    }
    let at = out.len();
    out.push('>');
    for c in n.children() {
        if c.is_element() {
            element(c, mark, out);
        } else if let Some(t) = c.text().filter(|t| !t.trim().is_empty()) {
            *out += &doc::jsx_text(t.trim());
        }
    }
    if out.len() == at + 1 {
        out.truncate(at);
        *out += " />";
    } else {
        let _ = write!(out, "</{tag}>");
    }
}

/// `stroke-width` → `strokeWidth`, as React wants it.
fn camel(name: &str) -> String {
    if name == "class" {
        return "className".into();
    }
    if name.starts_with("data-") || name.starts_with("aria-") {
        return name.into();
    }
    let mut out = String::new();
    for (i, w) in name.split('-').enumerate() {
        match (i, w.chars().next()) {
            (1.., Some(c)) => {
                out.push(c.to_ascii_uppercase());
                out += &w[c.len_utf8()..];
            }
            _ => out += w,
        }
    }
    out
}
