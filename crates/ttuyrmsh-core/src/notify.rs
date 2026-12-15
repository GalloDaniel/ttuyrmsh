//! Desktop notifications, through `notify-send` (both front-ends).

use std::process::{Command, Stdio};

/// "who — title", and the text; never waits for it.
pub fn desktop_notify(title: &str, who: &str, text: &str) {
    let summary = if who == title || who.is_empty() { title.to_string() } else { format!("{who} — {title}") };
    let _ = Command::new("notify-send")
        .args(["--app-name=ttuyrmsh", "--icon=mail-message-new"])
        .arg(summary)
        .arg(text)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}
