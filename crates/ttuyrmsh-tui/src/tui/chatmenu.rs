//! A chat's menus, as Teams has them: the one on the list's right-click
//! and the header's ⋯ (mark as read or unread, move to a section or out of
//! it, mute, copy its link, hide it, show a hidden one again), and the pinned
//! bar's ⋯ (show in chat, unpin, see all pinned); and your own status and
//! status message, from the list's title.

use super::*;
use ttuyrmsh_core::teams::FolderAction;

/// Which of the menus.
#[derive(Clone, PartialEq, Debug)]
enum Mode {
    Chat,
    /// the sections to move to
    Sections,
    /// the pinned bar's, on this message
    Pin(String),
    /// every pinned message
    Pinned,
    /// your status
    Status,
    /// your status message, being typed
    Note(String),
    /// your nickname for the chat (or the other person), being typed
    Nick(String),
    /// its tags, being typed
    Tags(String),
    /// an agenda event's (its id), and its answers with a message
    Event(String),
    EventMsg(String),
}

/// The open menu: for which chat, which one, at which cell.
pub(super) struct ChatMenu {
    conv: String,
    mode: Mode,
    sel: usize,
    x: u16,
    y: u16,
    /// each line's cells and its entry, from the last drawing
    hits: Vec<(Rect, usize)>,
    area: Rect,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum ChatAct {
    Read,
    Unread,
    /// the sections to move to
    Sections,
    /// into this section (folder id)
    MoveTo(String),
    /// out of its section, back to Chats
    Remove,
    CopyLink,
    Hide,
    Unhide,
    Mute(bool),
    /// to the message
    Show(String),
    /// unpinned for everyone
    Unpin(String),
    /// every pinned message
    SeeAll,
    /// your status (None: reset)
    SetStatus(Option<&'static str>),
    /// type a status message
    NoteEdit,
    NoteClear,
    NoteSave,
    NickEdit,
    NickSave,
    TagsEdit,
    TagsSave,
    /// ✦ a summary of the chat, by Claude
    Summarize,
    /// an agenda event's (its id)
    EventJoin(String),
    EventChat(String),
    EventAnswer(String, ttuyrmsh_core::calendar::Response),
    EventMsgMenu(String),
    EventAnswerText(String, ttuyrmsh_core::calendar::Response),
    EventWeb(String),
    EventDelete(String),
}

struct Entry {
    label: String,
    key: &'static str,
    act: ChatAct,
}

fn entry(label: impl Into<String>, key: &'static str, act: ChatAct) -> Entry {
    Entry { label: label.into(), key, act }
}

impl App {
    /// The section (Favorites or one of the user's) chat `id` is in.
    fn section_of(&self, id: &str) -> Option<&Folder> {
        self.folders
            .iter()
            .filter(|f| matches!(f.kind, FolderKind::Favorites | FolderKind::UserCreated))
            .find(|f| f.items.iter().any(|i| i == id))
    }

    fn chat_menu_entries(&self, conv: &str, mode: &Mode) -> Vec<Entry> {
        match mode {
            Mode::Status => return self.status_entries(),
            Mode::Note(text) => return vec![entry(format!("✎ {text}▏"), "Enter", ChatAct::NoteSave)],
            Mode::Nick(text) => return vec![entry(format!("nickname: {text}▏"), "Enter", ChatAct::NickSave)],
            Mode::Tags(text) => return vec![entry(format!("tags: {text}▏"), "Enter", ChatAct::TagsSave)],
            Mode::Event(id) => return self.event_entries(id),
            Mode::EventMsg(id) => {
                use ttuyrmsh_core::calendar::Response as R;
                return vec![
                    entry("Accept, with a message…", "A", ChatAct::EventAnswerText(id.clone(), R::Accepted)),
                    entry("Tentative, with a message…", "T", ChatAct::EventAnswerText(id.clone(), R::Tentative)),
                    entry("Decline, with a message…", "D", ChatAct::EventAnswerText(id.clone(), R::Declined)),
                ];
            }
            _ => {}
        }
        let Some(c) = self.conv(conv) else { return Vec::new() };
        let here = self.section_of(conv).map(|f| f.id.clone());
        match mode {
            Mode::Pin(id) => {
                return vec![
                    entry("Show in chat", "S", ChatAct::Show(id.clone())),
                    entry("Unpin for everyone", "U", ChatAct::Unpin(id.clone())),
                    entry("See all", "A", ChatAct::SeeAll),
                ]
            }
            Mode::Pinned => {
                let pinned = self.info.get(conv).map(|i| i.thread.pinned.clone()).unwrap_or_default();
                return pinned
                    .into_iter()
                    .map(|id| {
                        let (who, text, when) = self.pinned_summary(conv, &id);
                        let line = format!("📌 {who}: {}", text.replace('\n', " "));
                        Entry { label: format!("{}  {when}", fit(&line, 56)), key: "", act: ChatAct::Show(id) }
                    })
                    .collect();
            }
            Mode::Chat | Mode::Sections | Mode::Status | Mode::Note(_) | Mode::Nick(_) | Mode::Tags(_) | Mode::Event(_) | Mode::EventMsg(_) => {}
        }
        if *mode == Mode::Sections {
            return self
                .folders
                .iter()
                .filter(|f| matches!(f.kind, FolderKind::Favorites | FolderKind::UserCreated))
                .filter(|f| Some(&f.id) != here.as_ref())
                .map(|f| entry(f.name.clone(), "", ChatAct::MoveTo(f.id.clone())))
                .collect();
        }
        let mut v = vec![if self.unread.contains(conv) || c.marked_unread() {
            entry("Mark as read", "U", ChatAct::Read)
        } else {
            entry("Mark as unread", "U", ChatAct::Unread)
        }];
        if !self.folders.is_empty() {
            v.push(entry("Move to section", "M ›", ChatAct::Sections));
        }
        if here.is_some() {
            v.push(entry("Remove from section", "R", ChatAct::Remove));
        }
        // the service mutes threads only: not Notes
        if !c.id.starts_with("48:") {
            v.push(if c.is_muted() { entry("Unmute", "N", ChatAct::Mute(false)) } else { entry("Mute", "N", ChatAct::Mute(true)) });
        }
        v.push(entry("Copy link", "C", ChatAct::CopyLink));
        // our own layer: only here, never sent
        if c.id != ttuyrmsh_core::chatsvc::NOTES_ID {
            let key = self.own_key(conv);
            let who = if key == *conv { "this chat" } else { "them" };
            v.push(entry(if self.names.nick(&key).is_some() { format!("Nickname for {who} (change)") } else { format!("Nickname for {who}") }, "K", ChatAct::NickEdit));
            let tags = self.tags_of(&key);
            v.push(entry(if tags.is_empty() { format!("Tag {who}") } else { format!("Tags: {}", tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ")) }, "T", ChatAct::TagsEdit));
        }
        if !c.id.starts_with("48:") || c.id == ttuyrmsh_core::chatsvc::NOTES_ID {
            v.push(entry("✦ Summarize with Claude", "S", ChatAct::Summarize));
        }
        v.push(if c.is_hidden() { entry("Show in the list", "H", ChatAct::Unhide) } else { entry("Hide", "H", ChatAct::Hide) });
        v
    }

    /// Opens chat `conv`'s menu with its corner at (`x`, `y`).
    pub(super) fn open_chat_menu(&mut self, conv: String, x: u16, y: u16) {
        if self.conv(&conv).is_none() {
            return;
        }
        self.chat_menu = Some(ChatMenu { conv, mode: Mode::Chat, sel: 0, x, y, hits: Vec::new(), area: Rect::default() });
    }

    /// An agenda event's menu: join, its chat, your answer, Outlook.
    pub(super) fn open_event_menu(&mut self, id: String, x: u16, y: u16) {
        self.chat_menu = Some(ChatMenu { conv: String::new(), mode: Mode::Event(id), sel: 0, x, y, hits: Vec::new(), area: Rect::default() });
    }

    fn event_entries(&self, id: &str) -> Vec<Entry> {
        use ttuyrmsh_core::calendar::Response as R;
        let Some(e) = self.event(id) else { return Vec::new() };
        let mut v = Vec::new();
        if e.join_url.is_some() && !e.cancelled {
            v.push(entry("↗ Join", "J", ChatAct::EventJoin(id.into())));
        }
        if e.chat.is_some() {
            v.push(entry("💬 Meeting chat", "C", ChatAct::EventChat(id.into())));
        }
        if e.response == R::Organizer {
            let what = if e.attendees > 0 { format!("✗ Cancel it ({} people are told)", e.attendees) } else { "✗ Delete it".to_string() };
            v.push(entry(what, "X", ChatAct::EventDelete(id.into())));
        } else if !e.cancelled {
            let who = if e.organizer.is_empty() { "the organizer".to_string() } else { fit(&e.organizer, 20).trim_end().to_string() };
            for (r, label, key) in [(R::Accepted, "✓ Accept", "A"), (R::Tentative, "? Tentative", "T"), (R::Declined, "✗ Decline", "D")] {
                let now = if e.response == r { " (now)" } else { "" };
                v.push(entry(format!("{label}{now}"), key, ChatAct::EventAnswer(id.into(), r)));
            }
            v.push(entry(format!("Answer with a message to {who}"), "M ›", ChatAct::EventMsgMenu(id.into())));
        }
        if e.web_link.is_some() {
            v.push(entry("Open in Outlook", "W", ChatAct::EventWeb(id.into())));
        }
        v
    }

    /// The pinned bar's menu, on message `id`.
    pub(super) fn open_pin_menu(&mut self, conv: String, id: String, x: u16, y: u16) {
        self.chat_menu = Some(ChatMenu { conv, mode: Mode::Pin(id), sel: 0, x, y, hits: Vec::new(), area: Rect::default() });
    }

    /// Every pinned message of the open chat (Alt+P, or "See all").
    pub(super) fn open_pinned_list(&mut self) {
        let Some(conv) = self.open.clone().filter(|c| self.info.get(c).is_some_and(|i| !i.thread.pinned.is_empty())) else {
            self.status = "nothing pinned here".into();
            return;
        };
        let (x, y) = self.pin_bar.map_or((self.chat_area.x + 2, self.chat_area.y + 4), |(r, _, _)| (r.x + 1, r.y + 1));
        self.chat_menu = Some(ChatMenu { conv, mode: Mode::Pinned, sel: 0, x, y, hits: Vec::new(), area: Rect::default() });
        self.status = "Enter goes to the message · u unpins for everyone · Esc closes".into();
    }

    /// Your status menu, by the list's title.
    pub(super) fn open_status_menu(&mut self) {
        let x = self.list_area.right().saturating_sub(26);
        self.chat_menu = Some(ChatMenu { conv: self.me.clone(), mode: Mode::Status, sel: 0, x, y: self.list_area.y + 1, hits: Vec::new(), area: Rect::default() });
    }

    fn status_entries(&self) -> Vec<Entry> {
        let mine = self.presences.get(&self.me);
        let keys = ["A", "B", "D", "R", "W", "O"];
        let mut v: Vec<Entry> = teams::STATUSES
            .iter()
            .zip(keys)
            .map(|((label, a), key)| {
                let on = mine.is_some_and(|p| p.availability == *a);
                entry(format!("{} {label}", if on { "✓" } else { " " }), key, ChatAct::SetStatus(Some(a)))
            })
            .collect();
        v.push(entry("  Reset status", "X", ChatAct::SetStatus(None)));
        let note = mine.and_then(|p| p.note.clone()).filter(|n| !n.trim().is_empty());
        v.push(entry(if note.is_some() { "  Edit status message" } else { "  Set status message" }, "M", ChatAct::NoteEdit));
        if note.is_some() {
            v.push(entry("  Clear status message", "C", ChatAct::NoteClear));
        }
        v
    }

    /// Your status, here at once and then on the service; your presence
    /// read again after.
    fn set_my_status(&mut self, availability: Option<&'static str>) {
        if let (Some(a), Some(p)) = (availability, self.presences.get_mut(&self.me)) {
            p.availability = a.to_string();
            p.activity = a.to_string();
        }
        self.status = match availability {
            Some(a) => format!("status: {}", teams::STATUSES.iter().find(|s| s.1 == a).map_or(a, |s| s.0)),
            None => "status reset".into(),
        };
        self.after_status_change(move |http, s| Box::pin(async move { teams::set_status(&http, s, availability, None).await }));
    }

    fn set_my_note(&mut self, note: String) {
        if let Some(p) = self.presences.get_mut(&self.me) {
            p.note = Some(note.clone()).filter(|n| !n.is_empty());
        }
        self.status = if note.is_empty() { "status message cleared".into() } else { "status message set".into() };
        self.after_status_change(move |http, s| Box::pin(async move { teams::set_status_message(&http, s, &note, None).await }));
    }

    /// Runs a change to your presence, then reads it again.
    fn after_status_change<F>(&mut self, change: F)
    where
        F: for<'a> FnOnce(Client, &'a mut Session) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> + Send + 'static,
    {
        let (b, tx, me) = (self.backend.clone(), self.tx.clone(), self.me.clone());
        tokio::spawn(async move {
            let mut s = b.session.lock().await;
            let res = match s.ensure_fresh(&b.http).await {
                Ok(_) => change(b.http.clone(), &mut s).await,
                Err(e) => Err(e),
            };
            if let Err(e) = res {
                let _ = tx.send(Msg::Status(format!("could not change your status: {e:#}")));
            }
            drop(s);
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let mut s = b.session.lock().await;
            if let Ok(p) = teams::presence(&b.http, &mut s, std::slice::from_ref(&me)).await {
                let _ = tx.send(Msg::Presences(p));
            }
        });
    }

    /// The menu of the list's selected chat, by its row.
    pub(super) fn open_selected_chat_menu(&mut self) {
        let Some(id) = self.selected_id().filter(|id| !is_panel(id)) else { return };
        let chips = self.forwarding.is_none() as u16;
        let row = self.list_state.selected().unwrap_or(0).saturating_sub(self.list_state.offset()) as u16;
        let y = self.list_area.y + 2 + chips + row;
        self.open_chat_menu(id, self.list_area.x + 4, y);
    }

    /// A key while the menu is open (all keys are its own).
    pub(super) fn key_chat_menu(&mut self, k: KeyEvent) {
        let Some(m) = &self.chat_menu else { return };
        let (conv, mode) = (m.conv.clone(), m.mode.clone());
        let items = self.chat_menu_entries(&conv, &mode);
        if items.is_empty() {
            self.chat_menu = None;
            return;
        }
        let sel = m.sel.min(items.len() - 1);
        // typing the status message, a nickname or tags: keys are text
        if let Mode::Note(text) | Mode::Nick(text) | Mode::Tags(text) = &mode {
            let mut text = text.clone();
            match k.code {
                KeyCode::Enter => {
                    let save = match mode {
                        Mode::Nick(_) => ChatAct::NickSave,
                        Mode::Tags(_) => ChatAct::TagsSave,
                        _ => ChatAct::NoteSave,
                    };
                    return self.chat_act(&conv, save);
                }
                KeyCode::Esc => {
                    if let Some(m) = self.chat_menu.as_mut() {
                        m.mode = if matches!(mode, Mode::Note(_)) { Mode::Status } else { Mode::Chat };
                    }
                    return;
                }
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c) => text.push(c),
                _ => return,
            }
            if let Some(m) = self.chat_menu.as_mut() {
                m.mode = match mode {
                    Mode::Nick(_) => Mode::Nick(text),
                    Mode::Tags(_) => Mode::Tags(text),
                    _ => Mode::Note(text),
                };
            }
            return;
        }
        if mode == Mode::Pinned && matches!(k.code, KeyCode::Char('u') | KeyCode::Delete) {
            if let ChatAct::Show(id) = &items[sel].act {
                return self.chat_act(&conv, ChatAct::Unpin(id.clone()));
            }
        }
        let letter = match k.code {
            KeyCode::Char(c) => Some(c.to_ascii_uppercase()),
            _ => None,
        };
        if let Some(it) = letter.and_then(|l| items.iter().find(|i| i.key.starts_with(l))) {
            return self.chat_act(&conv, it.act.clone());
        }
        let Some(m) = self.chat_menu.as_mut() else { return };
        match k.code {
            KeyCode::Esc | KeyCode::Left if mode == Mode::Sections => {
                m.mode = Mode::Chat;
                m.sel = 0;
            }
            KeyCode::Esc | KeyCode::Left if matches!(mode, Mode::EventMsg(_)) => {
                if let Mode::EventMsg(id) = mode {
                    m.mode = Mode::Event(id);
                }
                m.sel = 0;
            }
            KeyCode::Esc | KeyCode::Left => self.chat_menu = None,
            KeyCode::Up => m.sel = (sel + items.len() - 1) % items.len(),
            KeyCode::Down | KeyCode::Tab => m.sel = (sel + 1) % items.len(),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char(' ') => self.chat_act(&conv, items[sel].act.clone()),
            _ => {}
        }
    }

    /// A click while the menu is open: an entry, or outside (it closes).
    pub(super) fn click_chat_menu(&mut self, x: u16, y: u16) {
        let Some(m) = &self.chat_menu else { return };
        let at = ratatui::layout::Position { x, y };
        let Some(&(_, n)) = m.hits.iter().find(|(r, _)| r.contains(at)) else {
            if !m.area.contains(at) {
                self.chat_menu = None;
            }
            return;
        };
        let conv = m.conv.clone();
        if let Some(it) = self.chat_menu_entries(&conv, &m.mode).into_iter().nth(n) {
            self.chat_act(&conv, it.act);
        }
    }

    fn chat_act(&mut self, conv: &str, act: ChatAct) {
        if act == ChatAct::Sections {
            if let Some(m) = self.chat_menu.as_mut() {
                m.mode = Mode::Sections;
                m.sel = 0;
            }
            return;
        }
        if act == ChatAct::SeeAll {
            return self.open_pinned_list();
        }
        if let ChatAct::EventMsgMenu(id) = &act {
            if let Some(m) = self.chat_menu.as_mut() {
                m.mode = Mode::EventMsg(id.clone());
                m.sel = 0;
            }
            return;
        }
        if matches!(act, ChatAct::EventJoin(_) | ChatAct::EventChat(_) | ChatAct::EventAnswer(..) | ChatAct::EventAnswerText(..) | ChatAct::EventWeb(_) | ChatAct::EventDelete(_)) {
            self.chat_menu = None;
            return self.event_act(act);
        }
        if act == ChatAct::NoteEdit {
            let now = self.presences.get(&self.me).and_then(|p| p.note.clone()).unwrap_or_default();
            if let Some(m) = self.chat_menu.as_mut() {
                m.mode = Mode::Note(now);
                m.sel = 0;
            }
            return;
        }
        if matches!(act, ChatAct::NickEdit | ChatAct::TagsEdit) {
            let key = self.own_key(conv);
            let mode = if act == ChatAct::NickEdit {
                Mode::Nick(self.names.nick(&key).unwrap_or_default().to_string())
            } else {
                Mode::Tags(self.tags_of(&key).join(" "))
            };
            if let Some(m) = self.chat_menu.as_mut() {
                m.mode = mode;
                m.sel = 0;
            }
            return;
        }
        let note = match self.chat_menu.as_ref().map(|m| &m.mode) {
            Some(Mode::Note(t) | Mode::Nick(t) | Mode::Tags(t)) => t.trim().to_string(),
            _ => String::new(),
        };
        self.chat_menu = None;
        let keep = self.selected_id();
        match act {
            ChatAct::Read => {
                self.mark_chat_read(conv);
                self.status = "marked as read".into();
            }
            ChatAct::Unread => self.mark_chat_unread(conv),
            ChatAct::MoveTo(to) => {
                let from = self.section_of(conv).map(|f| f.id.clone());
                let name = self.folders.iter().find(|f| f.id == to).map(|f| f.name.clone()).unwrap_or_default();
                self.status = format!("moved to {name}");
                self.change_sections(conv, from, Some(to));
            }
            ChatAct::Remove => {
                let from = self.section_of(conv).map(|f| f.id.clone());
                self.status = "back in Chats".into();
                self.change_sections(conv, from, None);
            }
            ChatAct::CopyLink => {
                let Some(url) = self.conv(conv).map(|c| c.link()) else { return };
                self.status = match copy_to_clipboard(&url) {
                    Ok(_) => "link copied".into(),
                    Err(e) => format!("copy failed: {e:#}"),
                };
            }
            ChatAct::Mute(on) => self.mute_chat(conv, on),
            ChatAct::Hide => self.hide_chat(conv, true),
            ChatAct::Unhide => self.hide_chat(conv, false),
            ChatAct::Show(id) => {
                self.focus = Focus::Messages;
                self.jump_to = Some((conv.to_string(), id, 0));
                self.try_jump();
                return;
            }
            ChatAct::Unpin(id) => self.set_pin(conv.to_string(), id, false),
            ChatAct::SetStatus(a) => self.set_my_status(a),
            ChatAct::NoteSave => self.set_my_note(note),
            ChatAct::NoteClear => self.set_my_note(String::new()),
            ChatAct::NickSave => {
                let key = self.own_key(conv);
                self.set_nick(&key, &note);
            }
            ChatAct::TagsSave => {
                let key = self.own_key(conv);
                self.set_tags(&key, &note);
            }
            ChatAct::Summarize => {
                // its messages are needed: open it first
                if self.open.as_deref() != Some(conv) {
                    self.select_id(Some(conv));
                    self.open_conv(conv);
                    self.status = "opened: ⋯ › Summarize again once its messages are here".into();
                } else {
                    self.summarize(conv, crate::ai::Span::Messages(crate::ai::SUMMARY_MESSAGES));
                }
            }
            ChatAct::Sections | ChatAct::SeeAll | ChatAct::NoteEdit | ChatAct::NickEdit | ChatAct::TagsEdit => {}
            ChatAct::EventJoin(_) | ChatAct::EventChat(_) | ChatAct::EventAnswer(..) | ChatAct::EventMsgMenu(_) | ChatAct::EventAnswerText(..) | ChatAct::EventWeb(_) | ChatAct::EventDelete(_) => {}
        }
        self.select_id(keep.as_deref());
    }

    /// Read up to its last message, and a "Mark as unread" cleared, as
    /// opening it does.
    pub(super) fn mark_chat_read(&mut self, id: &str) {
        if self.unread.remove(id) {
            if let Some(m) = self.conv(id).and_then(|c| c.last_message.clone()) {
                self.mark_read(id, &m);
            }
        }
        if self.conv(id).is_some_and(|c| c.marked_unread()) {
            if let Some(c) = self.convs.iter_mut().find(|c| c.id == id) {
                if let Some(p) = c.properties.as_object_mut() {
                    p.insert("consumptionHorizonBookmark".into(), json!(format!("0;{};0", chrono::Utc::now().timestamp_millis())));
                }
            }
            let (b, id) = (self.backend.clone(), id.to_string());
            tokio::spawn(async move {
                if let Ok(c) = b.client().await {
                    let _ = c.clear_unread_mark(&id).await;
                }
            });
        }
    }

    /// Teams' "Mark as unread" on a chat: from its last message.
    fn mark_chat_unread(&mut self, id: &str) {
        let Some(m) = self.conv(id).and_then(|c| c.last_message.clone()) else { return };
        self.mark_unread_from(id.to_string(), m);
    }

    /// Out of section `from` and into `to` (None: back to Chats), here at
    /// once and then on the server, whose sections are read again after.
    fn change_sections(&mut self, conv: &str, from: Option<String>, to: Option<String>) {
        for f in &mut self.folders {
            if Some(&f.id) == from.as_ref() {
                f.items.retain(|i| i != conv);
            }
            if Some(&f.id) == to.as_ref() && !f.items.iter().any(|i| i == conv) {
                f.items.push(conv.to_string());
            }
        }
        let (b, tx, conv) = (self.backend.clone(), self.tx.clone(), conv.to_string());
        tokio::spawn(async move {
            let mut actions = Vec::new();
            if let Some(to) = &to {
                actions.push(FolderAction::Add { folder: to, item: &conv });
            }
            if let Some(from) = &from {
                actions.push(FolderAction::Remove { folder: from, item: &conv });
            }
            let mut s = b.session.lock().await;
            let res = async {
                s.ensure_fresh(&b.http).await?;
                teams::change_folders(&b.http, &mut s, &actions).await
            }
            .await;
            if let Err(e) = res {
                let _ = tx.send(Msg::Status(format!("could not change sections: {e:#}")));
            }
            let _ = tx.send(Msg::Folders(teams::folders(&b.http, &mut s).await));
        });
    }

    /// A new section of yours, named, and `conv` moved into it (out of
    /// the one it was in).
    pub(super) fn new_section(&mut self, conv: &str, name: String) {
        let from = self
            .folders
            .iter()
            .find(|f| matches!(f.kind, teams::FolderKind::UserCreated | teams::FolderKind::Favorites) && f.items.iter().any(|i| i == conv))
            .map(|f| f.id.clone());
        self.status = format!("making section {name}…");
        let (b, tx, conv) = (self.backend.clone(), self.tx.clone(), conv.to_string());
        tokio::spawn(async move {
            let mut s = b.session.lock().await;
            let res = async {
                s.ensure_fresh(&b.http).await?;
                let id = teams::add_folder(&b.http, &mut s, &name).await?;
                let mut actions = vec![FolderAction::Add { folder: &id, item: &conv }];
                if let Some(from) = &from {
                    actions.push(FolderAction::Remove { folder: from, item: &conv });
                }
                teams::change_folders(&b.http, &mut s, &actions).await
            }
            .await;
            let _ = tx.send(Msg::Status(match res {
                Ok(()) => format!("section {name} made, with this chat in it"),
                Err(e) => format!("could not make the section: {e:#}"),
            }));
            let _ = tx.send(Msg::Folders(teams::folders(&b.http, &mut s).await));
        });
    }

    /// Teams' "Mute": no notifications from it (an @ to you still comes),
    /// 🔕 in the list.
    fn mute_chat(&mut self, conv: &str, mute: bool) {
        if let Some(p) = self.convs.iter_mut().find(|c| c.id == conv).and_then(|c| c.properties.as_object_mut()) {
            p.insert("alerts".into(), json!(if mute { "false" } else { "true" }));
        }
        self.status = if mute { "🔕 muted: no notifications from it, but for an @ to you".into() } else { "unmuted".into() };
        let (b, tx, conv) = (self.backend.clone(), self.tx.clone(), conv.to_string());
        tokio::spawn(async move {
            if let Err(e) = async { b.client().await?.set_muted(&conv, mute).await }.await {
                let _ = tx.send(Msg::Status(format!("could not {} the chat: {e:#}", if mute { "mute" } else { "unmute" })));
            }
        });
    }

    /// Teams' "Hide": out of the list until a new message; `false` shows
    /// it again.
    fn hide_chat(&mut self, conv: &str, hide: bool) {
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(p) = self.convs.iter_mut().find(|c| c.id == conv).and_then(|c| c.properties.as_object_mut()) {
            p.insert("unpinnedTime".into(), json!(if hide { now } else { 0 }));
        }
        self.status = if hide { "hidden until a new message comes (/ still finds it)".into() } else { "back in the list".into() };
        let (b, tx, conv) = (self.backend.clone(), self.tx.clone(), conv.to_string());
        tokio::spawn(async move {
            let res = async {
                let c = b.client().await?;
                if hide {
                    c.hide_chat(&conv).await
                } else {
                    c.unhide_chat(&conv).await
                }
            }
            .await;
            if let Err(e) = res {
                let _ = tx.send(Msg::Status(format!("could not {} the chat: {e:#}", if hide { "hide" } else { "show" })));
            }
            // the service may have taken it out of its section: as it says
            let mut s = b.session.lock().await;
            if s.ensure_fresh(&b.http).await.is_ok() {
                let _ = tx.send(Msg::Folders(teams::folders(&b.http, &mut s).await));
            }
        });
    }

    /// The menu over everything, at its corner (kept on screen).
    pub(super) fn draw_chat_menu(&mut self, f: &mut Frame) {
        let Some(m) = &self.chat_menu else { return };
        let items = self.chat_menu_entries(&m.conv, &m.mode);
        if items.is_empty() {
            self.chat_menu = None;
            return;
        }
        let sel = m.sel.min(items.len() - 1);
        let lw = items.iter().map(|i| width_of(&i.label)).max().unwrap_or(4);
        let kw = items.iter().map(|i| width_of(i.key)).max().unwrap_or(0);
        let w = (lw + kw + 5) as u16;
        let screen = f.area();
        let (bw, bh) = ((w + 2).min(screen.width), (items.len() as u16 + 2).min(screen.height));
        let x = m.x.min(screen.right().saturating_sub(bw));
        let y = if m.y + bh <= screen.bottom() { m.y } else { m.y.saturating_sub(bh + 1) };
        let r = Rect::new(x, y, bw, bh);
        let sel_st = Style::new().bg(Color::Rgb(70, 66, 130)).fg(Color::White);
        let dim = Style::new().fg(Color::Rgb(120, 120, 130));
        let lines: Vec<Line> = items
            .iter()
            .enumerate()
            .map(|(n, it)| {
                let st = if n == sel { sel_st } else { Style::new() };
                let pad = (w as usize).saturating_sub(1 + width_of(&it.label) + width_of(it.key) + 1);
                Line::from(vec![
                    Span::styled(format!(" {}{}", it.label, " ".repeat(pad)), st),
                    Span::styled(format!("{} ", it.key), if n == sel { st } else { dim }),
                ])
            })
            .collect();
        let block = Block::bordered()
            .border_style(Style::new().fg(Color::Rgb(90, 90, 110)))
            .style(Style::new().bg(Color::Rgb(40, 42, 50)).fg(Color::Rgb(220, 220, 225)));
        let inner = block.inner(r);
        f.render_widget(Clear, r);
        f.render_widget(Paragraph::new(lines).block(block), r);
        let hits = (0..items.len().min(inner.height as usize)).map(|n| (Rect::new(inner.x, inner.y + n as u16, inner.width, 1), n)).collect();
        if let Some(m) = self.chat_menu.as_mut() {
            m.hits = hits;
            m.area = r;
        }
    }
}
