//! Pictures a design brings along: inline SVG and `data:` images are saved next to the file as it's written,
//! `https:` ones are fetched. Drawing only ever reads files.
use crate::{canvas, doc, fonts, render, server, text};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex};

/// An SVG as a PNG sharp enough to be `shown` px wide (its own width if None) and zoomed in on a little, and the
/// PNG's scale.
pub fn svg_png(svg: &[u8], shown: Option<f32>) -> Option<(Vec<u8>, f32)> {
    use resvg::{tiny_skia, usvg};
    let opt = usvg::Options {
        fontdb: text::font_db(!svg.is_ascii()),
        // Pictures inside it, but never files on this computer: an agent may have written it.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..Default::default()
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(svg, &opt).ok()?;
    let k = svg_scale(tree.size().width(), tree.size().height(), shown);
    let size = tree.size().to_int_size().scale_by(k)?;
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())?;
    let scale = tiny_skia::Transform::from_scale(k, k);
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    Some((pixmap.encode_png().ok()?, k))
}

/// 2× for sharpness, or 3× the width it's shown with, but no side past 8192 px, since a huge viewBox would
/// otherwise allocate gigabytes (or fail).
fn svg_scale(w: f32, h: f32, shown: Option<f32>) -> f32 {
    let k = shown.map_or(2.0, |s| (3.0 * s / w.max(1.0)).max(2.0));
    k.min(8192.0 / w.max(h).max(1.0))
}

/// Saves a PNG, JPG or SVG next to the file. Returns its address there.
fn save(file: &str, bytes: &[u8], shown: Option<f32>) -> Option<String> {
    let ext = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => "png",
        Ok(image::ImageFormat::Jpeg) => "jpg",
        _ => return keep_drawing(file, &svg_png(bytes, shown)?.0, bytes),
    };
    server::save_asset(file, bytes, ext)
}

/// Saves an SVG's PNG, and the SVG itself beside it under the same name, for exports to code. Returns the PNG's
/// address.
pub fn keep_drawing(file: &str, png: &[u8], svg: &[u8]) -> Option<String> {
    let url = server::save_asset(file, png, "png")?;
    let _ = std::fs::write(server::asset_path(&url)?.with_extension("svg"), svg);
    Some(url)
}

/// `data:[type][;base64],…` → its bytes.
fn decode(url: &str) -> Option<Vec<u8>> {
    let (kind, data) = url.strip_prefix("data:")?.split_once(',')?;
    if kind.ends_with(";base64") {
        return render::unbase64(data);
    }
    let (b, mut i, mut out) = (data.as_bytes(), 0, vec![]);
    while i < b.len() {
        let hex = data.get(i + 1..i + 3).filter(|_| b[i] == b'%');
        let byte = hex.and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(byte.unwrap_or(b[i]));
        i += if byte.is_some() { 3 } else { 1 };
    }
    Some(out)
}

/// `css` (image layers) with the addresses `at` knows replaced; None if there were none.
fn replaced(css: &str, mut at: impl FnMut(&str) -> Option<String>) -> Option<String> {
    let mut any = false;
    let layers: Vec<String> = canvas::split_args(css)
        .into_iter()
        .map(|l| match canvas::image_url(l).and_then(&mut at) {
            Some(new) => {
                any = true;
                format!("url({new})")
            }
            None => l.to_string(),
        })
        .collect();
    any.then(|| layers.join(", "))
}

const KEYS: [&str; 2] = ["backgroundImage", "background"];

/// Saves the pictures that are in the edits themselves (`data:`), so the design holds their address instead.
pub fn keep(file: &str, d: &Value, edits: &mut [Value]) {
    let tokens = canvas::tokens(d);
    let keep = |v: &mut Value, shown: Option<f32>| {
        let new = v.as_str().and_then(|css| {
            replaced(css, |url| {
                let mut bytes = decode(url)?;
                if url.starts_with("data:image/svg") {
                    // A drawing's colors can be the file's tokens.
                    bytes = canvas::subst(std::str::from_utf8(&bytes).ok()?, &tokens).into_bytes();
                }
                save(file, &bytes, shown)
            })
        });
        if let Some(new) = new {
            *v = json!(new);
        }
    };
    for e in edits {
        let path = e["path"].as_str().unwrap_or("").to_string();
        if KEYS.iter().any(|k| path.ends_with(&format!("/styles/{k}"))) {
            keep(&mut e["value"], None);
        } else if let Some(Value::Object(s)) = e["value"].get_mut("styles") {
            // A width in % can be anything up to a screen's.
            let shown = s.get("width").map(|w| canvas::num(w).unwrap_or(1440.0));
            for k in KEYS {
                if let Some(v) = s.get_mut(k) {
                    keep(v, shown);
                }
            }
        }
    }
}

/// Addresses that gave no picture, so they aren't asked for again with every edit.
static FAILED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Fetches the pictures layers of `d` show from the web. Returns the edits that point the layers at the saved
/// files, and what couldn't be had, with why. `asked` is the call that led here: an address in it is tried again.
pub fn fetch(file: &str, d: &Value, asked: &str) -> (Vec<Value>, Vec<String>) {
    let mut wanted: BTreeMap<String, Result<String, String>> = BTreeMap::new();
    let mut layers = vec![];
    for (id, n) in d["nodes"].as_object().into_iter().flatten() {
        for k in KEYS {
            let Some(css) = n["styles"][k].as_str().filter(|c| c.contains("https://")) else {
                continue;
            };
            for url in canvas::split_args(css)
                .into_iter()
                .filter_map(canvas::image_url)
                .filter(|u| u.starts_with("https://"))
                .filter(|u| asked.contains(*u) || !FAILED.lock().unwrap().contains(*u))
            {
                wanted.insert(url.to_string(), Err(String::new()));
            }
            layers.push((id, k, css));
        }
    }
    std::thread::scope(|s| {
        for (url, got) in wanted.iter_mut() {
            s.spawn(move || {
                *got = fonts::curl(url).and_then(|bytes| {
                    save(file, &bytes, None).ok_or_else(|| "it isn't a PNG, JPG or SVG".into())
                });
            });
        }
    });
    let mut edits = vec![];
    for (id, k, css) in layers {
        if let Some(new) = replaced(css, |url| wanted.get(url)?.clone().ok()) {
            edits.push(
                json!({ "type": "add", "path": format!("/nodes/{id}/styles/{k}"), "value": new }),
            );
        }
    }
    let failed = wanted.into_iter().filter_map(|(url, got)| {
        let why = got.err()?;
        FAILED.lock().unwrap().insert(url.clone());
        Some(format!("Couldn't get the picture {url}: {why}"))
    });
    (edits, failed.collect())
}

/// An inline `<svg>` (its markup) as the styles of a layer that shows it. `styles` are its own, from CSS;
/// `color` is what `currentColor` stands for.
pub fn drawing(
    markup: &str,
    attrs: &[(String, String)],
    styles: &mut Map<String, Value>,
    color: Option<&str>,
) {
    let attr = |k: &str| attrs.iter().find(|a| a.0 == k).map(|a| a.1.as_str());
    let own = styles.remove("color");
    for k in ["fill", "stroke", "strokeWidth"] {
        styles.remove(k);
    }
    // Its size: from CSS, else its attributes, else its viewBox.
    for k in ["width", "height"] {
        if let Some(v) = attr(k).filter(|v| *v != "auto" && !styles.contains_key(k)) {
            styles.insert(k.into(), crate::html::value(k, v));
        }
    }
    let view: Vec<f64> = attr("viewbox")
        .unwrap_or("")
        .split([' ', ','])
        .filter_map(|v| v.parse().ok())
        .collect();
    if let [_, _, w, h] = view[..]
        && w > 0.0
        && h > 0.0
    {
        match (styles.contains_key("width"), styles.contains_key("height")) {
            (true, true) => {}
            (false, false) => {
                styles.insert("width".into(), json!(w));
                styles.insert("height".into(), json!(h));
            }
            _ => {
                styles.entry("aspectRatio").or_insert(json!(w / h));
            }
        }
    }
    let mut svg = markup.to_string();
    // Lines that keep their width however the drawing is stretched, as charts do. resvg can't, so they're drawn
    // thinner to begin with.
    // ponytail: by the height's scale only, right for lines that run sideways.
    if let [_, _, w, h] = view[..]
        && svg.contains("non-scaling-stroke")
    {
        let px = |k: &str| styles.get(k).and_then(canvas::num).map(f64::from);
        let scale = px("height")
            .map(|v| v / h)
            .or_else(|| Some(px("width")? / w));
        if let Some(scale) = scale.filter(|s| *s > 0.0) {
            svg = thinner(&svg, scale);
        }
    }
    let at = "<svg".len();
    let color = own.as_ref().and_then(|v| v.as_str()).or(color);
    if let Some(c) = color.filter(|_| attr("color").is_none()) {
        svg.insert_str(at, &format!(r#" color="{}""#, c.replace('"', "'")));
    }
    // HTML needn't say it, SVG files do.
    if attr("xmlns").is_none() {
        svg.insert_str(at, r#" xmlns="http://www.w3.org/2000/svg""#);
    }
    if attr("xmlns:xlink").is_none() && svg.contains("xlink:") {
        svg.insert_str(at, r#" xmlns:xlink="http://www.w3.org/1999/xlink""#);
    }
    let data = render::base64(svg.as_bytes());
    let fit = match attr("preserveaspectratio") {
        Some("none") => "100% 100%",
        _ => "contain",
    };
    styles.insert(
        "backgroundImage".into(),
        json!(format!("url(data:image/svg+xml;base64,{data})")),
    );
    styles.insert("backgroundSize".into(), json!(fit));
}

/// `svg` with every stroke width divided by `by`, and scaling like the rest of it.
fn thinner(svg: &str, by: f64) -> String {
    const WIDTH: &str = "stroke-width=\"";
    let svg = svg.replace("vector-effect=\"non-scaling-stroke\"", "");
    let mut parts = svg.split(WIDTH);
    let mut out = parts.next().unwrap_or("").to_string();
    for part in parts {
        let (width, rest) = part.split_once('"').unwrap_or((part, ""));
        let n = width.trim_end_matches("px").parse::<f64>();
        let width = n.map_or(width.to_string(), |n| (n / by).to_string());
        out += &format!("{WIDTH}{width}\"{rest}");
    }
    out
}

/// Whether a style's value is a plain length, so the box has that size whatever is in it.
pub fn fixed(styles: &Map<String, Value>, key: &str) -> bool {
    styles.get(key).is_some_and(|v| canvas::num(v).is_some()) && !doc::UNITLESS.contains(&key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_svgs_rasterize_at_a_capped_size() {
        assert_eq!(svg_scale(24.0, 24.0, None), 2.0);
        assert_eq!(svg_scale(100.0, 40.0, Some(800.0)), 24.0);
        let k = svg_scale(100_000.0, 50.0, None);
        assert!(100_000.0 * k <= 8192.0, "{k}");
    }

    #[test]
    fn reads_data_addresses() {
        assert_eq!(decode("data:text/plain;base64,SGk=").unwrap(), b"Hi");
        assert_eq!(decode("data:,a%23b%zz").unwrap(), b"a#b%zz");
        let css = "linear-gradient(red, blue), url(\"x.png\")";
        let new = replaced(css, |u| (u == "x.png").then(|| "/assets/f/y.png".into()));
        assert_eq!(
            new.unwrap(),
            "linear-gradient(red, blue), url(/assets/f/y.png)"
        );
        assert_eq!(replaced(css, |_| None), None);
    }
}
