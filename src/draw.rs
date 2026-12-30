//! What the canvas draws, as a list of simple shapes. `canvas::paint` fills a `Painter`; the app replays the
//! shapes with GPUI (`app::paint`), and MCP screenshots write them as SVG for resvg to rasterize, so the two agree.
use crate::geom::{Color32, Pos2, Rect, Vec2, vec2};
use crate::text::{self, Align, FontId, Galley};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stroke {
    pub width: f32,
    pub color: Color32,
}

impl Stroke {
    pub const NONE: Stroke = Stroke {
        width: 0.0,
        color: Color32::TRANSPARENT,
    };
    pub fn new(width: f32, color: Color32) -> Self {
        Stroke { width, color }
    }
    fn visible(self) -> bool {
        self.width > 0.0 && self.color.a() > 0
    }
}

/// Where a rect's border sits relative to its edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StrokeKind {
    Inside,
    Outside,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CornerRadius {
    pub nw: f32,
    pub ne: f32,
    pub se: f32,
    pub sw: f32,
}

impl CornerRadius {
    pub fn same(r: f32) -> Self {
        CornerRadius {
            nw: r,
            ne: r,
            se: r,
            sw: r,
        }
    }
    pub fn grow(self, d: f32) -> Self {
        let g = |r: f32| (r + d).max(0.0);
        CornerRadius {
            nw: g(self.nw),
            ne: g(self.ne),
            se: g(self.se),
            sw: g(self.sw),
        }
    }
}

impl From<f32> for CornerRadius {
    fn from(r: f32) -> Self {
        CornerRadius::same(r)
    }
}

/// Where a text's anchor point is on its box.
#[derive(Clone, Copy, Debug)]
pub struct Align2(pub Align, pub Align);

impl Align2 {
    pub const LEFT_TOP: Align2 = Align2(Align::Min, Align::Min);
    pub const CENTER_CENTER: Align2 = Align2(Align::Center, Align::Center);
}

/// An image, shared by every shape that shows it. `key` identifies it for GPU caches.
pub struct Image {
    pub key: String,
    pub source: Source,
}

pub enum Source {
    /// Made here (a gradient).
    Made(image::RgbaImage),
    /// A file, decoded where it's used: a design's photos would take gigabytes if they all stayed decoded.
    File { path: PathBuf, size: [u32; 2] },
}

/// Longest side an image is drawn with: a 6000×4000 photo would otherwise take 96 MB.
const MAX_SIDE: u32 = 4096;

impl Source {
    /// The image in a file, or None if it can't be read. Only looks at its size.
    pub fn file(path: PathBuf) -> Option<Source> {
        let read = image::ImageReader::open(&path).ok()?;
        let (w, h) = read.with_guessed_format().ok()?.into_dimensions().ok()?;
        let k = (MAX_SIDE as f32 / w.max(h) as f32).min(1.0);
        let size = [w, h].map(|v| ((v as f32 * k).round() as u32).max(1));
        Some(Source::File { path, size })
    }
}

impl Image {
    pub fn size(&self) -> [u32; 2] {
        match &self.source {
            Source::Made(rgba) => [rgba.width(), rgba.height()],
            Source::File { size, .. } => *size,
        }
    }

    /// The pixels at `size` or the image's own, whichever is smaller. Slow for a file, which is decoded each time.
    pub fn rgba(&self, size: [u32; 2]) -> Option<image::RgbaImage> {
        let [w, h] = size;
        let img = match &self.source {
            Source::Made(rgba) => rgba.clone(),
            Source::File { path, .. } => image::load_from_memory(&std::fs::read(path).ok()?)
                .ok()?
                .to_rgba8(),
        };
        if w >= img.width() && h >= img.height() {
            return Some(img);
        }
        // Averaged with their alpha multiplied in, or invisible pixels would darken the edges.
        let mut img = img;
        for p in img.pixels_mut() {
            let a = p.0[3] as u32;
            (0..3).for_each(|i| p.0[i] = ((p.0[i] as u32 * a + 127) / 255) as u8);
        }
        let mut img = image::imageops::thumbnail(&img, w, h);
        for p in img.pixels_mut() {
            let a = (p.0[3] as u32).max(1);
            (0..3).for_each(|i| p.0[i] = ((p.0[i] as u32 * 255 + a / 2) / a).min(255) as u8);
        }
        Some(img)
    }

    /// As a data URI for SVG. A PNG file goes in as it is.
    fn uri(&self) -> String {
        let png = match &self.source {
            Source::File { path, .. } if path.extension().is_some_and(|e| e == "png") => {
                std::fs::read(path).ok()
            }
            _ => self.rgba(self.size()).map(|img| {
                let mut out = std::io::Cursor::new(vec![]);
                let _ = img.write_to(&mut out, image::ImageFormat::Png);
                out.into_inner()
            }),
        };
        format!(
            "data:image/png;base64,{}",
            crate::render::base64(&png.unwrap_or_default())
        )
    }
}

#[derive(Clone)]
pub enum Shape {
    Vec(Vec<Shape>),
    Rect {
        rect: Rect,
        radius: CornerRadius,
        fill: Color32,
        stroke: Stroke,
        kind: StrokeKind,
    },
    /// A blurred box shadow shaped like `rect` (already offset and spread). An inner shadow falls inside
    /// the box `inside` instead, everywhere but on `rect`.
    Shadow {
        rect: Rect,
        radius: CornerRadius,
        blur: f32,
        color: Color32,
        inside: Option<(Rect, CornerRadius)>,
    },
    /// The `uv` part (0..1) of `image` stretched over `rect`, clipped to its corners.
    Image {
        rect: Rect,
        uv: Rect,
        radius: CornerRadius,
        image: Arc<Image>,
        opacity: f32,
    },
    Circle {
        center: Pos2,
        radius: f32,
        fill: Color32,
        stroke: Stroke,
    },
    /// A polyline; filled (closed) when `fill` isn't transparent.
    Path {
        points: Vec<Pos2>,
        closed: bool,
        fill: Color32,
        stroke: Stroke,
    },
    /// Text anchored at `pos`, turned `angle` radians about it.
    Text {
        pos: Pos2,
        galley: Arc<Galley>,
        angle: f32,
    },
}

impl Shape {
    pub fn line(points: Vec<Pos2>, stroke: Stroke) -> Shape {
        Shape::Path {
            points,
            closed: false,
            fill: Color32::TRANSPARENT,
            stroke,
        }
    }
    pub fn closed_line(points: Vec<Pos2>, stroke: Stroke) -> Shape {
        Shape::Path {
            points,
            closed: true,
            fill: Color32::TRANSPARENT,
            stroke,
        }
    }
    pub fn convex_polygon(points: Vec<Pos2>, fill: Color32, stroke: Stroke) -> Shape {
        Shape::Path {
            points,
            closed: true,
            fill,
            stroke,
        }
    }
    pub fn dashed_line(points: &[Pos2], stroke: Stroke, dash: f32, gap: f32) -> Vec<Shape> {
        let mut out = vec![];
        let mut on = true;
        let mut left = dash;
        for w in points.windows(2) {
            let (mut a, b) = (w[0], w[1]);
            while a != b {
                let step = (b - a).length().min(left);
                let next = a + (b - a).normalized() * step;
                if on {
                    out.push(Shape::line(vec![a, next], stroke));
                }
                left -= step;
                if left <= 1e-4 {
                    on = !on;
                    left = if on { dash } else { gap };
                }
                if step <= 1e-6 {
                    break;
                }
                a = next;
            }
        }
        out
    }
}

/// Collects shapes, each with the clip rect it was painted under. Clones share the list.
#[derive(Clone)]
pub struct Painter {
    list: Rc<RefCell<Vec<(Rect, Shape)>>>,
    clip: Rect,
}

impl Painter {
    pub fn new(clip: Rect) -> Self {
        Painter {
            list: Rc::default(),
            clip,
        }
    }
    pub fn clip_rect(&self) -> Rect {
        self.clip
    }
    pub fn with_clip_rect(&self, r: Rect) -> Painter {
        Painter {
            list: self.list.clone(),
            clip: self.clip.intersect(r),
        }
    }
    pub fn add(&self, s: Shape) {
        self.list.borrow_mut().push((self.clip, s));
    }
    pub fn extend(&self, v: impl IntoIterator<Item = Shape>) {
        v.into_iter().for_each(|s| self.add(s));
    }
    /// How many shapes so far; with `edit_from`, changes what was painted after a point.
    pub fn len(&self) -> usize {
        self.list.borrow().len()
    }
    pub fn edit_from(&self, start: usize, mut f: impl FnMut(&mut Shape)) {
        self.list.borrow_mut()[start..]
            .iter_mut()
            .for_each(|(_, s)| f(s));
    }
    pub fn take(&self) -> Vec<(Rect, Shape)> {
        std::mem::take(&mut self.list.borrow_mut())
    }
    pub fn rect_filled(&self, rect: Rect, r: impl Into<CornerRadius>, fill: Color32) {
        self.add(Shape::Rect {
            rect,
            radius: r.into(),
            fill,
            stroke: Stroke::NONE,
            kind: StrokeKind::Inside,
        });
    }
    pub fn rect_stroke(
        &self,
        rect: Rect,
        r: impl Into<CornerRadius>,
        stroke: Stroke,
        kind: StrokeKind,
    ) {
        self.add(Shape::Rect {
            rect,
            radius: r.into(),
            fill: Color32::TRANSPARENT,
            stroke,
            kind,
        });
    }
    pub fn line_segment(&self, [a, b]: [Pos2; 2], stroke: Stroke) {
        self.add(Shape::line(vec![a, b], stroke));
    }
    pub fn circle_filled(&self, center: Pos2, radius: f32, fill: Color32) {
        self.circle(center, radius, fill, Stroke::NONE);
    }
    pub fn circle(&self, center: Pos2, radius: f32, fill: Color32, stroke: Stroke) {
        self.add(Shape::Circle {
            center,
            radius,
            fill,
            stroke,
        });
    }
    pub fn galley(&self, pos: Pos2, galley: Arc<Galley>) {
        self.add(Shape::Text {
            pos,
            galley,
            angle: 0.0,
        });
    }
    /// One line of text placed by `anchor`; returns its box.
    pub fn text(
        &self,
        pos: Pos2,
        anchor: Align2,
        s: impl Into<String>,
        font: FontId,
        color: Color32,
    ) -> Rect {
        let g = text::line(s, font, color);
        let k = |a: Align| match a {
            Align::Min => 0.0,
            Align::Center => 0.5,
            Align::Max => 1.0,
        };
        let min = pos - vec2(g.size.x * k(anchor.0), g.size.y * k(anchor.1));
        let r = Rect::from_min_size(min, g.size);
        self.galley(min, g);
        r
    }
}

/// The rect a stroke of `kind` is drawn along (its centre line), and the fill rect it surrounds.
pub fn stroke_rect(rect: Rect, width: f32, kind: StrokeKind) -> Rect {
    match kind {
        StrokeKind::Inside => rect.shrink(width / 2.0),
        StrokeKind::Outside => rect.expand(width / 2.0),
    }
}

/// Cached images by key: asset files are looked up once, gradients render once per look and size.
/// ponytail: never evicted; gradients are small and files hold no pixels.
pub fn cached(key: &str, make: impl FnOnce() -> Option<Source>) -> Option<Arc<Image>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Image>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(i) = cache.lock().unwrap().get(key) {
        return i.clone();
    }
    let img = make().map(|source| {
        Arc::new(Image {
            key: key.to_string(),
            source,
        })
    });
    cache.lock().unwrap().insert(key.to_string(), img.clone());
    img
}

fn n(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// SVG paint for a colour: `#RRGGBB` plus its opacity.
pub fn paint_attr(name: &str, c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let mut s = format!(r##"{name}="#{r:02X}{g:02X}{b:02X}""##);
    if a < 255 {
        s += &format!(r#" {name}-opacity="{}""#, n(a as f32 / 255.0));
    }
    s
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A rounded rect as an SVG path (each corner its own radius).
pub fn rrect(r: Rect, c: CornerRadius) -> String {
    let m = r.width().min(r.height()) / 2.0;
    let [nw, ne, se, sw] = [c.nw, c.ne, c.se, c.sw].map(|v| v.clamp(0.0, m.max(0.0)));
    format!(
        "M{} {}H{}A{ne} {ne} 0 0 1 {} {}V{}A{se} {se} 0 0 1 {} {}H{}A{sw} {sw} 0 0 1 {} {}V{}A{nw} {nw} 0 0 1 {} {}Z",
        n(r.min.x + nw),
        n(r.min.y),
        n(r.max.x - ne),
        n(r.max.x),
        n(r.min.y + ne),
        n(r.max.y - se),
        n(r.max.x - se),
        n(r.max.y),
        n(r.min.x + sw),
        n(r.min.x),
        n(r.max.y - sw),
        n(r.min.y + nw),
        n(r.min.x + nw),
        n(r.min.y),
        ne = n(ne),
        se = n(se),
        sw = n(sw),
        nw = n(nw),
    )
}

/// Text as positioned glyphs: the exact x of every character, at its row's baseline.
pub fn svg_text(pos: Pos2, g: &Galley, extra: &str) -> String {
    let mut out = String::new();
    let mut line = |row: &text::Row, look: &text::Look, xs: &[String], s: &str| {
        let font = look.font;
        out += &format!(
            r#"<text x="{}" y="{}" font-family="'{}', sans-serif" font-size="{}" font-weight="{}"{} {} xml:space="preserve"{extra}>{}</text>"#,
            xs.join(" "),
            n(pos.y + row.baseline),
            esc(font.face.family),
            n(font.size),
            font.face.weight,
            if font.face.italic {
                r#" font-style="italic""#
            } else {
                ""
            },
            paint_attr("fill", look.color),
            esc(s)
        );
    };
    for row in &g.rows {
        // Characters drawn as one (an emoji's parts) need a <text> of their own: an x for each would split them.
        for run in g.runs(row) {
            let (mut xs, mut plain) = (vec![], String::new());
            for (s, x) in run.clusters() {
                let x = n(pos.x + row.x + x);
                if s.chars().nth(1).is_some() {
                    line(row, run.look, &[x], &s);
                } else {
                    xs.push(x);
                    plain += &s;
                }
            }
            if !xs.is_empty() {
                line(row, run.look, &xs, &plain);
            }
        }
    }
    out
}

/// The shapes as an SVG of `size`.
pub fn to_svg(shapes: &[(Rect, Shape)], size: Vec2) -> String {
    let (mut defs, mut body, mut k) = (String::new(), String::new(), 0);
    let view = Rect::from_min_size(Pos2::ZERO, size);
    let mut images: HashMap<String, String> = HashMap::new();
    for (clip, s) in shapes {
        let mut g = String::new();
        shape_svg(s, "", &mut g, &mut defs, &mut k, &mut images);
        if g.is_empty() {
            continue;
        }
        if clip.contains_rect(view) {
            body += &g;
        } else {
            let c = clip.intersect(view.expand(1.0));
            k += 1;
            defs += &format!(
                r#"<clipPath id="c{k}"><rect x="{}" y="{}" width="{}" height="{}"/></clipPath>"#,
                n(c.min.x),
                n(c.min.y),
                n(c.width().max(0.0)),
                n(c.height().max(0.0))
            );
            body += &format!(r#"<g clip-path="url(#c{k})">{g}</g>"#);
        }
    }
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><defs>{defs}</defs>{body}</svg>"#,
        w = n(size.x),
        h = n(size.y)
    )
}

/// Appends one shape to the SVG body `g`. `pre` starts the ids it adds to `defs`.
pub fn shape_svg(
    s: &Shape,
    pre: &str,
    g: &mut String,
    defs: &mut String,
    k: &mut usize,
    images: &mut HashMap<String, String>,
) {
    match s {
        Shape::Vec(v) => v.iter().for_each(|s| shape_svg(s, pre, g, defs, k, images)),
        Shape::Rect {
            rect,
            radius,
            fill,
            stroke,
            kind,
        } => {
            if fill.a() > 0 {
                *g += &format!(
                    r#"<path d="{}" {}/>"#,
                    rrect(*rect, *radius),
                    paint_attr("fill", *fill)
                );
            }
            if stroke.visible() {
                let d = match kind {
                    StrokeKind::Inside => -stroke.width / 2.0,
                    StrokeKind::Outside => stroke.width / 2.0,
                };
                *g += &format!(
                    r#"<path d="{}" fill="none" {} stroke-width="{}"/>"#,
                    rrect(rect.expand(d), radius.grow(d)),
                    paint_attr("stroke", stroke.color),
                    n(stroke.width)
                );
            }
        }
        Shape::Shadow {
            rect,
            radius,
            blur,
            color,
            inside,
        } => {
            *k += 1;
            // Blur reaches 3 standard deviations (half the CSS blur each) past the edge.
            let reach = blur * 1.5 + 1.0;
            let mut area = rect.expand(reach);
            let mut d = rrect(*rect, *radius);
            if let Some((r, corners)) = inside {
                let around = area.union(r.expand(reach));
                d = rrect(around, 0.0.into()) + &d;
                area = around.expand(reach);
                *defs += &format!(
                    r#"<clipPath id="{pre}i{k}"><path d="{}"/></clipPath>"#,
                    rrect(*r, *corners)
                );
                *g += &format!(r#"<g clip-path="url(#{pre}i{k})">"#);
            }
            *defs += &format!(
                r#"<filter id="{pre}s{k}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}"><feGaussianBlur stdDeviation="{}"/></filter>"#,
                n(area.min.x),
                n(area.min.y),
                n(area.width()),
                n(area.height()),
                n(blur / 2.0)
            );
            *g += &format!(
                r#"<path d="{d}" fill-rule="evenodd" {} filter="url(#{pre}s{k})"/>"#,
                paint_attr("fill", *color)
            );
            if inside.is_some() {
                *g += "</g>";
            }
        }
        Shape::Image {
            rect,
            uv,
            radius,
            image,
            opacity,
        } => {
            let full = vec2(rect.width() / uv.width(), rect.height() / uv.height());
            let min = rect.min - vec2(uv.min.x * full.x, uv.min.y * full.y);
            let uri = images
                .entry(image.key.clone())
                .or_insert_with(|| image.uri());
            *k += 1;
            *defs += &format!(
                r#"<clipPath id="{pre}i{k}"><path d="{}"/></clipPath>"#,
                rrect(*rect, *radius)
            );
            *g += &format!(
                r#"<image x="{}" y="{}" width="{}" height="{}" preserveAspectRatio="none" href="{uri}" clip-path="url(#{pre}i{k})" opacity="{}"/>"#,
                n(min.x),
                n(min.y),
                n(full.x),
                n(full.y),
                n(*opacity)
            );
        }
        Shape::Circle {
            center,
            radius,
            fill,
            stroke,
        } => {
            *g += &format!(
                r#"<circle cx="{}" cy="{}" r="{}" {}{}/>"#,
                n(center.x),
                n(center.y),
                n(*radius),
                paint_attr("fill", *fill),
                if stroke.visible() {
                    format!(
                        " {} stroke-width=\"{}\"",
                        paint_attr("stroke", stroke.color),
                        n(stroke.width)
                    )
                } else {
                    String::new()
                }
            );
        }
        Shape::Path {
            points,
            closed,
            fill,
            stroke,
        } => {
            if points.len() < 2 {
                return;
            }
            let pts: Vec<String> = points
                .iter()
                .map(|p| format!("{},{}", n(p.x), n(p.y)))
                .collect();
            let tag = if *closed { "polygon" } else { "polyline" };
            let fill = if *closed && fill.a() > 0 {
                paint_attr("fill", *fill)
            } else {
                r#"fill="none""#.into()
            };
            let stroke = if stroke.visible() {
                format!(
                    r#" {} stroke-width="{}" stroke-linejoin="round""#,
                    paint_attr("stroke", stroke.color),
                    n(stroke.width)
                )
            } else {
                String::new()
            };
            *g += &format!(r#"<{tag} points="{}" {fill}{stroke}/>"#, pts.join(" "));
        }
        Shape::Text { pos, galley, angle } => {
            let turn = if *angle != 0.0 {
                format!(
                    r#" transform="rotate({} {} {})""#,
                    n(angle.to_degrees()),
                    n(pos.x),
                    n(pos.y)
                )
            } else {
                String::new()
            };
            *g += &svg_text(*pos, galley, &turn);
        }
    }
}

/// SVG text as the shapes of its letters, so it looks the same without the font.
pub fn outlined(svg: &str) -> Option<String> {
    let opt = resvg::usvg::Options {
        fontdb: text::font_db(!svg.is_ascii()),
        ..Default::default()
    };
    // The size only has to be there; nothing is cut off at it.
    let doc =
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{svg}</svg>"#);
    let tree = resvg::usvg::Tree::from_str(&doc, &opt).ok()?;
    let out = tree.to_string(&resvg::usvg::WriteOptions {
        indent: resvg::usvg::Indent::None,
        ..Default::default()
    });
    let inner = out.split_once('>')?.1.rsplit_once("</svg>")?.0;
    Some(inner.to_string())
}

/// `text` in the only family of `db`, white, `height` tall and as wide as it is.
pub fn one_line(
    text: &str,
    family: &str,
    db: resvg::usvg::fontdb::Database,
    height: u32,
) -> Option<image::RgbaImage> {
    let h = height as f32;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="2000" height="{h}"><text x="2" y="{}" font-family="'{}'" font-size="{}" fill="white">{}</text></svg>"#,
        n(h * 0.72),
        esc(family),
        n(h * 0.62),
        esc(text)
    );
    let opt = resvg::usvg::Options {
        fontdb: Arc::new(db),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_str(&svg, &opt).ok()?;
    let wide = tree.root().abs_bounding_box().right().ceil() as u32 + 2;
    pixels(&tree, [wide.clamp(1, 2000), height])
}

/// Rasterize shapes into a `size` RGBA image (transparent where nothing is painted).
pub fn rasterize(shapes: &[(Rect, Shape)], size: [u32; 2]) -> Option<image::RgbaImage> {
    let svg = to_svg(shapes, vec2(size[0] as f32, size[1] as f32));
    let mut opt = resvg::usvg::Options::default();
    // Text beyond ASCII may need a font we don't ship.
    opt.fontdb = text::font_db(!svg.is_ascii());
    pixels(&resvg::usvg::Tree::from_str(&svg, &opt).ok()?, size)
}

fn pixels(tree: &resvg::usvg::Tree, size: [u32; 2]) -> Option<image::RgbaImage> {
    let mut pix = resvg::tiny_skia::Pixmap::new(size[0], size[1])?;
    resvg::render(
        tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pix.as_mut(),
    );
    // Premultiplied → straight alpha.
    let px: Vec<u8> = pix
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    image::RgbaImage::from_raw(size[0], size[1], px)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::pos2;

    #[test]
    fn dashes_and_rasterizes() {
        let d = Shape::dashed_line(
            &[Pos2::ZERO, pos2(10.0, 0.0)],
            Stroke::new(1.0, Color32::BLACK),
            2.0,
            3.0,
        );
        assert_eq!(d.len(), 2, "on 0-2, off, on 5-7, off");
        let p = Painter::new(Rect::EVERYTHING);
        p.rect_filled(
            Rect::from_min_size(pos2(2.0, 2.0), vec2(6.0, 6.0)),
            0.0,
            Color32::from_rgb(255, 0, 0),
        );
        let img = rasterize(&p.take(), [10, 10]).unwrap();
        assert_eq!(img.get_pixel(5, 5).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(0, 0).0[3], 0);
    }

    #[test]
    fn a_smaller_copy_keeps_its_colour_at_see_through_edges() {
        // Red beside invisible black: half see-through, still red.
        let rgba = image::RgbaImage::from_fn(8, 8, |x, _| {
            image::Rgba(if x % 2 == 0 { [255, 0, 0, 255] } else { [0; 4] })
        });
        let source = Source::Made(rgba);
        let img = Image {
            key: String::new(),
            source,
        };
        let small = img.rgba([4, 4]).unwrap();
        assert_eq!(small.dimensions(), (4, 4));
        let [r, g, b, a] = small.get_pixel(2, 2).0;
        assert!(
            r > 250 && g == 0 && b == 0 && (126..=129).contains(&a),
            "{r} {g} {b} {a}"
        );
        assert_eq!(img.rgba([99, 99]).unwrap().dimensions(), (8, 8));
    }
}
