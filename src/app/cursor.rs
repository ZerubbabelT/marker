//! The canvas arrow. GPUI only knows system cursors, so marker writes the arrow as a
//! one-cursor Xcursor theme named "marker" and the patched Wayland backend (vendor/gpui-pre-linux) shows it for
//! `CursorStyle::ContextualMenu`, which marker uses for nothing else.
use gpui_kit::CursorStyle;
use std::sync::LazyLock;

/// The style that means "marker's arrow". X11 has only the system's.
pub fn arrow() -> CursorStyle {
    static WAYLAND: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()));
    if *WAYLAND {
        CursorStyle::ContextualMenu
    } else {
        CursorStyle::Arrow
    }
}

/// 2x image of a 32 px box; the tip is at (4, 3) in box pixels.
const PNG: &[u8] = include_bytes!("../../assets/cursor-arrow.png");

/// Xcursor file with the arrow at a few nominal sizes (the box is 4/3 of the nominal size).
fn xcursor() -> Option<Vec<u8>> {
    let src = image::load_from_memory(PNG).ok()?.to_rgba8();
    let images: Vec<(u32, image::RgbaImage)> = [24u32, 32, 48, 64]
        .iter()
        .map(|&n| {
            let side = n * 4 / 3;
            (
                n,
                image::imageops::resize(&src, side, side, image::imageops::FilterType::Lanczos3),
            )
        })
        .collect();
    let mut out = vec![];
    let u32le = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    out.extend_from_slice(b"Xcur");
    u32le(&mut out, 16);
    u32le(&mut out, 0x1_0000);
    u32le(&mut out, images.len() as u32);
    let mut pos = 16 + 12 * images.len() as u32;
    for (n, img) in &images {
        u32le(&mut out, 0xfffd_0002);
        u32le(&mut out, *n);
        u32le(&mut out, pos);
        pos += 36 + 4 * img.width() * img.height();
    }
    for (n, img) in &images {
        for v in [36, 0xfffd_0002, *n, 1, img.width(), img.height()] {
            u32le(&mut out, v);
        }
        let hot = |v: u32| v * img.width() / 32;
        for v in [hot(4), hot(3), 0] {
            u32le(&mut out, v);
        }
        for p in img.pixels() {
            let [r, g, b, a] = p.0;
            let pm = |c: u8| (c as u32 * a as u32 / 255) as u8;
            out.extend_from_slice(&[pm(b), pm(g), pm(r), a]); // premultiplied ARGB, little-endian
        }
    }
    Some(out)
}

/// Write the "marker" cursor theme and put it on XCURSOR_PATH. Call before GPUI starts.
pub fn install() {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("marker/cursors");
    let dir = base.join("marker/cursors");
    let ok = xcursor().is_some_and(|bytes| {
        std::fs::create_dir_all(&dir).is_ok()
            && std::fs::write(dir.join("context-menu"), bytes).is_ok()
            && std::fs::write(
                base.join("marker/index.theme"),
                "[Icon Theme]\nName=marker\n",
            )
            .is_ok()
    });
    if !ok {
        return;
    }
    let rest = std::env::var("XCURSOR_PATH").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_default();
        format!("{home}/.local/share/icons:{home}/.icons:/usr/share/icons:/usr/share/pixmaps")
    });
    // SAFETY: called at startup, before any other thread reads the environment.
    unsafe { std::env::set_var("XCURSOR_PATH", format!("{}:{rest}", base.display())) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_a_valid_xcursor() {
        let x = super::xcursor().unwrap();
        assert_eq!(&x[..4], b"Xcur");
        assert_eq!(
            u32::from_le_bytes(x[12..16].try_into().unwrap()),
            4,
            "four sizes"
        );
        // First image chunk: 32 px box for nominal 24, hotspot (4, 3).
        let at = u32::from_le_bytes(x[24..28].try_into().unwrap()) as usize;
        let field =
            |i: usize| u32::from_le_bytes(x[at + 4 * i..at + 4 * i + 4].try_into().unwrap());
        assert_eq!((field(4), field(5), field(6), field(7)), (32, 32, 4, 3));
    }
}
