//! Tailwind both ways: node styles → classes (designs as code, see `code`) and classes → styles (pasting HTML).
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

pub fn fmt(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `[value]` with spaces as underscores, Tailwind's arbitrary-value syntax.
fn arb(v: &str) -> String {
    let v = v.trim().replace('"', "'").replace(", ", ",");
    format!("[{}]", v.split_whitespace().collect::<Vec<_>>().join("_"))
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
        Value::String(s) if s.trim() == "auto" => "auto".into(),
        Value::String(s) if canvas::num(v).is_none() => arb(s),
        _ => space(canvas::num(v).unwrap_or(0.0)),
    }
}

/// A color as it's written after `bg-`: a theme color's name, else the exact one. Not Tailwind's own names, whose
/// colors changed between its versions.
fn color(c: &str) -> String {
    match c.trim().to_ascii_lowercase().as_str() {
        "#ffffff" | "#fff" | "white" => return "white".into(),
        "#000000" | "#000" | "black" => return "black".into(),
        "transparent" => return "transparent".into(),
        _ => {}
    }
    let token = c.trim().strip_prefix("var(--color-");
    match token.and_then(|t| t.strip_suffix(')')) {
        Some(name) if !name.contains([',', '(']) => name.into(),
        _ => arb(c),
    }
}

/// `4`, or `[17px]`, with its minus in front: `-mt-4`.
fn signed(prefix: &str, v: &Value) -> Option<String> {
    Some(match (v.as_str().map(str::trim), canvas::num(v)) {
        (Some("auto"), _) => format!("{prefix}-auto"),
        (_, Some(n)) if n < 0.0 => format!("-{prefix}-{}", space(-n)),
        (_, Some(n)) => format!("{prefix}-{}", space(n)),
        (Some(css), _) => format!("{prefix}-{}", arb(css)),
        _ => return None,
    })
}

/// One border's classes: `border-b border-dashed border-b-[#eee]`.
fn line(prefix: &str, css: &str) -> String {
    let (w, c) = canvas::border(css);
    if w == 0.0 {
        return format!("{prefix}-0");
    }
    let wide = match w {
        2.0 | 4.0 | 8.0 => fmt(w),
        _ => arb(&format!("{}px", fmt(w))),
    };
    let mut out = match (w == 1.0, prefix) {
        // Without a number it's 3px in Tailwind 3.
        (true, "outline") => "outline outline-1".into(),
        (true, _) => prefix.to_string(),
        (_, "outline") => format!("outline outline-{wide}"),
        _ => format!("{prefix}-{wide}"),
    };
    let kind = canvas::words(css).find(|w| matches!(*w, "dashed" | "dotted" | "double"));
    if let Some(kind) = kind {
        out += &format!(" {}-{kind}", prefix.split('-').next().unwrap_or(prefix));
    }
    out + &format!(" {prefix}-{}", color(&c))
}

/// The order classes are written in: where a box is, how it lays out, its size, then its looks and its text's.
const ORDER: &[&str] = &[
    "position",
    "top",
    "right",
    "bottom",
    "left",
    "zIndex",
    "gridArea",
    "gridColumn",
    "gridRow",
    "display",
    "flexDirection",
    "flexWrap",
    "gridTemplateColumns",
    "gridTemplateRows",
    "gridAutoFlow",
    "gridAutoColumns",
    "gridAutoRows",
    "placeItems",
    "alignItems",
    "justifyItems",
    "alignContent",
    "justifyContent",
    "gap",
    "rowGap",
    "columnGap",
    "alignSelf",
    "justifySelf",
    "placeSelf",
    "flex",
    "flexGrow",
    "flexShrink",
    "flexBasis",
    "width",
    "minWidth",
    "maxWidth",
    "height",
    "minHeight",
    "maxHeight",
    "aspectRatio",
    "margin",
    "marginTop",
    "marginRight",
    "marginBottom",
    "marginLeft",
    "padding",
    "overflow",
    "borderRadius",
    "border",
    "borderTop",
    "borderRight",
    "borderBottom",
    "borderLeft",
    "outline",
    "background",
    "backgroundColor",
    "backgroundImage",
    "backgroundSize",
    "backgroundPosition",
    "fill",
    "stroke",
    "strokeWidth",
    "fontFamily",
    "fontSize",
    "fontWeight",
    "fontStyle",
    "lineHeight",
    "letterSpacing",
    "textAlign",
    "textTransform",
    "textDecoration",
    "whiteSpace",
    "color",
];

/// Tailwind classes for `s`, plus whatever has no class (left as inline style). `root` drops the artboard's
/// position. They mean the same in Tailwind 3 and 4.
pub fn classes(s: &Map<String, Value>, root: bool) -> (Vec<String>, Map<String, Value>) {
    let mut out = vec![];
    let mut rest = Map::new();
    let str_of = |k: &str| s.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let absolute = str_of("position") == "absolute" && !root;
    let mut styles = doc::sorted(s);
    let rank = |k: &str| ORDER.iter().position(|o| *o == k).unwrap_or(ORDER.len());
    styles.sort_by_key(|(k, _)| rank(k));
    // Padding as the fewest classes that say it, whichever keys it's in.
    let sides = |all: &str,
                 x: &'static str,
                 y: &'static str,
                 each: [&'static str; 4],
                 [t, r, b, l]: [Value; 4]| {
        let of = |p: &str, v: &Value| signed(p, v);
        let list = if t == r && r == b && b == l {
            vec![of(all, &t)]
        } else {
            let [pt, pr, pb, pl] = each;
            let one =
                |both: &'static str, a: (&'static str, Value), b: (&'static str, Value)| match a.1
                    == b.1
                {
                    true => vec![(both, a.1)],
                    false => vec![a, b],
                };
            let mut list = one(x, (pr, r), (pl, l));
            list.extend(one(y, (pt, t), (pb, b)));
            list.retain(|(_, v)| canvas::num(v) != Some(0.0));
            list.iter().map(|(p, v)| of(p, v)).collect()
        };
        list.into_iter().flatten().collect::<Vec<_>>().join(" ")
    };
    let mut padded = false;
    let norm = |v: &str| match v {
        "start" => "flex-start".to_string(),
        "end" => "flex-end".to_string(),
        v => v.to_string(),
    };
    for (k, v) in styles {
        let sv = v.as_str().unwrap_or("").trim();
        let n = canvas::num(v);
        let named = |list: &[(&str, &str)], p: &str| {
            let a = list.iter().find(|a| a.1 == norm(sv));
            a.map(|a| format!("{p}-{}", a.0))
        };
        let c: Option<String> = match k.as_str() {
            "display" => match sv {
                "flex" | "grid" | "block" => Some(sv.into()),
                "none" => Some("hidden".into()),
                _ => None,
            },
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
            "justifyItems" => named(ALIGN, "justify-items"),
            "justifySelf" => named(ALIGN, "justify-self"),
            "placeItems" => named(ALIGN, "place-items"),
            "placeSelf" => named(ALIGN, "place-self"),
            "alignContent" => named(JUSTIFY, "content"),
            "alignItems" => named(ALIGN, "items"),
            "alignSelf" => named(ALIGN, "self"),
            "justifyContent" => named(JUSTIFY, "justify"),
            "flexDirection" => Some(
                match sv {
                    "column" => "flex-col",
                    "row-reverse" => "flex-row-reverse",
                    "column-reverse" => "flex-col-reverse",
                    _ => "", // a row to begin with
                }
                .into(),
            ),
            "flexWrap" if sv == "wrap" => Some("flex-wrap".into()),
            "flexWrap" if sv == "nowrap" => Some(String::new()),
            "flex" => Some(match sv {
                "1" | "1 1 0" | "1 1 0%" | "1 1 0px" => "flex-1".into(),
                "" if n == Some(1.0) => "flex-1".into(),
                "auto" | "1 1 auto" => "flex-auto".into(),
                "none" | "0 0 auto" => "flex-none".into(),
                _ => format!("flex-{}", arb(&n.map_or(sv.into(), fmt))),
            }),
            "flexBasis" => signed("basis", v),
            "gap" => match canvas::four(v).map(|g| [canvas::num(&g[0]), canvas::num(&g[1])]) {
                Some([Some(r), Some(c)]) if r == c => Some(format!("gap-{}", space(r))),
                Some([Some(r), Some(c)]) => Some(format!("gap-x-{} gap-y-{}", space(c), space(r))),
                _ => None,
            },
            "rowGap" | "columnGap" if s.get("rowGap") == s.get("columnGap") => {
                let once = (k == "rowGap").then_some(n).flatten();
                Some(once.map_or(String::new(), |n| format!("gap-{}", space(n))))
            }
            "rowGap" => n.map(|n| format!("gap-y-{}", space(n))),
            "columnGap" => n.map(|n| format!("gap-x-{}", space(n))),
            "padding" | "paddingTop" | "paddingRight" | "paddingBottom" | "paddingLeft" => {
                let all = canvas::padding(s).map(|p| json!(p));
                let once = !std::mem::replace(&mut padded, true);
                let css = || sides("p", "px", "py", ["pt", "pr", "pb", "pl"], all);
                Some(if once { css() } else { String::new() })
            }
            "margin" => {
                canvas::four(v).map(|m| sides("m", "mx", "my", ["mt", "mr", "mb", "ml"], m))
            }
            "marginTop" => signed("mt", v),
            "marginRight" => signed("mr", v),
            "marginBottom" => signed("mb", v),
            "marginLeft" => signed("ml", v),
            "width" => Some(format!("w-{}", len(v))),
            "height" => Some(format!("h-{}", len(v))),
            "minWidth" => Some(format!("min-w-{}", len(v))),
            "maxWidth" => Some(format!("max-w-{}", len(v))),
            "minHeight" => Some(format!("min-h-{}", len(v))),
            "maxHeight" => Some(format!("max-h-{}", len(v))),
            "aspectRatio" => Some(match n {
                Some(n) if n == 1.0 => "aspect-square".into(),
                Some(n) => format!("aspect-{}", arb(&fmt(n))),
                None => format!("aspect-{}", arb(&sv.replace(' ', ""))),
            }),
            "position" => match sv {
                "absolute" if absolute => Some("absolute".into()),
                "relative" => Some("relative".into()),
                _ => Some(String::new()),
            },
            "left" | "top" | "right" | "bottom" if absolute => match len(v).as_str() {
                "full" => Some(format!("{k}-full")),
                _ => signed(k, v),
            },
            "left" | "top" if root => Some(String::new()),
            "zIndex" => n.map(|n| format!("z-{}", arb(&fmt(n)))),
            "rotate" => Some(format!("rotate-{}", arb(sv))),
            "background" | "backgroundColor"
                if !sv.contains("gradient(") && !sv.contains("url(") =>
            {
                Some(format!("bg-{}", color(sv)))
            }
            // One picture or gradient; a shorthand with more in it isn't a `bg-[…]`.
            "background" | "backgroundImage"
                if canvas::words(sv).count() == 1 || k == "backgroundImage" =>
            {
                Some(format!("bg-{}", arb(sv)))
            }
            "backgroundSize" => Some(match sv {
                "cover" => "bg-cover".into(),
                "contain" => "bg-contain".into(),
                _ => format!("bg-{}", arb(&format!("length:{sv}"))),
            }),
            "backgroundPosition" if sv == "center" => Some("bg-center".into()),
            "backgroundRepeat" if sv == "no-repeat" => Some("bg-no-repeat".into()),
            "fill" | "stroke" => Some(format!(
                "{k}-{}",
                if sv == "none" { sv.into() } else { color(sv) }
            )),
            "strokeWidth" => n.map(|n| format!("stroke-{}", arb(&format!("{}px", fmt(n))))),
            "color" => Some(format!("text-{}", color(sv))),
            "fontFamily" => Some(match sv.starts_with("var(") {
                true => format!("font-[family-name:{sv}]"),
                false => format!("font-{}", arb(&quoted(sv))),
            }),
            // A named size sets the line height too, so only beside one of its own.
            "fontSize" => n.map(|n| {
                let size = TEXT
                    .iter()
                    .find(|t| t.1 == n && s.contains_key("lineHeight"));
                size.map_or_else(
                    || format!("text-{}", arb(&format!("{}px", fmt(n)))),
                    |t| format!("text-{}", t.0),
                )
            }),
            "fontWeight" => Some(canvas::weight(s))
                .and_then(|w| WEIGHT.iter().find(|x| x.1 == w))
                .map(|w| format!("font-{}", w.0)),
            "fontStyle" => Some(
                if canvas::italic(s) {
                    "italic"
                } else {
                    "not-italic"
                }
                .into(),
            ),
            "lineHeight" => Some(match (v.as_f64(), n) {
                (Some(x), _) => LEADING
                    .iter()
                    .find(|l| l.1 == x)
                    .map_or(format!("leading-{}", arb(&fmt(x as f32))), |l| {
                        format!("leading-{}", l.0)
                    }),
                (_, Some(px)) if sv.ends_with("px") => format!("leading-{}", space(px)),
                _ => format!("leading-{}", arb(sv)),
            }),
            "letterSpacing" => Some(match (v.as_f64(), TRACKING.iter().find(|t| t.1 == sv)) {
                (Some(0.0), _) => "tracking-normal".into(),
                (_, Some(t)) => format!("tracking-{}", t.0),
                (Some(x), _) => format!("tracking-{}", arb(&format!("{}px", fmt(x as f32)))),
                _ => format!("tracking-{}", arb(sv)),
            }),
            "textAlign" => Some(format!("text-{sv}")),
            "textTransform" if sv != "none" => Some(sv.into()),
            "textDecoration" | "textDecorationLine"
                if matches!(sv, "underline" | "line-through") =>
            {
                Some(sv.into())
            }
            "textDecoration" if sv == "none" => Some("no-underline".into()),
            "whiteSpace" => Some(format!("whitespace-{sv}")),
            "borderRadius" => Some(match n {
                // `rounded-sm` is 2px in Tailwind 3 and 4px in 4.
                Some(n) => ROUNDED
                    .iter()
                    .find(|r| (r.1 == n || n > 999.0 && r.1 > 999.0) && r.0 != "rounded-sm")
                    .map_or_else(
                        || format!("rounded-{}", arb(&format!("{}px", fmt(n)))),
                        |r| r.0.to_string(),
                    ),
                None => format!("rounded-{}", arb(sv)),
            }),
            "borderTopLeftRadius" => {
                n.map(|n| format!("rounded-tl-{}", arb(&format!("{}px", fmt(n)))))
            }
            "borderTopRightRadius" => {
                n.map(|n| format!("rounded-tr-{}", arb(&format!("{}px", fmt(n)))))
            }
            "borderBottomLeftRadius" => {
                n.map(|n| format!("rounded-bl-{}", arb(&format!("{}px", fmt(n)))))
            }
            "borderBottomRightRadius" => {
                n.map(|n| format!("rounded-br-{}", arb(&format!("{}px", fmt(n)))))
            }
            "opacity" => n.map(|n| match (n * 100.0).round() {
                p if p % 5.0 == 0.0 && (p / 100.0 - n).abs() < 1e-4 => format!("opacity-{p}"),
                _ => format!("opacity-{}", arb(&fmt(n))),
            }),
            "overflow" => Some(format!("overflow-{sv}")),
            "flexGrow" => n.map(|n| match n {
                0.0 => "grow-0".into(),
                1.0 => "grow".into(),
                n => format!("grow-{}", arb(&fmt(n))),
            }),
            "flexShrink" => n.map(|n| match n {
                0.0 => "shrink-0".into(),
                1.0 => "shrink".into(),
                n => format!("shrink-{}", arb(&fmt(n))),
            }),
            "mixBlendMode" => Some(format!("mix-blend-{sv}")),
            "boxShadow" => Some(format!("shadow-{}", arb(sv))),
            "border" | "outline" => Some(line(k, sv)),
            "borderTop" => Some(line("border-t", sv)),
            "borderRight" => Some(line("border-r", sv)),
            "borderBottom" => Some(line("border-b", sv)),
            "borderLeft" => Some(line("border-l", sv)),
            "boxSizing" if sv == "border-box" => Some(String::new()),
            _ => None,
        };
        match c {
            Some(c) => out.extend(c.split_whitespace().map(String::from)),
            None => {
                rest.insert(k.clone(), v.clone());
            }
        }
    }
    (out, rest)
}

/// A font list with every name in single quotes, so it can stand in a `className`.
fn quoted(list: &str) -> String {
    let generic = ["serif", "sans-serif", "monospace", "system-ui", "cursive"];
    let one = |f: &str| match f.trim().trim_matches(['"', '\'']) {
        g if generic.contains(&g) => g.to_string(),
        f => format!("'{f}'"),
    };
    canvas::split_args(list)
        .into_iter()
        .map(one)
        .collect::<Vec<_>>()
        .join(",")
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

/// The sides in the end of a class like `px` or `border-t`, as top 0, right 1, bottom 2, left 3.
fn on(sides: &str) -> &'static [usize] {
    match sides {
        "x" => &[1, 3],
        "y" => &[0, 2],
        "t" => &[0],
        "r" => &[1],
        "b" => &[2],
        "l" => &[3],
        _ => &[0, 1, 2, 3],
    }
}

fn turn(v: Value, minus: bool) -> Value {
    match canvas::num(&v) {
        Some(n) if minus => json!(-n),
        _ => v,
    }
}

/// Styles for a `class` attribute. Unknown classes are ignored.
pub fn styles(class: &str) -> Map<String, Value> {
    let mut s = Map::new();
    // Top, right, bottom, left.
    let mut pad = [None::<f32>; 4];
    let mut lines: [(Option<f32>, Option<String>); 4] = Default::default();
    let mut dashes = "solid";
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
            "grow" => set("flexGrow", json!(1)),
            "flex-1" => set("flex", json!(1)),
            "flex-auto" | "flex-none" => set("flex", json!(&c[5..])),
            "shrink-0" => set("flexShrink", json!(0)),
            "border-dashed" | "border-dotted" | "border-double" => dashes = &c[7..],
            "absolute" | "relative" => set("position", json!(c)),
            "italic" => set("fontStyle", json!("italic")),
            "underline" | "line-through" => set("textDecoration", json!(c)),
            "font-serif" => set("fontFamily", json!("serif")),
            "font-mono" => set("fontFamily", json!("monospace")),
            "bg-cover" => set("backgroundSize", json!("cover")),
            "bg-contain" => set("backgroundSize", json!("contain")),
            "bg-center" => set("backgroundPosition", json!("center")),
            "outline" => {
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
                // A minus in front is only for margins and places.
                let (minus, plain) = c.strip_prefix('-').map_or((false, c), |c| (true, c));
                let (prefix, v) = plain.split_once('-').unwrap_or((plain, ""));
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
                    "flex" => arbitrary(v)
                        .into_iter()
                        .for_each(|x| set("flex", crate::html::value("flex", &x))),
                    "gap" => px(v).into_iter().for_each(|x| set("gap", x)),
                    "gap-x" => px(v).into_iter().for_each(|x| set("columnGap", x)),
                    "gap-y" => px(v).into_iter().for_each(|x| set("rowGap", x)),
                    "w" => px(v).into_iter().for_each(|x| set("width", x)),
                    "h" => px(v).into_iter().for_each(|x| set("height", x)),
                    "min-w" => px(v).into_iter().for_each(|x| set("minWidth", x)),
                    "max-w" => px(v).into_iter().for_each(|x| set("maxWidth", x)),
                    "min-h" => px(v).into_iter().for_each(|x| set("minHeight", x)),
                    "max-h" => px(v).into_iter().for_each(|x| set("maxHeight", x)),
                    "left" | "top" | "right" | "bottom" => {
                        px(v).into_iter().for_each(|x| set(&prefix, turn(x, minus)))
                    }
                    "m" | "mx" | "my" | "mt" | "mr" | "mb" | "ml" => {
                        let all = ["marginTop", "marginRight", "marginBottom", "marginLeft"];
                        let v = if v == "auto" { Some(json!(v)) } else { px(v) };
                        for (side, v) in on(&prefix[1..]).iter().zip(std::iter::repeat(v)) {
                            v.into_iter().for_each(|x| set(all[*side], turn(x, minus)));
                        }
                    }
                    "border" => {
                        let (at, v) = match v.split_once('-') {
                            Some((side @ ("t" | "r" | "b" | "l" | "x" | "y"), v)) => (side, v),
                            _ if ["t", "r", "b", "l", "x", "y"].contains(&v) => (v, ""),
                            _ => ("", v),
                        };
                        let width = match v {
                            "" => Some(1.0),
                            v => arbitrary(v).map_or(v.parse().ok(), |a| {
                                a.strip_suffix("px").and_then(|n| n.parse().ok())
                            }),
                        };
                        let color = col(v).and_then(|c| c.as_str().map(String::from));
                        for side in on(at) {
                            match width {
                                Some(w) => lines[*side].0 = Some(w),
                                None => lines[*side].1 = color.clone().or(lines[*side].1.take()),
                            }
                        }
                    }
                    "p" | "px" | "py" | "pt" | "pr" | "pb" | "pl" => {
                        if let Some(n) = px(v).and_then(|x| x.as_f64()) {
                            let n = Some(n as f32);
                            for &i in on(&prefix[1..]) {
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
                    "font" => match (WEIGHT.iter().find(|w| w.0 == v), arbitrary(v)) {
                        (Some(w), _) => set("fontWeight", json!(w.1)),
                        (_, Some(family)) if family.parse::<f32>().is_err() => {
                            let family = family.trim_start_matches("family-name:");
                            set("fontFamily", json!(family));
                        }
                        (_, Some(weight)) => set("fontWeight", crate::html::value("", &weight)),
                        _ => {}
                    },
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
                    "outline" => {
                        let k = "outline";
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
    let line = |(w, c): &(Option<f32>, Option<String>)| {
        let w = w.filter(|w| *w > 0.0)?;
        let c = c.as_deref().unwrap_or("#E5E7EB");
        Some(json!(format!("{}px {dashes} {c}", fmt(w))))
    };
    if lines.iter().all(|l| *l == lines[0]) {
        s.extend(line(&lines[0]).map(|l| ("border".to_string(), l)));
    } else {
        let sides = ["borderTop", "borderRight", "borderBottom", "borderLeft"];
        let each = sides.iter().zip(&lines);
        s.extend(each.filter_map(|(k, l)| Some((k.to_string(), line(l)?))));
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
            "boxShadow": "0px 4px 16px 0px #00000040", "letterSpacing": "-0.02em", "lineHeight": 1.5, "writingMode": "vertical-rl" });
        let s = s.as_object().unwrap();
        let (cls, rest) = classes(s, false);
        assert_eq!(
            cls.join(" "),
            "flex flex-col items-center justify-between gap-5 w-[1440px] h-full px-4 py-2 rounded-[17px] border-2 \
            border-[#EF4444] bg-[#1D4ED8] text-2xl font-bold leading-normal tracking-[-0.02em] text-white \
            shadow-[0px_4px_16px_0px_#00000040] opacity-50"
        );
        assert_eq!(
            rest,
            *json!({ "writingMode": "vertical-rl" }).as_object().unwrap(),
            "no class for it: stays inline"
        );
        let back = styles(&cls.join(" "));
        for (k, v) in s.iter().filter(|(k, _)| *k != "writingMode") {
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
            Value::Object(styles(
                "-mt-2 mx-auto border-b border-dashed border-gray-200 font-['IBM_Plex_Sans'] flex-1"
            )),
            json!({ "marginTop": -8.0, "marginLeft": "auto", "marginRight": "auto", "borderBottom": "1px dashed #E5E7EB",
                "fontFamily": "'IBM Plex Sans'", "flex": 1 })
        );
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
            "col-span-2 row-span-full grid grid-cols-3 grid-rows-[auto_1fr] auto-rows-[120px] justify-items-center \
            content-between"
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
}
