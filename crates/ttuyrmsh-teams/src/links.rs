//! Link previews: the card under a message with a link (title, site,
//! description, a picture), as Teams shows it.
//!
//! The sender's Teams fetches it and keeps it in the message's
//! `properties.links` (`[{url, previewenabled, preview: {title,
//! description, previewurl…}}]`), so reading needs no request. For a link
//! without one, Teams' own preview service (`urlp`, on its media gateway)
//! answers with the same data: the linked site is never contacted from
//! here, and its picture comes through Teams' proxy.

use anyhow::{bail, Result};
use reqwest::Client;
use serde::Serialize;
use serde_json::Value;

use crate::chatsvc::Message;
use crate::session::Session;

/// One link's card.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LinkPreview {
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    /// the site's name ("rust-lang.org")
    pub site: Option<String>,
    /// its picture, on Teams' media service only
    pub image: Option<String>,
}

fn text(v: &Value) -> Option<String> {
    let t = v.as_str()?;
    let t = crate::html::to_plain(t);
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then_some(t)
}

/// A picture address we may fetch: https, on Teams' media service.
fn teams_picture(v: &Value) -> Option<String> {
    v.as_str().filter(|u| u.starts_with("https://") && crate::media::is_teams_media(u)).map(str::to_string)
}

fn site_of(url: &str) -> Option<String> {
    let host = url::Url::parse(url).ok()?.host_str()?.to_string();
    Some(host.trim_start_matches("www.").to_string())
}

/// The cards a message carries (those its sender did not turn off, with
/// something to show).
pub fn previews(m: &Message) -> Vec<LinkPreview> {
    let v: Value = match m.properties.get("links") {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_default(),
        Some(v) => v.clone(),
        None => return Vec::new(),
    };
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["previewenabled"] != false)
        .filter_map(|e| {
            let url = e["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://"))?.to_string();
            let p = &e["preview"];
            let card = LinkPreview {
                title: text(&p["title"]),
                description: text(&p["description"]),
                site: site_of(&url),
                image: teams_picture(&p["previewurl"]),
                url,
            };
            (card.title.is_some() || card.description.is_some()).then_some(card)
        })
        .collect()
}

/// The first web link in a message's text that has no card: one to ask
/// [`fetch`] about.
pub fn without_preview(m: &Message) -> Option<String> {
    let html = m.content.as_deref()?;
    let has: Vec<String> = previews(m).into_iter().map(|p| p.url).collect();
    html.split("href=\"").skip(1).filter_map(|r| r.split('"').next()).map(|u| u.replace("&amp;", "&")).find(|u| u.starts_with("https://") && !has.contains(u))
}

fn from_info(url: &str, v: &Value) -> LinkPreview {
    LinkPreview {
        url: url.to_string(),
        title: text(&v["title"]),
        description: text(&v["description"]),
        site: text(&v["site"]).or_else(|| site_of(url)),
        image: teams_picture(&v["thumbnail"]),
    }
}

/// A link's card from Teams' preview service. `None`: nothing to show.
pub async fn fetch(http: &Client, session: &Session, url: &str) -> Result<Option<LinkPreview>> {
    if !url.starts_with("https://") {
        return Ok(None);
    }
    let base = session
        .ams
        .as_deref()
        .filter(|a| a.starts_with("https://") && a.trim_end_matches('/').ends_with(".asyncgw.teams.microsoft.com"))
        .unwrap_or("https://de-prod.asyncgw.teams.microsoft.com");
    let enc: String = url::form_urlencoded::byte_serialize(url.as_bytes()).collect();
    let resp = http
        .get(format!("{}/urlp/v1/url/info?url={enc}", base.trim_end_matches('/')))
        .header("Authorization", format!("skype_token {}", session.skype_token))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        bail!("link preview: HTTP {status}");
    }
    let v: Value = resp.json().await?;
    let card = from_info(url, &v);
    Ok((card.title.is_some() || card.description.is_some()).then_some(card))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(links: Value, content: &str) -> Message {
        serde_json::from_value(json!({ "id": "1", "content": content, "properties": { "links": links.to_string() } })).unwrap()
    }

    #[test]
    fn cards_from_the_message() {
        let m = msg(
            json!([
                { "@type": "http://schema.skype.com/HyperLink", "url": "https://www.example.com/a", "previewenabled": true,
                  "preview": { "title": "  Example\n page ", "description": "About &amp; more", "previewurl": "https://br-prod.asyncgw.teams.microsoft.com/urlp/v1/url/image/Thumbnail?url=x" } },
                { "url": "https://off.example.com/", "previewenabled": false, "preview": { "title": "Hidden" } },
                { "url": "https://bare.example.com/", "preview": {} },
                { "url": "https://pic.example.com/", "preview": { "title": "Pic", "previewurl": "https://evil.example/p.png" } },
            ]),
            r#"<a href="https://www.example.com/a">a</a> <a href="https://new.example.com/?a=1&amp;b=2">b</a>"#,
        );
        let p = previews(&m);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].title.as_deref(), Some("Example page"));
        assert_eq!(p[0].description.as_deref(), Some("About & more"));
        assert_eq!(p[0].site.as_deref(), Some("example.com"));
        assert!(p[0].image.as_deref().is_some_and(|u| u.contains(".asyncgw.teams.microsoft.com/")));
        // a picture anywhere else is not fetched
        assert_eq!(p[1].image, None);
        assert_eq!(without_preview(&m).as_deref(), Some("https://new.example.com/?a=1&b=2"));
    }

    #[test]
    fn cards_from_the_service() {
        let v = json!({ "site": "rust-lang.org", "title": "\n Rust Programming Language\n", "description": "Reliable software.",
                        "thumbnail": "https://br-prod.asyncgw.teams.microsoft.com/urlp/v1/url/image/Thumbnail?url=x" });
        let c = from_info("https://www.rust-lang.org/", &v);
        assert_eq!((c.title.as_deref(), c.site.as_deref()), (Some("Rust Programming Language"), Some("rust-lang.org")));
        assert!(c.image.is_some());
    }
}
