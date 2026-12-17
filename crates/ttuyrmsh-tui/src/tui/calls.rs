//! 📞 Calls: your call history (the `48:calllogs` stream), as Teams' Calls
//! app lists it. Enter opens the chat with whoever it was.

use super::*;
use std::time::Instant;
use ttuyrmsh_core::activity::Activity;
use ttuyrmsh_core::calls::CallLog;
pub(super) use ttuyrmsh_core::calls::CALLLOGS_ID as CALLS_ID;

/// How many calls the panel asks for.
const CALLS_SHOWN: u32 = 100;

#[derive(Default)]
pub(super) struct CallsPanel {
    /// `None` until the first answer
    list: Option<Vec<CallLog>>,
    sel: usize,
    /// each drawn row: its screen row and its call
    hits: Vec<(u16, usize)>,
}

impl App {
    pub(super) fn open_calls(&mut self) {
        if self.editing.take().is_some() {
            self.clear_input();
        }
        if self.open.as_deref() != Some(CALLS_ID) {
            self.swap_draft(CALLS_ID);
        }
        self.open = Some(CALLS_ID.to_string());
        self.focus = Focus::Messages;
        self.selected_msg = None;
        self.reply_to = None;
        self.load_calls();
    }

    pub(super) fn load_calls(&self) {
        let (b, tx, me) = (self.backend.clone(), self.tx.clone(), self.me.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.call_logs(&me, CALLS_SHOWN).await }.await;
            let _ = tx.send(Msg::Calls(res));
        });
    }

    pub(super) fn calls_loaded(&mut self, res: Result<Vec<CallLog>>) {
        match res {
            Ok(list) => {
                let unknown: Vec<String> = list
                    .iter()
                    .filter_map(|c| c.other.as_ref())
                    .filter(|(mri, name)| name.is_none() && self.names.get(mri).is_none())
                    .map(|(mri, _)| mri.clone())
                    .collect();
                self.resolve_mris(unknown);
                self.calls.sel = self.calls.sel.min(list.len().saturating_sub(1));
                self.calls.list = Some(list);
            }
            Err(e) => self.status = format!("could not load calls: {e:#}"),
        }
    }

    /// Who the call was with: the person, or the group's chat.
    fn call_title(&self, c: &CallLog) -> String {
        if let Some((mri, name)) = &c.other {
            return name.clone().or_else(|| self.names.get(mri).map(str::to_string)).unwrap_or_else(|| "…".into());
        }
        c.thread.as_deref().and_then(|t| self.conv(t)).map(|cv| self.title(cv)).unwrap_or_else(|| "Group call".into())
    }

    pub(super) fn key_calls(&mut self, k: KeyEvent) {
        let n = self.calls.list.as_ref().map_or(0, Vec::len);
        let last = n.saturating_sub(1);
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.calls.sel = self.calls.sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.calls.sel = (self.calls.sel + 1).min(last),
            KeyCode::PageUp => self.calls.sel = self.calls.sel.saturating_sub(10),
            KeyCode::PageDown => self.calls.sel = (self.calls.sel + 10).min(last),
            KeyCode::Home | KeyCode::Char('g') => self.calls.sel = 0,
            KeyCode::End | KeyCode::Char('G') => self.calls.sel = last,
            KeyCode::Enter => self.open_call_chat(self.calls.sel),
            KeyCode::Char('r') => {
                self.status = "reloading…".into();
                self.load_calls();
            }
            KeyCode::Esc | KeyCode::Left | KeyCode::Char('h') => self.focus = Focus::List,
            _ => {}
        }
    }

    /// Call `n`'s chat: yours with that person (a new one is made by its
    /// first message), or the group's.
    fn open_call_chat(&mut self, n: usize) {
        let Some(c) = self.calls.list.as_ref().and_then(|l| l.get(n)).cloned() else { return };
        if let Some((mri, _)) = c.other {
            return self.chat_with(mri);
        }
        match c.thread.filter(|t| self.conv(t).is_some()) {
            Some(t) => {
                self.select_id(Some(&t));
                self.open_conv(&t);
            }
            None => self.status = "that call's chat is not in your list".into(),
        }
    }

    pub(super) fn click_calls(&mut self, y: u16) {
        let Some(&(_, n)) = self.calls.hits.iter().find(|(row, _)| *row == y) else { return };
        self.focus = Focus::Messages;
        if self.calls.sel == n {
            self.open_call_chat(n);
        } else {
            self.calls.sel = n;
        }
    }

    pub(super) fn scroll_calls(&mut self, up: bool) {
        let last = self.calls.list.as_ref().map_or(0, Vec::len).saturating_sub(1);
        self.calls.sel = if up { self.calls.sel.saturating_sub(3) } else { (self.calls.sel + 3).min(last) };
    }

    /// The panel's hint, by the focus.
    pub(super) const HINT: &'static str = "↑↓ pick · Enter chat with them · r refresh · Esc chats";

    pub(super) fn draw_calls(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Messages;
        let block = Block::bordered().title(" 📞 Calls ").border_style(self.border(focused));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.chat_area = inner;
        self.calls.hits.clear();
        let dim = Style::new().fg(Color::Rgb(130, 130, 140));
        let Some(list) = self.calls.list.clone() else {
            f.render_widget(Paragraph::new(" loading…").style(dim), inner);
            return;
        };
        if list.is_empty() {
            f.render_widget(Paragraph::new(" No calls.").style(dim), inner);
            return;
        }
        let rows = inner.height as usize;
        let sel = self.calls.sel.min(list.len() - 1);
        let top = sel.saturating_sub(rows.saturating_sub(1));
        let width = inner.width as usize;
        let mut lines = Vec::new();
        for (n, c) in list.iter().enumerate().skip(top).take(rows) {
            let missed = c.missed();
            let (icon, color) = match (c.group, c.incoming, missed) {
                (_, _, true) => ("↙ ", Color::Rgb(230, 100, 100)),
                (true, _, _) => ("👥", Color::Rgb(150, 150, 220)),
                (false, true, _) => ("↙ ", Color::Rgb(120, 190, 130)),
                (false, false, _) => ("↗ ", Color::Rgb(120, 170, 230)),
            };
            let how = match (c.seconds, c.state.as_str()) {
                (_, "declined") => "declined".to_string(),
                (None, _) if missed => "missed".to_string(),
                (None, _) => "no answer".to_string(),
                (Some(s), _) if s >= 3600 => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
                (Some(s), _) if s >= 60 => format!("{} min", s / 60),
                (Some(s), _) => format!("{s} s"),
            };
            let when = call_time(c.start.as_deref());
            let tail = format!("  {when} · {how} ");
            let st = if n == sel && focused { Style::new().bg(Color::Rgb(40, 44, 52)).add_modifier(Modifier::BOLD) } else { Style::new() };
            let name_st = if missed { st.fg(Color::Rgb(230, 100, 100)) } else { st };
            self.calls.hits.push((inner.y + lines.len() as u16, n));
            lines.push(Line::from(vec![
                Span::styled(format!(" {icon} "), st.fg(color)),
                Span::styled(fit(&self.call_title(c), width.saturating_sub(5 + width_of(&tail))), name_st),
                Span::styled(tail, if n == sel && focused { st } else { dim }),
            ]));
        }
        self.calls.sel = sel;
        f.render_widget(Paragraph::new(lines), inner);
    }
}

/// How long a started call is offered to join, unless its end comes first.
const RING_FOR: Duration = Duration::from_secs(600);

impl App {
    /// A call started (or ended) in a chat: say who and offer Alt+J.
    pub(super) fn on_call_event(&mut self, c: &Conversation, m: &Message) {
        match call_news(m, &self.me, self.started_ms) {
            Some(CallNews::Started(by)) => {
                let title = self.title(c);
                let who = self.names.get(&by).map(str::to_string).or_else(|| m.imdisplayname.clone()).unwrap_or_else(|| "someone".into());
                self.ringing = Some((c.id.clone(), Instant::now()));
                self.status = format!("📞 {who} started a call in {} · Alt+J join in the browser", fit(&title, 40).trim_end());
                // a muted chat stays quiet, unless it is a 1:1
                if self.notify && (!c.is_muted() || c.kind() == ConversationKind::OneOnOne) {
                    desktop_notify(&format!("📞 {title}"), &who, "started a call · Alt+J to join");
                }
            }
            Some(CallNews::Ended) if self.ringing.as_ref().is_some_and(|(id, _)| *id == c.id) => self.ringing = None,
            _ => {}
        }
    }

    /// Someone is calling us (the push ring): say who and offer Alt+J,
    /// which opens the chat with them in Teams web, to answer there.
    pub(super) fn on_ring(&mut self, call: ttuyrmsh_core::trouter::IncomingCall) {
        let who = self.names.get(&call.from).map(str::to_string).filter(|n| !n.is_empty()).unwrap_or_else(|| if call.name.is_empty() { "someone".into() } else { call.name.clone() });
        let kind = if call.video { "video call" } else { "call" };
        let id = ttuyrmsh_core::chatsvc::one_on_one_id(&self.me, &call.from);
        if !call.group {
            self.ringing = Some((id, Instant::now()));
        }
        self.status = format!("📞 {who} is calling you ({kind}) · Alt+J answer in the browser");
        if self.notify {
            desktop_notify(&format!("📞 {who} is calling you"), "", &format!("{kind} · answer in Teams (Alt+J opens it)"));
        }
    }

    /// Opens the call that just started in the browser.
    pub(super) fn join_ringing(&mut self) {
        match self.ringing.take().filter(|(_, at)| at.elapsed() < RING_FOR) {
            Some((id, _)) => self.open_in_browser_id(&id),
            // else the meeting under way or about to start
            None => match self.meeting_to_join().cloned() {
                Some(e) => self.join_meeting(&e),
                None => self.status = "no call started, and no meeting now or in the next 15 minutes".into(),
            },
        }
    }
}

#[derive(Debug, PartialEq)]
enum CallNews {
    /// someone else started a call (their MRI)
    Started(String),
    Ended,
}

/// What a new message says about a call: one someone else started since
/// `since_ms` (not catch-up), or an end.
fn call_news(m: &Message, me: &str, since_ms: u64) -> Option<CallNews> {
    match m.activity()? {
        Activity::CallStarted { by } if by != me && m.sort_key().0 >= since_ms => Some(CallNews::Started(by)),
        Activity::CallEnded { .. } => Some(CallNews::Ended),
        _ => None,
    }
}

/// "14:05" today, "Mon 14:05" this week, "03/12 14:05" before.
fn call_time(start: Option<&str>) -> String {
    let Some(t) = start.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) else { return String::new() };
    let t = t.with_timezone(&chrono::Local);
    let days = (chrono::Local::now().date_naive() - t.date_naive()).num_days();
    match days {
        0 => t.format("%H:%M").to_string(),
        1..=6 => t.format("%a %H:%M").to_string(),
        _ => t.format("%d/%m %H:%M").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(content: &str, id: &str, from: &str) -> Message {
        let from = format!("https://notifications.skype.net/v1/users/ME/contacts/{from}");
        serde_json::from_value(serde_json::json!({ "id": id, "from": from, "messagetype": "Event/Call", "content": content, "properties": {} })).unwrap()
    }

    #[test]
    fn a_call_someone_else_starts_rings() {
        let started = r#"<partlist type="started" alt=""><part identity="8:orgid:ana"></part></partlist>"#;
        assert_eq!(call_news(&call(started, "2000", "8:orgid:ana"), "8:orgid:me", 1000), Some(CallNews::Started("8:orgid:ana".into())));
        // yours, or one from before the start (catch-up), does not
        let mine = r#"<partlist type="started" alt=""><part identity="8:orgid:me"></part></partlist>"#;
        assert_eq!(call_news(&call(mine, "2000", "8:orgid:me"), "8:orgid:me", 1000), None);
        assert_eq!(call_news(&call(started, "500", "8:orgid:ana"), "8:orgid:me", 1000), None);
        let ended = r#"<ended/><partlist type="ended" alt=""><part identity="8:orgid:ana"><duration>60</duration></part></partlist>"#;
        assert_eq!(call_news(&call(ended, "3000", "8:orgid:ana"), "8:orgid:me", 1000), Some(CallNews::Ended));
    }
}
