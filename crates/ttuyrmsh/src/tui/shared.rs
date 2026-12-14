//! A chat's "Shared" tab, as Teams has it: the files and links its
//! messages carry, newest first, read from the local cache (so as far back
//! as the history was fetched).

use super::*;
use ttuyrmsh_core::cache::Cache;

/// The most items gathered, and messages read, for one chat.
const MAX_ITEMS: usize = 500;
const MAX_MESSAGES: usize = 20_000;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct SharedItem {
    file: bool,
    name: String,
    url: String,
    who: String,
    when: String,
    /// the message it came in
    msg: String,
}

/// The open tab over the conversation.
pub(super) struct Shared {
    conv: String,
    /// `None` while reading the cache
    items: Option<Vec<SharedItem>>,
    /// files (else links)
    files: bool,
    sel: usize,
    top: usize,
    /// each drawn row: its screen row and its item
    hits: Vec<(u16, usize)>,
    area: Rect,
}

/// Files and links of `msgs` (newest first), one per address.
pub(super) fn shared_items(msgs: &[Message]) -> Vec<SharedItem> {
    let mut out: Vec<SharedItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for m in msgs {
        if !m.is_chat() || m.is_deleted() {
            continue;
        }
        let (Some(msg), who, when) = (m.id.clone(), m.imdisplayname.clone().unwrap_or_default(), message_time(m.time())) else { continue };
        let item = |file: bool, name: String, url: String| SharedItem { file, name, url, who: who.clone(), when: when.clone(), msg: msg.clone() };
        for f in m.files() {
            let url = f.url.clone().unwrap_or_default();
            if seen.insert(format!("f:{}", if url.is_empty() { &f.name } else { &url })) {
                out.push(item(true, f.name, url));
            }
        }
        for url in html::to_rich(m.content.as_deref().unwrap_or("")).links {
            if (url.starts_with("https://") || url.starts_with("http://")) && seen.insert(format!("l:{url}")) {
                out.push(item(false, url.clone(), url));
            }
        }
    }
    out
}

/// The chat's items from the cache, newest first, a page at a time.
fn read_shared(cache: &Cache, conv: &str) -> Vec<SharedItem> {
    let mut items = Vec::new();
    let mut before = None;
    let mut read = 0;
    while items.len() < MAX_ITEMS && read < MAX_MESSAGES {
        let Ok(mut page) = cache.messages_before(conv, before, 500) else { break };
        let Some(first) = page.first() else { break };
        before = Some(first.sort_key().0);
        read += page.len();
        page.reverse();
        let mut more = shared_items(&page);
        // one per address across pages too
        more.retain(|i| !items.iter().any(|o: &SharedItem| o.file == i.file && o.url == i.url && o.name == i.name));
        items.extend(more);
    }
    items.truncate(MAX_ITEMS);
    items
}

impl Shared {
    pub(super) fn is_of(&self, conv: &str) -> bool {
        self.conv == conv
    }
}

impl App {
    /// The open chat's Shared tab (Alt+O, the header's 📎).
    pub(super) fn open_shared(&mut self) {
        let Some(conv) = self.open.clone().filter(|c| !is_panel(c)) else { return };
        let Some(cache) = self.backend.cache.clone() else {
            self.status = "Shared reads the local cache, which is off".into();
            return;
        };
        self.card = None;
        self.chat_menu = None;
        self.shared = Some(Shared { conv: conv.clone(), items: None, files: true, sel: 0, top: 0, hits: Vec::new(), area: Rect::default() });
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let items = read_shared(&cache, &conv);
            let _ = tx.send(Msg::Shared(conv, items));
        });
    }

    pub(super) fn shared_loaded(&mut self, conv: String, items: Vec<SharedItem>) {
        if let Some(s) = self.shared.as_mut().filter(|s| s.conv == conv) {
            // no files: links first
            s.files = items.iter().any(|i| i.file) || items.is_empty();
            s.items = Some(items);
        }
    }

    /// The items of the side shown.
    fn shared_shown(&self) -> Vec<SharedItem> {
        let Some(s) = &self.shared else { return Vec::new() };
        s.items.iter().flatten().filter(|i| i.file == s.files).cloned().collect()
    }

    pub(super) fn key_shared(&mut self, k: KeyEvent) {
        let shown = self.shared_shown();
        let Some(s) = self.shared.as_mut() else { return };
        let last = shown.len().saturating_sub(1);
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => self.shared = None,
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => {
                s.files = !s.files;
                s.sel = 0;
                s.top = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => s.sel = s.sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => s.sel = (s.sel + 1).min(last),
            KeyCode::PageUp => s.sel = s.sel.saturating_sub(10),
            KeyCode::PageDown => s.sel = (s.sel + 10).min(last),
            KeyCode::Home => s.sel = 0,
            KeyCode::End => s.sel = last,
            _ => {
                let Some(it) = shown.get(s.sel.min(last)).cloned() else { return };
                self.shared_act(k.code, it);
            }
        }
    }

    /// Enter opens, d downloads (files), g goes to its message, y copies the
    /// address.
    fn shared_act(&mut self, key: KeyCode, it: SharedItem) {
        match key {
            KeyCode::Enter if !it.url.is_empty() => self.open_link(it.url),
            KeyCode::Char('d') if it.file && !it.url.is_empty() => self.download_file(it.url, it.name),
            KeyCode::Char('g') => {
                let Some(s) = self.shared.take() else { return };
                self.focus = Focus::Messages;
                self.jump_to = Some((s.conv, it.msg, 0));
                self.try_jump();
            }
            KeyCode::Char('y') if !it.url.is_empty() => {
                self.status = match copy_to_clipboard(&it.url) {
                    Ok(_) => "link copied".into(),
                    Err(e) => format!("copy failed: {e:#}"),
                };
            }
            _ => {}
        }
    }

    /// A click: on the Files/Links switch, on an item (a second click on
    /// it opens it); outside the tab it closes.
    pub(super) fn click_shared(&mut self, x: u16, y: u16) {
        let Some(s) = self.shared.as_mut() else { return };
        if !s.area.contains(ratatui::layout::Position { x, y }) {
            self.shared = None;
            return;
        }
        if y == s.area.y {
            s.files = x < s.area.x + 14;
            s.sel = 0;
            s.top = 0;
            return;
        }
        let Some(&(_, n)) = s.hits.iter().find(|(row, _)| *row == y) else { return };
        if s.sel == n {
            let shown = self.shared_shown();
            if let Some(it) = shown.get(n).cloned() {
                self.shared_act(KeyCode::Enter, it);
            }
        } else {
            s.sel = n;
        }
    }

    pub(super) fn scroll_shared(&mut self, up: bool) {
        let last = self.shared_shown().len().saturating_sub(1);
        if let Some(s) = self.shared.as_mut() {
            s.sel = if up { s.sel.saturating_sub(3) } else { (s.sel + 3).min(last) };
        }
    }

    /// The tab over the conversation's area.
    pub(super) fn draw_shared(&mut self, f: &mut Frame) {
        let Some(s) = &self.shared else { return };
        let area = self.chat_area;
        if area.height < 4 || area.width < 20 {
            return;
        }
        let shown = self.shared_shown();
        let (nf, nl) = s.items.as_ref().map_or((0, 0), |v| (v.iter().filter(|i| i.file).count(), v.iter().filter(|i| !i.file).count()));
        let on = Style::new().fg(Color::White).bg(Color::Rgb(70, 66, 130)).add_modifier(Modifier::BOLD);
        let off = Style::new().fg(Color::Rgb(150, 150, 150));
        let dim = Style::new().fg(Color::Rgb(120, 120, 130));
        let mut lines = vec![Line::from(vec![
            Span::styled(format!(" Files ({nf}) "), if s.files { on } else { off }),
            Span::raw(" "),
            Span::styled(format!(" Links ({nl}) "), if s.files { off } else { on }),
        ])];
        let rows = area.height as usize - 3;
        let sel = s.sel.min(shown.len().saturating_sub(1));
        let top = if sel < s.top { sel } else if sel >= s.top + rows { sel + 1 - rows } else { s.top };
        let width = area.width as usize;
        let mut hits = Vec::new();
        if s.items.is_none() {
            lines.push(Line::styled(" reading the cache…", dim));
        } else if shown.is_empty() {
            lines.push(Line::styled(if s.files { " No files in what was fetched of this chat." } else { " No links in what was fetched of this chat." }, dim));
        }
        for (n, it) in shown.iter().enumerate().skip(top).take(rows) {
            let st = if n == sel { Style::new().bg(Color::Rgb(40, 44, 52)).add_modifier(Modifier::BOLD) } else { Style::new() };
            let tail = format!("  {} · {} ", it.who, it.when);
            let tail_w = width_of(&tail).min(width / 2);
            let icon = if it.file { " 📎 " } else { " 🔗 " };
            let name = fit(&it.name, width.saturating_sub(4 + tail_w));
            hits.push((area.y + lines.len() as u16, n));
            lines.push(Line::from(vec![
                Span::styled(icon, st),
                Span::styled(name, st),
                Span::styled(fit(&tail, tail_w), if n == sel { st } else { dim }),
            ]));
        }
        while lines.len() < area.height as usize - 1 {
            lines.push(Line::from(""));
        }
        lines.push(Line::styled(" Enter open · d download · g go to the message · y copy link · Tab files/links · Esc back", dim));
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(lines), area);
        if let Some(s) = self.shared.as_mut() {
            s.top = top;
            s.sel = sel;
            s.hits = hits;
            s.area = area;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_links_newest_first_once_each() {
        let mk = |id: &str, name: &str, content: &str, files: &str| -> Message {
            serde_json::from_value(json!({
                "id": id, "imdisplayname": name, "content": content, "messagetype": "RichText/Html",
                "originalarrivaltime": "2026-03-02T13:00:00.000Z",
                "properties": { "files": files },
            }))
            .unwrap()
        };
        let msgs = vec![
            mk("3", "Bia", r#"<p>de novo <a href="https://x.io/a">a</a></p>"#, ""),
            mk("2", "Ana", r#"<p>veja <a href="https://x.io/a">a</a> e <a href="mailto:c@x.io">c</a></p>"#,
                r#"[{"fileName":"plano.xlsx","objectUrl":"https://x.sharepoint.com/plano.xlsx"}]"#),
            mk("1", "Caio", "<p>nada aqui</p>", ""),
        ];
        let items = shared_items(&msgs);
        let got: Vec<(bool, &str, &str, &str)> = items.iter().map(|i| (i.file, i.name.as_str(), i.who.as_str(), i.msg.as_str())).collect();
        // the link once, from the newest message; mailto is not a link here
        assert_eq!(got, vec![(false, "https://x.io/a", "Bia", "3"), (true, "plano.xlsx", "Ana", "2")]);
    }
}
