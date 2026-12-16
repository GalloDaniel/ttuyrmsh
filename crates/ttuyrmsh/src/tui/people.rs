//! People: the people panel of a chat (members, rename, add, leave) and new chats.

use super::*;

impl App {
    /// The people panel of the open group chat.
    pub(super) fn open_members(&mut self) {
        let Some(conv) = self.open.clone() else { return };
        if self.conv(&conv).is_none_or(|c| !matches!(c.kind(), ConversationKind::Group | ConversationKind::Meeting)) {
            self.status = "the people panel is for group and meeting chats".into();
            return;
        }
        if self.fresh.contains_key(&conv) {
            self.status = "send a first message to make the group, then change it".into();
            return;
        }
        self.load_info(&conv);
        let members = self.info.get(&conv).map(|i| i.thread.members.clone()).unwrap_or_default();
        self.ask_presence(members);
        self.members = Some(Members { conv, sel: 2, mode: MembersMode::Browse, armed: None });
        self.focus = Focus::Members;
    }

    /// Presence of these people, if not asked yet.
    pub(super) fn ask_presence(&mut self, mris: Vec<String>) {
        let mris: Vec<String> = mris.into_iter().filter(|m| *m != self.me && self.presence_asked.insert(m.clone())).collect();
        if mris.is_empty() {
            return;
        }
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

    /// The panel's rows: rename, add, everyone (you first, then by name),
    /// leave.
    pub(super) fn member_rows(&self, conv: &str) -> Vec<MemberRow> {
        let mut people: Vec<String> = self.info.get(conv).map(|i| i.thread.members.clone()).unwrap_or_default();
        people.sort_by_key(|m| (*m != self.me, fold(self.names.get(m).unwrap_or("~"))));
        let mut rows = vec![MemberRow::Rename, MemberRow::Add];
        rows.extend(people.into_iter().map(MemberRow::Person));
        rows.push(MemberRow::Leave);
        rows
    }

    pub(super) fn close_members(&mut self) {
        self.members = None;
        self.focus = if self.open.is_some() { Focus::Input } else { Focus::List };
    }

    pub(super) fn key_members(&mut self, k: KeyEvent) {
        let Some(st) = self.members.as_ref() else { return self.close_members() };
        let conv = st.conv.clone();
        if self.open.as_deref() != Some(conv.as_str()) {
            return self.close_members();
        }
        let rows = self.member_rows(&conv);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let Some(st) = self.members.as_mut() else { return };
        match &mut st.mode {
            MembersMode::Rename(name) => match k.code {
                KeyCode::Esc => st.mode = MembersMode::Browse,
                KeyCode::Enter => {
                    let name = name.trim().to_string();
                    st.mode = MembersMode::Browse;
                    self.group_action(&conv, GroupAction::Rename(name));
                }
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char('u') if ctrl => name.clear(),
                KeyCode::Char(c) if !ctrl => name.push(c),
                _ => {}
            },
            MembersMode::Own(mri, tags, text) => match k.code {
                KeyCode::Esc => st.mode = MembersMode::Browse,
                KeyCode::Enter => {
                    let (mri, tags, text) = (mri.clone(), *tags, text.clone());
                    st.mode = MembersMode::Browse;
                    if tags {
                        self.set_tags(&mri, &text);
                    } else {
                        self.set_nick(&mri, &text);
                    }
                }
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char('u') if ctrl => text.clear(),
                KeyCode::Char(c) if !ctrl => text.push(c),
                _ => {}
            },
            MembersMode::Add(q, n) => {
                let (q, n) = (q.clone(), *n);
                match k.code {
                    KeyCode::Esc => st.mode = MembersMode::Browse,
                    KeyCode::Down => st.mode = MembersMode::Add(q, n + 1),
                    KeyCode::Up => st.mode = MembersMode::Add(q, n.saturating_sub(1)),
                    KeyCode::Backspace => {
                        let mut q = q;
                        q.pop();
                        st.mode = MembersMode::Add(q, 0);
                    }
                    KeyCode::Char(c) if !ctrl => st.mode = MembersMode::Add(format!("{q}{c}"), 0),
                    KeyCode::Enter => {
                        let members: Vec<String> = rows.iter().filter_map(|r| if let MemberRow::Person(m) = r { Some(m.clone()) } else { None }).collect();
                        let found = self.people_matches(&q, &members);
                        if let Some((mri, name)) = found.get(n.min(found.len().saturating_sub(1))).cloned() {
                            if let Some(st) = self.members.as_mut() {
                                st.mode = MembersMode::Browse;
                            }
                            if self.names.get(&mri).is_none() {
                                self.names.insert(mri.clone(), name.clone());
                            }
                            self.group_action(&conv, GroupAction::Add(vec![html::Mention { name, mri, contact: false }]));
                        }
                        return;
                    }
                    _ => {}
                }
                self.search_people();
            }
            MembersMode::Browse => {
                let row = rows.get(st.sel).cloned();
                // anything but a second press disarms
                let armed = st.armed.take();
                match k.code {
                    KeyCode::Esc => self.close_members(),
                    KeyCode::Down | KeyCode::Char('j') => st.sel = (st.sel + 1).min(rows.len().saturating_sub(1)),
                    KeyCode::Up | KeyCode::Char('k') => st.sel = st.sel.saturating_sub(1),
                    KeyCode::Enter | KeyCode::Delete | KeyCode::Char('x') => {
                        let sel = st.sel;
                        self.member_action(&conv, sel, row, armed == Some(sel), k.code != KeyCode::Enter);
                    }
                    // our own layer, on someone: a nickname, tags
                    KeyCode::Char(c @ ('n' | '#')) => {
                        if let Some(MemberRow::Person(m)) = row.filter(|r| !matches!(r, MemberRow::Person(m) if *m == self.me)) {
                            let text = if c == '#' { self.tags_of(&m).join(" ") } else { self.names.nick(&m).unwrap_or_default().to_string() };
                            if let Some(st) = self.members.as_mut() {
                                st.mode = MembersMode::Own(m, c == '#', text);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Enter (or Delete / x: remove) on a row of the people panel.
    pub(super) fn member_action(&mut self, conv: &str, sel: usize, row: Option<MemberRow>, confirmed: bool, remove: bool) {
        let arm = |app: &mut Self, what: String| {
            if let Some(st) = app.members.as_mut() {
                st.armed = Some(sel);
            }
            app.status = what;
        };
        match row {
            Some(MemberRow::Rename) => {
                let now = self.conv(conv).and_then(|c| c.topic().map(str::to_string)).unwrap_or_default();
                if let Some(st) = self.members.as_mut() {
                    st.mode = MembersMode::Rename(now);
                }
            }
            Some(MemberRow::Add) => {
                if let Some(st) = self.members.as_mut() {
                    st.mode = MembersMode::Add(String::new(), 0);
                }
            }
            Some(MemberRow::Person(m)) if m == self.me => self.status = "that's you: \"Leave the group\" is at the bottom".into(),
            Some(MemberRow::Person(m)) if remove => {
                let name = self.names.get(&m).unwrap_or("?").to_string();
                if confirmed {
                    self.group_action(conv, GroupAction::Remove(vec![html::Mention { name, mri: m, contact: false }]));
                } else {
                    arm(self, format!("Delete (or x) again to remove {name} from the group · anything else keeps them"));
                }
            }
            Some(MemberRow::Person(m)) => {
                // Enter on someone: your chat with them
                self.members = None;
                self.chat_with(m);
            }
            Some(MemberRow::Leave) if confirmed => {
                self.members = None;
                self.focus = Focus::List;
                self.group_action(conv, GroupAction::Leave);
            }
            Some(MemberRow::Leave) => arm(self, "Enter again to leave the group (you stop getting its messages)".into()),
            None => {}
        }
    }

    /// The people panel, over the top right of the conversation.
    pub(super) fn draw_members(&mut self, f: &mut Frame, over: Rect) {
        self.members_hits.clear();
        let Some(st) = &self.members else { return };
        let rows = self.member_rows(&st.conv);
        let w = over.width.min(48);
        let list_h = rows.len() as u16 + 3;
        let extra = match &st.mode {
            MembersMode::Add(..) => 8,
            MembersMode::Rename(_) | MembersMode::Own(..) => 2,
            MembersMode::Browse => 0,
        };
        let h = (list_h + extra).min(over.height);
        let area = Rect::new(over.right().saturating_sub(w), over.y, w, h);
        self.members_area = area;
        f.render_widget(Clear, area);
        let block = Block::bordered()
            .title(Span::styled(format!(" 👥 People ({}) ", rows.len() - 3), Style::new().add_modifier(Modifier::BOLD)))
            .title_bottom(Line::styled(" Esc close ", Style::new().fg(Color::DarkGray)))
            .border_style(self.border(true));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let width = inner.width as usize;
        let role_of = |m: &str| self.info.get(&st.conv).and_then(|i| member_role(&i.thread, m));
        let sel_style = Style::new().bg(Color::Rgb(70, 80, 120)).fg(Color::White);
        let action = Style::new().fg(Color::Rgb(150, 190, 230));
        let mut lines: Vec<Line> = Vec::new();
        let mut row_of_line: Vec<Option<usize>> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let on = i == st.sel && st.mode == MembersMode::Browse;
            let armed = st.armed == Some(i);
            let line = match r {
                MemberRow::Rename => Line::styled(fit(" ✎ Rename the group", width), if on { sel_style } else { action }),
                MemberRow::Add => Line::styled(fit(" + Add people", width), if on { sel_style } else { action }),
                MemberRow::Leave => Line::styled(
                    fit(if armed { " ↩ Enter again to leave" } else { " ↩ Leave the group" }, width),
                    if on { sel_style } else { Style::new().fg(Color::Rgb(220, 120, 120)) },
                ),
                MemberRow::Person(m) => {
                    let me = *m == self.me;
                    let name = if me { format!("{} (you)", self.display_name) } else { self.names.get(m).unwrap_or("…").to_string() };
                    let dot = if me { Color::Rgb(90, 190, 90) } else { self.presences.get(m).and_then(presence_color).unwrap_or(Color::DarkGray) };
                    let tail = if armed { "  Delete again: remove" } else if on && !me { "  Enter chat · Del remove" } else { "" };
                    let base = if on { sel_style } else { Style::new() };
                    let mut role = role_of(m).map(|r| format!(" · {r}")).unwrap_or_default();
                    for t in self.tags_of(m) {
                        role.push_str(&format!(" #{t}"));
                    }
                    let room = width.saturating_sub(3 + width_of(tail));
                    let name = format!("{}{}", fit(&name, room.saturating_sub(width_of(&role))).trim_end(), role);
                    Line::from(vec![
                        Span::styled(" ● ", base.fg(dot)),
                        Span::styled(fit(&name, room), base),
                        Span::styled(tail.to_string(), base.fg(if armed { Color::Rgb(230, 120, 120) } else { Color::Gray })),
                    ])
                }
            };
            if i == 2 {
                lines.push(Line::styled("─".repeat(width), Style::new().fg(Color::Rgb(60, 60, 60))));
                row_of_line.push(None);
            }
            if matches!(r, MemberRow::Leave) {
                lines.push(Line::styled("─".repeat(width), Style::new().fg(Color::Rgb(60, 60, 60))));
                row_of_line.push(None);
            }
            lines.push(line);
            row_of_line.push(Some(i));
            // what the open row asks for, right under it
            match (&st.mode, r) {
                (MembersMode::Rename(name), MemberRow::Rename) => {
                    lines.push(Line::from(vec![Span::styled("   name: ", Style::new().fg(Color::DarkGray)), Span::raw(name.clone()), Span::styled("▏", Style::new().fg(Color::White))]));
                    lines.push(Line::styled("   Enter save · empty: members' names · Esc", Style::new().fg(Color::DarkGray)));
                    row_of_line.extend([None, None]);
                }
                (MembersMode::Own(who, tags, text), MemberRow::Person(m)) if who == m => {
                    let label = if *tags { "   tags: " } else { "   nickname: " };
                    lines.push(Line::from(vec![Span::styled(label, Style::new().fg(Color::DarkGray)), Span::raw(text.clone()), Span::styled("▏", Style::new().fg(Color::White))]));
                    let help = if *tags { "   only here · e.g. billing backend · Enter · Esc" } else { "   only here · empty: their name · Enter · Esc" };
                    lines.push(Line::styled(help, Style::new().fg(Color::DarkGray)));
                    row_of_line.extend([None, None]);
                }
                (MembersMode::Add(q, n), MemberRow::Add) => {
                    lines.push(Line::from(vec![Span::styled("   name: ", Style::new().fg(Color::DarkGray)), Span::raw(q.clone()), Span::styled("▏", Style::new().fg(Color::White))]));
                    row_of_line.push(None);
                    let members: Vec<String> = rows.iter().filter_map(|r| if let MemberRow::Person(m) = r { Some(m.clone()) } else { None }).collect();
                    let found = self.people_matches(q, &members);
                    let shown = found.len().min(6);
                    for (j, (_, name)) in found.iter().take(6).enumerate() {
                        let st = if j == (*n).min(shown.saturating_sub(1)) { sel_style } else { Style::new() };
                        lines.push(Line::styled(fit(&format!("     {name}"), width), st));
                        row_of_line.push(None);
                    }
                    if q.trim().chars().count() >= 2 && found.is_empty() {
                        lines.push(Line::styled(if self.people_asking.is_some() { "     searching…" } else { "     nobody found" }, Style::new().fg(Color::DarkGray)));
                        row_of_line.push(None);
                    }
                    lines.push(Line::styled("   Enter add · Esc", Style::new().fg(Color::DarkGray)));
                    row_of_line.push(None);
                }
                _ => {}
            }
        }
        // keep the selected row in view
        let height = inner.height as usize;
        let sel_line = row_of_line.iter().position(|r| *r == Some(st.sel)).unwrap_or(0);
        let skip = (sel_line + 3).saturating_sub(height).min(lines.len().saturating_sub(height));
        for (k, r) in row_of_line.iter().enumerate().skip(skip).take(height) {
            if let Some(i) = r {
                self.members_hits.push((inner.y + (k - skip) as u16, *i));
            }
        }
        f.render_widget(Paragraph::new(lines.into_iter().skip(skip).collect::<Vec<_>>()), inner);
    }

    /// Renames, adds, removes or leaves, in the background; the status
    /// says how it went and the chat's people and name reload.
    pub(super) fn group_action(&mut self, conv: &str, action: GroupAction) {
        let (b, tx, conv, me) = (self.backend.clone(), self.tx.clone(), conv.to_string(), self.me.clone());
        let names = |p: &[html::Mention]| p.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ");
        let (doing, done) = match &action {
            GroupAction::Rename(t) if t.trim().is_empty() => ("renaming back to the members' names…".to_string(), "renamed".to_string()),
            GroupAction::Rename(t) => (format!("renaming to {t}…"), "renamed".into()),
            GroupAction::Add(p) => (format!("adding {}…", names(p)), format!("added {}", names(p))),
            GroupAction::Remove(p) => (format!("removing {}…", names(p)), format!("removed {}", names(p))),
            GroupAction::Leave => ("leaving…".into(), String::new()),
        };
        self.status = doing;
        tokio::spawn(async move {
            let res = async {
                let client = b.client().await?;
                match &action {
                    GroupAction::Rename(t) => client.rename(&conv, t).await?,
                    GroupAction::Add(p) => {
                        for m in p {
                            client.add_member(&conv, &m.mri).await?;
                        }
                    }
                    GroupAction::Remove(p) => {
                        for m in p {
                            client.remove_member(&conv, &m.mri).await?;
                        }
                    }
                    GroupAction::Leave => client.remove_member(&conv, &me).await?,
                }
                anyhow::Ok(())
            }
            .await;
            match res {
                Ok(()) if matches!(action, GroupAction::Leave) => {
                    let _ = tx.send(Msg::Left(conv));
                }
                Ok(()) => {
                    let _ = tx.send(Msg::Status(done));
                    let _ = tx.send(Msg::GroupChanged(conv));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Status(format!("{e:#}")));
                    let _ = tx.send(Msg::GroupChanged(conv));
                }
            }
        });
    }

    /// People for the new chat box: known names, then the organization's
    /// answer; not you, not who is picked already.
    pub(super) fn new_chat_matches(&self) -> Vec<(String, String)> {
        let Some(n) = &self.new_chat else { return Vec::new() };
        let picked: Vec<String> = n.picked.iter().map(|(m, _)| m.clone()).collect();
        self.people_matches(&n.query, &picked)
    }

    /// People whose name has every typed word as a word start: known names,
    /// then the organization's answer; not you, not `skip`.
    pub(super) fn people_matches(&self, query: &str, skip: &[String]) -> Vec<(String, String)> {
        let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let fits = |name: &str| {
            let name_words: Vec<String> = fold(name).split_whitespace().map(str::to_string).collect();
            words.iter().all(|w| name_words.iter().any(|x| x.starts_with(w.as_str())))
        };
        let mut out: Vec<(String, String)> = Vec::new();
        let mut add = |m: &str, name: &str| {
            if m != self.me && fits(name) && !out.iter().any(|(x, _)| x == m) && !skip.iter().any(|x| x == m) {
                out.push((m.to_string(), name.to_string()));
            }
        };
        let mut known: Vec<(&str, &str)> = self.names.iter().filter(|(m, _)| m.starts_with("8:orgid:")).collect();
        known.sort_by_key(|(_, name)| fold(name));
        for (m, name) in known {
            add(m, name);
        }
        let fq = fold(query.trim());
        let found = self.people_found.iter().filter(|(k, _)| fq.starts_with(k.as_str())).max_by_key(|(k, _)| k.len()).map(|(_, v)| v);
        for (m, name) in found.into_iter().flatten() {
            add(m, name);
        }
        out.truncate(10);
        out
    }

    pub(super) fn key_new_chat(&mut self, k: KeyEvent) {
        let found = self.new_chat_matches();
        let Some(n) = self.new_chat.as_mut() else {
            self.focus = Focus::List;
            return;
        };
        match k.code {
            KeyCode::Esc => {
                self.new_chat = None;
                self.focus = Focus::List;
            }
            // Tab with nothing to pick: to the group's name and back
            KeyCode::Tab if found.is_empty() || n.naming => n.naming = !n.naming,
            KeyCode::Enter if n.naming => n.naming = false,
            KeyCode::Backspace if n.naming => {
                n.topic.pop();
            }
            KeyCode::Char(c) if n.naming && !k.modifiers.contains(KeyModifiers::CONTROL) => n.topic.push(c),
            KeyCode::Down => n.sel = (n.sel + 1).min(found.len().saturating_sub(1)),
            KeyCode::Up => n.sel = n.sel.saturating_sub(1),
            KeyCode::Enter | KeyCode::Tab if !found.is_empty() => {
                n.picked.push(found[n.sel.min(found.len() - 1)].clone());
                n.query.clear();
                n.sel = 0;
            }
            KeyCode::Enter if n.query.trim().is_empty() && !n.picked.is_empty() => self.start_new_chat(),
            KeyCode::Backspace if n.query.is_empty() => {
                n.picked.pop();
            }
            KeyCode::Backspace => {
                n.query.pop();
                n.sel = 0;
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                n.query.push(c);
                n.sel = 0;
            }
            _ => {}
        }
        self.search_people();
    }

    /// The new chat box: who is picked, the name being typed, and matches.
    pub(super) fn draw_new_chat(&mut self, f: &mut Frame, area: Rect) {
        self.chat_area = Rect::default();
        self.input_area = Rect::default();
        let block = Block::bordered()
            .title(Span::styled(" New chat ", Style::new().add_modifier(Modifier::BOLD)))
            .border_style(self.border(true));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(n) = &self.new_chat else { return };
        let chip = Style::new().bg(Color::Rgb(50, 60, 90)).fg(Color::White);
        let mut to = vec![Span::styled(" To: ", Style::new().fg(Color::DarkGray))];
        for (_, name) in &n.picked {
            to.push(Span::styled(format!(" {name} "), chip));
            to.push(Span::raw(" "));
        }
        to.push(Span::raw(n.query.clone()));
        let cursor_x = to.iter().map(|s| width_of(&s.content)).sum::<usize>();
        let name = vec![Span::styled(" Group name: ", Style::new().fg(Color::DarkGray)), Span::raw(n.topic.clone())];
        let name_x = name.iter().map(|s| width_of(&s.content)).sum::<usize>();
        let (cursor_x, cursor_y) = if n.naming { (name_x, 0) } else { (cursor_x, 1) };
        let mut lines = vec![Line::from(name), Line::from(to), Line::from("")];
        let found = self.new_chat_matches();
        let asking = self.people_asking.is_some();
        if n.query.trim().is_empty() {
            let what = match n.picked.len() {
                0 => "Type a name to find people in your organization. Tab: the group's name.".to_string(),
                1 if n.topic.trim().is_empty() => "Enter opens your chat with them; add more people (or a name, Tab) for a group.".to_string(),
                k => format!("Enter starts a group of {} (made when you send the first message).", k + 1),
            };
            lines.push(Line::styled(format!("  {what}"), Style::new().fg(Color::DarkGray)));
        } else if found.is_empty() {
            lines.push(Line::styled(if asking { "  searching…" } else { "  nobody found" }, Style::new().fg(Color::DarkGray)));
        }
        let sel = n.sel.min(found.len().saturating_sub(1));
        for (i, (m, name)) in found.iter().enumerate() {
            let st = if i == sel { Style::new().bg(Color::Rgb(70, 80, 120)).fg(Color::White) } else { Style::new() };
            let chat = self.conv(&ttuyrmsh_core::chatsvc::one_on_one_id(&self.me, m)).is_some();
            let mut spans = vec![Span::styled(format!("  {name}  "), st)];
            if chat {
                spans.push(Span::styled("· you have a chat", Style::new().fg(Color::DarkGray)));
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), inner);
        let x = (inner.x as usize + cursor_x).min(inner.right().saturating_sub(1) as usize) as u16;
        f.set_cursor_position((x, inner.y + cursor_y));
    }

    /// A chat made here, as the list shows it until the service has it.
    pub(super) fn fresh_conv(&self, id: &str) -> Option<Conversation> {
        let f = self.fresh.get(id)?;
        let topic = if f.members.is_some() || f.creating { f.title.clone() } else { String::new() };
        serde_json::from_value(json!({
            "id": id,
            "threadProperties": if topic.is_empty() { json!({}) } else { json!({ "topic": topic }) },
            "properties": {},
        }))
        .ok()
    }

    /// Enter in the new chat box: one person opens your 1:1 (made by its
    /// first message when new), more make a group with the first message.
    pub(super) fn start_new_chat(&mut self) {
        let Some(n) = self.new_chat.take() else { return };
        for (m, name) in &n.picked {
            if self.names.get(m).is_none() {
                self.names.insert(m.clone(), name.clone());
            }
        }
        let topic = n.topic.trim().to_string();
        let id = if let ([(mri, _)], true) = (n.picked.as_slice(), topic.is_empty()) {
            let id = ttuyrmsh_core::chatsvc::one_on_one_id(&self.me, mri);
            if self.conv(&id).is_none() {
                self.fresh.insert(id.clone(), Fresh { members: None, creating: false, title: String::new(), named: false });
            }
            id
        } else {
            let id = format!("new:group:{}", chrono::Utc::now().timestamp_millis());
            let named = !topic.is_empty();
            let title = if named { topic } else { n.picked.iter().map(|(_, name)| name.split_whitespace().next().unwrap_or(name).to_string()).collect::<Vec<_>>().join(", ") };
            let members = n.picked.iter().map(|(m, _)| m.clone()).collect();
            self.fresh.insert(id.clone(), Fresh { members: Some(members), creating: false, title, named });
            id
        };
        if self.conv(&id).is_none() {
            if let Some(c) = self.fresh_conv(&id) {
                self.convs.push(c);
            }
        }
        self.filter.clear();
        self.sort_convs();
        self.select_id(Some(&id));
        self.open_conv(&id);
        if self.fresh.contains_key(&id) {
            self.status = "new chat: nobody sees it until you send the first message".into();
        }
    }

    /// Opens your 1:1 chat with `mri` (made by its first message when new);
    /// yourself: your notes.
    pub(super) fn chat_with(&mut self, mri: String) {
        let id = if mri == self.me { ttuyrmsh_core::chatsvc::NOTES_ID.to_string() } else { ttuyrmsh_core::chatsvc::one_on_one_id(&self.me, &mri) };
        if self.conv(&id).is_none() {
            self.fresh.insert(id.clone(), Fresh { members: None, creating: false, title: String::new(), named: false });
            if let Some(c) = self.fresh_conv(&id) {
                self.convs.push(c);
            }
            self.sort_convs();
        }
        self.filter.clear();
        self.select_id(Some(&id));
        self.open_conv(&id);
    }
}
