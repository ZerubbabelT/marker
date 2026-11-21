use gpui_kit::{
    App, ParentElement, Styled, Window,
    component::{
        WindowExt,
        button::{Button, ButtonVariants},
        h_flex, v_flex,
    },
    div, px,
};
use serde_json::Value;

const RELEASE: &str = "https://api.github.com/repos/ZerubbabelT/marker/releases/latest";

pub fn available() -> Option<(String, String)> {
    let out = std::process::Command::new("curl")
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
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let release: Value = serde_json::from_slice(&out.stdout).ok()?;
    Some((
        release["tag_name"].as_str()?.to_string(),
        release["html_url"].as_str()?.to_string(),
    ))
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
            .title("Update available")
            .w(px(400.))
            .child(v_flex().p_4().gap_3().child(div().text_sm().child(format!(
                "Marker {version} is available. You are running {}.",
                env!("CARGO_PKG_VERSION")
            ))))
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("later")
                            .ghost()
                            .label("Later")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("release-notes")
                            .primary()
                            .label("Release notes")
                            .on_click(move |_, _, cx| cx.open_url(&release_url)),
                    ),
            )
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_newer_stable_versions_trigger_the_dialog() {
        assert!(super::is_newer("0.1.0", "v0.2.0"));
        assert!(!super::is_newer("0.2.0", "v0.2.0"));
        assert!(!super::is_newer("0.2.0", "not-a-version"));
    }
}
