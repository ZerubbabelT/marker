//! Public share links, hosted: marker uploads a file's rendered share page to a Cloudflare Worker you run
//! (`worker/`), so the link works while this machine is off. `<data>/share-host.txt` holds the Worker's
//! URL on the first line and its upload secret on the second. The page changes only when you share again.
//! Viewers' comments wait on the Worker until marker collects them (`server::collect_comments`).
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

pub struct Host {
    /// `https://host` with no trailing slash; links are `{base}/s/{token}`.
    pub base: String,
    secret: String,
}

pub fn config_path() -> std::path::PathBuf {
    crate::server::data_dir().join("share-host.txt")
}

pub fn host() -> Result<Host, String> {
    let setup = || {
        format!(
            "Public links need your share Worker: put its URL and upload secret on two lines in {}",
            config_path().display()
        )
    };
    let text = std::fs::read_to_string(config_path()).map_err(|_| setup())?;
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let (Some(base), Some(secret)) = (lines.next(), lines.next()) else {
        return Err(setup());
    };
    // The secret rides in the request, so never send it in the clear (localhost is for `wrangler dev`).
    let local = base.starts_with("http://127.0.0.1:") || base.starts_with("http://localhost:");
    if !(base.starts_with("https://") || local) {
        return Err(setup());
    }
    Ok(Host {
        base: base.trim_end_matches('/').to_string(),
        secret: secret.to_string(),
    })
}

impl Host {
    pub fn put(&self, token: &str, html: &str) -> Result<(), String> {
        self.send("PUT", token, Some(html)).map(drop)
    }

    pub fn delete(&self, token: &str) -> Result<(), String> {
        self.send("DELETE", token, None).map(drop)
    }

    /// The comments viewers left that marker hasn't deleted yet, oldest first.
    pub fn comments(&self, token: &str) -> Result<Vec<Value>, String> {
        let body = self.send("GET", &format!("{token}/comments"), None)?;
        serde_json::from_str(&body).map_err(|_| "The share Worker sent unreadable comments".into())
    }

    pub fn delete_comments(&self, token: &str, ids: &[String]) -> Result<(), String> {
        let ids = serde_json::json!(ids).to_string();
        self.send("DELETE", &format!("{token}/comments"), Some(&ids))
            .map(drop)
    }

    // ponytail: shells out to curl like the updater does; move to an HTTP crate if curl ever isn't there.
    fn send(&self, method: &str, path: &str, body: Option<&str>) -> Result<String, String> {
        let url = format!("{}/s/{path}", self.base);
        // Config on stdin keeps the secret out of the process list; the body goes through a temp file.
        let tmp = body
            .map(|b| {
                let p = std::env::temp_dir().join(format!("marker-share-{}", uuid::Uuid::new_v4()));
                std::fs::write(&p, b).map(|_| p)
            })
            .transpose()
            .map_err(|e| format!("Could not prepare the upload: {e}"))?;
        let mut config = format!(
            "request = \"{method}\"\nurl = \"{url}\"\nheader = \"Authorization: Bearer {}\"\nheader = \"Content-Type: text/html; charset=utf-8\"\n",
            self.secret.replace(['"', '\\'], "")
        );
        if let Some(p) = &tmp {
            config.push_str(&format!("data-binary = \"@{}\"\n", p.display()));
        }
        let out = Command::new("curl")
            .args(["-sS", "--max-time", "60", "-w", "\n%{http_code}", "-K", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                c.stdin.take().unwrap().write_all(config.as_bytes())?;
                c.wait_with_output()
            });
        if let Some(p) = tmp {
            let _ = std::fs::remove_file(p);
        }
        let out = out.map_err(|e| format!("Could not run curl: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let (body, code) = stdout.rsplit_once('\n').unwrap_or_default();
        match code {
            "204" | "200" => Ok(body.to_string()),
            "401" => Err("The share Worker refused the upload secret in share-host.txt".into()),
            // curl's own reason, without its `curl: (7) ` prefix.
            "000" => Err(format!(
                "Could not reach the share Worker: {}",
                String::from_utf8_lossy(&out.stderr)
                    .trim()
                    .rsplit(") ")
                    .next()
                    .unwrap_or_default()
            )),
            code => Err(format!("The share Worker answered {code}")),
        }
    }
}
