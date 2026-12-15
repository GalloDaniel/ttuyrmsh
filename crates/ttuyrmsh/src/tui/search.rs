//! The search panel: the cache's results, then Teams' own (Ctrl+S).

use super::*;

impl App {
    /// Ctrl+F or the 🔍 in a chat's header: the search panel; the last
    /// results again after opening one of them.
    pub(super) fn open_search(&mut self) {
        if self.backend.cache.is_none() {
            self.status = "search needs the cache (it could not be opened)".into();
            return;
        }
        let back = Some(self.focus);
        // a new search starts in the open chat, as Teams' 🔍 in its header
        let here = self.open.clone().filter(|id| !is_panel(id));
        let mut st = self.search.take().unwrap_or_else(|| Search { scope: here, ..Search::default() });
        st.back = back;
        self.search = Some(st);
        self.focus = Focus::Search;
    }

    pub(super) fn key_search(&mut self, k: KeyEvent) {
        let Some(st) = self.search.as_mut() else {
            self.focus = Focus::List;
            return;
        };
        let mut changed = false;
        match k.code {
            KeyCode::Esc => {
                self.focus = st.back.filter(|f| *f != Focus::Search && (*f != Focus::Input || self.open.is_some())).unwrap_or(Focus::List);
                self.search = None;
                return;
            }
            KeyCode::Down => st.sel = (st.sel + 1).min(st.found.len().saturating_sub(1)),
            KeyCode::Up => st.sel = st.sel.saturating_sub(1),
            KeyCode::PageDown => st.sel = (st.sel + 10).min(st.found.len().saturating_sub(1)),
            KeyCode::PageUp => st.sel = st.sel.saturating_sub(10),
            KeyCode::Enter => return self.open_search_result(),
            // Teams' own search: what the cache never downloaded (each
            // press brings the next page)
            KeyCode::Char('s') if k.modifiers.contains(KeyModifiers::CONTROL) => return self.search_server(),
            // this chat / every chat
            KeyCode::Tab => {
                st.scope = match st.scope.take() {
                    Some(_) => None,
                    None => self.open.clone().filter(|id| !is_panel(id)),
                };
                changed = true;
            }
            KeyCode::Backspace => changed = st.query.pop().is_some(),
            KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                st.query.clear();
                changed = true;
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                st.query.push(c);
                changed = true;
            }
            _ => {}
        }
        if changed {
            let q = st.query.clone();
            st.sel = 0;
            st.cloud.clear();
            st.server = None;
            st.server_loading = false;
            st.found = match &self.backend.cache {
                Some(cache) if q.trim().chars().count() >= 2 => cache.search_in(&q, st.scope.as_deref(), 200).unwrap_or_default(),
                _ => Vec::new(),
            };
        }
    }

    /// Asks Teams' search for the words (the next page when asked before).
    pub(super) fn search_server(&mut self) {
        let Some(st) = self.search.as_mut() else { return };
        let q = st.query.trim().to_string();
        if q.chars().count() < 2 || st.server_loading {
            return;
        }
        let from = match st.server {
            Some((next, total)) if u64::from(next) >= total => {
                self.status = "Teams' search has nothing more".into();
                return;
            }
            Some((next, _)) => next,
            None => 0,
        };
        st.server_loading = true;
        let scope = st.scope.clone();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async {
                let mut s = b.session.lock().await;
                s.ensure_fresh(&b.http).await?;
                ttuyrmsh_core::search::messages(&b.http, &mut s, &q, scope.as_deref(), from, SERVER_PAGE).await
            }
            .await;
            let _ = tx.send(Msg::ServerSearch(q, scope, from, res));
        });
    }

    /// Teams' results join the cache's, newest first; the ones the cache
    /// had already stay as they were.
    pub(super) fn server_found(&mut self, q: String, scope: Option<String>, from: u32, res: Result<ttuyrmsh_core::search::Found>) {
        let Some(st) = self.search.as_mut() else { return };
        if st.query.trim() != q || st.scope != scope {
            return;
        }
        st.server_loading = false;
        match res {
            Ok(found) => {
                let n = found.messages.len() as u32;
                st.server = Some((from + n.max(1), if n == 0 { 0 } else { found.total }));
                let sel = st.found.get(st.sel).and_then(|(_, m)| m.id.clone());
                let have: HashSet<String> = st.found.iter().filter_map(|(_, m)| m.id.clone()).collect();
                for (conv, m) in found.messages {
                    if let Some(id) = m.id.clone().filter(|id| !have.contains(id)) {
                        st.cloud.insert(id);
                        st.found.push((conv, m));
                    }
                }
                st.found.sort_by_key(|(_, m)| std::cmp::Reverse(m.sort_key().0));
                st.sel = sel.and_then(|id| st.found.iter().position(|(_, m)| m.id.as_deref() == Some(id.as_str()))).unwrap_or(0);
                self.status = format!("Teams' search: {} of {}", from + n, found.total);
            }
            Err(e) => self.status = format!("Teams' search: {e:#}"),
        }
    }

    /// Enter on a search result: its chat, with the message selected.
    pub(super) fn open_search_result(&mut self) {
        let Some(st) = self.search.take() else { return };
        let Some((conv, m)) = st.found.get(st.sel).cloned() else {
            self.search = Some(st);
            return;
        };
        let Some(mid) = m.id.clone() else { return };
        if self.conv(&conv).is_none() {
            self.status = "that chat isn't in your chat list".into();
            self.search = Some(st);
            return;
        }
        self.filter.clear();
        self.select_id(Some(&conv));
        self.open_conv(&conv);
        self.jump_to = Some((conv, mid, 0));
        self.try_jump();
        // back to the same results with Ctrl+F
        self.search = Some(Search { sel: st.sel, ..st });
        if self.focus == Focus::Search {
            self.focus = Focus::Input;
        }
    }

    /// The search panel: the words, then each message found (chat, when,
    /// who, and the text around the first word).
    pub(super) fn draw_search(&mut self, f: &mut Frame, area: Rect) {
        self.chat_area = Rect::default();
        self.input_area = Rect::default();
        let Some(st) = &self.search else { return };
        let count = match (st.found.len(), st.server) {
            _ if st.query.trim().chars().count() < 2 => String::new(),
            _ if st.server_loading => " · asking Teams… ".into(),
            (n, Some((_, total))) => format!(" · {n} shown, Teams has {total} · Ctrl+S more "),
            (0, None) => " · nothing here · Ctrl+S ask Teams ".into(),
            (200, None) => " · the newest 200 · Ctrl+S ask Teams ".into(),
            (n, None) => format!(" · {n} found · Ctrl+S ask Teams "),
        };
        let title = match st.scope.as_deref().and_then(|id| self.conv(id)) {
            Some(c) => format!(" Search in {} ", fit(&self.title(c), 40).trim_end()),
            None => " Search messages ".into(),
        };
        let block = Block::bordered()
            .title(Line::from(vec![
                Span::styled(title, Style::new().add_modifier(Modifier::BOLD)),
                Span::styled(count, Style::new().fg(Color::DarkGray)),
            ]))
            .border_style(self.border(true));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let width = inner.width as usize;
        let dim = Style::new().fg(Color::DarkGray);
        let mut lines = vec![
            Line::from(vec![Span::styled(" 🔍 ", dim), Span::raw(st.query.clone())]),
            Line::styled("─".repeat(width), Style::new().fg(Color::Rgb(60, 60, 60))),
        ];
        if st.query.trim().chars().count() < 2 {
            let what = if st.scope.is_some() { "in this chat (Tab: every chat)" } else { "in every chat (Tab: just the open one)" };
            lines.push(Line::styled(format!("  Type words to find messages {what}; 2+ letters, accents and case don't matter."), dim));
            lines.push(Line::styled("  It searches what is on this computer: chats the history download has reached.", dim));
            lines.push(Line::styled("  Ctrl+S asks Teams' own search too (☁ marks what the cache did not have).", dim));
        }
        let words: Vec<String> = fold(&st.query).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect();
        // two lines a result; keep the selected one on screen
        let per = 3usize;
        let room = (inner.height as usize).saturating_sub(lines.len()) / per;
        let first = st.sel.saturating_sub(room.saturating_sub(1));
        for (i, (conv, m)) in st.found.iter().enumerate().skip(first).take(room.max(1)) {
            let on = i == st.sel;
            let bg = if on { Style::new().bg(Color::Rgb(45, 50, 70)) } else { Style::new() };
            let chat = self.conv(conv).map(|c| self.title(c)).unwrap_or_else(|| "(not in your list)".into());
            let who = if m.sender_mri() == Some(self.me.as_str()) { "you".to_string() } else { self.sender_name(m) };
            let cloud = if m.id.as_ref().is_some_and(|id| st.cloud.contains(id)) { "☁ " } else { "" };
            let head = format!(" {cloud}{} · {} · {}", chat, crate::util::dated_time(m.time()), who);
            lines.push(Line::from(Span::styled(fit(&head, width), bg.add_modifier(Modifier::BOLD))));
            lines.push(snippet_line(&html::to_plain(m.content.as_deref().unwrap_or("")), &words, width, bg));
            lines.push(Line::from(""));
        }
        f.render_widget(Paragraph::new(lines), inner);
        let x = (inner.x as usize + 4 + width_of(&st.query)).min(inner.right().saturating_sub(1) as usize) as u16;
        f.set_cursor_position((x, inner.y));
    }
}
