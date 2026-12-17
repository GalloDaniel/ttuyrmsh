//! Images in messages: download to a private temporary folder, so a
//! desktop image viewer can open them.
//!
//! Teams keeps pasted images on its media service (`*.asyncgw.teams.microsoft.com`,
//! formerly `*.asm.skype.com`), which wants `Authorization: skype_token …`.
//! Other images (GIFs from Giphy, …) are public: they are fetched without
//! credentials, and the token never leaves for a host that isn't Teams'.

use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use reqwest::Client;
use sha2::{Digest, Sha256};

use crate::session::Session;

/// Biggest image we download.
const MAX_BYTES: usize = 50 * 1024 * 1024;

/// `$XDG_RUNTIME_DIR/ttuyrmsh/images` (a per-user tmpfs, emptied at logout),
/// else the system temp dir. Created with mode 0700.
pub fn image_dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| std::env::temp_dir().join(format!("ttuyrmsh-{}", user_tag())));
    let dir = base.join("ttuyrmsh").join("images");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

fn user_tag() -> String {
    std::env::var("USER").unwrap_or_else(|_| "user".into())
}

/// Whether `url` is on Teams' media service, the only place the skype
/// token may be sent.
pub fn is_teams_media(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    if u.scheme() != "https" {
        return false;
    }
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    host.ends_with(".asyncgw.teams.microsoft.com") || host.ends_with(".asm.skype.com")
}

/// The reduced view of a Teams image (about 360×270, 12 KB): what a
/// conversation shows; the original opens on demand.
pub fn thumbnail_url(url: &str) -> Option<String> {
    let (obj, _) = url.rsplit_once("/views/")?;
    Some(format!("{obj}/views/imgpsh_thumbnail_sx"))
}

/// The original of a Teams image, as it was sent. Messages link `imgo`, a
/// JPEG cut to 800×600; this one is full size, and a GIF still moves.
pub fn original_url(url: &str) -> Option<String> {
    if !is_teams_media(url) {
        return None;
    }
    let (obj, _) = url.rsplit_once("/views/")?;
    Some(format!("{obj}/views/imgpsh_fullsize_anim"))
}

/// Downloads an image to look at: the original, else what the message links.
pub async fn fetch_original(http: &Client, session: &Session, url: &str) -> Result<PathBuf> {
    if let Some(original) = original_url(url) {
        if let Ok(path) = fetch_image(http, session, &original).await {
            return Ok(path);
        }
    }
    fetch_image(http, session, url).await
}

fn extension(content_type: Option<&str>, url: &str) -> &'static str {
    let ct = content_type.unwrap_or("").to_ascii_lowercase();
    let by_type = [
        ("image/jpeg", "jpg"),
        ("image/png", "png"),
        ("image/gif", "gif"),
        ("image/webp", "webp"),
        ("image/bmp", "bmp"),
        ("image/svg+xml", "svg"),
        ("image/heic", "heic"),
    ];
    if let Some((_, ext)) = by_type.iter().find(|(t, _)| ct.starts_with(t)) {
        return ext;
    }
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    by_type
        .iter()
        .map(|(_, ext)| *ext)
        .find(|ext| path.ends_with(&format!(".{ext}")))
        .unwrap_or("jpg")
}

/// Downloads the image at `url` (once: later calls reuse the file) and
/// returns its path.
pub async fn fetch_image(http: &Client, session: &Session, url: &str) -> Result<PathBuf> {
    let dir = image_dir()?;
    let name = hex(&Sha256::digest(url.as_bytes())[..12]);
    if let Some(existing) = std::fs::read_dir(&dir)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_stem().is_some_and(|s| s == name.as_str()))
    {
        return Ok(existing);
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("not a web image: {url}");
    }
    let mut req = http.get(url);
    if is_teams_media(url) {
        req = req
            .header("Authorization", format!("skype_token {}", session.skype_token))
            .header("Origin", "https://teams.microsoft.com")
            .header("Referer", "https://teams.microsoft.com/");
    }
    let resp = req.send().await.context("downloading the image")?;
    let status = resp.status();
    if !status.is_success() {
        bail!("image download failed: HTTP {status}");
    }
    if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
        bail!("image too big (over {} MB)", MAX_BYTES / 1024 / 1024);
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = resp.bytes().await?;
    if bytes.len() > MAX_BYTES {
        bail!("image too big (over {} MB)", MAX_BYTES / 1024 / 1024);
    }
    let path = dir.join(format!("{name}.{}", extension(content_type.as_deref(), url)));
    crate::session::write_private(&path, &bytes)?;
    Ok(path)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_only_goes_to_teams_media() {
        assert!(is_teams_media("https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/imgo"));
        assert!(is_teams_media("https://us-api.asm.skype.com/v1/objects/0-x/views/imgo"));
        assert!(!is_teams_media("https://media2.giphy.com/media/x/giphy.gif"));
        assert!(!is_teams_media("https://asyncgw.teams.microsoft.com.evil.io/x"));
        assert!(!is_teams_media("http://br-prod.asyncgw.teams.microsoft.com/x"));
    }

    #[test]
    fn original_is_for_teams_media_only() {
        assert_eq!(
            original_url("https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/imgo").as_deref(),
            Some("https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/imgpsh_fullsize_anim")
        );
        assert_eq!(original_url("https://media2.giphy.com/views/giphy.gif"), None);
    }

    #[test]
    fn extensions() {
        assert_eq!(extension(Some("image/png"), "x"), "png");
        assert_eq!(extension(Some("image/jpeg; charset=binary"), "x"), "jpg");
        assert_eq!(extension(None, "https://g.io/a/giphy.gif?x=1"), "gif");
        assert_eq!(extension(Some("application/octet-stream"), "https://x/imgo"), "jpg");
    }
}
