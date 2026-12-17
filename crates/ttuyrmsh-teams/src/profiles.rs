//! Display names for people, from the middle-tier `fetchShortProfile` API,
//! cached on disk (~/.cache/ttuyrmsh/profiles.json) since names rarely change.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{bail, Result};
use serde::Deserialize;

use crate::session::{cache_dir, write_private, Session};

#[derive(Default, Clone)]
pub struct Names {
    map: HashMap<String, String>,
    /// your own nicknames, by MRI or chat id (kept in the cache, not here)
    nicks: HashMap<String, String>,
}

fn path() -> Result<PathBuf> {
    Ok(cache_dir()?.join("profiles.json"))
}

impl Names {
    pub fn load() -> Self {
        let map = path()
            .ok()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default();
        Self { map, nicks: HashMap::new() }
    }

    pub fn save(&self) -> Result<()> {
        write_private(&path()?, &serde_json::to_vec(&self.map)?)
    }

    /// The name to show: your nickname for them, else their name.
    pub fn get(&self, mri: &str) -> Option<&str> {
        self.nicks.get(mri).or_else(|| self.map.get(mri)).map(String::as_str)
    }

    /// Their own name, whatever you call them (what a mention carries).
    pub fn real(&self, mri: &str) -> Option<&str> {
        self.map.get(mri).map(String::as_str)
    }

    /// Your nickname for a person (MRI) or a chat (its id).
    pub fn nick(&self, key: &str) -> Option<&str> {
        self.nicks.get(key).map(String::as_str)
    }

    pub fn nicks(&self) -> &HashMap<String, String> {
        &self.nicks
    }

    pub fn set_nicks(&mut self, nicks: HashMap<String, String>) {
        self.nicks = nicks;
    }

    /// The same names without the nicknames.
    pub fn without_nicks(&self) -> Names {
        Names { map: self.map.clone(), nicks: HashMap::new() }
    }

    /// Every (MRI, name) known.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.map.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn insert(&mut self, mri: String, name: String) {
        if !name.is_empty() {
            self.map.insert(mri, name);
        }
    }

    /// Looks up every MRI not cached yet. Returns how many were added.
    pub async fn resolve(
        &mut self,
        http: &reqwest::Client,
        session: &Session,
        mris: impl IntoIterator<Item = String>,
    ) -> Result<usize> {
        let mut missing: Vec<String> = mris
            .into_iter()
            .filter(|m| !self.map.contains_key(m))
            .collect();
        missing.sort();
        missing.dedup();
        let mut added = 0;
        for chunk in missing.chunks(100) {
            for p in fetch_short_profiles(http, session, chunk).await? {
                if let Some(name) = p.display_name.filter(|n| !n.is_empty()) {
                    self.map.insert(p.mri, name);
                    added += 1;
                }
            }
        }
        if added > 0 {
            self.save()?;
        }
        Ok(added)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ShortProfile {
    #[serde(default)]
    pub mri: String,
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
    pub email: Option<String>,
    #[serde(rename = "jobTitle", default)]
    pub job_title: Option<String>,
    #[serde(default)]
    pub department: Option<String>,
    #[serde(rename = "companyName", default)]
    pub company_name: Option<String>,
    /// "Member", "Guest"…
    #[serde(rename = "userType", default)]
    pub user_type: Option<String>,
}

pub async fn fetch_short_profiles(
    http: &reqwest::Client,
    session: &Session,
    mris: &[String],
) -> Result<Vec<ShortProfile>> {
    let url = format!(
        "{}/beta/users/fetchShortProfile?isMailAddress=false&enableGuest=true&includeIBBarredUsers=true&skypeTeamsInfo=true&includeBots=true",
        session.middle_tier_url()
    );
    let resp = http
        .post(url)
        .bearer_auth(&session.access_token)
        .header("X-Skypetoken", &session.skype_token)
        .header("Accept", "application/json")
        .json(mris)
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        bail!("fetchShortProfile: HTTP {status}: {body}");
    }
    #[derive(Deserialize)]
    struct Resp {
        value: Vec<ShortProfile>,
    }
    Ok(serde_json::from_str::<Resp>(&body)?.value)
}

/// The people with these e-mail addresses (`fetchShortProfile` with
/// `isMailAddress=true`): how an address becomes an MRI. Addresses
/// nobody has are left out.
pub async fn fetch_by_email(http: &reqwest::Client, session: &Session, emails: &[String]) -> Result<Vec<ShortProfile>> {
    let url = format!(
        "{}/beta/users/fetchShortProfile?isMailAddress=true&enableGuest=true&includeIBBarredUsers=true&skypeTeamsInfo=true",
        session.middle_tier_url()
    );
    let resp = http
        .post(url)
        .bearer_auth(&session.access_token)
        .header("X-Skypetoken", &session.skype_token)
        .header("Accept", "application/json")
        .json(emails)
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        bail!("fetchShortProfile by e-mail: HTTP {status}");
    }
    #[derive(Deserialize)]
    struct Resp {
        #[serde(default)]
        value: Vec<ShortProfile>,
    }
    // an address nobody has can come back as an entry without an MRI
    Ok(serde_json::from_str::<Resp>(&body)?.value.into_iter().filter(|p| !p.mri.is_empty()).collect())
}

/// People in the organization whose name (or address) matches `query`,
/// best first: the search Teams' "new chat" box uses.
pub async fn search(http: &reqwest::Client, session: &Session, query: &str) -> Result<Vec<ShortProfile>> {
    let url = format!(
        "{}/beta/users/searchV2?includeDLs=false&includeBots=false&enableGuest=true&source=newChat&skypeTeamsInfo=true",
        session.middle_tier_url()
    );
    let resp = http
        .post(url)
        .bearer_auth(&session.access_token)
        .header("X-Skypetoken", &session.skype_token)
        .json(&query)
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        bail!("people search: HTTP {status}");
    }
    #[derive(Deserialize)]
    struct Resp {
        #[serde(default)]
        value: Vec<ShortProfile>,
    }
    Ok(serde_json::from_str::<Resp>(&body)?
        .value
        .into_iter()
        .filter(|p| p.mri.starts_with("8:orgid:") && p.display_name.as_deref().is_some_and(|n| !n.is_empty()))
        .collect())
}
