//! Text layout for the canvas with cosmic-text, the shaper GPUI itself uses on Linux, so laid-out text and the
//! text GPUI draws agree. Layout gives line breaks and every glyph's position; drawing happens elsewhere.
use crate::fonts::Face;
use crate::geom::{Color32, Pos2, Rect, Vec2, pos2, vec2};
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

/// How a run of text looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub font: FontId,
    pub color: Color32,
    /// Distance between baselines; None is the font's own (CSS `normal`).
    pub line_height: Option<f32>,
    /// Extra space after every character, in px.
    pub letter_spacing: f32,
    pub underline: bool,
    pub strike: bool,
}

impl Look {
    pub fn new(font: FontId, color: Color32) -> Self {
        Look {
            font,
            color,
            line_height: None,
            letter_spacing: 0.0,
            underline: false,
            strike: false,
        }
    }

    fn key(&self) -> LookKey {
        let numbers = [
            self.font.size.to_bits(),
            self.line_height.map_or(u32::MAX, f32::to_bits),
            self.letter_spacing.to_bits(),
        ];
        let lines = [self.underline, self.strike];
        (numbers, self.font.face, self.color, lines)
    }
}

type LookKey = ([u32; 3], Face, Color32, [bool; 2]);

/// What to lay out.
pub struct Job {
    pub text: String,
    /// The layer's own look, and the runs that differ: how many bytes each is, and its look. No runs is one look.
    pub look: Look,
    pub runs: Vec<(usize, Look)>,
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
    /// Which of the galley's looks it has.
    pub look: usize,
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

/// Part of a row in one look.
pub struct Run<'a> {
    pub look: &'a Look,
    pub glyphs: &'a [Glyph],
    /// From the row's left edge.
    pub x: f32,
    pub width: f32,
}

impl Run<'_> {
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
    /// The layer's own look first, then its runs'.
    pub looks: Vec<Look>,
    pub align: Align,
    pub rows: Vec<Row>,
    pub size: Vec2,
}

impl Galley {
    pub fn size(&self) -> Vec2 {
        self.size
    }

    pub fn look(&self) -> &Look {
        &self.looks[0]
    }

    pub fn runs<'a>(&'a self, row: &'a Row) -> impl Iterator<Item = Run<'a>> {
        let mut at = 0;
        let parts = row.glyphs.chunk_by(|a, b| a.look == b.look || b.joined);
        parts.map(move |glyphs| {
            at += glyphs.len();
            let x = glyphs[0].x;
            let end = row.glyphs.get(at).map_or(row.width, |g| g.x);
            Run {
                look: &self.looks[glyphs[0].look],
                glyphs,
                x,
                width: end - x,
            }
        })
    }

    /// The width of the longest word, the least that text can be wrapped to without cutting one.
    pub fn widest_word(&self) -> f32 {
        let mut widest: f32 = 0.0;
        for row in &self.rows {
            let mut from = 0.0;
            let ends = row.glyphs.iter().skip(1).map(|g| g.x).chain([row.width]);
            for (g, end) in row.glyphs.iter().zip(ends) {
                let space = g.chr.is_whitespace();
                widest = widest.max(if space { g.x } else { end } - from);
                // Chinese and Japanese wrap between any two characters.
                if space || g.chr == '-' || g.chr >= '\u{2E80}' {
                    from = end;
                }
            }
        }
        widest
    }

    /// The caret position (in characters) closest to `p`, from the anchor.
    pub fn index_at(&self, p: Pos2) -> usize {
        let below = |r: &&Row| p.y < r.top + r.height;
        let Some(row) = self.rows.iter().find(below).or(self.rows.last()) else {
            return 0;
        };
        let x = p.x - row.x;
        let ends = row.glyphs.iter().skip(1).map(|g| g.x).chain([row.width]);
        let mut near = row.glyphs.iter().zip(ends);
        let byte = match near.find(|(g, end)| x < (g.x + end) / 2.0) {
            Some((g, _)) => g.byte,
            None => match row.glyphs.last() {
                // Past the space a line was wrapped at is the next line.
                Some(g) if g.chr == ' ' && g.byte + 1 < self.text.len() => g.byte,
                Some(g) => g.byte + g.chr.len_utf8(),
                None => row.start,
            },
        };
        self.text[..byte.min(self.text.len())].chars().count()
    }

    /// What's behind the characters in `range` when they're selected.
    pub fn marked(&self, range: std::ops::Range<usize>) -> Vec<Rect> {
        let byte = |n: usize| {
            self.text
                .char_indices()
                .nth(n)
                .map_or(self.text.len(), |c| c.0)
        };
        let bytes = byte(range.start)..byte(range.end);
        let mut out = vec![];
        for r in &self.rows {
            let mut inside = r.glyphs.iter().filter(|g| bytes.contains(&g.byte));
            let (x0, x1) = match inside.next() {
                Some(g) => {
                    let after = r.glyphs.iter().find(|g| g.byte >= bytes.end);
                    (g.x, after.map_or(r.width, |g| g.x))
                }
                // An empty line shows as a sliver.
                None if r.glyphs.is_empty() && bytes.contains(&r.start) => (0.0, r.height / 4.0),
                None => continue,
            };
            let min = pos2(r.x + x0, r.top);
            out.push(Rect::from_min_size(min, vec2(x1 - x0, r.height)));
        }
        out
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
            return (Pos2::ZERO, self.look().font.size);
        };
        let x = row
            .glyphs
            .iter()
            .find(|g| g.byte >= b)
            .map_or(row.width, |g| g.x);
        (pos2(row.x + x, row.top), row.height)
    }
}

/// In font sizes: how far a font reaches above and below the baseline, and CSS `line-height: normal`.
type Reach = [f32; 3];

fn reach(fs: &FontSystem, face: Face) -> Reach {
    static KNOWN: Mutex<Vec<(Face, Reach)>> = Mutex::new(vec![]);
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
        let (up, down) = (f32::from(f.ascender()), -f32::from(f.descender()));
        let line = up + down + f32::from(f.line_gap());
        Some([up, down, line].map(|v| v / f32::from(f.units_per_em())))
    };
    let db = fs.db();
    let of_font = db
        .query(&query)
        .and_then(|id| db.with_face_data(id, line).flatten());
    let k = of_font.filter(|k| k[2] > 0.0).unwrap_or([0.97, 0.24, 1.21]);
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
    type Key = (String, LookKey, Vec<(usize, LookKey)>, u32, u8);
    static CACHE: OnceLock<Mutex<std::collections::HashMap<Key, Arc<Galley>>>> = OnceLock::new();
    let key: Key = (
        job.text.clone(),
        job.look.key(),
        job.runs.iter().map(|(n, l)| (*n, l.key())).collect(),
        job.wrap.to_bits(),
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
        looks: g
            .looks
            .iter()
            .map(|l| Look {
                font: FontId::new(l.font.size * scale, l.font.face),
                line_height: l.line_height.map(|h| h * scale),
                letter_spacing: l.letter_spacing * scale,
                ..*l
            })
            .collect(),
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
    let mut fs = fonts(system);
    let fs = fs.as_mut()?;
    let looks: Vec<Look> = std::iter::once(&job.look)
        .chain(job.runs.iter().map(|r| &r.1))
        .copied()
        .collect();
    let line = |fs: &FontSystem, l: &Look| {
        let size = l.font.size.max(0.1);
        let normal = || size * reach(fs, l.font.face)[2];
        Metrics::new(size, l.line_height.unwrap_or_else(normal).max(0.1))
    };
    let lines: Vec<Metrics> = looks.iter().map(|l| line(fs, l)).collect();
    // A row is as tall as CSS makes it: each look's line around the shared baseline, the layer's own included.
    let around = |i: usize, fs: &FontSystem| {
        let (m, [up, down, _]) = (lines[i], reach(fs, looks[i].font.face));
        let above = (m.line_height + (up - down) * m.font_size) / 2.0;
        (above, m.line_height - above)
    };
    let around: Vec<(f32, f32)> = (0..looks.len()).map(|i| around(i, fs)).collect();
    let mut buf = Buffer::new(fs, lines[0]);
    let mut b = buf.borrow_with(fs);
    b.set_size(job.wrap.is_finite().then_some(job.wrap.max(1.0)), None);
    let attrs = |i: usize| {
        let (l, face) = (&looks[i], looks[i].font.face);
        Attrs::new()
            .family(Family::Name(face.family))
            .weight(Weight(face.weight))
            .style(slant(face))
            .letter_spacing(l.letter_spacing / lines[i].font_size)
    };
    if job.runs.is_empty() {
        b.set_text(&job.text, &attrs(0), Shaping::Advanced, None);
    } else {
        let mut at = 0;
        let runs = job.runs.iter().enumerate().map(|(i, (len, _))| {
            at += len;
            let own = attrs(i + 1).metrics(lines[i + 1]).metadata(i + 1);
            (&job.text[at - len..at], own)
        });
        b.set_rich_text(runs, &attrs(0), Shaping::Advanced, None);
    }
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
                    look: g.metadata,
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
        let (mut top, mut baseline, mut height) = (run.line_top, run.line_y, run.line_height);
        if !job.runs.is_empty() {
            let used = glyphs.iter().map(|g| around[g.look]);
            let (up, down) = used.fold(around[0], |a, b| (a.0.max(b.0), a.1.max(b.1)));
            top = rows.last().map_or(0.0, |r: &Row| r.top + r.height);
            (baseline, height) = (top + up, up + down);
        }
        rows.push(Row {
            x,
            top,
            baseline,
            height,
            width,
            start: line + glyphs.first().map_or(0, |g| g.byte - line),
            glyphs,
        });
    }
    let h = rows
        .last()
        .map_or(lines[0].line_height, |r| r.top + r.height);
    Some(Arc::new(Galley {
        text: job.text.clone(),
        looks,
        align: job.align,
        rows,
        size: vec2(w, h),
    }))
}

/// One line, no wrapping, left-aligned.
pub fn line(text: impl Into<String>, font: FontId, color: Color32) -> Arc<Galley> {
    layout(Job {
        text: text.into(),
        look: Look::new(font, color),
        runs: vec![],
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
            look: Look {
                line_height: Some(20.0),
                ..Look::new(f, Color32::BLACK)
            },
            runs: vec![],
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
            look: Look {
                line_height: Some(20.0 * k),
                letter_spacing: 0.5 * k,
                ..Look::new(FontId::proportional(16.0 * k), Color32::BLACK)
            },
            runs: vec![],
            wrap: 120.0 * k,
            align: Align::Center,
        };
        for k in [0.25, 3.0] {
            let (s, real) = (scaled(&layout(job(1.0)), k), layout(job(k)));
            assert_eq!(s.rows.len(), real.rows.len(), "same line breaks at {k}");
            assert_eq!(s.looks, real.looks);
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
