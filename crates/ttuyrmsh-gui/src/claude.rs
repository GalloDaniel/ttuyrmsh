//! AI help through Claude Code (`claude -p`, the user's own login), as the
//! TUI's: a summary of the chat, kept as a private line (only here, in the
//! cache, which the TUI shows too), rewrites of the composer, and frames:
//! a conversation with Claude about some of the chat's messages, never
//! sent to it.

use serde::Serialize;
use tauri::{AppHandle, Manager};
use std::path::PathBuf;
use ttuyrmsh_core::ai::{self, Rewrite, Span, Talk};
use ttuyrmsh_core::cache::Frame;
use ttuyrmsh_core::chatsvc::Message;
use ttuyrmsh_core::{html, tomd};

use crate::live::err;
use crate::App;

#[derive(Serialize)]
pub struct PrivateRow {
    id: i64,
    ts: i64,
    /// "me", "claude" or "draft"
    role: String,
    /// its frame, if any
    frame: Option<i64>,
    html: String,
    /// as written (a draft goes to the composer from it)
    markdown: String,
}

fn private_row(p: ttuyrmsh_core::cache::Private) -> PrivateRow {
    PrivateRow { html: crate::sanitize(&html::from_markdown(&p.text)), id: p.id, ts: p.ts, role: p.role, frame: p.frame, markdown: p.text }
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
        (transcript(msgs, &names), title(&app, &conv, &names))
    };
    let mut what = span.label(msgs.len());
    let answer = ai::ask(&ai::summary_prompt(&title, &transcript), &ai::Ask::default()).await.map_err(err)?;
    what.replace_range(..1, "T");
    let p = app.cache.add_private(&conv, "claude", &format!("**Summary: {what}**\n\n{}", answer.text)).map_err(err)?;
    Ok(private_row(p))
}

/// The chat's title for Claude: without your nicknames, which could end up
/// in a draft you send.
fn title(app: &App, conv: &str, names: &ttuyrmsh_core::profiles::Names) -> String {
    app.cache.conversations(5000).ok().and_then(|cs| cs.into_iter().find(|c| c.id == conv)).map(|c| c.real_title(&app.me, names)).unwrap_or_default()
}

/// "[time] Name: text" lines of `msgs`, with people's own names.
fn transcript(msgs: &[Message], names: &ttuyrmsh_core::profiles::Names) -> String {
    ai::transcript(msgs.iter().map(|m| {
        let who = m.sender_mri().and_then(|s| names.real(s)).map(str::to_string).or_else(|| m.imdisplayname.clone()).unwrap_or_default();
        let when = m
            .time()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
            .unwrap_or_default();
        let body = m.card_html().or_else(|| m.content.clone()).unwrap_or_default();
        (when, who, html::to_plain(&body))
    }))
}

/// The chat's frames: conversations with Claude about some of its messages.
#[tauri::command]
pub fn frames(h: AppHandle, conv: String) -> Result<Vec<Frame>, String> {
    h.state::<App>().cache.frames(&conv).map_err(err)
}

/// A new frame around message `msg` alone (you pull it wider).
#[tauri::command]
pub fn frame_open(h: AppHandle, conv: String, msg: u64) -> Result<Frame, String> {
    h.state::<App>().cache.open_frame(&conv, msg).map_err(err)
}

/// The messages frame `id` takes in.
#[tauri::command]
pub fn frame_span(h: AppHandle, id: i64, first: u64, last: u64) -> Result<(), String> {
    h.state::<App>().cache.set_frame_span(id, first, last).map_err(err)
}

/// Closes frame `id`, its conversation with it.
#[tauri::command]
pub fn frame_close(h: AppHandle, id: i64) -> Result<(), String> {
    ai::stop(&ai::frame_tag(id));
    h.state::<App>().cache.close_frame(id).map_err(err)
}

/// Ends all of chat `conv`'s conversations with Claude (stopping what
/// still runs): its mark leaves the chat list.
#[tauri::command]
pub fn claude_end(h: AppHandle, conv: String) -> Result<(), String> {
    for id in h.state::<App>().cache.end_claude(&conv).map_err(err)? {
        ai::stop(&ai::frame_tag(id));
    }
    Ok(())
}

/// Stops Claude answering in frame `id`: whether it was.
#[tauri::command]
pub fn frame_stop(id: i64) -> bool {
    ai::stop(&ai::frame_tag(id))
}

/// What Claude did so far, answering in frame `id`.
#[tauri::command]
pub fn frame_progress(id: i64) -> Vec<ai::Step> {
    ai::progress(&ai::frame_tag(id))
}

/// What a frame's line did: "say" (your line, kept: now ask for the
/// answer), or a note ("dir", "dirall", "new").
#[derive(Serialize)]
pub struct Said {
    kind: &'static str,
    row: Option<PrivateRow>,
    note: Option<String>,
}

/// A line in frame `id`: its own commands (`/dir`, `/dir all`, `/new`), or
/// your line to Claude, kept in the frame.
#[tauri::command]
pub fn frame_say(h: AppHandle, id: i64, text: String) -> Result<Said, String> {
    let app = h.state::<App>();
    let frame = app.cache.frame(id).map_err(err)?.ok_or("that conversation with Claude was closed")?;
    let said = |kind, row, note: Option<String>| Ok(Said { kind, row, note });
    match Talk::parse(&text).map_err(err)? {
        Talk::Dir(dir) => {
            app.cache.set_meta(&ai::dir_key(&frame.conv), &dir.display().to_string()).map_err(err)?;
            said("dir", None, Some(dir.display().to_string()))
        }
        Talk::DirAll(dir) => {
            app.cache.set_meta(&ai::dir_key("*"), &dir.display().to_string()).map_err(err)?;
            said("dirall", None, Some(dir.display().to_string()))
        }
        Talk::New => {
            app.cache.set_frame_session(id, "", "").map_err(err)?;
            said("new", None, None)
        }
        Talk::Summary(_) | Talk::Say => said("say", Some(private_row(app.cache.add_frame_line(&frame, "me", text.trim()).map_err(err)?)), None),
    }
}

/// Claude's answer to your last line in frame `id`: the chat's private
/// lines after it.
#[tauri::command]
pub async fn frame_answer(h: AppHandle, id: i64, text: String) -> Result<Vec<PrivateRow>, String> {
    let app = h.state::<App>();
    let frame = app.cache.frame(id).map_err(err)?.ok_or("that conversation with Claude was closed")?;
    // the framed messages, as Claude reads them
    let mut msgs = app.cache.messages_after(&frame.conv, frame.first.saturating_sub(1), 400).map_err(err)?;
    msgs.retain(|m| m.is_chat() && m.sort_key().0 <= frame.last);
    let (system, transcript) = {
        let names = app.names.read().map_err(|_| "names")?;
        let me = names.get(&app.me).map(str::to_string).unwrap_or_else(|| "the user".into());
        (ai::talk_system(&me, &title(&app, &frame.conv, &names), &frame.conv), transcript(&msgs, &names))
    };
    let exe = tui_exe().ok_or("Claude reads the chat through the ttuyrmsh program: put it next to ttuyrmsh-gui or on the PATH")?;
    let mcp = ai::mcp_config(&ttuyrmsh_core::session::config_dir().map_err(err)?, &exe, "talkback-mcp-gui.json").map_err(err)?;
    ai::talk_frame(&app.cache, id, text.trim(), &transcript, system, mcp, std::env::home_dir()).await.map_err(err)?;
    privates(h.clone(), frame.conv)
}

/// The TUI's program (its `mcp` serves the chat to Claude): next to this
/// one, else on the PATH.
fn tui_exe() -> Option<PathBuf> {
    let name = format!("ttuyrmsh{}", std::env::consts::EXE_SUFFIX);
    let here = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(&name)));
    here.into_iter()
        .chain(std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).map(|d| d.join(&name)).collect::<Vec<_>>()))
        .find(|p| p.is_file())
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
    // for the box, not yet to send: code without the marker and no-break spaces
    let html = crate::live::outgoing(&html::from_markdown(&answer.text));
    Ok(ttuyrmsh_core::code::plain_spaces(&ttuyrmsh_core::code::without_markers(&html)))
}
