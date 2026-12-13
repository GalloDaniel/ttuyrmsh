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

/// "14:29" today, "11/12" otherwise.
pub fn compact_time(iso: Option<&str>) -> String {
    let Some(t) = iso.and_then(local) else { return String::new() };
    if t.date_naive() == chrono::Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%d/%m").to_string()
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

pub fn open_url(url: &str) {
    let _ = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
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
