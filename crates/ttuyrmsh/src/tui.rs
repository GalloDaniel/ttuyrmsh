//! Terminal UI: chat list on the left, conversation and input on the right.
//!
//! One task owns the `App` state and redraws after each message on `rx`.
//! Everything slow (HTTP) runs in spawned tasks that report back on `tx`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use ttuyrmsh_core::chatsvc::{new_client_message_id, ChatClient, Conversation, ConversationKind, Message};
use ttuyrmsh_core::reactions::QUICK;
use ttuyrmsh_core::{browser, html, media};
use ttuyrmsh_core::profiles::Names;
use ttuyrmsh_core::reqwest::Client;
use ttuyrmsh_core::session::Session;
use ttuyrmsh_core::sync::{ChatSync, Event};
use ratatui::crossterm::event::{
    self as ct, DisableBracketedPaste, EnableBracketedPaste, Event as CtEvent, KeyCode, KeyEvent,
    KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::buffer::CellDiffOption;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph};
use ratatui::Frame;
use serde_json::json;
use tokio::sync::{mpsc, Mutex, Notify};
use unicode_width::UnicodeWidthChar;

use crate::bubbles;
use crate::util::{compact_time, copy_to_clipboard, desktop_notify, fit, kind_icon, open_url};

const POLL: Duration = Duration::from_secs(5);
const POLL_AFTER_ERROR: Duration = Duration::from_secs(30);
const HISTORY_PAGE: u32 = 60;
const LIST_WIDTH: u16 = 36;

struct Backend {
    http: Client,
    session: Mutex<Session>,
    /// Wakes the sync loop early (after sending; later: trouter pushes).
    wake: Notify,
}

impl Backend {
    async fn client(&self) -> Result<ChatClient> {
        let mut s = self.session.lock().await;
        s.ensure_fresh(&self.http).await?;
        Ok(ChatClient::new(self.http.clone(), &s))
    }
}

enum Msg {
    Input(CtEvent),
    Convs(Result<Vec<Conversation>>),
    History(String, Result<Vec<Message>>),
    Synced(Result<Vec<Event>>),
    Sent {
        conv: String,
        cmid: String,
        result: Result<()>,
    },
    Names(Names),
    Status(String),
}

type Tx = mpsc::UnboundedSender<Msg>;

#[derive(PartialEq, Clone, Copy)]
enum Focus {
    List,
    Filter,
    Input,
    /// a message is selected in the conversation (reply, forward, react)
    Messages,
}

struct App {
    backend: Arc<Backend>,
    tx: Tx,
    me: String,
    display_name: String,
    notify: bool,

    convs: Vec<Conversation>,
    unread: HashSet<String>,
    names: Names,
    names_pending: bool,
    filter: String,
    list_state: ListState,

    open: Option<String>,
    history: HashMap<String, Vec<Message>>,
    loading: HashSet<String>,
    /// lines scrolled up from the bottom of the conversation
    scroll: usize,
    view_height: usize,

    input: Vec<char>,
    cursor: usize,
    /// composer undo/redo: (text, cursor) snapshots
    undo: Vec<(Vec<char>, usize)>,
    redo: Vec<(Vec<char>, usize)>,
    last_edit: Edit,

    /// key (see `msg_key`) of the selected message in Focus::Messages
    selected_msg: Option<String>,
    reply_to: Option<Message>,
    /// (source conversation id, message) waiting for a target chat
    forwarding: Option<(String, Message)>,
    ticks: u64,
    /// bubbles without the half-block padding rows
    compact: bool,

    focus: Focus,
    status: String,
    quit: bool,

    // ---- mouse ----
    mouse: bool,
    /// screen areas of the last frame
    list_area: Rect,
    chat_area: Rect,
    input_area: Rect,
    /// clickable targets of the last frame, in screen coordinates
    hits: Vec<ScreenHit>,
    /// text selection in the conversation: (anchor, current) cells
    drag: Option<((u16, u16), (u16, u16))>,
    /// the selected text, collected while drawing the selection
    drag_text: String,
    /// scroll the selected message into view on the next draw
    follow_selection: bool,
}

/// Kind of the last composer edit: runs of the same kind undo together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    None,
    Typing,
    Deleting,
}

/// A `bubbles::Hit` placed on screen: row y, columns [x0, x1).
struct ScreenHit {
    y: u16,
    x0: u16,
    x1: u16,
    target: bubbles::Target,
}

/// Button presses and drags only (no motion when idle), SGR encoding.
const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1002l\x1b[?1000l";

fn set_mouse(on: bool) {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = out.write_all(if on { MOUSE_ON } else { MOUSE_OFF }.as_bytes());
    let _ = out.flush();
}

pub async fn run(http: Client, notify: bool, mouse: bool) -> Result<()> {
    let mut session = Session::load()?;
    session.ensure_fresh(&http).await?;
    let me = session.me.clone();
    let display_name = session.display_name.clone();
    let backend = Arc::new(Backend {
        http,
        session: Mutex::new(session),
        wake: Notify::new(),
    });
    let (tx, mut rx) = mpsc::unbounded_channel();

    // Terminal input lives on its own thread: crossterm's read() blocks.
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(ev) = ct::read() {
                if tx.send(Msg::Input(ev)).is_err() {
                    break;
                }
            }
        });
    }

    // Live updates.
    {
        let backend = backend.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut sync = ChatSync::starting_now();
            loop {
                let res = async { sync.tick(&backend.client().await?).await }.await;
                let delay = if res.is_ok() { POLL } else { POLL_AFTER_ERROR };
                if tx.send(Msg::Synced(res)).is_err() {
                    break;
                }
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = backend.wake.notified() => {}
                }
            }
        });
    }

    let mut app = App {
        backend,
        tx,
        me,
        display_name,
        notify,
        convs: Vec::new(),
        unread: HashSet::new(),
        names: Names::load(),
        names_pending: false,
        filter: String::new(),
        list_state: ListState::default(),
        open: None,
        history: HashMap::new(),
        loading: HashSet::new(),
        scroll: 0,
        view_height: 10,
        input: Vec::new(),
        cursor: 0,
        undo: Vec::new(),
        redo: Vec::new(),
        last_edit: Edit::None,
        selected_msg: None,
        reply_to: None,
        forwarding: None,
        ticks: 0,
        compact: false,
        focus: Focus::List,
        status: "loading chats…".into(),
        quit: false,
        mouse,
        list_area: Rect::default(),
        chat_area: Rect::default(),
        input_area: Rect::default(),
        hits: Vec::new(),
        drag: None,
        drag_text: String::new(),
        follow_selection: false,
    };
    app.load_convs();

    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    set_mouse(app.mouse);
    let result = loop {
        if let Err(e) = terminal.draw(|f| app.draw(f)) {
            break Err(e.into());
        }
        let Some(msg) = rx.recv().await else {
            break Ok(());
        };
        app.handle(msg);
        while let Ok(msg) = rx.try_recv() {
            app.handle(msg);
        }
        if app.quit {
            break Ok(());
        }
    };
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    set_mouse(false);
    ratatui::restore();
    result
}

impl App {
    // ---------- background work ----------

    fn load_convs(&self) {
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.conversations().await }.await;
            let _ = tx.send(Msg::Convs(res));
        });
    }

    fn load_history(&mut self, id: &str) {
        if !self.loading.insert(id.to_string()) {
            return;
        }
        let (b, tx, id) = (self.backend.clone(), self.tx.clone(), id.to_string());
        tokio::spawn(async move {
            let res = async { b.client().await?.messages(&id, HISTORY_PAGE).await }.await;
            let _ = tx.send(Msg::History(id, res));
        });
    }

    fn mark_read(&self, id: &str, message: &Message) {
        let (b, id, message) = (self.backend.clone(), id.to_string(), message.clone());
        tokio::spawn(async move {
            if let Ok(c) = b.client().await {
                let _ = c.mark_read(&id, &message).await;
            }
        });
    }

    fn resolve_names(&mut self) {
        let wanted: Vec<String> = self
            .convs
            .iter()
            .filter_map(|c| c.other_member(&self.me))
            .collect();
        self.resolve_mris(wanted);
    }

    fn resolve_mris(&mut self, wanted: Vec<String>) {
        if self.names_pending {
            return;
        }
        let wanted: Vec<String> = wanted
            .into_iter()
            .filter(|m| self.names.get(m).is_none() && *m != self.me)
            .collect();
        if wanted.is_empty() {
            return;
        }
        self.names_pending = true;
        let (b, tx, mut names) = (self.backend.clone(), self.tx.clone(), self.names.clone());
        tokio::spawn(async move {
            let s = b.session.lock().await.clone();
            let _ = names.resolve(&b.http, &s, wanted).await;
            let _ = tx.send(Msg::Names(names));
        });
    }

    fn send(&mut self) {
        let text: String = self.input.iter().collect();
        let text = text.trim().to_string();
        let Some(conv) = self.open.clone() else { return };
        if text.is_empty() {
            return;
        }
        let html = match self.reply_to.take() {
            Some(m) => {
                let name = self.sender_name(&m);
                html::reply_html(
                    &bubbles::key(&m),
                    m.sender_mri().unwrap_or_default(),
                    &name,
                    m.content.as_deref().unwrap_or(""),
                    &text,
                )
            }
            None => html::from_markdown(&text),
        };
        let cmid = new_client_message_id();
        let now = chrono::Utc::now();
        let echo = Message {
            id: Some(now.timestamp_millis().to_string()),
            messagetype: Some("RichText/Html".into()),
            content: Some(html.clone()),
            from: Some(self.me.clone()),
            imdisplayname: Some(self.display_name.clone()),
            originalarrivaltime: Some(now.to_rfc3339()),
            composetime: None,
            clientmessageid: Some(cmid.clone()),
            properties: json!({ "ttuyrmsh": "pending" }),
        };
        merge(self.history.entry(conv.clone()).or_default(), vec![echo]);
        self.input.clear();
        self.cursor = 0;
        self.scroll = 0;
        self.undo.clear();
        self.redo.clear();
        self.last_edit = Edit::None;

        let (b, tx, name) = (self.backend.clone(), self.tx.clone(), self.display_name.clone());
        tokio::spawn(async move {
            let result = async { b.client().await?.send_html(&conv, &html, &name, &cmid).await }.await;
            b.wake.notify_one();
            let _ = tx.send(Msg::Sent { conv, cmid, result });
        });
    }

    // ---------- state ----------

    fn visible(&self) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        (0..self.convs.len())
            .filter(|&i| f.is_empty() || self.title(&self.convs[i]).to_lowercase().contains(&f))
            .collect()
    }

    fn title(&self, c: &Conversation) -> String {
        c.title(&self.me, &self.names)
    }

    fn selected_id(&self) -> Option<String> {
        let vis = self.visible();
        self.list_state
            .selected()
            .and_then(|i| vis.get(i))
            .map(|&i| self.convs[i].id.clone())
    }

    fn select_id(&mut self, id: Option<&str>) {
        let vis = self.visible();
        let pos = id.and_then(|id| vis.iter().position(|&i| self.convs[i].id == id));
        let fallback = self.list_state.selected().unwrap_or(0).min(vis.len().saturating_sub(1));
        self.list_state
            .select(if vis.is_empty() { None } else { Some(pos.unwrap_or(fallback)) });
    }

    fn conv(&self, id: &str) -> Option<&Conversation> {
        self.convs.iter().find(|c| c.id == id)
    }

    fn sort_convs(&mut self) {
        let keep = self.selected_id();
        self.convs.sort_by_key(|c| std::cmp::Reverse(c.last_message_ms()));
        self.select_id(keep.as_deref());
    }

    fn open_selected(&mut self) {
        let Some(id) = self.selected_id() else { return };
        self.open = Some(id.clone());
        self.scroll = 0;
        self.focus = Focus::Input;
        if self.unread.remove(&id) {
            if let Some(m) = self.conv(&id).and_then(|c| c.last_message.clone()) {
                self.mark_read(&id, &m);
            }
        }
        if !self.history.contains_key(&id) {
            self.load_history(&id);
        }
    }

    /// Meetings: fetch the official join link, then open it. Other chats:
    /// open them in Teams web. Both in the ttuyrmsh browser profile.
    fn open_in_browser(&mut self) {
        let Some(id) = self.open.clone().or_else(|| self.selected_id()) else { return };
        let Some(c) = self.conv(&id).cloned() else { return };
        self.status = "opening…".into();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let join = if c.kind() == ConversationKind::Meeting {
                match b.client().await {
                    Ok(client) => client.meeting_join_url(&c.id).await.ok().flatten(),
                    Err(_) => None,
                }
            } else {
                None
            };
            let what = if join.is_some() { "the meeting" } else { "this chat in Teams web" };
            let url = join.unwrap_or_else(|| c.web_url());
            let status = match browser::open_app(&url) {
                Ok(true) => format!("opened {what} in the ttuyrmsh browser window"),
                Ok(false) | Err(_) => {
                    open_url(&url);
                    format!("opened {what} in your default browser")
                }
            };
            let _ = tx.send(Msg::Status(status));
        });
    }

    /// Downloads an image from a message to the private temp folder and
    /// opens it with the desktop's image viewer.
    fn open_image(&mut self, url: String) {
        self.status = "downloading image…".into();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let result = async {
                let session = {
                    let mut s = b.session.lock().await;
                    s.ensure_fresh(&b.http).await?;
                    s.clone()
                };
                media::fetch_image(&b.http, &session, &url).await
            }
            .await;
            let status = match result {
                Ok(path) => {
                    open_url(&path.to_string_lossy());
                    format!("opened {}", path.display())
                }
                Err(e) => format!("image: {e:#}"),
            };
            let _ = tx.send(Msg::Status(status));
        });
    }

    /// Opens a link from a message. Teams links go to the ttuyrmsh browser
    /// window, which is signed in (a default browser may loop on Teams'
    /// sign-in); anything else to the default browser.
    fn open_link(&mut self, url: String) {
        let lower = url.to_ascii_lowercase();
        let teams = ["https://teams.microsoft.com/", "https://teams.cloud.microsoft/", "https://teams.live.com/"]
            .iter()
            .any(|p| lower.starts_with(p));
        let opened_in_app = teams && matches!(browser::open_app(&url), Ok(true));
        if !opened_in_app {
            open_url(&url);
        }
        self.status = format!("opening {}", fit(&url, 80).trim_end());
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Input(ev) => self.on_input(ev),
            Msg::Convs(Ok(list)) => {
                let keep = self.selected_id();
                self.convs = list.into_iter().filter(Conversation::is_chat).collect();
                self.unread = self
                    .convs
                    .iter()
                    .filter(|c| c.is_unread(&self.me) && Some(&c.id) != self.open.as_ref())
                    .map(|c| c.id.clone())
                    .collect();
                self.sort_convs();
                self.select_id(keep.as_deref());
                self.status.clear();
                self.resolve_names();
            }
            Msg::Convs(Err(e)) => self.status = format!("could not load chats: {e:#}"),
            Msg::History(id, res) => {
                self.loading.remove(&id);
                match res {
                    Ok(msgs) => {
                        let forwarded: Vec<String> =
                            msgs.iter().filter_map(Message::forwarded_from).collect();
                        merge(self.history.entry(id).or_default(), msgs);
                        self.resolve_mris(forwarded);
                    }
                    Err(e) => self.status = format!("could not load messages: {e:#}"),
                }
            }
            Msg::Synced(Ok(events)) => {
                self.on_events(events);
                // reactions and edits don't show up as new messages: refresh
                // the open conversation every few ticks to pick them up
                self.ticks += 1;
                if self.ticks % 3 == 0 {
                    if let Some(id) = self.open.clone() {
                        self.load_history(&id);
                    }
                }
            }
            Msg::Synced(Err(e)) => self.status = format!("sync failed, retrying: {e:#}"),
            Msg::Sent { conv, cmid, result } => {
                if let Err(e) = result {
                    self.status = format!("not sent: {e:#}");
                    if let Some(m) = self
                        .history
                        .get_mut(&conv)
                        .and_then(|h| h.iter_mut().find(|m| m.clientmessageid.as_deref() == Some(&cmid)))
                    {
                        m.properties = json!({ "ttuyrmsh": "failed" });
                    }
                }
            }
            Msg::Status(text) => self.status = text,
            Msg::Names(n) => {
                self.names = n;
                self.names_pending = false;
            }
        }
    }

    fn on_events(&mut self, events: Vec<Event>) {
        if self.status.starts_with("sync failed") {
            self.status.clear();
        }
        let mut new_people = false;
        for Event::NewMessage { conversation, message } in events {
            let id = conversation.id.clone();
            let mine = message.sender_mri() == Some(self.me.as_str());
            match self.convs.iter_mut().find(|c| c.id == id) {
                Some(c) => *c = (*conversation).clone(),
                None => {
                    new_people |= conversation.other_member(&self.me).is_some();
                    self.convs.push((*conversation).clone());
                }
            }
            if let Some(h) = self.history.get_mut(&id) {
                merge(h, vec![message.clone()]);
            }
            if mine {
                continue;
            }
            if self.open.as_deref() == Some(id.as_str()) {
                self.mark_read(&id, &message);
            } else {
                self.unread.insert(id.clone());
                if self.notify {
                    let title = self.title(&conversation);
                    let who = message.imdisplayname.clone().unwrap_or_default();
                    desktop_notify(&title, &who, &html::preview(message.content.as_deref().unwrap_or("")));
                }
            }
        }
        self.sort_convs();
        if new_people {
            self.resolve_names();
        }
    }

    // ---------- keys ----------

    fn on_input(&mut self, ev: CtEvent) {
        match ev {
            CtEvent::Key(k) if k.kind == KeyEventKind::Press => self.on_key(k),
            CtEvent::Mouse(m) => self.on_mouse(m),
            CtEvent::Paste(text) if self.focus == Focus::Input => {
                self.checkpoint(Edit::None);
                let text: Vec<char> = text.replace("\r\n", "\n").chars().collect();
                let n = text.len();
                self.input.splice(self.cursor..self.cursor, text);
                self.cursor += n;
            }
            _ => {}
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        self.status.clear();
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        match k.code {
            KeyCode::F(2) => {
                self.mouse = !self.mouse;
                set_mouse(self.mouse);
                self.status = if self.mouse {
                    "mouse on: click, wheel, drag in the chat to copy (F2 toggles)".into()
                } else {
                    "mouse off: the terminal selects text again (F2 toggles)".into()
                };
                return;
            }
            KeyCode::PageUp => {
                self.scroll += (self.view_height / 2).max(1);
                return;
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_sub((self.view_height / 2).max(1));
                return;
            }
            _ => {}
        }
        match self.focus {
            Focus::List => self.key_list(k),
            Focus::Filter => self.key_filter(k),
            Focus::Input => self.key_input(k),
            Focus::Messages => self.key_messages(k),
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let len = self.visible().len();
        if len == 0 {
            return;
        }
        let cur = self.list_state.selected().unwrap_or(0) as isize;
        self.list_state
            .select(Some((cur + delta).clamp(0, len as isize - 1) as usize));
    }

    fn key_list(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Home | KeyCode::Char('g') => self.list_state.select(Some(0)),
            KeyCode::End | KeyCode::Char('G') => self.move_selection(isize::MAX / 2),
            KeyCode::Enter if self.forwarding.is_some() => self.forward_to_selected(),
            KeyCode::Esc if self.forwarding.is_some() => self.cancel_forward(),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.open_selected(),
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
            KeyCode::Char('z') => self.compact = !self.compact,
            KeyCode::Char('r') => {
                self.status = "reloading…".into();
                self.load_convs();
            }
            _ => {}
        }
    }

    fn key_filter(&mut self, k: KeyEvent) {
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

    fn insert(&mut self, c: char) {
        // a new undo step per word
        self.checkpoint(if c.is_whitespace() { Edit::None } else { Edit::Typing });
        self.input.insert(self.cursor, c);
        self.cursor += 1;
    }

    /// Start of the word left of the cursor: skip separators, then the
    /// word (letters, digits, `_`).
    fn word_left(&self) -> usize {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut i = self.cursor;
        while i > 0 && !word(self.input[i - 1]) {
            i -= 1;
        }
        while i > 0 && word(self.input[i - 1]) {
            i -= 1;
        }
        i
    }

    /// End of the word right of the cursor.
    fn word_right(&self) -> usize {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let n = self.input.len();
        let mut i = self.cursor;
        while i < n && !word(self.input[i]) {
            i += 1;
        }
        while i < n && word(self.input[i]) {
            i += 1;
        }
        i
    }

    fn line_start(&self) -> usize {
        self.input[..self.cursor]
            .iter()
            .rposition(|&c| c == '\n')
            .map_or(0, |i| i + 1)
    }

    fn move_cursor(&mut self, to: usize) {
        self.cursor = to.min(self.input.len());
        self.last_edit = Edit::None;
    }

    /// Deletes between the cursor and `to` (either side), as one undo step.
    fn delete_to(&mut self, to: usize) {
        let (a, b) = (to.min(self.cursor), to.max(self.cursor));
        if a == b {
            return;
        }
        self.checkpoint(Edit::None);
        self.input.drain(a..b);
        self.cursor = a;
    }

    /// Ctrl+B / Ctrl+E: wraps the word left of the cursor in `mark`
    /// (`**bold**`, `` `code` ``), or opens an empty pair when there is none.
    fn wrap_word(&mut self, mark: &str) {
        self.checkpoint(Edit::None);
        let mark: Vec<char> = mark.chars().collect();
        let mut start = self.cursor;
        while start > 0 && !self.input[start - 1].is_whitespace() {
            start -= 1;
        }
        self.input.splice(self.cursor..self.cursor, mark.iter().copied());
        self.input.splice(start..start, mark.iter().copied());
        self.cursor += mark.len();
        if start == self.cursor - mark.len() {
            // nothing to wrap: cursor between the marks
        } else {
            self.cursor += mark.len();
        }
    }

    /// Saves the composer state before an edit, unless it continues a run
    /// of the same kind (typing a word, holding backspace).
    fn checkpoint(&mut self, kind: Edit) {
        if kind == Edit::None || kind != self.last_edit {
            self.undo.push((self.input.clone(), self.cursor));
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit = kind;
    }

    fn undo_redo(&mut self, undo: bool) {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some((text, cursor)) = from.pop() {
            to.push((std::mem::replace(&mut self.input, text), self.cursor));
            self.cursor = cursor.min(self.input.len());
        }
        self.last_edit = Edit::None;
    }

    fn key_input(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Esc if self.reply_to.is_some() => self.reply_to = None,
            KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab => self.focus = Focus::List,
            KeyCode::Up if self.input.is_empty() => self.select_last_message(),
            KeyCode::Enter if alt || shift => self.insert('\n'),
            KeyCode::Enter => self.send(),
            KeyCode::Char('o') if ctrl => self.open_in_browser(),
            KeyCode::Char('z') if ctrl => self.undo_redo(true),
            KeyCode::Char('y') if ctrl => self.undo_redo(false),
            KeyCode::Char('b') if ctrl => self.wrap_word("**"),
            KeyCode::Char('e') if ctrl => self.wrap_word("`"),
            KeyCode::Char('u') if ctrl => {
                self.checkpoint(Edit::None);
                self.input.drain(..self.cursor);
                self.cursor = 0;
            }
            KeyCode::Char('w') if ctrl => {
                self.checkpoint(Edit::None);
                let mut start = self.cursor;
                while start > 0 && self.input[start - 1] == ' ' {
                    start -= 1;
                }
                while start > 0 && self.input[start - 1] != ' ' {
                    start -= 1;
                }
                self.input.drain(start..self.cursor);
                self.cursor = start;
            }
            // word-wise editing: Ctrl or Alt with Backspace/Delete/arrows,
            // plus the readline Alt+B / Alt+F / Alt+D. Ctrl+Backspace arrives
            // as Ctrl+H in many terminals.
            KeyCode::Backspace if ctrl || alt => self.delete_to(self.word_left()),
            KeyCode::Char('h') if ctrl => self.delete_to(self.word_left()),
            KeyCode::Delete if ctrl || alt => self.delete_to(self.word_right()),
            KeyCode::Char('d') if alt => self.delete_to(self.word_right()),
            KeyCode::Left if ctrl || alt => self.move_cursor(self.word_left()),
            KeyCode::Char('b') if alt => self.move_cursor(self.word_left()),
            KeyCode::Right if ctrl || alt => self.move_cursor(self.word_right()),
            KeyCode::Char('f') if alt => self.move_cursor(self.word_right()),
            KeyCode::Char('a') if ctrl => self.move_cursor(self.line_start()),
            KeyCode::Char(c) if !ctrl => self.insert(c),
            KeyCode::Backspace if self.cursor > 0 => {
                self.checkpoint(Edit::Deleting);
                self.cursor -= 1;
                self.input.remove(self.cursor);
            }
            KeyCode::Delete if self.cursor < self.input.len() => {
                self.checkpoint(Edit::Deleting);
                self.input.remove(self.cursor);
            }
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                self.last_edit = Edit::None;
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.input.len());
                self.last_edit = Edit::None;
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.len(),

            _ => {}
        }
    }

    // ---------- message selection: reply, forward, react ----------

    fn sender_name(&self, m: &Message) -> String {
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
    fn message_keys(&self) -> Vec<String> {
        self.open
            .as_ref()
            .and_then(|id| self.history.get(id))
            .map(|h| h.iter().filter(|m| m.is_chat()).map(bubbles::key).collect())
            .unwrap_or_default()
    }

    fn selected_message(&self) -> Option<Message> {
        let key = self.selected_msg.as_ref()?;
        self.history
            .get(self.open.as_ref()?)?
            .iter()
            .find(|m| &bubbles::key(m) == key)
            .cloned()
    }

    fn select_last_message(&mut self) {
        if let Some(last) = self.message_keys().pop() {
            self.selected_msg = Some(last);
            self.focus = Focus::Messages;
            self.follow_selection = true;
        }
    }

    fn move_message_selection(&mut self, delta: isize) {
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

    fn key_messages(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.move_message_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_message_selection(1),
            KeyCode::Home | KeyCode::Char('g') => self.move_message_selection(isize::MIN / 2),
            KeyCode::Esc | KeyCode::Char('i') | KeyCode::End | KeyCode::Char('G') => {
                self.selected_msg = None;
                self.focus = Focus::Input;
                self.scroll = 0;
            }
            KeyCode::Tab => {
                self.selected_msg = None;
                self.focus = Focus::List;
            }
            KeyCode::Enter | KeyCode::Char('r') => self.reply_selected(),
            KeyCode::Char('f') => self.start_forward(),
            KeyCode::Char('y') => self.copy_selected(),
            KeyCode::Char('z') => self.compact = !self.compact,
            KeyCode::Char('o') => self.open_in_browser(),
            KeyCode::Char(c @ '1'..='6') => {
                let (key, _) = QUICK[c as usize - '1' as usize];
                self.toggle_reaction(key);
            }
            _ => {}
        }
    }

    fn reply_selected(&mut self) {
        if let Some(m) = self.selected_message() {
            self.reply_to = Some(m);
            self.selected_msg = None;
            self.focus = Focus::Input;
            self.scroll = 0;
        }
    }

    // ---------- mouse ----------

    fn on_mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        let inside = |r: Rect| r.contains(ratatui::layout::Position { x, y });
        match m.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = m.kind == MouseEventKind::ScrollUp;
                if inside(self.list_area) {
                    self.move_selection(if up { -3 } else { 3 });
                } else if inside(self.chat_area) {
                    self.scroll = if up { self.scroll + 3 } else { self.scroll.saturating_sub(3) };
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.status.clear();
                self.drag = None;
                if inside(self.list_area) {
                    self.click_list(y);
                } else if inside(self.input_area) && self.open.is_some() {
                    self.selected_msg = None;
                    self.focus = Focus::Input;
                } else if inside(self.chat_area) {
                    self.drag = Some(((x, y), (x, y)));
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some((anchor, _)) = self.drag {
                    let a = self.chat_area;
                    let x = x.clamp(a.left(), a.right().saturating_sub(1));
                    // dragging past the top/bottom edge scrolls
                    if y < a.top() {
                        self.scroll += 1;
                    } else if y >= a.bottom() {
                        self.scroll = self.scroll.saturating_sub(1);
                    }
                    let y = y.clamp(a.top(), a.bottom().saturating_sub(1));
                    self.drag = Some((anchor, (x, y)));
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let Some((anchor, end)) = self.drag else { return };
                if anchor == end {
                    self.drag = None;
                    self.click_chat(x, y);
                } else {
                    let text = std::mem::take(&mut self.drag_text);
                    self.status = match copy_to_clipboard(&text) {
                        Ok(_) => format!("copied {} characters", text.chars().count()),
                        Err(e) => format!("copy failed: {e:#}"),
                    };
                    // keep the highlight until the next click, like terminals do
                }
            }
            _ => {}
        }
    }

    fn click_list(&mut self, y: u16) {
        let Some(row) = y.checked_sub(self.list_area.y + 1) else { return };
        let index = self.list_state.offset() + row as usize;
        if index >= self.visible().len() || row + 2 > self.list_area.height {
            return;
        }
        self.list_state.select(Some(index));
        if self.forwarding.is_some() {
            // a misclick must not send: pick, then Enter
            self.focus = Focus::List;
            self.status = "Enter forwards here · Esc cancels".into();
        } else {
            self.open_selected();
        }
    }

    fn click_chat(&mut self, x: u16, y: u16) {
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
            T::Message(k) | T::Reply(k) | T::Forward(k) | T::Copy(k) => k.clone(),
            T::React { msg, .. } => msg.clone(),
            T::Link(url) => return self.open_link(url.clone()),
            T::Image(url) => return self.open_image(url.clone()),
        };
        self.selected_msg = Some(msg);
        self.focus = Focus::Messages;
        match target {
            T::Message(_) => {}
            T::Reply(_) => self.reply_selected(),
            T::Forward(_) => self.start_forward(),
            T::Copy(_) => self.copy_selected(),
            T::React { key, .. } => self.toggle_reaction(&key),
            T::Link(_) | T::Image(_) => {}
        }
    }

    fn toggle_reaction(&mut self, key: &str) {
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
            .any(|r| r.key == key && r.users.iter().any(|u| *u == me));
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
                let res = c.messages(&conv, HISTORY_PAGE).await;
                let _ = tx.send(Msg::History(conv, res));
            }
        });
    }

    /// Copies the selected message's text (without the reply quote).
    fn copy_selected(&mut self) {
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

    fn start_forward(&mut self) {
        let (Some(conv), Some(m)) = (self.open.clone(), self.selected_message()) else {
            return;
        };
        self.forwarding = Some((conv, m));
        self.selected_msg = None;
        self.focus = Focus::List;
        self.status = "forward: pick the target chat and press Enter (/ filters, Esc cancels)".into();
    }

    fn cancel_forward(&mut self) {
        self.forwarding = None;
        self.status = "forward cancelled".into();
        self.focus = Focus::Input;
    }

    fn forward_to_selected(&mut self) {
        let Some(target) = self.selected_id() else { return };
        let Some((_source, message)) = self.forwarding.take() else { return };
        let target_title = self.conv(&target).map(|c| self.title(c)).unwrap_or_default();
        self.filter.clear();
        self.focus = Focus::Input;
        self.select_id(self.open.clone().as_deref());
        let (b, tx, name) = (self.backend.clone(), self.tx.clone(), self.display_name.clone());
        tokio::spawn(async move {
            let cmid = new_client_message_id();
            let res = async {
                b.client()
                    .await?
                    .forward(&target, &message, &name, &cmid)
                    .await
            }
            .await;
            b.wake.notify_one();
            let _ = tx.send(Msg::Status(match res {
                Ok(()) => format!("forwarded to {target_title}"),
                Err(e) => format!("forward failed: {e:#}"),
            }));
        });
    }

    // ---------- drawing ----------

    fn draw(&mut self, f: &mut Frame) {
        let [main, status] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        let [left, right] =
            Layout::horizontal([Constraint::Length(LIST_WIDTH), Constraint::Min(20)]).areas(main);
        self.list_area = left;
        self.chat_area = Rect::default();
        self.input_area = Rect::default();
        self.hits.clear();
        self.draw_list(f, left);
        self.draw_chat(f, right);
        self.draw_status(f, status);
        self.draw_text_selection(f.buffer_mut());
        paint_emoji_trailing_cells(f.buffer_mut());
    }

    /// Highlights the dragged range (in reading order, like a terminal,
    /// but only inside the conversation) and collects its text.
    fn draw_text_selection(&mut self, buf: &mut ratatui::buffer::Buffer) {
        let Some((a, b)) = self.drag else { return };
        let area = self.chat_area;
        if area.is_empty() {
            return;
        }
        let ((x0, y0), (x1, y1)) = if (a.1, a.0) <= (b.1, b.0) { (a, b) } else { (b, a) };
        let mut lines: Vec<String> = Vec::new();
        for y in y0..=y1.min(area.bottom() - 1) {
            let from = if y == y0 { x0 } else { area.left() };
            let to = if y == y1 { x1 } else { area.right() - 1 };
            // (x, width, text) of the cells in range; bubble edges and quote
            // bars are decoration, not text
            let mut cells: Vec<(u16, u16, String)> = Vec::new();
            let mut x = from;
            while x <= to {
                let sym = buf[(x, y)].symbol().to_string();
                let w = unicode_width::UnicodeWidthStr::width(sym.as_str()).max(1) as u16;
                let text = match sym.as_str() {
                    "▄" | "▀" => " ".to_string(),
                    "▎" => String::new(),
                    _ => sym,
                };
                cells.push((x, w, text));
                x += w;
            }
            // highlight only the text's extent, so the selection hugs it
            let texty = |c: &(u16, u16, String)| !c.2.trim().is_empty();
            if let (Some(first), Some(last)) =
                (cells.iter().position(texty), cells.iter().rposition(texty))
            {
                for (x, w, _) in &cells[first..=last] {
                    for k in 0..*w {
                        buf[(x + k, y)]
                            .set_bg(Color::Rgb(38, 79, 120))
                            .set_fg(Color::White);
                    }
                }
            }
            let text: String = cells.iter().map(|c| c.2.as_str()).collect();
            lines.push(text.trim_end().to_string());
        }
        // common indentation of the bubble goes; blank runs collapse
        let indent = lines
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start().len())
            .min()
            .unwrap_or(0);
        let mut out: Vec<&str> = Vec::new();
        for l in &lines {
            let l = l.get(indent..).unwrap_or("").trim_start_matches(' ');
            if l.is_empty() && out.last().is_none_or(|p| p.is_empty()) {
                continue;
            }
            out.push(l);
        }
        while out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        self.drag_text = out.join("\n");
    }

    fn border(&self, focused: bool) -> Style {
        if focused {
            Style::new().fg(Color::Cyan)
        } else {
            Style::new().fg(Color::DarkGray)
        }
    }

    fn draw_list(&mut self, f: &mut Frame, area: Rect) {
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
        let items: Vec<ListItem> = self
            .visible()
            .into_iter()
            .map(|i| {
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
                    Span::styled(if unread { "● " } else { "  " }, Style::new().fg(Color::Cyan)),
                    Span::styled(format!("{} ", kind_icon(c.kind())), Style::new().fg(Color::DarkGray)),
                    Span::styled(fit(&self.title(c), name_w), style),
                    Span::styled(format!(" {time:>5}"), Style::new().fg(Color::DarkGray)),
                ]))
            })
            .collect();
        let list = List::new(items)
            .block(
                Block::bordered()
                    .title(title)
                    .border_style(self.border(matches!(self.focus, Focus::List | Focus::Filter))),
            )
            .highlight_style(Style::new().bg(Color::Rgb(40, 44, 52)).add_modifier(Modifier::BOLD));
        f.render_stateful_widget(list, area, &mut self.list_state);
    }

    fn draw_chat(&mut self, f: &mut Frame, area: Rect) {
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

        let input_width = area.width.saturating_sub(2) as usize;
        let (input_lines, cursor_pos) = layout_input(&self.input, self.cursor, input_width.max(1));
        let input_h = input_lines.len().clamp(1, 6) as u16 + 2;
        let [msgs_area, input_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(input_h)]).areas(area);

        // conversation
        let conv = self.conv(&id).cloned();
        let title = conv.as_ref().map(|c| self.title(c)).unwrap_or_default();
        let mut block = Block::bordered()
            .title(format!(" {title} "))
            .border_style(self.border(false));
        if conv.as_ref().map(|c| c.kind()) == Some(ConversationKind::Meeting) {
            block = block.title_top(Line::from(" o: join meeting ").right_aligned());
        }
        let inner = block.inner(msgs_area);
        f.render_widget(block, msgs_area);

        let width = inner.width as usize;
        let height = inner.height as usize;
        self.view_height = height;
        let selected = match self.focus {
            Focus::Messages => self.selected_msg.as_deref(),
            _ => None,
        };
        let opts = bubbles::Opts {
            me: &self.me,
            names: &self.names,
            width,
            selected,
            group: conv.as_ref().is_some_and(|c| c.kind() != ConversationKind::OneOnOne),
            compact: self.compact,
        };
        let rendered = match self.history.get(&id) {
            Some(h) => bubbles::render(h, &opts),
            None => bubbles::Rendered {
                lines: if self.loading.contains(&id) {
                    vec![Line::styled("loading…", Style::new().fg(Color::DarkGray))]
                } else {
                    Vec::new()
                },
                selected: None,
                hits: Vec::new(),
            },
        };
        let lines = rendered.lines;
        // keep the selected message on screen after keyboard moves; the
        // wheel may scroll it away
        if let (Some((a, b)), true) = (rendered.selected, std::mem::take(&mut self.follow_selection)) {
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
        let end = lines.len() - self.scroll;
        let start = end.saturating_sub(height);
        // bottom-align short conversations
        let pad = height.saturating_sub(end - start);
        let mut shown: Vec<Line> = std::iter::repeat_n(Line::from(""), pad).collect();
        shown.extend(lines[start..end].iter().cloned());
        f.render_widget(Paragraph::new(shown), inner);
        self.chat_area = inner;
        for h in rendered.hits {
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

        // input
        let focused = self.focus == Focus::Input;
        let visible_rows = (input_h - 2) as usize;
        let offset = cursor_pos.0.saturating_sub(visible_rows - 1);
        let text: Vec<Line> = input_lines
            .iter()
            .skip(offset)
            .take(visible_rows)
            .map(|l| Line::from(l.clone()))
            .collect();
        let input_title = match &self.reply_to {
            Some(m) => {
                let name = self.sender_name(m);
                let quoted = html::preview(m.content.as_deref().unwrap_or(""));
                let room = input_width.saturating_sub(name.chars().count() + 30).max(10);
                format!(" ↩ replying to {name}: {} · Esc cancels ", fit(&quoted, room).trim_end())
            }
            None if self.scroll > 0 => format!(" message · ↑{} ", self.scroll),
            None => " message ".into(),
        };
        f.render_widget(
            Paragraph::new(text).block(
                Block::bordered()
                    .title(input_title)
                    .border_style(self.border(focused)),
            ),
            input_area,
        );
        self.input_area = input_area;
        if focused {
            f.set_cursor_position((
                input_area.x + 1 + cursor_pos.1 as u16,
                input_area.y + 1 + (cursor_pos.0 - offset) as u16,
            ));
        }
    }

    fn draw_status(&self, f: &mut Frame, area: Rect) {
        let (text, style) = if !self.status.is_empty() {
            (self.status.clone(), Style::new().fg(Color::Yellow))
        } else {
            let hints = match self.focus {
                _ if self.forwarding.is_some() && self.focus != Focus::Input => {
                    "FORWARD · ↑↓ pick the chat · / filter · Enter send there · Esc cancel"
                }
                Focus::List => "↑↓/jk move · Enter open · / filter · o meeting/web · r reload · z compact · q quit",
                Focus::Filter => "type to filter · Enter open · Esc clear",
                Focus::Input if self.reply_to.is_some() => "Enter send reply · Alt+Enter newline · Esc cancel reply",
                Focus::Input => "Enter send · Alt+Enter newline · **b** *i* ~~s~~ `code` ```block``` > - 1. · Ctrl+Z/Y undo · ↑ messages · Esc chats · F2 mouse",
                Focus::Messages => "↑↓ select message · Enter reply · actions under the message (keys or click) · z compact · Esc back to typing",
            };
            (hints.to_string(), Style::new().fg(Color::DarkGray))
        };
        f.render_widget(Paragraph::new(format!(" {text}")).style(style), area);
    }
}

/// Whether the terminal draws emoji written with U+FE0F (❤️, ☺️…) in one
/// column. VTE does (GNOME Terminal, Guake, Tilix); kitty, WezTerm, foot
/// and others use two, like ratatui assumes. Override: TTUYRMSH_NARROW_VS16=0/1.
fn narrow_vs16() -> bool {
    static NARROW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NARROW.get_or_init(|| match std::env::var("TTUYRMSH_NARROW_VS16").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => std::env::var_os("VTE_VERSION").is_some(),
    })
}

/// On narrow-VS16 terminals the emoji glyph overflows into the next column,
/// which ratatui reserved but never paints (it only resends it when its
/// character changes), leaving a hole in bubbles and chips. Tell ratatui the
/// emoji is 1 column wide and give the next column the emoji's colors: it is
/// then sent as an ordinary cell, with the background.
fn paint_emoji_trailing_cells(buf: &mut ratatui::buffer::Buffer) {
    if !narrow_vs16() {
        return;
    }
    let area = buf.area;
    for y in area.top()..area.bottom() {
        let mut x = area.left();
        while x < area.right() {
            let cell = &buf[(x, y)];
            let width = unicode_width::UnicodeWidthStr::width(cell.symbol()).max(1) as u16;
            if width > 1 && cell.symbol().contains('\u{fe0f}') {
                let (fg, bg) = (cell.fg, cell.bg);
                buf[(x, y)].set_diff_option(CellDiffOption::ForcedWidth(std::num::NonZeroU16::MIN));
                for k in 1..width {
                    if x + k < area.right() {
                        buf[(x + k, y)].set_symbol(" ").set_fg(fg).set_bg(bg);
                    }
                }
            }
            x += width;
        }
    }
}

/// Adds `new` into `existing`, replacing local echoes (same clientmessageid)
/// and duplicates (same id), and keeps the result ordered.
fn merge(existing: &mut Vec<Message>, new: Vec<Message>) {
    for m in new {
        let pos = existing.iter().position(|e| {
            (e.id.is_some() && e.id == m.id)
                || (e.clientmessageid.is_some() && e.clientmessageid == m.clientmessageid)
        });
        match pos {
            Some(i) => existing[i] = m,
            None => existing.push(m),
        }
    }
    existing.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
}

/// Lays out the input box: wrapped lines plus the (row, col) of the cursor.
fn layout_input(input: &[char], cursor: usize, width: usize) -> (Vec<String>, (usize, usize)) {
    let mut lines = vec![String::new()];
    let (mut row, mut col) = (0usize, 0usize);
    let mut cursor_pos = (0, 0);
    for (i, &c) in input.iter().enumerate() {
        if i == cursor {
            cursor_pos = (row, col);
        }
        if c == '\n' {
            lines.push(String::new());
            row += 1;
            col = 0;
            continue;
        }
        let w = c.width().unwrap_or(0);
        if col + w > width {
            lines.push(String::new());
            row += 1;
            col = 0;
        }
        lines[row].push(c);
        col += w;
    }
    if cursor >= input.len() {
        if col >= width {
            lines.push(String::new());
            row += 1;
            col = 0;
        }
        cursor_pos = (row, col);
    }
    (lines, cursor_pos)
}
