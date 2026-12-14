//! Persisted login state (~/.config/ttuyrmsh/session.json, mode 0600).
//! The refresh token in here is as good as your password: keep it private.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

use crate::auth;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub tenant: String,
    pub refresh_token: String,
    pub skype_token: String,
    /// unix seconds
    pub skype_expires_at: i64,
    pub chat_service: String,
    pub region: Option<String>,
    /// Our own MRI, e.g. "8:orgid:<guid>"
    pub me: String,
    #[serde(default)]
    pub display_name: String,
    /// AAD access token for api.spaces.skype.com (middle-tier APIs want it)
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub access_expires_at: i64,
    #[serde(default)]
    pub middle_tier: Option<String>,
    /// Teams' media service, where pasted images go
    #[serde(default)]
    pub ams: Option<String>,
    /// the presence service for your own status (regionGtms.presenceUPS)
    #[serde(default)]
    pub presence_ups: Option<String>,
    /// access tokens for other Teams services, by resource (memory only)
    #[serde(skip)]
    pub other_tokens: std::collections::HashMap<String, (String, i64)>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn config_dir() -> Result<PathBuf> {
    Ok(dirs::config_dir()
        .ok_or_else(|| anyhow!("no config dir"))?
        .join("ttuyrmsh"))
}

pub fn cache_dir() -> Result<PathBuf> {
    Ok(dirs::cache_dir()
        .ok_or_else(|| anyhow!("no cache dir"))?
        .join("ttuyrmsh"))
}

fn session_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("session.json"))
}

/// Writes a file readable only by the current user.
pub fn write_private(path: &PathBuf, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(data)?;
    Ok(())
}

impl Session {
    pub fn load() -> Result<Self> {
        let path = session_path()?;
        let data = fs::read(&path)
            .with_context(|| format!("not logged in (no {}); run `ttuyrmsh login`", path.display()))?;
        Ok(serde_json::from_slice(&data)?)
    }

    pub fn save(&self) -> Result<()> {
        write_private(&session_path()?, &serde_json::to_vec_pretty(self)?)
    }

    pub fn delete() -> Result<()> {
        let path = session_path()?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// Builds a session out of freshly redeemed OAuth tokens.
    pub async fn from_oauth(
        http: &reqwest::Client,
        tenant: &str,
        tokens: auth::OAuthTokens,
    ) -> Result<Self> {
        let refresh_token = tokens
            .refresh_token
            .ok_or_else(|| anyhow!("no refresh token returned (offline_access denied?)"))?;
        let display_name = auth::jwt_claims(&tokens.access_token)
            .ok()
            .and_then(|c| c["name"].as_str().map(str::to_string))
            .unwrap_or_default();
        let st = auth::skype_token(http, &tokens.access_token).await?;
        let claims = auth::jwt_claims(&st.token)?;
        let me = claims["skypeid"]
            .as_str()
            .map(|s| format!("8:{s}"))
            .ok_or_else(|| anyhow!("skypetoken has no skypeid claim"))?;
        Ok(Self {
            tenant: tenant.to_string(),
            refresh_token,
            skype_expires_at: now() + st.expires_in as i64,
            skype_token: st.token,
            chat_service: st.chat_service,
            region: st.region,
            middle_tier: st.middle_tier,
            ams: st.ams,
            presence_ups: st.presence_ups,
            me,
            display_name,
            access_expires_at: now() + tokens.expires_in as i64,
            access_token: tokens.access_token,
            other_tokens: Default::default(),
        })
    }

    /// Azure AD tenant id (from the access token).
    pub fn tenant_id(&self) -> Option<String> {
        auth::jwt_claims(&self.access_token)
            .ok()
            .and_then(|c| c["tid"].as_str().map(str::to_string))
    }

    /// Base URL of the middle-tier API, e.g. https://teams.microsoft.com/api/mt/amer
    /// Region of the middle tier and chat aggregation APIs ("amer", "emea", …).
    pub fn api_region(&self) -> String {
        self.middle_tier_url()
            .rsplit('/')
            .next()
            .filter(|r| !r.is_empty())
            .unwrap_or("amer")
            .to_string()
    }

    /// An access token for another Teams service (e.g.
    /// `https://chatsvcagg.teams.microsoft.com`), from the refresh token.
    pub async fn token_for(&mut self, http: &reqwest::Client, resource: &str) -> Result<String> {
        if let Some((token, expires)) = self.other_tokens.get(resource) {
            if expires - now() > 120 {
                return Ok(token.clone());
            }
        }
        let tokens = auth::refresh(http, &self.tenant, &self.refresh_token, resource)
            .await
            .with_context(|| format!("token for {resource}"))?;
        if let Some(rt) = &tokens.refresh_token {
            if *rt != self.refresh_token {
                self.refresh_token = rt.clone();
                self.save()?;
            }
        }
        self.other_tokens.insert(
            resource.to_string(),
            (tokens.access_token.clone(), now() + tokens.expires_in as i64),
        );
        Ok(tokens.access_token)
    }

    pub fn middle_tier_url(&self) -> String {
        self.middle_tier.clone().unwrap_or_else(|| {
            format!(
                "https://teams.microsoft.com/api/mt/{}",
                self.region.as_deref().unwrap_or("amer")
            )
        })
    }

    /// Renews the AAD access token and/or the skypetoken when close to expiry
    /// (the refresh token rotates along the way). Saves when anything changed.
    pub async fn ensure_fresh(&mut self, http: &reqwest::Client) -> Result<bool> {
        let skype_stale = self.skype_expires_at - now() < 300 || self.middle_tier.is_none();
        let access_stale = self.access_expires_at - now() < 120;
        if !skype_stale && !access_stale {
            return Ok(false);
        }
        let tokens = auth::refresh(http, &self.tenant, &self.refresh_token, auth::SKYPE_RESOURCE)
            .await
            .context("refreshing login (try `ttuyrmsh login` again)")?;
        if let Some(rt) = &tokens.refresh_token {
            self.refresh_token = rt.clone();
        }
        self.access_token = tokens.access_token;
        self.access_expires_at = now() + tokens.expires_in as i64;
        if skype_stale {
            let st = auth::skype_token(http, &self.access_token).await?;
            self.skype_token = st.token;
            self.skype_expires_at = now() + st.expires_in as i64;
            self.chat_service = st.chat_service;
            self.region = st.region;
            self.middle_tier = st.middle_tier;
            self.ams = st.ams;
            self.presence_ups = st.presence_ups;
        }
        self.save()?;
        Ok(true)
    }
}
