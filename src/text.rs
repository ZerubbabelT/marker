//! Text layout for the canvas with cosmic-text, the shaper GPUI itself uses on Linux, so laid-out text and the
//! text GPUI draws agree. Layout gives line breaks and every glyph's position; drawing happens elsewhere.
use crate::fonts::Face;
use crate::geom::{Color32, Pos2, Vec2, pos2, vec2};
use cosmic_text::{
    Attrs, Buffer, Fallback, Family, FontSystem, Metrics, PlatformFallback, Shaping, Style, Weight,
    fontdb,
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// Inter in the canvas weights, and Geist Mono for readouts.
pub const FONTS: [&[u8]; 6] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    include_bytes!("../assets/fonts/Inter-Black.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
];

/// A font a design uses that isn't one of ours.
pub enum NewFont {
    Fetched(Vec<u8>),
    Installed(fontdb::FaceInfo),
}

impl NewFont {
    fn add_to(&self, db: &mut fontdb::Database) {
        match self {
            NewFont::Fetched(bytes) => db.load_font_data(bytes.clone()),
            NewFont::Installed(f) => {
                db.push_face_info(f.clone());
            }
        }
    }
}

static DBS: Mutex<[Option<Arc<fontdb::Database>>; 2]> = Mutex::new([None, None]);
static SYSTEMS: [Mutex<Option<FontSystem>>; 2] = [Mutex::new(None), Mutex::new(None)];

/// Makes a font usable in layout and exports.
pub fn add_font(font: NewFont) {
    for system in [false, true] {
        // The fonts installed here are all in the second one, once that's needed.
        if system && matches!(font, NewFont::Installed(_)) {
            continue;
        }
        let mut fs = SYSTEMS[usize::from(system)]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !system {
            font_db(false); // made, if it wasn't
        }
        if let Some(fs) = fs.as_mut() {
            font.add_to(fs.db_mut());
        }
        let mut dbs = DBS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(db) = dbs[usize::from(system)].as_mut() {
            font.add_to(Arc::make_mut(db));
        }
    }
}

/// Our own fonts and the ones designs use, so layout is the same on every machine. `system` adds the ones installed
/// here, for emoji and scripts ours don't have; they're only read once such text turns up.
pub fn font_db(system: bool) -> Arc<fontdb::Database> {
    let mut dbs = DBS.lock().unwrap_or_else(|e| e.into_inner());
    let own = dbs[0].get_or_insert_with(|| {
        let mut db = fontdb::Database::new();
        for f in FONTS {
            db.load_font_data(f.to_vec());
        }
        db.set_sans_serif_family("Inter");
        Arc::new(db)
    });
    if !system {
        return own.clone();
    }
    let own = own.clone();
    let all = dbs[1].get_or_insert_with(|| {
        let mut db = fontdb::Database::clone(&own);
        let is = |f: &fontdb::FaceInfo, name: &str| f.families.iter().any(|(n, _)| n == name);
        // An installed Inter mustn't stand in for ours.
        let ours = [Face::inter(400).family, Face::MONO.family];
        let mut faces: Vec<_> = crate::fonts::installed()
            .faces()
            .filter(|f| !ours.iter().any(|name| is(f, name)))
            .collect();
        // resvg takes the first font that has the character; cosmic-text goes by its own list.
        let first = PlatformFallback.common_fallback();
        faces.sort_by_key(|f| {
            let rank = first.iter().position(|name| is(f, name));
            let plain = f.style == fontdb::Style::Normal && f.weight == Weight::NORMAL;
            (rank.unwrap_or(first.len()), !plain)
        });
        for f in faces {
            db.push_face_info(f.clone());
        }
        Arc::new(db)
    });
    all.clone()
}

type Fonts = MutexGuard<'static, Option<FontSystem>>;

fn fonts(system: bool) -> Fonts {
    let mut fs = SYSTEMS[usize::from(system)]
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    fs.get_or_insert_with(|| {
        let db = fontdb::Database::clone(&font_db(system));
        FontSystem::new_with_locale_and_db("en-US".into(), db)
    });
    fs
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Min,
    Center,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontId {
    pub size: f32,
    pub face: Face,
}

impl FontId {
    pub fn new(size: f32, face: Face) -> Self {
        FontId { size, face }
    }
    pub fn proportional(size: f32) -> Self {
        Self::new(size, Face::inter(400))
    }
    pub fn monospace(size: f32) -> Self {
        Self::new(size, Face::MONO)
    }
}

/// What to lay out.
pub struct Job {
    pub text: String,
    pub font: FontId,
    pub color: Color32,
    /// Distance between baselines; None is the font's own (CSS `normal`).
    pub line_height: Option<f32>,
    /// Extra space after every character, in px.
    pub letter_spacing: f32,
    pub wrap: f32,
    pub align: Align,
}

#[derive(Clone, Copy)]
pub struct Glyph {
    pub chr: char,
    /// From the row's left edge.
    pub x: f32,
    /// Byte offset of `chr` in the text.
    pub byte: usize,
    /// Drawn as one with the character before it: an accent, or the rest of an emoji.
    pub joined: bool,
}

pub struct Row {
    /// Left edge, from the galley's anchor (negative when centred or right-aligned).
    pub x: f32,
    pub top: f32,
    pub baseline: f32,
    pub height: f32,
    pub width: f32,
    /// Byte offset where the row starts.
    pub start: usize,
    pub glyphs: Vec<Glyph>,
}

impl Row {
    pub fn text(&self) -> String {
        self.glyphs.iter().map(|g| g.chr).collect()
    }

    /// What's drawn as one, and where it starts.
    pub fn clusters(&self) -> impl Iterator<Item = (String, f32)> {
        let clusters = self.glyphs.chunk_by(|_, b| b.joined);
        clusters.map(|c| (c.iter().map(|g| g.chr).collect(), c[0].x))
    }
}

/// Laid-out text. Positions are relative to the anchor it's drawn at: the top of the text, and its left edge,
/// centre or right edge depending on `align`.
pub struct Galley {
    pub text: String,
    pub font: FontId,
    pub color: Color32,
    pub letter_spacing: f32,
    pub align: Align,
    pub rows: Vec<Row>,
    pub size: Vec2,
}

impl Galley {
    pub fn size(&self) -> Vec2 {
        self.size
    }

    /// Top of the caret before character `ch`, and its height.
    pub fn caret(&self, ch: usize) -> (Pos2, f32) {
        let b = self
            .text
            .char_indices()
            .nth(ch)
            .map_or(self.text.len(), |(b, _)| b);
        let Some(row) = self
            .rows
            .iter()
            .rev()
            .find(|r| r.start <= b)
            .or(self.rows.first())
        else {
            return (Pos2::ZERO, self.font.size);
        };
        let x = row
            .glyphs
            .iter()
            .find(|g| g.byte >= b)
            .map_or(row.width, |g| g.x);
        (pos2(row.x + x, row.top), row.height)
    }
}

/// CSS `line-height: normal`, in font sizes: what the font asks for.
fn normal_line(fs: &FontSystem, face: Face) -> f32 {
    static KNOWN: Mutex<Vec<(Face, f32)>> = Mutex::new(vec![]);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = known.iter().find(|k| k.0 == face) {
        return k.1;
    }
    let query = fontdb::Query {
        families: &[Family::Name(face.family)],
        weight: Weight(face.weight),
        style: slant(face),
        ..Default::default()
    };
    let line = |data: &[u8], i: u32| {
        let f = ttf_parser::Face::parse(data, i).ok()?;
        let units = f32::from(f.ascender()) - f32::from(f.descender()) + f32::from(f.line_gap());
        Some(units / f32::from(f.units_per_em()))
    };
    let db = fs.db();
    let of_font = db
        .query(&query)
        .and_then(|id| db.with_face_data(id, line).flatten());
    let k = of_font.filter(|k| *k > 0.0).unwrap_or(1.21);
    known.push((face, k));
    k
}

fn slant(face: Face) -> Style {
    if face.italic {
        Style::Italic
    } else {
        Style::Normal
    }
}

/// Shaping is the canvas's hottest path (every text layer, every frame and every relayout), so galleys are
/// memoised by their whole job. ponytail: cleared wholesale when full; an LRU if zooming thrashes it.
pub fn layout(job: Job) -> Arc<Galley> {
    type Key = (String, [u32; 4], Face, Color32, u8);
    static CACHE: OnceLock<Mutex<std::collections::HashMap<Key, Arc<Galley>>>> = OnceLock::new();
    let key: Key = (
        job.text.clone(),
        [
            job.font.size.to_bits(),
            job.line_height.map_or(u32::MAX, f32::to_bits),
            job.letter_spacing.to_bits(),
            job.wrap.to_bits(),
        ],
        job.font.face,
        job.color,
        job.align as u8,
    );
    let cache = CACHE.get_or_init(Default::default);
    if let Some(g) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return g.clone();
    }
    let g = shape(job);
    let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() >= 50_000 {
        c.clear();
    }
    c.insert(key, g.clone());
    g
}

/// `g` at `scale`× its size: the same line breaks, every position and size scaled.
pub fn scaled(g: &Arc<Galley>, scale: f32) -> Arc<Galley> {
    if scale == 1.0 {
        return g.clone();
    }
    // Keyed by the source galley's address; the entry holds the source alive, so the address can't be reused.
    type Cache = std::collections::HashMap<(usize, u32), (Arc<Galley>, Arc<Galley>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let key = (Arc::as_ptr(g) as usize, scale.to_bits());
    let cache = CACHE.get_or_init(Default::default);
    if let Some((_, s)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return s.clone();
    }
    let rows = g
        .rows
        .iter()
        .map(|r| Row {
            x: r.x * scale,
            top: r.top * scale,
            baseline: r.baseline * scale,
            height: r.height * scale,
            width: r.width * scale,
            start: r.start,
            glyphs: r
                .glyphs
                .iter()
                .map(|gl| Glyph {
                    x: gl.x * scale,
                    ..*gl
                })
                .collect(),
        })
        .collect();
    let s = Arc::new(Galley {
        text: g.text.clone(),
        font: FontId {
            size: g.font.size * scale,
            ..g.font
        },
        color: g.color,
        letter_spacing: g.letter_spacing * scale,
        align: g.align,
        rows,
        size: g.size * scale,
    });
    let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
    // ponytail: cleared wholesale when full, like `layout`'s cache.
    if c.len() >= 50_000 {
        c.clear();
    }
    c.insert(key, (g.clone(), s.clone()));
    s
}

fn shape(job: Job) -> Arc<Galley> {
    shape_with(&job, false)
        .or_else(|| shape_with(&job, true))
        .unwrap()
}

/// None if our own fonts lack a character, unless `system` fonts were allowed already.
fn shape_with(job: &Job, system: bool) -> Option<Arc<Galley>> {
    let size = job.font.size.max(0.1);
    let mut fs = fonts(system);
    let fs = fs.as_mut()?;
    let face = job.font.face;
    let lh = job
        .line_height
        .unwrap_or_else(|| size * normal_line(fs, face))
        .max(0.1);
    let mut buf = Buffer::new(fs, Metrics::new(size, lh));
    let mut b = buf.borrow_with(fs);
    b.set_size(job.wrap.is_finite().then_some(job.wrap.max(1.0)), None);
    let attrs = Attrs::new()
        .family(Family::Name(face.family))
        .weight(Weight(face.weight))
        .style(slant(face))
        .letter_spacing(job.letter_spacing / size);
    b.set_text(&job.text, &attrs, Shaping::Advanced, None);
    b.shape_until_scroll(false);
    // Byte offset of each line (cosmic-text splits on line breaks and indexes glyphs per line).
    let mut starts = vec![0];
    for (i, c) in job.text.char_indices() {
        if c == '\n' {
            starts.push(i + 1);
        }
    }
    let mut rows = vec![];
    let mut w: f32 = 0.0;
    for run in b.layout_runs() {
        let line = starts.get(run.line_i).copied().unwrap_or(0);
        if !system && run.glyphs.iter().any(|g| g.glyph_id == 0) {
            return None;
        }
        let mut glyphs: Vec<Glyph> = vec![];
        for (at, g) in run.glyphs.iter().enumerate() {
            // Several glyphs can draw one cluster; its characters are listed once.
            if at > 0 && run.glyphs[at - 1].start == g.start {
                continue;
            }
            let s = &run.text[g.start..g.end];
            for (k, (i, chr)) in s.char_indices().enumerate() {
                glyphs.push(Glyph {
                    chr,
                    x: g.x + g.w * k as f32 / s.chars().count() as f32,
                    byte: line + g.start + i,
                    joined: k > 0,
                });
            }
        }
        // Letter spacing trails the last character; CSS keeps it, so does the width.
        let width = run.line_w;
        w = w.max(width);
        let x = match job.align {
            Align::Min => 0.0,
            Align::Center => -width / 2.0,
            Align::Max => -width,
        };
        rows.push(Row {
            x,
            top: run.line_top,
            baseline: run.line_y,
            height: run.line_height,
            width,
            start: line + glyphs.first().map_or(0, |g| g.byte - line),
            glyphs,
        });
    }
    let h = rows.last().map_or(lh, |r| r.top + r.height);
    Some(Arc::new(Galley {
        text: job.text.clone(),
        font: job.font,
        color: job.color,
        letter_spacing: job.letter_spacing,
        align: job.align,
        rows,
        size: vec2(w, h),
    }))
}

/// One line, no wrapping, left-aligned.
pub fn line(text: impl Into<String>, font: FontId, color: Color32) -> Arc<Galley> {
    layout(Job {
        text: text.into(),
        font,
        color,
        line_height: None,
        letter_spacing: 0.0,
        wrap: f32::INFINITY,
        align: Align::Min,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_aligns_and_finds_the_caret() {
        let f = FontId::proportional(16.0);
        let one = line("Hello", f, Color32::BLACK);
        assert_eq!(one.rows.len(), 1);
        assert!(one.size.x > 30.0 && one.size.x < 50.0, "{}", one.size.x);
        assert!((one.size.y - 16.0 * 1.21).abs() < 0.5);
        let two = layout(Job {
            text: "Hello world\nagain".into(),
            font: f,
            color: Color32::BLACK,
            line_height: Some(20.0),
            letter_spacing: 0.0,
            wrap: 60.0,
            align: Align::Center,
        });
        assert_eq!(two.rows.len(), 3, "wrapped once, then the line break");
        assert_eq!(two.size.y, 60.0);
        assert!(two.rows[0].x < 0.0, "centred rows start left of the anchor");
        let (p, h) = two.caret(12); // the 'a' of "again"
        assert_eq!((p.y, h), (40.0, 20.0));
        assert_eq!(p.x, two.rows[2].x);
    }

    #[test]
    fn scaling_matches_shaping_at_the_scaled_size() {
        let job = |k: f32| Job {
            text: "The quick brown fox jumps over the lazy dog".into(),
            font: FontId::proportional(16.0 * k),
            color: Color32::BLACK,
            line_height: Some(20.0 * k),
            letter_spacing: 0.5 * k,
            wrap: 120.0 * k,
            align: Align::Center,
        };
        for k in [0.25, 3.0] {
            let (s, real) = (scaled(&layout(job(1.0)), k), layout(job(k)));
            assert_eq!(s.rows.len(), real.rows.len(), "same line breaks at {k}");
            assert_eq!(s.font.size, real.font.size);
            for (a, b) in s.rows.iter().zip(&real.rows) {
                assert!(
                    (a.width - b.width).abs() <= 0.02 * b.width + 0.5,
                    "{k}: {} vs {}",
                    a.width,
                    b.width
                );
                assert!((a.baseline - b.baseline).abs() <= 0.5, "{k}");
            }
        }
    }
}
