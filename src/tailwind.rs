//! Tailwind both ways: node styles → classes (Copy as React + Tailwind) and classes → styles (pasting HTML).
//! Scale values where the style matches one exactly, arbitrary values (`w-[1440px]`) otherwise.
use crate::{canvas, doc};
use serde_json::{Map, Value, json};

const SPACING: &[f32] = &[
    0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 14.0,
    16.0, 20.0, 24.0, 28.0, 32.0, 36.0, 40.0, 44.0, 48.0, 52.0, 56.0, 60.0, 64.0, 72.0, 80.0, 96.0,
];
const TEXT: &[(&str, f32)] = &[
    ("xs", 12.0),
    ("sm", 14.0),
    ("base", 16.0),
    ("lg", 18.0),
    ("xl", 20.0),
    ("2xl", 24.0),
    ("3xl", 30.0),
    ("4xl", 36.0),
    ("5xl", 48.0),
    ("6xl", 60.0),
    ("7xl", 72.0),
    ("8xl", 96.0),
    ("9xl", 128.0),
];
const WEIGHT: &[(&str, u32)] = &[
    ("thin", 100),
    ("extralight", 200),
    ("light", 300),
    ("normal", 400),
    ("medium", 500),
    ("semibold", 600),
    ("bold", 700),
    ("extrabold", 800),
    ("black", 900),
];
const ROUNDED: &[(&str, f32)] = &[
    ("rounded-none", 0.0),
    ("rounded-sm", 2.0),
    ("rounded", 4.0),
    ("rounded-md", 6.0),
    ("rounded-lg", 8.0),
    ("rounded-xl", 12.0),
    ("rounded-2xl", 16.0),
    ("rounded-3xl", 24.0),
    ("rounded-full", 9999.0),
];
const ALIGN: &[(&str, &str)] = &[
    ("start", "flex-start"),
    ("center", "center"),
    ("end", "flex-end"),
    ("stretch", "stretch"),
    ("baseline", "baseline"),
];
const JUSTIFY: &[(&str, &str)] = &[
    ("start", "flex-start"),
    ("center", "center"),
    ("end", "flex-end"),
    ("between", "space-between"),
    ("around", "space-around"),
    ("evenly", "space-evenly"),
];
/// Tailwind's default palette, shades 50–950 (a subset of hues).
const SHADES: &[u32] = &[50, 100, 200, 300, 400, 500, 600, 700, 800, 900, 950];
const PALETTE: &[(&str, [&str; 11])] = &[
    (
        "slate",
        [
            "f8fafc", "f1f5f9", "e2e8f0", "cbd5e1", "94a3b8", "64748b", "475569", "334155",
            "1e293b", "0f172a", "020617",
        ],
    ),
    (
        "gray",
        [
            "f9fafb", "f3f4f6", "e5e7eb", "d1d5db", "9ca3af", "6b7280", "4b5563", "374151",
            "1f2937", "111827", "030712",
        ],
    ),
    (
        "zinc",
        [
            "fafafa", "f4f4f5", "e4e4e7", "d4d4d8", "a1a1aa", "71717a", "52525b", "3f3f46",
            "27272a", "18181b", "09090b",
        ],
    ),
    (
        "neutral",
        [
            "fafafa", "f5f5f5", "e5e5e5", "d4d4d4", "a3a3a3", "737373", "525252", "404040",
            "262626", "171717", "0a0a0a",
        ],
    ),
    (
        "red",
        [
            "fef2f2", "fee2e2", "fecaca", "fca5a5", "f87171", "ef4444", "dc2626", "b91c1c",
            "991b1b", "7f1d1d", "450a0a",
        ],
    ),
    (
        "orange",
        [
            "fff7ed", "ffedd5", "fed7aa", "fdba74", "fb923c", "f97316", "ea580c", "c2410c",
            "9a3412", "7c2d12", "431407",
        ],
    ),
    (
        "amber",
        [
            "fffbeb", "fef3c7", "fde68a", "fcd34d", "fbbf24", "f59e0b", "d97706", "b45309",
            "92400e", "78350f", "451a03",
        ],
    ),
    (
        "yellow",
        [
            "fefce8", "fef9c3", "fef08a", "fde047", "facc15", "eab308", "ca8a04", "a16207",
            "854d0e", "713f12", "422006",
        ],
    ),
    (
        "green",
        [
            "f0fdf4", "dcfce7", "bbf7d0", "86efac", "4ade80", "22c55e", "16a34a", "15803d",
            "166534", "14532d", "052e16",
        ],
    ),
    (
        "emerald",
        [
            "ecfdf5", "d1fae5", "a7f3d0", "6ee7b7", "34d399", "10b981", "059669", "047857",
            "065f46", "064e3b", "022c22",
        ],
    ),
    (
        "teal",
        [
            "f0fdfa", "ccfbf1", "99f6e4", "5eead4", "2dd4bf", "14b8a6", "0d9488", "0f766e",
            "115e59", "134e4a", "042f2e",
        ],
    ),
    (
        "sky",
        [
            "f0f9ff", "e0f2fe", "bae6fd", "7dd3fc", "38bdf8", "0ea5e9", "0284c7", "0369a1",
            "075985", "0c4a6e", "082f49",
        ],
    ),
    (
        "blue",
        [
            "eff6ff", "dbeafe", "bfdbfe", "93c5fd", "60a5fa", "3b82f6", "2563eb", "1d4ed8",
            "1e40af", "1e3a8a", "172554",
        ],
    ),
    (
        "indigo",
        [
            "eef2ff", "e0e7ff", "c7d2fe", "a5b4fc", "818cf8", "6366f1", "4f46e5", "4338ca",
            "3730a3", "312e81", "1e1b4b",
        ],
    ),
    (
        "violet",
        [
            "f5f3ff", "ede9fe", "ddd6fe", "c4b5fd", "a78bfa", "8b5cf6", "7c3aed", "6d28d9",
            "5b21b6", "4c1d95", "2e1065",
        ],
    ),
    (
        "purple",
        [
            "faf5ff", "f3e8ff", "e9d5ff", "d8b4fe", "c084fc", "a855f7", "9333ea", "7e22ce",
            "6b21a8", "581c87", "3b0764",
        ],
    ),
    (
        "pink",
        [
            "fdf2f8", "fce7f3", "fbcfe8", "f9a8d4", "f472b6", "ec4899", "db2777", "be185d",
            "9d174d", "831843", "500724",
        ],
    ),
    (
        "rose",
        [
            "fff1f2", "ffe4e6", "fecdd3", "fda4af", "fb7185", "f43f5e", "e11d48", "be123c",
            "9f1239", "881337", "4c0519",
        ],
    ),
];

fn fmt(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `[value]` with spaces as underscores, Tailwind's arbitrary-value syntax.
fn arb(v: &str) -> String {
    format!("[{}]", v.trim().replace(' ', "_"))
}

/// A spacing length: the scale step when there is one, else `[Npx]`.
fn space(px: f32) -> String {
    SPACING
        .iter()
        .find(|s| *s * 4.0 == px)
        .map_or_else(|| arb(&format!("{}px", fmt(px))), |s| fmt(*s))
}

fn len(v: &Value) -> String {
    match v {
        Value::String(s) if s.trim() == "100%" => "full".into(),
        Value::String(s) if s.trim() == "fit-content" => "fit".into(),
        Value::String(s) if canvas::num(v).is_none() => arb(s),
        _ => space(canvas::num(v).unwrap_or(0.0)),
    }
}

fn color(c: &str) -> String {
    let lower = c.trim().to_ascii_lowercase();
    match lower.as_str() {
        "#ffffff" | "#fff" | "white" => return "white".into(),
        "#000000" | "#000" | "black" => return "black".into(),
        "transparent" => return "transparent".into(),
        _ => {}
    }
    for (hue, hexes) in PALETTE {
        if let Some(i) = hexes.iter().position(|h| lower == format!("#{h}")) {
            return format!("{hue}-{}", SHADES[i]);
        }
    }
    arb(c)
}

/// Tailwind classes for `s`, plus whatever has no class (left as inline style). `root` drops the artboard's position.
pub fn classes(s: &Map<String, Value>, root: bool) -> (Vec<String>, Map<String, Value>) {
    let mut out = vec![];
    let mut rest = Map::new();
    let str_of = |k: &str| s.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let absolute = str_of("position") == "absolute";
    if absolute && !root {
        out.push("absolute".into());
    }
    for (k, v) in doc::sorted(s) {
        let sv = v.as_str().unwrap_or("");
        let n = canvas::num(v);
        let c: Option<String> = match k.as_str() {
            "display" if sv == "flex" => Some("flex".into()),
            "display" if sv == "grid" => Some("grid".into()),
            "display" if sv == "none" => Some("hidden".into()),
            "gridTemplateColumns" | "gridTemplateRows" => {
                let p = if k.ends_with("Rows") { "rows" } else { "cols" };
                let css = n.map_or(sv.to_string(), |n| format!("{}px", fmt(n)));
                // Tailwind's own are `minmax(0, 1fr)`.
                Some(
                    match crate::grid::equal(v).filter(|_| sv.contains("minmax(0")) {
                        Some(n) => format!("grid-{p}-{n}"),
                        None => format!("grid-{p}-{}", arb(&css)),
                    },
                )
            }
            "gridColumn" | "gridRow" => {
                let p = if k == "gridRow" { "row" } else { "col" };
                Some(match (sv.strip_prefix("span "), sv) {
                    (Some(n), _) if n.parse::<u16>().is_ok() => format!("{p}-span-{n}"),
                    (_, "1 / -1") => format!("{p}-span-full"),
                    (_, "") => format!("{p}-start-{}", fmt(n.unwrap_or(1.0))),
                    _ => format!("{p}-{}", arb(sv)),
                })
            }
            "gridAutoFlow" => Some(match sv {
                "column" => "grid-flow-col".into(),
                "dense" | "row dense" => "grid-flow-row-dense".into(),
                "column dense" => "grid-flow-col-dense".into(),
                _ => "grid-flow-row".into(),
            }),
            "gridAutoRows" | "gridAutoColumns" => {
                let p = if k.ends_with("Rows") { "rows" } else { "cols" };
                let css = n.map_or(sv.to_string(), |n| format!("{}px", fmt(n)));
                Some(format!("auto-{p}-{}", arb(&css)))
            }
            "justifyItems" | "justifySelf" | "placeItems" | "placeSelf" => {
                let p = k.replace("Items", "-items").replace("Self", "-self");
                let same = |a: &&(&str, &str)| {
                    a.1.trim_start_matches("flex-") == sv.trim_start_matches("flex-")
                };
                ALIGN.iter().find(same).map(|a| format!("{p}-{}", a.0))
            }
            "alignContent" => JUSTIFY
                .iter()
                .find(|a| a.1 == sv)
                .map(|a| format!("content-{}", a.0)),
            "flexDirection" => Some(
                match sv {
                    "column" => "flex-col",
                    "row-reverse" => "flex-row-reverse",
                    "column-reverse" => "flex-col-reverse",
                    _ => "flex-row",
                }
                .into(),
            ),
            "flexWrap" if sv == "wrap" => Some("flex-wrap".into()),
            "alignItems" => ALIGN
                .iter()
                .find(|a| a.1 == sv)
                .map(|a| format!("items-{}", a.0)),
            "alignSelf" => ALIGN
                .iter()
                .find(|a| a.1 == sv)
                .map(|a| format!("self-{}", a.0)),
            "justifyContent" => JUSTIFY
                .iter()
                .find(|a| a.1 == sv)
                .map(|a| format!("justify-{}", a.0)),
            "gap" => n.map(|n| format!("gap-{}", space(n))),
            "rowGap" => n.map(|n| format!("gap-y-{}", space(n))),
            "columnGap" => n.map(|n| format!("gap-x-{}", space(n))),
            "padding" | "paddingTop" | "paddingRight" | "paddingBottom" | "paddingLeft" => {
                Some(String::new())
            }
            "width" => Some(format!("w-{}", len(v))),
            "height" => Some(format!("h-{}", len(v))),
            "minWidth" => Some(format!("min-w-{}", len(v))),
            "maxWidth" => Some(format!("max-w-{}", len(v))),
            "left" | "top" | "position" if root => Some(String::new()),
            "position" => Some(String::new()),
            "left" | "top" | "right" | "bottom" if absolute => Some(format!("{k}-{}", len(v))),
            "background" | "backgroundColor"
                if !sv.contains("gradient(") && !sv.contains("url(") =>
            {
                Some(format!("bg-{}", color(sv)))
            }
            "background" | "backgroundImage" => Some(format!("bg-{}", arb(sv))),
            "backgroundSize" => Some(match sv {
                "cover" => "bg-cover".into(),
                "contain" => "bg-contain".into(),
                _ => format!("bg-{}", arb(&format!("length:{sv}"))),
            }),
            "backgroundPosition" if sv == "center" => Some("bg-center".into()),
            "color" => Some(format!("text-{}", color(sv))),
            "fontSize" => n.map(|n| {
                TEXT.iter().find(|t| t.1 == n).map_or_else(
                    || format!("text-{}", arb(&format!("{}px", fmt(n)))),
                    |t| format!("text-{}", t.0),
                )
            }),
            "fontWeight" => Some(canvas::weight(s))
                .and_then(|w| WEIGHT.iter().find(|x| x.1 == w))
                .map(|w| format!("font-{}", w.0)),
            "lineHeight" => Some(format!(
                "leading-{}",
                arb(&n.filter(|_| v.is_number()).map_or(sv.to_string(), fmt))
            )),
            "letterSpacing" => Some(format!(
                "tracking-{}",
                arb(&if v.is_number() {
                    format!("{}px", fmt(n.unwrap_or(0.0)))
                } else {
                    sv.to_string()
                })
            )),
            "textAlign" => Some(format!("text-{sv}")),
            "borderRadius" => n.map(|n| {
                ROUNDED.iter().find(|r| r.1 == n).map_or_else(
                    || format!("rounded-{}", arb(&format!("{}px", fmt(n)))),
                    |r| r.0.to_string(),
                )
            }),
            "opacity" => n.map(|n| format!("opacity-{}", arb(&fmt(n)))),
            "overflow" => Some(format!("overflow-{sv}")),
            "flexGrow" => n.map(|n| {
                if n == 1.0 {
                    "grow".into()
                } else {
                    format!("grow-{}", arb(&fmt(n)))
                }
            }),
            "flexShrink" => n.map(|n| {
                if n == 0.0 {
                    "shrink-0".into()
                } else {
                    format!("shrink-{}", arb(&fmt(n)))
                }
            }),
            "mixBlendMode" => Some(format!("mix-blend-{sv}")),
            "boxShadow" => Some(format!("shadow-{}", arb(sv))),
            "border" | "outline" => {
                let (w, c) = canvas::border(sv);
                let base = if w == 1.0 {
                    k.clone()
                } else {
                    format!("{k}-{}", arb(&format!("{}px", fmt(w))))
                };
                Some(format!("{base} {k}-{}", color(&c)))
            }
            _ => None,
        };
        match c {
            Some(c) if c.is_empty() => {}
            Some(c) => out.extend(c.split(' ').map(String::from)),
            None => {
                rest.insert(k.clone(), v.clone());
            }
        }
    }
    // Padding as the fewest classes that say it.
    if [
        "padding",
        "paddingTop",
        "paddingRight",
        "paddingBottom",
        "paddingLeft",
    ]
    .iter()
    .any(|k| s.contains_key(*k))
    {
        let [t, r, b, l] = canvas::padding(s);
        if t == r && r == b && b == l {
            out.push(format!("p-{}", space(t)));
        } else if t == b && l == r {
            out.push(format!("px-{}", space(l)));
            out.push(format!("py-{}", space(t)));
        } else {
            for (p, v) in [("pt", t), ("pr", r), ("pb", b), ("pl", l)] {
                out.push(format!("{p}-{}", space(v)));
            }
        }
    }
    (out, rest)
}

/// A node subtree as a React component with Tailwind classes.
pub fn to_react(d: &Value, id: &str) -> String {
    let label = d["nodes"][id]["label"].as_str().unwrap_or("Design");
    let mut name: String = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w[..1].to_uppercase() + &w[1..])
        .collect();
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        name = format!("Design{name}");
    }
    format!(
        "export default function {name}() {{\n  return (\n{}\n  );\n}}\n",
        jsx(d, id, 2, true)
    )
}

fn jsx(d: &Value, id: &str, depth: usize, root: bool) -> String {
    let n = &d["nodes"][id];
    let pad = "  ".repeat(depth);
    let attrs = |s: &Map<String, Value>, root: bool| {
        let (cls, rest) = classes(s, root);
        let mut attrs = String::new();
        if !cls.is_empty() {
            attrs += &format!(" className=\"{}\"", cls.join(" "));
        }
        if !rest.is_empty() {
            let style: Vec<String> = rest.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            attrs += &format!(" style={{{{ {} }}}}", style.join(", "));
        }
        attrs
    };
    let (layer, spans) = crate::rich::for_html(n);
    let words = crate::rich::markup(&spans, |s| attrs(s, false), doc::jsx_text);
    let attrs = attrs(&layer, root);
    let tag = if n["textValue"].is_string() {
        "p"
    } else {
        "div"
    };
    let inner: Vec<String> = match n["textValue"].as_str() {
        Some(_) => vec![format!("{pad}  {words}")],
        None if let Some(svg) = doc::path_svg(n, true) => vec![format!("{pad}  {svg}")],
        None => doc::children(d, id)
            .iter()
            .map(|c| jsx(d, c, depth + 1, false))
            .collect(),
    };
    if inner.is_empty() {
        format!("{pad}<{tag}{attrs} />")
    } else {
        format!("{pad}<{tag}{attrs}>\n{}\n{pad}</{tag}>", inner.join("\n"))
    }
}

/// Tailwind's named line heights, letter spacings and shadows ("" = the plain `shadow` class).
const LEADING: &[(&str, f64)] = &[
    ("none", 1.0),
    ("tight", 1.25),
    ("snug", 1.375),
    ("normal", 1.5),
    ("relaxed", 1.625),
    ("loose", 2.0),
];
const TRACKING: &[(&str, &str)] = &[
    ("tighter", "-0.05em"),
    ("tight", "-0.025em"),
    ("normal", "0em"),
    ("wide", "0.025em"),
    ("wider", "0.05em"),
    ("widest", "0.1em"),
];
const SHADOW: &[(&str, &str)] = &[
    (
        "",
        "0 1px 3px 0 rgb(0 0 0 / 0.1), 0 1px 2px -1px rgb(0 0 0 / 0.1)",
    ),
    ("none", "none"),
    ("sm", "0 1px 2px 0 rgb(0 0 0 / 0.05)"),
    (
        "md",
        "0 4px 6px -1px rgb(0 0 0 / 0.1), 0 2px 4px -2px rgb(0 0 0 / 0.1)",
    ),
    (
        "lg",
        "0 10px 15px -3px rgb(0 0 0 / 0.1), 0 4px 6px -4px rgb(0 0 0 / 0.1)",
    ),
    (
        "xl",
        "0 20px 25px -5px rgb(0 0 0 / 0.1), 0 8px 10px -6px rgb(0 0 0 / 0.1)",
    ),
    ("2xl", "0 25px 50px -12px rgb(0 0 0 / 0.25)"),
    ("inner", "inset 0 2px 4px 0 rgb(0 0 0 / 0.05)"),
];

/// The value in a class like `leading-[24px]`.
fn arbitrary(v: &str) -> Option<String> {
    let a = v.strip_prefix('[')?.strip_suffix(']')?;
    Some(a.replace('_', " "))
}

/// Styles for a `class` attribute. Unknown classes are ignored.
pub fn styles(class: &str) -> Map<String, Value> {
    let mut s = Map::new();
    let mut pad = [None::<f32>; 4]; // t r b l
    let px = |v: &str| -> Option<Value> {
        if let Some(a) = v.strip_prefix('[').and_then(|a| a.strip_suffix(']')) {
            let a = a.replace('_', " ");
            return Some(
                a.strip_suffix("px")
                    .and_then(|n| n.parse::<f64>().ok())
                    .map_or(json!(a), |n| json!(n)),
            );
        }
        match v {
            "full" => Some(json!("100%")),
            "fit" => Some(json!("fit-content")),
            "px" => Some(json!(1.0)),
            _ => v
                .parse::<f32>()
                .ok()
                .filter(|n| SPACING.contains(n))
                .map(|n| json!(n * 4.0)),
        }
    };
    let col = |v: &str| -> Option<Value> {
        if let Some(a) = v.strip_prefix('[').and_then(|a| a.strip_suffix(']')) {
            return Some(json!(a.replace('_', " ")));
        }
        match v {
            "white" => return Some(json!("#FFFFFF")),
            "black" => return Some(json!("#000000")),
            "transparent" => return Some(json!("transparent")),
            _ => {}
        }
        let (hue, shade) = v.rsplit_once('-')?;
        let i = SHADES.iter().position(|s| s.to_string() == shade)?;
        PALETTE
            .iter()
            .find(|p| p.0 == hue)
            .map(|p| json!(format!("#{}", p.1[i].to_uppercase())))
    };
    for c in class.split_whitespace() {
        // Responsive / state variants don't apply to a static design.
        if c.split('[').next().is_some_and(|c| c.contains(':')) {
            continue;
        }
        let mut set = |k: &str, v: Value| {
            s.insert(k.into(), v);
        };
        match c {
            "flex" | "grid" | "inline-flex" | "inline-grid" => set("display", json!(c)),
            "grid-flow-row" => set("gridAutoFlow", json!("row")),
            "grid-flow-col" => set("gridAutoFlow", json!("column")),
            "grid-flow-dense" | "grid-flow-row-dense" => set("gridAutoFlow", json!("dense")),
            "grid-flow-col-dense" => set("gridAutoFlow", json!("column dense")),
            "hidden" => set("display", json!("none")),
            "flex-col" => set("flexDirection", json!("column")),
            "flex-row" => set("flexDirection", json!("row")),
            "flex-col-reverse" => set("flexDirection", json!("column-reverse")),
            "flex-row-reverse" => set("flexDirection", json!("row-reverse")),
            "flex-wrap" => set("flexWrap", json!("wrap")),
            "grow" | "flex-1" => set("flexGrow", json!(1)),
            "shrink-0" => set("flexShrink", json!(0)),
            "absolute" | "relative" => set("position", json!(c)),
            "italic" => set("fontStyle", json!("italic")),
            "underline" | "line-through" => set("textDecoration", json!(c)),
            "font-serif" => set("fontFamily", json!("serif")),
            "font-mono" => set("fontFamily", json!("monospace")),
            "bg-cover" => set("backgroundSize", json!("cover")),
            "bg-contain" => set("backgroundSize", json!("contain")),
            "bg-center" => set("backgroundPosition", json!("center")),
            "border" | "outline" => {
                let cur = s
                    .get(c)
                    .and_then(|v| v.as_str())
                    .map(canvas::border)
                    .map_or("#E5E7EB".into(), |b| b.1);
                s.insert(c.into(), json!(format!("1px solid {cur}")));
            }
            "shadow" => set("boxShadow", json!(SHADOW[0].1)),
            "text-left" | "text-center" | "text-right" => set("textAlign", json!(&c[5..])),
            "rounded" | "rounded-none" | "rounded-sm" | "rounded-md" | "rounded-lg"
            | "rounded-xl" | "rounded-2xl" | "rounded-3xl" | "rounded-full" => set(
                "borderRadius",
                json!(ROUNDED.iter().find(|r| r.0 == c).unwrap().1),
            ),
            _ => {
                let Some((prefix, v)) = c.split_once('-') else {
                    continue;
                };
                // Two-part prefixes first.
                let (prefix, v) = match (prefix, v.split_once('-')) {
                    (
                        "gap" | "min" | "max" | "mix" | "grid" | "col" | "row" | "auto" | "justify"
                        | "place",
                        Some((p2, rest)),
                    ) if matches!(
                        p2,
                        "x" | "y"
                            | "w"
                            | "h"
                            | "blend"
                            | "cols"
                            | "rows"
                            | "span"
                            | "start"
                            | "end"
                            | "items"
                            | "self"
                    ) =>
                    {
                        (format!("{prefix}-{p2}"), rest)
                    }
                    _ => (prefix.to_string(), v),
                };
                match prefix.as_str() {
                    "grid-cols" | "grid-rows" | "auto-cols" | "auto-rows" => {
                        let own = match v {
                            "auto" => Some("auto".into()),
                            "min" => Some("min-content".into()),
                            "max" => Some("max-content".into()),
                            "fr" => Some("minmax(0, 1fr)".into()),
                            n if n.parse::<u16>().is_ok() => {
                                Some(format!("repeat({n}, minmax(0, 1fr))"))
                            }
                            v => arbitrary(v),
                        };
                        let (kind, axis) = prefix.split_once('-').unwrap_or_default();
                        let kind = if kind == "grid" { "Template" } else { "Auto" };
                        let axis = if axis == "rows" { "Rows" } else { "Columns" };
                        let key = format!("grid{kind}{axis}");
                        own.into_iter()
                            .for_each(|x| set(&key, crate::html::value(&key, &x)));
                    }
                    "col" | "row" | "col-span" | "row-span" | "col-start" | "row-start"
                    | "col-end" | "row-end" => {
                        let (axis, part) = prefix.split_once('-').unwrap_or((&prefix, ""));
                        let key = if axis == "row" {
                            "gridRow"
                        } else {
                            "gridColumn"
                        };
                        let v = arbitrary(v).unwrap_or(v.into());
                        match part {
                            "span" if v == "full" => set(key, json!("1 / -1")),
                            "span" => set(key, json!(format!("span {v}"))),
                            "start" => set(&format!("{key}Start"), json!(v)),
                            "end" => set(&format!("{key}End"), json!(v)),
                            _ => set(key, json!(v)),
                        }
                    }
                    "justify-items" | "justify-self" | "place-items" | "place-self" => {
                        let key = prefix.replace("-items", "Items").replace("-self", "Self");
                        let known = ALIGN.iter().find(|a| a.0 == v);
                        known.into_iter().for_each(|a| set(&key, json!(a.1)));
                    }
                    "content" => JUSTIFY
                        .iter()
                        .find(|a| a.0 == v)
                        .into_iter()
                        .for_each(|a| set("alignContent", json!(a.1))),
                    "items" => ALIGN
                        .iter()
                        .find(|a| a.0 == v)
                        .into_iter()
                        .for_each(|a| set("alignItems", json!(a.1))),
                    "self" => ALIGN
                        .iter()
                        .find(|a| a.0 == v)
                        .into_iter()
                        .for_each(|a| set("alignSelf", json!(a.1))),
                    "justify" => JUSTIFY
                        .iter()
                        .find(|a| a.0 == v)
                        .into_iter()
                        .for_each(|a| set("justifyContent", json!(a.1))),
                    "gap" => px(v).into_iter().for_each(|x| set("gap", x)),
                    "gap-x" => px(v).into_iter().for_each(|x| set("columnGap", x)),
                    "gap-y" => px(v).into_iter().for_each(|x| set("rowGap", x)),
                    "w" => px(v).into_iter().for_each(|x| set("width", x)),
                    "h" => px(v).into_iter().for_each(|x| set("height", x)),
                    "min-w" => px(v).into_iter().for_each(|x| set("minWidth", x)),
                    "max-w" => px(v).into_iter().for_each(|x| set("maxWidth", x)),
                    "left" | "top" | "right" | "bottom" => {
                        px(v).into_iter().for_each(|x| set(&prefix, x))
                    }
                    "p" | "px" | "py" | "pt" | "pr" | "pb" | "pl" => {
                        if let Some(n) = px(v).and_then(|x| x.as_f64()) {
                            let n = Some(n as f32);
                            let sides: &[usize] = match prefix.as_str() {
                                "p" => &[0, 1, 2, 3],
                                "px" => &[1, 3],
                                "py" => &[0, 2],
                                "pt" => &[0],
                                "pr" => &[1],
                                "pb" => &[2],
                                _ => &[3],
                            };
                            for &i in sides {
                                pad[i] = n;
                            }
                        }
                    }
                    "bg" => {
                        if let Some(a) = v.strip_prefix('[').and_then(|a| a.strip_suffix(']')) {
                            let a = a.replace('_', " ");
                            if let Some(size) = a.strip_prefix("length:") {
                                set("backgroundSize", json!(size));
                                continue;
                            }
                            let k = if a.contains("gradient(") || a.starts_with("url(") {
                                "backgroundImage"
                            } else {
                                "background"
                            };
                            set(k, json!(a));
                        } else if let Some(x) = col(v) {
                            set("background", x);
                        }
                    }
                    "text" => {
                        if let Some(t) = TEXT.iter().find(|t| t.0 == v) {
                            set("fontSize", json!(t.1));
                        } else if let Some(n) = v
                            .strip_prefix('[')
                            .and_then(|a| a.strip_suffix("px]"))
                            .and_then(|n| n.parse::<f64>().ok())
                        {
                            set("fontSize", json!(n));
                        } else if let Some(x) = col(v) {
                            set("color", x);
                        }
                    }
                    "font" => WEIGHT
                        .iter()
                        .find(|w| w.0 == v)
                        .into_iter()
                        .for_each(|w| set("fontWeight", json!(w.1))),
                    "leading" => {
                        let line = arbitrary(v)
                            .map(|a| crate::html::value("lineHeight", &a))
                            .or(LEADING.iter().find(|l| l.0 == v).map(|l| json!(l.1)))
                            .or(v
                                .parse::<f32>()
                                .ok()
                                .map(|n| json!(format!("{}px", n * 4.0))));
                        line.into_iter().for_each(|x| set("lineHeight", x));
                    }
                    "tracking" => arbitrary(v)
                        .or(TRACKING.iter().find(|t| t.0 == v).map(|t| t.1.into()))
                        .into_iter()
                        .for_each(|x| set("letterSpacing", json!(x))),
                    "rounded" => px(v).into_iter().for_each(|x| set("borderRadius", x)),
                    "opacity" => {
                        let a = v.trim_start_matches('[').trim_end_matches(']');
                        let n = a
                            .parse::<f64>()
                            .map(|n| if n > 1.0 { n / 100.0 } else { n });
                        n.into_iter().for_each(|n| set("opacity", json!(n)));
                    }
                    "overflow" => set("overflow", json!(v)),
                    "shadow" => arbitrary(v)
                        .or(SHADOW.iter().find(|s| s.0 == v).map(|s| s.1.into()))
                        .into_iter()
                        .for_each(|x| set("boxShadow", json!(x))),
                    "mix-blend" => set("mixBlendMode", json!(v)),
                    "border" | "outline" => {
                        let k = prefix.as_str();
                        let (w, c) = s
                            .get(k)
                            .and_then(|v| v.as_str())
                            .map(canvas::border)
                            .unwrap_or((1.0, "#E5E7EB".into()));
                        if let Some(n) = v
                            .strip_prefix('[')
                            .and_then(|a| a.strip_suffix("px]"))
                            .and_then(|n| n.parse::<f32>().ok())
                            .or(v.parse().ok())
                        {
                            s.insert(k.into(), json!(format!("{}px solid {c}", fmt(n))));
                        } else if let Some(x) = col(v).and_then(|x| x.as_str().map(String::from)) {
                            s.insert(k.into(), json!(format!("{}px solid {x}", fmt(w))));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if pad.iter().any(|p| p.is_some()) {
        let [t, r, b, l] = pad.map(|p| p.unwrap_or(0.0));
        s.insert(
            "padding".into(),
            json!(format!(
                "{}px {}px {}px {}px",
                fmt(t),
                fmt(r),
                fmt(b),
                fmt(l)
            )),
        );
    }
    s
}

/// Styles for pasted markup: Tailwind classes, then inline `style` on top.
pub fn attrs_styles(attrs: &[(String, String)]) -> Map<String, Value> {
    let mut s = attrs
        .iter()
        .find(|(k, _)| k == "class" || k == "classname")
        .map(|(_, v)| styles(v))
        .unwrap_or_default();
    s.extend(crate::html::inline_styles(attrs));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_to_classes_and_back() {
        let s = json!({ "display": "flex", "flexDirection": "column", "alignItems": "center", "justifyContent": "space-between",
            "gap": 20, "padding": "8px 16px", "width": 1440, "height": "100%", "background": "#1D4ED8", "color": "#FFFFFF",
            "fontSize": 24, "fontWeight": 700, "borderRadius": 17, "border": "2px solid #EF4444", "opacity": 0.5,
            "boxShadow": "0px 4px 16px 0px #00000040", "letterSpacing": "-0.02em", "lineHeight": 1.5, "zIndex": 3 });
        let s = s.as_object().unwrap();
        let (cls, rest) = classes(s, false);
        assert_eq!(
            cls.join(" "),
            "items-center bg-blue-700 border-[2px] border-red-500 rounded-[17px] shadow-[0px_4px_16px_0px_#00000040] text-white flex flex-col \
            text-2xl font-bold gap-5 h-full justify-between tracking-[-0.02em] leading-[1.5] opacity-[0.5] w-[1440px] px-4 py-2"
        );
        assert_eq!(
            rest,
            *json!({ "zIndex": 3 }).as_object().unwrap(),
            "no class for it: stays inline"
        );
        let back = styles(&cls.join(" "));
        for (k, v) in s.iter().filter(|(k, _)| *k != "zIndex") {
            let want = match k.as_str() {
                "padding" => json!("8px 16px 8px 16px"),
                "background" | "color" => json!(v.as_str().unwrap().to_uppercase()),
                _ => v.clone(),
            };
            let got = &back[k];
            assert!(
                got == &want
                    || canvas::num(got) == canvas::num(&want) && canvas::num(got).is_some(),
                "{k}: {got} != {want}"
            );
        }
        assert_eq!(
            styles("md:flex hover:bg-red-500 bg-[linear-gradient(90deg,_#000,_#fff)]")["backgroundImage"],
            "linear-gradient(90deg, #000, #fff)"
        );
        let grid = json!({ "display": "grid", "gridTemplateColumns": "repeat(3, minmax(0, 1fr))",
            "gridTemplateRows": "auto 1fr", "gridColumn": "span 2", "gridRow": "1 / -1", "gridAutoRows": "120px",
            "justifyItems": "center", "alignContent": "space-between" });
        let grid = grid.as_object().unwrap();
        let (cls, rest) = classes(grid, false);
        assert_eq!(
            cls.join(" "),
            "content-between grid auto-rows-[120px] col-span-2 row-span-full grid-cols-3 grid-rows-[auto_1fr] \
            justify-items-center"
        );
        assert!(rest.is_empty(), "{rest:?}");
        let mut back = styles(&cls.join(" "));
        assert_eq!(back.remove("gridAutoRows"), Some(json!(120.0)));
        let mut want = grid.clone();
        want.remove("gridAutoRows");
        assert_eq!(back, want);
        let s = styles("leading-6 tracking-tight shadow-lg bg-[length:100%_100%]");
        assert_eq!(s["lineHeight"], "24px");
        assert_eq!(s["letterSpacing"], "-0.025em");
        assert_eq!(canvas::shadows(s["boxShadow"].as_str().unwrap()).len(), 2);
        assert_eq!(classes(&s, false).0[0], "bg-[length:100%_100%]");
    }

    #[test]
    fn react_component() {
        let d = doc::welcome_file("w");
        let r = to_react(&d, "headline");
        assert!(r.starts_with("export default function Headline() {\n  return (\n    <div className=\"items-end flex flex-row gap-2.5 w-full\">"), "{r}");
        assert!(r.contains("<p className=\"text-neutral-950 text-[190px] font-black tracking-[-0.055em] leading-[1]\">"), "{r}");
        assert!(
            r.contains("<div className=\"bg-blue-700 rounded-[17px] h-[34px] w-[34px]\" />"),
            "{r}"
        );
    }
}
