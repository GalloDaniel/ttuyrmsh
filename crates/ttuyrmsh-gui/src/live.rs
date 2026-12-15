//! Live updates, as in the TUI: Teams' push channel (Trouter) says when
//! something happened, the core's incremental sync reads what, the chat
//! service's client writes it to the disk cache, and the page gets an
//! event with what it shows. Reading only: nothing here marks a chat read
//! or tells anyone anything.
//!
//! The GUI keeps its own sync cursor and push endpoint, so it can run next
//! to the TUI and `ttuyrmsh watch`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, Mutex, Notify};
use ttuyrmsh_core::chatsvc::{self, ChatClient};
use ttuyrmsh_core::session::Session;
use ttuyrmsh_core::sync::{ChatSync, Event};
use ttuyrmsh_core::trouter::{self, Push};

use crate::{chat_rows, row, App, ChatRow, MessageRow};

const SYNC_CURSOR: &str = "gui_sync_cursor";
const ENDPOINT: &str = "endpoint_id_gui";
/// how far back a start catches up on what came while closed
const CATCH_UP_MS: u64 = 3 * 24 * 3600 * 1000;
/// polling: the safety net when push is up, the mechanism when it is not
const POLL: Duration = Duration::from_secs(5);
const POLL_PUSHED: Duration = Duration::from_secs(30);
const POLL_AFTER_ERROR: Duration = Duration::from_secs(30);

/// What changed, for the page.
#[derive(Serialize, Clone)]
struct Synced {
    /// the whole list again (it is cheap: read from the cache)
    chats: Vec<ChatRow>,
    messages: Vec<Changed>,
}

#[derive(Serialize, Clone)]
struct Changed {
    conv: String,
    /// arrived now, as opposed to an edit, deletion or reaction
    new: bool,
    row: MessageRow,
}

#[derive(Serialize, Clone)]
struct Typing {
    conv: String,
    name: String,
    still: bool,
}

struct Backend {
    http: ttuyrmsh_core::reqwest::Client,
    session: Mutex<Session>,
    wake: Notify,
    pushed: AtomicBool,
}

impl Backend {
    async fn client(&self, app: &App) -> Result<ChatClient> {
        let mut s = self.session.lock().await;
        s.ensure_fresh(&self.http).await?;
        Ok(ChatClient::new(self.http.clone(), &s).with_cache(app.cache.clone()))
    }
}

pub fn start(h: AppHandle) {
    let Ok(session) = Session::load() else {
        eprintln!("ttuyrmsh-gui: no session (run `ttuyrmsh login`): showing the cache only");
        return;
    };
    let b = Arc::new(Backend {
        http: chatsvc::http_client(),
        session: Mutex::new(session),
        wake: Notify::new(),
        pushed: AtomicBool::new(false),
    });
    tauri::async_runtime::spawn(push(h.clone(), b.clone()));
    tauri::async_runtime::spawn(sync(h, b));
}

async fn push(h: AppHandle, b: Arc<Backend>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let tokens = {
        let b = b.clone();
        move || {
            let b = b.clone();
            async move {
                let mut s = b.session.lock().await;
                s.ensure_fresh(&b.http).await?;
                let ic3 = s.token_for(&b.http, trouter::IC3_RESOURCE).await?;
                anyhow::Ok((s.skype_token.clone(), ic3))
            }
        }
    };
    tauri::async_runtime::spawn(trouter::keep_up(b.http.clone(), trouter::endpoint_id(ENDPOINT), tokens, tx));
    while let Some(p) = rx.recv().await {
        match p {
            Push::Up => {
                b.pushed.store(true, Ordering::Relaxed);
                b.wake.notify_one();
                let _ = h.emit("push", true);
            }
            Push::Down(why) => {
                b.pushed.store(false, Ordering::Relaxed);
                eprintln!("ttuyrmsh-gui: push down ({why}): polling");
                let _ = h.emit("push", false);
            }
            Push::Event(body) => match trouter::typing(&body) {
                Some((conv, who, still)) => {
                    let app = h.state::<App>();
                    if who != app.me {
                        let name = app.names.read().map(|n| n.get(&who).unwrap_or("Someone").to_string()).unwrap_or_default();
                        let _ = h.emit("typing", Typing { conv, name, still });
                    }
                }
                None => b.wake.notify_one(),
            },
        }
    }
}

async fn sync(h: AppHandle, b: Arc<Backend>) {
    let app = h.state::<App>();
    let now = chrono::Utc::now().timestamp_millis() as u64;
    let saved = app.cache.meta(SYNC_CURSOR).ok().flatten().and_then(|v| v.parse::<u64>().ok());
    let mut sync = ChatSync::new(saved.map_or(now, |c| c.clamp(now - CATCH_UP_MS, now)));
    loop {
        let failed = match async { sync.tick(&b.client(&app).await?).await }.await {
            Ok(events) => {
                let _ = app.cache.set_meta(SYNC_CURSOR, &sync.cursor_ms().to_string());
                if !events.is_empty() {
                    deliver(&h, &app, &b, events).await;
                }
                false
            }
            Err(e) => {
                eprintln!("ttuyrmsh-gui: sync: {e:#}");
                true
            }
        };
        let delay = if failed {
            POLL_AFTER_ERROR
        } else if b.pushed.load(Ordering::Relaxed) {
            POLL_PUSHED
        } else {
            POLL
        };
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            _ = b.wake.notified() => {}
        }
    }
}

/// Names for new people first (a new 1:1 would be "(1:1)"), then one event
/// with the list and the messages.
async fn deliver(h: &AppHandle, app: &App, b: &Backend, events: Vec<Event>) {
    let wanted: Vec<String> = events
        .iter()
        .flat_map(|e| {
            let c = e.conversation();
            let sender = match e {
                Event::NewMessage { message, .. } | Event::Changed { message, .. } => message.sender_mri().map(str::to_string),
                Event::ReadElsewhere { .. } => None,
            };
            [c.other_member(&app.me), sender]
        })
        .flatten()
        .filter(|m| app.names.read().is_ok_and(|n| n.get(m).is_none()))
        .collect();
    if !wanted.is_empty() {
        let mut names = app.names.read().map(|n| n.clone()).unwrap_or_default();
        let s = b.session.lock().await.clone();
        if names.resolve(&b.http, &s, wanted).await.is_ok() {
            if let Ok(mut n) = app.names.write() {
                *n = names;
            }
        }
    }
    let messages = events
        .into_iter()
        .filter_map(|e| {
            let (conversation, message, new) = match e {
                Event::NewMessage { conversation, message } => (conversation, message, true),
                Event::Changed { conversation, message, .. } => (conversation, message, false),
                Event::ReadElsewhere { .. } => return None,
            };
            Some(Changed { conv: conversation.id.clone(), new, row: row(app, &message)? })
        })
        .collect();
    let chats = chat_rows(app).unwrap_or_default();
    let _ = h.emit("synced", Synced { chats, messages });
}
