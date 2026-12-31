//! Offscreen rendering without a window or GPU (MCP `get_screenshot`, `get_computed_styles`, exports): the canvas
//! is laid out and painted exactly as on screen, then rasterized with resvg.
use crate::draw::{
    CornerRadius, Painter, Shape, Stroke, StrokeKind, esc, paint_attr, rrect, shape_svg,
};
use crate::geom::{Pos2, Rect, Vec2};
use crate::text::Align;
use crate::{
    canvas::{self, Cam, PageLayout},
    doc,
};
use serde_json::Value;
use std::collections::HashMap;

/// The page a node is on.
pub fn page_of(doc: &Value, id: &str) -> String {
    let mut page = id.to_string();
    while let Some(p) = canvas::parent_of(doc, &page) {
        page = p;
    }
    page
}

/// Layout of the page holding `id`, as the canvas computes it.
pub fn layout(doc: &Value, id: &str) -> PageLayout {
    canvas::layout_page(doc, &page_of(doc, id))
}

/// The box around node `id` as it shows, turned if it's rotated.
pub fn bounds(layout: &PageLayout, id: &str) -> Option<Rect> {
    let cam = Cam {
        origin: Vec2::ZERO,
        zoom: 1.0,
    };
    Some(Rect::from_points(&layout.corners(id, cam)?))
}

/// PNG of node `id` and its subtree at `scale` (transparent where it paints nothing), or smaller if a side
/// would be longer than `max` pixels. None if it isn't on a page.
pub fn screenshot(doc: &Value, id: &str, scale: f32, max: f32) -> Option<Vec<u8>> {
    crate::fonts::settled(|| screenshot_now(doc, id, scale, max))
}

fn screenshot_now(doc: &Value, id: &str, scale: f32, max: f32) -> Option<Vec<u8>> {
    let sub = doc::subtree(doc, id);
    let mut layout = layout(doc, id);
    let r = bounds(&layout, id)?;
    // Only this subtree, never a sibling that happens to overlap it.
    layout.items.retain(|it| sub.contains(&it.id));
    layout.index = layout
        .items
        .iter()
        .enumerate()
        .map(|(i, it)| (it.id.clone(), i))
        .collect();
    // 64 megapixels already take 256 MB to draw.
    let scale = scale
        .min(max / r.width().max(r.height()))
        .min((64e6 / (r.width() * r.height())).sqrt());
    let s = (r.size() * scale).round().max(Vec2::splat(1.0));
    let painter = Painter::new(Rect::from_min_size(Pos2::ZERO, s));
    canvas::paint(
        &painter,
        doc,
        &layout,
        Cam {
            origin: -r.min.to_vec2() * scale,
            zoom: scale,
        },
        None,
    );
    let img = crate::draw::rasterize(&painter.take(), [s.x as u32, s.y as u32])?;
    let mut out = std::io::Cursor::new(vec![]);
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

fn n(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// An image asset as a data URI, so exports stand alone.
fn data_uri(url: &str) -> Option<String> {
    let bytes = crate::server::asset_path(url).and_then(|p| std::fs::read(p).ok())?;
    let mime = if url.ends_with(".png") {
        "image/png"
    } else {
        "image/jpeg"
    };
    Some(format!("data:{mime};base64,{}", base64(&bytes)))
}

/// SVG of node `id` and its subtree: boxes, fills, gradients, images (embedded), borders, shadows,
/// and text as glyphs at the exact positions the canvas uses.
/// Text becomes shapes where the font may be missing: for a `file` of its own any but Inter, else (the share page,
/// which loads Google's) only the ones installed here.
pub fn svg(doc: &Value, id: &str, file: bool) -> Option<String> {
    crate::fonts::settled(|| svg_now(doc, id, file))
}

fn svg_now(doc: &Value, id: &str, file: bool) -> Option<String> {
    let sub = doc::subtree(doc, id);
    // Ids unique to this export, so several SVGs can share a page.
    let pre: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        + "-";
    {
        {
            let layout = layout(doc, id);
            let root = bounds(&layout, id)?;
            let tokens = canvas::tokens(doc);
            let (mut defs, mut body, mut k) = (String::new(), String::new(), 0);
            for it in layout.items.iter().filter(|it| sub.contains(&it.id)) {
                let s = &it.styles;
                let r = it.rect.translate(-root.min.to_vec2());
                let rad = canvas::radius(s, 1.0, r);
                let place = |r: Rect| {
                    format!(
                        r#"x="{}" y="{}" width="{}" height="{}""#,
                        n(r.min.x),
                        n(r.min.y),
                        n(r.width()),
                        n(r.height())
                    )
                };
                // The element's name and shape: a rect, or a path if its corners differ.
                let shape = |r: Rect, rad: CornerRadius| {
                    if rad == CornerRadius::same(rad.nw) {
                        format!(r#"rect {} rx="{}""#, place(r), n(rad.nw))
                    } else {
                        format!(r#"path d="{}""#, rrect(r, rad))
                    }
                };
                let col = |v: &str| canvas::color(v, &tokens).map(|c| c.gamma_multiply(it.opacity));
                let mut g = String::new();
                // The layer's rotation and flips, in the export's coordinates.
                let turned = canvas::Xf {
                    e: it.xf.apply(root.min).x - root.min.x,
                    f: it.xf.apply(root.min).y - root.min.y,
                    ..it.xf
                };
                let turn = |g: &mut String| {
                    if it.xf != canvas::Xf::ID && !g.is_empty() {
                        let canvas::Xf { a, b, c, d, e, f } = turned;
                        *g = format!(
                            r#"<g transform="matrix({a} {b} {c} {d} {} {})">{g}</g>"#,
                            n(e),
                            n(f)
                        );
                    }
                };
                let layers = s
                    .get("boxShadow")
                    .and_then(|v| v.as_str())
                    .map(canvas::shadows);
                let add_shadows =
                    |inset: bool, g: &mut String, defs: &mut String, k: &mut usize| {
                        for l in layers.iter().flatten().rev().filter(|l| l.inset == inset) {
                            if let Some(s) = col(&l.color).and_then(|c| l.shape(r, rad, 1.0, c)) {
                                shape_svg(&s, &pre, g, defs, k, &mut HashMap::new());
                            }
                        }
                    };
                add_shadows(false, &mut g, &mut defs, &mut k);
                if let Some(c) = s
                    .get("background")
                    .or(s.get("backgroundColor"))
                    .and_then(|v| v.as_str())
                    .and_then(col)
                {
                    g += &format!(r#"<{} {}/>"#, shape(r, rad), paint_attr("fill", c));
                }
                let node = &doc["nodes"][it.id.as_str()];
                for shape in canvas::path_shapes(it, node, r, 1.0, &tokens) {
                    shape_svg(&shape, &pre, &mut g, &mut defs, &mut k, &mut HashMap::new());
                }
                for layer in canvas::background_image(s)
                    .map(canvas::split_args)
                    .unwrap_or_default()
                    .into_iter()
                    .rev()
                {
                    k += 1;
                    if let Some(gr) = canvas::Gradient::parse(layer) {
                        let stops: String = gr
                            .stops
                            .iter()
                            .filter_map(|(c, p)| {
                                Some(format!(
                                    r#"<stop offset="{}" {}/>"#,
                                    n(*p),
                                    paint_attr("stop-color", col(c)?)
                                ))
                            })
                            .collect();
                        if gr.radial {
                            defs += &format!(
                                r#"<radialGradient id="{pre}g{k}" cx="0.5" cy="0.5" r="0.7071">{stops}</radialGradient>"#
                            );
                        } else {
                            let a = gr.angle.to_radians();
                            let d = Vec2::new(a.sin(), -a.cos())
                                * ((r.width() * a.sin()).abs() + (r.height() * a.cos()).abs())
                                / 2.0;
                            let (p1, p2) = (r.center() - d, r.center() + d);
                            defs += &format!(
                                r#"<linearGradient id="{pre}g{k}" gradientUnits="userSpaceOnUse" x1="{}" y1="{}" x2="{}" y2="{}">{stops}</linearGradient>"#,
                                n(p1.x),
                                n(p1.y),
                                n(p2.x),
                                n(p2.y)
                            );
                        }
                        g += &format!(r#"<{} fill="url(#{pre}g{k})"/>"#, shape(r, rad));
                    } else if let Some(uri) = canvas::image_url(layer).and_then(data_uri) {
                        let fit = match s
                            .get("backgroundSize")
                            .and_then(|v| v.as_str())
                            .unwrap_or("cover")
                        {
                            "cover" => " slice",
                            "contain" => " meet",
                            _ => "",
                        };
                        // ponytail: SVG only knows the ends and the middle, so 20% becomes 0%.
                        let end = |v: f32| match v {
                            v if v < 0.25 => "Min",
                            v if v > 0.75 => "Max",
                            _ => "Mid",
                        };
                        let at = canvas::image_position(s);
                        let fit = match fit {
                            "" => "none".to_string(),
                            fit => format!("x{}Y{}{fit}", end(at.x), end(at.y)),
                        };
                        defs += &format!(
                            r#"<clipPath id="{pre}i{k}"><{}/></clipPath>"#,
                            shape(r, rad)
                        );
                        g += &format!(
                            r#"<image {} href="{uri}" preserveAspectRatio="{fit}" clip-path="url(#{pre}i{k})" opacity="{}"/>"#,
                            place(r),
                            n(it.opacity)
                        );
                    }
                }
                add_shadows(true, &mut g, &mut defs, &mut k);
                turn(&mut g);
                if node["textValue"].is_string() {
                    let r = canvas::content_box(s, r);
                    let gal = canvas::galley(s, node, r.width() + 0.5, 1.0, &tokens, it.opacity);
                    let x0 = match gal.align {
                        Align::Center => r.center().x,
                        Align::Max => r.right(),
                        Align::Min => r.left(),
                    };
                    let at = Pos2::new(x0, r.min.y);
                    let mut shapes: Vec<Shape> = canvas::text_lines(&gal)
                        .into_iter()
                        .map(|(l, fill)| Shape::Rect {
                            rect: l.translate(at.to_vec2()),
                            radius: 0.0.into(),
                            fill,
                            stroke: Stroke::NONE,
                            kind: StrokeKind::Inside,
                        })
                        .collect();
                    shapes.push(Shape::Text {
                        pos: at,
                        galley: gal,
                        angle: 0.0,
                    });
                    let mut out = String::new();
                    for mut shape in shapes {
                        canvas::transform_shape(&mut shape, &turned);
                        shape_svg(
                            &shape,
                            &pre,
                            &mut out,
                            &mut defs,
                            &mut k,
                            &mut HashMap::new(),
                        );
                    }
                    let as_shapes = canvas::faces(s, node, &tokens).iter().any(|f| {
                        let here_only = crate::fonts::family(f.family).is_some_and(|f| f.installed);
                        here_only || file && f.family != "Inter"
                    });
                    if as_shapes {
                        out = crate::draw::outlined(&out).unwrap_or(out);
                    }
                    g += &out;
                }
                let mut edges = String::new();
                for (line, c) in canvas::side_borders(s, r, 1.0) {
                    if let Some(c) = col(&c) {
                        let fill = paint_attr("fill", c);
                        edges += &format!(r#"<{} {fill}/>"#, shape(line, 0.0.into()));
                    }
                }
                for (key, out) in [("border", -1.0), ("outline", 1.0)] {
                    if let Some(b) = s.get(key).and_then(|v| v.as_str()) {
                        let (w, c) = canvas::border(b);
                        if let Some(c) = col(&c) {
                            let rr = r.expand(out * w / 2.0);
                            edges += &format!(
                                r#"<{} fill="none" {} stroke-width="{}"/>"#,
                                shape(rr, rad.grow(out * w / 2.0)),
                                paint_attr("stroke", c),
                                n(w)
                            );
                        }
                    }
                }
                turn(&mut edges);
                g += &edges;
                if g.is_empty() {
                    continue;
                }
                // Clipped by an ancestor (overflow: hidden, or the artboard).
                if it.clip != Rect::EVERYTHING {
                    let c = it.clip.translate(-root.min.to_vec2());
                    k += 1;
                    defs += &format!(
                        r#"<clipPath id="{pre}c{k}"><rect x="{}" y="{}" width="{}" height="{}"/></clipPath>"#,
                        n(c.min.x),
                        n(c.min.y),
                        n(c.width()),
                        n(c.height())
                    );
                    body += &format!(r#"<g clip-path="url(#{pre}c{k})">{g}</g>"#);
                } else {
                    body += &g;
                }
            }
            Some(format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><defs>{defs}</defs>{body}</svg>"#,
                w = n(root.width()),
                h = n(root.height())
            ))
        }
    }
}

/// Google's stylesheet for the fonts under node `id` (or on a whole page), Inter aside.
pub fn font_css(doc: &Value, id: &str) -> Option<String> {
    let layout = crate::fonts::settled(|| layout(doc, id));
    let sub = doc::subtree(doc, id);
    let tokens = canvas::tokens(doc);
    let faces: Vec<_> = layout
        .items
        .iter()
        .filter(|it| sub.contains(&it.id) && doc["nodes"][&it.id]["textValue"].is_string())
        .flat_map(|it| canvas::faces(&it.styles, &doc["nodes"][&it.id], &tokens))
        .filter(|f| *f != crate::fonts::Face::inter(f.weight))
        .collect();
    crate::fonts::google_css(&faces)
}

/// A standalone HTML page for node `id`: its markup, the theme tokens as CSS variables, images inlined.
pub fn html_page(doc: &Value, id: &str) -> String {
    let mut body = doc::to_html(doc, id);
    while let Some(i) = body.find("url(/assets/") {
        let end = body[i..].find(')').map_or(body.len(), |e| i + e);
        let uri = data_uri(&body[i + 4..end]).unwrap_or_default();
        body.replace_range(i + 4..end, &uri);
    }
    // Tokens in the artboard's theme mode; number tokens in px, like the browser client.
    let mut root = id.to_string();
    while let Some(p) =
        canvas::parent_of(doc, &root).filter(|p| canvas::parent_of(doc, p).is_some())
    {
        root = p;
    }
    let vars: String = canvas::tokens_for(doc, canvas::mode_of(doc, &root))
        .iter()
        .map(|(k, v)| {
            let v = v.as_str().map_or(v.to_string(), String::from);
            let px = doc["theme"]["tokens"][k]["type"] == "number" && v.parse::<f64>().is_ok();
            format!("--{k}:{v}{};", if px { "px" } else { "" })
        })
        .collect();
    let fonts = font_css(doc, id).map_or(String::new(), |url| {
        format!("<link rel=\"stylesheet\" href=\"{}\">\n", esc(&url))
    });
    let title = esc(doc["nodes"][id]["label"].as_str().unwrap_or("Export"));
    format!(
        "<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>{title}</title>\n<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css2?family=Inter:wght@100..900&display=swap\">\n{fonts}\
         <style>:root{{{vars}}} body{{margin:0;font-family:Inter,sans-serif}} body>div{{position:relative!important;left:0!important;top:0!important}} div{{box-sizing:border-box}}</style>\n</head>\n<body>\n{body}\n</body>\n</html>\n"
    )
}

/// Standard base64, for MCP image content.
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() {
                A[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// The reverse of `base64`; None if it isn't base64.
pub fn unbase64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for b in s.bytes().filter(|b| *b != b'=') {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        n = n << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_nodes_offscreen() {
        let d = doc::welcome_file("w");
        let png = screenshot(&d, "dot", 2.0, 4096.0).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (68, 68));
        assert_eq!(
            img.get_pixel(34, 34).0,
            [0x1D, 0x4E, 0xD8, 255],
            "fill colour in the middle"
        );
        assert_eq!(
            img.get_pixel(1, 1).0[3],
            0,
            "outside the rounded corner is transparent"
        );
        // Text goes through the font atlas: the label has dark glyph pixels on a transparent background.
        let img = image::load_from_memory(&screenshot(&d, "label", 1.0, 4096.0).unwrap())
            .unwrap()
            .to_rgba8();
        let inked = img.pixels().filter(|p| p.0[3] > 128).count();
        assert!(
            inked > 50 && inked < (img.width() * img.height()) as usize / 2,
            "{inked}"
        );
        assert_eq!(base64(b"Man is"), "TWFuIGlz");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(unbase64("TWFuIGlz").unwrap(), b"Man is");
        assert_eq!(unbase64("TWE=").unwrap(), b"Ma");
        assert!(unbase64("no!").is_none());
    }

    #[test]
    fn exports_svg_and_html() {
        let mut d = doc::welcome_file("w");
        d["nodes"]["sw-deep"]["styles"]["backgroundImage"] =
            serde_json::json!("linear-gradient(90deg, #000000 0%, #FFFFFF 100%)");
        let s = svg(&d, "swatch", false).unwrap();
        assert!(
            s.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg" width="560""#)
                && s.ends_with("</svg>"),
            "{}",
            &s[..200]
        );
        assert!(
            s.contains(r##"<rect x="0" y="0" width="560""##) && s.contains(r##"fill="#F4F4EE""##),
            "artboard fill"
        );
        assert!(
            s.contains(r#"<linearGradient id="#) && s.contains(r##"stop-color="#FFFFFF""##),
            "gradient"
        );
        assert!(s.contains(r#"rx="8""#), "rounded swatches");
        assert!(
            s.contains(">Nice forest</text>") && s.contains(r#"font-weight="600""#),
            "text as positioned glyphs"
        );
        assert_eq!(s.matches('<').count(), s.matches('>').count());
        let h = html_page(&d, "swatch");
        assert!(
            h.starts_with("<!doctype html>")
                && h.contains("--color-forest-deep:#1F3D26;")
                && h.contains("Nice forest")
        );
        d["theme"]["tokens"]["gap"] =
            serde_json::json!({ "type": "number", "value": "8", "values": { "dark": "12" } });
        d["nodes"]["swatch"]["themeMode"] = serde_json::json!("dark");
        assert!(
            html_page(&d, "sw-deep").contains("--gap:12px;"),
            "the artboard's mode, number tokens in px"
        );
    }
}
