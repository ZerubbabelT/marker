use gpui_kit::{
    App, ParentElement, Styled, Window,
    component::{
        WindowExt,
        button::{Button, ButtonVariants},
        v_flex,
    },
    div, px,
};
use serde_json::Value;

const RELEASE: &str = "https://api.github.com/repos/ZerubbabelT/marker/releases/latest";

pub fn available() -> Option<(String, String)> {
    let response = release_response(
        || {
            std::process::Command::new("gh")
                .env("GH_PROMPT_DISABLED", "1")
                .args(["api", "repos/ZerubbabelT/marker/releases/latest"])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| out.stdout)
        },
        || {
            std::process::Command::new("curl")
                .args([
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--max-time",
                    "5",
                    "--header",
                    "Accept: application/vnd.github+json",
                    "--header",
                    "User-Agent: marker",
                    RELEASE,
                ])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| out.stdout)
        },
    )?;
    let release: Value = serde_json::from_slice(&response).ok()?;
    Some((
        release["tag_name"].as_str()?.to_string(),
        release["html_url"].as_str()?.to_string(),
    ))
}

fn release_response(
    authenticated: impl FnOnce() -> Option<Vec<u8>>,
    public: impl FnOnce() -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    authenticated().or_else(public)
}

/// The release asset this build can replace itself with (only Linux x86_64 is published).
const ASSET: Option<&str> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("marker-linux-x86_64")
} else {
    None
};

/// Downloads release `tag` next to the running binary and swaps it in. Returns the path to restart.
/// Blocks for the download; call it off the UI thread.
pub fn install(tag: &str) -> Result<std::path::PathBuf, String> {
    let asset = ASSET.ok_or("No automatic update for this platform")?;
    // Read before the swap: afterwards /proc/self/exe points at the replaced file.
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let tmp = exe.with_file_name(".marker-update");
    let _ = std::fs::remove_file(&tmp);
    // `gh` first (works for a private repo), then the public download URL.
    let got = std::process::Command::new("gh")
        .env("GH_PROMPT_DISABLED", "1")
        .args(["release", "download", tag, "--repo", "ZerubbabelT/marker"])
        .args(["--pattern", asset, "--output"])
        .arg(&tmp)
        .status()
        .is_ok_and(|s| s.success())
        || std::process::Command::new("curl")
            .args(["--fail", "--silent", "--location", "--max-time", "300"])
            .arg(format!(
                "https://github.com/ZerubbabelT/marker/releases/download/{tag}/{asset}"
            ))
            .arg("--output")
            .arg(&tmp)
            .status()
            .is_ok_and(|s| s.success());
    let result = if got {
        replace(&tmp, &exe)
    } else {
        Err("Couldn't download the update".into())
    };
    let _ = std::fs::remove_file(&tmp);
    result.map(|()| exe)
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

pub(crate) fn is_newer(current: &str, latest: &str) -> bool {
    semver::Version::parse(current)
        .ok()
        .zip(semver::Version::parse(latest.trim_start_matches('v')).ok())
        .is_some_and(|(current, latest)| latest > current)
}

pub fn show(version: &str, url: &str, window: &mut Window, cx: &mut App) {
    let (version, url) = (version.to_string(), url.to_string());
    window.open_dialog(cx, move |dialog, _, _| {
        let release_url = url.clone();
        dialog
            .title("")
            .w(px(400.))
            .child(
                v_flex()
                    .p_4()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_base()
                            .child(format!("Current version: {}", env!("CARGO_PKG_VERSION"))),
                    )
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(format!("Update available: {version}")),
                    ),
            )
            .footer(
                Button::new("update-now")
                    .primary()
                    .w_full()
                    .label("Update now")
                    .on_click(move |_, _, cx| cx.open_url(&release_url)),
            )
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn authenticated_release_lookup_precedes_public_fallback() {
        let response = super::release_response(
            || Some(b"private release".to_vec()),
            || panic!("public fallback should not run after authenticated success"),
        );
        assert_eq!(response.as_deref(), Some(b"private release".as_slice()));
    }

    #[test]
    fn public_release_lookup_is_used_when_authenticated_lookup_fails() {
        let response = super::release_response(|| None, || Some(b"public release".to_vec()));
        assert_eq!(response.as_deref(), Some(b"public release".as_slice()));
    }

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
    fn only_newer_stable_versions_trigger_the_dialog() {
        assert!(super::is_newer("0.1.0", "v0.1.1"));
        assert!(!super::is_newer("0.1.1", "v0.1.1"));
        assert!(!super::is_newer("0.2.0", "not-a-version"));
    }
}
