//! Points, sizes, rects and colours in canvas units (f32), shared by the editor, layout and drawing.
use std::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pos2 {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

pub const fn pos2(x: f32, y: f32) -> Pos2 {
    Pos2 { x, y }
}

pub const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

impl Pos2 {
    pub const ZERO: Pos2 = pos2(0.0, 0.0);
    pub const fn new(x: f32, y: f32) -> Self {
        pos2(x, y)
    }
    pub fn to_vec2(self) -> Vec2 {
        vec2(self.x, self.y)
    }
    pub fn distance(self, o: Pos2) -> f32 {
        (self - o).length()
    }
    pub fn min(self, o: Pos2) -> Pos2 {
        pos2(self.x.min(o.x), self.y.min(o.y))
    }
    pub fn max(self, o: Pos2) -> Pos2 {
        pos2(self.x.max(o.x), self.y.max(o.y))
    }
    pub fn round(self) -> Pos2 {
        pos2(self.x.round(), self.y.round())
    }
    pub fn lerp(self, o: Pos2, t: f32) -> Pos2 {
        self + (o - self) * t
    }
}

impl Vec2 {
    pub const ZERO: Vec2 = vec2(0.0, 0.0);
    pub const fn new(x: f32, y: f32) -> Self {
        vec2(x, y)
    }
    pub const fn splat(v: f32) -> Self {
        vec2(v, v)
    }
    pub fn length(self) -> f32 {
        self.x.hypot(self.y)
    }
    pub fn length_sq(self) -> f32 {
        self.x * self.x + self.y * self.y
    }
    pub fn normalized(self) -> Vec2 {
        let l = self.length();
        if l > 0.0 { self / l } else { self }
    }
    pub fn rot90(self) -> Vec2 {
        vec2(-self.y, self.x)
    }
    pub fn to_pos2(self) -> Pos2 {
        pos2(self.x, self.y)
    }
    pub fn min(self, o: Vec2) -> Vec2 {
        vec2(self.x.min(o.x), self.y.min(o.y))
    }
    pub fn max(self, o: Vec2) -> Vec2 {
        vec2(self.x.max(o.x), self.y.max(o.y))
    }
    pub fn round(self) -> Vec2 {
        vec2(self.x.round(), self.y.round())
    }
    pub fn abs(self) -> Vec2 {
        vec2(self.x.abs(), self.y.abs())
    }
    pub fn min_elem(self) -> f32 {
        self.x.min(self.y)
    }
    pub fn max_elem(self) -> f32 {
        self.x.max(self.y)
    }
}

impl Add<Vec2> for Pos2 {
    type Output = Pos2;
    fn add(self, v: Vec2) -> Pos2 {
        pos2(self.x + v.x, self.y + v.y)
    }
}
impl Sub<Vec2> for Pos2 {
    type Output = Pos2;
    fn sub(self, v: Vec2) -> Pos2 {
        pos2(self.x - v.x, self.y - v.y)
    }
}
impl Sub for Pos2 {
    type Output = Vec2;
    fn sub(self, o: Pos2) -> Vec2 {
        vec2(self.x - o.x, self.y - o.y)
    }
}
impl AddAssign<Vec2> for Pos2 {
    fn add_assign(&mut self, v: Vec2) {
        *self = *self + v;
    }
}
impl SubAssign<Vec2> for Pos2 {
    fn sub_assign(&mut self, v: Vec2) {
        *self = *self - v;
    }
}
impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        vec2(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        vec2(self.x - o.x, self.y - o.y)
    }
}
impl AddAssign for Vec2 {
    fn add_assign(&mut self, o: Vec2) {
        *self = *self + o;
    }
}
impl SubAssign for Vec2 {
    fn sub_assign(&mut self, o: Vec2) {
        *self = *self - o;
    }
}
impl Neg for Vec2 {
    type Output = Vec2;
    fn neg(self) -> Vec2 {
        vec2(-self.x, -self.y)
    }
}
impl Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        vec2(self.x * k, self.y * k)
    }
}
impl Mul<Vec2> for f32 {
    type Output = Vec2;
    fn mul(self, v: Vec2) -> Vec2 {
        v * self
    }
}
impl Mul for Vec2 {
    type Output = Vec2;
    fn mul(self, o: Vec2) -> Vec2 {
        vec2(self.x * o.x, self.y * o.y)
    }
}
impl MulAssign<f32> for Vec2 {
    fn mul_assign(&mut self, k: f32) {
        *self = *self * k;
    }
}
impl Div<f32> for Vec2 {
    type Output = Vec2;
    fn div(self, k: f32) -> Vec2 {
        vec2(self.x / k, self.y / k)
    }
}
impl Div for Vec2 {
    type Output = Vec2;
    fn div(self, o: Vec2) -> Vec2 {
        vec2(self.x / o.x, self.y / o.y)
    }
}

/// An axis-aligned rect, `min` top-left and `max` bottom-right.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub min: Pos2,
    pub max: Pos2,
}

impl Rect {
    pub const EVERYTHING: Rect = Rect {
        min: pos2(-f32::INFINITY, -f32::INFINITY),
        max: pos2(f32::INFINITY, f32::INFINITY),
    };
    pub const ZERO: Rect = Rect {
        min: Pos2::ZERO,
        max: Pos2::ZERO,
    };
    pub const NOTHING: Rect = Rect {
        min: pos2(f32::INFINITY, f32::INFINITY),
        max: pos2(-f32::INFINITY, -f32::INFINITY),
    };
    pub const fn from_min_max(min: Pos2, max: Pos2) -> Rect {
        Rect { min, max }
    }
    pub fn from_min_size(min: Pos2, s: Vec2) -> Rect {
        Rect { min, max: min + s }
    }
    pub fn from_center_size(c: Pos2, s: Vec2) -> Rect {
        Rect::from_min_size(c - s / 2.0, s)
    }
    pub fn from_two_pos(a: Pos2, b: Pos2) -> Rect {
        Rect::from_min_max(a.min(b), a.max(b))
    }
    pub fn from_points(ps: &[Pos2]) -> Rect {
        ps.iter()
            .fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(*p, *p)))
    }
    pub fn width(&self) -> f32 {
        self.max.x - self.min.x
    }
    pub fn height(&self) -> f32 {
        self.max.y - self.min.y
    }
    pub fn size(&self) -> Vec2 {
        self.max - self.min
    }
    pub fn center(&self) -> Pos2 {
        self.min.lerp(self.max, 0.5)
    }
    pub fn left(&self) -> f32 {
        self.min.x
    }
    pub fn right(&self) -> f32 {
        self.max.x
    }
    pub fn top(&self) -> f32 {
        self.min.y
    }
    pub fn bottom(&self) -> f32 {
        self.max.y
    }
    pub fn left_top(&self) -> Pos2 {
        self.min
    }
    pub fn right_top(&self) -> Pos2 {
        pos2(self.max.x, self.min.y)
    }
    pub fn left_bottom(&self) -> Pos2 {
        pos2(self.min.x, self.max.y)
    }
    pub fn right_bottom(&self) -> Pos2 {
        self.max
    }
    pub fn contains(&self, p: Pos2) -> bool {
        self.min.x <= p.x && p.x <= self.max.x && self.min.y <= p.y && p.y <= self.max.y
    }
    pub fn contains_rect(&self, o: Rect) -> bool {
        self.contains(o.min) && self.contains(o.max)
    }
    pub fn intersects(&self, o: Rect) -> bool {
        self.min.x <= o.max.x
            && o.min.x <= self.max.x
            && self.min.y <= o.max.y
            && o.min.y <= self.max.y
    }
    pub fn intersect(&self, o: Rect) -> Rect {
        Rect::from_min_max(self.min.max(o.min), self.max.min(o.max))
    }
    pub fn union(&self, o: Rect) -> Rect {
        Rect::from_min_max(self.min.min(o.min), self.max.max(o.max))
    }
    pub fn expand(&self, d: f32) -> Rect {
        self.expand2(Vec2::splat(d))
    }
    pub fn expand2(&self, d: Vec2) -> Rect {
        Rect::from_min_max(self.min - d, self.max + d)
    }
    pub fn shrink(&self, d: f32) -> Rect {
        self.expand(-d)
    }
    pub fn translate(&self, v: Vec2) -> Rect {
        Rect::from_min_max(self.min + v, self.max + v)
    }
    pub fn x_range(&self) -> Span {
        Span(self.min.x, self.max.x)
    }
    pub fn y_range(&self) -> Span {
        Span(self.min.y, self.max.y)
    }
}

/// A closed interval along one axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span(pub f32, pub f32);

impl Span {
    pub fn intersects(self, o: Span) -> bool {
        self.0 <= o.1 && o.0 <= self.1
    }
}

/// An sRGB colour with straight (unmultiplied) alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color32([u8; 4]);

impl Color32 {
    pub const TRANSPARENT: Color32 = Color32([0, 0, 0, 0]);
    pub const BLACK: Color32 = Color32([0, 0, 0, 255]);
    pub const WHITE: Color32 = Color32([255, 255, 255, 255]);
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Color32([r, g, b, 255])
    }
    pub const fn from_rgba_unmultiplied(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color32([r, g, b, a])
    }
    pub const fn from_gray(v: u8) -> Self {
        Color32([v, v, v, 255])
    }
    pub const fn from_black_alpha(a: u8) -> Self {
        Color32([0, 0, 0, a])
    }
    pub fn a(self) -> u8 {
        self.0[3]
    }
    pub fn to_srgba_unmultiplied(self) -> [u8; 4] {
        self.0
    }
    /// The same colour, `k` times as opaque.
    pub fn gamma_multiply(self, k: f32) -> Self {
        let [r, g, b, a] = self.0;
        Color32([r, g, b, (a as f32 * k.clamp(0.0, 1.0)).round() as u8])
    }
    /// Straight mix in sRGB, like CSS gradients.
    pub fn lerp_to_gamma(self, o: Color32, t: f32) -> Self {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color32([0, 1, 2, 3].map(|i| m(self.0[i], o.0[i])))
    }
    /// From hue, saturation and value in 0..1.
    pub fn from_hsv(h: f32, s: f32, v: f32) -> Self {
        let h = h.rem_euclid(1.0) * 6.0;
        let (i, f) = (h.floor() as i32, h.fract());
        let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
        let (r, g, b) = match i {
            0 => (v, t, p),
            1 => (q, v, p),
            2 => (p, v, t),
            3 => (p, q, v),
            4 => (t, p, v),
            _ => (v, p, q),
        };
        let c = |x: f32| (x * 255.0).round() as u8;
        Color32::from_rgb(c(r), c(g), c(b))
    }
}
