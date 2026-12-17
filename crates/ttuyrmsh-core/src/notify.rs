//! Desktop notifications (both front-ends): through `notify-send`, toasts
//! on Windows.

/// "who — title", and the text; never waits for it.
pub fn desktop_notify(title: &str, who: &str, text: &str) {
    let summary = if who == title || who.is_empty() { title.to_string() } else { format!("{who} — {title}") };
    show(summary, text.to_string());
}

#[cfg(not(windows))]
fn show(summary: String, text: String) {
    use std::process::{Command, Stdio};
    let _ = Command::new("notify-send")
        .args(["--app-name=ttuyrmsh", "--icon=mail-message-new"])
        .arg(summary)
        .arg(text)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Windows shows toasts only of apps it knows (a Start menu shortcut with
/// an id): until there is an installer, they go out as PowerShell's.
#[cfg(windows)]
fn show(summary: String, text: String) {
    use tauri_winrt_notification::Toast;
    std::thread::spawn(move || {
        let _ = Toast::new(Toast::POWERSHELL_APP_ID).title(&summary).text1(&text).show();
    });
}
