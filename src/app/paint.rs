//! Draws the canvas's shapes (`crate::draw`, the same list MCP screenshots rasterize) with GPUI:
//! quads, shadows, images, paths, and text shaped by GPUI at the positions the layout gave it.
use crate::draw::{CornerRadius, Image, Shape, Source, Stroke, StrokeKind, stroke_rect};
use crate::geom::{Color32, Pos2, Rect, vec2};
use crate::text::Galley;
use gpui_kit::{
    App, BorderStyle, Bounds, BoxShadow, Corners, Edges, Font, FontStyle, FontWeight, Hsla,
    PaintQuad, PathBuilder, Pixels, RenderImage, Rgba, SharedString, TextAlign, TextRun, Window,
    point, px, size,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

/// GPU copies of the images shapes show, by image key.
#[derive(Clone, Default)]
pub struct Images {
    copies: Rc<RefCell<HashMap<String, Loaded>>>,
    /// The file images drawn this frame and the most detail each needs: one can be shown at several sizes.
    wanted: Rc<RefCell<HashMap<String, (Arc<Image>, u32)>>>,
}

/// An image as large as it's shown, or up to four times that: a smaller copy is made only once it saves enough.
#[derive(Default)]
struct Loaded {
    /// None until it's loaded, or if it can't be.
    image: Option<Arc<RenderImage>>,
    /// How many times `image` was halved.
    halved: u32,
    loading: bool,
    failed: bool,
}

/// How many times an image `size` can be halved and still fill `shown` screen pixels.
fn halvings(size: [u32; 2], shown: [f32; 2]) -> u32 {
    let spare = (size[0] as f32 / shown[0]).min(size[1] as f32 / shown[1]);
    spare.max(1.0).log2().min(12.0) as u32
}

impl Images {
    /// The copy to draw `img` with at `shown` screen pixels: the last one loaded, until a better one arrives.
    fn get(&self, img: &Arc<Image>, shown: [f32; 2]) -> Option<Arc<RenderImage>> {
        let mut copies = self.copies.borrow_mut();
        let copy = copies.entry(img.key.clone()).or_default();
        if let Source::Made(rgba) = &img.source {
            let make = || Arc::new(render_image(rgba));
            return Some(copy.image.get_or_insert_with(make).clone());
        }
        let halved = halvings(img.size(), shown);
        let mut wanted = self.wanted.borrow_mut();
        let want = wanted
            .entry(img.key.clone())
            .or_insert_with(|| (img.clone(), halved));
        want.1 = want.1.min(halved);
        copy.image.clone()
    }

    /// Loads, in the background, the images whose copy is missing, too coarse or far too big.
    fn load(&self, window: &mut Window, cx: &mut App) {
        let mut copies = self.copies.borrow_mut();
        for (key, (img, halved)) in self.wanted.take() {
            let copy = copies.entry(key.clone()).or_default();
            let fits = copy.image.is_some() && (copy.halved..copy.halved + 2).contains(&halved);
            if fits || copy.loading || copy.failed {
                continue;
            }
            copy.loading = true;
            let size = img.size().map(|v| (v >> halved).max(1));
            let load = cx
                .background_executor()
                .spawn(async move { img.rgba(size).map(|rgba| Arc::new(render_image(&rgba))) });
            let all = self.clone();
            window
                .spawn(cx, async move |cx| {
                    let image = load.await;
                    let _ = cx.update(|window, _| {
                        let mut copies = all.copies.borrow_mut();
                        let copy = copies.entry(key).or_default();
                        copy.loading = false;
                        copy.failed = image.is_none();
                        if copy.failed {
                            return;
                        }
                        copy.halved = halved;
                        if let Some(old) = std::mem::replace(&mut copy.image, image) {
                            let _ = window.drop_image(old);
                        }
                        window.refresh();
                    });
                })
                .detach();
        }
    }

    pub fn paint(&self, shapes: Vec<(Rect, Shape)>, window: &mut Window, cx: &mut App) {
        for (clip, shape) in shapes {
            window.with_content_mask(
                Some(gpui_kit::ContentMask {
                    bounds: bounds(
                        clip.intersect(Rect::from_min_size(Pos2::new(-1e6, -1e6), vec2(2e6, 2e6))),
                    ),
                }),
                |window| self.shape(shape, window, cx),
            );
        }
        // Once the whole frame is drawn: the dashboard paints each file's preview on its own.
        let all = self.clone();
        window.defer(cx, move |window, cx| all.load(window, cx));
    }

    fn shape(&self, shape: Shape, window: &mut Window, cx: &mut App) {
        match shape {
            Shape::Vec(v) => v.into_iter().for_each(|s| self.shape(s, window, cx)),
            Shape::Rect {
                rect,
                radius,
                fill,
                stroke,
                kind,
            } => rect_shape(rect, radius, fill, stroke, kind, window),
            Shape::Shadow {
                rect,
                radius,
                blur,
                color: c,
                inside,
            } => {
                let shadow = |x: f32, y: f32, spread: f32| BoxShadow {
                    color: color(c),
                    offset: point(px(x), px(y)),
                    blur_radius: px(blur / 2.0),
                    spread_radius: px(spread),
                    inset: inside.is_some(),
                };
                if let Some((r, round)) = inside {
                    let by = rect.center() - r.center();
                    let spread = (r.width() - rect.width()) / 2.0;
                    let shadow = shadow(by.x, by.y, spread);
                    window.paint_inset_shadows(bounds(r), corners(round), &[shadow]);
                } else {
                    let shadow = shadow(0.0, 0.0, 0.0);
                    window.paint_drop_shadows(bounds(rect), corners(radius), &[shadow]);
                }
            }
            Shape::Image {
                rect,
                uv,
                radius,
                image,
                opacity,
            } => {
                // The visible part of the image is `uv`; stretch the whole image so that part lands on `rect`.
                let full = vec2(rect.width() / uv.width(), rect.height() / uv.height());
                let min = rect.min - vec2(uv.min.x * full.x, uv.min.y * full.y);
                let image_bounds = bounds(Rect::from_min_size(min, full));
                let k = window.scale_factor();
                let Some(image) = self.get(&image, [full.x * k, full.y * k]) else {
                    return;
                };
                window.with_element_opacity(Some(opacity), |window| {
                    let _ = window.paint_image(
                        bounds(rect),
                        image_bounds,
                        corners(radius),
                        image,
                        0,
                        false,
                    );
                });
            }
            Shape::Circle {
                center,
                radius,
                fill,
                stroke,
            } => window.paint_quad(PaintQuad {
                bounds: bounds(Rect::from_center_size(center, vec2(radius, radius) * 2.0)),
                corner_radii: Corners::all(px(radius)),
                background: color(fill).into(),
                border_widths: Edges::all(px(stroke.width)),
                border_color: color(stroke.color),
                border_style: BorderStyle::Solid,
            }),
            Shape::Path {
                points,
                closed,
                fill,
                stroke,
            } => {
                if closed && fill.a() > 0 && points.len() > 2 {
                    let mut b = PathBuilder::fill();
                    polyline(&mut b, &points, true);
                    if let Ok(path) = b.build() {
                        window.paint_path(path, color(fill));
                    }
                }
                stroke_path(&points, closed, stroke, window);
            }
            Shape::Text { pos, galley, angle } => text(pos, &galley, angle, window, cx),
        }
    }
}

fn corners(r: CornerRadius) -> Corners<Pixels> {
    Corners {
        top_left: px(r.nw),
        top_right: px(r.ne),
        bottom_right: px(r.se),
        bottom_left: px(r.sw),
    }
}

/// A rect with its fill on `rect` and its border on the side `kind` says.
fn rect_shape(
    rect: Rect,
    radius: CornerRadius,
    fill: Color32,
    stroke: Stroke,
    kind: StrokeKind,
    window: &mut Window,
) {
    let w = if stroke.color.a() > 0 {
        stroke.width
    } else {
        0.0
    };
    // GPUI borders sit inside the quad, so the quad is the border's outer edge.
    let outer = stroke_rect(rect, w, kind).expand(w / 2.0);
    let grow = (outer.width() - rect.width()) / 2.0;
    if fill.a() > 0 && (outer != rect || w == 0.0) {
        window.paint_quad(PaintQuad {
            bounds: bounds(rect),
            corner_radii: corners(radius),
            background: color(fill).into(),
            border_widths: Edges::default(),
            border_color: gpui_kit::transparent_black(),
            border_style: BorderStyle::Solid,
        });
        if w == 0.0 {
            return;
        }
    }
    let r = |v: f32| px((v + grow).max(0.0));
    window.paint_quad(PaintQuad {
        bounds: bounds(outer),
        corner_radii: Corners {
            top_left: r(radius.nw),
            top_right: r(radius.ne),
            bottom_right: r(radius.se),
            bottom_left: r(radius.sw),
        },
        background: if outer == rect {
            color(fill)
        } else {
            gpui_kit::transparent_black()
        }
        .into(),
        border_widths: Edges::all(px(w)),
        border_color: color(stroke.color),
        border_style: BorderStyle::Solid,
    });
}

fn polyline(b: &mut PathBuilder, points: &[Pos2], closed: bool) {
    for (i, p) in points.iter().enumerate() {
        let p = point(px(p.x), px(p.y));
        if i == 0 { b.move_to(p) } else { b.line_to(p) }
    }
    if closed {
        b.close();
    }
}

fn stroke_path(points: &[Pos2], closed: bool, s: Stroke, window: &mut Window) {
    if s.width <= 0.0 || s.color.a() == 0 || points.len() < 2 {
        return;
    }
    let mut b = PathBuilder::stroke(px(s.width));
    polyline(&mut b, points, closed);
    if let Ok(path) = b.build() {
        window.paint_path(path, color(s.color));
    }
}

/// Text: the layout decided the line breaks and every glyph's position, GPUI shapes and rasterizes it.
/// Rows are shaped whole unless the text is letter-spaced; then each glyph goes where the layout put it.
fn text(pos: Pos2, g: &Galley, angle: f32, window: &mut Window, cx: &mut App) {
    if angle != 0.0 {
        // Rotated canvas text turns about `pos`.
        let k = window.scale_factor();
        let (sin, cos) = angle.sin_cos();
        let (x, y) = (pos.x * k, pos.y * k);
        let m = gpui_kit::TransformationMatrix {
            rotation_scale: [[cos, -sin], [sin, cos]],
            translation: [x - (cos * x - sin * y), y - (sin * x + cos * y)],
        };
        return window.with_glyph_transform(m, |window| upright_text(pos, g, window, cx));
    }
    upright_text(pos, g, window, cx)
}

fn upright_text(pos: Pos2, g: &Galley, window: &mut Window, cx: &mut App) {
    let ts = window.text_system().clone();
    let new = crate::fonts::take_new();
    if !new.is_empty() {
        let _ = ts.add_fonts(new);
    }
    for row in &g.rows {
        let baseline = pos.y + row.baseline;
        for run in g.runs(row) {
            let (size, face) = (px(run.look.font.size), run.look.font.face);
            let font = Font {
                weight: FontWeight(face.weight as f32),
                style: if face.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
                ..gpui_kit::font(face.family)
            };
            let left = pos.x + row.x;
            let pieces: Vec<(String, f32)> = if run.look.letter_spacing != 0.0 {
                run.clusters().map(|(s, x)| (s, left + x)).collect()
            } else {
                vec![(run.text(), left + run.x)]
            };
            for (s, x) in pieces {
                if s.trim().is_empty() {
                    continue;
                }
                let of = TextRun {
                    len: s.len(),
                    font: font.clone(),
                    color: color(run.look.color),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = ts.shape_line(SharedString::from(s), size, &[of], None);
                let h = line.ascent + line.descent;
                let _ = line.paint(
                    point(px(x), px(baseline) - line.ascent),
                    h,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
    }
}

pub fn color(c: Color32) -> Hsla {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
    .into()
}

pub fn bounds(r: Rect) -> Bounds<Pixels> {
    Bounds::new(
        point(px(r.min.x), px(r.min.y)),
        size(px(r.width()), px(r.height())),
    )
}

pub fn pos(p: gpui_kit::Point<Pixels>) -> Pos2 {
    Pos2::new(f32::from(p.x), f32::from(p.y))
}

pub fn rect(b: Bounds<Pixels>) -> Rect {
    Rect::from_min_size(
        pos(b.origin),
        vec2(f32::from(b.size.width), f32::from(b.size.height)),
    )
}

/// GPUI wants BGRA.
pub fn render_image(img: &image::RgbaImage) -> RenderImage {
    let mut buf = img.clone();
    for p in buf.pixels_mut() {
        p.0.swap(0, 2);
    }
    RenderImage::new(vec![image::Frame::new(buf)])
}
