//! People's photos and group chats' pictures, small, kept on this computer.
//!
//! A person's comes from Graph at the size asked for (64×64 is ~2 KB); a
//! group's from Teams' media service, at the address its chat carries. Both
//! stay in the cache folder; "has none" is kept too, as an empty file.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::{Client, StatusCode};
use sha2::{Digest, Sha256};

use crate::session::Session;

/// A person's photo is asked for again after this long.
const FRESH: Duration = Duration::from_secs(7 * 24 * 3600);
const PATIENCE: Duration = Duration::from_secs(10);
/// Any member can set a group's picture: Teams makes them ~3 KB.
const MAX_BYTES: usize = 1024 * 1024;
/// Requests at a time, of both kinds.
static AT_ONCE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);

/// What the disk has of a photo.
#[derive(Debug, PartialEq)]
pub enum Kept {
    /// never asked for
    Unknown,
    /// the picture (`None`: there is none), and whether it is time to ask again
    Known(Option<Vec<u8>>, bool),
}

/// A person, as Graph takes them: a work account's object id or an address.
pub fn is_person(who: &str) -> bool {
    !who.is_empty()
        && who.len() <= 254
        && !who.starts_with('.')
        && who.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+@'".contains(&b))
}

fn person_file(who: &str, big: bool) -> Result<PathBuf> {
    file_of(&format!("{}:{}", if big { "big" } else { "small" }, who.to_ascii_lowercase()))
}

/// Named by a hash: no address in the folder's listing.
fn file_of(key: &str) -> Result<PathBuf> {
    let name: String = Sha256::digest(key.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect();
    Ok(crate::session::cache_dir()?.join("photos").join(name))
}

fn kept(file: &Path, fresh: Option<Duration>) -> Kept {
    let Ok(bytes) = std::fs::read(file) else { return Kept::Unknown };
    let age = std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
    Kept::Known((!bytes.is_empty()).then_some(bytes), fresh.is_some_and(|f| age > f))
}

pub fn person_kept(who: &str, big: bool) -> Kept {
    person_file(who, big).map_or(Kept::Unknown, |f| kept(&f, Some(FRESH)))
}

/// Asks Graph for a person's photo and keeps it; `None` when they have none
/// (or are not of this organization).
pub async fn person(http: &Client, token: &str, who: &str, big: bool) -> Result<Option<Vec<u8>>> {
    if !is_person(who) {
        bail!("photo: not a person");
    }
    let file = person_file(who, big)?;
    let size = if big { "240x240" } else { "64x64" };
    let mut url = url::Url::parse("https://graph.microsoft.com/v1.0/users")?;
    url.path_segments_mut().map_err(|_| anyhow::anyhow!("photo: a bad address"))?.extend([who, "photos", size, "$value"]);
    let _turn = AT_ONCE.acquire().await?;
    let resp = http.get(url).bearer_auth(token).timeout(PATIENCE).send().await.context("photo")?;
    keep(&file, resp).await
}

/// Where a group's picture is, from its chat's `picture` ("URL@https://…").
/// Old ones name a regional server that no longer answers
/// (`br-distr.asm.skype.com:444`): the general one still has them.
pub fn group_url(picture: &str) -> Option<String> {
    let raw = picture.strip_prefix("URL@")?;
    if !crate::media::is_teams_media(raw) {
        return None;
    }
    let mut url = url::Url::parse(raw).ok()?;
    if url.host_str()?.ends_with("-distr.asm.skype.com") {
        url.set_host(Some("api.asm.skype.com")).ok()?;
        url.set_port(None).ok()?;
    }
    Some(url.to_string())
}

/// A new picture has a new address: one kept never gets old.
pub fn group_kept(url: &str) -> Kept {
    file_of(url).map_or(Kept::Unknown, |f| kept(&f, None))
}

pub async fn group(http: &Client, session: &Session, url: &str) -> Result<Option<Vec<u8>>> {
    // the token goes only to Teams' own media service
    if !crate::media::is_teams_media(url) {
        bail!("group picture: not on Teams' media service");
    }
    let file = file_of(url)?;
    let _turn = AT_ONCE.acquire().await?;
    let resp = http
        .get(url)
        .header("Authorization", format!("skype_token {}", session.skype_token))
        .header("Origin", "https://teams.microsoft.com")
        .header("Referer", "https://teams.microsoft.com/")
        .timeout(PATIENCE)
        .send()
        .await
        .context("group picture")?;
    keep(&file, resp).await
}

async fn keep(file: &Path, mut resp: reqwest::Response) -> Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    match resp.status() {
        StatusCode::NOT_FOUND => {}
        s if s.is_success() => {
            while let Some(part) = resp.chunk().await? {
                bytes.extend_from_slice(&part);
                if bytes.len() > MAX_BYTES {
                    bail!("photo: too big");
                }
            }
            if crate::upload::image_kind(&bytes).is_none() {
                bail!("photo: not an image");
            }
        }
        s => bail!("photo: HTTP {s}"),
    }
    // whole or not at all: another window may be reading it
    let part = file.with_extension(format!("part{}", crate::chatsvc::new_client_message_id()));
    crate::session::write_private(&part, &bytes)?;
    std::fs::rename(&part, file)?;
    Ok((!bytes.is_empty()).then_some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_groups_picture_is_only_teams_own() {
        assert_eq!(
            group_url("URL@https://br-distr.asm.skype.com:444/v1/objects/0-a/views/avatar_fullsize").as_deref(),
            Some("https://api.asm.skype.com/v1/objects/0-a/views/avatar_fullsize")
        );
        assert_eq!(group_url("URL@https://evil.example/v1/objects/0-a/views/avatar_fullsize"), None);
        assert_eq!(group_url("https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-a"), None);
        assert_eq!(group_url(""), None);
    }

    #[test]
    fn a_person_is_an_id_or_an_address() {
        assert!(is_person("0f0e0d0c-0000-4000-8000-000000000001"));
        assert!(is_person("ana.souza+x@example.com"));
        for bad in ["", "..", "ana/photo", "ana?x", "ana%2f", "á@example.com"] {
            assert!(!is_person(bad), "{bad}");
        }
    }

    #[test]
    fn what_is_kept_says_when_to_ask_again() {
        let file = std::env::temp_dir().join(format!("ttuyrmsh-photo-{}", std::process::id()));
        assert_eq!(kept(&file, Some(FRESH)), Kept::Unknown);
        std::fs::write(&file, b"").unwrap();
        assert_eq!(kept(&file, Some(FRESH)), Kept::Known(None, false));
        std::fs::write(&file, b"x").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::SystemTime::now() - 2 * FRESH).unwrap();
        assert_eq!(kept(&file, Some(FRESH)), Kept::Known(Some(b"x".to_vec()), true));
        // a group's doesn't get old
        assert_eq!(kept(&file, None), Kept::Known(Some(b"x".to_vec()), false));
        std::fs::remove_file(&file).unwrap();
    }
}
