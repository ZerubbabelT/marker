//! The download is one bare binary, so the app adds its own app-menu entry and icon.
//! Wayland docks also find the window's icon through this entry (its name matches the app id).

use std::path::Path;

/// Marks an entry as ours and names the binary it opens.
const OURS: &str = "X-Marker-Exec=";

/// Adds the entry on first launch, and again when the binary it opened was moved away.
/// Any other `marker.desktop` is the user's own and stays as it is.
pub fn install() {
    // A dev build would put `target/debug` in the menu.
    if cfg!(debug_assertions) || !cfg!(target_os = "linux") {
        return;
    }
    let result =
        std::env::current_exe().and_then(|exe| add(crate::server::data_dir().parent(), &exe));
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
