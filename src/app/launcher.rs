//! The binary and AppImage downloads are one bare file, so the app adds its own app-menu entry and icon.
//! Wayland docks also find the window's icon through this entry (its name matches the app id).

use std::path::{Path, PathBuf};

/// Where the .deb and AUR packages put the app. They bring their own entry, and update through the package manager.
pub const PACKAGED: &str = "/usr/bin/marker-design";

/// The file the user has and runs: the AppImage, or else the running binary.
pub fn installed_exe() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    Ok(appimage(&exe, var("APPDIR"), var("APPIMAGE")).unwrap_or(exe))
}

/// The AppImage `exe` runs from; it's mounted at `dir` for as long as it runs. Apps started from another
/// app's AppImage (a terminal, an editor) inherit that one's variables, so `exe` has to be inside `dir`.
fn appimage(exe: &Path, dir: Option<PathBuf>, file: Option<PathBuf>) -> Option<PathBuf> {
    file.filter(|_| dir.is_some_and(|dir| !dir.as_os_str().is_empty() && exe.starts_with(dir)))
}

/// Marks an entry as ours and names the binary it opens.
const OURS: &str = "X-Marker-Exec=";

/// Adds the entry on first launch, and again when the binary it opened was moved away.
/// Any other `marker.desktop` is the user's own and stays as it is.
pub fn install() {
    // A dev build would put `target/debug` in the menu.
    if cfg!(debug_assertions) || !cfg!(target_os = "linux") {
        return;
    }
    let result = installed_exe().and_then(|exe| add(crate::server::data_dir().parent(), &exe));
    if let Err(e) = result {
        eprintln!("app menu entry: {e}");
    }
}

fn add(share: Option<&Path>, exe: &Path) -> std::io::Result<()> {
    let (Some(share), Some(exe)) = (share, exe.to_str()) else {
        return Ok(());
    };
    let entry = share.join("applications/marker.desktop");
    if entry.symlink_metadata().is_ok() {
        let text = std::fs::read_to_string(&entry)?;
        let opens = text.lines().find_map(|l| l.strip_prefix(OURS));
        if opens.is_none_or(|p| Path::new(p).exists()) {
            return Ok(());
        }
    } else if exe == PACKAGED {
        return Ok(());
    }
    // ponytail: characters `Exec=` needs escaped are skipped, not escaped; spaces are fine inside the quotes.
    if exe.contains(['"', '`', '$', '\\', '%', '\n']) {
        return Ok(());
    }
    let icon = share.join("icons/marker.svg");
    std::fs::create_dir_all(share.join("icons"))?;
    std::fs::create_dir_all(share.join("applications"))?;
    std::fs::write(&icon, include_bytes!("../../assets/marker.svg"))?;
    std::fs::write(
        &entry,
        format!(
            "[Desktop Entry]\nType=Application\nName=Marker\nComment=Design canvas for coding agents\n\
             Exec=\"{exe}\"\nIcon={}\nStartupWMClass=marker\nCategories=Graphics;\nTerminal=false\n{OURS}{exe}\n",
            icon.display()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::appimage;
    use std::path::{Path, PathBuf};

    #[test]
    fn only_our_own_appimage_counts() {
        let exe = Path::new("/tmp/.mount_markerX/usr/bin/marker-design");
        let (ours, file) = ("/tmp/.mount_markerX", "/home/u/marker.AppImage");
        let of = |dir: &str| appimage(exe, Some(dir.into()), Some(file.into()));
        assert_eq!(of(ours), Some(PathBuf::from(file)));
        assert_eq!(of("/tmp/.mount_editorY"), None, "started from another app");
        assert_eq!(of(""), None);
        assert_eq!(appimage(exe, None, None), None);
    }
}
