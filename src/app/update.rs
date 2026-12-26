use super::{
    Workspace,
    launcher::{PACKAGED, installed_exe},
};
use gpui_kit::{
    Anchor, App, IntoElement, ParentElement, Styled, WeakEntity, Window,
    component::{
        Sizable, WindowExt,
        button::{Button, ButtonVariants},
        notification::Notification,
        progress::Progress,
        v_flex,
    },
    div,
};
use std::path::Path;

const RELEASES: &str = "https://github.com/ZerubbabelT/marker/releases";

#[derive(Clone)]
pub struct Release {
    pub version: String,
    /// Its page on GitHub.
    url: String,
    /// Bytes to download, 0 if unknown.
    size: u64,
}

/// The latest release, if it's newer than this version. Asks GitHub's website, not its API: that one answers only
/// 60 times an hour per network, whoever asks.
pub fn available() -> Option<Release> {
    // releases/latest redirects to releases/tag/v1.2.3.
    let url = head(&format!("{RELEASES}/latest"), &[], "%{redirect_url}")?;
    let version = url.rsplit('/').next()?.to_string();
    if !is_newer(env!("CARGO_PKG_VERSION"), &version) {
        return None;
    }
    let size = asset().and_then(|a| {
        let file = format!("{RELEASES}/download/{version}/{a}");
        let size = head(&file, &["--location"], "%header{content-length}")?;
        size.parse().ok()
    });
    Some(Release {
        size: size.unwrap_or(0),
        version,
        url,
    })
}

/// What curl's `--write-out` says about `url`, without downloading it.
fn head(url: &str, args: &[&str], out: &str) -> Option<String> {
    let run = std::process::Command::new("curl")
        .args(["--fail", "--silent", "--head", "--max-time", "5"])
        .args(["--output", "/dev/null", "--write-out", out])
        .args(args)
        .arg(url)
        .output()
        .ok()
        .filter(|run| run.status.success())?;
    String::from_utf8(run.stdout).ok()
}

/// The release asset this install can replace itself with. None for a package, which only the package manager
/// may change, and for platforms without a release (only Linux x86_64 is published).
fn asset() -> Option<&'static str> {
    let (exe, installed) = (std::env::current_exe().ok()?, installed_exe().ok()?);
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) || installed == Path::new(PACKAGED) {
        None
    } else if installed != exe {
        Some("marker-linux-x86_64.AppImage")
    } else {
        Some("marker-linux-x86_64")
    }
}

/// Where the new version is downloaded to: beside the running one, so it can be swapped in atomically.
fn download_path() -> std::io::Result<std::path::PathBuf> {
    Ok(installed_exe()?.with_file_name(".marker-update"))
}

/// Downloads release `tag` next to the running binary, checks it against the release's published SHA-256,
/// and swaps it in. Returns the path to restart. Blocks for the download; call it off the UI thread.
pub fn install(tag: &str) -> Result<std::path::PathBuf, String> {
    let asset = asset().ok_or("No automatic update for this platform")?;
    // Read before the swap: afterwards /proc/self/exe points at the replaced file.
    let exe = installed_exe().map_err(|e| e.to_string())?;
    let tmp = download_path().map_err(|e| e.to_string())?;
    let sum = exe.with_file_name(".marker-update.sha256");
    let result = if fetch(tag, asset, &tmp) && fetch(tag, &format!("{asset}.sha256"), &sum) {
        std::fs::read_to_string(&sum)
            .map_err(|e| e.to_string())
            .and_then(|s| verify(&tmp, &s))
            .and_then(|()| replace(&tmp, &exe))
    } else {
        Err("Couldn't download the update".into())
    };
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(&sum);
    result.map(|()| exe)
}

/// Downloads one release file to `out`. Gives up only when the download stalls, however slow the connection.
fn fetch(tag: &str, name: &str, out: &std::path::Path) -> bool {
    std::process::Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--location",
            "--connect-timeout",
            "15",
        ])
        .args(["--speed-limit", "1000", "--speed-time", "30"])
        .arg(format!("{RELEASES}/download/{tag}/{name}"))
        .arg("--output")
        .arg(out)
        .status()
        .is_ok_and(|s| s.success())
}

/// `file` hashes to the first word of `sums` (`sha256sum` output). Catches a cut-off or swapped download;
/// it can't catch someone who can replace both files in the release.
fn verify(file: &std::path::Path, sums: &str) -> Result<(), String> {
    let want = sums
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let out = std::process::Command::new("sha256sum")
        .arg(file)
        .output()
        .map_err(|e| format!("Couldn't check the download: {e}"))?;
    let got = String::from_utf8_lossy(&out.stdout);
    let got = got.split_whitespace().next().unwrap_or("");
    if want.len() == 64 && got == want {
        Ok(())
    } else {
        Err("The download doesn't match the release's checksum".into())
    }
}

/// Checks `new` is an executable and atomically moves it over `exe` (same directory, so `rename` is atomic).
fn replace(new: &std::path::Path, exe: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let bytes = std::fs::read(new).map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"\x7fELF") {
        return Err("The download isn't a marker binary".into());
    }
    std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| e.to_string())?;
    std::fs::rename(new, exe).map_err(|e| format!("Couldn't replace {}: {e}", exe.display()))
}

/// Replaces this process with `exe`, same arguments. Only returns on failure. Sockets are close-on-exec,
/// so the new process can bind the same ports; files are already saved on every edit.
pub fn restart(exe: &std::path::Path) -> String {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .exec()
        .to_string()
}

fn is_newer(current: &str, latest: &str) -> bool {
    semver::Version::parse(current)
        .ok()
        .zip(semver::Version::parse(latest.trim_start_matches('v')).ok())
        .is_some_and(|(current, latest)| latest > current)
}

/// Identifies the update toast, so each step replaces the last instead of stacking.
struct UpdateToast;

fn toast() -> Notification {
    Notification::new()
        .id::<UpdateToast>()
        .placement(Anchor::BottomRight)
        .autohide(false)
}

/// A small corner card: the versions and an Update now button, or for a package, how to update it.
pub fn show(release: Release, ws: WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
    let itself = asset().is_some();
    let how = match installed_exe() {
        Ok(exe) if exe == Path::new(PACKAGED) => {
            "\nInstalled as a package: update it with your package manager, or download the new one."
        }
        _ => "",
    };
    let note = toast()
        .title("New update available")
        .message(format!(
            "v{} → {}{how}",
            env!("CARGO_PKG_VERSION"),
            release.version
        ))
        .content(move |_, _, _| {
            let (release, ws) = (release.clone(), ws.clone());
            Button::new("update-now")
                .primary()
                .small()
                .w_full()
                .mt_2()
                .label(if itself {
                    "Update now"
                } else {
                    "Open release page"
                })
                .on_click(move |_, window, cx| update_now(&release, ws.clone(), window, cx))
                .into_any_element()
        });
    window.push_notification(note, cx);
}

/// The toast while updating: how much of `size` has arrived in `file`, then that it's installing.
fn progress(version: &str, file: std::path::PathBuf, size: u64) -> Notification {
    // The most seen so far: the file is moved away once it's complete.
    let seen = std::cell::Cell::new(0);
    toast()
        .title(format!("Updating to {version}"))
        .content(move |_, window, _| {
            let now = std::fs::metadata(&file).map_or(0, |m| m.len());
            seen.set(seen.get().max(now));
            window.request_animation_frame();
            let mb = |bytes: u64| bytes as f64 / 1e6;
            let done = size > 0 && seen.get() >= size;
            let text = match size {
                _ if done => "Installing… marker restarts when it's done".to_string(),
                0 => format!("{:.0} MB downloaded", mb(seen.get())),
                _ => format!("{:.0} of {:.0} MB", mb(seen.get()), mb(size)),
            };
            v_flex()
                .mt_2()
                .gap_2()
                .child(
                    Progress::new("update-progress")
                        .loading(size == 0)
                        .value(100. * seen.get() as f32 / size.max(1) as f32),
                )
                .child(div().text_sm().child(text))
                .into_any_element()
        })
}

/// Installs `release` in the background and restarts into it; the release page is the fallback.
fn update_now(release: &Release, ws: WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
    let Release { version, url, size } = release.clone();
    let (Some(_), Ok(file)) = (asset(), download_path()) else {
        cx.open_url(&url);
        return;
    };
    let _ = std::fs::remove_file(&file); // an interrupted update's, or it would count as progress
    window.push_notification(progress(&version, file, size), cx);
    let task = cx
        .background_executor()
        .spawn(async move { install(&version) });
    window
        .spawn(cx, async move |cx| {
            let err = match task.await {
                Ok(exe) => {
                    let _ = ws.update(cx, |ws, _| ws.finish_typing());
                    restart(&exe)
                }
                Err(e) => e,
            };
            let _ = cx.update(|window, cx| {
                let note = toast()
                    .title("Update failed")
                    .message(err)
                    .content(move |_, _, _| {
                        let url = url.clone();
                        Button::new("update-page")
                            .small()
                            .w_full()
                            .mt_2()
                            .label("Open release page")
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .into_any_element()
                    });
                window.push_notification(note, cx);
            });
        })
        .detach();
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_update_only_replaces_the_binary_with_an_executable() {
        let dir = std::env::temp_dir().join(format!("marker-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (new, exe) = (dir.join("new"), dir.join("marker"));
        std::fs::write(&exe, b"old").unwrap();
        std::fs::write(&new, b"<html>Not Found</html>").unwrap();
        assert!(super::replace(&new, &exe).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        std::fs::write(&new, b"\x7fELF new").unwrap();
        super::replace(&new, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF new");
        assert!(!new.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_update_must_match_its_published_checksum() {
        let dir = std::env::temp_dir().join(format!("marker-sum-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("marker-linux-x86_64");
        std::fs::write(&file, b"\x7fELF new").unwrap();
        let out = std::process::Command::new("sha256sum")
            .arg(&file)
            .output()
            .unwrap();
        let good = String::from_utf8(out.stdout).unwrap();
        assert!(super::verify(&file, &good).is_ok());
        assert!(super::verify(&file, &good.to_uppercase()).is_ok());
        std::fs::write(&file, b"\x7fELF cut").unwrap();
        assert!(super::verify(&file, &good).is_err(), "a different file");
        assert!(super::verify(&file, "").is_err(), "no checksum");
        assert!(super::verify(&file, "<html>Not Found</html>").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_newer_stable_versions_trigger_the_dialog() {
        assert!(super::is_newer("0.1.0", "v0.1.1"));
        assert!(!super::is_newer("0.1.1", "v0.1.1"));
        assert!(!super::is_newer("0.2.0", "not-a-version"));
    }
}
