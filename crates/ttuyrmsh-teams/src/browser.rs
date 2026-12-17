//! Browser login helper.
//!
//! AAD now serves the `nativeclient` redirect page with a script that bounces
//! to `/common/wrongplace` after 3 s, so asking the user to copy the URL is
//! unreliable. Instead we start Chrome/Chromium with its own profile and the
//! DevTools HTTP endpoint on, and poll `/json/list` until a tab sits on the
//! redirect URL. The dedicated profile also keeps the Microsoft SSO cookies,
//! so the next login is usually a single click.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;

use crate::auth::REDIRECT_URI;
use crate::session::cache_dir;

const CANDIDATES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "microsoft-edge",
    "brave-browser",
];

/// Where Windows keeps them, under Program Files or the user's own apps:
/// they are not on PATH. Edge is always there.
const WINDOWS: &[&str] = &[
    r"Google\Chrome\Application\chrome.exe",
    r"Microsoft\Edge\Application\msedge.exe",
    r"BraveSoftware\Brave-Browser\Application\brave.exe",
    r"Chromium\Application\chrome.exe",
];

/// `$TTUYRMSH_BROWSER`, or the first Chromium-family browser on PATH (on
/// Windows, where they install).
pub fn find_browser() -> Option<PathBuf> {
    if let Some(b) = std::env::var_os("TTUYRMSH_BROWSER") {
        return Some(PathBuf::from(b));
    }
    if cfg!(windows) {
        let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
        return WINDOWS.iter().find_map(|app| roots.iter().map(|r| r.join(app)).find(|p| p.is_file()));
    }
    let path = std::env::var_os("PATH")?;
    CANDIDATES.iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
    })
}

fn profile_dir() -> Result<PathBuf> {
    let p = cache_dir()?.join("browser-profile");
    std::fs::create_dir_all(&p)?;
    Ok(p)
}

/// Origins that get camera and microphone access in the ttuyrmsh profile.
const MEDIA_ORIGINS: &[&str] = &[
    "https://teams.microsoft.com:443,*",
    "https://teams.cloud.microsoft:443,*",
];

/// True while a browser runs on the profile (Chrome keeps a SingletonLock
/// symlink in it). Its Preferences must not be edited then: it rewrites them.
/// Chrome's SingletonLock is a symlink to "<host>-<pid>". A lock left by a
/// browser that died (or was killed) doesn't count.
fn profile_in_use(profile: &Path) -> bool {
    if cfg!(windows) {
        // there, a file that goes away with the browser
        return profile.join("lockfile").exists();
    }
    let Ok(target) = std::fs::read_link(profile.join("SingletonLock")) else {
        return false;
    };
    let target = target.to_string_lossy();
    match target.rsplit_once('-').and_then(|(_, pid)| pid.parse::<u32>().ok()) {
        Some(pid) => Path::new(&format!("/proc/{pid}")).exists(),
        None => true,
    }
}

/// App windows have no address bar, so a camera/mic permission once blocked
/// can't be re-allowed from the UI. Pre-grant them for Teams instead.
/// No-op while the profile is in use or before its first run.
fn grant_media_permissions(profile: &Path) -> Result<()> {
    if profile_in_use(profile) {
        return Ok(());
    }
    let path = profile.join("Default").join("Preferences");
    let Ok(data) = std::fs::read(&path) else {
        return Ok(());
    };
    let mut prefs: serde_json::Value = serde_json::from_slice(&data)?;
    // Chrome timestamps: microseconds since 1601-01-01
    let now = (chrono::Utc::now().timestamp_micros() + 11_644_473_600_000_000).to_string();
    let mut changed = false;
    for kind in ["media_stream_camera", "media_stream_mic"] {
        let exceptions = &mut prefs["profile"]["content_settings"]["exceptions"][kind];
        if !exceptions.is_object() {
            *exceptions = serde_json::json!({});
        }
        for origin in MEDIA_ORIGINS {
            if exceptions[*origin]["setting"] != 1 {
                exceptions[*origin] = serde_json::json!({ "last_modified": now, "setting": 1 });
                changed = true;
            }
        }
    }
    if changed {
        std::fs::write(&path, serde_json::to_vec(&prefs)?)?;
    }
    Ok(())
}

/// Opens `url` as an app window in the ttuyrmsh browser profile, which already
/// holds the Microsoft sign-in from `ttuyrmsh login`, so Teams web (chats,
/// meetings) gets in without fighting the user's everyday browser setup.
/// The window outlives ttuyrmsh. Returns false when no Chromium is available.
pub fn open_app(url: &str) -> Result<bool> {
    let Some(exe) = find_browser() else {
        return Ok(false);
    };
    let profile = profile_dir()?;
    let _ = grant_media_permissions(&profile);
    let mut cmd = Command::new(&exe);
    cmd.arg(format!("--user-data-dir={}", profile.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg(format!("--app={url}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        // own process group: closing the terminal must not take the call down
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .with_context(|| format!("starting {}", exe.display()))?;
    Ok(true)
}

#[derive(Deserialize)]
struct Target {
    #[serde(default)]
    url: String,
}

struct Browser(Child);

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn read_port(profile: &Path) -> Option<u16> {
    let s = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok()?;
    s.lines().next()?.trim().parse().ok()
}

/// Opens `authorize_url` in a dedicated browser window and returns the
/// redirect URL (containing `code=` or `error=`) once the login lands on it.
pub async fn capture_redirect(authorize_url: &str, timeout: Duration) -> Result<String> {
    let exe = find_browser()
        .ok_or_else(|| anyhow!("no Chrome/Chromium found; set TTUYRMSH_BROWSER or use --manual"))?;
    let profile = profile_dir()?;
    let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));

    let child = Command::new(&exe)
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--remote-debugging-address=127.0.0.1")
        .arg("--remote-debugging-port=0")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg(format!("--app={authorize_url}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting {}", exe.display()))?;
    let mut browser = Browser(child);

    let http = reqwest::Client::new();
    let deadline = Instant::now() + timeout;
    let mut port = None;
    let mut seen = Instant::now(); // when DevTools last answered
    loop {
        if Instant::now() > deadline {
            bail!("timed out waiting for the login to finish");
        }
        // on Windows the process started may hand over to another and end:
        // the browser is closed only when its DevTools stay silent too
        if let Some(status) = browser.0.try_wait()?.filter(|s| !cfg!(windows) || !s.success() || seen.elapsed() > Duration::from_secs(10)) {
            bail!(
                "browser closed before the login finished ({status}). If a ttuyrmsh \
                 browser window (Teams web / a meeting) is open, close it and retry"
            );
        }
        if port.is_none() {
            port = read_port(&profile);
        }
        if let Some(p) = port {
            let list = http
                .get(format!("http://127.0.0.1:{p}/json/list"))
                .send()
                .await;
            if let Ok(resp) = list {
                seen = Instant::now();
                if let Ok(targets) = resp.json::<Vec<Target>>().await {
                    if let Some(t) = targets.iter().find(|t| {
                        t.url.starts_with(REDIRECT_URI)
                            && (t.url.contains("code=") || t.url.contains("error="))
                    }) {
                        return Ok(t.url.clone());
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_blocked_media_permissions() {
        let dir = std::env::temp_dir().join(format!("ttuyrmsh-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Default")).unwrap();
        let prefs = dir.join("Default").join("Preferences");
        std::fs::write(
            &prefs,
            r#"{"other":1,"profile":{"content_settings":{"exceptions":{"media_stream_mic":{"https://teams.microsoft.com:443,*":{"last_modified":"1","setting":2}}}}}}"#,
        )
        .unwrap();

        grant_media_permissions(&dir).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&prefs).unwrap()).unwrap();
        let ex = &v["profile"]["content_settings"]["exceptions"];
        for kind in ["media_stream_camera", "media_stream_mic"] {
            for origin in MEDIA_ORIGINS {
                assert_eq!(ex[kind][*origin]["setting"], 1, "{kind} {origin}");
            }
        }
        assert_eq!(v["other"], 1);

        // a running browser owns the file: leave it alone
        std::fs::write(&prefs, "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("host-1", dir.join("SingletonLock")).unwrap();
        #[cfg(windows)]
        std::fs::write(dir.join("lockfile"), "").unwrap();
        grant_media_permissions(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&prefs).unwrap(), "{}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
