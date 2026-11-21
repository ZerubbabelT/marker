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
    fn only_newer_stable_versions_trigger_the_dialog() {
        assert!(super::is_newer("0.1.0", "v0.1.1"));
        assert!(!super::is_newer("0.1.1", "v0.1.1"));
        assert!(!super::is_newer("0.2.0", "not-a-version"));
    }
}
