//! ✦ The talkback (like a singer's talkback button: the voice goes to the
//! crew, not the speakers): a mode of the message box that talks to Claude
//! about the open chat, never to the chat. Claude's lines and yours show
//! inside the conversation as private lines, kept only in the cache; a
//! reply Claude proposes waits there until you use it. Also: summaries of a
//! chat and rewrites of the message box, through `claude -p`.

use super::*;
use crate::ai;
use ttuyrmsh_core::cache::Private;

#[derive(Default)]
pub(super) struct Talkback {
    /// the message box talks to Claude
    pub(super) on: bool,
    /// each chat's private lines, as messages for the bubbles
    pub(super) lines: HashMap<String, Vec<Message>>,
    /// F4: private lines out of sight
    pub(super) hidden: bool,
    /// chats with private lines: (a talkback, a draft)
    pub(super) marks: HashMap<String, (bool, bool)>,
    /// chats Claude is answering about
    pub(super) busy: HashSet<String>,
}

/// A private line as a message: its time is its id, so it sits in place
/// among the chat's messages (whose ids are their times too).
fn as_message(p: &Private, me: &str) -> Message {
    let time = chrono::DateTime::from_timestamp_millis(p.ts).map(|t| t.to_rfc3339()).unwrap_or_default();
    serde_json::from_value(json!({
        "id": p.ts.to_string(),
        "clientmessageid": format!("private-{}", p.id),
        "messagetype": bubbles::PRIVATE_TYPE,
        "content": html::from_markdown(&p.text),
        "from": format!("https://notifications.skype.net/v1/users/ME/contacts/{me}"),
        "originalarrivaltime": time,
        "composetime": time,
        "properties": { "role": p.role, "private_id": p.id, "markdown": p.text },
    }))
    .expect("a private line is a message")
}

/// The meta keys of a chat's talkback.
fn session_key(conv: &str) -> String {
    format!("talkback_session:{conv}")
}

fn dir_key(conv: &str) -> String {
    format!("talkback_dir:{conv}")
}

/// A random UUID (v4 layout), for a new Claude Code session.
fn new_uuid() -> String {
    use std::hash::{BuildHasher, Hasher};
    let s = std::collections::hash_map::RandomState::new();
    let mut a = s.build_hasher();
    a.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let mut b = s.build_hasher();
    b.write_u64(a.finish());
    let h = format!("{:016x}{:016x}", a.finish(), b.finish());
    format!("{}-{}-4{}-a{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

impl App {
    /// Chat `conv`'s private lines from the cache, and every chat's marks.
    pub(super) fn load_privates(&mut self, conv: &str) {
        let Some(cache) = self.backend.cache.clone() else { return };
        let lines: Vec<Message> = cache.privates(conv).unwrap_or_default().iter().map(|p| as_message(p, &self.me)).collect();
        if lines.is_empty() {
            self.talkback.lines.remove(conv);
        } else {
            self.talkback.lines.insert(conv.to_string(), lines);
        }
        self.talkback.marks = cache.private_marks().unwrap_or_default();
    }

    /// Each sync tick: drafts an agent saved through `ttuyrmsh mcp`.
    pub(super) fn talkback_tick(&mut self) {
        if let Some(open) = self.open.clone().filter(|c| !is_panel(c)) {
            self.load_privates(&open);
        } else if let Some(cache) = &self.backend.cache {
            self.talkback.marks = cache.private_marks().unwrap_or_default();
        }
    }

    /// The chat's messages with its private lines among them (unless F4
    /// hid them).
    pub(super) fn with_privates<'a>(&'a self, conv: &str, history: &'a [Message]) -> std::borrow::Cow<'a, [Message]> {
        let talk = self.talkback.lines.get(conv).filter(|l| !l.is_empty() && !self.talkback.hidden);
        // what waits in Teams' scheduled send: at the end, never hidden
        let waiting = self.scheduled_lines(conv);
        if talk.is_none() && waiting.is_empty() {
            return std::borrow::Cow::Borrowed(history);
        }
        let mut all: Vec<Message> = history.iter().chain(talk.into_iter().flatten()).cloned().chain(waiting).collect();
        all.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        std::borrow::Cow::Owned(all)
    }

    /// The private line selected, if the selection is one.
    pub(super) fn selected_private(&self) -> Option<Message> {
        let key = self.selected_msg.as_ref()?;
        let conv = self.open.as_ref()?;
        let talk = self.talkback.lines.get(conv).into_iter().flatten().cloned();
        talk.chain(self.scheduled_lines(conv)).find(|m| &bubbles::key(m) == key)
    }

    /// Ctrl+T in the message box: talk to Claude / to the chat.
    pub(super) fn toggle_talkback(&mut self) {
        if self.open.as_deref().is_none_or(is_panel) || self.editing.is_some() {
            return;
        }
        self.talkback.on = !self.talkback.on;
        self.reply_to = None;
        // what was being typed to the chat is not a talkback: no "typing…"
        if self.talkback.on {
            if let Some((conv, _)) = self.my_typing.take() {
                self.send_typing(conv, false);
            }
        }
        self.status = if self.talkback.on { "✦ talking to Claude: only you see this (Ctrl+T back to the chat)".into() } else { "back to the chat".into() };
    }

    /// The draft as Markdown (for Claude), and whether there is one.
    fn draft_markdown(&self) -> Option<String> {
        if self.compose.d.is_blank() {
            return None;
        }
        let (body, _) = self.compose.d.to_html();
        Some(ttuyrmsh_core::tomd::to_markdown(&body).text.trim().to_string()).filter(|t| !t.is_empty())
    }

    /// Enter in talkback mode: your line, then Claude's answer.
    pub(super) fn send_talkback(&mut self) {
        let Some(conv) = self.open.clone().filter(|c| !is_panel(c)) else { return };
        let Some(text) = self.draft_markdown() else { return };
        let Some(cache) = self.backend.cache.clone() else {
            self.status = "the talkback needs the cache".into();
            return;
        };
        // its own commands
        if let Some(path) = text.strip_prefix("/dir") {
            let path = path.trim();
            let dir = std::path::PathBuf::from(shellexpand_home(path));
            if path.is_empty() || !dir.is_dir() {
                self.status = format!("/dir: no folder {path}");
                return;
            }
            let _ = cache.set_meta(&dir_key(&conv), &dir.display().to_string());
            self.clear_input();
            self.status = format!("this chat's talkback runs in {}", dir.display());
            return;
        }
        if let Some(span) = text.trim().strip_prefix("/summary") {
            let Some(span) = ai::Span::parse(span) else {
                self.status = "/summary, /summary 50 (messages), /summary 6h or /summary 3d".into();
                return;
            };
            self.clear_input();
            return self.summarize(&conv, span);
        }
        if text.trim() == "/new" {
            let _ = cache.set_meta(&session_key(&conv), "");
            self.clear_input();
            self.status = "the next talkback starts a new Claude conversation".into();
            return;
        }
        if self.talkback.busy.contains(&conv) {
            self.status = "Claude is still answering".into();
            return;
        }
        if let Err(e) = cache.add_private(&conv, "me", &text) {
            self.status = format!("talkback: {e:#}");
            return;
        }
        self.clear_input();
        self.load_privates(&conv);
        self.scroll = 0;
        let title = self.conv(&conv).map(|c| self.title(c)).unwrap_or_default();
        let system = format!(
            "You are {name}'s private assistant inside ttuyrmsh, a terminal client for Microsoft Teams. This conversation is about the Teams chat \"{title}\" (chat id {conv}). Read it with the ttuyrmsh tools (read_chat, search_messages) when you need it. Nothing you write is sent to Teams: only {name} sends. When you propose a reply for the chat, write it once between <reply> and </reply>, in Markdown, ready to send as {name}.",
            name = self.display_name
        );
        let session = cache.meta(&session_key(&conv)).ok().flatten().filter(|s| !s.is_empty());
        let dir = cache.meta(&dir_key(&conv)).ok().flatten().map(std::path::PathBuf::from).filter(|d| d.is_dir());
        self.talkback.busy.insert(conv.clone());
        self.status = "✦ Claude is reading…".into();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = async {
                let mcp = ai::mcp_config(&ttuyrmsh_core::session::config_dir()?)?;
                let (id, resume) = match session {
                    Some(id) => (id, true),
                    None => (new_uuid(), false),
                };
                let ask = ai::Ask { session: Some((id.clone(), resume)), dir: dir.or_else(|| std::env::current_dir().ok()), system: Some(system), mcp: Some(mcp) };
                let answer = ai::ask(&text, &ask).await?;
                let _ = cache.set_meta(&session_key(&conv), answer.session.as_deref().unwrap_or(&id));
                let (said, reply) = ai::split_reply(&answer.text);
                if !said.is_empty() {
                    cache.add_private(&conv, "claude", &said)?;
                }
                if let Some(r) = reply {
                    cache.add_private(&conv, "draft", &r)?;
                }
                anyhow::Ok(())
            }
            .await;
            let _ = tx.send(Msg::Private(conv, res.map(|_| "✦ Claude answered".to_string())));
        });
    }

    /// A summary of the chat's latest messages (what `span` covers, from
    /// what this computer has), as a private line.
    pub(super) fn summarize(&mut self, conv: &str, span: ai::Span) {
        let Some(cache) = self.backend.cache.clone() else {
            self.status = "summaries need the cache".into();
            return;
        };
        // the cache's, then what came since
        let mut all: Vec<Message> = cache.messages_before(conv, None, ai::SUMMARY_MAX as u32).unwrap_or_default();
        let newest = all.last().map_or(0, |m| m.sort_key().0);
        all.extend(self.history.get(conv).into_iter().flatten().filter(|m| m.sort_key().0 > newest).cloned());
        all.retain(|m| m.is_chat());
        let msgs = span.pick(&all, |m| m.time(), chrono::Utc::now());
        if msgs.is_empty() {
            self.status = "nothing to summarize in that span".into();
            return;
        }
        let transcript = ai::transcript(msgs.iter().map(|m| {
            let who = if m.sender_mri() == Some(self.me.as_str()) { self.display_name.clone() } else { self.sender_name(m) };
            let body = m.card_html().or_else(|| m.content.clone()).unwrap_or_default();
            (crate::util::dated_time(m.time()), who, html::to_plain(&body))
        }));
        let title = self.conv(conv).map(|c| self.title(c)).unwrap_or_default();
        let what = span.label(msgs.len());
        let conv = conv.to_string();
        self.talkback.busy.insert(conv.clone());
        self.status = format!("✦ Claude is summarizing {what}…");
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = async {
                let answer = ai::ask(&ai::summary_prompt(&title, &transcript), &ai::Ask::default()).await?;
                let mut what = what;
                what.replace_range(..1, "T");
                cache.add_private(&conv, "claude", &format!("**Summary: {what}**\n\n{}", answer.text))?;
                anyhow::Ok(())
            }
            .await;
            let _ = tx.send(Msg::Private(conv, res.map(|_| "✦ summary ready (F4 hides private lines)".to_string())));
        });
    }

    pub(super) fn private_done(&mut self, conv: String, res: Result<String>) {
        self.talkback.busy.remove(&conv);
        self.load_privates(&conv);
        self.status = match res {
            Ok(s) => s,
            Err(e) => format!("✦ {e:#}"),
        };
    }

    /// Alt+R: the rewrites, in a menu over the box.
    pub(super) fn rewrite(&mut self, how: ai::Rewrite) {
        let Some(draft) = self.draft_markdown() else {
            self.status = "write something first".into();
            return;
        };
        self.status = format!("✦ {}…", how.label());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = ai::ask(&how.prompt(&draft), &ai::Ask::default()).await.map(|a| a.text);
            let _ = tx.send(Msg::Rewritten(res));
        });
    }

    /// The rewrite replaces the draft (Ctrl+Z brings it back).
    pub(super) fn rewritten(&mut self, res: Result<String>) {
        match res {
            Ok(text) if !text.trim().is_empty() => {
                self.put_markdown_in_box(&text);
                self.status = "✦ rewritten · Ctrl+Z undoes it".into();
            }
            Ok(_) => self.status = "✦ Claude gave nothing back".into(),
            Err(e) => self.status = format!("✦ {e:#}"),
        }
    }

    fn put_markdown_in_box(&mut self, text: &str) {
        let (d, _) = ttuyrmsh_core::draft::Draft::from_html(&html::from_markdown(text), &[]);
        self.formatting = self.formatting || d.line_count() > 1;
        self.compose.replace(d);
    }

    /// Keys on a selected private line: nothing reaches Teams from here.
    pub(super) fn key_private(&mut self, k: KeyEvent, m: Message) {
        let id = m.properties.get("private_id").and_then(|v| v.as_i64());
        let text = m.properties.get("markdown").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let role = m.properties.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let draft = role == "draft";
        // a message waiting in Teams' scheduled send
        if role == "scheduled" {
            let sid = m.properties.get("scheduled_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            match k.code {
                KeyCode::Delete | KeyCode::Char('d') | KeyCode::Backspace => {
                    self.move_message_selection(-1);
                    return self.cancel_scheduled(sid);
                }
                KeyCode::Up | KeyCode::Char('k') => return self.move_message_selection(-1),
                KeyCode::Down | KeyCode::Char('j') => return self.move_message_selection(1),
                KeyCode::Esc => {
                    self.selected_msg = None;
                    self.focus = Focus::Input;
                    return;
                }
                KeyCode::Char('y') => {
                    self.status = match crate::util::copy_to_clipboard(&text) {
                        Ok(_) => "copied".into(),
                        Err(e) => format!("could not copy: {e:#}"),
                    };
                    return;
                }
                _ => {
                    self.status = "⏱ waiting to be sent by Teams: Delete cancels it · y copies".into();
                    return;
                }
            }
        }
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.move_message_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_message_selection(1),
            KeyCode::Esc => {
                self.selected_msg = None;
                self.focus = Focus::Input;
            }
            KeyCode::Char('y') => {
                self.status = match crate::util::copy_to_clipboard(&text) {
                    Ok(_) => "copied".into(),
                    Err(e) => format!("could not copy: {e:#}"),
                };
            }
            // use it: into the message box, to the chat, to edit and send
            KeyCode::Enter if draft => {
                if let (Some(cache), Some(id)) = (&self.backend.cache, id) {
                    let _ = cache.remove_private(id);
                }
                self.talkback.on = false;
                self.put_markdown_in_box(&text);
                if let Some(open) = self.open.clone() {
                    self.load_privates(&open);
                }
                self.selected_msg = None;
                self.focus = Focus::Input;
                self.status = "the reply is in the box: edit it, Enter sends it to the chat".into();
            }
            KeyCode::Delete | KeyCode::Char('d') | KeyCode::Backspace => {
                if let (Some(cache), Some(id)) = (&self.backend.cache, id) {
                    let _ = cache.remove_private(id);
                }
                if let Some(open) = self.open.clone() {
                    self.load_privates(&open);
                }
                self.move_message_selection(-1);
                self.status = "removed (only from here: it was never sent)".into();
            }
            _ => self.status = "a private line: Enter uses a proposed reply · y copies · Delete removes".into(),
        }
    }
}

/// "~/x" as your home's x.
fn shellexpand_home(p: &str) -> String {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => std::path::Path::new(&home).join(rest).display().to_string(),
        _ => p.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_lines_sit_among_messages() {
        let p = Private { id: 7, conv: "19:a".into(), ts: 1_765_000_000_500, role: "draft".into(), text: "**ok**".into() };
        let m = as_message(&p, "8:orgid:me");
        assert!(bubbles::is_private(&m) && !m.is_chat());
        assert_eq!(m.sort_key().0, 1_765_000_000_500);
        assert_eq!(m.properties["role"], "draft");
        assert!(m.content.as_deref().unwrap().contains("<strong>ok</strong>"));
        let u = new_uuid();
        assert_eq!((u.len(), &u[14..15], &u[19..20]), (36, "4", "a"));
    }
}
