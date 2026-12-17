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
mod schedule;
mod preview;
mod chatlist;
mod conversation;
mod people;
mod search;
mod saved;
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
const POLL_PUSHED: Duration = Duration::from_secs(180);
/// Timed work that needs no network by itself (reminders, scheduled
/// messages, the agenda): checked this often, whatever the sync does.
const CLOCK: Duration = Duration::from_secs(30);
/// The open chat's header (members, topic) again, while push is up.
const INFO_PUSHED: Duration = Duration::from_secs(180);
/// The push endpoint's name in the cache folder.
const ENDPOINT: &str = "endpoint_id";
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
    /// people whose presence is shown, pushed while the connection lives:
    /// (its public path, those subscribed)
    presence: std::sync::Mutex<(Option<String>, HashSet<String>)>,
}

impl Backend {
    /// Presence of `mris` comes by push from now on (and on each new
    /// connection): subscribes the ones not subscribed yet.
    fn follow_presence(self: &Arc<Self>, mris: Vec<String>) {
        let (surl, new): (Option<String>, Vec<String>) = {
            let Ok(mut p) = self.presence.lock() else { return };
            let new = mris.into_iter().filter(|m| p.1.insert(m.clone())).collect();
            (p.0.clone(), new)
        };
        if let (Some(surl), false) = (surl, new.is_empty()) {
            let b = self.clone();
            tokio::spawn(async move {
                let mut s = b.session.lock().await;
                let _ = teams::subscribe_presence(&b.http, &mut s, &ttuyrmsh_core::trouter::endpoint_id(ENDPOINT), &surl, &new).await;
            });
        }
    }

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
    /// every `CLOCK`: reminders, scheduled messages, the agenda
    Clock,
    /// someone is calling us
    Ring(ttuyrmsh_core::trouter::IncomingCall),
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
    /// Claude answered in a frame (chat, frame)
    FrameDone(String, i64, Result<String>),
    /// the message box rewritten by Claude
    Rewritten(Result<String>),
    /// the messages waiting in Teams' scheduled send
    ScheduledList(Result<Vec<ttuyrmsh_core::scheduled::Scheduled>>),
    /// one scheduled or cancelled: what to say
    ScheduleChanged(Result<String>),
    /// an image's preview, made for `cols`×`rows` cells
    Preview { url: String, cols: u16, rows: u16, res: Result<ratatui_image::protocol::Protocol> },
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
    /// "Unread only": `App::rows` leaves its read chats out
    unread_only: bool,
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
    /// the group's name (Tab goes to it and back): named, even one person
    /// makes a group, as in Teams
    topic: String,
    naming: bool,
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
    /// `title` is the name you gave it: the group is made with it
    named: bool,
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
    /// OneDrive, readable by the people in the chat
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
    /// ⏱ Teams' scheduled send
    sched: schedule::Sched,
    /// image previews (--previews)
    previews: preview::Previews,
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

pub async fn run(http: Client, notify: bool, mouse: bool, stats: bool, backfill: bool, previews: Option<&str>) -> Result<()> {
    let mut session = Session::load()?;
    session.ensure_fresh(&http).await?;
    // how the terminal draws images: asked before anything reads keys
    let previews = match previews {
        Some(how) => preview::Previews::start(how == "halfblocks"),
        None => preview::Previews::default(),
    };
    let me = session.me.clone();
    let display_name = session.display_name.clone();
    let backend = Arc::new(Backend {
        http,
        session: Mutex::new(session),
        wake: Notify::new(),
        pushed: std::sync::atomic::AtomicBool::new(false),
        cache: ttuyrmsh_core::cache::open_or_warn(),
        last_input_ms: std::sync::atomic::AtomicU64::new(0),
        presence: std::sync::Mutex::new((None, HashSet::new())),
    });

    let (tx, mut rx) = mpsc::unbounded_channel();

    // the clock: timed checks that must not wait for a (now rare) sync
    {
        let tx = tx.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(CLOCK).await;
                if tx.send(Msg::Clock).is_err() {
                    break;
                }
            }
        });
    }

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
        // at the keyboard or not (a key or click in the last 5 minutes):
        // presence shows you available or away, as Teams does
        let (atx, arx) = tokio::sync::watch::channel(true);
        {
            let b = backend.clone();
            let opened = chrono::Utc::now().timestamp_millis() as u64;
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(15)).await;
                    // no key yet: since it opened
                    let last = b.last_input_ms.load(std::sync::atomic::Ordering::Relaxed).max(opened);
                    let idle = (chrono::Utc::now().timestamp_millis() as u64).saturating_sub(last) >= trouter::IDLE_AFTER.as_millis() as u64;
                    atx.send_if_modified(|a| std::mem::replace(a, !idle) != !idle);
                    if atx.is_closed() {
                        break;
                    }
                }
            });
        }
        tokio::spawn(trouter::keep_up(backend.http.clone(), trouter::endpoint_id(ENDPOINT), tokens, ptx, Some(arx)));
        let backend = backend.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            while let Some(p) = prx.recv().await {
                let sent = match p {
                    Push::Up(surl) => {
                        backend.pushed.store(true, std::sync::atomic::Ordering::Relaxed);
                        backend.wake.notify_one();
                        // a new connection: its presence subscriptions anew
                        let all: Vec<String> = match backend.presence.lock() {
                            Ok(mut p) => {
                                p.0 = Some(surl);
                                std::mem::take(&mut p.1).into_iter().collect()
                            }
                            Err(_) => Vec::new(),
                        };
                        backend.follow_presence(all);
                        // and this connection is one of your devices
                        let b = backend.clone();
                        tokio::spawn(async move {
                            let mut s = b.session.lock().await;
                            let _ = teams::presence_endpoint(&b.http, &mut s, &trouter::endpoint_id(ENDPOINT)).await;
                        });
                        tx.send(Msg::Push(None))
                    }
                    Push::Down(why) => {
                        backend.pushed.store(false, std::sync::atomic::Ordering::Relaxed);
                        tx.send(Msg::Push(Some(why)))
                    }
                    // presence changes: no sync needed
                    Push::Event(body) if teams::presence_push(&body).is_some() => {
                        tx.send(Msg::Presences(teams::presence_push(&body).unwrap_or_default()))
                    }
                    Push::Event(body) if trouter::incoming_call(&body).is_some() => {
                        tx.send(Msg::Ring(trouter::incoming_call(&body).expect("checked")))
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
        sched: Default::default(),
        previews,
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
    app.load_scheduled();
    app.load_convs();
    app.load_saved();
    app.load_reminders();
    app.start_agenda();
    if app.previews.unavailable() {
        app.status = "no image previews: this terminal draws no images (kitty, WezTerm, Ghostty, foot or Konsole do) · --previews=halfblocks draws them with blocks".into();
    }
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
        app.step(msg);
        while let Ok(msg) = rx.try_recv() {
            app.step(msg);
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
    // no longer one of your devices: presence moves on at once
    if app.backend.pushed.load(std::sync::atomic::Ordering::Relaxed) {
        let gone = async {
            let mut s = app.backend.session.lock().await;
            teams::presence_endpoint_gone(&app.backend.http, &mut s, &ttuyrmsh_core::trouter::endpoint_id(ENDPOINT)).await
        };
        let _ = tokio::time::timeout(Duration::from_secs(3), gone).await;
    }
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

    // ---------- state ----------

    fn open_conv(&mut self, id: &str) {
        let id = id.to_string();
        // an edit belongs to its chat: another chat drops it
        if self.editing.take().is_some() {
            self.clear_input();
        }
        if self.open.as_deref() != Some(id.as_str()) {
            self.swap_draft(&id);
            // the box talks to the chat again in another chat, and sends now
            self.talkback.active = None;
            self.sched.at = None;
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
                    self.status = "📎 attached: files other than images go to your OneDrive, readable by the people in the chat · Backspace (empty box) removes".into();
                }
                self.attachments.extend(files);
            }
            Msg::Chosen(Ok(None)) => {}
            Msg::Chosen(Err(e)) => self.status = format!("{e:#}"),
            Msg::Created(old, new) => {
                let title = self.fresh.remove(&old).map(|f| f.title).unwrap_or_default();
                self.fresh.insert(new.clone(), Fresh { members: None, creating: true, title, named: false });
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
                // shown: their changes come by push from now on
                self.backend.follow_presence(found.keys().cloned().collect());
                self.presences.extend(found);
            }
            Msg::ReloadSaved => self.load_saved(),
            Msg::Reminders(res) => self.on_reminders(res),
            Msg::Calls(res) => self.calls_loaded(res),
            Msg::ServerSearch(q, scope, from, res) => self.server_found(q, scope, from, res),
            Msg::Agenda(from, to, res) => self.agenda_loaded(from, to, res),
            Msg::AgendaReload(from, to) => self.load_agenda(from, to),
            Msg::Private(conv, res) => self.private_done(conv, res),
            Msg::FrameDone(conv, id, res) => self.frame_done(conv, id, res),
            Msg::Rewritten(res) => self.rewritten(res),
            Msg::ScheduledList(res) => self.scheduled_loaded(res),
            Msg::ScheduleChanged(res) => self.schedule_changed(res),
            Msg::Preview { url, cols, rows, res } => self.preview_ready(url, cols, rows, res),
            Msg::ReloadReminders => self.load_reminders(),
            Msg::Saved(res) => {
                self.saved_loading = false;
                match res {
                    Ok((refs, msgs)) => self.keeping_pick(|a| {
                        a.saved_ids = refs.iter().map(|r| r.message_id.clone()).collect();
                        a.saved = refs;
                        a.saved_msgs.extend(msgs);
                        a.apply_saved_pending();
                        a.sort_saved();
                        a.saved_msgs.retain(|id, _| a.saved_ids.contains(id));
                    }),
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
                // edits, deletions and reactions come as sync events: the
                // open conversation needs no reloads
                self.on_events(events);
            }
            Msg::Ring(call) => self.on_ring(call),
            Msg::Clock => {
                self.agenda_tick();
                self.talkback_tick();
                self.scheduled_tick();
                let pushed = self.backend.pushed.load(std::sync::atomic::Ordering::Relaxed);
                // with push, presence changes are pushed: only people not asked yet
                if pushed {
                    self.load_presences(false);
                } else if self.last_presence.elapsed() >= Duration::from_secs(60) {
                    self.last_presence = std::time::Instant::now();
                    self.load_presences(true);
                }
                let every = if pushed { INFO_PUSHED } else { Duration::from_secs(30) };
                if self.last_refresh.elapsed() >= every {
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

    fn dispatch_input(&mut self, ev: CtEvent) {
        match ev {
            CtEvent::Key(k) if k.kind == KeyEventKind::Press => self.on_key(k),
            CtEvent::Mouse(m) => self.on_mouse(m),
            CtEvent::Paste(text) if self.focus == Focus::Input => {
                // dropped image files paste their paths: attach them
                if self.editing.is_none() {
                    if let Some(paths) = crate::util::pasted_files(&text) {
                        if paths.iter().any(|(_, image)| !image) {
                            self.status = "📎 attached: files other than images go to your OneDrive, readable by the people in the chat · Backspace (empty box) removes".into();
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

    // ---------- message selection: reply, forward, react ----------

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
                    self.click_agenda(x, y);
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
            MouseEventKind::Down(MouseButton::Right) if inside(self.agenda.area) => self.right_click_agenda(x, y),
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
                Focus::NewChat => "type a name · ↑↓ pick · Enter/Tab add · Tab (nothing to pick) the group's name · Enter (nothing typed) open the chat · Backspace remove · Esc cancel",
                Focus::Input if !self.mention_matches().is_empty() => "@ mention · Tab/↑↓ pick · Enter insert · Esc close · 🪪 not in this chat: sends their contact card",
                Focus::Input if self.editing.is_some() && self.formatting => "Alt+Enter save the edit · Enter new line · Alt+X close the toolbar · Esc cancel the edit",
                Focus::Input if self.editing.is_some() => "Enter save the edit · Alt+Enter new line · Alt+X format · Esc cancel the edit",
                Focus::Input if self.talkback.active.is_some() => "✦ CLAUDE, about the framed messages: Enter asks (never sent to the chat) · ↑ then [ ] on a message pulls the frame's edges · /dir <folder> the project · /new starts over · /end ends it (/end all: all of this chat's) · F4 hide private lines · Esc back to the chat",
                Focus::Input if self.reply_to.is_some() => "Enter send reply · Alt+Enter newline · Esc cancel reply",
                Focus::Input if self.compose.selection().is_some() => "selected: Ctrl+B bold · Alt+I/U/S italic/underline/strike · Ctrl+E code · Alt+C/H color/highlight · Alt+L/N/Q list/numbered/quote · Alt+K link · Ctrl+C copy · Ctrl+X cut · typing replaces · Esc unselect",
                Focus::Input if self.formatting => "Enter new line · Alt+Enter send · Ctrl+B bold · Alt+I/U/S italic/underline/strike · Ctrl+E code · Alt+L/N/Q list/numbered/quote · Tab indent · Alt+K link · Alt+C/H color/highlight · Alt+T table · Alt+M more · Alt+X close · Ctrl+Z/Y undo",
                Focus::Input => "Enter send · Alt+Enter new line · Alt+X format · Alt+E emoji · Alt+A attach · Alt+V paste image · Alt+R ✦ rewrite · Ctrl+T ✦ talk to Claude · Alt+W ⏱ schedule · Ctrl+B bold · Shift+arrows select · Ctrl+Z/Y undo · ↑ messages · Esc chats",
                Focus::Messages if self.open.as_deref() == Some(REMINDERS_ID) => {
                    "↑↓ pick · Enter go to the message · x done · d remove · m or ⋯ menu · 1-5 move · f filter · Esc chats"
                }
                Focus::Agenda => "↑↓ pick · the buttons under it, or m (or right-click) its menu · Enter the meeting's chat · j join · a/t/d accept, tentative, decline (A/T/D with a message) · n new meeting · x delete yours · r reload · Esc or Tab chats · F3 hide",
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
                let shown = if self.previews.on || self.previews.unavailable() { format!(" · previews {}", self.previews.protocol()) } else { String::new() };
                let s = format!(" RSS {} · peak {}{shown} ", crate::util::mib(rss), crate::util::mib(peak));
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
