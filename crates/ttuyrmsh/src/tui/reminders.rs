//! Reminders, as Teams' Reminders panel: every message Teams will remind
//! you of (the `48:reminders` stream), filtered as there (overdue, upcoming,
//! done); open the message, mark it done, move it or remove it.

use super::*;
use ttuyrmsh_core::chatsvc::ReminderRef;

/// The filter chips of the panel, as Teams has them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RemFilter {
    /// past their time, not done ("Vencimento")
    Overdue,
    /// still to come ("Próximos")
    Upcoming,
    /// marked done ("Concluídas")
    Done,
}

impl RemFilter {
    const ALL: [RemFilter; 3] = [RemFilter::Overdue, RemFilter::Upcoming, RemFilter::Done];

    fn label(self) -> &'static str {
        match self {
            RemFilter::Overdue => "Overdue",
            RemFilter::Upcoming => "Upcoming",
            RemFilter::Done => "Done",
        }
    }

    fn keeps(self, r: &ReminderRef, now_ms: i64) -> bool {
        match self {
            RemFilter::Overdue => r.is_overdue(now_ms),
            RemFilter::Upcoming => !r.is_done() && !r.is_overdue(now_ms),
            RemFilter::Done => r.is_done(),
        }
    }
}

const CARD: usize = 4;

impl App {
    /// The reminders shown: all, or the filter's.
    pub(super) fn shown_reminders(&self) -> Vec<&ReminderRef> {
        let now = chrono::Utc::now().timestamp_millis();
        self.reminders.iter().filter(|r| self.reminders_filter.is_none_or(|f| f.keeps(r, now))).collect()
    }

    /// Open reminders: the count in the chat list.
    pub(super) fn open_reminders_count(&self) -> usize {
        self.reminders.iter().filter(|r| !r.is_done()).count()
    }

    pub(super) fn load_reminders(&mut self) {
        if self.reminders_loading {
            return;
        }
        self.reminders_loading = true;
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.reminders().await }.await;
            let _ = tx.send(Msg::Reminders(res));
        });
    }

    pub(super) fn open_reminders(&mut self) {
        self.open = Some(REMINDERS_ID.to_string());
        self.focus = Focus::Messages;
        self.selected_msg = None;
        self.reply_to = None;
        if self.editing.take().is_some() {
            self.clear_input();
        }
        self.load_reminders();
    }

    pub(super) fn on_reminders(&mut self, res: Result<Vec<ReminderRef>>) {
        self.reminders_loading = false;
        match res {
            Ok(list) => self.reminders = list,
            Err(e) => self.status = format!("could not load reminders: {e:#}"),
        }
        self.reminders_sel = self.reminders_sel.min(self.shown_reminders().len().saturating_sub(1));
    }

    fn selected_reminder(&self) -> Option<ReminderRef> {
        self.shown_reminders().get(self.reminders_sel).map(|r| (*r).clone())
    }

    /// Changes one reminder here at once and on the server; the list is
    /// read again after, as Teams has it then.
    fn reminder_action(&mut self, what: RemAct) {
        let Some(r) = self.selected_reminder() else { return };
        let now = chrono::Utc::now().timestamp_millis();
        let at = match what {
            RemAct::Move(n) => Some(msgbox::remind_at(n, chrono::Local::now()).1),
            _ => None,
        };
        if let Some(local) = self.reminders.iter_mut().find(|x| **x == r) {
            match what {
                RemAct::Done => local.done_ms = now,
                RemAct::Move(_) => {
                    local.due_ms = at.map_or(now, |a| a.timestamp_millis());
                    local.done_ms = 0;
                }
                RemAct::Remove => {}
            }
        }
        if what == RemAct::Remove {
            self.reminders.retain(|x| *x != r);
        }
        self.status = match (what, at) {
            (RemAct::Done, _) => "reminder done".into(),
            (RemAct::Remove, _) => "reminder removed".into(),
            (RemAct::Move(_), Some(at)) => format!("⏰ Teams will remind you {}", at.format("%a %H:%M")),
            (RemAct::Move(_), None) => String::new(),
        };
        self.reminders.sort_by_key(|r| if r.is_done() { (1, -r.done_ms) } else { (0, r.due_ms) });
        self.reminders_sel = self.reminders_sel.min(self.shown_reminders().len().saturating_sub(1));
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async {
                let c = b.client().await?;
                match what {
                    RemAct::Done => c.complete_reminder(&r.conversation, &r.message_id).await,
                    RemAct::Remove => c.remove_reminder(&r.conversation, &r.message_id).await,
                    RemAct::Move(_) => c.remind(&r.conversation, &r.message_id, at.map_or(0, |a| a.timestamp_millis())).await,
                }
            }
            .await;
            if let Err(e) = res {
                let _ = tx.send(Msg::Status(format!("reminder: {e:#}")));
            }
            // the stream follows a moment later
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let _ = tx.send(Msg::ReloadReminders);
        });
    }

    /// The open reminder on the selected chat message, if it has one.
    pub(super) fn selected_reminder_of_message(&self) -> Option<ReminderRef> {
        let conv = self.open.as_deref()?;
        let id = self.selected_message()?.id?;
        self.reminders.iter().find(|r| !r.is_done() && r.conversation == conv && r.message_id == id).cloned()
    }

    /// "Remove reminder" from the selected message's menu.
    pub(super) fn remove_reminder_of_message(&mut self) {
        let Some(r) = self.selected_reminder_of_message() else { return };
        self.reminders.retain(|x| *x != r);
        self.status = "reminder removed".into();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            if let Err(e) = async { b.client().await?.remove_reminder(&r.conversation, &r.message_id).await }.await {
                let _ = tx.send(Msg::Status(format!("reminder: {e:#}")));
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let _ = tx.send(Msg::ReloadReminders);
        });
    }

    /// Opens the chat of a reminder and selects the message there.
    fn open_reminder_message(&mut self, n: usize) {
        let Some(r) = self.shown_reminders().get(n).map(|r| (*r).clone()) else { return };
        if self.conv(&r.conversation).is_none() {
            self.status = "that chat isn't in your chat list".into();
            return;
        }
        self.select_id(Some(&r.conversation));
        self.open_conv(&r.conversation);
        self.jump_to = Some((r.conversation.clone(), r.message_id.clone(), 0));
        self.try_jump();
    }

    fn set_reminders_filter(&mut self, f: Option<RemFilter>) {
        self.reminders_filter = f;
        self.reminders_sel = 0;
    }

    pub(super) fn key_reminders(&mut self, k: KeyEvent) {
        let last = self.shown_reminders().len().saturating_sub(1);
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.reminders_sel = self.reminders_sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.reminders_sel = (self.reminders_sel + 1).min(last),
            KeyCode::Home | KeyCode::Char('g') => self.reminders_sel = 0,
            KeyCode::End | KeyCode::Char('G') => self.reminders_sel = last,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.open_reminder_message(self.reminders_sel),
            KeyCode::Char('x') | KeyCode::Char(' ') => self.reminder_action(RemAct::Done),
            KeyCode::Char('d') | KeyCode::Delete => self.reminder_action(RemAct::Remove),
            KeyCode::Char(c @ '1'..='5') => self.reminder_action(RemAct::Move(c as u8 - b'1')),
            // the chips, in turn: all, overdue, upcoming, done
            KeyCode::Char('f') => {
                let next = match self.reminders_filter {
                    None => Some(RemFilter::Overdue),
                    Some(RemFilter::Overdue) => Some(RemFilter::Upcoming),
                    Some(RemFilter::Upcoming) => Some(RemFilter::Done),
                    Some(RemFilter::Done) => None,
                };
                self.set_reminders_filter(next);
            }
            KeyCode::Char('r') => self.load_reminders(),
            KeyCode::Esc | KeyCode::Tab | KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('q') => self.focus = Focus::List,
            _ => {}
        }
    }

    /// A click in the panel: a chip filters (again: all), a card opens its
    /// message.
    pub(super) fn click_reminders(&mut self, x: u16, y: u16) {
        if let Some(&(_, _, f)) = self.reminders_chips.iter().find(|(x0, x1, _)| (*x0..*x1).contains(&x) && y == self.chat_area.y) {
            let f = (self.reminders_filter != Some(f)).then_some(f);
            return self.set_reminders_filter(f);
        }
        if let Some(&(_, _, n)) = self.reminders_hits.iter().find(|(y0, y1, _)| (*y0..=*y1).contains(&y)) {
            self.reminders_sel = n;
            self.focus = Focus::Messages;
            self.open_reminder_message(n);
        }
    }

    pub(super) fn scroll_reminders(&mut self, up: bool) {
        let last = self.shown_reminders().len().saturating_sub(1);
        self.reminders_sel = if up { self.reminders_sel.saturating_sub(1) } else { (self.reminders_sel + 1).min(last) };
    }

    pub(super) fn draw_reminders(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Messages;
        let block = Block::bordered()
            .title(Line::from(vec![
                Span::raw(" "),
                Span::styled("⏰ Reminders", Style::new().fg(bubbles::SAVED_FG).add_modifier(Modifier::BOLD)),
                Span::raw(" "),
            ]))
            .border_style(self.border(focused));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.reminders_hits.clear();
        self.reminders_chips.clear();
        self.chat_area = inner;
        self.input_area = Rect::default();
        if inner.height < 2 {
            return;
        }
        let width = inner.width as usize;
        let dim = Style::new().fg(Color::Rgb(150, 150, 150));

        // the chips: the one on highlighted
        let mut chips = vec![Span::raw(" ")];
        let mut x = inner.x + 1;
        for c in RemFilter::ALL {
            let on = self.reminders_filter == Some(c);
            let label = format!(" {} ", c.label());
            let st = if on {
                Style::new().bg(Color::Rgb(70, 76, 98)).fg(Color::White).add_modifier(Modifier::BOLD)
            } else {
                Style::new().bg(Color::Rgb(40, 43, 52)).fg(Color::Rgb(200, 200, 200))
            };
            let w = width_of(&label) as u16;
            self.reminders_chips.push((x, x + w, c));
            x += w + 1;
            chips.push(Span::styled(label, st));
            chips.push(Span::raw(" "));
        }
        f.render_widget(Paragraph::new(Line::from(chips)), Rect::new(inner.x, inner.y, inner.width, 1));
        let list = Rect::new(inner.x, inner.y + 2, inner.width, inner.height.saturating_sub(2));

        let shown = self.shown_reminders();
        if shown.is_empty() {
            let text = if self.reminders_loading && self.reminders.is_empty() {
                "  loading…"
            } else if self.reminders_filter.is_some() {
                "  None here. f or a click on the chip shows them all."
            } else {
                "  No reminders. Select a message in a chat, m (or ⋯) → Remind me."
            };
            f.render_widget(Paragraph::new(text).style(dim), list);
            return;
        }
        let per_page = (list.height as usize / CARD).max(1);
        let first = self.reminders_sel.saturating_sub(per_page - 1);
        let now = chrono::Utc::now().timestamp_millis();
        let mut lines: Vec<Line> = Vec::new();
        let mut hits = Vec::new();
        for (n, r) in shown.iter().enumerate().skip(first).take(per_page) {
            let selected = n == self.reminders_sel && focused;
            let bg = if selected { Color::Rgb(44, 48, 62) } else { Color::Reset };
            let base = Style::new().bg(bg);
            let who = r.sender.clone().unwrap_or_else(|| "…".into());
            let place = self
                .conv(&r.conversation)
                .map(|c| self.title(c))
                .or_else(|| r.topic.clone())
                .unwrap_or_else(|| "a chat".into());
            // when: ✓ done, overdue in red, else the time it rings
            let (when, when_st) = if r.is_done() {
                ("✓ done".to_string(), base.fg(Color::Rgb(120, 190, 120)))
            } else {
                let t = chrono::DateTime::from_timestamp_millis(r.due_ms)
                    .map(|t| t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
                    .unwrap_or_default();
                let st = if r.is_overdue(now) { base.fg(Color::Rgb(240, 110, 110)) } else { base.fg(Color::Rgb(150, 150, 150)) };
                (format!("⏰ {t}"), st)
            };
            let head_left = format!(" {who}");
            // a 1:1 chat is named after the person: "in <them>" says nothing
            let head_mid = if place == who { String::new() } else { format!("  in {place}") };
            let room = width.saturating_sub(width_of(&head_left) + width_of(&when) + 2);
            let head_mid = fit(&head_mid, room);
            let pad = width.saturating_sub(width_of(&head_left) + width_of(&head_mid) + width_of(&when) + 1);
            lines.push(Line::from(vec![
                Span::styled(head_left, base.add_modifier(Modifier::BOLD)),
                Span::styled(head_mid, base.fg(Color::Rgb(150, 150, 150))),
                Span::styled(" ".repeat(pad), base),
                Span::styled(format!("{when} "), when_st),
            ]));
            let text = r.preview.clone().unwrap_or_else(|| "(no preview)".into());
            let mut wrapped = crate::util::wrap(&text, width.saturating_sub(3));
            if wrapped.len() > 2 {
                wrapped.truncate(2);
                wrapped[1].push('…');
            }
            wrapped.resize(2, String::new());
            for l in wrapped {
                let pad = width.saturating_sub(width_of(&l) + 2);
                lines.push(Line::from(vec![Span::styled(format!("  {l}"), base), Span::styled(" ".repeat(pad), base)]));
            }
            lines.push(Line::from(""));
            let y0 = list.y + ((n - first) * CARD) as u16;
            hits.push((y0, y0 + CARD as u16 - 1, n));
        }
        self.reminders_hits = hits;
        f.render_widget(Paragraph::new(lines), list);
    }
}

/// What a key does to the selected reminder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RemAct {
    Done,
    Remove,
    /// to a "Remind me" choice (see `msgbox::REMIND`)
    Move(u8),
}
