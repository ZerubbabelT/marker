//! Which font a text layer gets: ours, one installed on this computer, or one from Google Fonts, fetched the first
//! time a layer asks for it and kept in the data folder. While it's on its way the text shows in a font we have.
use cosmic_text::fontdb;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Google's families, most used first: name, kind, styles ("400 700i"). From fonts.google.com/metadata/fonts.
const GOOGLE: &str = include_str!("../assets/fonts/google.txt");

/// Weight, and whether it's italic.
pub type Style = (u16, bool);

/// One font file's worth of a family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Face {
    pub family: &'static str,
    pub weight: u16,
    pub italic: bool,
}

impl Face {
    pub const fn inter(weight: u16) -> Face {
        Face {
            family: "Inter",
            weight,
            italic: false,
        }
    }
    pub const MONO: Face = Face {
        family: "Geist Mono",
        weight: 500,
        italic: false,
    };
    fn ours(self) -> bool {
        self == Self::MONO || self == Self::inter(self.weight) && INTER.contains(&self.weight)
    }
}

/// The weights of Inter we ship.
const INTER: [u16; 5] = [400, 500, 600, 700, 900];

pub struct Family {
    pub name: String,
    pub installed: bool,
    /// Google's word for it, "serif" or "handwriting"; empty for one that's only installed here.
    pub kind: &'static str,
    /// Sorted.
    pub styles: Vec<Style>,
}

/// The fonts installed here, read once.
pub fn installed() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

fn is_variable(db: &fontdb::Database, id: fontdb::ID) -> bool {
    let fvar = ttf_parser::Tag::from_bytes(b"fvar");
    db.with_face_data(id, |data, i| {
        ttf_parser::RawFace::parse(data, i).is_ok_and(|f| f.table(fvar).is_some())
    })
    .unwrap_or(false)
}

fn style_of(f: &fontdb::FaceInfo) -> Style {
    (f.weight.0, f.style != fontdb::Style::Normal)
}

/// Every family a design can use: Google's, most used first, then the others installed here, by name. An installed
/// one is used over Google's.
pub fn families() -> &'static [Family] {
    static ALL: OnceLock<Vec<Family>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut google: Vec<Family> = GOOGLE
            .lines()
            .filter_map(|l| {
                let mut parts = l.split('\t');
                let (name, kind, styles) = (parts.next()?, parts.next()?, parts.next()?);
                let style = |s: &str| {
                    let weight = s.trim_end_matches('i').parse().ok()?;
                    Some((weight, s.ends_with('i')))
                };
                let mut styles: Vec<Style> = styles.split(' ').filter_map(style).collect();
                if name == "Inter" {
                    styles.retain(|s| INTER.contains(&s.0));
                }
                Some(Family {
                    name: name.into(),
                    installed: false,
                    kind,
                    styles,
                })
            })
            .collect();
        let at: HashMap<String, usize> = google
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.to_lowercase(), i))
            .collect();
        let db = installed();
        let mut here: std::collections::BTreeMap<&str, Vec<&fontdb::FaceInfo>> = Default::default();
        for f in db.faces() {
            if let Some((name, _)) = f.families.first().filter(|n| !n.0.starts_with('.')) {
                here.entry(name).or_default().push(f);
            }
        }
        let mut only_here = vec![];
        for (name, faces) in here {
            let twin = at.get(&name.to_lowercase()).copied();
            // Ours stay ours. A variable font is only drawn in its default weight, so Google's separate files are better.
            let ours = [Face::inter(400).family, Face::MONO.family].contains(&name);
            if ours || twin.is_some() && faces.iter().any(|f| is_variable(db, f.id)) {
                continue;
            }
            let mut styles: Vec<Style> = faces.iter().map(|f| style_of(f)).collect();
            styles.sort();
            styles.dedup();
            let family = Family {
                name: name.into(),
                installed: true,
                kind: twin.map_or("", |i| google[i].kind),
                styles,
            };
            match twin {
                Some(i) => google[i] = family,
                None => only_here.push(family),
            }
        }
        google.extend(only_here);
        google
    })
}

/// The family called `name`, or what a CSS keyword stands for.
pub fn family(name: &str) -> Option<&'static Family> {
    static BY_NAME: OnceLock<HashMap<String, usize>> = OnceLock::new();
    let by_name = BY_NAME.get_or_init(|| {
        let all = families().iter().enumerate();
        all.map(|(i, f)| (f.name.to_lowercase(), i)).collect()
    });
    let name = name.trim().trim_matches(['"', '\'']).to_lowercase();
    let name = match name.as_str() {
        "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" | "blinkmacsystemfont" => {
            "inter"
        }
        "serif" | "ui-serif" => "noto serif",
        "monospace" | "ui-monospace" => "geist mono",
        n => n,
    };
    by_name.get(name).map(|i| &families()[*i])
}

/// The first family of a CSS `font-family` list that we can get. Inter if there's none.
pub fn pick(list: &str) -> &'static Family {
    list.split(',')
        .find_map(family)
        .or_else(|| family("Inter"))
        .expect("Inter is always listed")
}

/// The style CSS picks for `want`: the same slant if there is one, then the nearest weight, looking the way it's
/// heading first (lighter for a light one, bolder for a bold one).
fn nearest(styles: &[Style], (weight, italic): Style) -> Option<Style> {
    let slant = |i: bool| styles.iter().copied().filter(move |s| s.1 == i);
    let from: Vec<Style> = Some(slant(italic).collect())
        .filter(|v: &Vec<Style>| !v.is_empty())
        .unwrap_or_else(|| slant(!italic).collect());
    from.into_iter().min_by_key(|(w, _)| {
        let turn = match weight {
            400..=500 if (weight..=500).contains(w) => 0,
            0..=500 if *w <= weight => 1,
            501.. if *w >= weight => 1,
            _ => 2,
        };
        (turn, w.abs_diff(weight))
    })
}

/// The style of `f` that's shown for a weight and slant.
pub fn style(f: &Family, weight: u32, italic: bool) -> Style {
    let want = if f.name == "Inter" {
        near_ours(weight)
    } else {
        weight.min(1000) as u16
    };
    nearest(&f.styles, (want, italic)).unwrap_or((400, false))
}

/// Our Inter has no Extra Bold, and has always shown Bold for it.
fn near_ours(weight: u32) -> u16 {
    match weight {
        0..=450 => 400,
        451..=550 => 500,
        551..=650 => 600,
        651..=800 => 700,
        _ => 900,
    }
}

enum State {
    Ready,
    Loading,
    /// Tried again after a while: the network may be back.
    Failed(Instant),
}

fn states() -> MutexGuard<'static, HashMap<Face, State>> {
    static S: OnceLock<Mutex<HashMap<Face, State>>> = OnceLock::new();
    S.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

static ARRIVED: Condvar = Condvar::new();
static COUNT: AtomicU64 = AtomicU64::new(0);
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Goes up with every font that arrives: a layout made before may be out of date.
pub fn count() -> u64 {
    COUNT.load(Ordering::Acquire)
}

/// Called when a font arrives, to draw again.
pub fn on_arrival(f: impl Fn() + Send + Sync + 'static) {
    let _ = WAKE.set(Box::new(f));
}

/// Fonts that came from Google, for GPUI, which keeps its own. Call it before drawing text.
pub fn take_new() -> Vec<std::borrow::Cow<'static, [u8]>> {
    static TAKEN: AtomicU64 = AtomicU64::new(0);
    if TAKEN.swap(count(), Ordering::AcqRel) == count() {
        return vec![];
    }
    std::mem::take(&mut *new_fonts())
        .into_iter()
        .map(Into::into)
        .collect()
}

fn new_fonts() -> MutexGuard<'static, Vec<Vec<u8>>> {
    static NEW: Mutex<Vec<Vec<u8>>> = Mutex::new(vec![]);
    NEW.lock().unwrap_or_else(|e| e.into_inner())
}

/// The font for a CSS `font-family`, weight and slant. Starts fetching it if it isn't here yet; until it arrives
/// that's another weight of the family, or Inter.
pub fn face(list: Option<&str>, weight: u32, italic: bool) -> Face {
    let list = list.unwrap_or("Inter");
    if list == "Inter" && !italic {
        return Face::inter(near_ours(weight));
    }
    type Known = HashMap<(String, u32, bool), Face>;
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    let known = || {
        let k = KNOWN.get_or_init(Default::default).lock();
        k.unwrap_or_else(|e| e.into_inner())
    };
    let key = (list.to_string(), weight, italic);
    if let Some(f) = known().get(&key) {
        return *f;
    }
    let fam = pick(list);
    let (w, i) = style(fam, weight, italic);
    let face = Face {
        family: &fam.name,
        weight: w,
        italic: i,
    };
    if ready(face, fam.installed) {
        known().insert(key, face);
        return face;
    }
    let loaded: Vec<Style> = states()
        .iter()
        .filter(|(f, s)| f.family == fam.name && matches!(s, State::Ready))
        .map(|(f, _)| (f.weight, f.italic))
        .collect();
    match nearest(&loaded, (w, i)) {
        Some((weight, italic)) => Face {
            weight,
            italic,
            ..face
        },
        None => Face::inter(near_ours(weight)),
    }
}

/// The fonts that couldn't be fetched, so something else shows for now.
pub fn failed() -> Vec<Face> {
    let all = states();
    let failed = all.iter().filter(|(_, s)| matches!(s, State::Failed(_)));
    failed.map(|(f, _)| *f).collect()
}

/// Whether `face` can be drawn now; if not, it's being fetched.
fn ready(face: Face, installed_here: bool) -> bool {
    if face.ours() {
        return true;
    }
    let mut all = states();
    match all.get(&face) {
        Some(State::Ready) => return true,
        Some(State::Loading) => return false,
        Some(State::Failed(at)) if at.elapsed() < Duration::from_secs(30) => return false,
        _ => {}
    }
    if installed_here {
        let is = |f: &&fontdb::FaceInfo| {
            f.families.first().is_some_and(|n| n.0 == face.family)
                && style_of(f) == (face.weight, face.italic)
        };
        if let Some(f) = installed().faces().find(is) {
            crate::text::add_font(crate::text::NewFont::Installed(f.clone()));
        }
        all.insert(face, State::Ready);
        return true;
    }
    // Fetched before.
    if let Ok(bytes) = std::fs::read(file(face)) {
        add(face, bytes);
        all.insert(face, State::Ready);
        return true;
    }
    if cfg!(test) {
        return false;
    }
    all.insert(face, State::Loading);
    drop(all);
    std::thread::spawn(move || {
        let got = fetch(face);
        let state = match got {
            Ok(bytes) => {
                add(face, bytes);
                State::Ready
            }
            Err(e) => {
                eprintln!("marker: couldn't get the font {}: {e}", face.family);
                State::Failed(Instant::now())
            }
        };
        states().insert(face, state);
        ARRIVED.notify_all();
        if let Some(wake) = WAKE.get() {
            wake();
        }
    });
    false
}

/// The font file under the family name and weight it was asked for by. In its own words Barlow's Semi Bold is a
/// family called "Barlow SemiBold", which nothing asking for Barlow finds.
fn named(mut font: Vec<u8>, face: Face) -> Option<Vec<u8>> {
    let mut names: Vec<u8> = [0u16, 2, 30].iter().flat_map(|n| n.to_be_bytes()).collect();
    let mut text = vec![];
    // Family, and the PostScript name; both as Windows, UTF-16, US English.
    for (id, name) in [
        (1u16, face.family.to_string()),
        (
            6,
            format!("{}-{}", face.family.replace(' ', ""), face.weight),
        ),
    ] {
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let record = [3, 1, 0x409, id, name.len() as u16, text.len() as u16];
        names.extend(record.iter().flat_map(|n| n.to_be_bytes()));
        text.extend(name);
    }
    names.extend(text);
    font.resize(font.len().next_multiple_of(4), 0);
    let end = font.len() as u32;
    let tables = u16::from_be_bytes(font.get(4..6)?.try_into().ok()?);
    for at in (0..usize::from(tables)).map(|i| 12 + i * 16) {
        match font.get(at..at + 4)? {
            b"name" => {
                let place = [end, names.len() as u32].map(u32::to_be_bytes).concat();
                font.get_mut(at + 8..at + 16)?.copy_from_slice(&place);
            }
            b"OS/2" => {
                let start =
                    u32::from_be_bytes(font.get(at + 8..at + 12)?.try_into().ok()?) as usize;
                let weight = font.get_mut(start + 4..start + 6)?;
                weight.copy_from_slice(&face.weight.to_be_bytes());
            }
            _ => {}
        }
    }
    font.extend(names);
    Some(font)
}

fn add(face: Face, bytes: Vec<u8>) {
    let bytes = named(bytes.clone(), face).unwrap_or(bytes);
    crate::text::add_font(crate::text::NewFont::Fetched(bytes.clone()));
    new_fonts().push(bytes);
    COUNT.fetch_add(1, Ordering::AcqRel);
}

fn file(face: Face) -> PathBuf {
    let slant = if face.italic { "i" } else { "" };
    let dir = crate::server::data_dir().join("fonts").join(face.family);
    dir.join(format!("{}{slant}.ttf", face.weight))
}

/// Google's stylesheet address for these fonts.
pub fn google_css(faces: &[Face]) -> Option<String> {
    let mut by_family: std::collections::BTreeMap<&str, Vec<(u8, u16)>> = Default::default();
    for f in faces {
        if family(f.family).is_some_and(|x| !x.installed) {
            let styles = by_family.entry(f.family).or_default();
            styles.push((u8::from(f.italic), f.weight));
        }
    }
    let one = |(name, mut styles): (&str, Vec<(u8, u16)>)| {
        styles.sort();
        styles.dedup();
        let styles: Vec<String> = styles.iter().map(|(i, w)| format!("{i},{w}")).collect();
        // Google refuses `ital` for a family without italics.
        let slanted = family(name).is_some_and(|f| f.styles.iter().any(|s| s.1));
        let (axes, styles) = if slanted {
            ("ital,wght", styles.join(";"))
        } else {
            ("wght", styles.join(";").replace("0,", ""))
        };
        format!("family={}:{axes}@{styles}", name.replace(' ', "+"))
    };
    let all: Vec<String> = by_family.into_iter().map(one).collect();
    (!all.is_empty()).then(|| {
        format!(
            "https://fonts.googleapis.com/css2?{}&display=swap",
            all.join("&")
        )
    })
}

pub fn curl(url: &str) -> Result<Vec<u8>, String> {
    // Without a browser's name Google answers with plain TrueType files, one per style.
    let out = std::process::Command::new("curl")
        .args([
            "-sSfgL",
            "--proto",
            "=https",
            "--connect-timeout",
            "8",
            "--max-time",
            "60",
            "--retry",
            "2",
            "--max-filesize",
            "50M",
            url,
        ])
        .output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

/// The font file a stylesheet of Google's points to.
fn file_in(css: &[u8]) -> Result<Vec<u8>, String> {
    let css = String::from_utf8_lossy(css);
    let url = css
        .split_once("url(")
        .and_then(|(_, r)| r.split_once(')'))
        .map(|(u, _)| u)
        .filter(|u| u.starts_with("https://fonts.gstatic.com/"))
        .ok_or("Google's answer names no font file")?;
    let bytes = curl(url)?;
    ttf_parser::Face::parse(&bytes, 0).map_err(|e| format!("not a font: {e}"))?;
    Ok(bytes)
}

fn fetch(face: Face) -> Result<Vec<u8>, String> {
    let bytes = file_in(&curl(&google_css(&[face]).ok_or("not a Google font")?)?)?;
    // Kept for next time; without room for it, it's fetched again.
    let to = file(face);
    let part = to.with_extension(format!("{}.part", std::process::id()));
    let _ = std::fs::create_dir_all(to.parent().unwrap())
        .and_then(|_| std::fs::write(&part, &bytes))
        .and_then(|_| std::fs::rename(&part, &to));
    Ok(bytes)
}

/// What `make` makes with the fonts it needs: made again if some had to be fetched first. For pictures and
/// measurements outside the canvas, which can't be drawn again when a font arrives.
pub fn settled<T>(mut make: impl FnMut() -> T) -> T {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let before = count();
        let out = make();
        let mut all = states();
        while all.values().any(|s| matches!(s, State::Loading)) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return out;
            }
            all = ARRIVED
                .wait_timeout(all, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if count() == before {
            return out;
        }
    }
}

/// Names of Google fonts to show in their own font.
#[derive(Default)]
struct Samples {
    asked: std::collections::HashSet<String>,
    /// The last one asked for is made first: it's what's in view.
    queue: Vec<String>,
    done: Vec<(String, image::RgbaImage)>,
    workers: usize,
}

fn samples() -> MutexGuard<'static, Samples> {
    static S: OnceLock<Mutex<Samples>> = OnceLock::new();
    let s = S.get_or_init(Default::default).lock();
    s.unwrap_or_else(|e| e.into_inner())
}

/// Has `name` written in its own font; `take_samples` gives the picture.
pub fn ask_sample(name: &str) {
    let mut s = samples();
    if cfg!(test) || !s.asked.insert(name.into()) {
        return;
    }
    s.queue.push(name.into());
    // Scrolled past: asked for again when it's back in view.
    if s.queue.len() > 30 {
        let old = s.queue.remove(0);
        s.asked.remove(&old);
    }
    if s.workers < 6 {
        s.workers += 1;
        std::thread::spawn(|| {
            loop {
                let next = {
                    let mut s = samples();
                    let next = s.queue.pop();
                    s.workers -= usize::from(next.is_none());
                    next
                };
                let Some(name) = next else { return };
                if let Some(picture) = sample(&name, 48) {
                    samples().done.push((name, picture));
                    if let Some(wake) = WAKE.get() {
                        wake();
                    }
                }
            }
        });
    }
}

pub fn take_samples() -> Vec<(String, image::RgbaImage)> {
    std::mem::take(&mut samples().done)
}

/// `name` written in its own font: a picture, white on nothing. Fetches only those letters.
fn sample(name: &str, height: u32) -> Option<image::RgbaImage> {
    let css = format!(
        "https://fonts.googleapis.com/css2?family={}&text={}",
        name.replace(' ', "+"),
        name.replace(' ', "%20")
    );
    let bytes = file_in(&curl(&css).ok()?).ok()?;
    let mut db = fontdb::Database::new();
    db.load_font_data(bytes);
    let id = db.faces().next()?.families.first()?.0.clone();
    crate::draw::one_line(name, &id, db, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_family_and_the_nearest_style() {
        assert_eq!(
            pick("'Nope Sans', \"playfair display\", serif").name,
            "Playfair Display"
        );
        assert_eq!(pick("Nope Sans").name, "Inter");
        let s = [(300, false), (400, false), (700, false), (400, true)];
        assert_eq!(nearest(&s, (500, false)), Some((400, false)));
        assert_eq!(nearest(&s, (600, false)), Some((700, false)));
        assert_eq!(nearest(&s, (900, true)), Some((400, true)));
        assert_eq!(nearest(&s[..3], (100, true)), Some((300, false)));
        assert_eq!(face(None, 800, false), Face::inter(700));
        let f = |family, weight, italic| Face {
            family,
            weight,
            italic,
        };
        let css = google_css(&[
            f("Lora", 700, true),
            f("Lora", 400, false),
            f("Bebas Neue", 400, false),
        ]);
        assert_eq!(
            css.unwrap(),
            "https://fonts.googleapis.com/css2?family=Bebas+Neue:wght@400&family=Lora:ital,wght@0,400;1,700&display=swap"
        );
    }
}
