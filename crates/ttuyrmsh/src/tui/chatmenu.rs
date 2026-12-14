//! A chat's menus, as Teams has them: the one on the list's right-click
//! and the header's ⋯ (mark as read or unread, move to a section or out of
//! it, mute, copy its link, hide it, show a hidden one again), and the pinned
//! bar's ⋯ (show in chat, unpin, see all pinned).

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
enum ChatAct {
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
            Mode::Chat | Mode::Sections => {}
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
            ChatAct::Sections | ChatAct::SeeAll => {}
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
