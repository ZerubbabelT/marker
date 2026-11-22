//! Public share links: expose the read-only share listener beyond the local network through a tunnel
//! started from this machine. Stable addresses come first, so a client can come back to the same link:
//! your own URL in `<data>/public-url.txt` (e.g. a named Cloudflare tunnel), then Tailscale Funnel
//! (`https://<machine>.<tailnet>.ts.net`). A Cloudflare quick tunnel is the fallback; its address changes
//! every time it starts. The tunnel lives as long as the app, so links work only while marker is open.
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Public {
    /// `https://host` with no trailing slash; share links are `{base}/s/{token}`.
    pub base: String,
    /// Same address every time (configured or Tailscale), as opposed to a quick tunnel's random one.
    pub stable: bool,
}

static OPEN: Mutex<Option<(Public, Option<Child>)>> = Mutex::new(None);

/// The public base for the share listener on `port`, starting a tunnel if none is up. Blocks up to ~45 s
/// the first time; call it off the UI thread.
pub fn open(port: u16) -> Result<Public, String> {
    let mut open = OPEN.lock().unwrap();
    if let Some((p, child)) = open.as_mut()
        && child
            .as_mut()
            .is_none_or(|c| matches!(c.try_wait(), Ok(None)))
    {
        return Ok(p.clone());
    }
    if let Some(base) = configured() {
        let p = Public { base, stable: true };
        *open = Some((p.clone(), None));
        return Ok(p);
    }
    let local = format!("http://127.0.0.1:{port}");
    let mut notes = vec![];
    // Foreground `funnel`, not `--bg`: it stops with the app instead of staying in tailscaled's config.
    match run(
        "tailscale",
        &["funnel", &port.to_string()],
        ".ts.net",
        Duration::from_secs(20),
    ) {
        Ok((base, child)) => return Ok(keep(&mut open, base, true, child)),
        Err(e) => notes.push(format!("Tailscale: {e}")),
    }
    let args = ["tunnel", "--no-autoupdate", "--url", local.as_str()];
    match run(
        "cloudflared",
        &args,
        ".trycloudflare.com",
        Duration::from_secs(25),
    ) {
        Ok((base, child)) => return Ok(keep(&mut open, base, false, child)),
        Err(e) => notes.push(format!("cloudflared: {e}")),
    }
    Err(format!(
        "To share outside your network, install Tailscale (stable link) or cloudflared (temporary link). {}",
        notes.join(" ")
    ))
}

fn keep(
    open: &mut Option<(Public, Option<Child>)>,
    base: String,
    stable: bool,
    child: Child,
) -> Public {
    let p = Public { base, stable };
    *open = Some((p.clone(), Some(child)));
    p
}

/// A fixed public address you run yourself (a named tunnel, a reverse proxy), pointed at the share port.
fn configured() -> Option<String> {
    let s = std::fs::read_to_string(crate::server::data_dir().join("public-url.txt")).ok()?;
    let s = s.trim().trim_end_matches('/');
    (s.starts_with("https://") || s.starts_with("http://")).then(|| s.to_string())
}

/// Start `program`, wait for an `https://…{suffix}` address in its output, and hand back the still-running
/// process. Fails if it isn't installed, exits, or prints no address in time (the reason is its last line).
fn run(
    program: &str,
    args: &[&str],
    suffix: &str,
    wait: Duration,
) -> Result<(String, Child), String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // Take the tunnel down with marker, even if it crashes. The signal fires when the spawning *thread*
        // exits; `open` runs on GPUI's background pool, whose threads live as long as the app.
        // ponytail: Linux only; elsewhere a crash can leave the tunnel running until it's stopped by hand.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "not installed.".to_string(),
        _ => format!("{e}."),
    })?;
    let (tx, rx) = mpsc::channel::<String>();
    for out in [
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        // Keep draining after the address shows up, or a full pipe would stall the tunnel.
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
    }
    drop(tx);
    let deadline = std::time::Instant::now() + wait;
    let mut last = String::new();
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left) {
            Ok(line) => {
                if let Some(url) = find_url(&line, suffix) {
                    return Ok((url, child));
                }
                if !line.trim().is_empty() {
                    last = line.trim().to_string();
                }
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let why = match e {
                    mpsc::RecvTimeoutError::Timeout => "gave no address in time",
                    mpsc::RecvTimeoutError::Disconnected => "stopped",
                };
                return Err(if last.is_empty() {
                    format!("{why}.")
                } else {
                    format!("{why}: {last}")
                });
            }
        }
    }
}

/// The first `https://` address on `line` whose host ends with `suffix`, without a trailing slash.
fn find_url(line: &str, suffix: &str) -> Option<String> {
    line.split(|c: char| c.is_whitespace() || c == '|')
        .filter_map(|w| w.strip_prefix("https://"))
        .map(|rest| rest.split('/').next().unwrap_or(""))
        .find(|host| host.ends_with(suffix) && host.len() > suffix.len())
        .map(|host| format!("https://{host}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_tunnel_addresses_in_tool_output() {
        let cf = "2026-11-22T10:00:00Z INF |  https://calm-river-1234.trycloudflare.com                 |";
        assert_eq!(
            find_url(cf, ".trycloudflare.com").as_deref(),
            Some("https://calm-river-1234.trycloudflare.com")
        );
        assert_eq!(
            find_url("https://studio.tail1a2b.ts.net/", ".ts.net").as_deref(),
            Some("https://studio.tail1a2b.ts.net")
        );
        // Tailscale's "enable Funnel" link is not the address.
        let hint = "Funnel is not enabled on your tailnet. To enable, visit: https://login.tailscale.com/f/funnel?node=x";
        assert_eq!(find_url(hint, ".ts.net"), None);
        assert_eq!(find_url("https://.ts.net/", ".ts.net"), None);
    }

    #[test]
    fn keeps_the_tunnel_running_once_it_prints_an_address() {
        let script = "echo starting >&2; echo '| https://a-b.trycloudflare.com |' >&2; sleep 30";
        let (url, mut child) = run(
            "sh",
            &["-c", script],
            ".trycloudflare.com",
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(url, "https://a-b.trycloudflare.com");
        assert!(matches!(child.try_wait(), Ok(None)), "still running");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn reports_why_a_tunnel_failed() {
        let e = run(
            "sh",
            &["-c", "echo 'not logged in' >&2; exit 1"],
            ".ts.net",
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(e, "stopped: not logged in");
        let e = run(
            "definitely-not-installed-xyz",
            &[],
            ".ts.net",
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(e, "not installed.");
        let e = run(
            "sh",
            &["-c", "sleep 5"],
            ".ts.net",
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert_eq!(e, "gave no address in time.");
    }
}
