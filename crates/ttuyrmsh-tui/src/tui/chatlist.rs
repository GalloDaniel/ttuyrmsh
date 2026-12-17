//! The chat list: its sections and rows, the filter, moving and opening.

use super::*;

impl App {
    pub(super) fn load_convs(&self) {
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.conversations().await }.await;
            let _ = tx.send(Msg::Convs(res));
            let folders = async {
                let mut s = b.session.lock().await;
                s.ensure_fresh(&b.http).await?;
                teams::folders(&b.http, &mut s).await
            }
            .await;
            let _ = tx.send(Msg::Folders(folders));
        });
    }

    /// Presence of the people of the 1:1 chats the list shows, for the
    /// color of their @: those not asked yet, or all of them (`refresh`,
    /// every minute). A failed request keeps the colors there were.
    pub(super) fn load_presences(&mut self, refresh: bool) {
        let mris: Vec<String> = self
            .list_people
            .iter()
            .filter(|m| refresh || !self.presence_asked.contains(*m))
            .cloned()
            .collect();
        if mris.is_empty() {
            return;
        }
        self.presence_asked.extend(mris.iter().cloned());
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let mut found = HashMap::new();
            for batch in mris.chunks(100) {
                let mut s = b.session.lock().await;
                if let Ok(p) = teams::presence(&b.http, &mut s, batch).await {
                    found.extend(p);
                }
            }
            let _ = tx.send(Msg::Presences(found));
        });
    }

    /// The chat's kind icon: for 1:1 chats colored by the person's presence.
    pub(super) fn icon_color(&self, c: &Conversation) -> Color {
        (c.kind() == ConversationKind::OneOnOne)
            .then(|| c.other_member(&self.me))
            .flatten()
            .and_then(|m| self.presences.get(&m))
            .and_then(presence_color)
            .unwrap_or(Color::DarkGray)
    }

    /// The chat list's sections: the user's folders in their order, each
    /// chat in the first user folder that has it, the rest under "Chats".
    /// Meeting chats stay in "Chats", like Teams shows them by default
    /// (its separate meetings section is an opt-in setting).
    pub(super) fn sections(&self) -> Vec<Section> {
        use FolderKind::*;
        let index: HashMap<&str, usize> =
            self.convs.iter().enumerate().map(|(i, c)| (c.id.as_str(), i)).collect();
        let mut placed: HashSet<usize> = HashSet::new();
        let mut out = Vec::new();
        for f in &self.folders {
            let mut convs: Vec<usize> = match f.kind {
                Favorites | UserCreated => f
                    .items
                    .iter()
                    .filter_map(|id| index.get(id.as_str()).copied())
                    .filter(|i| !self.convs[*i].is_hidden())
                    .filter(|i| placed.insert(*i))
                    .collect(),
                _ => continue,
            };
            match f.sort {
                // convs are sorted by recent activity: index order
                FolderSort::MostRecent => convs.sort_unstable(),
                FolderSort::Alphabetical => {
                    convs.sort_by_cached_key(|&i| self.title(&self.convs[i]).to_lowercase())
                }
                FolderSort::Custom => {}
            }
            out.push((f, convs));
        }
        let mut result: Vec<Section> = Vec::new();
        let mut user = out.into_iter();
        for f in &self.folders {
            let convs: Vec<usize> = match f.kind {
                Favorites | UserCreated => match user.next() {
                    Some((_, convs)) => convs,
                    None => continue,
                },
                RecentChats => (0..self.convs.len()).filter(|i| !placed.contains(i) && !self.convs[*i].is_hidden()).collect(),
                _ => continue,
            };
            let name = match f.kind {
                RecentChats => "Chats".to_string(),
                _ => f.name.clone(),
            };
            result.push(Section { id: f.id.clone(), name, unread_only: f.unread_only, convs });
        }
        result
    }

    /// What the chat list shows: Saved, then the sections; a flat list
    /// while filtering or picking a forward target (or without sections).
    pub(super) fn rows(&self) -> Vec<ListRow> {
        let flat = !self.filter.is_empty() || self.forwarding.is_some() || self.folders.is_empty() || self.chat_filter.is_some();
        let mut rows = Vec::new();
        if self.forwarding.is_none() && self.filter.is_empty() && self.chat_filter.is_none() {
            // as Teams' quick views: only when there is something (or open)
            if !self.saved.is_empty() || self.open.as_deref() == Some(SAVED_ID) {
                rows.push(ListRow::Saved);
            }
            if self.open_reminders_count() > 0 || self.open.as_deref() == Some(REMINDERS_ID) {
                rows.push(ListRow::Reminders);
            }
            rows.push(ListRow::Calls);
        }
        if flat {
            let f = self.filter.trim().to_lowercase();
            rows.extend(
                (0..self.convs.len())
                    .filter(|&i| self.filter_keeps(&self.convs[i], &f))
                    // hidden ones only when looked for
                    .filter(|&i| !f.is_empty() || !self.convs[i].is_hidden())
                    .filter(|&i| self.forwarding.is_some() || self.chat_filter_keeps(&self.convs[i]))
                    .map(ListRow::Conv),
            );
            return rows;
        }
        for (n, sec) in self.sections().iter().enumerate() {
            rows.push(ListRow::Header(n));
            if !self.collapsed.contains(&sec.id) {
                rows.extend(sec.convs.iter().filter(|&&i| !sec.unread_only || self.unread_or_open(&self.convs[i].id)).map(|&i| ListRow::Conv(i)));
            }
        }
        rows
    }

    /// What a section with "Unread only" shows: the open chat stays in it
    /// until another one opens.
    fn unread_or_open(&self, id: &str) -> bool {
        self.unread.contains(id) || self.mentioned.contains(id) || self.open.as_deref() == Some(id)
    }

    /// `handle`, with the pick kept on its chat: in a section that shows
    /// only unread chats, rows come and go as chats are read.
    pub(super) fn step(&mut self, msg: Msg) {
        if !self.folders.iter().any(|f| f.unread_only) {
            return self.handle(msg);
        }
        let (picked, at, open) = (self.selected_id(), self.list_state.selected(), self.open.clone());
        self.handle(msg);
        let follow = if self.open != open {
            self.open.clone()
        } else if self.list_state.selected() == at {
            picked
        } else {
            None
        };
        if follow.is_some() && self.selected_id() != follow {
            self.select_id(follow.as_deref());
        }
    }

    pub(super) fn selected_row(&self) -> Option<ListRow> {
        self.rows().get(self.list_state.selected()?).copied()
    }

    pub(super) fn title(&self, c: &Conversation) -> String {
        c.title(&self.me, &self.names)
    }

    /// Id of the selected chat (or SAVED_ID); None on a section header.
    pub(super) fn selected_id(&self) -> Option<String> {
        match self.selected_row()? {
            ListRow::Conv(i) => Some(self.convs[i].id.clone()),
            ListRow::Saved => Some(SAVED_ID.to_string()),
            ListRow::Reminders => Some(REMINDERS_ID.to_string()),
            ListRow::Calls => Some(calls::CALLS_ID.to_string()),
            ListRow::Header(_) => None,
        }
    }

    /// `f` may add or take away list rows (Saved, Reminders): the chat
    /// picked in the list stays picked.
    pub(super) fn keeping_pick(&mut self, f: impl FnOnce(&mut Self)) {
        let keep = self.selected_id();
        f(self);
        if keep.is_some() {
            self.select_id(keep.as_deref());
        }
    }

    pub(super) fn select_id(&mut self, id: Option<&str>) {
        // a chat in a collapsed section: the section opens, as in Teams
        if let Some(id) = id {
            let sections = self.sections();
            let shut = sections.iter().find(|s| self.collapsed.contains(&s.id) && s.convs.iter().any(|&i| self.convs[i].id == id));
            if let Some(sec) = shut.map(|s| s.id.clone()) {
                self.collapsed.remove(&sec);
            }
        }
        let rows = self.rows();
        let pos = id.and_then(|id| {
            rows.iter().position(|r| match r {
                ListRow::Conv(i) => self.convs[*i].id == id,
                ListRow::Saved => id == SAVED_ID,
                ListRow::Reminders => id == REMINDERS_ID,
                ListRow::Calls => id == calls::CALLS_ID,
                ListRow::Header(_) => false,
            })
        });
        let fallback = self.list_state.selected().unwrap_or(0).min(rows.len().saturating_sub(1));
        self.list_state
            .select(if rows.is_empty() { None } else { Some(pos.unwrap_or(fallback)) });
    }

    /// Chats with something unread, for the terminal's title (hidden and
    /// muted ones left out).
    pub(super) fn unread_count(&self) -> usize {
        self.convs.iter().filter(|c| self.unread.contains(&c.id) && !c.is_hidden() && !c.is_muted()).count()
    }

    pub(super) fn conv(&self, id: &str) -> Option<&Conversation> {
        self.convs.iter().find(|c| c.id == id)
    }

    pub(super) fn sort_convs(&mut self) {
        let keep = self.selected_id();
        let fresh = &self.fresh;
        self.convs
            .sort_by_key(|c| std::cmp::Reverse(if fresh.contains_key(&c.id) { u64::MAX } else { c.last_message_ms() }));
        self.select_id(keep.as_deref());
    }

    pub(super) fn open_selected(&mut self) {
        match self.selected_row() {
            Some(ListRow::Header(n)) => {
                if let Some(sec) = self.sections().get(n) {
                    if !self.collapsed.remove(&sec.id) {
                        self.collapsed.insert(sec.id.clone());
                    }
                }
            }
            Some(ListRow::Saved) => self.open_saved(),
            Some(ListRow::Reminders) => self.open_reminders(),
            Some(ListRow::Calls) => self.open_calls(),
            Some(ListRow::Conv(i)) => {
                let id = self.convs[i].id.clone();
                self.open_conv(&id);
            }
            None => {}
        }
    }

    /// The chat (or Saved, Reminders) `delta` rows from the open one in
    /// the list, section headers skipped; opened.
    pub(super) fn open_neighbour(&mut self, delta: isize) {
        let rows = self.rows();
        let open = self.open.clone();
        let at = |r: &ListRow| match r {
            ListRow::Conv(i) => open.as_deref() == Some(self.convs[*i].id.as_str()),
            ListRow::Saved => open.as_deref() == Some(SAVED_ID),
            ListRow::Reminders => open.as_deref() == Some(REMINDERS_ID),
            ListRow::Calls => open.as_deref() == Some(calls::CALLS_ID),
            ListRow::Header(_) => false,
        };
        let start = rows.iter().position(at).map(|p| p as isize).or(self.list_state.selected().map(|s| s as isize - delta));
        let Some(mut i) = start else { return };
        loop {
            i += delta;
            match rows.get(usize::try_from(i).unwrap_or(usize::MAX)) {
                None => return,
                Some(ListRow::Header(_)) => continue,
                Some(_) => break,
            }
        }
        self.list_state.select(Some(i as usize));
        self.open_selected();
    }

    pub(super) fn move_selection(&mut self, delta: isize) {
        let len = self.rows().len();
        if len == 0 {
            return;
        }
        let cur = self.list_state.selected().unwrap_or(0) as isize;
        self.list_state
            .select(Some((cur + delta).clamp(0, len as isize - 1) as usize));
    }

    pub(super) fn key_list(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Home | KeyCode::Char('g') => self.list_state.select(Some(0)),
            KeyCode::End | KeyCode::Char('G') => self.move_selection(isize::MAX / 2),
            KeyCode::Enter if self.forwarding.is_some() => self.forward_to_selected(),
            KeyCode::Esc if self.forwarding.is_some() => self.cancel_forward(),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.open_selected(),
            KeyCode::Tab if self.open.as_deref().is_some_and(is_panel) => self.focus = Focus::Messages,
            KeyCode::Tab if self.open.is_some() => self.focus = Focus::Input,
            KeyCode::Char('/') => {
                self.focus = Focus::Filter;
                self.filter.clear();
                self.list_state.select(Some(0));
            }
            KeyCode::Esc if !self.filter.is_empty() => {
                let keep = self.selected_id();
                self.filter.clear();
                self.select_id(keep.as_deref());
            }
            KeyCode::Char('o') => self.open_in_browser(),
            KeyCode::Char('n') => {
                self.new_chat = Some(NewChat::default());
                self.focus = Focus::NewChat;
            }
            KeyCode::Char('z') => self.compact = !self.compact,
            KeyCode::Char('f') if self.forwarding.is_none() => self.cycle_chat_filter(),
            // your status and status message
            KeyCode::Char('s') if self.forwarding.is_none() => self.open_status_menu(),
            // the chat's menu, as a right-click (and the menu keys) open it
            KeyCode::Char('m') | KeyCode::Menu if self.forwarding.is_none() => self.open_selected_chat_menu(),
            KeyCode::F(10) if k.modifiers.contains(KeyModifiers::SHIFT) && self.forwarding.is_none() => self.open_selected_chat_menu(),
            KeyCode::Char('r') => {
                self.status = "reloading…".into();
                self.load_convs();
            }
            _ => {}
        }
    }

    pub(super) fn key_filter(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Esc => {
                let keep = self.selected_id();
                self.filter.clear();
                self.focus = Focus::List;
                self.select_id(keep.as_deref());
            }
            KeyCode::Enter if self.forwarding.is_some() => self.forward_to_selected(),
            KeyCode::Enter => self.open_selected(),
            KeyCode::Down => self.move_selection(1),
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Backspace => {
                self.filter.pop();
                self.list_state.select(Some(0));
            }
            KeyCode::Char(c) => {
                self.filter.push(c);
                self.list_state.select(Some(0));
            }
            _ => {}
        }
    }

    /// The list row at screen row `y`.
    pub(super) fn list_row_at(&self, y: u16) -> Option<usize> {
        let chips = self.forwarding.is_none() as u16;
        let row = y.checked_sub(self.list_area.y + 1 + chips)?;
        let index = self.list_state.offset() + row as usize;
        (index < self.rows().len() && row + 2 + chips <= self.list_area.height).then_some(index)
    }

    pub(super) fn click_list(&mut self, x: u16, y: u16) {
        let chips = self.forwarding.is_none() as u16;
        if chips == 1 && self.click_chat_chips(x, y) {
            return;
        }
        let Some(index) = self.list_row_at(y) else { return };
        self.list_state.select(Some(index));
        if self.forwarding.is_some() {
            // a misclick must not send: pick, then Enter
            self.focus = Focus::List;
            self.status = "Enter forwards here · Esc cancels".into();
        } else {
            self.open_selected();
        }
    }

    pub(super) fn draw_list(&mut self, f: &mut Frame, area: Rect) {
        let title = match self.focus {
            _ if self.forwarding.is_some() && self.focus == Focus::Filter => {
                format!(" Forward to: /{}▏", self.filter)
            }
            _ if self.forwarding.is_some() => " Forward to… ".into(),
            Focus::Filter => format!(" /{}▏", self.filter),
            _ if !self.filter.is_empty() => format!(" Chats /{} ", self.filter),
            _ => " Chats ".into(),
        };
        let inner = area.width.saturating_sub(2) as usize;
        let sections = self.sections();
        let dim = Style::new().fg(Color::DarkGray);
        let items: Vec<ListItem> = self
            .rows()
            .into_iter()
            .map(|row| {
                let i = match row {
                    ListRow::Saved => {
                        // no count (as Teams'); overdue ones (our due dates), in red
                        let late = self.saved.iter().filter(|r| self.due_of(r).is_some_and(|d| d.0 == ttuyrmsh_core::due::Level::Overdue)).count();
                        let late = if late == 0 { String::new() } else { format!("{late} overdue") };
                        return ListItem::new(Line::from(vec![
                            Span::raw("  "),
                            Span::styled("🔖 Saved", Style::new().fg(bubbles::SAVED_FG)),
                            Span::styled(format!("{late:>w$}", w = inner.saturating_sub(10)), Style::new().fg(Color::Rgb(235, 110, 110))),
                        ]));
                    }
                    ListRow::Reminders => {
                        let open = self.open_reminders_count();
                        let count = if open == 0 { String::new() } else { open.to_string() };
                        return ListItem::new(Line::from(vec![
                            Span::raw("  "),
                            Span::styled("⏰ Reminders", Style::new().fg(bubbles::SAVED_FG)),
                            Span::styled(format!("{count:>w$}", w = inner.saturating_sub(14)), dim),
                        ]));
                    }
                    ListRow::Calls => {
                        return ListItem::new(Line::from(vec![Span::raw("  "), Span::styled("📞 Calls", Style::new().fg(bubbles::SAVED_FG))]));
                    }
                    ListRow::Header(n) => {
                        let Some(sec) = sections.get(n) else { return ListItem::new("") };
                        let open = !self.collapsed.contains(&sec.id);
                        let unread = sec.convs.iter().filter(|&&i| self.unread.contains(&self.convs[i].id)).count();
                        let mut spans = vec![
                            Span::styled(if open { "▾ " } else { "▸ " }, dim),
                            Span::styled(fit(&sec.name, inner.saturating_sub(8)).trim_end().to_string(), Style::new().fg(Color::Rgb(170, 170, 200)).add_modifier(Modifier::BOLD)),
                        ];
                        if sec.unread_only {
                            spans.push(Span::styled(" · unread", dim));
                        }
                        if unread > 0 && !open {
                            spans.push(Span::styled(format!("  ● {unread}"), Style::new().fg(Color::Cyan)));
                        }
                        return ListItem::new(Line::from(spans));
                    }
                    ListRow::Conv(i) => i,
                };
                let c = &self.convs[i];
                let unread = self.unread.contains(&c.id);
                let time = compact_time(c.last_activity());
                let name_w = inner.saturating_sub(4 + 6);
                let style = if unread {
                    Style::new().add_modifier(Modifier::BOLD)
                } else {
                    Style::new()
                };
                ListItem::new(Line::from(vec![
                    // @: you were mentioned there since you last opened it
                    if self.mentioned.contains(&c.id) {
                        Span::styled("@ ", Style::new().fg(Color::Rgb(250, 180, 80)).add_modifier(Modifier::BOLD))
                    } else if !unread && self.talkback.marks.get(&c.id).is_some_and(|m| m.1) {
                        // a reply Claude (or an agent) drafted for you
                        Span::styled("✦ ", Style::new().fg(Color::Rgb(190, 150, 230)).add_modifier(Modifier::BOLD))
                    } else if !unread && self.drafts.contains_key(&c.id) {
                        // something unsent waits there
                        Span::styled("✎ ", Style::new().fg(Color::Rgb(150, 150, 150)))
                    } else if !unread && self.talkback.marks.get(&c.id).is_some_and(|m| m.0) {
                        // a talkback with Claude about it
                        Span::styled("✦ ", Style::new().fg(Color::Rgb(120, 100, 150)))
                    } else {
                        Span::styled(if unread { "● " } else { "  " }, Style::new().fg(Color::Cyan))
                    },
                    Span::styled(format!("{} ", kind_icon(c.kind())), Style::new().fg(self.icon_color(c))),
                    Span::styled(fit(&self.title(c), if c.is_muted() { name_w.saturating_sub(3) } else { name_w }), style),
                    Span::raw(if c.is_muted() { " 🔕" } else { "" }),
                    Span::styled(format!(" {time:>5}"), Style::new().fg(Color::DarkGray)),
                ]))
            })
            .collect();
        // yours on the right of the title, as Teams' avatar shows it
        let mine = self.presences.get(&self.me).map(presence_label);
        let me_label = mine.as_ref().map(|(c, l)| (*c, format!(" ● {} ", fit(l, 14).trim_end()))).filter(|_| area.width > 30);
        let mut block = Block::bordered()
            .title(title)
            .border_style(self.border(matches!(self.focus, Focus::List | Focus::Filter)));
        self.status_button = None;
        if let Some((color, label)) = &me_label {
            block = block.title_top(Line::styled(label.clone(), Style::new().fg(*color)).right_aligned());
            let w = width_of(label) as u16;
            self.status_button = Some(Rect::new(area.right().saturating_sub(w + 1), area.y, w, 1));
        }
        let framed = block.inner(area);
        f.render_widget(block, area);
        // the chips on top, as Teams' (not while picking where to forward)
        let chips = self.forwarding.is_none() as u16;
        let [chips_area, list_area] = Layout::vertical([Constraint::Length(chips), Constraint::Min(1)]).areas(framed);
        if chips == 1 {
            self.draw_chat_chips(f, chips_area);
        }
        let list = List::new(items).highlight_style(Style::new().bg(Color::Rgb(40, 44, 52)).add_modifier(Modifier::BOLD));
        f.render_stateful_widget(list, list_area, &mut self.list_state);
        if let Some(c) = self.chat_filter.filter(|_| self.rows().is_empty()) {
            let text = match c {
                chatfilter::ChatFilter::Unread => "  Nothing unread.",
                chatfilter::ChatFilter::Chats => "  No chats.",
                chatfilter::ChatFilter::Meetings => "  No meeting chats.",
            };
            f.render_widget(Paragraph::new(text).style(dim), list_area);
        }
        // whose presence the list shows: asked for as soon as they scroll in
        let rows = self.rows();
        let shown = rows.iter().skip(self.list_state.offset()).take(list_area.height as usize);
        self.list_people = shown
            .filter_map(|r| match r {
                ListRow::Conv(i) => Some(&self.convs[*i]),
                _ => None,
            })
            .filter(|c| c.kind() == ConversationKind::OneOnOne && c.id != ttuyrmsh_core::chatsvc::NOTES_ID)
            .filter_map(|c| c.other_member(&self.me))
            .collect();
        // and yours, for the list's title
        self.list_people.push(self.me.clone());
        if self.list_people.iter().any(|m| !self.presence_asked.contains(m)) {
            self.load_presences(false);
        }
    }
}
