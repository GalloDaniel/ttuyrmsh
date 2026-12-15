//! A Teams-like window over ttuyrmsh-core, in a system webview (Tauri:
//! WebKitGTK on Linux). The page draws; Rust keeps the data: chats and
//! messages come from the disk cache, which the live sync (live.rs) keeps
//! up to date. It sends, marks chats read as you open them, and tells a
//! chat you are typing, as Teams does. `TTUYRMSH_GUI_OFFLINE=1` leaves the
//! network out (bench/gui.py): the cache only, nothing sent.
//!
//! Message HTML is written by other people: it is sanitized here (ammonia,
//! a whitelist) before the page sees it, the page's CSP forbids inline
//! script, and the window cannot navigate away from the app.

mod live;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

use serde::Serialize;
use tauri::{WebviewUrl, WebviewWindowBuilder};
use ttuyrmsh_core::cache::Cache;
use ttuyrmsh_core::chatsvc::{ConversationKind, Message};
use ttuyrmsh_core::profiles::Names;
use ttuyrmsh_core::{html, reactions, session::Session};

/// Chats in the list: as many as the TUI keeps in its own.
const CHATS: u32 = 300;

/// process start: monotonic, and unix ms for the page's marks
static STARTED: OnceLock<(Instant, f64)> = OnceLock::new();

struct App {
    cache: Arc<Cache>,
    /// written by the live sync when new people show up
    names: RwLock<Names>,
    me: String,
    /// the network side; unset offline or without a session
    live: OnceLock<Arc<live::Backend>>,
    /// chats read here, up to (ms): read before the sync brings the
    /// conversation's new read marker back
    read_here: Mutex<HashMap<String, u64>>,
}

#[derive(Serialize, Clone)]
pub(crate) struct ChatRow {
    id: String,
    title: String,
    preview: String,
    /// unix ms of the last message
    ms: u64,
    unread: bool,
    muted: bool,
    /// "one" | "group" | "meeting" | "notes"
    kind: &'static str,
}

#[derive(Serialize, Clone)]
pub(crate) struct MessageRow {
    id: u64,
    /// the sender's own id for it: how a sent message finds its echo
    cmid: Option<String>,
    sender: String,
    mine: bool,
    ms: u64,
    /// sanitized
    html: String,
    edited: bool,
    deleted: bool,
    /// (emoji, count)
    reactions: Vec<(String, usize)>,
}

/// Prints when `what` happened, in seconds since the process started (for
/// bench/gui.py; numbers only). `at_ms` is the page's own clock (unix ms),
/// so the IPC that carries the mark does not count.
fn mark(what: &str, at_ms: Option<f64>) {
    let Some((t0, epoch0)) = STARTED.get() else { return };
    let s = match at_ms {
        Some(at) => (at - epoch0) / 1000.0,
        None => t0.elapsed().as_secs_f64(),
    };
    eprintln!("ttuyrmsh-gui: {what} at {s:.3} s");
}

#[tauri::command]
fn chats(app: tauri::State<'_, App>) -> Result<Vec<ChatRow>, String> {
    chat_rows(&app).map_err(|e| e.to_string())
}

fn chat_rows(app: &App) -> anyhow::Result<Vec<ChatRow>> {
    let convs = app.cache.conversations(CHATS)?;
    let names = app.names.read().map_err(|_| anyhow::anyhow!("names lock"))?;
    let read_here = app.read_here.lock().map(|r| r.clone()).unwrap_or_default();
    let rows: Vec<ChatRow> = convs
        .iter()
        .filter(|c| c.is_chat() && !c.is_hidden())
        .filter_map(|c| {
            let kind = match c.kind() {
                _ if c.id == ttuyrmsh_core::chatsvc::NOTES_ID => "notes",
                ConversationKind::OneOnOne => "one",
                ConversationKind::Group => "group",
                ConversationKind::Meeting => "meeting",
                ConversationKind::Channel | ConversationKind::System => return None,
            };
            let preview = c
                .last_message
                .as_ref()
                .filter(|m| m.is_chat())
                .map(|m| {
                    let text = html::preview(m.content.as_deref().unwrap_or(""));
                    if m.sender_mri() == Some(app.me.as_str()) {
                        format!("You: {text}")
                    } else {
                        text
                    }
                })
                .unwrap_or_default();
            Some(ChatRow {
                id: c.id.clone(),
                title: c.title(&app.me, &names),
                preview,
                ms: c.last_message_ms(),
                unread: c.is_unread(&app.me) && read_here.get(&c.id).is_none_or(|&ms| ms < c.last_message_ms()),
                muted: c.is_muted(),
                kind,
            })
        })
        .collect();
    Ok(rows)
}

/// Up to `limit` messages of `conv`, oldest first: newer than `after` when
/// given, else older than `before` (the newest when neither).
#[tauri::command]
fn messages(
    app: tauri::State<'_, App>,
    conv: String,
    before: Option<u64>,
    after: Option<u64>,
    limit: u32,
) -> Result<Vec<MessageRow>, String> {
    let limit = limit.clamp(1, 200);
    let raw = match after {
        Some(a) => app.cache.messages_after(&conv, a, limit),
        None => app.cache.messages_before(&conv, before, limit),
    }
    .map_err(|e| e.to_string())?;
    Ok(raw.iter().filter_map(|m| row(&app, m)).collect())
}

fn row(app: &App, m: &Message) -> Option<MessageRow> {
    let deleted = m.is_deleted();
    if !deleted && !m.is_chat() {
        return None;
    }
    let mri = m.sender_mri().unwrap_or("");
    let sender = app
        .names
        .read()
        .ok()
        .and_then(|n| n.get(mri).map(str::to_string))
        .or_else(|| m.imdisplayname.clone())
        .unwrap_or_default();
    Some(MessageRow {
        id: m.sort_key().0,
        cmid: m.clientmessageid.clone(),
        sender,
        mine: mri == app.me,
        ms: m.sort_key().0,
        html: if deleted { String::new() } else { sanitize(m.content.as_deref().unwrap_or("")) },
        edited: m.is_edited(),
        deleted,
        reactions: m
            .reactions()
            .into_iter()
            .filter(|r| !r.users.is_empty())
            .map(|r| (reactions::emoji_for(&r.key), r.users.len()))
            .collect(),
    })
}

/// Teams' HTML -> HTML safe to put in the page. Emoji images become their
/// text; other images (they need the Teams token) a placeholder; mentions
/// get a class. Everything else passes ammonia's whitelist.
pub(crate) fn sanitize(src: &str) -> String {
    let pre = images_to_text(src).replace(
        r#"itemtype="http://schema.skype.com/Mention""#,
        r#"class="mention""#,
    );
    let tags: HashSet<&str> = [
        "a", "b", "strong", "i", "em", "u", "s", "strike", "del", "p", "br", "div", "span", "ul", "ol", "li",
        "blockquote", "pre", "code", "h1", "h2", "h3", "table", "thead", "tbody", "tr", "td", "th", "hr",
    ]
    .into_iter()
    .collect();
    ammonia::Builder::default()
        .tags(tags)
        .allowed_classes([("span", ["mention", "imgph"].into_iter().collect())].into_iter().collect())
        .url_schemes(["http", "https", "mailto"].into_iter().collect())
        .link_rel(Some("noopener noreferrer"))
        .clean(&pre)
        .to_string()
}

fn images_to_text(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find("<img") {
        out.push_str(&rest[..i]);
        let tag_end = rest[i..].find('>').map_or(rest.len(), |e| i + e + 1);
        let tag = &rest[i..tag_end];
        if tag.contains("schema.skype.com/Emoji") {
            if let Some(alt) = attr(tag, "alt") {
                out.push_str(alt); // still HTML-escaped as in the source; ammonia re-checks it
            }
        } else {
            out.push_str(r#"<span class="imgph">Image</span>"#);
        }
        rest = &rest[tag_end..];
    }
    out.push_str(rest);
    out
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

/// The page calls this once its first screen is drawn: start-up time for
/// the benchmark (printed on stderr, numbers only).
#[tauri::command]
fn ready(what: String, at: Option<f64>) {
    mark(&what, at);
}

/// Opens a link from a message in the system browser (only web and mail).
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")) {
        return Err("refused".into());
    }
    std::process::Command::new("xdg-open").arg(&url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// WebKit settings measured to save memory (bench/gui.py, 2026-12-15),
/// unless already set: GPU compositing off (-40 MB: buffers and driver
/// state; the page is a list of text, drawn fine on the CPU) and JSC's JIT
/// off (-8 MB: this page runs little script). Inherited by WebKit's child
/// processes, so set before the first window.
fn lean_webkit() {
    for (k, v) in [("WEBKIT_DISABLE_COMPOSITING_MODE", "1"), ("JSC_useJIT", "0")] {
        if std::env::var_os(k).is_none() {
            std::env::set_var(k, v);
        }
    }
}

fn main() {
    STARTED.get_or_init(|| {
        let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        (Instant::now(), epoch.as_secs_f64() * 1000.0)
    });
    lean_webkit();
    let cache = Cache::open_default().expect("the ttuyrmsh cache: run ttuyrmsh once first");
    let me = Session::load().map(|s| s.me).unwrap_or_default();
    let app = App {
        cache: Arc::new(cache),
        names: RwLock::new(Names::load()),
        me,
        live: OnceLock::new(),
        read_here: Mutex::new(HashMap::new()),
    };
    let offline = std::env::var_os("TTUYRMSH_GUI_OFFLINE").is_some();
    if !offline {
        if let Some(b) = live::backend() {
            let _ = app.live.set(b);
        }
    }
    // JSON is a JS expression: the page finds its first screen ready
    let first = format!(
        "window.__TTUYRMSH_CHATS__ = {}; window.__TTUYRMSH_LIVE__ = {};",
        serde_json::to_string(&chat_rows(&app).unwrap_or_default()).unwrap_or_else(|_| "null".into()),
        app.live.get().is_some(),
    );
    // for the benchmark: open this chat straight away
    let open = std::env::var("TTUYRMSH_GUI_OPEN").unwrap_or_default();
    // ...and scroll this many pages up its history
    let scroll: u32 = std::env::var("TTUYRMSH_GUI_SCROLL").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    // ...and send this many messages from the composer (bench/gui.py: Notes only)
    let send: u32 = std::env::var("TTUYRMSH_GUI_SEND").ok().and_then(|s| s.parse().ok()).unwrap_or(0);

    tauri::Builder::default()
        .manage(app)
        .invoke_handler(tauri::generate_handler![
            chats,
            messages,
            ready,
            open_url,
            live::open_chat,
            live::mark_read,
            live::draft,
            live::send,
            live::typing,
        ])
        .setup(move |a| {
            let url = if open.is_empty() {
                "index.html".to_string()
            } else {
                format!("index.html?scroll={scroll}&send={send}#{open}")
            };
            WebviewWindowBuilder::new(a, "main", WebviewUrl::App(url.into()))
                .title("ttuyrmsh")
                .initialization_script(&first)
                .inner_size(1280.0, 820.0)
                .min_inner_size(720.0, 480.0)
                // only the app's own pages; links go out through open_url
                .on_navigation(|u| matches!(u.scheme(), "tauri") || u.host_str() == Some("tauri.localhost"))
                .build()?;
            mark("window built", None);
            live::start(a.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("ttuyrmsh-gui");
}
