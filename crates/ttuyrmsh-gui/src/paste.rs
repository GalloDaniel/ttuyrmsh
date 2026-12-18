//! What is pasted into the composer, or dropped on it, besides text: images, which go into the
//! message where the caret is, and other files, attached.
//!
//! WebKitGTK does not give the page either (checked on 2.52: a screenshot's
//! paste event is empty, a copied file's names only `text/uri-list`), so on
//! Linux the clipboard is read here. Elsewhere the page has the image and
//! hands over its bytes (`paste_image`).

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use base64::Engine;
use ttuyrmsh_core::{media, upload};

use crate::live::Attachment;

const PREFIX: &str = "pasted-";

/// An image for the composer, kept in the private image folder until sent;
/// the page shows it from there (`kept`).
pub(crate) fn keep(bytes: &[u8], name: Option<String>) -> Result<Attachment, String> {
    static N: AtomicU32 = AtomicU32::new(0);
    let kind = upload::image_kind(bytes).ok_or("not an image")?;
    if bytes.len() > upload::MAX_BYTES {
        return Err(format!("over {} MB", upload::MAX_BYTES / 1024 / 1024));
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let file = format!("{PREFIX}{stamp}-{}-{}.{kind}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
    let path = media::image_dir().map_err(|e| e.to_string())?.join(&file);
    ttuyrmsh_core::session::write_private(&path, bytes).map_err(|e| e.to_string())?;
    let base = if cfg!(windows) { "http://media.localhost" } else { "media://localhost" };
    Ok(Attachment {
        path: path.to_string_lossy().into_owned(),
        name: name.unwrap_or_else(|| format!("{PREFIX}{stamp}.{kind}")),
        image: true,
        src: Some(format!("{base}/pasted/{file}")),
        at: None,
    })
}

/// The bytes behind `media://localhost/pasted/<file>`: only what `keep` wrote.
pub fn kept(file: &str) -> Option<Vec<u8>> {
    let plain = file.starts_with(PREFIX) && file.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    plain.then(|| std::fs::read(media::image_dir().ok()?.join(file)).ok()).flatten()
}

/// A copied or dropped file: an image as a pasted one, anything else by its
/// path.
fn file(path: &Path) -> Result<Attachment, String> {
    use std::io::Read;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let failed = |e: std::io::Error| format!("{name}: {e}");
    let mut head = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(16).read_to_end(&mut head)).map_err(failed)?;
    if upload::image_kind(&head).is_some() {
        return keep(&std::fs::read(path).map_err(failed)?, Some(name));
    }
    Ok(Attachment { path: path.to_string_lossy().into_owned(), name, image: false, src: None, at: None })
}

/// An image pasted where the page sees it (base64).
#[tauri::command]
pub fn paste_image(data: String) -> Result<Attachment, String> {
    keep(&base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?, None)
}

/// Files dropped on the window (Tauri tells the page their paths). A folder
/// is refused; what is no file at all (a link, the page's own pictures) is
/// left out.
#[tauri::command(async)]
pub fn drop_files(paths: Vec<std::path::PathBuf>) -> Result<Vec<Attachment>, String> {
    if let Some(dir) = paths.iter().find(|p| p.is_dir()) {
        return Err(format!("{}: a folder", dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy()));
    }
    paths.iter().filter(|p| p.is_file()).map(|p| file(p)).collect()
}

/// What the page could not see.
#[derive(serde::Serialize, Default)]
pub struct Pasted {
    files: Vec<Attachment>,
    /// beside an image (a spreadsheet's cells): WebKitGTK hides it then
    text: Option<String>,
}

/// The clipboard's files, else its text, else its image.
#[cfg(target_os = "linux")]
#[tauri::command]
pub async fn paste_files(h: tauri::AppHandle) -> Result<Pasted, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    // GTK's clipboard belongs to its thread
    h.run_on_main_thread(move || clipboard::read(tx)).map_err(|e| e.to_string())?;
    Ok(match rx.await.map_err(|e| e.to_string())? {
        clipboard::Found::Files(paths) => Pasted { files: paths.iter().map(|p| file(p)).collect::<Result<_, _>>()?, text: None },
        clipboard::Found::Text(text) => Pasted { files: Vec::new(), text: Some(text) },
        clipboard::Found::Image(bytes) => Pasted { files: vec![keep(&bytes, None)?], text: None },
        clipboard::Found::Nothing => Pasted::default(),
    })
}

#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub async fn paste_files() -> Result<Pasted, String> {
    Ok(Pasted::default())
}

#[cfg(target_os = "linux")]
mod clipboard {
    use std::path::PathBuf;

    use gtk::{gdk, gio, prelude::*};
    use tokio::sync::oneshot::Sender;

    pub enum Found {
        Files(Vec<PathBuf>),
        Text(String),
        Image(Vec<u8>),
        Nothing,
    }

    /// Asks without waiting: whoever copied may be slow to answer.
    pub fn read(tx: Sender<Found>) {
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).request_uris(move |c, uris| {
            let files: Vec<PathBuf> = uris.iter().filter_map(|u| gio::File::for_uri(u).path()).filter(|p| p.is_file()).collect();
            if !files.is_empty() {
                let _ = tx.send(Found::Files(files));
                return;
            }
            c.request_text(move |c, text| match text.filter(|t| !t.trim().is_empty()) {
                Some(t) => {
                    let _ = tx.send(Found::Text(t.to_string()));
                }
                None => image(c, &["image/png", "image/jpeg", "image/webp", "image/gif"], tx),
            });
        });
    }

    /// The first of `kinds` there is, as it was copied; else whatever GTK
    /// can read (BMP, TIFF), as PNG.
    fn image(c: &gtk::Clipboard, kinds: &'static [&'static str], tx: Sender<Found>) {
        let Some((kind, rest)) = kinds.split_first() else {
            return c.request_image(move |_, pic| {
                let png = pic.and_then(|p| p.save_to_bufferv("png", &[]).ok());
                let _ = tx.send(png.map_or(Found::Nothing, Found::Image));
            });
        };
        c.request_contents(&gdk::Atom::intern(kind), move |c, got| {
            let bytes = got.data();
            if ttuyrmsh_core::upload::image_kind(&bytes).is_some() {
                let _ = tx.send(Found::Image(bytes));
            } else {
                image(c, rest, tx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_pasted_is_served() {
        for f in ["../session.json", "pasted-/../x.png", "pasted-..%2fx", "/etc/passwd", "other.png"] {
            assert!(kept(f).is_none(), "{f}");
        }
        let a = keep(b"\x89PNG\r\n\x1a\nana", None).unwrap();
        let b = keep(b"\x89PNG\r\n\x1a\nbia", None).unwrap();
        let file = a.src.as_deref().unwrap().rsplit('/').next().unwrap();
        assert_eq!(kept(file).unwrap(), b"\x89PNG\r\n\x1a\nana", "a second one does not take its place");
        for x in [a, b] {
            std::fs::remove_file(x.path).unwrap();
        }
        assert!(keep(b"hello", None).is_err());
    }

    #[test]
    fn dropped_files_but_not_folders() {
        let dir = std::env::temp_dir().join(format!("ttuyrmsh-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (txt, png) = (dir.join("ana.txt"), dir.join("bia.png"));
        std::fs::write(&txt, "oi").unwrap();
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nbia").unwrap();
        let got = drop_files(vec![txt, "media://localhost/x".into(), png]).unwrap();
        assert_eq!(got.iter().map(|a| (a.name.as_str(), a.image, a.src.is_some())).collect::<Vec<_>>(), [("ana.txt", false, false), ("bia.png", true, true)]);
        std::fs::remove_file(&got[1].path).unwrap();
        assert!(drop_files(vec![dir.clone()]).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
