//! Sending files that are not images, as Teams does: the file goes to your
//! OneDrive, in the chat files folder ("Microsoft Teams Chat Files", named
//! in your language), with a link that people in your organization can open
//! and edit; the message carries it in `properties.files`.

use anyhow::{anyhow, bail, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};

/// The Graph resource the token is asked for.
pub const GRAPH_RESOURCE: &str = "https://graph.microsoft.com";
const GRAPH: &str = "https://graph.microsoft.com/v1.0";
/// Biggest file we send (it is read into memory).
pub const MAX_BYTES: usize = 250 * 1024 * 1024;
/// Up to this, one request; past it, an upload session in chunks.
const SIMPLE_MAX: usize = 4 * 1024 * 1024;
/// Chunk size: a multiple of 320 KiB, as Graph asks.
const CHUNK: usize = 32 * 320 * 1024;
/// The folder's name when it has to be made.
const FOLDER: &str = "Microsoft Teams Chat Files";

/// Uploads `bytes` as `filename` and shares it with the organization;
/// returns the entry for the message's `files` property.
pub async fn file(http: &Client, token: &str, filename: &str, bytes: Vec<u8>) -> Result<Value> {
    if bytes.len() > MAX_BYTES {
        bail!("{filename}: file too big (over {} MB)", MAX_BYTES / 1024 / 1024);
    }
    let folder = chat_folder(http, token).await?;
    let item = upload(http, token, &folder, filename, bytes).await?;
    let id = item["id"].as_str().ok_or_else(|| anyhow!("upload: no item id"))?;
    // what the message needs: SharePoint ids and addresses
    let item: Value = get(http, token, &format!("{GRAPH}/me/drive/items/{id}?$select=id,name,webUrl,sharepointIds")).await?;
    let link: Value = send_json(
        http.post(format!("{GRAPH}/me/drive/items/{id}/createLink"))
            .bearer_auth(token)
            .json(&json!({ "type": "edit", "scope": "organization" })),
        "sharing the file",
    )
    .await?;
    let drive: Value = get(http, token, &format!("{GRAPH}/me/drive?$select=webUrl")).await?;
    let site = site_url(drive["webUrl"].as_str().unwrap_or(""));
    Ok(entry(&item, &link, &site))
}

/// The entry Teams puts in `properties.files` for a shared OneDrive file.
fn entry(item: &Value, link: &Value, site: &str) -> Value {
    let name = item["name"].as_str().unwrap_or("file");
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    let unique = item["sharepointIds"]["listItemUniqueId"].as_str().unwrap_or("");
    let url = item["webUrl"].as_str().unwrap_or("");
    json!({
        "@type": "http://schema.skype.com/File",
        "version": 2,
        "id": unique,
        "itemid": unique,
        "baseUrl": site,
        "type": ext,
        "fileType": ext,
        "title": name,
        "fileName": name,
        "state": "active",
        "objectUrl": url,
        "providerData": "",
        "permissionScope": "organization",
        "botFileProperties": {},
        "chicletBreadcrumbs": null,
        "filePreview": { "previewUrl": "", "previewWidth": 0, "previewHeight": 0 },
        "fileChicletState": { "serviceName": "p2p", "state": "active" },
        "fileInfo": {
            "itemId": null,
            "fileUrl": url,
            "siteUrl": site,
            "serverRelativeUrl": "",
            "shareUrl": link["link"]["webUrl"],
            "shareId": link["id"],
        },
        "sharepointIds": {
            "listItemUniqueId": unique,
            "siteId": item["sharepointIds"]["siteId"],
        },
    })
}

/// The OneDrive site from the drive's address: ".../personal/you/Documents"
/// gives ".../personal/you/".
fn site_url(drive: &str) -> String {
    match drive.trim_end_matches('/').rsplit_once('/') {
        Some((site, _)) => format!("{site}/"),
        None => drive.to_string(),
    }
}

/// The chat files folder at the top of your OneDrive: its name varies with
/// the language ("Arquivos de Chat do Microsoft Teams"), so the folder
/// whose name has both "Microsoft Teams" and "Chat"; made when missing.
async fn chat_folder(http: &Client, token: &str) -> Result<String> {
    let mut url = format!("{GRAPH}/me/drive/root/children?$select=id,name,folder&$top=999");
    loop {
        let page: Value = get(http, token, &url).await?;
        for it in page["value"].as_array().into_iter().flatten() {
            let name = it["name"].as_str().unwrap_or("");
            if it.get("folder").is_some() && name.contains("Microsoft Teams") && name.to_lowercase().contains("chat") {
                return it["id"].as_str().map(str::to_string).ok_or_else(|| anyhow!("folder without id"));
            }
        }
        match page["@odata.nextLink"].as_str() {
            Some(next) => url = next.to_string(),
            None => break,
        }
    }
    let made: Value = send_json(
        http.post(format!("{GRAPH}/me/drive/root/children"))
            .bearer_auth(token)
            .json(&json!({ "name": FOLDER, "folder": {}, "@microsoft.graph.conflictBehavior": "replace" })),
        "making the chat files folder",
    )
    .await?;
    made["id"].as_str().map(str::to_string).ok_or_else(|| anyhow!("folder without id"))
}

/// Puts the file in the folder; a name in use gets a number, as Teams does.
async fn upload(http: &Client, token: &str, folder: &str, filename: &str, bytes: Vec<u8>) -> Result<Value> {
    let path = format!("{GRAPH}/me/drive/items/{folder}:/{}:", encode(filename));
    if bytes.len() <= SIMPLE_MAX {
        return send_json(
            http.put(format!("{path}/content?@microsoft.graph.conflictBehavior=rename"))
                .bearer_auth(token)
                .header("Content-Type", "application/octet-stream")
                .body(bytes),
            "uploading the file",
        )
        .await;
    }
    let session: Value = send_json(
        http.post(format!("{path}/createUploadSession"))
            .bearer_auth(token)
            .json(&json!({ "item": { "@microsoft.graph.conflictBehavior": "rename" } })),
        "starting the upload",
    )
    .await?;
    let target = session["uploadUrl"].as_str().ok_or_else(|| anyhow!("upload session without an address"))?;
    // the upload address carries its own authorization: no token on it
    let total = bytes.len();
    let mut last = Value::Null;
    for (n, chunk) in bytes.chunks(CHUNK).enumerate() {
        let start = n * CHUNK;
        let end = start + chunk.len() - 1;
        last = send_json(
            http.put(target)
                .header("Content-Range", format!("bytes {start}-{end}/{total}"))
                .body(chunk.to_vec()),
            "uploading the file",
        )
        .await?;
    }
    Ok(last)
}

/// Downloads a file a message links to (its SharePoint / OneDrive address
/// or sharing link) into `dir`, as `name` ("name (2)" when taken). The
/// token goes to Graph only: the bytes come from the item's own
/// pre-signed download address.
pub async fn download(http: &Client, token: &str, url: &str, name: &str, dir: &std::path::Path) -> Result<std::path::PathBuf> {
    use base64::Engine;
    let share = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(url);
    let item = get(http, token, &format!("{GRAPH}/shares/u!{share}/driveItem")).await?;
    let from = item["@microsoft.graph.downloadUrl"]
        .as_str()
        .ok_or_else(|| anyhow!("{name}: no download address (a folder, or no access)"))?;
    let mut resp = http.get(from).send().await.context("downloading")?;
    if !resp.status().is_success() {
        bail!("downloading {name}: {}", resp.status());
    }
    // to disk as it comes: a big file never sits in memory
    let path = free_path(dir, name);
    let partial = path.with_file_name(format!(".{}.part", path.file_name().and_then(|n| n.to_str()).unwrap_or("download")));
    let written = async {
        use std::io::Write;
        let mut out = std::io::BufWriter::new(std::fs::File::create(&partial)?);
        while let Some(chunk) = resp.chunk().await.context("downloading")? {
            out.write_all(&chunk)?;
        }
        out.flush()?;
        anyhow::Ok(())
    }
    .await;
    if let Err(e) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(e.context(format!("writing {}", path.display())));
    }
    std::fs::rename(&partial, &path).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Where downloaded files go: your Downloads folder, else your home.
pub fn downloads_dir() -> Result<std::path::PathBuf> {
    dirs::download_dir().or_else(dirs::home_dir).ok_or_else(|| anyhow!("no Downloads folder"))
}

/// `dir/name`, or `dir/stem (2).ext`, … when taken; slashes in the name go.
fn free_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let name: String = name.chars().map(|c| if matches!(c, '/' | '\\' | '\0') { '_' } else { c }).collect();
    let name = if name.trim_matches('.').is_empty() { "file".to_string() } else { name };
    let (stem, ext) = match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => (&name[..i], &name[i..]),
        None => (name.as_str(), ""),
    };
    (1..)
        .map(|n| dir.join(if n == 1 { name.clone() } else { format!("{stem} ({n}){ext}") }))
        .find(|p| !p.exists())
        .unwrap()
}

async fn get(http: &Client, token: &str, url: &str) -> Result<Value> {
    send_json(http.get(url).bearer_auth(token), "reading OneDrive").await
}

async fn send_json(req: reqwest::RequestBuilder, what: &str) -> Result<Value> {
    let resp = req.send().await.with_context(|| what.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let msg = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| text.chars().take(200).collect());
        bail!("{what}: {status} {msg}");
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// A file name as one path segment.
fn encode(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_names() {
        let dir = std::env::temp_dir().join(format!("ttuyrmsh-free-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_path(&dir, "a.pdf"), dir.join("a.pdf"));
        std::fs::write(dir.join("a.pdf"), "").unwrap();
        assert_eq!(free_path(&dir, "a.pdf"), dir.join("a (2).pdf"));
        assert_eq!(free_path(&dir, "../x"), dir.join(".._x"));
        assert_eq!(free_path(&dir, ".."), dir.join("file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn entry_as_teams_sends_it() {
        let item = json!({
            "id": "01X", "name": "Relatório Q3.XLSX",
            "webUrl": "https://c-my.sharepoint.com/personal/a_c_com/Documents/Chat/Relat%C3%B3rio%20Q3.XLSX",
            "sharepointIds": { "listItemUniqueId": "u-1", "siteId": "s-1" },
        });
        let link = json!({ "id": "p-1", "link": { "webUrl": "https://c-my.sharepoint.com/:x:/g/personal/a_c_com/E1" } });
        let site = site_url("https://c-my.sharepoint.com/personal/a_c_com/Documents");
        assert_eq!(site, "https://c-my.sharepoint.com/personal/a_c_com/");
        let e = entry(&item, &link, &site);
        assert_eq!(e["fileType"], "xlsx");
        assert_eq!(e["id"], "u-1");
        assert_eq!(e["itemid"], "u-1");
        assert_eq!(e["permissionScope"], "organization");
        assert_eq!(e["fileInfo"]["shareId"], "p-1");
        assert_eq!(e["fileInfo"]["siteUrl"], e["baseUrl"]);
        assert!(e["fileInfo"]["fileUrl"].as_str().unwrap().starts_with(e["baseUrl"].as_str().unwrap()));
        // read back the way received files are
        let m: crate::chatsvc::Message = serde_json::from_value(json!({ "properties": { "files": json!([e]).to_string() } })).unwrap();
        let files = m.files();
        assert_eq!(files[0].name, "Relatório Q3.XLSX");
        assert_eq!(encode("a b/ç.txt"), "a%20b%2F%C3%A7.txt");
    }
}
