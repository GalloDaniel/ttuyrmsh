//! Login against Azure AD as the Teams client, then exchange the AAD token
//! for a "skypetoken" that the chat service (chatsvc) accepts.
//!
//! Flow (same as Teams web / purple-teams):
//!   1. auth-code + PKCE in the user's browser, landing on the blank
//!      `nativeclient` page; the user pastes that URL back to us.
//!   2. redeem code -> access token (audience api.spaces.skype.com) + refresh token.
//!   3. POST authsvc/authz with the bearer -> skypetoken + regional service URLs.

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

/// Public client id of the Teams desktop app.
pub const CLIENT_ID: &str = "1fec8e78-bce4-4aaf-ab1b-5451cc387264";
pub const REDIRECT_URI: &str = "https://login.microsoftonline.com/common/oauth2/nativeclient";
pub const SKYPE_RESOURCE: &str = "https://api.spaces.skype.com";
const AUTHZ_URL: &str = "https://teams.microsoft.com/api/authsvc/v1.0/authz";

fn scope_for(resource: &str) -> String {
    format!("{resource}/.default openid profile offline_access")
}

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn new() -> Self {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let verifier = URL_SAFE_NO_PAD.encode(bytes);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self { verifier, challenge }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

pub fn authorize_url(tenant: &str, pkce: &Pkce) -> String {
    let mut u = Url::parse(&format!(
        "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize"
    ))
    .expect("static url");
    u.query_pairs_mut()
        .append_pair("client_id", CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("scope", &scope_for(SKYPE_RESOURCE))
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("prompt", "select_account");
    u.into()
}

/// Accepts either the full redirect URL or a bare code.
pub fn extract_code(input: &str) -> Result<String> {
    let input = input.trim();
    if !input.contains("code=") && !input.contains("error=") {
        if input.is_empty() {
            bail!("empty input");
        }
        return Ok(input.to_string());
    }
    let u = Url::parse(input).context("could not parse redirect URL")?;
    let mut code = None;
    let mut error = None;
    for (k, v) in u.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "error_description" => error = Some(v.into_owned()),
            "error" if error.is_none() => error = Some(v.into_owned()),
            _ => {}
        }
    }
    match (code, error) {
        (Some(c), _) => Ok(c),
        (None, Some(e)) => bail!("login failed: {e}"),
        _ => bail!("no code in redirect URL"),
    }
}

#[derive(Debug, Clone)]
pub struct OAuthTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
}

#[derive(Deserialize)]
struct TokenError {
    error: String,
    error_description: Option<String>,
}

async fn token_request(
    http: &reqwest::Client,
    tenant: &str,
    form: &[(&str, &str)],
) -> Result<OAuthTokens> {
    let url = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token");
    let resp = http.post(url).form(form).send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        if let Ok(e) = serde_json::from_str::<TokenError>(&body) {
            bail!(
                "token endpoint: {} — {}",
                e.error,
                e.error_description.unwrap_or_default()
            );
        }
        bail!("token endpoint: HTTP {status}: {body}");
    }
    let t: TokenResponse = serde_json::from_str(&body).context("token response")?;
    Ok(OAuthTokens {
        access_token: t.access_token,
        refresh_token: t.refresh_token,
        expires_in: t.expires_in,
    })
}

/// A device-code login under way: show `user_code` and `verification_uri`
/// to the user, then [`device_code_wait`].
#[derive(Debug, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    /// seconds the code lives
    pub expires_in: u64,
    /// seconds between polls
    #[serde(default)]
    pub interval: u64,
    /// the service's own sentence for the user
    #[serde(default)]
    pub message: String,
}

/// Starts a login with no browser on this machine (OAuth device code):
/// the user opens a page on any device (a phone will do) and types the
/// code. Teams' client gets codes at `organizations`/`common`, not at
/// `consumers`. A tenant may refuse the flow by policy: then the browser
/// login is the way.
pub async fn device_code_start(http: &reqwest::Client, tenant: &str) -> Result<DeviceCode> {
    let scope = scope_for(SKYPE_RESOURCE);
    let resp = http
        .post(format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/devicecode"))
        .form(&[("client_id", CLIENT_ID), ("scope", scope.as_str())])
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        if let Ok(e) = serde_json::from_str::<TokenError>(&body) {
            bail!("device code: {} — {}", e.error, e.error_description.unwrap_or_default());
        }
        bail!("device code: HTTP {status}: {body}");
    }
    serde_json::from_str(&body).context("device code response")
}

/// What one poll of a device-code login says.
#[derive(Debug, PartialEq)]
enum DevicePoll {
    Pending,
    SlowDown,
}

fn device_poll_state(error: &str) -> Option<DevicePoll> {
    match error {
        "authorization_pending" => Some(DevicePoll::Pending),
        "slow_down" => Some(DevicePoll::SlowDown),
        _ => None,
    }
}

/// Waits for the user to finish a device-code login; the tokens then.
pub async fn device_code_wait(http: &reqwest::Client, tenant: &str, code: &DeviceCode) -> Result<OAuthTokens> {
    let mut interval = std::time::Duration::from_secs(code.interval.max(5));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(code.expires_in.max(60));
    let url = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token");
    loop {
        tokio::time::sleep(interval).await;
        if std::time::Instant::now() > deadline {
            bail!("the code expired before the login was finished");
        }
        let resp = http
            .post(&url)
            .form(&[
                ("client_id", CLIENT_ID),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", code.device_code.as_str()),
            ])
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if status.is_success() {
            let t: TokenResponse = serde_json::from_str(&body).context("token response")?;
            return Ok(OAuthTokens { access_token: t.access_token, refresh_token: t.refresh_token, expires_in: t.expires_in });
        }
        let e: TokenError = serde_json::from_str(&body).with_context(|| format!("token endpoint: HTTP {status}"))?;
        match device_poll_state(&e.error) {
            Some(DevicePoll::Pending) => {}
            Some(DevicePoll::SlowDown) => interval += std::time::Duration::from_secs(5),
            None => bail!("login: {} — {}", e.error, e.error_description.unwrap_or_default()),
        }
    }
}

pub async fn redeem_code(
    http: &reqwest::Client,
    tenant: &str,
    code: &str,
    verifier: &str,
) -> Result<OAuthTokens> {
    let scope = scope_for(SKYPE_RESOURCE);
    token_request(
        http,
        tenant,
        &[
            ("client_id", CLIENT_ID),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", REDIRECT_URI),
            ("code_verifier", verifier),
            ("scope", &scope),
        ],
    )
    .await
}

pub async fn refresh(
    http: &reqwest::Client,
    tenant: &str,
    refresh_token: &str,
    resource: &str,
) -> Result<OAuthTokens> {
    let scope = scope_for(resource);
    token_request(
        http,
        tenant,
        &[
            ("client_id", CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", &scope),
        ],
    )
    .await
}

#[derive(Debug, Clone)]
pub struct SkypeToken {
    pub token: String,
    pub expires_in: u64,
    /// e.g. https://amer.ng.msg.teams.microsoft.com
    pub chat_service: String,
    /// e.g. "amer"
    pub region: Option<String>,
    /// e.g. https://teams.microsoft.com/api/mt/amer (profiles, search...)
    pub middle_tier: Option<String>,
    /// e.g. https://amer-prod.asyncgw.teams.microsoft.com (images)
    pub ams: Option<String>,
    /// e.g. https://teams.microsoft.com/ups/noam (your own presence)
    pub presence_ups: Option<String>,
}

pub async fn skype_token(http: &reqwest::Client, access_token: &str) -> Result<SkypeToken> {
    let resp = http
        .post(AUTHZ_URL)
        .bearer_auth(access_token)
        .header("Accept", "application/json")
        .header("Content-Length", "0")
        .send()
        .await?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.context("authz response")?;
    if !status.is_success() {
        bail!("authz: HTTP {status}: {body}");
    }
    let tokens = body
        .get("tokens")
        .ok_or_else(|| anyhow!("authz: no tokens in response: {body}"))?;
    let token = tokens["skypeToken"]
        .as_str()
        .ok_or_else(|| anyhow!("authz: no skypeToken"))?
        .to_string();
    let expires_in = tokens["expiresIn"].as_u64().unwrap_or(3600);
    let chat_service = body["regionGtms"]["chatService"]
        .as_str()
        .ok_or_else(|| anyhow!("authz: no regionGtms.chatService"))?
        .trim_end_matches('/')
        .to_string();
    let region = body["region"].as_str().map(str::to_string);
    let middle_tier = body["regionGtms"]["middleTier"]
        .as_str()
        .map(|s| s.trim_end_matches('/').to_string());
    let ams = ["amsV2", "ams"]
        .iter()
        .find_map(|k| body["regionGtms"][k].as_str())
        .map(|s| s.trim_end_matches('/').to_string())
        .filter(|s| crate::media::is_teams_media(&format!("{s}/")));
    let presence_ups = body["regionGtms"]["presenceUPS"].as_str().map(|s| s.trim_end_matches('/').to_string());
    Ok(SkypeToken {
        token,
        expires_in,
        chat_service,
        region,
        middle_tier,
        ams,
        presence_ups,
    })
}

/// Reads the (unverified) payload of a JWT. We only use it to learn who we are.
pub fn jwt_claims(token: &str) -> Result<serde_json::Value> {
    let payload = token
        .split('.')
        .nth(1)
        .ok_or_else(|| anyhow!("not a JWT"))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .context("JWT payload base64")?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_code_polls() {
        assert_eq!(device_poll_state("authorization_pending"), Some(DevicePoll::Pending));
        assert_eq!(device_poll_state("slow_down"), Some(DevicePoll::SlowDown));
        // declined, expired, blocked by policy: the end
        assert_eq!(device_poll_state("authorization_declined"), None);
        assert_eq!(device_poll_state("expired_token"), None);
        let c: DeviceCode = serde_json::from_str(r#"{"device_code":"d","user_code":"ABC123","verification_uri":"https://microsoft.com/devicelogin","expires_in":900,"interval":5,"message":"To sign in…"}"#).unwrap();
        assert_eq!((c.user_code.as_str(), c.interval), ("ABC123", 5));
    }
}
