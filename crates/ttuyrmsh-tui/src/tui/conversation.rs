//! The open conversation: its messages loaded and drawn, the selection and what it does (reply, react, forward, pin, edit, delete), the pinned bar.

use super::*;

impl App {
    /// Header data: members and meeting details; for 1:1 chats the other
    /// person's presence and profile.
    pub(super) fn load_info(&mut self, id: &str) {
        if is_panel(id) || self.fresh.contains_key(id) || !self.info_loading.insert(id.to_string()) {
            return;
        }
        let other = self
            .conv(id)
            .filter(|c| c.kind() == ConversationKind::OneOnOne && c.id != ttuyrmsh_core::chatsvc::NOTES_ID)
            .and_then(|c| c.other_member(&self.me));
        let (b, tx, id) = (self.backend.clone(), self.tx.clone(), id.to_string());
        tokio::spawn(async move {
            let res = async {
                let client = b.client().await?;
                let thread = client.thread_info(&id).await.unwrap_or_default();
                let horizons = if thread.members.len() <= SEEN_MAX_MEMBERS && !id.starts_with("48:") {
                    client.read_horizons(&id).await.unwrap_or_default()
                } else {
                    Vec::new()
                };
                let mut pinned_msgs = HashMap::new();
                for mid in thread.pinned.iter().take(PINNED_SHOWN) {
                    if let Ok(m) = client.message(&id, mid).await {
                        pinned_msgs.insert(mid.clone(), m);
                    }
                }
                let (presence, profile) = match other {
                    Some(other) => {
                        let mut s = b.session.lock().await;
                        let presence = teams::presence(&b.http, &mut s, std::slice::from_ref(&other))
                            .await
                            .ok()
                            .and_then(|mut p| p.remove(&other));
                        let profile = fetch_short_profiles(&b.http, &s, &[other])
                            .await
                            .ok()
                            .and_then(|v| v.into_iter().next());
                        (presence, profile)
                    }
                    None => (None, None),
                };
                Ok(ConvInfo { thread, presence, profile, pinned_msgs, horizons, fetched: std::time::Instant::now() })
            }
            .await;
            let _ = tx.send(Msg::Info(id, res.map(Box::new)));
        });
    }

    /// The page before the oldest loaded one (scrolling up).
    pub(super) fn load_older(&mut self, id: &str) {
        // the disk first, down to where it has no holes
        if let (Some(cache), Some(oldest)) = (self.backend.cache.clone(), self.oldest_loaded(id)) {
            if let Some(chain) = cache.chain(id).ok().flatten().filter(|c| oldest > c.floor) {
                let page: Vec<Message> = cache
                    .messages_before(id, Some(oldest), HISTORY_PAGE)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|m| m.sort_key().0 >= chain.floor)
                    .collect();
                if !page.is_empty() {
                    self.remember_people(&page);
                    merge(self.history.entry(id.to_string()).or_default(), page);
                    self.older.insert(id.to_string(), chain.link);
                    self.try_jump();
                    return;
                }
            }
        }
        let Some(Some(link)) = self.older.get(id).cloned() else { return };
        if !self.loading_older.insert(id.to_string()) {
            return;
        }
        let (b, tx, id) = (self.backend.clone(), self.tx.clone(), id.to_string());
        tokio::spawn(async move {
            let res = async { b.client().await?.older_page_tracked(&id, &link).await }.await;
            let _ = tx.send(Msg::History(id, res, true));
        });
    }

    /// At the top of the conversation with more history: fetch it.
    pub(super) fn maybe_load_older(&mut self) {
        let Some(id) = self.open.clone() else { return };
        if is_panel(&id) || !self.history.contains_key(&id) || self.drawn.0 != id {
            return;
        }
        if self.scroll + self.view_height >= self.drawn.1 {
            self.load_older(&id);
        }
    }

    /// After a chat opened from Saved: select the message once it's loaded,
    /// fetching older pages until it is.
    pub(super) fn try_jump(&mut self) {
        let Some((conv, mid, tries)) = self.jump_to.clone() else { return };
        if self.open.as_deref() != Some(conv.as_str()) {
            self.jump_to = None;
            return;
        }
        let Some(h) = self.history.get(&conv) else { return };
        if let Some(m) = h.iter().find(|m| m.id.as_deref() == Some(mid.as_str())) {
            self.selected_msg = Some(bubbles::key(m));
            self.focus = Focus::Messages;
            self.follow_selection = true;
            self.jump_to = None;
            return;
        }
        match self.older.get(&conv) {
            _ if self.has_older(&conv) && tries < 40 => {
                if !self.loading_older.contains(&conv) {
                    self.jump_to = Some((conv.clone(), mid, tries + 1));
                    self.load_older(&conv);
                }
            }
            Some(_) => {
                self.jump_to = None;
                self.status = "couldn't find that message in the chat".into();
            }
            None => {}
        }
    }

    pub(super) fn load_history(&mut self, id: &str) {
        if self.fresh.contains_key(id) {
            self.history.entry(id.to_string()).or_default();
            return;
        }
        if !self.loading.insert(id.to_string()) {
            return;
        }
        let (b, tx, id) = (self.backend.clone(), self.tx.clone(), id.to_string());
        tokio::spawn(async move {
            let res = async { b.client().await?.latest_page_tracked(&id, HISTORY_PAGE).await }.await;
            let res = res.map(|(page, restarted)| {
                if let Some(floor) = restarted {
                    let _ = tx.send(Msg::HistoryGap(id.clone(), floor));
                }
                page
            });
            let _ = tx.send(Msg::History(id, res, false));
        });
    }

    pub(super) fn mark_read(&self, id: &str, message: &Message) {
        let (b, id, message) = (self.backend.clone(), id.to_string(), message.clone());
        tokio::spawn(async move {
            if let Ok(c) = b.client().await {
                let _ = c.mark_read(&id, &message).await;
            }
        });
    }

    /// Names to look up for forwarded messages and thread/call events.
    pub(super) fn remember_people(&mut self, msgs: &[Message]) {
        let people = people_in(msgs);
        if !people.is_empty() {
            self.resolve_mris(people);
        }
    }

    /// Oldest message id shown for `id`.
    pub(super) fn oldest_loaded(&self, id: &str) -> Option<u64> {
        self.history.get(id)?.iter().filter_map(|m| m.id.as_deref()?.parse::<u64>().ok()).min()
    }

    /// Whether there is history above what is shown: on disk, or at the service.
    pub(super) fn has_older(&self, id: &str) -> bool {
        let on_disk = self
            .backend
            .cache
            .as_ref()
            .and_then(|c| c.chain(id).ok().flatten())
            .zip(self.oldest_loaded(id))
            .is_some_and(|(chain, oldest)| oldest > chain.floor);
        on_disk || matches!(self.older.get(id), Some(Some(_)))
    }

    /// Who is typing in the chat now (MRIs, sorted).
    pub(super) fn typing_now(&self, conv: &str) -> Vec<String> {
        let mut who: Vec<String> = self
            .typing
            .get(conv)
            .into_iter()
            .flatten()
            .filter(|(_, at)| at.elapsed() < TYPING_FOR)
            .map(|(m, _)| m.clone())
            .collect();
        who.sort();
        who
    }

    /// "Ana is typing…" for the chat, when someone is.
    pub(super) fn typing_line(&self, conv: &str) -> Option<String> {
        let mut who: Vec<String> = self
            .typing_now(conv)
            .iter()
            .map(|m| self.names.get(m).map(|n| n.split_whitespace().next().unwrap_or(n).to_string()).unwrap_or_else(|| "someone".into()))
            .collect();
        who.sort();
        match who.len() {
            0 => None,
            1 => Some(format!("{} is typing…", who[0])),
            2 => Some(format!("{} and {} are typing…", who[0], who[1])),
            n => Some(format!("{n} people are typing…")),
        }
    }

    pub(super) fn sender_name(&self, m: &Message) -> String {
        if m.sender_mri() == Some(self.me.as_str()) {
            return self.display_name.clone();
        }
        m.imdisplayname
            .clone()
            .filter(|n| !n.is_empty())
            .or_else(|| m.sender_mri().and_then(|mri| self.names.get(mri)).map(str::to_string))
            .unwrap_or_else(|| "?".into())
    }

    /// Keys of the open conversation's visible messages, oldest first.
    pub(super) fn message_keys(&self) -> Vec<String> {
        self.open
            .as_ref()
            .and_then(|id| self.history.get(id))
            .map(|h| self.with_privates(self.open.as_deref().unwrap_or(""), h).iter().filter(|m| bubbles::shown(m, &self.me)).map(bubbles::key).collect())
            .unwrap_or_default()
    }

    /// Who reacted to message `key` (only with `only` when given), in the
    /// status line, as Teams shows it over a reaction.
    pub(super) fn who_reacted(&mut self, key: &str, only: Option<&str>) {
        let Some(m) = self.open.as_ref().and_then(|c| self.history.get(c)).and_then(|h| h.iter().find(|m| bubbles::key(m) == key)).cloned() else {
            return;
        };
        let reactions: Vec<_> = m.reactions().into_iter().filter(|r| only.is_none_or(|k| r.key == k)).collect();
        if reactions.is_empty() {
            self.status = "no reactions".into();
            return;
        }
        let unknown: Vec<String> = reactions.iter().flat_map(|r| r.users.iter()).filter(|u| **u != self.me && self.names.get(u).is_none()).cloned().collect();
        let parts: Vec<String> = reactions
            .iter()
            .map(|r| {
                let mut names: Vec<String> = r
                    .users
                    .iter()
                    .filter(|u| **u != self.me)
                    .map(|u| self.names.get(u).unwrap_or("someone").to_string())
                    .collect();
                if r.users.iter().any(|u| *u == self.me) {
                    names.push("you".into());
                }
                format!("{} {}", ttuyrmsh_core::reactions::emoji_for(&r.key), names.join(", "))
            })
            .collect();
        self.status = parts.join(" · ");
        if !unknown.is_empty() {
            self.resolve_mris(unknown);
        }
    }

    pub(super) fn selected_message(&self) -> Option<Message> {
        let key = self.selected_msg.as_ref()?;
        let conv = self.open.as_ref()?;
        let found = self.history.get(conv)?.iter().find(|m| &bubbles::key(m) == key).cloned();
        // or one waiting in Teams' scheduled send
        found.or_else(|| self.scheduled_lines(conv).into_iter().find(|m| &bubbles::key(m) == key))
    }

    pub(super) fn select_last_message(&mut self) {
        if let Some(last) = self.message_keys().pop() {
            self.selected_msg = Some(last);
            self.focus = Focus::Messages;
            self.follow_selection = true;
        }
    }

    pub(super) fn move_message_selection(&mut self, delta: isize) {
        // what was open under the old selection closes
        self.picker = None;
        self.history_open = None;
        let keys = self.message_keys();
        let Some(cur) = self
            .selected_msg
            .as_ref()
            .and_then(|k| keys.iter().position(|x| x == k))
        else {
            return self.select_last_message();
        };
        let next = cur as isize + delta;
        if next >= keys.len() as isize {
            // past the newest message: back to typing
            self.selected_msg = None;
            self.focus = Focus::Input;
            self.scroll = 0;
        } else {
            self.selected_msg = Some(keys[next.max(0) as usize].clone());
            self.follow_selection = true;
        }
    }

    pub(super) fn key_messages(&mut self, k: KeyEvent) {
        // a private line: nothing reaches Teams from it
        if let Some(m) = self.selected_private() {
            return self.key_private(k, m);
        }
        // one waiting in Teams' scheduled send: changed or cancelled only
        if self.popup.is_none() && self.selected_message().is_some_and(|m| bubbles::is_scheduled(&m)) {
            return self.key_scheduled(k);
        }
        if self.open.as_deref() == Some(SAVED_ID) {
            return self.key_saved(k);
        }
        if self.open.as_deref() == Some(REMINDERS_ID) {
            return self.key_reminders(k);
        }
        if self.open.as_deref() == Some(calls::CALLS_ID) {
            return self.key_calls(k);
        }
        if self.picker.as_ref().is_some_and(|p| Some(&p.msg) == self.selected_msg.as_ref()) {
            return self.key_picker(k);
        }
        self.picker = None;
        if self.popup.is_some() {
            return self.key_popup(k);
        }
        if self.picking.is_some() {
            return self.key_picking(k);
        }
        if k.code == KeyCode::Esc && self.history_open.take().is_some() {
            return;
        }
        // a pending delete is kept only for the very next `d`
        if k.code != KeyCode::Char('d') && self.delete_armed.take().is_some() {
            self.status.clear();
        }
        // a deleted message: only its history
        let acts = matches!(k.code, KeyCode::Enter | KeyCode::Delete | KeyCode::Char('r' | 'q' | 'f' | 'F' | 'y' | 'c' | 's' | 'e' | 'd' | 'u' | 'p' | '+' | '1'..='6'));
        if acts && self.selected_message().is_some_and(|m| m.is_removed()) {
            self.status = "this message was deleted · h or ⋯ shows what it said".into();
            return;
        }
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.move_message_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_message_selection(1),
            KeyCode::Home | KeyCode::Char('g') => self.move_message_selection(isize::MIN / 2),
            KeyCode::Esc | KeyCode::Char('i') | KeyCode::End | KeyCode::Char('G') => {
                self.selected_msg = None;
                self.focus = Focus::Input;
                self.scroll = 0;
            }
            // list → conversation → agenda (when it is a pane) → list
            KeyCode::Tab => {
                self.selected_msg = None;
                self.focus = if self.agenda.area.is_empty() { Focus::List } else { Focus::Agenda };
            }
            KeyCode::Enter | KeyCode::Char('r' | 'q') => self.reply_selected(),
            KeyCode::Char('f') => self.start_forward(),
            KeyCode::Char('F') => self.start_picking(),
            KeyCode::Char('y') => self.copy_selected(),
            KeyCode::Char('c') => self.copy_link(),
            KeyCode::Char('s') => self.toggle_save(),
            KeyCode::Char('e') => self.edit_selected(),
            KeyCode::Char('h') => self.open_history(),
            KeyCode::Char('a') => self.open_author_card(),
            KeyCode::Char('w') => {
                if let Some(k) = self.selected_msg.clone() {
                    self.who_reacted(&k, None);
                }
            }
            KeyCode::Char('+') => self.open_picker(),
            KeyCode::Char('d') | KeyCode::Delete => self.delete_selected(),
            KeyCode::Char('u') => self.mark_unread(),
            KeyCode::Char('p') => self.pin_selected(),
            KeyCode::Char('m' | '.') => {
                // by the ⋯ button when it is on screen
                let sel = self.selected_msg.clone().unwrap_or_default();
                let at = self.hits.iter().find(|h| h.target == bubbles::Target::More(sel.clone())).map(|h| (h.x0, h.y));
                let (x, y) = at.unwrap_or((self.chat_area.x + 2, self.chat_area.bottom().saturating_sub(2)));
                self.open_message_menu(x, y);
            }
            KeyCode::Char('z') => self.compact = !self.compact,
            // Claude about it: a frame around it; its edges here
            KeyCode::Char('t') => {
                if let Some(m) = self.selected_message() {
                    self.frame_on(&m);
                }
            }
            KeyCode::Char('[') => self.pull_frame(true),
            KeyCode::Char(']') => self.pull_frame(false),
            KeyCode::Char('o') => self.open_in_browser(),
            KeyCode::Char(c @ '1'..='6') => {
                let (key, _) = QUICK[c as usize - '1' as usize];
                self.toggle_reaction(key);
            }
            _ => {}
        }
    }

    pub(super) fn reply_selected(&mut self) {
        if let Some(m) = self.selected_message() {
            self.reply_to = Some(m);
            self.selected_msg = None;
            self.focus = Focus::Input;
            self.scroll = 0;
        }
    }

    pub(super) fn click_chat(&mut self, x: u16, y: u16) {
        let target = self
            .hits
            .iter()
            .rev()
            .find(|h| h.y == y && (h.x0..h.x1).contains(&x))
            .map(|h| h.target.clone());
        let Some(target) = target else {
            // empty space: back to typing
            if self.focus == Focus::Messages {
                self.selected_msg = None;
                self.focus = Focus::Input;
            }
            return;
        };
        use bubbles::Target as T;
        let msg = match &target {
            T::Message(k) | T::Reply(k) | T::Edit(k) | T::More(k) | T::ReactMenu(k) => k.clone(),
            T::React { msg, .. } => msg.clone(),
            T::Link(url) if self.picking.is_none() => return self.open_link(url.clone()),
            T::Image(url) | T::Preview(url) if self.picking.is_none() => return self.open_image(url.clone()),
            T::Download { url, name } if self.picking.is_none() => return self.download_file(url.clone(), name.clone()),
            T::Quoted(id) if self.picking.is_none() => return self.go_to_quoted(id.clone()),
            T::Person(mri) if self.picking.is_none() => return self.open_card(mri.clone(), x, y + 1),
            T::Link(_) | T::Image(_) | T::Preview(_) | T::Download { .. } | T::Quoted(_) | T::Person(_) | T::Bar(_) => return,
        };
        // picking messages to forward: a click picks or unpicks
        if self.picking.is_some() {
            self.selected_msg = Some(msg);
            self.focus = Focus::Messages;
            return self.toggle_pick();
        }
        if self.selected_msg.as_ref() != Some(&msg) {
            self.picker = None;
            self.history_open = None;
        }
        self.selected_msg = Some(msg);
        self.focus = Focus::Messages;
        match target {
            T::Message(_) => {}
            T::Reply(_) => self.reply_selected(),
            T::Edit(_) => self.edit_selected(),
            T::More(_) => {
                let at = self.hits.iter().find(|h| h.target == target).map_or((x, y), |h| (h.x0, h.y));
                self.open_message_menu(at.0, at.1);
            }
            T::ReactMenu(_) => self.open_picker(),
            T::React { key, .. } => {
                self.picker = None;
                self.toggle_reaction(&key);
            }
            T::Link(_) | T::Image(_) | T::Preview(_) | T::Download { .. } | T::Quoted(_) | T::Person(_) | T::Bar(_) => {}
        }
    }

    pub(super) fn toggle_reaction(&mut self, key: &str) {
        let (Some(conv), Some(sel)) = (self.open.clone(), self.selected_msg.clone()) else {
            return;
        };
        let me = self.me.clone();
        let Some(m) = self
            .history
            .get_mut(&conv)
            .and_then(|h| h.iter_mut().find(|m| bubbles::key(m) == sel))
        else {
            return;
        };
        let Some(id) = m.id.clone().filter(|_| m.properties.get("ttuyrmsh").is_none()) else {
            self.status = "wait for the message to reach the server first".into();
            return;
        };
        let add = !m
            .reactions()
            .iter()
            .any(|r| r.key == key && r.users.contains(&me));
        m.toggle_reaction_local(key, &me, add);

        let (b, tx) = (self.backend.clone(), self.tx.clone());
        let key = key.to_string();
        tokio::spawn(async move {
            let res = async { b.client().await?.react(&conv, &id, &key, add).await }.await;
            if let Err(e) = res {
                let _ = tx.send(Msg::Status(format!("reaction failed: {e:#}")));
            }
            // reconcile with the server either way
            if let Ok(c) = b.client().await {
                let res = c.latest_page(&conv, HISTORY_PAGE).await;
                let _ = tx.send(Msg::History(conv, res, false));
            }
        });
    }

    /// Copies the selected message's text (without the reply quote).
    pub(super) fn copy_selected(&mut self) {
        let Some(m) = self.selected_message() else { return };
        // drop the reply quote; keep forwarded content, minus the quote markers
        let content = m.content.as_deref().unwrap_or("");
        let body = html::split_reply(content).map_or_else(|| content.to_string(), |(_, rest)| rest);
        let text = html::to_plain(&body);
        let text: Vec<&str> = text.lines().map(|l| l.trim_start_matches(['>', ' '])).collect();
        self.status = match copy_to_clipboard(text.join("\n").trim()) {
            Ok(_) => "message copied".into(),
            Err(e) => format!("copy failed: {e:#}"),
        };
    }

    pub(super) fn start_forward(&mut self) {
        let (Some(conv), Some(m)) = (self.open.clone(), self.selected_message()) else {
            return;
        };
        self.forward_these(conv, vec![m]);
    }

    pub(super) fn forward_these(&mut self, conv: String, messages: Vec<Message>) {
        let n = messages.len();
        self.forwarding = Some((conv, messages));
        self.selected_msg = None;
        self.focus = Focus::List;
        let what = if n == 1 { "forward".to_string() } else { format!("forward {n} messages") };
        self.status = format!("{what}: pick the target chat and press Enter (/ filters, Esc cancels)");
    }

    /// "Forward several messages": boxes by the messages, Space picks.
    pub(super) fn start_picking(&mut self) {
        let Some(k) = self.selected_msg.clone() else { return };
        self.picking = Some(std::iter::once(k).collect());
        self.history_open = None;
        self.status.clear();
    }

    pub(super) fn toggle_pick(&mut self) {
        let Some(k) = self.selected_msg.clone() else { return };
        // a deleted message or an event cannot go
        let can = self.selected_message().is_some_and(|m| !m.is_removed() && m.is_chat());
        let Some(p) = self.picking.as_mut() else { return };
        if !p.remove(&k) && can {
            p.insert(k);
        }
    }

    /// Keys while picking messages to forward.
    pub(super) fn key_picking(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.move_message_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_message_selection(1),
            KeyCode::Char(' ') | KeyCode::Char('x') => self.toggle_pick(),
            KeyCode::Esc => {
                self.picking = None;
                self.status = "forward cancelled".into();
            }
            KeyCode::Enter | KeyCode::Char('f') => {
                let (Some(conv), Some(picked)) = (self.open.clone(), self.picking.take()) else { return };
                // oldest first, as they were said
                let messages: Vec<Message> = self
                    .history
                    .get(&conv)
                    .map(|h| h.iter().filter(|m| picked.contains(&bubbles::key(m))).cloned().collect())
                    .unwrap_or_default();
                if messages.is_empty() {
                    self.status = "nothing picked".into();
                    return;
                }
                self.forward_these(conv, messages);
            }
            _ => {}
        }
    }

    /// Teams' link to the selected message (opens it in Teams).
    pub(super) fn copy_link(&mut self) {
        let (Some(conv), Some(m)) = (self.open.clone(), self.selected_message()) else { return };
        let Some(id) = m.id.clone().filter(|_| m.properties.get("ttuyrmsh").is_none()) else {
            self.status = "wait for the message to reach the server first".into();
            return;
        };
        let url = message_link(&conv, &id);
        self.status = match copy_to_clipboard(&url) {
            Ok(_) => "link copied".into(),
            Err(e) => format!("copy failed: {e:#}"),
        };
    }

    pub(super) fn cancel_forward(&mut self) {
        self.forwarding = None;
        self.status = "forward cancelled".into();
        self.focus = Focus::Input;
    }

    /// The selected message and its server id (not a local echo).
    pub(super) fn selected_on_server(&mut self) -> Option<(String, Message, String)> {
        let (conv, m) = (self.open.clone()?, self.selected_message()?);
        match m.id.clone().filter(|_| m.properties.get("ttuyrmsh").is_none()) {
            Some(id) => Some((conv, m, id)),
            None => {
                self.status = "wait for the message to reach the server first".into();
                None
            }
        }
    }

    /// Pins the selected message for everyone, or unpins it.
    pub(super) fn pin_selected(&mut self) {
        let Some((conv, _, id)) = self.selected_on_server() else { return };
        let pin = !self.info.get(&conv).is_some_and(|i| i.thread.pinned.contains(&id));
        self.set_pin(conv, id, pin);
    }

    /// Pins message `id` for everyone, or unpins it.
    pub(super) fn set_pin(&mut self, conv: String, id: String, pin: bool) {
        // shown at once; the server's list comes back with the next info
        if let Some(i) = self.info.get_mut(&conv) {
            i.thread.pinned.retain(|p| *p != id);
            if pin {
                i.thread.pinned.insert(0, id.clone());
            }
        }
        self.status = if pin { "📌 pinned for everyone".into() } else { "unpinned".into() };
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            if let Err(e) = async { b.client().await?.set_pinned(&conv, &id, pin).await }.await {
                let _ = tx.send(Msg::Status(format!("{} failed: {e:#}", if pin { "pin" } else { "unpin" })));
            }
        });
    }

    /// Teams reminds you of the selected message (choice `n` of REMIND).
    pub(super) fn remind_selected(&mut self, n: u8) {
        let Some((conv, _, id)) = self.selected_on_server() else { return };
        let (_, at) = msgbox::remind_at(n, chrono::Local::now());
        self.status = format!("⏰ Teams will remind you {}", at.format("%a %H:%M"));
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            if let Err(e) = async { b.client().await?.remind(&conv, &id, at.timestamp_millis()).await }.await {
                let _ = tx.send(Msg::Status(format!("reminder failed: {e:#}")));
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let _ = tx.send(Msg::ReloadReminders);
        });
    }

    /// Teams' "Mark as unread" from the selected message on; back to the
    /// list, where the chat shows unread until opened again.
    pub(super) fn mark_unread(&mut self) {
        let Some((conv, m, _)) = self.selected_on_server() else { return };
        self.selected_msg = None;
        self.focus = Focus::List;
        self.mark_unread_from(conv, m);
    }

    /// Unread from message `m` on, here at once and on the server.
    pub(super) fn mark_unread_from(&mut self, conv: String, m: Message) {
        self.unread.insert(conv.clone());
        // as the server will have it, so a refresh keeps it until it does
        if let Some(c) = self.convs.iter_mut().find(|c| c.id == conv) {
            if let Some(p) = c.properties.as_object_mut() {
                let (id, now) = (m.sort_key().0, chrono::Utc::now().timestamp_millis());
                p.insert("consumptionHorizonBookmark".into(), json!(format!("{};{now};0", id.saturating_sub(1))));
            }
        }
        self.status = "marked as unread".into();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            if let Err(e) = async { b.client().await?.mark_unread(&conv, &m).await }.await {
                let _ = tx.send(Msg::Status(format!("mark as unread failed: {e:#}")));
            }
        });
    }

    pub(super) fn forward_to_selected(&mut self) {
        let Some(target) = self.selected_id() else { return };
        let Some((source, messages)) = self.forwarding.take() else { return };
        let target_title = self.conv(&target).map(|c| self.title(c)).unwrap_or_default();
        self.filter.clear();
        self.focus = Focus::Input;
        self.select_id(self.open.clone().as_deref());
        // only what reached the server can be forwarded
        let ids: Vec<String> = messages.iter().filter(|m| m.properties.get("ttuyrmsh").is_none()).filter_map(|m| m.id.clone()).collect();
        if ids.len() < messages.len() {
            self.status = "wait for your messages to reach the server first".into();
            return;
        }
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let n = ids.len();
            // as Teams: up to FORWARD_MAX in one message; more go in order
            // as further messages, a failure stops the rest
            let res = async {
                let client = b.client().await?;
                let mut done = 0;
                for batch in ids.chunks(ttuyrmsh_core::chatsvc::FORWARD_MAX) {
                    client
                        .forward_many(&source, batch, std::slice::from_ref(&target), None)
                        .await
                        .map_err(|e| e.context(format!("after {done} of {n}")))?;
                    done += batch.len();
                }
                anyhow::Ok(())
            }
            .await;
            b.wake.notify_one();
            let what = if n == 1 { String::new() } else { format!("{n} messages ") };
            let _ = tx.send(Msg::Status(match res {
                Ok(_) => format!("forwarded {what}to {target_title}"),
                Err(e) => format!("forward failed: {e:#}"),
            }));
        });
    }

    pub(super) fn draw_chat(&mut self, f: &mut Frame, area: Rect) {
        if self.focus == Focus::NewChat {
            return self.draw_new_chat(f, area);
        }
        if self.focus == Focus::Search {
            return self.draw_search(f, area);
        }
        let Some(id) = self.open.clone() else {
            let hint = Paragraph::new(vec![
                Line::from(""),
                Line::from("  Pick a chat and press Enter."),
                Line::from(""),
                Line::from("  / filter · o open meeting / Teams web · q quit"),
            ])
            .style(Style::new().fg(Color::DarkGray))
            .block(Block::bordered().border_style(self.border(false)));
            f.render_widget(hint, area);
            return;
        };
        if id == SAVED_ID {
            return self.draw_saved(f, area);
        }
        if id == REMINDERS_ID {
            return self.draw_reminders(f, area);
        }
        if id == calls::CALLS_ID {
            return self.draw_calls(f, area);
        }

        let boxed = self.box_layout(area.width);
        // mention suggestions in a row above the box
        let suggesting = self.focus == Focus::Input && !self.mention_matches().is_empty();
        let [msgs_area, toolbar_area, input_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(suggesting as u16), Constraint::Length(boxed.height)]).areas(area);
        self.draw_suggestions(f, toolbar_area);

        // conversation
        let conv = self.conv(&id).cloned();
        let title = conv.as_ref().map(|c| self.title(c)).unwrap_or_default();
        let block = Block::bordered().border_style(self.border(false));
        let framed = block.inner(msgs_area);
        f.render_widget(block, msgs_area);
        // header: who / what this conversation is, then a rule
        self.join_button = None;
        self.people_button = None;
        self.pin_bar = None;
        let pinned_n = self.info.get(&id).map_or(0, |i| i.thread.pinned.len().min(PINNED_SHOWN));
        let [head, rule, bar, inner] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Length((pinned_n > 0) as u16),
            Constraint::Min(1),
        ])
        .areas(framed);
        if pinned_n > 0 {
            self.draw_pin_bar(f, bar, &id, pinned_n);
        }
        self.search_button = None;
        if let Some(c) = &conv {
            // room on the right for 📎, ⋯ and 🔍, as Teams' header has them
            let (lines, buttons) = self.header_lines(c, &title, head.width.saturating_sub(14) as usize);
            f.render_widget(Paragraph::new(lines), head);
            if head.width > 24 {
                let at = Rect::new(head.right() - 4, head.y, 4, 1);
                f.render_widget(Paragraph::new(" 🔍 ").style(Style::new().bg(bubbles::BUTTON_BG)), at);
                self.search_button = Some(at);
                let at = Rect::new(head.right() - 8, head.y, 3, 1);
                f.render_widget(Paragraph::new(" ⋯ ").style(Style::new().bg(bubbles::BUTTON_BG)), at);
                self.more_button = Some(at);
                let at = Rect::new(head.right() - 13, head.y, 4, 1);
                f.render_widget(Paragraph::new(" 📎 ").style(Style::new().bg(if self.shared.is_some() { Color::Rgb(70, 66, 130) } else { bubbles::BUTTON_BG })), at);
                self.shared_button = Some(at);
            }
            let at = |(x0, x1): (usize, usize)| Rect::new(head.x + x0 as u16, head.y, (x1 - x0) as u16, 1);
            self.people_button = buttons.people.map(at);
            self.join_button = buttons.join.map(at);
        }
        f.render_widget(
            Paragraph::new("─".repeat(rule.width as usize)).style(Style::new().fg(Color::Rgb(60, 60, 60))),
            rule,
        );

        let width = inner.width as usize;
        let height = inner.height as usize;
        self.view_height = height;
        let selected = match self.focus {
            Focus::Messages => self.selected_msg.as_deref(),
            _ => None,
        };
        let typing = self.typing_now(&id);
        let reminded: HashSet<String> = self.reminders.iter().filter(|r| !r.is_done() && r.conversation == id).map(|r| r.message_id.clone()).collect();
        // the dots of who types, and what Claude does, move
        self.animating.store(!typing.is_empty() || !self.talkback.asking.is_empty(), std::sync::atomic::Ordering::Relaxed);
        let seen = self.seen_label(&id);
        let frames = self.frame_marks(&id);
        let opts = bubbles::Opts {
            me: &self.me,
            me_name: &self.display_name,
            names: &self.names,
            // a frame's bar takes two columns
            width: if frames.is_empty() { width } else { width.saturating_sub(2) },
            selected,
            group: conv.as_ref().is_some_and(|c| c.kind() != ConversationKind::OneOnOne),
            compact: self.compact,
            picker: self.picker.as_ref(),
            history: self.history_open.as_ref().map(|(k, e)| (k.as_str(), e.as_slice())),
            picked: self.picking.as_ref(),
            pinned: self.info.get(&id).map_or(&[][..], |i| i.thread.pinned.as_slice()),
            saved: &self.saved_ids,
            reminded: &reminded,
            typing: &typing,
            frame: (self.epoch.elapsed().as_millis() / bubbles::TYPING_FRAME_MS as u128) as usize,
            today: chrono::Local::now().date_naive(),
            read_up_to: self.unread_from.as_ref().filter(|(c, _)| *c == id).map(|(_, h)| *h),
            seen: seen.as_deref(),
            previews: self.previews.on,
            frames: &frames,
        };
        let rendered = match self.history.get(&id) {
            Some(h) => bubbles::render(&self.with_privates(&id, h), &opts),
            None => bubbles::Rendered {
                lines: if self.loading.contains(&id) {
                    // in the middle of the pane: lines sit at the bottom, so
                    // blank ones below push it up to half the height
                    let text = "loading…";
                    let pad = width.saturating_sub(width_of(text)) / 2;
                    let mut l = vec![Line::styled(format!("{}{text}", " ".repeat(pad)), Style::new().fg(Color::DarkGray))];
                    l.extend(std::iter::repeat_n(Line::from(""), height.saturating_sub(1) / 2));
                    l
                } else {
                    Vec::new()
                },
                selected: None,
                hits: Vec::new(),
                picker_cols: 0,
                new_line: None,
            },
        };
        self.picker_cols = rendered.picker_cols.max(1);
        let mut lines = rendered.lines;
        let mut rendered_hits = rendered.hits;
        let mut rendered_selected = rendered.selected;
        let mut rendered_new = rendered.new_line;
        // top of the history: more is loading, or this is the start
        let top = if self.loading_older.contains(&id) {
            Some("⋯ loading older messages")
        } else if matches!(self.older.get(&id), Some(None)) && self.history.contains_key(&id) {
            Some("─ start of the conversation ─")
        } else {
            None
        };
        if let Some(text) = top {
            let pad = width.saturating_sub(width_of(text)) / 2;
            lines.insert(0, Line::styled(format!("{}{text}", " ".repeat(pad)), Style::new().fg(Color::DarkGray)));
            for h in &mut rendered_hits {
                h.line += 1;
            }
            rendered_selected = rendered_selected.map(|(a, b)| (a + 1, b + 1));
            rendered_new = rendered_new.map(|l| l + 1);
        }
        // just opened with unread ones: the view starts at the line
        if let (Some(l), true) = (rendered_new, std::mem::take(&mut self.show_new_line)) {
            self.scroll = lines.len().saturating_sub(l + height);
        }
        self.drawn = (id.clone(), lines.len());
        // new messages below while scrolled up: the view stays, as in Teams,
        // and they are counted for the ↓ button
        let h = self.history.get(&id);
        let newest = h.and_then(|h| h.last()).and_then(|m| m.id.clone());
        if let Some((seen_id, seen_newest, seen_total)) = self.bottom_seen.take() {
            if seen_id == id && seen_newest != newest && self.scroll > 0 {
                self.scroll += lines.len().saturating_sub(seen_total);
                let after = h.map_or(0, |h| {
                    let at = h.iter().rposition(|m| m.id == seen_newest);
                    at.map_or(0, |i| h[i + 1..].iter().filter(|m| !bubbles::is_own(m, &self.me)).count())
                });
                self.new_below += after;
            }
        }
        self.bottom_seen = Some((id.clone(), newest, lines.len()));
        // keep the selected message on screen after keyboard moves; the
        // wheel may scroll it away
        if let (Some((a, b)), true) = (rendered_selected, std::mem::take(&mut self.follow_selection)) {
            let total = lines.len();
            let top = total.saturating_sub(height + self.scroll);
            let bottom = total - self.scroll.min(total);
            if a < top {
                self.scroll = total.saturating_sub(height + a);
            } else if b > bottom {
                self.scroll = total - b;
            }
        }
        let max_scroll = lines.len().saturating_sub(height);
        self.scroll = self.scroll.min(max_scroll);
        if self.scroll == 0 {
            self.new_below = 0;
        }
        let end = lines.len() - self.scroll;
        let start = end.saturating_sub(height);
        // bottom-align short conversations
        let pad = height.saturating_sub(end - start);
        let mut shown: Vec<Line> = std::iter::repeat_n(Line::from(""), pad).collect();
        shown.extend(lines[start..end].iter().cloned());
        f.render_widget(Paragraph::new(shown), inner);
        self.chat_area = inner;
        self.draw_previews(f, inner, &rendered_hits, start, end, pad);
        for h in rendered_hits {
            if (start..end).contains(&h.line) {
                let row = (pad + h.line - start) as u16;
                self.hits.push(ScreenHit {
                    y: inner.y + row,
                    x0: inner.x + h.x0 as u16,
                    x1: inner.x + (h.x1 as u16).min(inner.width),
                    target: h.target,
                });
            }
        }
        // scrolled up: ↓ to the end, with how many came in meanwhile
        self.jump_button = None;
        if self.scroll > 0 && inner.height > 1 {
            let label = if self.new_below > 0 { format!(" ↓ {} new ", self.new_below) } else { " ↓ ".to_string() };
            let w = width_of(&label) as u16;
            let at = Rect::new(inner.right().saturating_sub(w + 1), inner.bottom() - 1, w, 1);
            let st = if self.new_below > 0 {
                Style::new().bg(Color::Rgb(70, 76, 98)).fg(Color::White).add_modifier(Modifier::BOLD)
            } else {
                Style::new().bg(bubbles::BUTTON_BG).fg(Color::White)
            };
            f.render_widget(Paragraph::new(label).style(st), at);
            self.jump_button = Some(at);
        }

        self.draw_box(f, input_area, boxed, &id, area);
        self.members_area = Rect::default();
        if self.focus == Focus::Members && self.members.as_ref().is_some_and(|m| m.conv == id) {
            self.draw_members(f, msgs_area);
        }
    }

    /// The saved messages, as cards: who, where and when, then the start
    /// of the message.
    /// Teams' pinned bar: 📌 who · the text · when, and "1/3" when there
    /// are more (a click there shows the next one).
    /// A pinned message's author, text and time, as far as they are known.
    pub(super) fn pinned_summary(&self, conv: &str, mid: &str) -> (String, String, String) {
        let m = self
            .history
            .get(conv)
            .and_then(|h| h.iter().rev().find(|m| m.id.as_deref() == Some(mid)))
            .or_else(|| self.info.get(conv).and_then(|i| i.pinned_msgs.get(mid)));
        let who = m
            .and_then(|m| m.imdisplayname.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| m.and_then(|m| m.sender_mri()).and_then(|s| self.names.get(s)).map(str::to_string))
            .unwrap_or_default();
        let text = m.map(|m| m.preview()).unwrap_or_else(|| "…".into());
        let when = m.map(|m| message_time(m.time())).unwrap_or_default();
        (who, text, when)
    }

    pub(super) fn draw_pin_bar(&mut self, f: &mut Frame, area: Rect, conv: &str, n: usize) {
        self.pin_idx %= n;
        let Some(mid) = self.info.get(conv).and_then(|i| i.thread.pinned.get(self.pin_idx)).cloned() else { return };
        let (who, text, when) = self.pinned_summary(conv, &mid);
        let count = if n > 1 { format!(" {}/{n} › ", self.pin_idx + 1) } else { String::new() };
        let bg = Style::new().bg(PIN_BAR_BG);
        let width = area.width as usize;
        let head = format!(" 📌 {who}  ");
        let tail = format!("  {when} ");
        // ⋯ on the right, as Teams' "Pinned options"
        let more = " ⋯ ";
        let room = width.saturating_sub(width_of(&head) + width_of(&tail) + width_of(&count) + width_of(more));
        let body = fit(&text.replace('\n', " "), room);
        let line = Line::from(vec![
            Span::styled(head.clone(), bg.fg(Color::Rgb(150, 150, 150))),
            Span::styled(body.clone(), bg.add_modifier(Modifier::BOLD)),
            Span::styled(tail.clone(), bg.fg(Color::Rgb(150, 150, 150))),
            Span::styled(count.clone(), bg.fg(Color::Rgb(150, 150, 150))),
        ]);
        f.render_widget(Paragraph::new(line).style(bg), area);
        let more_at = Rect::new(area.right().saturating_sub(3), area.y, 3, 1);
        f.render_widget(Paragraph::new(more).style(Style::new().bg(bubbles::BUTTON_BG)), more_at);
        let text_w = (width_of(&head) + width_of(&body) + width_of(&tail)) as u16;
        let count_at = (n > 1).then(|| Rect::new(area.x + text_w, area.y, width_of(&count) as u16, 1));
        self.pin_bar = Some((Rect::new(area.x, area.y, text_w, 1), count_at, more_at));
    }

    /// A click on a reply's quote: to the quoted message, as Teams does
    /// (older pages load until it shows).
    pub(super) fn go_to_quoted(&mut self, id: String) {
        let Some(conv) = self.open.clone() else { return };
        self.focus = Focus::Messages;
        self.jump_to = Some((conv, id, 0));
        self.try_jump();
    }

    /// A click on the pinned bar: the next one, or to the message.
    pub(super) fn click_pin_bar(&mut self, x: u16, y: u16) -> bool {
        let Some((text, count, more)) = self.pin_bar else { return false };
        let inside = |r: Rect| r.contains(ratatui::layout::Position { x, y });
        if count.is_some_and(inside) {
            self.pin_idx += 1;
            return true;
        }
        if inside(more) {
            let Some(conv) = self.open.clone() else { return true };
            if let Some(mid) = self.info.get(&conv).and_then(|i| i.thread.pinned.get(self.pin_idx)).cloned() {
                self.open_pin_menu(conv, mid, more.right().saturating_sub(24), more.bottom());
            }
            return true;
        }
        if !inside(text) {
            return false;
        }
        let Some(conv) = self.open.clone() else { return true };
        if let Some(mid) = self.info.get(&conv).and_then(|i| i.thread.pinned.get(self.pin_idx)).cloned() {
            self.focus = Focus::Messages;
            self.jump_to = Some((conv, mid, 0));
            self.try_jump();
        }
        true
    }

    /// Two header lines and the columns of its buttons: people (groups
    /// and meetings), join (meetings).
    pub(super) fn header_lines(&self, c: &Conversation, title: &str, width: usize) -> (Vec<Line<'static>>, HeaderButtons) {
        let dim = Style::new().fg(Color::Rgb(150, 150, 150));
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let info = self.info.get(&c.id);
        let name = |mri: &str| -> String {
            if mri == self.me {
                "you".into()
            } else {
                self.names.get(mri).unwrap_or("…").to_string()
            }
        };
        let people = |info: Option<&ConvInfo>| -> Vec<String> {
            info.map(|i| i.thread.members.iter().filter(|m| **m != self.me).map(|m| name(m)).collect())
                .unwrap_or_default()
        };
        let mut join = None;
        let mut people_at = None;
        let (line1, line2): (Vec<Span<'static>>, String) = match c.kind() {
            _ if c.id == ttuyrmsh_core::chatsvc::NOTES_ID => (
                vec![Span::styled(" 📝 ", dim), Span::styled(title.to_string(), bold)],
                " notes to yourself".into(),
            ),
            ConversationKind::OneOnOne => {
                // the latest known (pushed) first, else what the header read
                let p = c.other_member(&self.me).and_then(|m| self.presences.get(&m)).or_else(|| info.and_then(|i| i.presence.as_ref()));
                let (color, label) = p.map_or((Color::DarkGray, "…".to_string()), presence_label);
                let mut l1 = vec![
                    Span::styled(" ● ", Style::new().fg(color)),
                    Span::styled(title.to_string(), bold),
                    Span::styled(format!("  {label}"), Style::new().fg(color)),
                ];
                if p.is_some_and(|p| p.out_of_office) {
                    l1.push(Span::styled("  · out of office", Style::new().fg(Color::Rgb(200, 120, 220))));
                }
                let mut parts: Vec<String> = Vec::new();
                if let Some(pr) = info.and_then(|i| i.profile.as_ref()) {
                    parts.extend(pr.job_title.clone().filter(|s| !s.is_empty()));
                    parts.extend(pr.department.clone().filter(|s| !s.is_empty()));
                    parts.extend(pr.email.clone().filter(|s| !s.is_empty()));
                }
                let mut l2 = format!(" {}", parts.join(" · "));
                if let Some(note) = p.and_then(|p| p.note.clone()) {
                    l2.push_str(&format!("  💬 {}", note.replace('\n', " ")));
                }
                (l1, l2)
            }
            ConversationKind::Meeting => {
                let m = info.and_then(|i| i.thread.meeting.as_ref());
                let subject = m.and_then(|m| m.subject.clone()).unwrap_or_else(|| title.to_string());
                let button = " o join ";
                // the people panel, as in group chats, then join
                let n = info.map_or(0, |i| i.thread.members.len());
                let people_button = format!(" 👥 {n} ▾ ");
                let buttons = width_of(&people_button) + 1 + width_of(button);
                let room = width.saturating_sub(buttons + 6);
                let subject = fit(&subject, room).trim_end().to_string();
                let used = 4 + width_of(&subject);
                let gap = width.saturating_sub(used + buttons + 1).max(1);
                let p0 = used + gap;
                people_at = Some((p0, p0 + width_of(&people_button)));
                let j0 = p0 + width_of(&people_button) + 1;
                join = Some((j0, j0 + width_of(button)));
                let l1 = vec![
                    Span::styled(" 📅 ", dim),
                    Span::styled(subject, bold),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(people_button, bubbles::BUTTON_LABEL.patch(bubbles::BUTTON)),
                    Span::raw(" "),
                    Span::styled(" ", bubbles::BUTTON),
                    Span::styled("o", bubbles::BUTTON_KEY),
                    Span::styled(" join ", bubbles::BUTTON_LABEL),
                ];
                let mut parts: Vec<String> = Vec::new();
                if let Some(m) = m {
                    if m.cancelled {
                        parts.push("cancelled".into());
                    }
                    if let Some(when) = meeting_time(m.start.as_deref(), m.end.as_deref()) {
                        parts.push(when);
                    }
                    if let Some(org) = &m.organizer {
                        parts.push(format!("organized by {}", name(org)));
                    }
                }
                let n = info.map_or(0, |i| i.thread.members.len());
                if n > 0 {
                    parts.push(format!("{n} people"));
                }
                (l1, format!(" {}", parts.join(" · ")))
            }
            _ => {
                let others = people(info);
                let l2 = if others.is_empty() {
                    String::new()
                } else {
                    format!(" {} people: {}", others.len() + 1, others.join(", "))
                };
                let n = info.map_or(0, |i| i.thread.members.len());
                let button = format!(" 👥 {n} people ▾ ");
                let room = width.saturating_sub(width_of(&button) + 6);
                let t = fit(title, room).trim_end().to_string();
                let used = 4 + width_of(&t);
                let gap = width.saturating_sub(used + width_of(&button) + 1).max(1);
                people_at = Some((used + gap, used + gap + width_of(&button)));
                (
                    vec![
                        Span::styled(" 👥 ", dim),
                        Span::styled(t, bold),
                        Span::raw(" ".repeat(gap)),
                        Span::styled(button, bubbles::BUTTON_LABEL.patch(bubbles::BUTTON)),
                    ],
                    l2,
                )
            }
        };
        (vec![Line::from(line1), Line::styled(fit(&line2, width).trim_end().to_string(), dim)], HeaderButtons { people: people_at, join })
    }

    /// Teams' "Seen" under your last message, when it is the chat's
    /// newest: read by all the others, or by some of them in a group.
    pub(super) fn seen_label(&self, conv: &str) -> Option<String> {
        let info = self.info.get(conv)?;
        let last = self.history.get(conv)?.iter().rev().find(|m| m.is_chat())?;
        if last.sender_mri() != Some(self.me.as_str()) || last.properties.get("ttuyrmsh").is_some() {
            return None;
        }
        seen_by(&info.horizons, &self.me, last.sort_key().0)
    }

    /// `h` on an edited or deleted message: what it said before, version
    /// by version, from the disk cache (only the versions the sync saw).
    pub(super) fn open_history(&mut self) {
        let (Some(conv), Some(m)) = (self.open.clone(), self.selected_message()) else { return };
        // h again closes it
        if self.history_open.as_ref().is_some_and(|(k, _)| *k == bubbles::key(&m)) {
            self.history_open = None;
            return;
        }
        if !m.is_edited() && !m.is_removed() {
            self.status = "this message was never edited".into();
            return;
        }
        let earlier = match (&self.backend.cache, m.id.as_deref().and_then(|id| id.parse::<u64>().ok())) {
            (Some(cache), Some(id)) => cache.versions(&conv, id).unwrap_or_default(),
            _ => Vec::new(),
        };
        self.picker = None;
        self.history_open = Some((bubbles::key(&m), history_entries(&earlier, &m)));
    }

    /// `+` (or the react button): every emoji under the message, searchable.
    pub(super) fn open_picker(&mut self) {
        let Some(m) = self.selected_message() else { return };
        self.history_open = None;
        self.picker = Some(picker::Picker::new(bubbles::key(&m)));
    }

    /// Typing searches; arrows pick; Enter reacts; Esc closes.
    pub(super) fn key_picker(&mut self, k: KeyEvent) {
        let Some(p) = self.picker.as_mut() else { return };
        let found = p.matches();
        let last = found.len().saturating_sub(1);
        let cols = self.picker_cols.max(1);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Enter => {
                let Some(e) = found.get(p.sel.min(last)) else { return };
                let Some(m) = self.selected_message() else { return };
                let key = picker::key_on(&m, e);
                self.picker = None;
                self.toggle_reaction(&key);
            }
            KeyCode::Left => p.sel = p.sel.min(last).saturating_sub(1),
            KeyCode::Right => p.sel = (p.sel + 1).min(last),
            KeyCode::Up => p.sel = p.sel.min(last).saturating_sub(cols),
            KeyCode::Down => p.sel = (p.sel + cols).min(last),
            KeyCode::Home => p.sel = 0,
            KeyCode::End => p.sel = last,
            KeyCode::Backspace => {
                p.query.pop();
                p.sel = 0;
            }
            KeyCode::Char(c) if !ctrl => {
                p.query.push(c);
                p.sel = 0;
            }
            _ => {}
        }
    }

    /// `e` on one of your messages: its text in the input box, to change.
    pub(super) fn edit_selected(&mut self) {
        let Some(m) = self.selected_message().filter(|m| bubbles::is_own(m, &self.me) || bubbles::is_scheduled(m)) else {
            self.status = "only your own messages can be edited".into();
            return;
        };
        let content = m.content.as_deref().unwrap_or("");
        let body = html::split_reply(content).map_or_else(|| content.to_string(), |(_, rest)| rest);
        // as rich text, formatting and mentions as they were
        let (d, lost) = ttuyrmsh_core::draft::Draft::from_html(&body, &mentions_of(&m));
        self.clear_input();
        // several lines open with the toolbar, so Enter keeps them apart
        self.formatting = d.line_count() > 1;
        self.compose = Composer::from_draft(d);
        self.reply_to = None;
        // a waiting one keeps its time unless Alt+W changes it
        self.sched.at = self.scheduled_of(&m).map(|s| s.send_at.with_timezone(&chrono::Local));
        self.editing = Some(m);
        if !lost.is_empty() {
            self.status = format!("editing: {} will not survive this edit", lost.join(" and "));
        }
        self.selected_msg = None;
        self.focus = Focus::Input;
    }

    /// `d` on one of your messages asks; `d` again deletes it.
    pub(super) fn delete_selected(&mut self) {
        let (Some(conv), Some(m)) = (self.open.clone(), self.selected_message()) else { return };
        if !bubbles::is_own(&m, &self.me) && !bubbles::is_scheduled(&m) {
            self.status = "only your own messages can be deleted".into();
            return;
        }
        let key = bubbles::key(&m);
        let waiting = self.scheduled_of(&m);
        if self.delete_armed.as_ref() != Some(&key) {
            self.delete_armed = Some(key);
            self.status = if waiting.is_some() {
                "cancel this scheduled message? d again (or Delete) cancels it, any other key keeps it".into()
            } else {
                "delete this message? d again to delete, any other key to keep it".into()
            };
            return;
        }
        self.delete_armed = None;
        if let Some(s) = waiting {
            self.move_message_selection(-1);
            return self.cancel_scheduled(s.id);
        }
        self.status = "deleted".into();
        let Some(id) = m.id.clone() else { return };
        let mut gone = m.clone();
        if let Some(p) = gone.properties.as_object_mut() {
            p.insert("deletetime".into(), json!(chrono::Utc::now().timestamp_millis().to_string()));
        }
        merge(self.history.entry(conv.clone()).or_default(), vec![gone]);
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.delete(&conv, &id).await }.await;
            b.wake.notify_one();
            if let Err(e) = res {
                let _ = tx.send(Msg::ChangeFailed { conv, old: Box::new(m), error: format!("not deleted: {e:#}") });
            }
        });
    }

    /// Downloads an image's original to the private temp folder and
    /// opens it with the desktop's image viewer.
    pub(super) fn open_image(&mut self, url: String) {
        self.status = "downloading image…".into();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let result = async {
                let session = {
                    let mut s = b.session.lock().await;
                    s.ensure_fresh(&b.http).await?;
                    s.clone()
                };
                media::fetch_original(&b.http, &session, &url).await
            }
            .await;
            let status = match result {
                Ok(path) => {
                    match ttuyrmsh_core::system::open_file(&path) {
                        Ok(()) => format!("opened {}", path.display()),
                        Err(e) => format!("image: {e:#}"),
                    }
                }
                Err(e) => format!("image: {e:#}"),
            };
            let _ = tx.send(Msg::Status(status));
        });
    }

    /// A file from a message into your Downloads folder, through Graph.
    pub(super) fn download_file(&mut self, url: String, name: String) {
        self.status = format!("downloading {}…", fit(&name, 60).trim_end());
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let result = async {
                let dir = ttuyrmsh_core::share::downloads_dir()?;
                // the lock only for the token: the download may take long
                let token = b.session.lock().await.token_for(&b.http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?;
                ttuyrmsh_core::share::download(&b.http, &token, &url, &name, &dir).await
            }
            .await;
            let status = match result {
                Ok(path) => format!("saved {}", path.display()),
                Err(e) => format!("download: {e:#}"),
            };
            let _ = tx.send(Msg::Status(status));
        });
    }

    /// Opens a link from a message. Teams and SharePoint/OneDrive links go
    /// to the ttuyrmsh browser window, which is signed in (a default browser may loop on Teams'
    /// sign-in); anything else to the default browser.
    pub(super) fn open_link(&mut self, url: String) {
        if let Some(mri) = url.strip_prefix(bubbles::PERSON_LINK) {
            return self.chat_with(mri.to_string());
        }
        if url.is_empty() {
            // a mention the message does not say who it is
            return;
        }
        let lower = url.to_ascii_lowercase();
        let host = url::Url::parse(&lower).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        let teams = lower.starts_with("https://")
            && (["teams.microsoft.com", "teams.cloud.microsoft", "teams.live.com"].contains(&host.as_str())
                // files: SharePoint and OneDrive need the signed-in window too
                || host.ends_with(".sharepoint.com"));
        let opened_in_app = teams && matches!(browser::open_app(&url), Ok(true));
        if !opened_in_app {
            open_url(&url);
        }
        self.status = format!("opening {}", fit(&url, 80).trim_end());
    }
}
