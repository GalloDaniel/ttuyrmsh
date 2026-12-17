//! ✦ Claude about a chat, never to it: frames (a conversation with Claude
//! about some of the chat's messages: `t` on a message opens one, `[` and
//! `]` on another pull its edges there, and while one is active the
//! message box talks to it), drawn as a bar along those messages with the
//! frame's lines under them; lines in no frame (summaries, an agent's
//! drafts) at their time. All kept only in the cache; a reply Claude
//! proposes waits until you use it. Also: summaries of a chat and rewrites
//! of the message box, through `claude -p`.

use super::*;
use crate::ai;
use ttuyrmsh_core::cache::{Frame, Private};

#[derive(Default)]
pub(super) struct Talkback {
    /// the frame the message box talks to
    pub(super) active: Option<i64>,
    /// each chat's private lines, as messages for the bubbles
    pub(super) lines: HashMap<String, Vec<Message>>,
    /// each chat's frames
    pub(super) frames: HashMap<String, Vec<Frame>>,
    /// F4: private lines out of sight
    pub(super) hidden: bool,
    /// chats with private lines: (a talkback, a draft)
    pub(super) marks: HashMap<String, (bool, bool)>,
    /// chats Claude is summarizing
    pub(super) busy: HashSet<String>,
    /// frames Claude is answering in
    pub(super) asking: HashSet<i64>,
    /// since when Claude answers in each of them
    pub(super) since: HashMap<i64, std::time::Instant>,
}

/// What Claude is doing in frame `id`, for the box's title: how long, how
/// many steps, the last one ("12s · 3 steps · Read app.rs").
pub(super) fn work_label(id: i64, since: Option<std::time::Instant>) -> String {
    let steps = ai::progress(&ai::frame_tag(id));
    let secs = since.map_or(0, |s| s.elapsed().as_secs());
    let time = if secs < 60 { format!("{secs}s") } else { format!("{}m{:02}s", secs / 60, secs % 60) };
    let Some(last) = steps.last() else { return format!("Claude is reading… {time}") };
    let tool = match last.tool.strip_prefix("mcp__").and_then(|t| t.split_once("__")) {
        Some(("ttuyrmsh", t)) => format!("Teams · {}", t.replace('_', " ")),
        Some((server, t)) => format!("{server} · {}", t.replace('_', " ")),
        None => last.tool.clone(),
    };
    let detail = crate::util::fit(&last.detail, 40);
    format!("Claude is working… {time} · step {}: {tool} {}", steps.len(), detail.trim_end())
}

/// A private line as a message: its time is its id, so it sits in place
/// among the chat's messages (whose ids are their times too); a frame's
/// lines take its last message's, so they sit right under it.
fn as_message(p: &Private, me: &str, frames: &[Frame]) -> Message {
    let time = chrono::DateTime::from_timestamp_millis(p.ts).map(|t| t.to_rfc3339()).unwrap_or_default();
    let at = p.frame.and_then(|f| frames.iter().find(|x| x.id == f)).map_or(p.ts, |f| f.last as i64);
    serde_json::from_value(json!({
        "id": at.to_string(),
        "clientmessageid": format!("private-{}", p.id),
        "messagetype": bubbles::PRIVATE_TYPE,
        "content": html::from_markdown(&p.text),
        "from": format!("https://notifications.skype.net/v1/users/ME/contacts/{me}"),
        "originalarrivaltime": time,
        "composetime": time,
        "properties": { "role": p.role, "private_id": p.id, "markdown": p.text, "frame": p.frame },
    }))
    .expect("a private line is a message")
}

impl App {
    /// Chat `conv`'s frames and private lines from the cache, and every
    /// chat's marks.
    pub(super) fn load_privates(&mut self, conv: &str) {
        let Some(cache) = self.backend.cache.clone() else { return };
        let frames = cache.frames(conv).unwrap_or_default();
        let lines: Vec<Message> = cache.privates(conv).unwrap_or_default().iter().map(|p| as_message(p, &self.me, &frames)).collect();
        if lines.is_empty() {
            self.talkback.lines.remove(conv);
        } else {
            self.talkback.lines.insert(conv.to_string(), lines);
        }
        if self.talkback.active.is_some_and(|a| !frames.iter().any(|f| f.id == a)) {
            self.talkback.active = None;
        }
        if frames.is_empty() {
            self.talkback.frames.remove(conv);
        } else {
            self.talkback.frames.insert(conv.to_string(), frames);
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
        // stable: a frame's lines after the message whose id they share
        let mut all: Vec<Message> = history.iter().chain(talk.into_iter().flatten()).cloned().chain(waiting).collect();
        all.sort_by(|a, b| a.sort_key().0.cmp(&b.sort_key().0));
        std::borrow::Cow::Owned(all)
    }

    /// How the bubbles draw the open chat's frames.
    pub(super) fn frame_marks(&self, conv: &str) -> Vec<bubbles::FrameMark> {
        if self.talkback.hidden {
            return Vec::new();
        }
        self.talkback
            .frames
            .get(conv)
            .into_iter()
            .flatten()
            .map(|f| bubbles::FrameMark { id: f.id, first: f.first, last: f.last, active: self.talkback.active == Some(f.id), busy: self.talkback.asking.contains(&f.id) })
            .collect()
    }

    /// The private line selected, if the selection is one.
    pub(super) fn selected_private(&self) -> Option<Message> {
        let key = self.selected_msg.as_ref()?;
        let conv = self.open.as_ref()?;
        self.talkback.lines.get(conv)?.iter().find(|m| &bubbles::key(m) == key).cloned()
    }

    fn open_frames(&self) -> &[Frame] {
        self.open.as_ref().and_then(|c| self.talkback.frames.get(c)).map_or(&[][..], |f| f.as_slice())
    }

    /// The box talks to frame `id`: no "typing…" goes to the chat.
    fn activate(&mut self, id: i64) {
        self.talkback.active = Some(id);
        self.reply_to = None;
        if let Some((conv, _)) = self.my_typing.take() {
            self.send_typing(conv, false);
        }
        self.selected_msg = None;
        self.focus = Focus::Input;
        self.scroll = 0;
        self.status = "✦ the box talks to Claude about the framed messages · [ ] on a message pull its edges · Esc back to the chat".into();
    }

    /// `t` on a message (or Ctrl+T in the box, on the last one): the frame
    /// around it, or a new one with it alone.
    pub(super) fn frame_on(&mut self, m: &Message) {
        let Some(conv) = self.open.clone().filter(|c| !is_panel(c) && !self.fresh.contains_key(c)) else { return };
        let id = m.sort_key().0;
        if let Some(f) = self.open_frames().iter().find(|f| (f.first..=f.last).contains(&id)) {
            return self.activate(f.id);
        }
        let Some(cache) = self.backend.cache.clone() else { return };
        match cache.open_frame(&conv, id) {
            Ok(f) => {
                self.load_privates(&conv);
                self.activate(f.id);
            }
            Err(e) => self.status = format!("✦ {e:#}"),
        }
    }

    /// Ctrl+T in the box: back to the chat, or a frame on the last message.
    pub(super) fn toggle_talkback(&mut self) {
        if self.talkback.active.take().is_some() {
            self.status = "back to the chat".into();
            return;
        }
        if self.editing.is_some() {
            return;
        }
        let last = self.open.as_ref().and_then(|c| self.history.get(c)).and_then(|h| h.iter().rev().find(|m| m.is_chat()).cloned());
        match last {
            Some(m) => self.frame_on(&m),
            None => self.status = "no message to ask Claude about".into(),
        }
    }

    /// `[` or `]` on a message: the frame's top or bottom edge there (the
    /// frame around it, else the active one, else the chat's latest).
    pub(super) fn pull_frame(&mut self, top: bool) {
        let Some(m) = self.selected_message() else { return };
        let id = m.sort_key().0;
        let frames = self.open_frames();
        let f = frames
            .iter()
            .find(|f| (f.first..=f.last).contains(&id))
            .or_else(|| frames.iter().find(|f| Some(f.id) == self.talkback.active))
            .or_else(|| frames.last())
            .cloned();
        let Some(f) = f else {
            self.status = "no frame here: t on a message opens one".into();
            return;
        };
        let (first, last) = if top { (id, f.last.max(id)) } else { (f.first.min(id), id) };
        if let Some(cache) = self.backend.cache.clone() {
            let _ = cache.set_frame_span(f.id, first, last);
            if let Some(conv) = self.open.clone() {
                self.load_privates(&conv);
            }
        }
        self.status = "✦ frame changed: Claude sees it with your next question".into();
    }

    /// The draft as Markdown (for Claude), and whether there is one.
    fn draft_markdown(&self) -> Option<String> {
        if self.compose.d.is_blank() {
            return None;
        }
        let (body, _) = self.compose.d.to_html();
        Some(ttuyrmsh_core::tomd::to_markdown(&body).text.trim().to_string()).filter(|t| !t.is_empty())
    }

    /// Enter with a frame active: your line, then Claude's answer.
    pub(super) fn send_talkback(&mut self) {
        let Some(conv) = self.open.clone().filter(|c| !is_panel(c)) else { return };
        let Some(text) = self.draft_markdown() else { return };
        let Some(cache) = self.backend.cache.clone() else {
            self.status = "Claude needs the cache".into();
            return;
        };
        let Some(frame) = self.talkback.active.and_then(|id| self.open_frames().iter().find(|f| f.id == id).cloned()) else {
            self.talkback.active = None;
            return;
        };
        // its own commands
        // /end: this one (stopping Claude); /end all: all of the chat's,
        // summaries too (its mark leaves the chat list), as the GUI's
        let cmd = text.trim();
        if matches!(cmd, "/close" | "/end" | "/end all") {
            let ended = if cmd == "/end all" {
                cache.end_claude(&conv).unwrap_or_default()
            } else {
                let _ = cache.close_frame(frame.id);
                vec![frame.id]
            };
            for id in &ended {
                ai::stop(&ai::frame_tag(*id));
                self.talkback.asking.remove(id);
                self.talkback.since.remove(id);
            }
            self.talkback.active = None;
            self.clear_input();
            self.load_privates(&conv);
            self.talkback.marks = cache.private_marks().unwrap_or_default();
            self.status = if cmd == "/end all" { "✦ all conversations with Claude here ended" } else { "✦ that conversation with Claude ended" }.into();
            return;
        }
        match ai::Talk::parse(&text) {
            Err(e) => {
                self.status = format!("{e:#}");
                return;
            }
            Ok(ai::Talk::Dir(dir)) => {
                let _ = cache.set_meta(&ai::dir_key(&conv), &dir.display().to_string());
                self.clear_input();
                self.status = format!("this chat's conversations with Claude run in {}", dir.display());
                return;
            }
            Ok(ai::Talk::DirAll(dir)) => {
                let _ = cache.set_meta(&ai::dir_key("*"), &dir.display().to_string());
                self.clear_input();
                self.status = format!("conversations with Claude without a /dir of their own run in {}", dir.display());
                return;
            }
            Ok(ai::Talk::Summary(span)) => {
                self.clear_input();
                return self.summarize(&conv, span);
            }
            Ok(ai::Talk::New) => {
                let _ = cache.set_frame_session(frame.id, "", "");
                self.clear_input();
                self.status = "the next question starts a new conversation with Claude".into();
                return;
            }
            Ok(ai::Talk::Say) => {}
        }
        if self.talkback.asking.contains(&frame.id) {
            self.status = "Claude is still answering".into();
            return;
        }
        if let Err(e) = cache.add_frame_line(&frame, "me", &text) {
            self.status = format!("✦ {e:#}");
            return;
        }
        self.clear_input();
        self.load_privates(&conv);
        self.scroll = 0;
        // the framed messages, as Claude reads them
        let msgs: Vec<Message> = {
            let mut all = cache.messages_after(&conv, frame.first.saturating_sub(1), 400).unwrap_or_default();
            let newest = all.last().map_or(0, |m| m.sort_key().0);
            all.extend(self.history.get(&conv).into_iter().flatten().filter(|m| m.sort_key().0 > newest).cloned());
            all.into_iter().filter(|m| m.is_chat() && (frame.first..=frame.last).contains(&m.sort_key().0)).collect()
        };
        let transcript = ai::transcript(msgs.iter().map(|m| {
            let who = if m.sender_mri() == Some(self.me.as_str()) { self.display_name.clone() } else { self.sender_name(m) };
            let body = m.card_html().or_else(|| m.content.clone()).unwrap_or_default();
            (crate::util::dated_time(m.time()), who, html::to_plain(&body))
        }));
        // without your nicknames: they could end up in a draft you send
        let title = self.conv(&conv).map(|c| c.real_title(&self.me, &self.names)).unwrap_or_default();
        let system = ai::talk_system(&self.display_name, &title, &conv);
        self.talkback.asking.insert(frame.id);
        self.talkback.since.insert(frame.id, std::time::Instant::now());
        self.status = "✦ Claude is reading…".into();
        let tx = self.tx.clone();
        let id = frame.id;
        tokio::spawn(async move {
            let res = async {
                let mcp = ai::mcp_config(&ttuyrmsh_core::session::config_dir()?)?;
                ai::talk_frame(&cache, id, &text, &transcript, system, mcp, std::env::current_dir().ok()).await
            }
            .await;
            let _ = tx.send(Msg::FrameDone(conv, id, res.map(|_| "✦ Claude answered".to_string())));
        });
    }

    pub(super) fn frame_done(&mut self, conv: String, id: i64, res: Result<String>) {
        self.talkback.asking.remove(&id);
        self.talkback.since.remove(&id);
        let res = match res {
            Err(e) if e.downcast_ref::<ai::Stopped>().is_some() => Ok("✦ Claude stopped".to_string()),
            r => r,
        };
        self.private_done(conv, res);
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
        // without your nicknames: they could end up in a draft you send
        let title = self.conv(conv).map(|c| c.real_title(&self.me, &self.names)).unwrap_or_default();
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
                self.talkback.active = None;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_lines_sit_among_messages() {
        let p = Private { id: 7, conv: "19:a".into(), frame: None, ts: 1_765_000_000_500, role: "draft".into(), text: "**ok**".into() };
        let m = as_message(&p, "8:orgid:me", &[]);
        assert!(bubbles::is_private(&m) && !m.is_chat());
        assert_eq!(m.sort_key().0, 1_765_000_000_500);
        assert_eq!(m.properties["role"], "draft");
        assert!(m.content.as_deref().unwrap().contains("<strong>ok</strong>"));
    }
}
