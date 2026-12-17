//! Handing things to the desktop: a link to the browser, a file to its
//! viewer. `xdg-open` on Linux, the shell on Windows.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};

/// A link, in the system's browser (or mail program).
pub fn open_url(url: &str) -> Result<()> {
    // Windows' shell runs whatever it is given a path to: only links
    #[cfg(windows)]
    if !is_link(url) {
        anyhow::bail!("not a link: {url}");
    }
    open(url)
}

/// A file, in the system's viewer. On Windows "opening" a program or a
/// script runs it, so only documents open; the rest is shown in its folder.
pub fn open_file(path: &Path) -> Result<()> {
    #[cfg(windows)]
    if !is_document(path) {
        use std::os::windows::process::CommandExt;
        // a Windows path has no quotes in it
        Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn().context("opening the folder")?;
        return Ok(());
    }
    open(&path.to_string_lossy())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_link(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|s| u.starts_with(s))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_document(path: &Path) -> bool {
    const KNOWN: &[&str] = &[
        "pdf", "txt", "md", "csv", "json", "log", "rtf", "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "mp3", "m4a", "wav", "ogg",
        "mp4", "mov", "webm", "mkv", "avi", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "zip",
    ];
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| KNOWN.contains(&e.to_ascii_lowercase().as_str()))
}

#[cfg(not(windows))]
fn open(target: &str) -> Result<()> {
    use std::process::Stdio;
    Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("running xdg-open")?;
    Ok(())
}

#[cfg(windows)]
fn open(target: &str) -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(target));
    // SAFETY: both strings end in NUL and outlive the call; the rest may be null
    let code = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    // "greater than 32" is how it says it worked
    anyhow::ensure!(code as usize > 32, "Windows could not open {target} ({})", code as usize);
    Ok(())
}

/// `cmd` without a console window of its own (the GUI has none to share).
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_do_not_open() {
        assert!(is_document(Path::new("a/Relatório.PDF")) && is_document(Path::new("foto.jpeg")));
        for p in ["a.exe", "a.pdf.exe", "a.bat", "a.js", "a.lnk", "a.hta", "a.url", "a"] {
            assert!(!is_document(Path::new(p)), "{p}");
        }
        assert!(is_link("HTTPS://example.com") && is_link("mailto:ana@example.com"));
        for u in ["C:\\a.exe", "file:///c:/a.exe", "\\\\host\\a.exe", "ms-msdt:/id"] {
            assert!(!is_link(u), "{u}");
        }
    }
}
