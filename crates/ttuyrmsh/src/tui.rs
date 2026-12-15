//! Terminal UI: chat list on the left, conversation and input on the right.
//!
//! One task owns the `App` state and redraws after each message on `rx`.
//! Everything slow (HTTP) runs in spawned tasks that report back on `tx`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use ttuyrmsh_core::chatsvc::{
    new_client_message_id, ChatClient, Conversation, ConversationKind, Message, Page, ReminderRef, SavedRef, ThreadInfo,
};
use ttuyrmsh_core::profiles::{fetch_short_profiles, ShortProfile};
use ttuyrmsh_core::teams::{self, Folder, FolderKind, FolderSort, Presence};
use ttuyrmsh_core::reactions::QUICK;
use ttuyrmsh_core::cache::Cache;
use ttuyrmsh_core::{browser, html, media};
use crate::composer::{self, Composer};
use crate::{diff, picker};

mod chatfilter;
mod chatmenu;
mod profilecard;
mod shared;
mod msgbox;
mod reminders;
mod calls;
mod agenda;
mod talkback;
mod own;
use msgbox::{Popup, Tool};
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
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph};
use ratatui::Frame;
use serde_json::json;
use tokio::sync::{mpsc, Mutex, Notify};

use crate::bubbles;
use crate::util::{compact_time, copy_to_clipboard, desktop_notify, fit, kind_icon, message_time, open_url};

const POLL: Duration = Duration::from_secs(5);
/// with push connected, polling is only a safety net
const POLL_PUSHED: Duration = Duration::from_secs(30);
/// someone typing shows this long after their last signal
const TYPING_FOR: Duration = Duration::from_secs(8);
/// while you type, "typing…" goes out again this often
const TYPING_EVERY: Duration = Duration::from_secs(4);
/// backfill: between pages, after an error, and once everything is in
const BACKFILL_PAUSE: Duration = Duration::from_secs(3);
const BACKFILL_BACKOFF: Duration = Duration::from_secs(30);
const BACKFILL_RECHECK: Duration = Duration::from_secs(10 * 60);
/// the backfill waits until there was no input for this long (ms)
const BACKFILL_IDLE_MS: u64 = 5000;
/// cache key of the TUI's sync cursor
const SYNC_CURSOR: &str = "tui_sync_cursor";
/// how far back a start catches up on what arrived while closed
const CATCH_UP_MS: u64 = 3 * 24 * 3600 * 1000;
const POLL_AFTER_ERROR: Duration = Duration::from_secs(30);
const HISTORY_PAGE: u32 = 60;
const LIST_WIDTH: u16 = 36;
/// The pseudo-conversation of saved messages.
const SAVED_ID: &str = "48:saved";
/// the reminders panel, in place of a chat
const REMINDERS_ID: &str = "48:reminders";

/// Columns of the header's buttons.
struct HeaderButtons {
    people: Option<(usize, usize)>,
    join: Option<(usize, usize)>,
}

/// Saved or Reminders: panels, not chats (nothing to send, no header).
fn is_panel(id: &str) -> bool {
    id == SAVED_ID || id == REMINDERS_ID || id == calls::CALLS_ID
}

struct Backend {
    http: Client,
    session: Mutex<Session>,
    /// Wakes the sync loop early (after sending, on a push).
    wake: Notify,
    /// the push channel is connected
    pushed: std::sync::atomic::AtomicBool,
    /// the disk cache; `None` when it could not be opened (we run without)
    cache: Option<Arc<Cache>>,
    /// last key or mouse event (ms): the backfill waits while you type
    last_input_ms: std::sync::atomic::AtomicU64,
}

impl Backend {
    async fn client(&self) -> Result<ChatClient> {
        let mut s = self.session.lock().await;
        s.ensure_fresh(&self.http).await?;
        let client = ChatClient::new(self.http.clone(), &s);
        Ok(match &self.cache {
            Some(c) => client.with_cache(c.clone()),
            None => client,
        })
    }
}

enum Msg {
    Input(CtEvent),
    Convs(Result<Vec<Conversation>>),
    /// a page of history; `true` for an older page (scrolling up)
    History(String, Result<Page>, bool),
    /// the latest page did not reach what the cache had: drop what is shown
    /// below this id (it sits past a hole)
    HistoryGap(String, u64),
    /// where the history backfill stands (`None`: last step failed)
    Backfill(Option<ttuyrmsh_core::backfill::Progress>),
    Folders(Result<Vec<Folder>>),
    Info(String, Result<Box<ConvInfo>>),
    /// presence of the people of 1:1 chats, by MRI
    Presences(HashMap<String, Presence>),
    /// someone's card: their profile and presence
    Card(String, Option<ShortProfile>, Option<Presence>),
    /// a chat's files and links, from the cache
    Shared(String, Vec<shared::SharedItem>),
    /// an image from the clipboard, saved to a private file
    Attach(Result<std::path::PathBuf>),
    /// files from the file chooser (`None`: cancelled): (path, is an image)
    Chosen(Result<Option<Vec<(std::path::PathBuf, bool)>>>),
    Saved(Result<(Vec<SavedRef>, HashMap<String, Message>)>),
    Reminders(Result<Vec<ReminderRef>>),
    Calls(Result<Vec<ttuyrmsh_core::calls::CallLog>>),
    /// the calendar's days `[from, to)` as Graph has them
    Agenda(chrono::NaiveDate, chrono::NaiveDate, Result<Vec<ttuyrmsh_core::calendar::Event>>),
    /// Claude answered (or summarized) about a chat: its private lines changed
    Private(String, Result<String>),
    /// the message box rewritten by Claude
    Rewritten(Result<String>),
    /// read those days again (after an answer or a new meeting)
    AgendaReload(chrono::NaiveDate, chrono::NaiveDate),
    /// (words, chat, first result asked) and what Teams' search found
    ServerSearch(String, Option<String>, u32, Result<ttuyrmsh_core::search::Found>),
    /// read the reminders again (after a change)
    ReloadReminders,
    Synced(Result<Vec<Event>>),
    Sent {
        conv: String,
        cmid: String,
        result: Result<()>,
    },
    Names(Names),
    /// the organization's people for a mention being typed: (query, found)
    People(String, Result<Vec<(String, String)>>),
    /// a new group was made for its first message: (placeholder id, real id)
    Created(String, String),
    /// the push channel: up (`None`) or down, and why
    Push(Option<String>),
    /// (conversation, who, still typing)
    Typing((String, String, bool)),
    /// only draw again (something timed out)
    Redraw,
    /// a group was changed (rename, members): reload what shows it
    GroupChanged(String),
    /// you left this chat
    Left(String),
    Status(String),
    ReloadSaved,
    /// saving / un-saving this message id failed: drop the local change
    SaveFailed(String),
    /// editing or deleting failed: the message as it was, and why
    ChangeFailed { conv: String, old: Box<Message>, error: String },
}

type Tx = mpsc::UnboundedSender<Msg>;

/// Pinned messages fetched with a chat's header (the bar cycles through them).
const PINNED_SHOWN: usize = 5;
/// Teams shows read receipts in chats of up to 20 people.
const SEEN_MAX_MEMBERS: usize = 20;
const PIN_BAR_BG: Color = Color::Rgb(34, 36, 42);

/// What the conversation header shows.
struct ConvInfo {
    thread: ThreadInfo,
    /// 1:1 chats: the other person
    presence: Option<Presence>,
    profile: Option<ShortProfile>,
    /// the first pinned messages, for the bar under the header
    pinned_msgs: HashMap<String, Message>,
    /// how far each member has read (chats of up to 20, as Teams shows
    /// read receipts), for "Seen"
    horizons: Vec<(String, u64)>,
    fetched: std::time::Instant,
}

/// A chat's unsent message while another chat is open.
struct Draft {
    compose: Composer,
    formatting: bool,
    reply_to: Option<Message>,
    attachments: Vec<(std::path::PathBuf, bool)>,
}

/// A row of the chat list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ListRow {
    Saved,
    Reminders,
    /// 📞 Calls
    Calls,
    /// a section header (index into `App::sections()`)
    Header(usize),
    /// a chat (index into `App::convs`)
    Conv(usize),
}

/// A section of the chat list, from the user's Teams chat folders.
struct Section {
    id: String,
    name: String,
    convs: Vec<usize>,
}

#[derive(PartialEq, Clone, Copy)]
enum Focus {
    List,
    Filter,
    Input,
    /// a message is selected in the conversation (reply, forward, react)
    Messages,
    /// picking people for a new chat (`n`)
    NewChat,
    /// searching the cached messages (Ctrl+F)
    Search,
    /// the group's people panel (Ctrl+G or the 👥 button)
    Members,
    /// the calendar (F3)
    Agenda,
}

/// The people panel of a group chat.
struct Members {
    conv: String,
    sel: usize,
    mode: MembersMode,
    /// a row that asked "again to confirm" (remove someone, leave)
    armed: Option<usize>,
}

#[derive(PartialEq)]
enum MembersMode {
    Browse,
    /// the new name being typed
    Rename(String),
    /// a name being searched, and the pick among the matches
    Add(String, usize),
    /// your nickname (false) or tags (true) for someone, being typed
    Own(String, bool, String),
}

/// A row of the people panel.
#[derive(Clone, PartialEq)]
enum MemberRow {
    Rename,
    Add,
    Person(String),
    Leave,
}

/// What a group can be asked to do.
enum GroupAction {
    Rename(String),
    Add(Vec<html::Mention>),
    Remove(Vec<html::Mention>),
    Leave,
}

/// The message search: what is typed and what the cache found.
#[derive(Default)]
struct Search {
    query: String,
    /// (conversation, message), newest first
    found: Vec<(String, Message)>,
    sel: usize,
    /// where Esc goes back to
    back: Option<Focus>,
    /// only this chat (Teams' search in the chat's header); Tab widens
    scope: Option<String>,
    /// Teams' server search, asked with Ctrl+S: ids it found that the cache
    /// does not have
    cloud: HashSet<String>,
    /// the server's next page and its total; `None` until asked
    server: Option<(u32, u64)>,
    server_loading: bool,
}

/// How many results a server search page brings.
const SERVER_PAGE: u32 = 25;

/// The new chat being set up: who, and the name being typed.
#[derive(Default)]
struct NewChat {
    /// (mri, name)
    picked: Vec<(String, String)>,
    query: String,
    sel: usize,
}

/// A chat made here that the service does not list yet.
struct Fresh {
    /// a group still to create with its first message: the people (you
    /// not included); `None` for a 1:1 (the first message makes it)
    members: Option<Vec<String>>,
    /// the group is being made: hold further sends
    creating: bool,
    /// what the list shows for a group until it has a name
    title: String,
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
    /// names asked for while a lookup ran: looked up when it ends
    names_queued: HashSet<String>,
    filter: String,
    list_state: ListState,

    open: Option<String>,
    history: HashMap<String, Vec<Message>>,
    loading: HashSet<String>,
    /// lines scrolled up from the bottom of the conversation
    scroll: usize,
    view_height: usize,

    /// the message being written
    compose: Composer,
    /// the message box is expanded, with its formatting toolbar
    formatting: bool,
    /// a menu, panel or prompt open over the message box
    popup: Option<Popup>,
    /// a mouse drag is selecting in the message box
    input_drag: bool,
    /// the message box's text rows as drawn, the first one shown, and
    /// where they are on screen
    input_rows: Vec<composer::Row>,
    input_offset: usize,
    input_text: Rect,

    /// key (see `msg_key`) of the selected message in Focus::Messages
    selected_msg: Option<String>,
    reply_to: Option<Message>,
    /// images to send with the next message (files: only paths in RAM)
    /// (path, is an image): images show in the message, other files go to
    /// OneDrive, shared with the organization
    attachments: Vec<(std::path::PathBuf, bool)>,
    /// what was being written in the other chats, as Teams keeps it
    drafts: HashMap<String, Draft>,
    /// the suggestion picked among those for the @ being typed
    mention_sel: usize,
    /// where the @ is whose suggestions Esc closed
    mention_closed: Option<usize>,
    /// people search results by folded query, and the query being asked
    people_found: HashMap<String, Vec<(String, String)>>,
    people_asking: Option<String>,
    new_chat: Option<NewChat>,
    search: Option<Search>,
    members: Option<Members>,
    /// push is down: why (shown on the status bar's right)
    push_down: Option<String>,
    /// who is typing where, since when
    typing: HashMap<String, HashMap<String, std::time::Instant>>,
    /// your own "typing…": the chat it went to, and when
    my_typing: Option<(String, std::time::Instant)>,
    /// someone is typing in the open chat: the ticker redraws (the dots
    /// of their bubble move)
    animating: Arc<std::sync::atomic::AtomicBool>,
    /// start of the dots' animation
    epoch: std::time::Instant,
    /// when presence, the open chat's header and the saved list were last
    /// refreshed
    last_presence: std::time::Instant,
    last_refresh: std::time::Instant,
    /// the group header's "👥 N people" button
    people_button: Option<Rect>,
    /// the people panel as drawn: its area and the screen row of each row
    members_area: Rect,
    members_hits: Vec<(u16, usize)>,
    /// chats made here, by id, until the service lists them
    fresh: HashMap<String, Fresh>,
    /// `/leave` waits for a second Enter in this chat
    leave_armed: Option<String>,
    /// one of your messages being edited in the input box
    editing: Option<Message>,
    /// a message's versions, open under it: (message key, entries)
    history_open: Option<(String, Vec<diff::Entry>)>,
    /// the emoji picker, open under the selected message
    picker: Option<picker::Picker>,
    /// emoji per picker row, from the last drawing
    picker_cols: usize,
    /// key of the message `d` was pressed on once: a second `d` deletes it
    delete_armed: Option<String>,
    /// (source conversation id, message) waiting for a target chat
    /// messages being forwarded (oldest first), from chat `.0`
    forwarding: Option<(String, Vec<Message>)>,
    /// picking messages to forward: the keys picked
    picking: Option<std::collections::HashSet<String>>,
    /// screen row of the ⋯ button a message menu opened from
    menu_row: u16,
    /// bubbles without the half-block padding rows
    compact: bool,

    focus: Focus,
    status: String,
    quit: bool,

    // ---- sections, header, saved, paging ----
    folders: Vec<Folder>,
    /// ids of collapsed sections
    collapsed: HashSet<String>,
    /// sections whose initial expanded state was applied
    folders_seen: HashSet<String>,
    info: HashMap<String, ConvInfo>,
    info_loading: HashSet<String>,
    /// presence of the other person of each 1:1 chat, by MRI
    presences: HashMap<String, Presence>,
    /// people whose presence was asked for (answered or not)
    presence_asked: HashSet<String>,
    /// the people of the 1:1 chats the list shows now
    list_people: Vec<String>,
    saved: Vec<SavedRef>,
    /// ids of saved messages
    saved_ids: HashSet<String>,
    saved_msgs: HashMap<String, Message>,
    saved_loading: bool,
    saved_sel: usize,
    /// screen rows of the saved cards: (y0, y1, index)
    saved_hits: Vec<(u16, u16, usize)>,
    /// saves / un-saves the server's list may not show yet: message id ->
    /// (saved?, its card when saved, when). They win over a stale reload.
    saved_pending: HashMap<String, (bool, Option<SavedRef>, std::time::Instant)>,
    /// Teams' reminders, the panel's filter, selection, and screen spots
    reminders: Vec<ReminderRef>,
    /// 📞 Calls
    calls: calls::CallsPanel,
    /// 📅 your calendar
    agenda: agenda::Agenda,
    /// ✦ talking to Claude about the open chat, and what only you see
    talkback: talkback::Talkback,
    /// nicknames are in `names`; tags here
    own: own::Own,
    /// a call that started in a chat (chat id, when): Alt+J joins it
    ringing: Option<(String, std::time::Instant)>,
    reminders_loading: bool,
    reminders_filter: Option<reminders::RemFilter>,
    reminders_sel: usize,
    reminders_hits: Vec<(u16, u16, usize)>,
    reminders_chips: Vec<(u16, u16, reminders::RemFilter)>,
    /// each card's ✓ and ⋯ buttons: (x, y, index)
    reminders_done: Vec<(u16, u16, usize)>,
    reminders_more: Vec<(u16, u16, usize)>,
    /// a reload was asked for while one was running: run another after it
    saved_reload: bool,
    /// link to the page before the oldest loaded one; `None` inside = start reached
    older: HashMap<String, Option<String>>,
    loading_older: HashSet<String>,
    /// (conversation, lines) of the last drawn conversation
    drawn: (String, usize),
    /// (conversation, message id, pages tried): select it once loaded
    jump_to: Option<(String, String, u32)>,
    join_button: Option<Rect>,
    /// the pinned bar: its text (goes to the message) and its "1/3" (next one)
    pin_bar: Option<(Rect, Option<Rect>, Rect)>,
    /// which pinned message the bar shows
    pin_idx: usize,
    /// the last drawn conversation's newest message and line count: new
    /// ones below don't move the view when scrolled up
    bottom_seen: Option<(String, Option<String>, usize)>,
    /// messages that came in below while scrolled up
    new_below: usize,
    /// (chat, read marker ms) of a chat opened with unread messages: the
    /// "New messages" line goes after the marker until another chat opens
    unread_from: Option<(String, u64)>,
    /// scroll to that line at the next drawing
    show_new_line: bool,
    /// the "↓ N new" button on screen
    jump_button: Option<Rect>,
    /// the 🔍 in the chat's header
    search_button: Option<Rect>,
    /// the message box's buttons on screen
    box_hits: Vec<(Rect, Tool)>,
    /// the open popup's items on screen (item number), and the popup
    popup_hits: Vec<(Rect, usize)>,
    popup_area: Option<Rect>,

    // ---- mouse ----
    mouse: bool,
    /// RSS in the status line (--stats)
    stats: bool,
    /// chats where you were mentioned since you last opened them
    mentioned: HashSet<String>,
    /// history backfill progress, while it is not complete
    backfill: Option<ttuyrmsh_core::backfill::Progress>,
    /// when this run started (ms): older new messages came from catch-up
    started_ms: u64,
    /// screen areas of the last frame
    list_area: Rect,
    /// the chip on above the chat list
    chat_filter: Option<chatfilter::ChatFilter>,
    /// a chat's menu (right-click in the list, m, the header's ⋯)
    chat_menu: Option<chatmenu::ChatMenu>,
    /// the header's ⋯
    more_button: Option<Rect>,
    /// a person's card (a click on an author's name, a on a message)
    card: Option<profilecard::Card>,
    /// what the cards know, by MRI
    cards: HashMap<String, profilecard::CardData>,
    /// the open chat's Shared tab (files and links)
    shared: Option<shared::Shared>,
    /// the header's 📎 (Shared)
    shared_button: Option<Rect>,
    /// your status on the list's title
    status_button: Option<Rect>,
    /// the chips on screen: (x0, x1, filter)
    chat_chips: Vec<(u16, u16, chatfilter::ChatFilter)>,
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

pub async fn run(http: Client, notify: bool, mouse: bool, stats: bool, backfill: bool) -> Result<()> {
    let mut session = Session::load()?;
    session.ensure_fresh(&http).await?;
    let me = session.me.clone();
    let display_name = session.display_name.clone();
    let backend = Arc::new(Backend {
        http,
        session: Mutex::new(session),
        wake: Notify::new(),
        pushed: std::sync::atomic::AtomicBool::new(false),
        cache: crate::open_cache(),
        last_input_ms: std::sync::atomic::AtomicU64::new(0),
    });
    let (tx, mut rx) = mpsc::unbounded_channel();

    // while someone types in the open chat, a redraw every few hundred ms
    let animating = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (tx, on) = (tx.clone(), animating.clone());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(bubbles::TYPING_FRAME_MS)).await;
                if on.load(std::sync::atomic::Ordering::Relaxed) && tx.send(Msg::Redraw).is_err() {
                    break;
                }
            }
        });
    }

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

    // History backfill, for local search: one page every few seconds,
    // only while you are not typing, backing off when the service objects.
    if let (true, Some(cache)) = (backfill, backend.cache.clone()) {
        let backend = backend.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            use std::sync::atomic::Ordering;
            use ttuyrmsh_core::backfill;
            let now_ms = || chrono::Utc::now().timestamp_millis() as u64;
            let _ = tx.send(Msg::Backfill(backfill::progress(&cache).ok()));
            let mut backoff = BACKFILL_BACKOFF;
            loop {
                if now_ms().saturating_sub(backend.last_input_ms.load(Ordering::Relaxed)) < BACKFILL_IDLE_MS {
                    tokio::time::sleep(BACKFILL_PAUSE).await;
                    continue;
                }
                let res = async { backfill::step(&backend.client().await?, &cache).await }.await;
                let delay = match &res {
                    Ok(p) if p.complete() => BACKFILL_RECHECK,
                    Ok(_) => {
                        backoff = BACKFILL_BACKOFF;
                        BACKFILL_PAUSE
                    }
                    Err(e) if backfill::is_throttle(e) => {
                        let d = backoff;
                        backoff = (backoff * 2).min(BACKFILL_RECHECK);
                        d
                    }
                    Err(_) => BACKFILL_BACKOFF,
                };
                if tx.send(Msg::Backfill(res.ok())).is_err() {
                    break;
                }
                tokio::time::sleep(delay).await;
            }
        });
    }

    // Live updates.
    {
        let backend = backend.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            // pick up where the last run stopped (at most a few days back),
            // so what arrived while closed is not missed
            let now = chrono::Utc::now().timestamp_millis() as u64;
            let saved = backend
                .cache
                .as_ref()
                .and_then(|c| c.meta(SYNC_CURSOR).ok().flatten())
                .and_then(|v| v.parse::<u64>().ok());
            let mut sync = ChatSync::new(saved.map_or(now, |c| c.clamp(now - CATCH_UP_MS, now)));
            loop {
                let res = async { sync.tick(&backend.client().await?).await }.await;
                if res.is_ok() {
                    if let Some(c) = &backend.cache {
                        let _ = c.set_meta(SYNC_CURSOR, &sync.cursor_ms().to_string());
                    }
                }
                let pushed = backend.pushed.load(std::sync::atomic::Ordering::Relaxed);
                let delay = if res.is_err() { POLL_AFTER_ERROR } else if pushed { POLL_PUSHED } else { POLL };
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

    // Push: events as they happen; each one wakes the sync.
    {
        use ttuyrmsh_core::trouter::{self, Push};
        let (ptx, mut prx) = mpsc::unbounded_channel();
        let b = backend.clone();
        let tokens = move || {
            let b = b.clone();
            async move {
                let mut s = b.session.lock().await;
                s.ensure_fresh(&b.http).await?;
                let ic3 = s.token_for(&b.http, trouter::IC3_RESOURCE).await?;
                anyhow::Ok((s.skype_token.clone(), ic3))
            }
        };
        tokio::spawn(trouter::keep_up(backend.http.clone(), trouter::endpoint_id("endpoint_id"), tokens, ptx));
        let backend = backend.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            while let Some(p) = prx.recv().await {
                let sent = match p {
                    Push::Up => {
                        backend.pushed.store(true, std::sync::atomic::Ordering::Relaxed);
                        backend.wake.notify_one();
                        tx.send(Msg::Push(None))
                    }
                    Push::Down(why) => {
                        backend.pushed.store(false, std::sync::atomic::Ordering::Relaxed);
                        tx.send(Msg::Push(Some(why)))
                    }
                    Push::Event(body) => match trouter::typing(&body) {
                        Some(t) => tx.send(Msg::Typing(t)),
                        None => {
                            backend.wake.notify_one();
                            Ok(())
                        }
                    },
                };
                if sent.is_err() {
                    return;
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
        names_queued: HashSet::new(),
        filter: String::new(),
        list_state: ListState::default(),
        open: None,
        history: HashMap::new(),
        loading: HashSet::new(),
        scroll: 0,
        view_height: 10,
        compose: Composer::default(),
        formatting: false,
        popup: None,
        input_drag: false,
        input_rows: Vec::new(),
        input_offset: 0,
        input_text: Rect::default(),
        selected_msg: None,
        reply_to: None,
        attachments: Vec::new(),
        drafts: HashMap::new(),
        mention_sel: 0,
        mention_closed: None,
        people_found: HashMap::new(),
        people_asking: None,
        new_chat: None,
        search: None,
        members: None,
        push_down: None,
        typing: HashMap::new(),
        my_typing: None,
        animating: animating.clone(),
        epoch: std::time::Instant::now(),
        last_presence: std::time::Instant::now(),
        last_refresh: std::time::Instant::now(),
        people_button: None,
        members_area: Rect::default(),
        members_hits: Vec::new(),
        fresh: HashMap::new(),
        leave_armed: None,
        editing: None,
        history_open: None,
        picker: None,
        picker_cols: 1,
        delete_armed: None,
        forwarding: None,
        picking: None,
        menu_row: 0,
        compact: false,
        focus: Focus::List,
        status: "loading chats…".into(),
        quit: false,
        mouse,
        stats,
        mentioned: HashSet::new(),
        backfill: None,
        started_ms: chrono::Utc::now().timestamp_millis() as u64,
        list_area: Rect::default(),
        chat_filter: None,
        chat_menu: None,
        more_button: None,
        card: None,
        cards: HashMap::new(),
        shared: None,
        shared_button: None,
        status_button: None,
        chat_chips: Vec::new(),
        chat_area: Rect::default(),
        input_area: Rect::default(),
        hits: Vec::new(),
        drag: None,
        drag_text: String::new(),
        follow_selection: false,
        folders: Vec::new(),
        collapsed: HashSet::new(),
        folders_seen: HashSet::new(),
        info: HashMap::new(),
        info_loading: HashSet::new(),
        presences: HashMap::new(),
        presence_asked: HashSet::new(),
        list_people: Vec::new(),
        saved: Vec::new(),
        saved_ids: HashSet::new(),
        saved_msgs: HashMap::new(),
        saved_loading: false,
        saved_sel: 0,
        saved_hits: Vec::new(),
        saved_pending: HashMap::new(),
        saved_reload: false,
        reminders: Vec::new(),
        calls: Default::default(),
        ringing: None,
        agenda: Default::default(),
        talkback: Default::default(),
        own: Default::default(),
        reminders_loading: false,
        reminders_filter: None,
        reminders_sel: 0,
        reminders_hits: Vec::new(),
        reminders_chips: Vec::new(),
        reminders_done: Vec::new(),
        reminders_more: Vec::new(),
        older: HashMap::new(),
        loading_older: HashSet::new(),
        drawn: (String::new(), 0),
        jump_to: None,
        join_button: None,
        pin_bar: None,
        pin_idx: 0,
        bottom_seen: None,
        new_below: 0,
        unread_from: None,
        show_new_line: false,
        jump_button: None,
        search_button: None,
        box_hits: Vec::new(),
        popup_hits: Vec::new(),
        popup_area: None,
    };
    // the chat list from disk right away; the network one replaces it
    if let Some(cached) = app.backend.cache.as_ref().and_then(|c| c.conversations(200).ok()) {
        if !cached.is_empty() {
            app.handle(Msg::Convs(Ok(cached)));
            app.status = "updating…".into();
        }
    }
    app.load_own();
    app.load_convs();
    app.load_saved();
    app.load_reminders();
    app.start_agenda();
    // the search index, for messages stored before it existed: in steps,
    // so the cache stays free for the screen
    if let Some(cache) = app.backend.cache.clone() {
        tokio::task::spawn_blocking(move || {
            while let Ok(true) = cache.index_some(2000) {
                std::thread::sleep(Duration::from_millis(30));
            }
        });
    }

    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    set_mouse(app.mouse);
    // the terminal's title is ours until we quit (saved, then put back)
    write_raw(TITLE_PUSH);
    let mut title_shown = None;
    let result = loop {
        if let Err(e) = terminal.draw(|f| app.draw(f)) {
            break Err(e.into());
        }
        let unread = app.unread_count();
        if title_shown != Some(unread) {
            title_shown = Some(unread);
            write_raw(&title_for(unread));
        }
        let Some(msg) = rx.recv().await else {
            break Ok(());
        };
        app.handle(msg);
        while let Ok(msg) = rx.try_recv() {
            app.handle(msg);
        }
        app.maybe_load_older();
        if app.quit {
            break Ok(());
        }
    };
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    set_mouse(false);
    write_raw(TITLE_POP);
    ratatui::restore();
    result
}

/// "Seen" when everyone else has read up to message `id`, "Seen by 2 of
/// 4" when some have; None when nobody has (or receipts are off).
fn seen_by(horizons: &[(String, u64)], me: &str, id: u64) -> Option<String> {
    let others: Vec<u64> = horizons.iter().filter(|(m, _)| m != me).map(|(_, h)| *h).collect();
    let read = others.iter().filter(|&&h| h >= id).count();
    match read {
        0 => None,
        n if n == others.len() => Some("Seen".into()),
        n => Some(format!("Seen by {n} of {}", others.len())),
    }
}

/// xterm's "save the title" and "put it back" (VTE, kitty, foot, tmux
/// and others know them; the rest ignore them).
const TITLE_PUSH: &str = "\x1b[22;0t";
const TITLE_POP: &str = "\x1b[23;0t";

/// The terminal's title: the unread chats first, as Teams web's tab has
/// them ("(3) ttuyrmsh").
fn title_for(unread: usize) -> String {
    let title = if unread > 0 { format!("({unread}) ttuyrmsh") } else { "ttuyrmsh".to_string() };
    format!("\x1b]0;{title}\x07")
}

fn write_raw(s: &str) {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = out.write_all(s.as_bytes());
    let _ = out.flush();
}

impl App {
    // ---------- background work ----------

    fn load_convs(&self) {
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
    fn load_presences(&mut self, refresh: bool) {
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
    fn icon_color(&self, c: &Conversation) -> Color {
        (c.kind() == ConversationKind::OneOnOne)
            .then(|| c.other_member(&self.me))
            .flatten()
            .and_then(|m| self.presences.get(&m))
            .and_then(presence_color)
            .unwrap_or(Color::DarkGray)
    }

    /// Header data: members and meeting details; for 1:1 chats the other
    /// person's presence and profile.
    fn load_info(&mut self, id: &str) {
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

    /// Saved messages: the list, then each message (the ones not known yet).
    fn load_saved(&mut self) {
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

    /// The page before the oldest loaded one (scrolling up).
    fn load_older(&mut self, id: &str) {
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
    fn maybe_load_older(&mut self) {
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
    fn try_jump(&mut self) {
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

    fn load_history(&mut self, id: &str) {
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
        let wanted: Vec<String> = wanted
            .into_iter()
            .filter(|m| self.names.get(m).is_none() && *m != self.me)
            .collect();
        if wanted.is_empty() {
            return;
        }
        if self.names_pending {
            // after the running lookup, not lost
            self.names_queued.extend(wanted);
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
        let text = self.compose.plain().trim().to_string();
        let blank = self.compose.d.is_blank();
        let Some(conv) = self.open.clone().filter(|c| !is_panel(c)) else { return };
        if let Some(old) = self.editing.take() {
            if blank {
                self.editing = Some(old);
                return;
            }
            return self.send_edit(conv, old);
        }
        if blank && self.attachments.is_empty() {
            return;
        }
        if self.attachments.is_empty() && text.starts_with('/') && self.command(&conv, &text) {
            return;
        }
        self.leave_armed = None;
        // the message itself ends "typing…" on the other side
        self.my_typing = None;
        // a new group: made with this message
        let group = match self.fresh.get_mut(&conv) {
            Some(f) if f.creating => {
                self.status = "the group is still being made…".into();
                return;
            }
            Some(f) => {
                f.creating = f.members.is_some();
                f.members.clone()
            }
            None => None,
        };
        let (html, mentions) = self.draft_html();
        // shown as image boxes until the server copy comes back
        let echo_html = self.with_image_boxes(&html);
        self.reply_to = None;
        let files_stub = self.files_stub();
        let attachments = std::mem::take(&mut self.attachments);
        let cmid = new_client_message_id();
        let now = chrono::Utc::now();
        let echo = Message {
            id: Some(now.timestamp_millis().to_string()),
            messagetype: Some("RichText/Html".into()),
            content: Some(echo_html),
            from: Some(self.me.clone()),
            imdisplayname: Some(self.display_name.clone()),
            originalarrivaltime: Some(now.to_rfc3339()),
            composetime: None,
            clientmessageid: Some(cmid.clone()),
            version: None,
            properties: json!({ "ttuyrmsh": "pending", "files": files_stub }),
        };
        merge(self.history.entry(conv.clone()).or_default(), vec![echo]);
        self.clear_input();

        let (b, tx, name, me) = (self.backend.clone(), self.tx.clone(), self.display_name.clone(), self.me.clone());
        tokio::spawn(async move {
            let mut conv = conv;
            let result = async {
                let client = b.client().await?;
                if let Some(people) = &group {
                    let mut all = vec![me];
                    all.extend(people.iter().cloned());
                    let id = client.create_group(&all, None).await?;
                    let _ = tx.send(Msg::Created(conv.clone(), id.clone()));
                    conv = id;
                }
                let mut html = html;
                let mut files = Vec::new();
                for (p, image) in &attachments {
                    let bytes = std::fs::read(p).with_context(|| format!("reading {}", p.display()))?;
                    let file = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                    if *image {
                        let s = b.session.lock().await.clone();
                        html.push_str(&ttuyrmsh_core::upload::image(&b.http, &s, &conv, &file, bytes).await?);
                    } else {
                        // the lock only for the token: the upload may take long
                        let token = b.session.lock().await.token_for(&b.http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?;
                        files.push(ttuyrmsh_core::share::file(&b.http, &token, &file, bytes).await?);
                    }
                }
                let mut props = json!({ "importance": "", "subject": "", "mentions": mentions });
                if !files.is_empty() {
                    props["files"] = json!(serde_json::Value::Array(files).to_string());
                }
                client.send_with_properties(&conv, &html, &name, &cmid, props).await.map(drop)
            }
            .await;
            b.wake.notify_one();
            let _ = tx.send(Msg::Sent { conv, cmid, result });
        });
    }

    /// `/rename`, `/add @…`, `/remove @…`, `/leave`, `/members` in a group
    /// chat. False: not a command, send the text as it is.
    fn command(&mut self, conv: &str, text: &str) -> bool {
        let (cmd, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let arg = arg.trim().to_string();
        if !matches!(cmd, "/rename" | "/add" | "/remove" | "/leave" | "/members") {
            return false;
        }
        let group = self.conv(conv).is_some_and(|c| c.kind() == ConversationKind::Group);
        if !group || self.fresh.contains_key(conv) {
            self.status = if group { "send a first message to make the group, then change it".into() } else { format!("{cmd} works in group chats") };
            return true;
        }
        if cmd != "/leave" {
            self.leave_armed = None;
        }
        // the people picked with @ in the command
        let people: Vec<html::Mention> = self.compose.mentioned();
        let conv = conv.to_string();
        match cmd {
            "/members" => {
                let members = self.info.get(&conv).map(|i| i.thread.members.clone()).unwrap_or_default();
                let mut list: Vec<String> = members.iter().map(|m| if *m == self.me { "you".to_string() } else { self.names.get(m).unwrap_or("?").to_string() }).collect();
                list.sort();
                self.status = format!("{} members: {}", list.len(), list.join(", "));
            }
            "/rename" => self.group_action(&conv, GroupAction::Rename(arg)),
            "/add" | "/remove" if people.is_empty() => {
                self.status = format!("{cmd}: type @ and pick the people");
                return true;
            }
            "/add" => self.group_action(&conv, GroupAction::Add(people)),
            "/remove" => self.group_action(&conv, GroupAction::Remove(people)),
            _ => {
                // /leave: Enter twice
                if self.leave_armed.as_deref() != Some(conv.as_str()) {
                    self.leave_armed = Some(conv);
                    self.status = "Enter again to leave this group (you stop getting its messages)".into();
                    return true;
                }
                self.leave_armed = None;
                self.group_action(&conv, GroupAction::Leave);
            }
        }
        self.clear_input();
        true
    }

    /// Renames, adds, removes or leaves, in the background; the status
    /// says how it went and the chat's people and name reload.
    fn group_action(&mut self, conv: &str, action: GroupAction) {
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

    /// The edited text replaces the message's (a reply keeps its quote);
    /// shown at once, put back if the server says no.
    fn send_edit(&mut self, conv: String, old: Message) {
        let original = old.content.clone().unwrap_or_default();
        let (body, mentions) = self.compose.d.to_html();
        let html = match html::reply_block(&original) {
            Some(quote) => format!("{quote}{body}"),
            None => body,
        };
        let Some(id) = old.id.clone() else { return };
        // the text before this edit, for its history (the sync may never
        // have seen it, when the edit comes right after sending)
        if let Some(cache) = &self.backend.cache {
            let _ = cache.keep_version(&conv, &old);
        }
        let mut new = old.clone();
        new.content = Some(html.clone());
        if let Some(p) = new.properties.as_object_mut() {
            p.insert("edittime".into(), json!(chrono::Utc::now().timestamp_millis().to_string()));
        }
        merge(self.history.entry(conv.clone()).or_default(), vec![new]);
        self.clear_input();
        let (b, tx, name) = (self.backend.clone(), self.tx.clone(), self.display_name.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.edit(&conv, &id, &html, &name, &mentions).await }.await;
            b.wake.notify_one();
            if let Err(e) = res {
                let _ = tx.send(Msg::ChangeFailed { conv, old: Box::new(old), error: format!("not edited: {e:#}") });
            }
        });
    }

    /// The HTML the message box would send now (without its images), and
    /// its `mentions` property.
    fn draft_html(&self) -> (String, String) {
        let (body, mentions) = if self.compose.d.is_blank() { (String::new(), "[]".to_string()) } else { self.compose.d.to_html() };
        match &self.reply_to {
            Some(m) => {
                let name = self.sender_name(m);
                (html::reply_with(&bubbles::key(m), m.sender_mri().unwrap_or_default(), &name, m.content.as_deref().unwrap_or(""), &body), mentions)
            }
            None => (body, mentions),
        }
    }

    /// `html` plus a box for each attached image, as their bubble shows
    /// them until the server's copy arrives.
    fn with_image_boxes(&self, html: &str) -> String {
        self.attachments.iter().filter(|(_, image)| *image).fold(html.to_string(), |mut h, (p, _)| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            h.push_str(&format!(
                r#"<p><img src="" alt="{}" itemtype="http://schema.skype.com/AMSImage"></p>"#,
                html::escape(&name)
            ));
            h
        })
    }

    /// The non-image attachments as a `files` property, for the bubble shown
    /// before the server's copy (and the preview).
    fn files_stub(&self) -> String {
        let list: Vec<serde_json::Value> = self
            .attachments
            .iter()
            .filter(|(_, image)| !image)
            .map(|(p, _)| json!({ "@type": "http://schema.skype.com/File", "fileName": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }))
            .collect();
        serde_json::Value::Array(list).to_string()
    }

    /// Alt+V: the clipboard's image, attached (saved to the private
    /// temporary folder; PowerShell on WSL takes a moment).
    fn attach_clipboard(&mut self) {
        self.status = "reading the clipboard…".into();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let res = (|| {
                let bytes = crate::util::clipboard_image()?;
                let name = format!("pasted-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S"));
                let path = ttuyrmsh_core::media::image_dir()?.join(name);
                ttuyrmsh_core::session::write_private(&path, &bytes)?;
                Ok(path)
            })();
            let _ = tx.send(Msg::Status(String::new()));
            let _ = tx.send(Msg::Attach(res));
        });
    }

    /// Leaving the open chat for `to`: what was being written stays with
    /// its chat, and `to`'s comes back.
    pub(super) fn swap_draft(&mut self, to: &str) {
        let draft = Draft {
            compose: std::mem::take(&mut self.compose),
            formatting: std::mem::take(&mut self.formatting),
            reply_to: self.reply_to.take(),
            attachments: std::mem::take(&mut self.attachments),
        };
        let kept = !draft.compose.is_empty() || draft.reply_to.is_some() || !draft.attachments.is_empty();
        if let (Some(from), true) = (self.open.clone(), kept) {
            self.drafts.insert(from, draft);
        }
        self.mention_closed = None;
        self.popup = None;
        if let Some(d) = self.drafts.remove(to) {
            self.compose = d.compose;
            self.formatting = d.formatting;
            self.reply_to = d.reply_to;
            self.attachments = d.attachments;
        }
    }

    fn clear_input(&mut self) {
        self.mention_closed = None;
        self.compose = Composer::default();
        self.popup = None;
        // back to one line, as Teams after sending
        self.formatting = false;
        self.scroll = 0;
    }

    /// `e` on one of your messages: its text in the input box, to change.
    fn edit_selected(&mut self) {
        let Some(m) = self.selected_message().filter(|m| bubbles::is_own(m, &self.me)) else {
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
        self.editing = Some(m);
        if !lost.is_empty() {
            self.status = format!("editing: {} will not survive this edit", lost.join(" and "));
        }
        self.selected_msg = None;
        self.focus = Focus::Input;
    }

    /// `d` on one of your messages asks; `d` again deletes it.
    fn delete_selected(&mut self) {
        let (Some(conv), Some(m)) = (self.open.clone(), self.selected_message()) else { return };
        if !bubbles::is_own(&m, &self.me) {
            self.status = "only your own messages can be deleted".into();
            return;
        }
        let key = bubbles::key(&m);
        if self.delete_armed.as_ref() != Some(&key) {
            self.delete_armed = Some(key);
            self.status = "delete this message? d again to delete, any other key to keep it".into();
            return;
        }
        self.delete_armed = None;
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

    /// `h` on an edited or deleted message: what it said before, version
    /// by version, from the disk cache (only the versions the sync saw).
    fn open_history(&mut self) {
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
    fn open_picker(&mut self) {
        let Some(m) = self.selected_message() else { return };
        self.history_open = None;
        self.picker = Some(picker::Picker::new(bubbles::key(&m)));
    }

    /// Typing searches; arrows pick; Enter reacts; Esc closes.
    fn key_picker(&mut self, k: KeyEvent) {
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

    // ---------- state ----------

    /// The chat list's sections: the user's folders in their order, each
    /// chat in the first user folder that has it, the rest under "Chats".
    /// Meeting chats stay in "Chats", like Teams shows them by default
    /// (its separate meetings section is an opt-in setting).
    fn sections(&self) -> Vec<Section> {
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
            result.push(Section { id: f.id.clone(), name, convs });
        }
        result
    }

    /// What the chat list shows: Saved, then the sections; a flat list
    /// while filtering or picking a forward target (or without sections).
    fn rows(&self) -> Vec<ListRow> {
        let flat = !self.filter.is_empty() || self.forwarding.is_some() || self.folders.is_empty() || self.chat_filter.is_some();
        let mut rows = Vec::new();
        if self.forwarding.is_none() && self.filter.is_empty() && self.chat_filter.is_none() {
            rows.push(ListRow::Saved);
            rows.push(ListRow::Reminders);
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
                rows.extend(sec.convs.iter().map(|&i| ListRow::Conv(i)));
            }
        }
        rows
    }

    fn selected_row(&self) -> Option<ListRow> {
        self.rows().get(self.list_state.selected()?).copied()
    }

    fn title(&self, c: &Conversation) -> String {
        c.title(&self.me, &self.names)
    }

    /// Id of the selected chat (or SAVED_ID); None on a section header.
    fn selected_id(&self) -> Option<String> {
        match self.selected_row()? {
            ListRow::Conv(i) => Some(self.convs[i].id.clone()),
            ListRow::Saved => Some(SAVED_ID.to_string()),
            ListRow::Reminders => Some(REMINDERS_ID.to_string()),
            ListRow::Calls => Some(calls::CALLS_ID.to_string()),
            ListRow::Header(_) => None,
        }
    }

    fn select_id(&mut self, id: Option<&str>) {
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

    /// Teams' "Seen" under your last message, when it is the chat's
    /// newest: read by all the others, or by some of them in a group.
    fn seen_label(&self, conv: &str) -> Option<String> {
        let info = self.info.get(conv)?;
        let last = self.history.get(conv)?.iter().rev().find(|m| m.is_chat())?;
        if last.sender_mri() != Some(self.me.as_str()) || last.properties.get("ttuyrmsh").is_some() {
            return None;
        }
        seen_by(&info.horizons, &self.me, last.sort_key().0)
    }

    /// Chats with something unread, for the terminal's title (hidden and
    /// muted ones left out).
    fn unread_count(&self) -> usize {
        self.convs.iter().filter(|c| self.unread.contains(&c.id) && !c.is_hidden() && !c.is_muted()).count()
    }

    fn conv(&self, id: &str) -> Option<&Conversation> {
        self.convs.iter().find(|c| c.id == id)
    }

    fn sort_convs(&mut self) {
        let keep = self.selected_id();
        let fresh = &self.fresh;
        self.convs
            .sort_by_key(|c| std::cmp::Reverse(if fresh.contains_key(&c.id) { u64::MAX } else { c.last_message_ms() }));
        self.select_id(keep.as_deref());
    }

    fn open_selected(&mut self) {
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

    fn open_saved(&mut self) {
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

    fn open_conv(&mut self, id: &str) {
        let id = id.to_string();
        // an edit belongs to its chat: another chat drops it
        if self.editing.take().is_some() {
            self.clear_input();
        }
        if self.open.as_deref() != Some(id.as_str()) {
            self.swap_draft(&id);
            // the box talks to the chat again in another chat
            self.talkback.on = false;
        }
        self.open = Some(id.clone());
        self.load_privates(&id);
        self.scroll = 0;
        self.pin_idx = 0;
        self.new_below = 0;
        self.focus = Focus::Input;
        self.selected_msg = None;
        self.delete_armed = None;
        let stale = self.info.get(&id).is_none_or(|i| i.fetched.elapsed().as_secs() > 60);
        if stale {
            self.load_info(&id);
        }
        self.mentioned.remove(&id);
        if self.unread_from.as_ref().is_some_and(|(c, _)| *c != id) {
            self.unread_from = None;
        }
        if self.unread.contains(&id) {
            let horizon = self.conv(&id).map_or(0, |c| c.read_horizon_ms());
            if horizon > 0 {
                self.unread_from = Some((id.clone(), horizon));
                self.show_new_line = true;
            }
        }
        // read, and a "Mark as unread" gone, as in Teams
        self.mark_chat_read(&id);
        if self.shared.as_ref().is_some_and(|s| !s.is_of(&id)) {
            self.shared = None;
        }
        if let Some(cache) = self.backend.cache.clone() {
            // memory holds the open conversation only; the rest is on disk
            self.history.retain(|k, _| *k == id);
            self.older.retain(|k, _| *k == id);
            if !self.history.contains_key(&id) {
                if let Some(chain) = cache.chain(&id).ok().flatten() {
                    let disk: Vec<Message> = cache
                        .messages_before(&id, None, HISTORY_PAGE)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|m| m.sort_key().0 >= chain.floor)
                        .collect();
                    if !disk.is_empty() {
                        self.remember_people(&disk);
                        self.history.insert(id.clone(), disk);
                        self.older.insert(id.clone(), chain.link);
                    }
                }
                // the newest page from the service either way
                self.load_history(&id);
                return;
            }
        }
        if !self.history.contains_key(&id) {
            self.load_history(&id);
        }
    }

    /// Names to look up for forwarded messages and thread/call events.
    fn remember_people(&mut self, msgs: &[Message]) {
        let people = people_in(msgs);
        if !people.is_empty() {
            self.resolve_mris(people);
        }
    }

    /// Oldest message id shown for `id`.
    fn oldest_loaded(&self, id: &str) -> Option<u64> {
        self.history.get(id)?.iter().filter_map(|m| m.id.as_deref()?.parse::<u64>().ok()).min()
    }

    /// Whether there is history above what is shown: on disk, or at the service.
    fn has_older(&self, id: &str) -> bool {
        let on_disk = self
            .backend
            .cache
            .as_ref()
            .and_then(|c| c.chain(id).ok().flatten())
            .zip(self.oldest_loaded(id))
            .is_some_and(|(chain, oldest)| oldest > chain.floor);
        on_disk || matches!(self.older.get(id), Some(Some(_)))
    }

    /// Meetings: fetch the official join link, then open it. Other chats:
    /// open them in Teams web. Both in the ttuyrmsh browser profile.
    fn open_in_browser(&mut self) {
        let Some(id) = self.open.clone().or_else(|| self.selected_id()) else { return };
        self.open_in_browser_id(&id);
    }

    /// A chat in Teams web, or its meeting's join page.
    fn open_in_browser_id(&mut self, id: &str) {
        let Some(c) = self.conv(id).cloned() else { return };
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

    /// A file from a message into your Downloads folder, through Graph.
    fn download_file(&mut self, url: String, name: String) {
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

    /// Opens your 1:1 chat with `mri` (made by its first message when new);
    /// yourself: your notes.
    fn chat_with(&mut self, mri: String) {
        let id = if mri == self.me { ttuyrmsh_core::chatsvc::NOTES_ID.to_string() } else { ttuyrmsh_core::chatsvc::one_on_one_id(&self.me, &mri) };
        if self.conv(&id).is_none() {
            self.fresh.insert(id.clone(), Fresh { members: None, creating: false, title: String::new() });
            if let Some(c) = self.fresh_conv(&id) {
                self.convs.push(c);
            }
            self.sort_convs();
        }
        self.filter.clear();
        self.select_id(Some(&id));
        self.open_conv(&id);
    }

    /// Opens a link from a message. Teams and SharePoint/OneDrive links go
    /// to the ttuyrmsh browser window, which is signed in (a default browser may loop on Teams'
    /// sign-in); anything else to the default browser.
    fn open_link(&mut self, url: String) {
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

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Input(ev) => self.on_input(ev),
            Msg::Convs(Ok(list)) => {
                let keep = self.selected_id();
                self.convs = list.into_iter().filter(Conversation::is_chat).collect();
                // chats made here: listed now, or still kept by hand
                let listed: HashSet<String> = self.convs.iter().map(|c| c.id.clone()).collect();
                self.fresh.retain(|id, _| !listed.contains(id));
                for id in self.fresh.keys() {
                    if let Some(c) = self.fresh_conv(id) {
                        self.convs.push(c);
                    }
                }
                self.unread = self
                    .convs
                    .iter()
                    // the open chat is being read, unless marked unread
                    .filter(|c| c.is_unread(&self.me) && (Some(&c.id) != self.open.as_ref() || c.marked_unread()))
                    .map(|c| c.id.clone())
                    .collect();
                self.sort_convs();
                self.select_id(keep.as_deref());
                self.status.clear();
                self.resolve_names();
            }
            Msg::Convs(Err(e)) => self.status = format!("could not load chats: {e:#}"),
            Msg::Backfill(p) => {
                if p.is_some() {
                    self.backfill = p;
                }
            }
            Msg::HistoryGap(id, floor) => {
                if let Some(h) = self.history.get_mut(&id) {
                    // local echoes (no server id yet) stay
                    h.retain(|m| m.id.as_deref().and_then(|i| i.parse::<u64>().ok()).is_none_or(|i| i >= floor));
                }
                self.older.remove(&id);
            }
            Msg::History(id, res, older) => {
                if older {
                    self.loading_older.remove(&id);
                } else {
                    self.loading.remove(&id);
                }
                // a conversation closed meanwhile: its page is on disk already
                if self.backend.cache.is_some() && self.open.as_deref() != Some(id.as_str()) {
                    return;
                }
                match res {
                    Ok(page) => {
                        let forwarded = people_in(&page.messages);
                        merge(self.history.entry(id.clone()).or_default(), page.messages);
                        // a refresh of the latest page must not forget how far
                        // back we already are
                        if older {
                            self.older.insert(id, page.older);
                        } else {
                            self.older.entry(id).or_insert(page.older);
                        }
                        self.resolve_mris(forwarded);
                        self.try_jump();
                    }
                    Err(e) => self.status = format!("could not load messages: {e:#}"),
                }
            }
            Msg::Folders(Ok(folders)) => {
                for f in &folders {
                    if self.folders_seen.insert(f.id.clone()) && !f.expanded
                        && matches!(f.kind, FolderKind::Favorites | FolderKind::UserCreated)
                    {
                        self.collapsed.insert(f.id.clone());
                    }
                }
                let keep = self.selected_id();
                self.folders = folders;
                self.select_id(keep.as_deref());
            }
            // sections are a nicety: without them the list is flat
            Msg::Folders(Err(_)) => {}
            Msg::Info(id, res) => {
                self.info_loading.remove(&id);
                if let Ok(info) = res {
                    let mut people = info.thread.members.clone();
                    people.extend(info.thread.meeting.as_ref().and_then(|m| m.organizer.clone()));
                    self.resolve_mris(people);
                    if let (Some(p), Some(other)) = (&info.presence, self.conv(&id).and_then(|c| c.other_member(&self.me))) {
                        self.presences.insert(other, p.clone());
                    }
                    self.info.insert(id, *info);
                }
            }
            Msg::Attach(Ok(path)) => self.attachments.push((path, true)),
            Msg::Attach(Err(e)) => self.status = format!("{e:#}"),
            Msg::Chosen(Ok(Some(files))) => {
                if files.iter().any(|(_, image)| !image) {
                    self.status = "📎 attached: files other than images go to your OneDrive, shared with your organization · Backspace (empty box) removes".into();
                }
                self.attachments.extend(files);
            }
            Msg::Chosen(Ok(None)) => {}
            Msg::Chosen(Err(e)) => self.status = format!("{e:#}"),
            Msg::Created(old, new) => {
                let title = self.fresh.remove(&old).map(|f| f.title).unwrap_or_default();
                self.fresh.insert(new.clone(), Fresh { members: None, creating: true, title });
                let c = self.fresh_conv(&new);
                if let (Some(slot), Some(c)) = (self.convs.iter_mut().find(|c| c.id == old), c) {
                    *slot = c;
                }
                if let Some(h) = self.history.remove(&old) {
                    self.history.insert(new.clone(), h);
                }
                if self.open.as_deref() == Some(old.as_str()) {
                    self.open = Some(new.clone());
                }
                self.select_id(Some(&new));
            }
            Msg::Push(down) => self.push_down = down,
            Msg::Typing((conv, who, still)) => {
                if who == self.me {
                    return;
                }
                let at = self.typing.entry(conv).or_default();
                if still {
                    at.insert(who, std::time::Instant::now());
                    // draw again once it has run out
                    let tx = self.tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(TYPING_FOR + Duration::from_millis(100)).await;
                        let _ = tx.send(Msg::Redraw);
                    });
                } else {
                    at.remove(&who);
                }
            }
            Msg::Redraw => {}
            Msg::GroupChanged(id) => {
                self.info.remove(&id);
                self.load_info(&id);
                self.load_convs();
            }
            Msg::Left(id) => {
                self.convs.retain(|c| c.id != id);
                if self.open.as_deref() == Some(id.as_str()) {
                    self.open = None;
                    self.focus = Focus::List;
                    self.clear_input();
                }
                self.status = "you left the group".into();
            }
            Msg::People(q, res) => {
                self.people_asking = None;
                let found = res.unwrap_or_default();
                for (m, n) in &found {
                    if self.names.get(m).is_none() {
                        self.names.insert(m.clone(), n.clone());
                    }
                }
                self.people_found.insert(q, found);
                // the query moved on while this one was asked
                self.search_people();
            }
            Msg::Shared(conv, items) => self.shared_loaded(conv, items),
            Msg::Card(mri, profile, presence) => {
                self.cards.insert(mri, Some((profile, presence)));
            }
            Msg::Presences(found) => {
                self.presences.extend(found);
            }
            Msg::ReloadSaved => self.load_saved(),
            Msg::Reminders(res) => self.on_reminders(res),
            Msg::Calls(res) => self.calls_loaded(res),
            Msg::ServerSearch(q, scope, from, res) => self.server_found(q, scope, from, res),
            Msg::Agenda(from, to, res) => self.agenda_loaded(from, to, res),
            Msg::AgendaReload(from, to) => self.load_agenda(from, to),
            Msg::Private(conv, res) => self.private_done(conv, res),
            Msg::Rewritten(res) => self.rewritten(res),
            Msg::ReloadReminders => self.load_reminders(),
            Msg::Saved(res) => {
                self.saved_loading = false;
                match res {
                    Ok((refs, msgs)) => {
                        self.saved_ids = refs.iter().map(|r| r.message_id.clone()).collect();
                        self.saved = refs;
                        self.saved_msgs.extend(msgs);
                        self.apply_saved_pending();
                        self.sort_saved();
                        self.saved_msgs.retain(|id, _| self.saved_ids.contains(id));
                    }
                    Err(e) => self.status = format!("could not load saved messages: {e:#}"),
                }
                if std::mem::take(&mut self.saved_reload) {
                    self.load_saved();
                }
            }
            Msg::SaveFailed(id) => {
                self.saved_pending.remove(&id);
                self.load_saved();
            }
            Msg::Synced(Ok(events)) => {
                self.on_events(events);
                // edits, deletions and reactions come as sync events: the
                // open conversation needs no reloads
                // by time, not ticks: with push, ticks come when things happen
                self.agenda_tick();
                self.talkback_tick();
                if self.last_presence.elapsed() >= Duration::from_secs(60) {
                    self.last_presence = std::time::Instant::now();
                    self.load_presences(true);
                }
                if self.last_refresh.elapsed() >= Duration::from_secs(30) {
                    self.last_refresh = std::time::Instant::now();
                    match self.open.clone() {
                        Some(id) if id == SAVED_ID => self.load_saved(),
                        Some(id) if id == REMINDERS_ID => self.load_reminders(),
                        // presence changes: refresh the header now and then
                        Some(id) => self.load_info(&id),
                        None => {}
                    }
                }
            }
            Msg::Synced(Err(e)) => self.status = format!("sync failed, retrying: {e:#}"),
            Msg::Sent { conv, cmid, result } => {
                if let Err(e) = result {
                    if let Some(f) = self.fresh.get_mut(&conv) {
                        f.creating = false;
                    }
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
            Msg::ChangeFailed { conv, old, error } => {
                self.status = error;
                if let Some(h) = self.history.get_mut(&conv) {
                    merge(h, vec![*old]);
                }
            }
            Msg::Names(mut n) => {
                // nicknames set while they were looked up stay
                n.set_nicks(self.names.nicks().clone());
                self.names = n;
                self.names_pending = false;
                let queued: Vec<String> = self.names_queued.drain().collect();
                self.resolve_mris(queued);
            }
        }
    }

    fn on_events(&mut self, events: Vec<Event>) {
        if self.status.starts_with("sync failed") {
            self.status.clear();
        }
        let mut new_people = false;
        let mut mentioned: Vec<String> = Vec::new();
        for ev in events {
            let conversation = ev.conversation().clone();
            let id = conversation.id.clone();
            self.fresh.remove(&id);
            match self.convs.iter_mut().find(|c| c.id == id) {
                Some(c) => *c = conversation.clone(),
                None => {
                    new_people |= conversation.other_member(&self.me).is_some();
                    self.convs.push(conversation.clone());
                }
            }
            match ev {
                Event::NewMessage { message, .. } => {
                    if let (Some(t), Some(from)) = (self.typing.get_mut(&id), message.sender_mri()) {
                        t.remove(from);
                    }
                    if let Some(h) = self.history.get_mut(&id) {
                        merge(h, vec![message.clone()]);
                    }
                    mentioned.extend(people_in(std::slice::from_ref(&message)));
                    self.on_call_event(&conversation, &message);
                    // thread and call events are lines, not news
                    if message.sender_mri() == Some(self.me.as_str()) || !message.is_chat() {
                        continue;
                    }
                    if self.open.as_deref() == Some(id.as_str()) {
                        self.mark_read(&id, &message);
                    } else {
                        self.unread.insert(id.clone());
                        let at_me = message.mentions(&self.me);
                        if at_me {
                            self.mentioned.insert(id.clone());
                        }
                        // what arrived while closed (catch-up) is unread, not news;
                        // a muted chat only for an @ to you
                        if self.notify && message.sort_key().0 >= self.started_ms && (at_me || !conversation.is_muted()) {
                            let title = self.title(&conversation);
                            let title = if at_me { format!("@ {title}") } else { title };
                            let who = message.imdisplayname.clone().unwrap_or_default();
                            desktop_notify(&title, &who, &message.preview());
                        }
                    }
                }
                Event::Changed { message, .. } => {
                    // edited, deleted or reacted to: the new state replaces
                    // the old one wherever it is shown
                    if let Some(h) = self.history.get_mut(&id) {
                        merge(h, vec![message.clone()]);
                    }
                    if let Some(mid) = message.id.as_ref().filter(|m| self.saved_msgs.contains_key(*m)) {
                        self.saved_msgs.insert(mid.clone(), message.clone());
                    }
                }
                Event::ReadElsewhere { .. } => {
                    if !conversation.is_unread(&self.me) {
                        self.unread.remove(&id);
                    }
                }
            }
        }
        if !mentioned.is_empty() {
            self.resolve_mris(mentioned);
        }
        self.sort_convs();
        if new_people {
            self.resolve_names();
        }
    }

    // ---------- keys ----------

    fn on_input(&mut self, ev: CtEvent) {
        self.backend
            .last_input_ms
            .store(chrono::Utc::now().timestamp_millis() as u64, std::sync::atomic::Ordering::Relaxed);
        let before = (self.focus == Focus::Input).then(|| self.compose.text().to_vec());
        self.dispatch_input(ev);
        self.signal_typing(before);
    }

    /// Your own "typing…" for the open chat: sent while the draft changes
    /// (at most every `TYPING_EVERY`), cleared when the draft is emptied or
    /// you leave the chat without sending. Not for edits, `/commands` or
    /// chats that do not exist yet.
    fn signal_typing(&mut self, before: Option<Vec<char>>) {
        let here = self
            .open
            .clone()
            .filter(|c| !is_panel(c) && !self.fresh.contains_key(c) && self.editing.is_none() && !self.talkback.on);
        let draft = self.compose.text().iter().find(|c| !c.is_whitespace()).is_some_and(|&c| c != '/');
        let changed = before.is_some_and(|b| b != self.compose.text());
        if let Some((conv, at)) = self.my_typing.clone() {
            let stale = at.elapsed() >= TYPING_FOR;
            if stale || here.as_deref() != Some(conv.as_str()) || !draft {
                self.my_typing = None;
                if !stale {
                    self.send_typing(conv, false);
                }
            }
        }
        let (Some(conv), true, true) = (here, draft, changed) else { return };
        if self.my_typing.as_ref().is_some_and(|(_, at)| at.elapsed() < TYPING_EVERY) {
            return;
        }
        self.my_typing = Some((conv.clone(), std::time::Instant::now()));
        self.send_typing(conv, true);
    }

    fn send_typing(&self, conv: String, still: bool) {
        let (b, name) = (self.backend.clone(), self.display_name.clone());
        tokio::spawn(async move {
            if let Ok(client) = b.client().await {
                let _ = client.typing(&conv, &name, still).await;
            }
        });
    }

    fn dispatch_input(&mut self, ev: CtEvent) {
        match ev {
            CtEvent::Key(k) if k.kind == KeyEventKind::Press => self.on_key(k),
            CtEvent::Mouse(m) => self.on_mouse(m),
            CtEvent::Paste(text) if self.focus == Focus::Input => {
                // dropped image files paste their paths: attach them
                if self.editing.is_none() {
                    if let Some(paths) = crate::util::pasted_files(&text) {
                        if paths.iter().any(|(_, image)| !image) {
                            self.status = "📎 attached: files other than images go to your OneDrive, shared with your organization · Backspace (empty box) removes".into();
                        }
                        self.attachments.extend(paths);
                        return;
                    }
                }
                self.compose.paste(&text);
            }
            _ => {}
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        self.status.clear();
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') && self.focus == Focus::Input && self.compose.selection().is_some() {
            self.copy_selection(false);
            return;
        }
        if ctrl && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if self.chat_menu.is_some() {
            return self.key_chat_menu(k);
        }
        if self.card.is_some() {
            return self.key_card(k);
        }
        if self.shared.is_some() && !ctrl {
            return self.key_shared(k);
        }
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        // Teams web's Ctrl+Alt+G: go to a chat by name, from anywhere
        if ctrl && alt && matches!(k.code, KeyCode::Char('g' | 'G')) && self.forwarding.is_none() {
            self.focus = Focus::Filter;
            self.filter.clear();
            self.list_state.select(Some(0));
            return;
        }
        // Alt+J: join the call that just started
        if alt && matches!(k.code, KeyCode::Char('j' | 'J')) {
            return self.join_ringing();
        }
        // F3: the agenda (shown and picked, then hidden)
        if k.code == KeyCode::F(3) && self.focus != Focus::Search {
            if self.agenda.hidden {
                self.focus_agenda();
            } else if self.focus == Focus::Agenda {
                self.agenda.hidden = true;
                self.focus = Focus::List;
            } else {
                self.focus_agenda();
            }
            return;
        }
        // F4: the private lines (talkback, summaries, drafts) shown or not
        if k.code == KeyCode::F(4) {
            self.talkback.hidden = !self.talkback.hidden;
            self.status = if self.talkback.hidden { "private lines hidden (F4 shows them)".into() } else { "private lines shown".into() };
            return;
        }
        // Alt+O: the open chat's files and links
        if alt && matches!(k.code, KeyCode::Char('o' | 'O')) {
            return self.open_shared();
        }
        // Alt+P: every pinned message of the open chat
        if alt && matches!(k.code, KeyCode::Char('p' | 'P')) && self.open.as_deref().is_some_and(|c| !is_panel(c)) {
            return self.open_pinned_list();
        }
        // Alt+↑/↓: the chat above or below in the list, from anywhere
        if alt && matches!(k.code, KeyCode::Up | KeyCode::Down) && self.forwarding.is_none() && !matches!(self.focus, Focus::NewChat | Focus::Search | Focus::Members) {
            return self.open_neighbour(if k.code == KeyCode::Up { -1 } else { 1 });
        }
        if ctrl && k.code == KeyCode::Char('g') && self.focus != Focus::Members {
            return self.open_members();
        }
        if ctrl && k.code == KeyCode::Char('f') && self.focus != Focus::Search {
            return self.open_search();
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
            Focus::Agenda => self.key_agenda(k),
            Focus::NewChat => self.key_new_chat(k),
            Focus::Search => self.key_search(k),
            Focus::Members => self.key_members(k),
        }
    }

    /// The chat (or Saved, Reminders) `delta` rows from the open one in
    /// the list, section headers skipped; opened.
    fn open_neighbour(&mut self, delta: isize) {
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

    fn move_selection(&mut self, delta: isize) {
        let len = self.rows().len();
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

    /// The @ being typed before the cursor: (its index, what follows it).
    /// Up to three words, so full names can be typed.
    fn mention_query(&self) -> Option<(usize, String)> {
        let t = self.compose.text();
        let cursor = self.compose.cursor;
        let mut i = cursor;
        let mut spaces = 0;
        while i > 0 {
            let c = t[i - 1];
            if self.compose.d.marks[i - 1].mention > 0 {
                return None;
            }
            if c == '@' {
                let at = i - 1;
                let starts_word = at == 0 || t[at - 1].is_whitespace() || "([".contains(t[at - 1]);
                let q: String = t[i..cursor].iter().collect();
                return (starts_word && !q.is_empty() && !q.starts_with(' ') && self.mention_closed != Some(at)).then_some((at, q));
            }
            if c == '\n' || c == '`' || c == ttuyrmsh_core::draft::CELL {
                return None;
            }
            if c == ' ' {
                spaces += 1;
                if spaces > 2 {
                    return None;
                }
            }
            i -= 1;
        }
        None
    }

    /// People for the @ being typed: this chat's members first, then
    /// everyone else whose name is known; every typed word starts a word
    /// of the name (accents and case ignored).
    fn mention_matches(&self) -> Vec<html::Mention> {
        let Some((_, q)) = self.mention_query() else { return Vec::new() };
        // @#tag: the tagged people in this chat, at once
        if let Some(tag) = q.strip_prefix('#') {
            return self.tag_mentions(&fold(tag));
        }
        let words: Vec<String> = fold(&q).split_whitespace().map(str::to_string).collect();
        let fits = |name: &str| {
            let name_words: Vec<String> = fold(name).split_whitespace().map(str::to_string).collect();
            words.iter().all(|w| name_words.iter().any(|n| n.starts_with(w.as_str())))
        };
        let open = self.open.as_deref().unwrap_or("");
        let mut members: Vec<String> = self.info.get(open).map(|i| i.thread.members.clone()).unwrap_or_default();
        members.extend(self.conv(open).and_then(|c| c.other_member(&self.me)));
        // who is outside the chat (a contact card) is known only once its
        // members are; your notes have no one else
        let known = open == ttuyrmsh_core::chatsvc::NOTES_ID || !members.is_empty();
        let mut out: Vec<html::Mention> = Vec::new();
        // a nickname finds them too; the mention carries their own name
        let mut add = |mri: &str, name: &str| {
            let nick = self.names.nick(mri);
            if mri != self.me && !name.is_empty() && (fits(name) || nick.is_some_and(&fits)) && !out.iter().any(|m| m.mri == mri) {
                let contact = known && !members.iter().any(|m| m == mri);
                out.push(html::Mention { name: name.to_string(), mri: mri.to_string(), contact });
            }
        };
        for m in &members {
            if let Some(n) = self.names.real(m) {
                add(m, n);
            }
        }
        let mut others: Vec<(&str, &str)> = self.names.iter().filter(|(m, _)| m.starts_with("8:orgid:")).collect();
        others.sort_by_key(|(_, n)| fold(n));
        for (m, n) in others {
            add(m, n);
        }
        // then the organization, best match first: the answer for this
        // query, else for the longest one before it while it comes
        let fq = fold(q.trim());
        let found = self
            .people_found
            .iter()
            .filter(|(k, _)| fq.starts_with(k.as_str()))
            .max_by_key(|(k, _)| k.len())
            .map(|(_, v)| v);
        for (m, n) in found.into_iter().flatten() {
            add(m, n);
        }
        out.truncate(6);
        out
    }

    /// Asks the organization for the @ being typed (2+ letters), one
    /// question at a time; answers are kept per query.
    fn search_people(&mut self) {
        let q = match (&self.new_chat, &self.members) {
            (Some(n), _) if self.focus == Focus::NewChat => n.query.clone(),
            (_, Some(Members { mode: MembersMode::Add(q, _), .. })) if self.focus == Focus::Members => q.clone(),
            _ => match self.mention_query() {
                Some((_, q)) if !q.starts_with('#') => q,
                _ => return,
            },
        };
        let fq = fold(q.trim());
        if fq.chars().count() < 2 || self.people_found.contains_key(&fq) || self.people_asking.is_some() {
            return;
        }
        self.people_asking = Some(fq.clone());
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        let query = q.trim().to_string();
        tokio::spawn(async move {
            let res = async {
                let s = b.session.lock().await.clone();
                let found = ttuyrmsh_core::profiles::search(&b.http, &s, &query).await?;
                Ok(found.into_iter().filter_map(|p| Some((p.mri, p.display_name?))).collect())
            }
            .await;
            let _ = tx.send(Msg::People(fq, res));
        });
    }

    /// People for the new chat box: known names, then the organization's
    /// answer; not you, not who is picked already.
    fn new_chat_matches(&self) -> Vec<(String, String)> {
        let Some(n) = &self.new_chat else { return Vec::new() };
        let picked: Vec<String> = n.picked.iter().map(|(m, _)| m.clone()).collect();
        self.people_matches(&n.query, &picked)
    }

    /// People whose name has every typed word as a word start: known names,
    /// then the organization's answer; not you, not `skip`.
    fn people_matches(&self, query: &str, skip: &[String]) -> Vec<(String, String)> {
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

    fn key_new_chat(&mut self, k: KeyEvent) {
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

    /// Who is typing in the chat now (MRIs, sorted).
    fn typing_now(&self, conv: &str) -> Vec<String> {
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
    fn typing_line(&self, conv: &str) -> Option<String> {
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

    /// The people panel of the open group chat.
    fn open_members(&mut self) {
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
    fn ask_presence(&mut self, mris: Vec<String>) {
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
    fn member_rows(&self, conv: &str) -> Vec<MemberRow> {
        let mut people: Vec<String> = self.info.get(conv).map(|i| i.thread.members.clone()).unwrap_or_default();
        people.sort_by_key(|m| (*m != self.me, fold(self.names.get(m).unwrap_or("~"))));
        let mut rows = vec![MemberRow::Rename, MemberRow::Add];
        rows.extend(people.into_iter().map(MemberRow::Person));
        rows.push(MemberRow::Leave);
        rows
    }

    fn close_members(&mut self) {
        self.members = None;
        self.focus = if self.open.is_some() { Focus::Input } else { Focus::List };
    }

    fn key_members(&mut self, k: KeyEvent) {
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
    fn member_action(&mut self, conv: &str, sel: usize, row: Option<MemberRow>, confirmed: bool, remove: bool) {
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
    fn draw_members(&mut self, f: &mut Frame, over: Rect) {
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

    fn key_search(&mut self, k: KeyEvent) {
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
    fn search_server(&mut self) {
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
    fn server_found(&mut self, q: String, scope: Option<String>, from: u32, res: Result<ttuyrmsh_core::search::Found>) {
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
    fn open_search_result(&mut self) {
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
    fn draw_search(&mut self, f: &mut Frame, area: Rect) {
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

    /// A chat made here, as the list shows it until the service has it.
    fn fresh_conv(&self, id: &str) -> Option<Conversation> {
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
    fn start_new_chat(&mut self) {
        let Some(n) = self.new_chat.take() else { return };
        for (m, name) in &n.picked {
            if self.names.get(m).is_none() {
                self.names.insert(m.clone(), name.clone());
            }
        }
        let id = if let [(mri, _)] = n.picked.as_slice() {
            let id = ttuyrmsh_core::chatsvc::one_on_one_id(&self.me, mri);
            if self.conv(&id).is_none() {
                self.fresh.insert(id.clone(), Fresh { members: None, creating: false, title: String::new() });
            }
            id
        } else {
            let id = format!("new:group:{}", chrono::Utc::now().timestamp_millis());
            let title = n.picked.iter().map(|(_, name)| name.split_whitespace().next().unwrap_or(name).to_string()).collect::<Vec<_>>().join(", ");
            let members = n.picked.iter().map(|(m, _)| m.clone()).collect();
            self.fresh.insert(id.clone(), Fresh { members: Some(members), creating: false, title });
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

    /// Enter on a suggestion: "@Name " in place of what was typed.
    fn pick_mention(&mut self) {
        let found = self.mention_matches();
        let (Some((at, _)), false) = (self.mention_query(), found.is_empty()) else { return };
        let p = found[self.mention_sel % found.len()].clone();
        self.mention_sel = 0;
        if let Some(tag) = p.mri.strip_prefix('#') {
            let people = self.tagged_here(tag);
            let mut at = at;
            for (mri, name) in people {
                self.compose.put_mention(at, html::Mention { name, mri, contact: false });
                at = self.compose.cursor;
            }
            return;
        }
        self.compose.put_mention(at, p);
    }

    /// Ctrl+C / Ctrl+X on a selection in the message box.
    fn copy_selection(&mut self, cut: bool) {
        let Some((a, b)) = self.compose.selection() else { return };
        let text: String = self.compose.text()[a..b].iter().map(|&c| if c == ttuyrmsh_core::draft::CELL { '\t' } else { c }).collect();
        self.status = match copy_to_clipboard(&text) {
            Ok(_) if cut => format!("cut {} characters", b - a),
            Ok(_) => format!("copied {} characters", b - a),
            Err(e) => format!("copy failed: {e:#}"),
        };
        if cut {
            self.compose.checkpoint(composer::Edit::None);
            self.compose.take_selection();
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
            .map(|h| self.with_privates(self.open.as_deref().unwrap_or(""), h).iter().filter(|m| bubbles::shown(m, &self.me)).map(bubbles::key).collect())
            .unwrap_or_default()
    }

    /// Who reacted to message `key` (only with `only` when given), in the
    /// status line, as Teams shows it over a reaction.
    fn who_reacted(&mut self, key: &str, only: Option<&str>) {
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

    /// Ctrl+F or the 🔍 in a chat's header: the search panel; the last
    /// results again after opening one of them.
    fn open_search(&mut self) {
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

    fn key_messages(&mut self, k: KeyEvent) {
        // a private line: nothing reaches Teams from it
        if let Some(m) = self.selected_private() {
            return self.key_private(k, m);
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
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if self.shared.is_some() && inside(self.chat_area) => {
                self.scroll_shared(m.kind == MouseEventKind::ScrollUp);
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if inside(self.agenda.area) => {
                self.scroll_agenda(m.kind == MouseEventKind::ScrollUp);
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = m.kind == MouseEventKind::ScrollUp;
                if inside(self.list_area) {
                    self.move_selection(if up { -3 } else { 3 });
                } else if inside(self.chat_area) && self.open.as_deref() == Some(REMINDERS_ID) {
                    self.scroll_reminders(up);
                } else if inside(self.chat_area) && self.open.as_deref() == Some(calls::CALLS_ID) {
                    self.scroll_calls(up);
                } else if inside(self.chat_area) && self.open.as_deref() == Some(SAVED_ID) {
                    let last = self.saved.len().saturating_sub(1);
                    self.saved_sel = if up { self.saved_sel.saturating_sub(1) } else { (self.saved_sel + 1).min(last) };
                } else if inside(self.chat_area) {
                    self.scroll = if up { self.scroll + 3 } else { self.scroll.saturating_sub(3) };
                }
            }
            MouseEventKind::Down(MouseButton::Left | MouseButton::Right) if self.chat_menu.is_some() => {
                self.click_chat_menu(x, y);
            }
            MouseEventKind::Down(MouseButton::Left | MouseButton::Right) if self.card.is_some() => {
                self.click_card(x, y);
            }
            MouseEventKind::Down(MouseButton::Left) if self.shared.is_some() && !inside(self.list_area) => {
                self.click_shared(x, y);
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.status.clear();
                self.drag = None;
                self.input_drag = false;
                if self.focus == Focus::Members && !inside(self.members_area) {
                    // a click outside closes the panel
                    self.close_members();
                    if self.people_button.is_some_and(inside) {
                        return;
                    }
                }
                if self.focus == Focus::Members {
                    if let Some(&(_, i)) = self.members_hits.iter().find(|(ry, _)| *ry == y) {
                        let conv = self.members.as_ref().map(|m| m.conv.clone()).unwrap_or_default();
                        let rows = self.member_rows(&conv);
                        if let Some(st) = self.members.as_mut() {
                            st.mode = MembersMode::Browse;
                            st.sel = i;
                            st.armed = None;
                        }
                        // a click picks; on someone it only selects (Enter chats, Del removes)
                        if !matches!(rows.get(i), Some(MemberRow::Person(_)) | Some(MemberRow::Leave)) {
                            self.member_action(&conv, i, rows.get(i).cloned(), false, false);
                        }
                    }
                    return;
                }
                if self.people_button.is_some_and(inside) {
                    return self.open_members();
                }
                if self.search_button.is_some_and(inside) {
                    return self.open_search();
                }
                if self.shared_button.is_some_and(inside) {
                    return self.open_shared();
                }
                if self.status_button.is_some_and(inside) {
                    return self.open_status_menu();
                }
                if let (Some(b), Some(id)) = (self.more_button.filter(|b| inside(*b)), self.open.clone()) {
                    return self.open_chat_menu(id, b.x.saturating_sub(16), b.bottom());
                }
                if self.jump_button.is_some_and(inside) {
                    self.scroll = 0;
                    self.new_below = 0;
                    return;
                }
                if inside(self.agenda.area) {
                    self.click_agenda(y);
                } else if inside(self.list_area) {
                    self.click_list(x, y);
                } else if self.click_pin_bar(x, y) {
                } else if self.join_button.is_some_and(inside) {
                    self.open_in_browser();
                } else if self.open.as_deref() == Some(REMINDERS_ID) && inside(self.chat_area) {
                    self.click_reminders(x, y);
                } else if self.open.as_deref() == Some(calls::CALLS_ID) && inside(self.chat_area) {
                    self.click_calls(y);
                } else if self.open.as_deref() == Some(SAVED_ID) && inside(self.chat_area) {
                    if let Some(&(_, _, n)) = self.saved_hits.iter().find(|(y0, y1, _)| (*y0..=*y1).contains(&y)) {
                        self.saved_sel = n;
                        self.focus = Focus::Messages;
                        self.open_saved_message(n);
                    }
                } else if self.click_box(x, y) {
                } else if inside(self.chat_area) {
                    self.drag = Some(((x, y), (x, y)));
                }
            }
            // on a reaction chip: who reacted (the left button toggles it)
            // on a chat in the list: its menu
            MouseEventKind::Down(MouseButton::Right) if inside(self.list_area) && self.forwarding.is_none() => {
                if let Some(index) = self.list_row_at(y) {
                    self.list_state.select(Some(index));
                    if let Some(id) = self.selected_id().filter(|id| !is_panel(id)) {
                        self.open_chat_menu(id, x, y + 1);
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                let hit = self.hits.iter().rev().find(|h| h.y == y && (h.x0..h.x1).contains(&x)).map(|h| h.target.clone());
                if let Some(bubbles::Target::React { msg, key }) = hit {
                    self.who_reacted(&msg, Some(&key));
                }
            }
            MouseEventKind::Drag(MouseButton::Left) if self.input_drag => self.drag_box(x, y),
            MouseEventKind::Up(MouseButton::Left) if self.input_drag => {
                self.input_drag = false;
                if self.compose.selection().is_none() {
                    self.compose.anchor = None;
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

    /// The list row at screen row `y`.
    fn list_row_at(&self, y: u16) -> Option<usize> {
        let chips = self.forwarding.is_none() as u16;
        let row = y.checked_sub(self.list_area.y + 1 + chips)?;
        let index = self.list_state.offset() + row as usize;
        (index < self.rows().len() && row + 2 + chips <= self.list_area.height).then_some(index)
    }

    fn click_list(&mut self, x: u16, y: u16) {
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
            T::Message(k) | T::Reply(k) | T::Edit(k) | T::More(k) | T::ReactMenu(k) => k.clone(),
            T::React { msg, .. } => msg.clone(),
            T::Link(url) if self.picking.is_none() => return self.open_link(url.clone()),
            T::Image(url) if self.picking.is_none() => return self.open_image(url.clone()),
            T::Download { url, name } if self.picking.is_none() => return self.download_file(url.clone(), name.clone()),
            T::Quoted(id) if self.picking.is_none() => return self.go_to_quoted(id.clone()),
            T::Person(mri) if self.picking.is_none() => return self.open_card(mri.clone(), x, y + 1),
            T::Link(_) | T::Image(_) | T::Download { .. } | T::Quoted(_) | T::Person(_) | T::Bar(_) => return,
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
            T::Link(_) | T::Image(_) | T::Download { .. } | T::Quoted(_) | T::Person(_) | T::Bar(_) => {}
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
        self.forward_these(conv, vec![m]);
    }

    fn forward_these(&mut self, conv: String, messages: Vec<Message>) {
        let n = messages.len();
        self.forwarding = Some((conv, messages));
        self.selected_msg = None;
        self.focus = Focus::List;
        let what = if n == 1 { "forward".to_string() } else { format!("forward {n} messages") };
        self.status = format!("{what}: pick the target chat and press Enter (/ filters, Esc cancels)");
    }

    /// "Forward several messages": boxes by the messages, Space picks.
    fn start_picking(&mut self) {
        let Some(k) = self.selected_msg.clone() else { return };
        self.picking = Some(std::iter::once(k).collect());
        self.history_open = None;
        self.status.clear();
    }

    fn toggle_pick(&mut self) {
        let Some(k) = self.selected_msg.clone() else { return };
        // a deleted message or an event cannot go
        let can = self.selected_message().is_some_and(|m| !m.is_removed() && m.is_chat());
        let Some(p) = self.picking.as_mut() else { return };
        if !p.remove(&k) && can {
            p.insert(k);
        }
    }

    /// Keys while picking messages to forward.
    fn key_picking(&mut self, k: KeyEvent) {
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
    fn copy_link(&mut self) {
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

    fn cancel_forward(&mut self) {
        self.forwarding = None;
        self.status = "forward cancelled".into();
        self.focus = Focus::Input;
    }

    /// The selected message and its server id (not a local echo).
    fn selected_on_server(&mut self) -> Option<(String, Message, String)> {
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
    fn pin_selected(&mut self) {
        let Some((conv, _, id)) = self.selected_on_server() else { return };
        let pin = !self.info.get(&conv).is_some_and(|i| i.thread.pinned.contains(&id));
        self.set_pin(conv, id, pin);
    }

    /// Pins message `id` for everyone, or unpins it.
    fn set_pin(&mut self, conv: String, id: String, pin: bool) {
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
    fn remind_selected(&mut self, n: u8) {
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
    fn mark_unread(&mut self) {
        let Some((conv, m, _)) = self.selected_on_server() else { return };
        self.selected_msg = None;
        self.focus = Focus::List;
        self.mark_unread_from(conv, m);
    }

    /// Unread from message `m` on, here at once and on the server.
    fn mark_unread_from(&mut self, conv: String, m: Message) {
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

    fn forward_to_selected(&mut self) {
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
                        .forward_many(&source, batch, std::slice::from_ref(&target))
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
        self.jump_button = None;
        self.search_button = None;
        self.more_button = None;
        self.shared_button = None;
        self.draw_list(f, left);
        // the agenda: a pane when wide, a strip above the chat when not
        self.agenda.area = Rect::default();
        let right = if self.agenda.hidden {
            right
        } else if f.area().width >= agenda::WIDE {
            let [chat, pane] = Layout::horizontal([Constraint::Min(20), Constraint::Length(agenda::PANE_WIDTH)]).areas(right);
            self.draw_agenda(f, pane);
            chat
        } else if let Some(strip) = self.agenda_strip() {
            let [top, chat] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(right);
            f.render_widget(Paragraph::new(strip), top);
            chat
        } else {
            right
        };
        self.draw_chat(f, right);
        self.draw_shared(f);
        self.draw_status(f, status);
        self.draw_text_selection(f.buffer_mut());
        self.draw_chat_menu(f);
        self.draw_card(f);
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
        let sections = self.sections();
        let dim = Style::new().fg(Color::DarkGray);
        let items: Vec<ListItem> = self
            .rows()
            .into_iter()
            .map(|row| {
                let i = match row {
                    ListRow::Saved => {
                        let count = if self.saved.is_empty() { String::new() } else { self.saved.len().to_string() };
                        // overdue ones (our due dates) before the count, in red
                        let late = self.saved.iter().filter(|r| self.due_of(r).is_some_and(|d| d.0 == ttuyrmsh_core::due::Level::Overdue)).count();
                        let late = if late == 0 { String::new() } else { format!("{late} overdue · ") };
                        return ListItem::new(Line::from(vec![
                            Span::raw("  "),
                            Span::styled("🔖 Saved", Style::new().fg(bubbles::SAVED_FG)),
                            Span::styled(format!("{late:>w$}", w = inner.saturating_sub(10 + count.len())), Style::new().fg(Color::Rgb(235, 110, 110))),
                            Span::styled(count, dim),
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

    fn draw_chat(&mut self, f: &mut Frame, area: Rect) {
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
        self.animating.store(!typing.is_empty(), std::sync::atomic::Ordering::Relaxed);
        let seen = self.seen_label(&id);
        let opts = bubbles::Opts {
            me: &self.me,
            me_name: &self.display_name,
            names: &self.names,
            width,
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

    /// The new chat box: who is picked, the name being typed, and matches.
    fn draw_new_chat(&mut self, f: &mut Frame, area: Rect) {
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
        let mut lines = vec![Line::from(""), Line::from(to), Line::from("")];
        let found = self.new_chat_matches();
        let asking = self.people_asking.is_some();
        if n.query.trim().is_empty() {
            let what = match n.picked.len() {
                0 => "Type a name to find people in your organization.".to_string(),
                1 => "Enter opens your chat with them; add more people for a group.".to_string(),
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
        f.set_cursor_position((x, inner.y + 1));
    }

    /// The people for the @ being typed, in a row above the message box.
    fn draw_suggestions(&mut self, f: &mut Frame, area: Rect) {
        if area.height == 0 {
            return;
        }
        let found = self.mention_matches();
        if !found.is_empty() {
            let sel = self.mention_sel % found.len();
            let mut spans = vec![Span::styled(" @ ", Style::new().fg(Color::Rgb(250, 180, 80)).add_modifier(Modifier::BOLD))];
            for (i, p) in found.iter().enumerate() {
                let st = if i == sel {
                    Style::new().bg(Color::Rgb(70, 80, 120)).fg(Color::White).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().bg(Color::Rgb(36, 40, 48)).fg(Color::Rgb(190, 195, 210))
                };
                let card = if p.contact { "🪪 " } else { "" };
                spans.push(Span::styled(format!(" {card}{} ", p.name), st));
                spans.push(Span::raw(" "));
            }
            f.render_widget(Paragraph::new(Line::from(spans)), area);
        }
    }

    /// The saved messages, as cards: who, where and when, then the start
    /// of the message.
    /// Teams' pinned bar: 📌 who · the text · when, and "1/3" when there
    /// are more (a click there shows the next one).
    /// A pinned message's author, text and time, as far as they are known.
    fn pinned_summary(&self, conv: &str, mid: &str) -> (String, String, String) {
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

    fn draw_pin_bar(&mut self, f: &mut Frame, area: Rect, conv: &str, n: usize) {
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
    fn go_to_quoted(&mut self, id: String) {
        let Some(conv) = self.open.clone() else { return };
        self.focus = Focus::Messages;
        self.jump_to = Some((conv, id, 0));
        self.try_jump();
    }

    /// A click on the pinned bar: the next one, or to the message.
    fn click_pin_bar(&mut self, x: u16, y: u16) -> bool {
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

    fn draw_saved(&mut self, f: &mut Frame, area: Rect) {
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

    fn key_saved(&mut self, k: KeyEvent) {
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
    fn open_saved_message(&mut self, n: usize) {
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

    fn unsave_card(&mut self, n: usize) {
        let Some(r) = self.saved.get(n).cloned() else { return };
        self.saved_pending.insert(r.message_id.clone(), (false, None, std::time::Instant::now()));
        self.apply_saved_pending();
        self.set_saved_remote(r.conversation, r.message_id, false);
    }

    /// Lays the saves and un-saves the server doesn't show yet over the
    /// list, so the star, the cards and the count follow at once. Entries
    /// leave once the server agrees, or after a minute.
    fn apply_saved_pending(&mut self) {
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
    fn toggle_save(&mut self) {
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

    fn set_saved_remote(&mut self, conv: String, id: String, save: bool) {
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

    /// Two header lines and the columns of its buttons: people (groups
    /// and meetings), join (meetings).
    fn header_lines(&self, c: &Conversation, title: &str, width: usize) -> (Vec<Line<'static>>, HeaderButtons) {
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
                let p = info.and_then(|i| i.presence.as_ref());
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

    fn draw_status(&self, f: &mut Frame, area: Rect) {
        let (text, style) = if !self.status.is_empty() {
            (self.status.clone(), Style::new().fg(Color::Yellow))
        } else {
            let hints = match self.focus {
                _ if self.forwarding.is_some() && self.focus != Focus::Input => {
                    "FORWARD · ↑↓ pick the chat · / filter · Enter send there · Esc cancel"
                }
                Focus::List => "↑↓/jk move · Enter open · / filter (Ctrl+Alt+G anywhere) · Alt+↑↓ previous/next chat · f unread/chats/meetings · m chat menu (or right-click) · s your status · Alt+J join a call that started · n new chat · o meeting/web · r reload · z compact · q quit",
                Focus::Filter => "type to filter (a nickname or the real name) · #tag your tags · Enter open · Esc clear",
                Focus::Members => "↑↓ pick · Enter rename / add / chat with them / leave · Delete or x remove someone (twice) · n nickname · # tags (only here) · Esc close",
                Focus::Search => "type words · ↑↓ pick · Enter open the chat at that message · Ctrl+F (later) back to these results · Esc close",
                Focus::NewChat => "type a name · ↑↓ pick · Enter/Tab add · Enter (nothing typed) open the chat · Backspace remove · Esc cancel",
                Focus::Input if !self.mention_matches().is_empty() => "@ mention · Tab/↑↓ pick · Enter insert · Esc close · 🪪 not in this chat: sends their contact card",
                Focus::Input if self.editing.is_some() && self.formatting => "Alt+Enter save the edit · Enter new line · Alt+X close the toolbar · Esc cancel the edit",
                Focus::Input if self.editing.is_some() => "Enter save the edit · Alt+Enter new line · Alt+X format · Esc cancel the edit",
                Focus::Input if self.talkback.on => "✦ TALKBACK: Enter asks Claude (never sent to the chat) · /summary [50 | 6h | 3d] · /dir <folder> the project · /new a new conversation · F4 hide private lines · Ctrl+T back to the chat",
                Focus::Input if self.reply_to.is_some() => "Enter send reply · Alt+Enter newline · Esc cancel reply",
                Focus::Input if self.compose.selection().is_some() => "selected: Ctrl+B bold · Alt+I/U/S italic/underline/strike · Ctrl+E code · Alt+C/H color/highlight · Alt+L/N/Q list/numbered/quote · Alt+K link · Ctrl+C copy · Ctrl+X cut · typing replaces · Esc unselect",
                Focus::Input if self.formatting => "Enter new line · Alt+Enter send · Ctrl+B bold · Alt+I/U/S italic/underline/strike · Ctrl+E code · Alt+L/N/Q list/numbered/quote · Tab indent · Alt+K link · Alt+C/H color/highlight · Alt+T table · Alt+M more · Alt+X close · Ctrl+Z/Y undo",
                Focus::Input => "Enter send · Alt+Enter new line · Alt+X format · Alt+E emoji · Alt+A attach · Alt+V paste image · Alt+R ✦ rewrite · Ctrl+T ✦ talk to Claude · Ctrl+B bold · Shift+arrows select · Ctrl+Z/Y undo · ↑ messages · Esc chats",
                Focus::Messages if self.open.as_deref() == Some(REMINDERS_ID) => {
                    "↑↓ pick · Enter go to the message · x done · d remove · m or ⋯ menu · 1-5 move · f filter · Esc chats"
                }
                Focus::Agenda => "↑↓ pick · Enter the meeting's chat · j join · a/t/d accept, tentative, decline (A/T/D with a message) · n new meeting · x delete yours · r reload · Esc or Tab chats · F3 hide",
                Focus::Messages if self.open.as_deref() == Some(calls::CALLS_ID) => App::HINT,
                Focus::Messages if self.open.as_deref() == Some(SAVED_ID) => {
                    if self.own.due_edit.is_some() {
                        "due date: today · tomorrow · fri · +3d · 20/12 · 2027-01-10 · empty: none · Enter · Esc"
                    } else {
                        "↑↓ pick · Enter go to the message · t due date (only here) · s un-save · y copy · r refresh · Esc chats"
                    }
                }
                Focus::Messages if self.selected_private().is_some() => "✦ private line, never sent: Enter put a proposed reply in the box · Delete remove · y copy · F4 hide them all · Esc back",
                Focus::Messages if self.picker.is_some() => "type to search · ←↑↓→ pick · Enter react · Backspace · Esc close",
                Focus::Messages if self.picking.is_some() => "FORWARD SEVERAL · ↑↓ move · Space pick · Enter choose the chat · Esc cancel",
                Focus::Messages => "↑↓ select · Enter/r reply · e edit · m or ⋯ more · f forward (F several) · c copy link · y copy text · s save · u unread · d delete · 1-4 or + react · w who reacted (or right-click a reaction) · p pin · Alt+P all pinned · Alt+O files and links · a author's card (or click the name) · h history · Esc back",
            };
            (hints.to_string(), Style::new().fg(Color::DarkGray))
        };
        f.render_widget(Paragraph::new(format!(" {text}")).style(style), area);
        // right side: history backfill progress, then memory (--stats)
        let mut right = area.right();
        if self.stats {
            if let Some((rss, peak)) = crate::util::rss_kib() {
                let s = format!(" RSS {} · peak {} ", crate::util::mib(rss), crate::util::mib(peak));
                let w = (width_of(&s) as u16).min(right - area.x);
                right -= w;
                let r = Rect::new(right, area.y, w, 1);
                f.render_widget(Paragraph::new(s).style(Style::new().fg(Color::Black).bg(Color::Rgb(150, 150, 150))), r);
            }
        }
        if self.push_down.is_some() {
            // polling still works; this only says updates are slower
            let s = " push off · updates every 5 s ";
            let w = (width_of(s) as u16).min(right - area.x);
            right -= w;
            f.render_widget(Paragraph::new(s).style(Style::new().fg(Color::DarkGray)), Rect::new(right, area.y, w, 1));
        }
        if let Some(p) = self.backfill.filter(|p| !p.complete()) {
            let s = format!(" history {}% ", p.percent());
            let w = (width_of(&s) as u16).min(right - area.x);
            right -= w;
            f.render_widget(Paragraph::new(s).style(Style::new().fg(Color::DarkGray)), Rect::new(right, area.y, w, 1));
        }
    }
}

fn width_of(s: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(s)
}

/// One line of `text` around the first of `words` (folded), the words
/// highlighted.
fn snippet_line(text: &str, words: &[String], width: usize, base: Style) -> Line<'static> {
    let flat: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let folded: Vec<char> = flat.iter().map(|c| fold(&c.to_string()).chars().next().unwrap_or(*c)).collect();
    let at_word = |i: usize| i == 0 || !folded[i - 1].is_alphanumeric();
    // where each word starts matching
    let hits: Vec<(usize, usize)> = (0..folded.len())
        .filter(|&i| at_word(i))
        .filter_map(|i| words.iter().find(|w| folded[i..].starts_with(&w.chars().collect::<Vec<_>>())).map(|w| (i, w.chars().count())))
        .collect();
    let start = hits.first().map_or(0, |(i, _)| i.saturating_sub(width / 4));
    let mut spans = vec![Span::styled("  ", base)];
    let mut used = 2;
    let mut i = start;
    if start > 0 {
        spans.push(Span::styled("…", base.fg(Color::DarkGray)));
        used += 1;
    }
    let hl = base.fg(Color::Yellow).add_modifier(Modifier::BOLD);
    while i < flat.len() && used < width {
        let (len, st) = match hits.iter().find(|(h, _)| *h == i) {
            Some((_, n)) => (*n, hl),
            None => (1, base.fg(Color::Rgb(200, 200, 200))),
        };
        let piece: String = flat[i..(i + len).min(flat.len())].iter().collect();
        let w = width_of(&piece);
        if used + w > width {
            break;
        }
        used += w;
        spans.push(Span::styled(piece, st));
        i += len;
    }
    Line::from(spans)
}

/// Lowercase without the accents of Latin letters, for name search.
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// People whose names messages show but do not carry: who wrote what was
/// forwarded, who thread and call events name, and the authors of reply
/// quotes some clients send as "Display Name".
fn people_in(msgs: &[Message]) -> Vec<String> {
    let mut people: Vec<String> = msgs.iter().flat_map(Message::forwarded_senders).filter(|m| !m.is_empty()).collect();
    people.extend(msgs.iter().filter_map(Message::activity).flat_map(|a| a.people()));
    people.extend(msgs.iter().filter_map(|m| {
        let (q, _) = html::split_reply(m.content.as_deref()?)?;
        q.author_mri.filter(|_| bubbles::placeholder_author(&q.author))
    }));
    people
}

/// The people a message mentions, as its mentions are (Teams may split a
/// name into one mention per word: "@Ana @Souza" when edited, each kept).
fn mentions_of(m: &Message) -> Vec<html::Mention> {
    let raw = &m.properties["mentions"];
    use serde_json::Value;
    let list: Vec<Value> = match raw {
        Value::String(t) => serde_json::from_str(t).unwrap_or_default(),
        Value::Array(a) => a.clone(),
        _ => Vec::new(),
    };
    let mut out: Vec<html::Mention> = Vec::new();
    for x in list {
        let (Some(mri), Some(name)) = (x["mri"].as_str(), x["displayName"].as_str()) else { continue };
        let contact = x["mentionType"].as_str() == Some("share-contact");
        let p = html::Mention { name: name.to_string(), mri: mri.to_string(), contact };
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Teams' presence colors; out of office is pink whatever else it says.
/// `None`: offline or unknown.
/// A member's role, when it tells them apart: a meeting's organizer, or
/// the thread's role when not everyone has the same (Teams makes everyone
/// in a group chat Admin, so that alone says nothing).
fn member_role(t: &ThreadInfo, mri: &str) -> Option<String> {
    if t.meeting.as_ref().and_then(|m| m.organizer.as_deref()) == Some(mri) {
        return Some("organizer".into());
    }
    let mut roles = t.members.iter().filter_map(|m| t.roles.get(m));
    let first = roles.next()?;
    if roles.all(|r| r == first) {
        return None;
    }
    t.roles.get(mri).map(|r| r.to_lowercase())
}

fn presence_color(p: &Presence) -> Option<Color> {
    if p.out_of_office {
        return Some(Color::Rgb(220, 110, 200));
    }
    match p.availability.as_str() {
        "Available" | "AvailableIdle" => Some(Color::Rgb(90, 190, 90)),
        "Busy" | "BusyIdle" | "DoNotDisturb" => Some(Color::Rgb(220, 80, 80)),
        "Away" | "BeRightBack" => Some(Color::Rgb(230, 180, 60)),
        _ => None,
    }
}

/// (color, label) for a presence, Teams' words.
fn presence_label(p: &Presence) -> (Color, String) {
    let color = presence_color(p).unwrap_or(Color::Rgb(130, 130, 130));
    let label = match (p.availability.as_str(), p.activity.as_str()) {
        (_, "InACall" | "InAConferenceCall") => "In a call",
        (_, "InAMeeting") => "In a meeting",
        (_, "Presenting") => "Presenting",
        (_, "Focusing") => "Focusing",
        ("DoNotDisturb", _) => "Do not disturb",
        ("BeRightBack", _) => "Be right back",
        ("Away", _) => "Away",
        ("Busy" | "BusyIdle", _) => "Busy",
        ("Available" | "AvailableIdle", _) => "Available",
        ("Offline" | "PresenceUnknown" | "", _) => "Offline",
        (other, _) => other,
    };
    (color, label.to_string())
}

/// "Thu 11/12 14:00–15:00" from ISO times.
fn meeting_time(start: Option<&str>, end: Option<&str>) -> Option<String> {
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&chrono::Local));
    let start = parse(start?)?;
    let mut out = start.format("%a %d/%m %H:%M").to_string();
    if let Some(end) = end.and_then(parse) {
        if end.date_naive() == start.date_naive() {
            out.push_str(&end.format("–%H:%M").to_string());
        }
    }
    Some(out)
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

/// Windows Terminal (behind WSL's ConPTY) measures emoji written with
/// U+FE0F as two columns, like ratatui, yet still leaves holes after them
/// and loses the next emoji on the row. Without the U+FE0F the same
/// characters are one column everywhere: draw them that way there.
/// Override: TTUYRMSH_STRIP_VS16=0/1.
fn strip_vs16() -> bool {
    static STRIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *STRIP.get_or_init(|| match std::env::var("TTUYRMSH_STRIP_VS16").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => !narrow_vs16() && std::env::var_os("WT_SESSION").is_some(),
    })
}

/// Drops U+FE0F from the cells that have it, when that makes them one
/// column wide, and paints the column they no longer cover.
fn strip_emoji_vs16(buf: &mut ratatui::buffer::Buffer) {
    use unicode_width::UnicodeWidthStr;
    let area = buf.area;
    for y in area.top()..area.bottom() {
        let mut x = area.left();
        while x < area.right() {
            let cell = &buf[(x, y)];
            let width = cell.symbol().width().max(1) as u16;
            if width > 1 && cell.symbol().contains('\u{fe0f}') {
                let bare: String = cell.symbol().chars().filter(|&c| c != '\u{fe0f}').collect();
                if bare.width() == 1 {
                    let (fg, bg) = (cell.fg, cell.bg);
                    buf[(x, y)].set_symbol(&bare);
                    for k in 1..width {
                        if x + k < area.right() {
                            buf[(x + k, y)].set_symbol(" ").set_fg(fg).set_bg(bg);
                        }
                    }
                }
            }
            x += width;
        }
    }
}

/// On narrow-VS16 terminals the emoji glyph overflows into the next column,
/// which ratatui reserved but never paints (it only resends it when its
/// character changes), leaving a hole in bubbles and chips. Tell ratatui the
/// emoji is 1 column wide and give the next column the emoji's colors: it is
/// then sent as an ordinary cell, with the background.
fn paint_emoji_trailing_cells(buf: &mut ratatui::buffer::Buffer) {
    if strip_vs16() {
        return strip_emoji_vs16(buf);
    }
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
/// The history window's entries: the first text kept, then each change of
/// text (reactions also make versions: those are skipped), and the deletion.
fn history_entries(earlier: &[Message], current: &Message) -> Vec<(String, Vec<(diff::Kind, String)>)> {
    let when = |ms: Option<&str>| -> String {
        ms.and_then(|s| s.parse::<i64>().ok())
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| t.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string())
            .unwrap_or_default()
    };
    let text = |m: &Message| -> String {
        let card = m.card_html();
        let html = card.as_deref().or(m.content.as_deref()).unwrap_or("");
        let body = html::split_reply(html).map_or_else(|| html.to_string(), |(_, rest)| rest);
        html::to_plain(&body).trim().to_string()
    };
    let prop = |m: &Message, k: &str| m.properties.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let mut out: Vec<(String, Vec<(diff::Kind, String)>)> = Vec::new();
    let mut last: Option<String> = None;
    for m in earlier.iter().chain(std::iter::once(current)) {
        if m.is_removed() {
            continue;
        }
        let t = text(m);
        match &last {
            None => {
                let sent = m.time().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
                let label = sent
                    .map(|t| format!("sent {}", t.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M")))
                    .unwrap_or_else(|| "first version kept".into());
                out.push((label, vec![(diff::Kind::Same, t.clone())]));
            }
            Some(prev) if *prev != t => {
                let at = prop(m, "edittime").or_else(|| m.version.clone());
                out.push((format!("edited {}", when(at.as_deref())).trim_end().to_string(), diff::words(prev, &t)));
            }
            Some(_) => continue,
        }
        last = Some(t);
    }
    if current.is_removed() {
        let label = format!("deleted {}", when(prop(current, "deletetime").as_deref())).trim_end().to_string();
        if out.is_empty() {
            out.push((label, vec![(diff::Kind::Same, "(what it said was never seen here)".into())]));
        } else {
            out.push((label, Vec::new()));
        }
    } else if out.len() < 2 {
        out.push(("edited before this client saw it: no earlier text kept".into(), Vec::new()));
    }
    out
}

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


/// Teams' link to a chat message, as its "Copy link" makes it.
fn message_link(conv: &str, id: &str) -> String {
    format!("https://teams.microsoft.com/l/message/{conv}/{id}?context=%7B%22contextType%22%3A%22chat%22%7D")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seen_by_the_others() {
        let h = |v: &[(&str, u64)]| v.iter().map(|(m, x)| (m.to_string(), *x)).collect::<Vec<_>>();
        let me = "8:orgid:me";
        // my own horizon does not count
        assert_eq!(seen_by(&h(&[(me, 100), ("8:orgid:ana", 100)]), me, 100), Some("Seen".into()));
        assert_eq!(seen_by(&h(&[(me, 100), ("8:orgid:ana", 99)]), me, 100), None);
        assert_eq!(seen_by(&h(&[("8:orgid:ana", 150), ("8:orgid:bia", 50), ("8:orgid:caio", 100)]), me, 100), Some("Seen by 2 of 3".into()));
        assert_eq!(seen_by(&[], me, 100), None);
    }

    #[test]
    fn roles_only_when_they_tell_apart() {
        let mut t = ThreadInfo { members: vec!["8:a".into(), "8:b".into()], ..Default::default() };
        t.roles = [("8:a".to_string(), "Admin".to_string()), ("8:b".to_string(), "Admin".to_string())].into();
        assert_eq!(member_role(&t, "8:a"), None);
        t.roles.insert("8:b".into(), "User".into());
        assert_eq!((member_role(&t, "8:a").as_deref(), member_role(&t, "8:b").as_deref()), (Some("admin"), Some("user")));
        t.meeting = Some(ttuyrmsh_core::chatsvc::Meeting { organizer: Some("8:b".into()), ..Default::default() });
        assert_eq!(member_role(&t, "8:b").as_deref(), Some("organizer"));
    }

    #[test]
    fn title_counts_unread() {
        assert_eq!(title_for(0), "\x1b]0;ttuyrmsh\x07");
        assert_eq!(title_for(3), "\x1b]0;(3) ttuyrmsh\x07");
    }

    #[test]
    fn remind_times() {
        use chrono::TimeZone;
        // Monday 10:52:38
        let now = chrono::Local.with_ymd_and_hms(2026, 12, 14, 10, 52, 38).unwrap();
        let at = |n| msgbox::remind_at(n, now).1.format("%a %H:%M:%S").to_string();
        assert_eq!(at(0), "Mon 11:13:00");
        assert_eq!(at(1), "Mon 11:53:00");
        assert_eq!(at(2), "Mon 13:53:00");
        assert_eq!(at(3), "Tue 09:00:00");
        assert_eq!(at(4), "Mon 09:00:00");
        assert_eq!(msgbox::remind_at(4, now).1.format("%d").to_string(), "21");
    }

    fn version(content: &str, props: serde_json::Value) -> Message {
        serde_json::from_value(json!({
            "id": "1700000000000",
            "messagetype": "RichText/Html",
            "content": content,
            "originalarrivaltime": "2026-12-01T12:00:00Z",
            "properties": props,
        }))
        .unwrap()
    }

    #[test]
    fn history_skips_reaction_only_versions() {
        let earlier = [
            version("<p>oi gente</p>", json!({})),
            // a reaction: same text, another version
            version("<p>oi gente</p>", json!({ "emotions": [] })),
            version("<p>olá gente</p>", json!({ "edittime": "1700000100000" })),
        ];
        let current = version("", json!({ "edittime": "1700000100000", "deletetime": "1700000200000" }));
        let e = history_entries(&earlier, &current);
        let labels: Vec<&str> = e.iter().map(|(l, _)| l.split(' ').next().unwrap()).collect();
        assert_eq!(labels, ["sent", "edited", "deleted"]);
        assert_eq!(e[1].1, diff::words("oi gente", "olá gente"));
    }

    #[test]
    fn history_without_earlier_text() {
        let current = version("<p>agora</p>", json!({ "edittime": "1700000100000" }));
        let e = history_entries(&[], &current);
        assert_eq!(e.len(), 2);
        assert!(e[1].0.contains("no earlier text kept"));
    }

    #[test]
    fn diff_lines_fit() {
        let changes = diff::words("um texto bem comprido que vai quebrar", "um texto muito comprido que vai quebrar em várias linhas");
        let lines = bubbles::diff_lines(&changes, 12);
        assert!(lines.len() > 3);
        assert!(lines.iter().all(|l| l.width() <= 12), "{lines:?}");
        let long = bubbles::diff_lines(&[(diff::Kind::Added, "x".repeat(30))], 12);
        assert_eq!(long.len(), 3);
    }
}
