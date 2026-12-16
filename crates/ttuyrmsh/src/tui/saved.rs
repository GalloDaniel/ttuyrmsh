//! 🔖 Saved: Teams' saved messages, as cards, and saving from a chat.

use super::*;

impl App {
    /// Saved messages: the list, then each message (the ones not known yet).
    pub(super) fn load_saved(&mut self) {
        if self.saved_loading {
            // that load may have started before the last save: fetch again after it
            self.saved_reload = true;
            return;
        }
        self.saved_loading = true;
        let known: HashSet<String> = self.saved_msgs.keys().cloned().collect();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async {
                let client = Arc::new(b.client().await?);
                let refs = client.saved().await?;
                let mut set = tokio::task::JoinSet::new();
                for r in refs.iter().take(100).filter(|r| !known.contains(&r.message_id)) {
                    let (client, r) = (client.clone(), r.clone());
                    set.spawn(async move {
                        (r.message_id.clone(), client.message(&r.conversation, &r.message_id).await)
                    });
                }
                let mut msgs = HashMap::new();
                while let Some(Ok((id, m))) = set.join_next().await {
                    if let Ok(m) = m {
                        msgs.insert(id, m);
                    }
                }
                Ok((refs, msgs))
            }
            .await;
            let _ = tx.send(Msg::Saved(res));
        });
    }

    pub(super) fn open_saved(&mut self) {
        if self.editing.take().is_some() {
            self.clear_input();
        }
        if self.open.as_deref() != Some(SAVED_ID) {
            self.swap_draft(SAVED_ID);
        }
        self.open = Some(SAVED_ID.to_string());
        self.focus = Focus::Messages;
        self.selected_msg = None;
        self.reply_to = None;
        if self.editing.take().is_some() {
            self.clear_input();
        }
        self.load_saved();
    }

    pub(super) fn draw_saved(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Messages;
        let block = Block::bordered()
            .title(Line::from(vec![
                Span::raw(" "),
                Span::styled("🔖 Saved", Style::new().fg(bubbles::SAVED_FG).add_modifier(Modifier::BOLD)),
                Span::raw(" "),
                Span::styled(self.own.due_edit.as_ref().map(|t| format!("· due: {t}▏ ")).unwrap_or_default(), Style::new().fg(Color::White)),
            ]))
            .border_style(self.border(focused));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.saved_hits.clear();
        self.chat_area = inner;
        self.input_area = Rect::default();
        let width = inner.width as usize;
        let dim = Style::new().fg(Color::Rgb(150, 150, 150));
        if self.saved.is_empty() {
            if self.saved_loading {
                let middle = Rect::new(inner.x, inner.y + inner.height / 2, inner.width, 1.min(inner.height));
                f.render_widget(Paragraph::new("loading…").style(dim).alignment(Alignment::Center), middle);
            } else {
                let text = "  Nothing saved. Select a message in a chat and press s (or ⋯ → Save).";
                f.render_widget(Paragraph::new(text).style(dim), inner);
            }
            return;
        }
        const CARD: usize = 4;
        let per_page = (inner.height as usize / CARD).max(1);
        let first = self.saved_sel.saturating_sub(per_page - 1);
        let mut lines: Vec<Line> = Vec::new();
        for (n, r) in self.saved.iter().enumerate().skip(first).take(per_page) {
            let selected = n == self.saved_sel && focused;
            let bg = if selected { Color::Rgb(44, 48, 62) } else { Color::Reset };
            let base = Style::new().bg(bg);
            let m = self.saved_msgs.get(&r.message_id);
            let who = m
                .and_then(|m| m.imdisplayname.clone())
                .filter(|n| !n.is_empty())
                .or_else(|| m.and_then(|m| m.sender_mri()).and_then(|s| self.names.get(s)).map(str::to_string))
                .unwrap_or_else(|| "…".into());
            let place = self
                .conv(&r.conversation)
                .map(|c| self.title(c))
                .or_else(|| r.topic.clone())
                .unwrap_or_else(|| "a chat".into());
            // our due date, before the time: overdue in red
            let due = self.due_of(r);
            let when = m.map(|m| message_time(m.time())).unwrap_or_default();
            let due_text = due.as_ref().map(|(_, t)| format!("⏳ {t}  ")).unwrap_or_default();
            let due_color = match due.as_ref().map(|d| d.0) {
                Some(ttuyrmsh_core::due::Level::Overdue) => Color::Rgb(235, 110, 110),
                Some(ttuyrmsh_core::due::Level::Today) => Color::Rgb(240, 170, 80),
                Some(ttuyrmsh_core::due::Level::Soon) => Color::Rgb(220, 200, 100),
                _ => Color::Rgb(150, 150, 150),
            };
            let when_w = width_of(&when) + width_of(&due_text);
            let head_left = format!(" {who}");
            // a 1:1 chat is named after the person: "in <them>" says nothing
            let head_mid = if place == who { String::new() } else { format!("  in {place}") };
            let room = width.saturating_sub(width_of(&head_left) + when_w + 2);
            let head_mid = fit(&head_mid, room);
            let pad = width.saturating_sub(width_of(&head_left) + width_of(&head_mid) + when_w + 1);
            lines.push(Line::from(vec![
                Span::styled(head_left, base.add_modifier(Modifier::BOLD)),
                Span::styled(head_mid, base.fg(Color::Rgb(150, 150, 150))),
                Span::styled(" ".repeat(pad), base),
                Span::styled(due_text, base.fg(due_color).add_modifier(Modifier::BOLD)),
                Span::styled(format!("{when} "), base.fg(Color::Rgb(150, 150, 150))),
            ]));
            let text = m
                .map(|m| m.preview())
                .unwrap_or_else(|| "(couldn't load this message)".into());
            let mut wrapped = crate::util::wrap(&text, width.saturating_sub(3));
            if wrapped.len() > 2 {
                wrapped.truncate(2);
                wrapped[1].push('…');
            }
            wrapped.resize(2, String::new());
            for l in wrapped {
                let pad = width.saturating_sub(width_of(&l) + 2);
                lines.push(Line::from(vec![
                    Span::styled(format!("  {l}"), base),
                    Span::styled(" ".repeat(pad), base),
                ]));
            }
            lines.push(Line::from(""));
            let y0 = inner.y + ((n - first) * CARD) as u16;
            self.saved_hits.push((y0, y0 + CARD as u16 - 1, n));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn key_saved(&mut self, k: KeyEvent) {
        if self.own.due_edit.is_some() {
            return self.key_due(k);
        }
        let last = self.saved.len().saturating_sub(1);
        match k.code {
            KeyCode::Char('t') => self.edit_due(),
            KeyCode::Up | KeyCode::Char('k') => self.saved_sel = self.saved_sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.saved_sel = (self.saved_sel + 1).min(last),
            KeyCode::Home | KeyCode::Char('g') => self.saved_sel = 0,
            KeyCode::End | KeyCode::Char('G') => self.saved_sel = last,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.open_saved_message(self.saved_sel),
            KeyCode::Char('s') | KeyCode::Char('u') | KeyCode::Delete => self.unsave_card(self.saved_sel),
            KeyCode::Char('y') => {
                if let Some(m) = self.saved.get(self.saved_sel).and_then(|r| self.saved_msgs.get(&r.message_id)) {
                    let text = html::to_plain(m.content.as_deref().unwrap_or(""));
                    self.status = match copy_to_clipboard(&text) {
                        Ok(_) => "message copied".into(),
                        Err(e) => format!("copy failed: {e:#}"),
                    };
                }
            }
            KeyCode::Char('r') => self.load_saved(),
            KeyCode::Esc | KeyCode::Tab | KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('q') => {
                self.focus = Focus::List
            }
            _ => {}
        }
    }

    /// Opens the chat of a saved message and selects the message there.
    pub(super) fn open_saved_message(&mut self, n: usize) {
        let Some(r) = self.saved.get(n).cloned() else { return };
        if self.conv(&r.conversation).is_none() {
            self.status = "that chat isn't in your chat list".into();
            return;
        }
        self.select_id(Some(&r.conversation));
        self.open_conv(&r.conversation);
        self.jump_to = Some((r.conversation.clone(), r.message_id.clone(), 0));
        self.try_jump();
    }

    pub(super) fn unsave_card(&mut self, n: usize) {
        let Some(r) = self.saved.get(n).cloned() else { return };
        self.saved_pending.insert(r.message_id.clone(), (false, None, std::time::Instant::now()));
        self.apply_saved_pending();
        self.set_saved_remote(r.conversation, r.message_id, false);
    }

    /// Lays the saves and un-saves the server doesn't show yet over the
    /// list, so the star, the cards and the count follow at once. Entries
    /// leave once the server agrees, or after a minute.
    pub(super) fn apply_saved_pending(&mut self) {
        self.keeping_pick(Self::apply_saved_pending_now);
    }

    fn apply_saved_pending_now(&mut self) {
        let ids = &self.saved_ids;
        self.saved_pending.retain(|id, (save, _, at)| ids.contains(id) != *save && at.elapsed() < Duration::from_secs(60));
        for (id, (save, card, _)) in &self.saved_pending {
            if *save {
                self.saved_ids.insert(id.clone());
                if let Some(card) = card.clone().filter(|_| !self.saved.iter().any(|r| &r.message_id == id)) {
                    self.saved.insert(0, card);
                }
            } else {
                self.saved_ids.remove(id);
                self.saved.retain(|r| &r.message_id != id);
            }
        }
        self.saved_sel = self.saved_sel.min(self.saved.len().saturating_sub(1));
    }

    /// The selected chat message: save it, or un-save it.
    pub(super) fn toggle_save(&mut self) {
        let (Some(conv), Some(m)) = (self.open.clone(), self.selected_message()) else { return };
        let Some(id) = m.id.clone().filter(|id| id.parse::<u64>().is_ok() && m.properties.get("ttuyrmsh").is_none()) else {
            self.status = "this message isn't on the server yet".into();
            return;
        };
        let save = !self.saved_ids.contains(&id);
        let card = save.then(|| SavedRef {
            conversation: conv.clone(),
            message_id: id.clone(),
            topic: self.convs.iter().find(|c| c.id == conv).and_then(|c| c.topic()).map(str::to_string),
            saved_ms: chrono::Utc::now().timestamp_millis().max(0) as u64,
        });
        if save {
            self.saved_msgs.insert(id.clone(), m.clone());
        }
        self.saved_pending.insert(id.clone(), (save, card, std::time::Instant::now()));
        self.apply_saved_pending();
        self.status = if save { "saved 🔖".into() } else { "removed from saved".into() };
        self.set_saved_remote(conv, id, save);
    }

    pub(super) fn set_saved_remote(&mut self, conv: String, id: String, save: bool) {
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.set_saved(&conv, &id, save).await }.await;
            if let Err(e) = res {
                let _ = tx.send(Msg::Status(format!("save failed: {e:#}")));
                let _ = tx.send(Msg::SaveFailed(id));
                return;
            }
            // the saved list changed on the server: fetch it again, once it
            // had a moment to show the change
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let _ = tx.send(Msg::ReloadSaved);
        });
    }
}
