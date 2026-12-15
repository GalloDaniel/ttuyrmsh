//! AI help through Claude Code (`claude -p`, the user's own login), as the
//! TUI's: a summary of the chat, kept as a private line (only here, in the
//! cache, which the TUI shows too), and rewrites of the composer.

use serde::Serialize;
use tauri::{AppHandle, Manager};
use ttuyrmsh_core::ai::{self, Rewrite, Span};
use ttuyrmsh_core::{html, tomd};

use crate::live::err;
use crate::App;

#[derive(Serialize)]
pub struct PrivateRow {
    id: i64,
    ts: i64,
    /// "me", "claude" or "draft"
    role: String,
    html: String,
    /// as written (a draft goes to the composer from it)
    markdown: String,
}

fn private_row(p: ttuyrmsh_core::cache::Private) -> PrivateRow {
    PrivateRow { html: crate::sanitize(&html::from_markdown(&p.text)), id: p.id, ts: p.ts, role: p.role, markdown: p.text }
}

/// The chat's private lines: summaries, the TUI's talkback and drafts.
#[tauri::command]
pub fn privates(h: AppHandle, conv: String) -> Result<Vec<PrivateRow>, String> {
    let app = h.state::<App>();
    Ok(app.cache.privates(&conv).map_err(err)?.into_iter().map(private_row).collect())
}

#[tauri::command]
pub fn remove_private(h: AppHandle, id: i64) -> Result<(), String> {
    h.state::<App>().cache.remove_private(id).map_err(err)
}

/// A summary of the chat's latest messages (`span`: "", "50", "6h", "3d"),
/// from what this computer has; kept as a private line.
#[tauri::command]
pub async fn summarize(h: AppHandle, conv: String, span: Option<String>) -> Result<PrivateRow, String> {
    let app = h.state::<App>();
    let span = Span::parse(span.as_deref().unwrap_or("")).ok_or("a span is 50, 6h or 3d")?;
    let mut all = app.cache.messages_before(&conv, None, ai::SUMMARY_MAX as u32).map_err(err)?;
    all.retain(|m| m.is_chat());
    let msgs = span.pick(&all, |m| m.time(), chrono::Utc::now());
    if msgs.is_empty() {
        return Err("nothing to summarize in that span".into());
    }
    let (transcript, title) = {
        let names = app.names.read().map_err(|_| "names")?;
        let lines = msgs.iter().map(|m| {
            let who = m.sender_mri().and_then(|s| names.get(s)).map(str::to_string).or_else(|| m.imdisplayname.clone()).unwrap_or_default();
            let when = m
                .time()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
                .unwrap_or_default();
            let body = m.card_html().or_else(|| m.content.clone()).unwrap_or_default();
            (when, who, html::to_plain(&body))
        });
        let transcript = ai::transcript(lines);
        let title = app.cache.conversations(5000).ok().and_then(|cs| cs.into_iter().find(|c| c.id == conv)).map(|c| c.title(&app.me, &names)).unwrap_or_default();
        (transcript, title)
    };
    let mut what = span.label(msgs.len());
    let answer = ai::ask(&ai::summary_prompt(&title, &transcript), &ai::Ask::default()).await.map_err(err)?;
    what.replace_range(..1, "T");
    let p = app.cache.add_private(&conv, "claude", &format!("**Summary: {what}**\n\n{}", answer.text)).map_err(err)?;
    Ok(private_row(p))
}

/// (key, label) of the composer's rewrites.
#[tauri::command]
pub fn rewrites() -> Vec<(usize, &'static str)> {
    Rewrite::ALL.iter().enumerate().map(|(i, r)| (i, r.label())).collect()
}

/// The composer's HTML rewritten (`how`: a key from `rewrites`), as HTML
/// for the composer.
#[tauri::command]
pub async fn rewrite(html_in: String, how: usize) -> Result<String, String> {
    let how = *Rewrite::ALL.get(how).ok_or("no such rewrite")?;
    let draft = tomd::to_markdown(&crate::live::outgoing(&html_in)).text;
    if draft.trim().is_empty() {
        return Err("write something first".into());
    }
    let answer = ai::ask(&how.prompt(&draft), &ai::Ask::default()).await.map_err(err)?;
    if answer.text.trim().is_empty() {
        return Err("Claude gave nothing back".into());
    }
    Ok(crate::live::outgoing(&html::from_markdown(&answer.text)))
}
