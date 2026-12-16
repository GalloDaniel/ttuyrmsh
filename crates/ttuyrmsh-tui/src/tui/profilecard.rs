//! A person's card, as Teams opens it on an author's name: name, presence
//! and status message, job, department, company, email. From it: their
//! 1:1 chat, or their address copied.

use super::*;

/// The open card: whose, and at which cell.
pub(super) struct Card {
    mri: String,
    x: u16,
    y: u16,
    area: Rect,
}

/// What is known of someone for a card (`None`: being fetched).
pub(super) type CardData = Option<(Option<ShortProfile>, Option<Presence>)>;

impl App {
    /// Opens `mri`'s card at (`x`, `y`), fetching what is not known yet.
    pub(super) fn open_card(&mut self, mri: String, x: u16, y: u16) {
        if mri == self.me {
            return;
        }
        self.card = Some(Card { mri: mri.clone(), x, y, area: Rect::default() });
        if self.cards.contains_key(&mri) {
            return;
        }
        self.cards.insert(mri.clone(), None);
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let mut s = b.session.lock().await;
            let _ = s.ensure_fresh(&b.http).await;
            let one = std::slice::from_ref(&mri);
            let profile = fetch_short_profiles(&b.http, &s, one).await.ok().and_then(|v| v.into_iter().next());
            let presence = teams::presence(&b.http, &mut s, one).await.ok().and_then(|mut p| p.remove(&mri));
            let _ = tx.send(Msg::Card(mri, profile, presence));
        });
    }

    /// The card of the selected message's author (`a`), under it.
    pub(super) fn open_author_card(&mut self) {
        let Some(m) = self.selected_message() else { return };
        let Some(mri) = m.sender_mri().map(str::to_string) else { return };
        let y = self.chat_area.y + 4;
        self.open_card(mri, self.chat_area.x + 2, y);
    }

    /// A key while the card is open: Enter their chat, y their address,
    /// anything else closes it.
    pub(super) fn key_card(&mut self, k: KeyEvent) {
        let Some(card) = self.card.take() else { return };
        match k.code {
            // their chat (a new one is made by its first message)
            KeyCode::Enter => self.chat_with(card.mri),
            KeyCode::Char('y') => {
                let email = self.cards.get(&card.mri).cloned().flatten().and_then(|(p, _)| p).and_then(|p| p.email).filter(|e| !e.is_empty());
                self.status = match email.map(|e| copy_to_clipboard(&e)) {
                    Some(Ok(_)) => "address copied".into(),
                    Some(Err(e)) => format!("copy failed: {e:#}"),
                    None => "no address known".into(),
                };
            }
            _ => {}
        }
    }

    /// A click while the card is open: inside it nothing, outside it closes.
    pub(super) fn click_card(&mut self, x: u16, y: u16) {
        if self.card.as_ref().is_some_and(|c| !c.area.contains(ratatui::layout::Position { x, y })) {
            self.card = None;
        }
    }

    /// The card's lines (each with its style), from what is known.
    fn card_lines(&self, mri: &str) -> Vec<(String, Style)> {
        let dim = Style::new().fg(Color::Rgb(150, 150, 150));
        let data = self.cards.get(mri).cloned().flatten();
        let (profile, presence) = data.clone().unwrap_or((None, None));
        let name = profile
            .as_ref()
            .and_then(|p| p.display_name.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| self.names.get(mri).map(str::to_string))
            .unwrap_or_else(|| "…".into());
        let mut lines = vec![(name, Style::new().add_modifier(Modifier::BOLD))];
        if data.is_none() {
            lines.push(("…".into(), dim));
            return lines;
        }
        if let Some(p) = &presence {
            let (color, label) = presence_label(p);
            let mut l = format!("● {label}");
            if p.out_of_office {
                l.push_str(" · out of office");
            }
            lines.push((l, Style::new().fg(color)));
            if let Some(note) = p.note.as_deref().filter(|n| !n.trim().is_empty()) {
                lines.push((format!("“{}”", note.trim()), dim));
            }
        }
        if let Some(p) = &profile {
            let job: Vec<String> = [&p.job_title, &p.department].into_iter().flatten().filter(|s| !s.is_empty()).cloned().collect();
            if !job.is_empty() {
                lines.push((job.join(" · "), Style::new()));
            }
            if let Some(c) = p.company_name.as_deref().filter(|s| !s.is_empty()) {
                lines.push((c.to_string(), Style::new()));
            }
            if p.user_type.as_deref() == Some("Guest") {
                lines.push(("guest".into(), dim));
            }
            if let Some(e) = p.email.as_deref().filter(|s| !s.is_empty()) {
                lines.push((e.to_string(), Style::new().fg(Color::Rgb(120, 170, 255))));
            }
        }
        lines.push(("Enter chat · y copy address · Esc close".into(), dim));
        lines
    }

    /// The card over everything, at its corner (kept on screen).
    pub(super) fn draw_card(&mut self, f: &mut Frame) {
        let Some(card) = &self.card else { return };
        let lines = self.card_lines(&card.mri);
        let screen = f.area();
        let w = lines.iter().map(|(l, _)| width_of(l)).max().unwrap_or(10).clamp(24, 60) as u16 + 4;
        let (bw, bh) = (w.min(screen.width), (lines.len() as u16 + 2).min(screen.height));
        let x = card.x.min(screen.right().saturating_sub(bw));
        let y = if card.y + bh <= screen.bottom() { card.y } else { card.y.saturating_sub(bh + 1) };
        let r = Rect::new(x, y, bw, bh);
        let text: Vec<Line> = lines.into_iter().map(|(l, st)| Line::styled(format!(" {}", fit(&l, (bw as usize).saturating_sub(4)).trim_end()), st)).collect();
        let block = Block::bordered()
            .border_style(Style::new().fg(Color::Rgb(90, 90, 110)))
            .style(Style::new().bg(Color::Rgb(40, 42, 50)).fg(Color::Rgb(220, 220, 225)));
        f.render_widget(Clear, r);
        f.render_widget(Paragraph::new(text).block(block), r);
        if let Some(c) = self.card.as_mut() {
            c.area = r;
        }
    }
}
