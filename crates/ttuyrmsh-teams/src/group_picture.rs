//! A group chat's picture, chosen as in Teams: one of its illustrations, an
//! emoji, or an image of one's own.
//!
//! The picture is a media object of type `avatar/group` readable by the
//! chat's members; its `avatar` content is a small square JPEG, from which the
//! media service makes the `avatar_fullsize` view. The chat's `picture`
//! property then names that view (`URL@…`), and everyone's Teams shows it.

use anyhow::{anyhow, bail, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};

use crate::session::Session;
use crate::upload::media_base;

/// Teams' ready-made pictures for a group, in its order: (file, name).
pub const ILLUSTRATIONS: &[(&str, &str)] = &[
    ("Beetle", "Beetle"),
    ("Unicorn", "Unicorn"),
    ("DogFace", "Dog face"),
    ("ThinkingFace", "Thinking face"),
    ("GlobeShowingEuropeAfrica", "Globe"),
    ("Teamwork", "Teamwork"),
    ("NurtureGrowth", "Nurture growth"),
    ("FosteringInnovation", "Fostering innovation"),
    ("HoldingMagic", "Holding magic"),
    ("Partnership", "Partnership"),
    ("HandsFormingHeartShape", "Hands forming a heart"),
    ("ScreamingMegaphone", "Screaming megaphone"),
    ("MultitaskingOctopus", "Multitasking octopus"),
    ("BuoyTheBeachGuard", "Buoy the beach guard"),
    ("MagicBunny", "Magic bunny"),
    ("Research", "Research"),
    ("ThingsGoneWrong", "Things gone wrong"),
    ("Camera", "Camera"),
    ("Calendar", "Calendar"),
    ("Rocket", "Rocket"),
    ("Cup", "Cup"),
    ("Notification", "Notification"),
    ("Boombox", "Boombox"),
    ("Heart", "Heart"),
    ("Reel", "Reel"),
    ("Balloon", "Balloon"),
    ("WebBrowser", "Web browser"),
    ("Instrument", "Instrument"),
    ("Video", "Video"),
    ("Bonding", "Bonding"),
    ("Solidarity", "Solidarity"),
    ("Health", "Health"),
    ("Growth", "Growth"),
    ("Rejuvenation", "Rejuvenation"),
    ("Celebration", "Celebration"),
];

/// Where Teams keeps its illustrations (public, 120 px).
pub fn illustration_url(file: &str) -> Option<String> {
    ILLUSTRATIONS
        .iter()
        .any(|(f, _)| *f == file)
        .then(|| format!("https://teams.public.onecdn.static.microsoft/evergreen-assets/illustrations/tfw/groupchatavatar/120/{file}.png"))
}

/// The biggest image taken, as Teams says ("Maximum size 4 MB").
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_SIDE: u32 = 4096;
const MAX_ALLOC: u64 = 64 * 1024 * 1024;
const SIDES: [u32; 4] = [400, 320, 240, 160];
const QUALITIES: [u8; 4] = [85, 75, 65, 50];
/// Teams' own group pictures are 5 to 18 KB.
const MAX_JPEG: usize = 16 * 1024;

fn decode(bytes: &[u8]) -> Result<image::DynamicImage> {
    if bytes.len() > MAX_BYTES {
        bail!("the picture is larger than 4 MB");
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .context("reading the picture")?;
    if !matches!(reader.format(), Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)) {
        bail!("not a PNG or JPEG picture");
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    reader.decode().map_err(|_| anyhow!("the picture cannot be read"))
}

/// An image of one's own (PNG or JPEG), as uploaded: its middle square,
/// scaled down to a small JPEG, transparent parts on white.
pub fn from_image(bytes: &[u8]) -> Result<Vec<u8>> {
    let picture = decode(bytes)?;
    let side = picture.width().min(picture.height());
    let square = picture.crop_imm((picture.width() - side) / 2, (picture.height() - side) / 2, side, side);
    small_jpeg(&square.to_rgba8())
}

/// An emoji's picture (PNG) in the middle of a coloured square, as Teams
/// makes a group's picture from an emoji.
pub fn from_emoji(png: &[u8], background: [u8; 3]) -> Result<Vec<u8>> {
    let emoji = decode(png)?;
    let side = SIDES[0];
    let size = side * 3 / 5;
    let emoji = emoji.resize(size, size, image::imageops::FilterType::Lanczos3).to_rgba8();
    let [r, g, b] = background;
    let mut square = image::RgbaImage::from_pixel(side, side, image::Rgba([r, g, b, 255]));
    let (x, y) = ((side - emoji.width()) / 2, (side - emoji.height()) / 2);
    image::imageops::overlay(&mut square, &emoji, x.into(), y.into());
    small_jpeg(&square)
}

/// Made smaller until it is as small as Teams' own.
fn small_jpeg(square: &image::RgbaImage) -> Result<Vec<u8>> {
    let largest = image::imageops::resize(square, SIDES[0], SIDES[0], image::imageops::FilterType::Lanczos3);
    for side in SIDES {
        let scaled =
            if side == SIDES[0] { largest.clone() } else { image::imageops::resize(&largest, side, side, image::imageops::FilterType::Triangle) };
        for quality in QUALITIES {
            let jpeg = jpeg_on_white(&scaled, quality)?;
            if jpeg.len() <= MAX_JPEG {
                return Ok(jpeg);
            }
        }
    }
    bail!("the picture cannot be made small enough")
}

/// JPEG has no transparency: transparent parts go on white.
fn jpeg_on_white(square: &image::RgbaImage, quality: u8) -> Result<Vec<u8>> {
    let opaque = image::RgbImage::from_fn(square.width(), square.height(), |x, y| {
        let [r, g, b, a] = square.get_pixel(x, y).0;
        let on_white = |c: u8| ((u16::from(c) * u16::from(a) + 255 * (255 - u16::from(a))) / 255) as u8;
        image::Rgb([on_white(r), on_white(g), on_white(b)])
    });
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality).encode_image(&opaque)?;
    Ok(jpeg)
}

/// Downloads one of Teams' illustrations, or an emoji's picture: public
/// files, with no token.
pub async fn public_picture(http: &Client, url: &str) -> Result<Vec<u8>> {
    let resp = http.get(url).timeout(std::time::Duration::from_secs(20)).send().await.context("downloading the picture")?;
    if !resp.status().is_success() {
        bail!("downloading the picture: HTTP {}", resp.status());
    }
    let bytes = resp.bytes().await?;
    if bytes.len() > MAX_BYTES {
        bail!("the picture is larger than 4 MB");
    }
    Ok(bytes.to_vec())
}

/// Uploads `jpeg` as the picture of the group `conv`, readable by its
/// members, and returns the view to set as the chat's picture.
pub async fn upload(http: &Client, session: &Session, conv: &str, jpeg: Vec<u8>) -> Result<String> {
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
        .json(&json!({ "type": "avatar/group", "permissions": { conv: ["read"] } }))
        .send()
        .await
        .context("creating the picture's object")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("group picture: HTTP {status}: {text}");
    }
    let v: Value = serde_json::from_str(&text).context("group picture: bad JSON")?;
    let id = object_id(&v)?;
    let n = jpeg.len();
    let resp = http
        .put(format!("{base}/v1/objects/{id}/content/avatar"))
        .header("Authorization", &auth)
        .header("Origin", "https://teams.microsoft.com")
        .header("Referer", "https://teams.microsoft.com/")
        .header("x-ms-client-version", "1415/25010000000")
        .header("Content-Type", "application/octet-stream")
        .header("Content-Range", format!("bytes 0-{}/{n}", n.saturating_sub(1)))
        .body(jpeg)
        .send()
        .await
        .context("sending the picture")?;
    let status = resp.status();
    if !status.is_success() {
        bail!("group picture: HTTP {status}: {}", resp.text().await.unwrap_or_default());
    }
    Ok(format!("{base}/v1/objects/{id}/views/avatar_fullsize"))
}

fn object_id(v: &Value) -> Result<&str> {
    let id = v["id"].as_str().ok_or_else(|| anyhow!("group picture: no id"))?;
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("group picture: odd object id");
    }
    Ok(id)
}

/// The chat's `picture` property for a picture's view.
pub fn property(view: &str) -> String {
    format!("URL@{view}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32, alpha: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 7) as u8, (y * 5) as u8, 90, alpha]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn size_of(jpeg: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).unwrap();
        (img.width(), img.height())
    }

    #[test]
    fn an_image_becomes_a_small_square_jpeg() {
        let jpeg = from_image(&png(900, 500, 255)).unwrap();
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        assert!(jpeg.len() <= MAX_JPEG);
        let (w, h) = size_of(&jpeg);
        assert_eq!(w, h);
        assert!(SIDES.contains(&w));
        // a transparent one too
        assert!(from_image(&png(64, 64, 0)).is_ok());
    }

    #[test]
    fn only_png_or_jpeg_and_not_too_big() {
        assert!(from_image(b"GIF89a....").is_err());
        assert!(from_image(&vec![0u8; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn an_emoji_goes_on_its_background() {
        let jpeg = from_emoji(&png(100, 100, 0), [232, 235, 250]).unwrap();
        let img = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap().to_rgb8();
        let corner = img.get_pixel(2, 2).0;
        assert!(corner.iter().zip([232, 235, 250]).all(|(a, b)| a.abs_diff(b) < 8), "{corner:?}");
    }

    #[test]
    fn illustrations_only_from_the_list() {
        assert_eq!(
            illustration_url("Rocket").as_deref(),
            Some("https://teams.public.onecdn.static.microsoft/evergreen-assets/illustrations/tfw/groupchatavatar/120/Rocket.png")
        );
        assert_eq!(illustration_url("../x"), None);
        assert_eq!(ILLUSTRATIONS.len(), 35);
    }

    #[test]
    fn object_ids_and_the_property() {
        assert_eq!(object_id(&json!({ "id": "0-wus-d1-abc" })).unwrap(), "0-wus-d1-abc");
        assert!(object_id(&json!({ "id": "../x" })).is_err());
        assert!(object_id(&json!({})).is_err());
        assert_eq!(
            property("https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/avatar_fullsize"),
            "URL@https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/avatar_fullsize"
        );
    }
}
