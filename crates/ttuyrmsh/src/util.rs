//! Formatting and desktop helpers shared by the CLI and the TUI.

use std::process::{Command, Stdio};

use ttuyrmsh_core::chatsvc::ConversationKind;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

fn local(iso: &str) -> Option<chrono::DateTime<chrono::Local>> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|t| t.with_timezone(&chrono::Local))
}

/// "11/12 14:29"
pub fn short_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else { return String::new() };
    match local(iso) {
        Some(t) => t.format("%d/%m %H:%M").to_string(),
        None => iso.chars().take(16).collect(),
    }
}

/// "11/12/25 14:29": with the year, for search results.
pub fn dated_time(iso: Option<&str>) -> String {
    iso.and_then(local).map(|t| t.format("%d/%m/%y %H:%M").to_string()).unwrap_or_default()
}

/// "14:29" today, "11/12" otherwise.
pub fn compact_time(iso: Option<&str>) -> String {
    let Some(t) = iso.and_then(local) else { return String::new() };
    if t.date_naive() == chrono::Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%d/%m").to_string()
    }
}

/// "14:29", whatever the day (the day separators say it).
pub fn clock_time(iso: Option<&str>) -> String {
    iso.and_then(local).map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

/// The local day of a message's time.
pub fn day_of(iso: Option<&str>) -> Option<chrono::NaiveDate> {
    iso.and_then(local).map(|t| t.date_naive())
}

/// A day as Teams names it between messages: "Today", "Yesterday", the
/// weekday within the week, else "Friday, 12 December" (and the year when
/// not this one).
pub fn day_label(day: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    let ago = (today - day).num_days();
    match ago {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => day.format("%A").to_string(),
        _ if day.year() == today.year() => day.format("%A, %-d %B").to_string(),
        _ => day.format("%A, %-d %B %Y").to_string(),
    }
}

/// "14:29" today, "11/12 14:29" otherwise.
pub fn message_time(iso: Option<&str>) -> String {
    let Some(t) = iso.and_then(local) else { return String::new() };
    if t.date_naive() == chrono::Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%d/%m %H:%M").to_string()
    }
}

pub fn kind_tag(k: ConversationKind) -> &'static str {
    match k {
        ConversationKind::OneOnOne => "1:1 ",
        ConversationKind::Group => "grp ",
        ConversationKind::Meeting => "meet",
        ConversationKind::Channel => "chan",
        ConversationKind::System => "sys ",
    }
}

pub fn kind_icon(k: ConversationKind) -> char {
    match k {
        ConversationKind::OneOnOne => '@',
        ConversationKind::Group => '#',
        ConversationKind::Meeting => '▶',
        ConversationKind::Channel => '+',
        ConversationKind::System => '*',
    }
}

/// One line, exactly `width` terminal columns (truncated with … or padded).
pub fn fit(s: &str, width: usize) -> String {
    let clean: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let total = UnicodeWidthStr::width(clean.as_str());
    let mut out = String::new();
    let mut used = 0;
    for c in clean.chars() {
        let w = c.width().unwrap_or(0);
        if total > width && used + w + 1 > width {
            if width > 0 {
                out.push('…');
                used += 1;
            }
            break;
        }
        out.push(c);
        used += w;
    }
    out.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
    out
}

/// Greedy word wrap by terminal columns; long words are broken.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let mut line = String::new();
        let mut w = 0;
        for word in raw.split_inclusive(' ') {
            let ww = UnicodeWidthStr::width(word.trim_end());
            if w > 0 && w + ww > width {
                out.push(line.trim_end().to_string());
                line.clear();
                w = 0;
            }
            if ww > width {
                for c in word.chars() {
                    let cw = c.width().unwrap_or(0);
                    if w + cw > width {
                        out.push(std::mem::take(&mut line));
                        w = 0;
                    }
                    line.push(c);
                    w += cw;
                }
            } else {
                line.push_str(word);
                w += UnicodeWidthStr::width(word);
            }
        }
        out.push(line.trim_end().to_string());
    }
    out
}

pub fn desktop_notify(title: &str, who: &str, text: &str) {
    let summary = if who == title {
        title.to_string()
    } else {
        format!("{who} — {title}")
    };
    let _ = Command::new("notify-send")
        .args(["--app-name=ttuyrmsh", "--icon=mail-message-new"])
        .arg(summary)
        .arg(text)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Puts `text` on the system clipboard with the first tool that works.
/// Returns the tool's name. Never blocks the UI for more than ~0.5 s.
///
/// Order: on GNOME, xclip / xsel first: GNOME has no wlr-data-control, so
/// wl-copy falls back to opening an invisible window and waits for it to get
/// focus. Mutter mirrors the X clipboard to Wayland apps anyway. Elsewhere
/// on Wayland, wl-copy first.
pub fn copy_to_clipboard(text: &str) -> anyhow::Result<&'static str> {
    use std::io::Write;
    use std::time::{Duration, Instant};

    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    let gnome = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_ascii_uppercase().contains("GNOME"));
    let wl: (&'static str, &[&str]) = ("wl-copy", &[]);
    let x: [(&'static str, &[&str]); 2] = [
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    let mut tools: Vec<(&'static str, &[&str])> = Vec::new();
    if wayland && !(gnome && x11) {
        tools.push(wl);
    }
    if x11 {
        tools.extend(x);
    }
    if wayland && gnome && x11 {
        tools.push(wl);
    }

    for (tool, args) in tools {
        let Ok(mut child) = Command::new(tool)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes())?;
        } // stdin closes here: the tool has its input
        // These tools fork to keep serving the clipboard and the parent
        // exits right away. One still running after this is waiting on
        // something (e.g. focus): reap it in the background, don't freeze.
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match child.try_wait()? {
                Some(status) if status.success() => return Ok(tool),
                Some(_) => break, // failed: try the next tool
                None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                None => {
                    std::thread::spawn(move || child.wait());
                    return Ok(tool);
                }
            }
        }
    }
    anyhow::bail!("no clipboard tool worked (install xclip or wl-clipboard)")
}

/// The image on the clipboard, as PNG bytes. On WSL from Windows'
/// clipboard (through PowerShell, base64 so the bytes survive the pipe),
/// else wl-paste or xclip.
pub fn clipboard_image() -> anyhow::Result<Vec<u8>> {
    use base64::Engine;
    let wsl = std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|r| r.to_ascii_lowercase().contains("microsoft"));
    if wsl {
        let script = "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; \
            $i = [Windows.Forms.Clipboard]::GetImage(); \
            if ($i) { $m = New-Object IO.MemoryStream; $i.Save($m, [Drawing.Imaging.ImageFormat]::Png); [Convert]::ToBase64String($m.ToArray()) }";
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()?;
        let text: String = String::from_utf8_lossy(&out.stdout).split_whitespace().collect();
        if text.is_empty() {
            anyhow::bail!("no image on the clipboard");
        }
        return Ok(base64::engine::general_purpose::STANDARD.decode(text)?);
    }
    let tools: [(&str, &[&str]); 2] = [
        ("wl-paste", &["--no-newline", "--type", "image/png"]),
        ("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]),
    ];
    for (tool, args) in tools {
        if let Ok(out) = Command::new(tool).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output() {
            if out.status.success() && ttuyrmsh_core::upload::image_kind(&out.stdout).is_some() {
                return Ok(out.stdout);
            }
        }
    }
    anyhow::bail!("no image on the clipboard (or no wl-paste/xclip)")
}

/// Pasted text that is only paths of files (what dropping files on the
/// terminal pastes): those files, each with whether it is an image.
/// Quotes, `file://` and Windows paths (C:\… as /mnt/c/…) are understood.
pub fn pasted_files(text: &str) -> Option<Vec<(std::path::PathBuf, bool)>> {
    let mut paths = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (word, after) = match rest.chars().next()? {
            q @ ('"' | '\'') => {
                let end = rest[1..].find(q)? + 1;
                (&rest[1..end], &rest[end + 1..])
            }
            _ => rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len())),
        };
        rest = after.trim_start();
        let mut p = word.strip_prefix("file://").unwrap_or(word).to_string();
        let b = p.as_bytes();
        if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
            p = format!("/mnt/{}/{}", (b[0] as char).to_ascii_lowercase(), p[3..].replace('\\', "/"));
        }
        let path = std::path::PathBuf::from(p);
        if !path.is_file() {
            return None;
        }
        let head = {
            use std::io::Read;
            let mut h = [0u8; 16];
            let n = std::fs::File::open(&path).and_then(|mut f| f.read(&mut h)).ok()?;
            h[..n].to_vec()
        };
        let image = ttuyrmsh_core::upload::image_kind(&head).is_some();
        paths.push((path, image));
    }
    (!paths.is_empty()).then_some(paths)
}

/// The system's file chooser, for files to attach: Windows' own on WSL,
/// else zenity or kdialog. `None`: cancelled. Each path with whether it
/// is an image.
pub fn choose_files() -> anyhow::Result<Option<Vec<(std::path::PathBuf, bool)>>> {
    use std::process::Command;
    let wsl = std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|r| r.to_ascii_lowercase().contains("microsoft"));
    let out = if wsl {
        let script = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Multiselect = $true; $d.Title = 'Attach files'; if ($d.ShowDialog() -eq 'OK') { $d.FileNames | ForEach-Object { '\"' + $_ + '\"' } }";
        Command::new("powershell.exe").args(["-NoProfile", "-STA", "-Command", script]).output()
    } else {
        Command::new("zenity")
            .args(["--file-selection", "--multiple", "--separator=\n", "--title=Attach files"])
            .output()
            .or_else(|_| Command::new("kdialog").args(["--getopenfilename", "--multiple", "--separate-output", "."]).output())
    }
    .map_err(|_| anyhow::anyhow!("no file chooser found (install zenity or kdialog), or drop the files on the terminal"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<String> = text.lines().map(|l| l.trim().trim_matches('"').to_string()).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return Ok(None);
    }
    // quoted, so pasted_files reads paths with spaces (and C:\ paths)
    let quoted: Vec<String> = lines.iter().map(|l| format!("\"{l}\"")).collect();
    pasted_files(&quoted.join(" ")).map(Some).ok_or_else(|| anyhow::anyhow!("those files cannot be read"))
}

pub fn open_url(url: &str) {
    let _ = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Resident memory of this process and its peak, in KiB, from
/// /proc/self/status (Linux only).
pub fn rss_kib() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let field = |name: &str| -> Option<u64> {
        let line = status.lines().find(|l| l.starts_with(name))?;
        line[name.len()..].trim().trim_end_matches("kB").trim().parse().ok()
    };
    Some((field("VmRSS:")?, field("VmHWM:")?))
}

/// "12.3 MB" from KiB.
pub fn mib(kib: u64) -> String {
    format!("{:.1} MB", kib as f64 / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_and_wrap() {
        assert_eq!(fit("abc", 5), "abc  ");
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit("a\rb", 3), "a b");
        assert_eq!(wrap("aa bb cc", 5), vec!["aa bb", "cc"]);
        assert_eq!(wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
        assert_eq!(wrap("a\n\nb", 10), vec!["a", "", "b"]);
    }

    #[test]
    fn pasted_paths() {
        let dir = std::env::temp_dir().join(format!("ttuyrmsh-paste-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a b.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\n0000").unwrap();
        let txt = dir.join("c.txt");
        std::fs::write(&txt, b"hello").unwrap();
        let p = png.display().to_string();
        assert_eq!(pasted_files(&format!("'{p}'  \"{p}\"")), Some(vec![(png.clone(), true), (png.clone(), true)]));
        assert_eq!(pasted_files(&format!("file://{}", dir.join("missing.png").display())), None);
        assert_eq!(pasted_files(&txt.display().to_string()), Some(vec![(txt.clone(), false)]));
        assert_eq!(pasted_files(&format!("{} and more", txt.display())), None);
        assert_eq!(pasted_files(&dir.display().to_string()), None);
        assert_eq!(pasted_files("just some text"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
