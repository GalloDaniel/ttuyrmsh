//! 📞 Calls: your call history (the `48:calllogs` stream), as Teams' Calls
//! app lists it. Enter opens the chat with whoever it was.

use super::*;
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
