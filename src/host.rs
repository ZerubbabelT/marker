//! Public share links, hosted: marker uploads a file's rendered share page to a Cloudflare Worker you run
//! (`worker/`), so the link works while this machine is off. `<data>/share-host.txt` holds the Worker's
//! URL on the first line and its upload secret on the second. Pages go up again once edits pause for `QUIET`.
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

// ponytail: KV's free plan allows 1,000 writes a day; a long quiet time keeps busy editing well under it.
const QUIET: Duration = Duration::from_secs(60);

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
        self.send("PUT", token, Some(html))
    }

    pub fn delete(&self, token: &str) -> Result<(), String> {
        self.send("DELETE", token, None)
    }

    // ponytail: shells out to curl like the updater does; move to an HTTP crate if curl ever isn't there.
    fn send(&self, method: &str, token: &str, body: Option<&str>) -> Result<(), String> {
        let url = format!("{}/s/{token}", self.base);
        // Config on stdin keeps the secret out of the process list; the body goes through a temp file.
        let tmp = body
            .map(|b| {
                let p = std::env::temp_dir().join(format!("marker-share-{token}.html"));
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
            .args([
                "-sS",
                "--max-time",
                "60",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "-K",
                "-",
            ])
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
        match String::from_utf8_lossy(&out.stdout).trim() {
            "204" | "200" => Ok(()),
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

/// Upload `file_id` again once its edits pause for `QUIET`.
pub fn queue(app: &crate::server::App, file_id: &str) {
    static TX: OnceLock<mpsc::Sender<(crate::server::App, String)>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || uploader(rx));
        tx
    });
    let _ = tx.send((app.clone(), file_id.to_string()));
}

fn uploader(rx: mpsc::Receiver<(crate::server::App, String)>) {
    let mut due: HashMap<String, (Instant, crate::server::App)> = HashMap::new();
    loop {
        let wait = due
            .values()
            .map(|(at, _)| at.saturating_duration_since(Instant::now()))
            .min();
        let msg = match wait {
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            },
            Some(w) => match rx.recv_timeout(w) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
        };
        if let Some((app, file)) = msg {
            due.insert(file, (Instant::now() + QUIET, app));
        }
        let now = Instant::now();
        let ready: Vec<String> = due
            .iter()
            .filter(|(_, (at, _))| *at <= now)
            .map(|(f, _)| f.clone())
            .collect();
        for file in ready {
            let (_, app) = due.remove(&file).unwrap();
            // ponytail: a failed re-upload waits for the next edit or the next launch (`refresh_hosted`).
            if let Err(e) = crate::server::upload_share(&app, &file) {
                eprintln!("marker: public link for {file} not updated: {e}");
            }
        }
    }
}
