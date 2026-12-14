//! Sending images: they go to Teams' media service (the same one
//! `media.rs` downloads from) and the message points at them, as Teams'
//! own pasted images do: an `<img itemtype="…/AMSImage">` plus the object
//! id in `amsreferences`.

use anyhow::{anyhow, bail, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};

use crate::session::Session;

/// Biggest image we send.
pub const MAX_BYTES: usize = 50 * 1024 * 1024;
/// Widest an image is shown in the message (Teams scales it down the same).
const SHOW_WIDTH: u32 = 600;

/// The media service: the one the token response names, else the regional
/// one Teams uses (`<region>-prod.asyncgw.teams.microsoft.com`).
pub fn media_base(session: &Session) -> String {
    session.ams.clone().unwrap_or_else(|| {
        let region = session
            .region
            .as_deref()
            .filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("amer");
        format!("https://{region}-prod.asyncgw.teams.microsoft.com")
    })
}

/// What kind of image the bytes are, from their first bytes.
pub fn image_kind(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpeg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("gif")
    } else if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Width and height read from the header, without decoding the image.
pub fn image_size(b: &[u8]) -> Option<(u32, u32)> {
    let be16 = |i: usize| Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    let le16 = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    let le24 = |i: usize| Some(u32::from_le_bytes([*b.get(i)?, *b.get(i + 1)?, *b.get(i + 2)?, 0]));
    match image_kind(b)? {
        "png" => {
            let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
            let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
            Some((w, h))
        }
        "gif" => Some((le16(6)?, le16(8)?)),
        "jpeg" => {
            // walk the segments to the frame header (SOF0..SOF15 but DHT,
            // JPG and DAC)
            let mut i = 2;
            while i + 9 < b.len() {
                if b[i] != 0xff {
                    return None;
                }
                let marker = b[i + 1];
                if marker == 0xff {
                    i += 1;
                    continue;
                }
                let len = be16(i + 2)? as usize;
                if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
                    return Some((be16(i + 7)?, be16(i + 5)?));
                }
                i += 2 + len;
            }
            None
        }
        "webp" => match b.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let v = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?);
                Some(((v & 0x3fff) + 1, ((v >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            _ => None,
        },
        _ => None,
    }
}

/// Uploads an image readable by the members of `conv` and returns the
/// HTML that shows it in a message.
pub async fn image(http: &Client, session: &Session, conv: &str, filename: &str, bytes: Vec<u8>) -> Result<String> {
    let kind = image_kind(&bytes).ok_or_else(|| anyhow!("{filename}: not a PNG, JPEG, GIF or WebP image"))?;
    if bytes.len() > MAX_BYTES {
        bail!("{filename}: image too big (over {} MB)", MAX_BYTES / 1024 / 1024);
    }
    let (w, h) = image_size(&bytes).unwrap_or((SHOW_WIDTH, SHOW_WIDTH * 3 / 4));
    let base = media_base(session);
    if !crate::media::is_teams_media(&format!("{base}/")) {
        bail!("unexpected media service: {base}");
    }
    let auth = format!("skype_token {}", session.skype_token);
    let resp = http
        .post(format!("{base}/v1/objects"))
        .header("Authorization", &auth)
        .header("Origin", "https://teams.microsoft.com")
        .header("Referer", "https://teams.microsoft.com/")
        .header("x-ms-client-version", "1415/25010000000")
        .json(&json!({
            "type": "pish/image",
            "permissions": { conv: ["read"] },
            "filename": filename,
            "sharingMode": "Inline",
        }))
        .send()
        .await
        .context("creating the image object")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("image upload: HTTP {status}: {text}");
    }
    let v: Value = serde_json::from_str(&text).context("image upload: bad JSON")?;
    let id = v["id"].as_str().ok_or_else(|| anyhow!("image upload: no id"))?.to_string();
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("image upload: odd object id");
    }
    let resp = http
        .put(format!("{base}/v1/objects/{id}/content/imgpsh"))
        .header("Authorization", &auth)
        .header("Origin", "https://teams.microsoft.com")
        .header("Referer", "https://teams.microsoft.com/")
        .header("x-ms-client-version", "1415/25010000000")
        .header("Content-Type", format!("image/{kind}"))
        .body(bytes)
        .send()
        .await
        .context("sending the image")?;
    let status = resp.status();
    if !status.is_success() {
        bail!("image upload: HTTP {status}: {}", resp.text().await.unwrap_or_default());
    }
    Ok(img_html(&base, &id, kind, w, h, filename))
}

fn img_html(base: &str, id: &str, kind: &str, w: u32, h: u32, alt: &str) -> String {
    let (sw, sh) = if w > SHOW_WIDTH && w > 0 { (SHOW_WIDTH, (h as u64 * SHOW_WIDTH as u64 / w as u64) as u32) } else { (w, h) };
    format!(
        r#"<p><img src="{base}/v1/objects/{id}/views/imgo" width="{sw}" height="{sh}" alt="{}" id="{id}" itemscope="{kind}" itemtype="http://schema.skype.com/AMSImage"></p>"#,
        crate::html::escape(alt)
    )
}

/// The media object ids of the images in a message's HTML, for its
/// `amsreferences`.
pub fn references(html: &str) -> Vec<String> {
    html.split("<img")
        .skip(1)
        .filter_map(|tag| {
            let tag = &tag[..tag.find('>')?];
            if !tag.contains("schema.skype.com/AMSImage") {
                return None;
            }
            // " id=": `itemid` holds the same text but is not it
            crate::html::attr(tag, " id").filter(|id| !id.is_empty()).map(str::to_string)
        })
        .fold(Vec::new(), |mut v, id| {
            if !v.contains(&id) {
                v.push(id);
            }
            v
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_from_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(640u32.to_be_bytes());
        png.extend(480u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((640, 480)));
        let gif = [b"GIF89a".as_slice(), &[0x20, 0x03, 0x58, 0x02]].concat();
        assert_eq!(image_size(&gif), Some((800, 600)));
        // SOI, an APP0 of 16 bytes, SOF0 with 100x200 (h, w)
        let mut jpg = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16];
        jpg.extend([0; 14]);
        jpg.extend([0xff, 0xc0, 0, 17, 8, 0, 100, 0, 200, 3, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(image_size(&jpg), Some((200, 100)));
        assert_eq!(image_kind(b"hello"), None);
    }

    #[test]
    fn html_and_references() {
        let h = img_html("https://br-prod.asyncgw.teams.microsoft.com", "0-br-d1-abc", "png", 1200, 800, "a<b>.png");
        assert!(h.contains(r#"width="600" height="400""#));
        assert!(h.contains("a&lt;b&gt;.png"));
        let two = format!("{h}<p>x</p>{h}<img src=\"x\" id=\"other\"><img itemid=\"no\" id=\"0-b\" itemtype=\"http://schema.skype.com/AMSImage\">");
        assert_eq!(references(&two), ["0-br-d1-abc", "0-b"]);
    }
}
