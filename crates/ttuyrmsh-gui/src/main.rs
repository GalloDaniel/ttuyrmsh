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

// a window, not a terminal with one, on Windows
#![cfg_attr(windows, windows_subsystem = "windows")]

mod alerts;
mod apps;
mod claude;
mod find;
mod list;
mod panels;
mod people;
mod live;
mod marks;
mod paste;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

use serde::Serialize;
use tauri::{WebviewUrl, WebviewWindowBuilder};
use ttuyrmsh_core::cache::Cache;
use ttuyrmsh_core::chatsvc::{ConversationKind, Message};
use ttuyrmsh_core::profiles::Names;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ttuyrmsh_core::{html, media, reactions, session::Session};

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
    /// a group's own picture (media://)
    picture: Option<String>,
    /// whom nicknames and tags are about: the other person of a 1:1, else the chat
    key: String,
    /// its tags, and the other person's in a 1:1
    tags: Vec<String>,
    /// Teams' own title, without a nickname (the filter finds both)
    real: String,
    /// Teams' Hide: listed only when looked for
    hidden: bool,
    /// your read marker (ms): the "new messages" line goes after it
    read_ms: u64,
    link: String,
    /// private lines with Claude: 1 a talkback, 2 a reply waiting
    claude: u8,
}

#[derive(Serialize, Clone)]
pub(crate) struct MessageRow {
    id: u64,
    /// the sender's own id for it: how a sent message finds its echo
    cmid: Option<String>,
    sender: String,
    sender_mri: String,
    mine: bool,
    ms: u64,
    /// sanitized
    html: String,
    edited: bool,
    deleted: bool,
    reactions: Vec<ReactionRow>,
    files: Vec<FileRow>,
    /// link cards; `link_ask`: a link with none, to ask Teams' preview
    /// service about when it shows
    links: Vec<ttuyrmsh_core::links::LinkPreview>,
    link_ask: Option<String>,
    /// a bot's card answered here (a poll): its view for you is asked for
    /// when it shows (`card_view`); what its cards are, to tell an edit
    card_ask: Option<String>,
    /// a thread or call event: the line to show instead of a bubble
    event: Option<String>,
    /// its link (a recording)
    event_url: Option<String>,
    /// the icon Teams puts by it
    event_icon: Option<&'static str>,
    /// who wrote each forwarded message in it, and when (ms), in order
    forwards: Vec<Forwarded>,
    /// whom each mention stands for: (its number, MRI)
    mentions: Vec<(String, String)>,
}

/// The icon Teams shows by an event line.
#[derive(Serialize, Clone)]
pub(crate) struct Forwarded {
    name: String,
    mri: String,
    ms: i64,
}

fn event_icon(a: &ttuyrmsh_core::activity::Activity) -> &'static str {
    use ttuyrmsh_core::activity::Activity::*;
    match a {
        Added { .. } | Joined { .. } => "user-plus",
        Removed { .. } | Left { .. } => "users-three",
        Topic { .. } => "pencil-simple",
        Picture { .. } => "paint-brush",
        Pinned { .. } => "push-pin",
        App { .. } => "plus",
        MeetingSettings { .. } => "gear-six",
        CallMissed { .. } => "phone-x",
        CallStarted { .. } | CallEnded { .. } | Recording { .. } | Transcript => "video-camera",
    }
}

#[derive(Serialize, Clone)]
pub(crate) struct ReactionRow {
    key: String,
    emoji: String,
    n: usize,
    /// yours among them
    mine: bool,
    /// who reacted, by name
    who: Vec<String>,
    /// its picture (media://), Teams' or the organization's own
    picture: Option<String>,
}

#[derive(Serialize, Clone)]
pub(crate) struct FileRow {
    name: String,
    kind: String,
    url: Option<String>,
    /// an image's reduced one (media://) and its width and height
    preview: Option<(String, Option<(u32, u32)>)>,
}

/// Prints when `what` happened, in seconds since the process started (for
/// bench/gui.py; numbers only). `at_ms` is the page's own clock (unix ms),
/// so the IPC that carries the mark does not count.
/// When the app started (unix ms): what came before is not news.
pub(crate) fn started_ms() -> u64 {
    STARTED.get().map_or(0, |(_, epoch)| *epoch as u64)
}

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
    let mut own_tags: HashMap<String, Vec<String>> = HashMap::new();
    for (k, t) in app.cache.own("tag").unwrap_or_default() {
        own_tags.entry(k).or_default().push(t);
    }
    let marks = app.cache.private_marks().unwrap_or_default();
    let rows: Vec<ChatRow> = convs
        .iter()
        .filter(|c| c.is_chat())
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
            let other = (c.kind() == ConversationKind::OneOnOne).then(|| c.other_member(&app.me)).flatten();
            let key = other.clone().unwrap_or_else(|| c.id.clone());
            let mut tags = own_tags.get(&c.id).cloned().unwrap_or_default();
            for t in other.and_then(|o| own_tags.get(&o)).into_iter().flatten() {
                if !tags.contains(t) {
                    tags.push(t.clone());
                }
            }
            Some(ChatRow {
                key,
                tags,
                real: c.real_title(&app.me, &names),
                hidden: c.is_hidden(),
                read_ms: c.read_horizon_ms(),
                link: c.link(),
                claude: marks.get(&c.id).map_or(0, |&(_, draft)| if draft { 2 } else { 1 }),
                id: c.id.clone(),
                title: c.title(&app.me, &names),
                preview,
                ms: c.last_message_ms(),
                unread: c.is_unread(&app.me) && read_here.get(&c.id).is_none_or(|&ms| ms < c.last_message_ms()),
                muted: c.is_muted(),
                picture: c.thread_properties["picture"].as_str().and_then(ttuyrmsh_core::photos::group_url).map(|u| group_picture_src(&u)),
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

pub(crate) fn row(app: &App, m: &Message) -> Option<MessageRow> {
    let deleted = m.is_deleted();
    let activity = if deleted { None } else { m.activity() };
    if !deleted && activity.is_none() && !m.is_chat() {
        return None;
    }
    let names = app.names.read().ok()?;
    let (event, event_url) = match &activity {
        Some(a) => {
            let (text, url) = a.describe(&app.me, &names);
            if text.is_empty() {
                return None;
            }
            (Some(text), url)
        }
        None => (None, None),
    };
    let mri = m.sender_mri().unwrap_or("");
    let sender = names.get(mri).map(str::to_string).or_else(|| m.imdisplayname.clone()).unwrap_or_default();
    let body = m.card_html().or_else(|| m.content.clone()).unwrap_or_default();
    Some(MessageRow {
        id: m.sort_key().0,
        cmid: m.clientmessageid.clone(),
        sender,
        sender_mri: mri.to_string(),
        mine: mri == app.me,
        ms: m.sort_key().0,
        html: if deleted || event.is_some() {
            String::new()
        } else {
            // some clients write "Display Name" as a quote's author: the person is in the MRI.
            // You by your name, as Teams (an English "You" here would stay untranslated)
            let name_of = |q: &str| names.get(q).map(str::to_string);
            sanitize(&ttuyrmsh_core::html::name_quote_authors(&body, name_of))
        },
        edited: m.is_edited(),
        deleted,
        reactions: m
            .reactions()
            .into_iter()
            .filter(|r| !r.users.is_empty())
            .map(|r| ReactionRow {
                who: r
                    .users
                    .iter()
                    .map(|u| if *u == app.me { "You".to_string() } else { names.get(u).unwrap_or("Someone").to_string() })
                    .collect(),
                emoji: reactions::emoji_for(&r.key),
                picture: reactions::custom_picture(&r.key, app.live.get().and_then(|b| b.ams.as_deref())).map(|u| media_url(&u)).or_else(|| reaction_src(&r.key)),
                n: r.users.len(),
                mine: r.users.iter().any(|u| *u == app.me),
                key: r.key,
            })
            .collect(),
        files: if deleted { Vec::new() } else { m.files().into_iter().map(|f| FileRow { name: f.name, kind: f.kind, url: f.url, preview: f.preview.map(|p| (media_url(&p.url), p.size)) }).collect() },
        links: if deleted { Vec::new() } else { link_cards(ttuyrmsh_core::links::previews(m)) },
        link_ask: if deleted { None } else { ttuyrmsh_core::links::without_preview(m).filter(|_| ttuyrmsh_core::links::previews(m).is_empty()) },
        card_ask: (!deleted && m.has_card_actions()).then(|| ttuyrmsh_core::activity::card_rev(&serde_json::Value::Array(m.bot_cards()))),
        event,
        event_url,
        event_icon: activity.as_ref().map(event_icon),
        mentions: m.mention_mris(),
        forwards: m
            .forwarded()
            .into_iter()
            .map(|(mri, at)| Forwarded {
                name: if mri == app.me { String::new() } else { names.get(&mri).map(str::to_string).unwrap_or_default() },
                ms: at.and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok()).map_or(0, |t| t.timestamp_millis()),
                mri,
            })
            .collect(),
    })
}

/// Teams' HTML -> HTML safe to put in the page. Emoji become our
/// copy of Teams' picture; images go through `media://`; mentions
/// get a class. Everything else passes ammonia's whitelist.
pub(crate) fn sanitize(src: &str) -> String {
    // emoji typed as text too, as Teams shows them
    let src = ttuyrmsh_core::html::teams_emoji(&ttuyrmsh_core::code::without_markers(src));
    let pre = mention_ids(&crate::marks::to_classes(&quotes(&images(&src)))).replace(
        r#"itemtype="http://schema.skype.com/Mention""#,
        r#"class="mention""#,
    );
    let tags: HashSet<&str> = [
        "a", "b", "strong", "i", "em", "u", "s", "strike", "del", "p", "br", "div", "span", "ul", "ol", "li",
        "blockquote", "pre", "code", "h1", "h2", "h3", "table", "thead", "tbody", "tr", "td", "th", "hr", "img",
    ]
    .into_iter()
    .collect();
    let clean = ammonia::Builder::default()
        .tags(tags)
        .add_tag_attributes("img", ["src", "width", "height", "alt", "title", "loading", "data-full", "data-id", "data-at"])
        .add_tag_attributes("blockquote", ["data-mid"])
        .add_tag_attributes("span", ["data-item"])
        .allowed_classes(
            [
                ("span", ["mention", "imgph"].into_iter().chain(ttuyrmsh_core::code::CLASSES).chain(marks::classes("span")).collect()),
                ("pre", code_classes().into_iter().collect()),
                ("img", ["pic", "emoji", "big"].into_iter().collect()),
                ("blockquote", ["quote", "fwd"].into_iter().collect()),
            ]
                .into_iter()
                .chain(marks::block_classes())
                .collect(),
        )
        .url_schemes(["http", "https", "mailto", "media"].into_iter().collect())
        .link_rel(Some("noopener noreferrer"))
        .clean(&pre)
        .to_string();
    ttuyrmsh_core::code::plain_spaces(&clean)
}

/// "language-ruby"…: a code block's language.
pub(crate) fn code_classes() -> Vec<&'static str> {
    static ALL: OnceLock<Vec<String>> = OnceLock::new();
    ALL.get_or_init(|| ttuyrmsh_core::code::LANGS.iter().map(|(id, _)| format!("language-{id}")).collect()).iter().map(String::as_str).collect()
}

/// The languages of a code block, for the composer: (id, name).
#[tauri::command]
fn code_langs() -> &'static [(&'static str, &'static str)] {
    ttuyrmsh_core::code::LANGS
}

/// What to color in a code block being written: (from, to, class), counted
/// as the page counts (UTF-16).
#[tauri::command]
fn code_colors(lang: &str, text: &str) -> Vec<(usize, usize, &'static str)> {
    let (mut at, mut units) = (0, 0);
    let mut pos = |byte: usize| {
        units += text[at..byte].encode_utf16().count();
        at = byte;
        units
    };
    ttuyrmsh_core::code::colors(lang, text).into_iter().map(|(r, c)| (pos(r.start), pos(r.end), c)).collect()
}

/// A mention keeps its number (`data-item`): the message's `mentions` says
/// whom it stands for (an edit makes it a mention again).
fn mention_ids(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find("<span") {
        out.push_str(&rest[..i]);
        let end = rest[i..].find('>').map_or(rest.len(), |e| i + e + 1);
        let tag = &rest[i..end];
        match attr(tag, "itemid").filter(|id| tag.contains("schema.skype.com/Mention") && id.bytes().all(|b| b.is_ascii_digit())) {
            Some(id) => out.push_str(&format!(r#"<span itemtype="http://schema.skype.com/Mention" data-item="{id}">"#)),
            None => out.push_str(tag),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A reply's quote keeps the id of the message it quotes (a click goes there).
fn quotes(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find("<blockquote") {
        out.push_str(&rest[..i]);
        let tag_end = rest[i..].find('>').map_or(rest.len(), |e| i + e + 1);
        let tag = &rest[i..tag_end];
        let id = attr(tag, "itemid").filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
        match id {
            Some(id) if tag.contains("schema.skype.com/Reply") => out.push_str(&format!(r#"<blockquote class="quote" data-mid="{id}">"#)),
            // a forwarded message: the page puts who wrote it and when on top
            _ if tag.contains("schema.skype.com/Forward") => out.push_str(r#"<blockquote class="fwd">"#),
            _ => out.push_str(tag),
        }
        rest = &rest[tag_end..];
    }
    out.push_str(rest);
    out
}

/// Link cards for the page: their pictures through the media scheme.
pub(crate) fn link_cards(cards: Vec<ttuyrmsh_core::links::LinkPreview>) -> Vec<ttuyrmsh_core::links::LinkPreview> {
    cards.into_iter().take(2).map(|mut c| {
        c.image = c.image.map(|u| media_url(&u));
        c
    }).collect()
}

/// `media://localhost/<base64url>`: the app's own scheme for images, served
/// by `media` below. WebView2 has no schemes of an app's own: there Tauri
/// serves it as a host.
/// A group's picture for the page (`live::media_response`).
pub(crate) fn group_picture_src(url: &str) -> String {
    format!("{}/group/{}", media_base(), B64.encode(url))
}

pub(crate) fn media_url(url: &str) -> String {
    format!("{}/{}", media_base(), B64.encode(url))
}

pub(crate) fn media_base() -> &'static str {
    if cfg!(windows) {
        "http://media.localhost"
    } else {
        "media://localhost"
    }
}

/// Teams' media service for this account. The kept session tells it, as the
/// first chat is drawn from the cache before we are connected.
pub(crate) static AMS: OnceLock<String> = OnceLock::new();
pub(crate) fn ams() -> Option<&'static str> {
    if AMS.get().is_none() {
        if let Some(a) = ttuyrmsh_core::session::Session::load().ok().and_then(|s| s.ams) {
            let _ = AMS.set(a);
        }
    }
    AMS.get().map(String::as_str)
}

/// An emoji's picture, served from our own folder (`live::media_response`).
pub(crate) fn emoji_src(id: &str) -> Option<String> {
    ttuyrmsh_core::emoji::picture_url(id, 50)?;
    Some(format!("{}/emoji/{id}", if cfg!(windows) { "http://media.localhost" } else { "media://localhost" }))
}

/// A reaction's picture. The reaction `like` shows the thumb, whose emoji is
/// `yes`; the emoji `like` is a face with its thumb up.
pub(crate) fn reaction_src(key: &str) -> Option<String> {
    emoji_src(if key == "like" { "yes" } else { key })
}

/// Teams' emoji point at our copy of their picture. Its images point at their thumbnail
/// through the app's scheme (fetched with the token, only once on screen);
/// the original opens on a click. Web images go the same way, without the
/// token; anything else becomes a placeholder.
fn images(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find("<img") {
        out.push_str(&rest[..i]);
        let tag_end = rest[i..].find('>').map_or(rest.len(), |e| i + e + 1);
        let tag = &rest[i..tag_end];
        let url = attr(tag, "src").map(|u| u.replace("&amp;", "&"));
        if let Some(n) = attr(tag, "data-at").filter(|_| url.is_none()).and_then(|n| n.parse::<usize>().ok()) {
            // pasted and on its way out: the page has it (app.js, withPasted)
            out.push_str(&format!(r#"<img class="pic" data-at="{n}" alt="image">"#));
        } else if tag.contains("schema.skype.com/Emoji") {
            // still HTML-escaped as in the source; ammonia re-checks it
            let alt = attr(tag, "alt").unwrap_or("");
            match attr(tag, "itemid").and_then(|id| Some((id, emoji_src(id)?))) {
                Some((id, src)) => {
                    // alone in a message, some of Teams' apps send it bigger
                    let width = attr(tag, "style").and_then(|s| ttuyrmsh_core::palette::css(s, "width")).and_then(|w| w.trim_end_matches("px").parse::<f32>().ok());
                    let big = if width.is_some_and(|w| w >= 40.0) { " big" } else { "" };
                    let title = attr(tag, "title").unwrap_or(id);
                    out.push_str(&format!(r#"<img class="emoji{big}" data-id="{id}" alt="{alt}" title="{title}" loading="lazy" src="{src}">"#));
                }
                None => out.push_str(alt),
            }
        } else if let Some((id, src)) = attr(tag, "itemid").filter(|_| tag.contains(ttuyrmsh_core::html::CUSTOM_EMOJI)).and_then(|id| Some((id, reactions::custom_picture(id, ams())?))) {
            // the organization's own
            let name = id.split(';').next().unwrap_or(id);
            out.push_str(&format!(r#"<img class="emoji" data-id="{id}" alt=":{name}:" title="{name}" loading="lazy" src="{}">"#, media_url(&src)));
        } else if let Some(url) = url.filter(|u| u.starts_with("https://")) {
            let shown = if media::is_teams_media(&url) { media::thumbnail_url(&url).unwrap_or_else(|| url.clone()) } else { url.clone() };
            let dim = |k| attr(tag, k).and_then(|v| v.parse::<u32>().ok()).map(|v| format!(r#" {k}="{v}""#)).unwrap_or_default();
            out.push_str(&format!(
                r#"<img class="pic" loading="lazy" src="{}" data-full="{}"{}{} alt="image">"#,
                media_url(&shown),
                B64.encode(&url),
                dim("width"),
                dim("height"),
            ));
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

/// For Settings > About.
#[tauri::command]
fn about() -> serde_json::Value {
    serde_json::json!({ "version": env!("CARGO_PKG_VERSION") })
}

/// Opens a link from a message in the system browser (only web and mail).
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")) {
        return Err("refused".into());
    }
    ttuyrmsh_core::system::open_url(&url).map_err(live::err)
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

/// Two malloc arenas for our own process, not one per thread (-7 MB): the
/// threads mostly wait for the network.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn few_arenas() {
    extern "C" {
        fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
    }
    const M_ARENA_MAX: std::ffi::c_int = -8;
    // SAFETY: glibc's own setting, before any other thread starts
    unsafe { mallopt(M_ARENA_MAX, 2) };
}

/// Our own process draws nothing with the GPU (`lean_webkit`), but WebKit
/// asks EGL about it when the page loads, and that loads Mesa's driver with
/// LLVM (-14 MB without). EGL reads its list of drivers once, at the first
/// call: made here with an empty list. WebKit's page process, which does
/// not start without a driver, gets the usual one: the variable is gone by
/// then.
#[cfg(target_os = "linux")]
fn no_gpu_driver_here() {
    use std::ffi::{c_char, c_int, c_void};
    extern "C" {
        fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const LIST: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
    const RTLD_NOW: c_int = 2;
    const EGL_EXTENSIONS: c_int = 0x3055;
    // someone who asked for compositing, or chose a driver, gets it
    if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none_or(|v| v != "1") || std::env::var_os(LIST).is_some() {
        return;
    }
    std::env::set_var(LIST, "/dev/null");
    // SAFETY: eglQueryString with no display is how EGL's client extensions
    // are asked for; the signature is EGL's
    unsafe {
        let lib = dlopen(c"libEGL.so.1".as_ptr(), RTLD_NOW);
        if !lib.is_null() {
            let f = dlsym(lib, c"eglQueryString".as_ptr());
            if !f.is_null() {
                let query: extern "C" fn(*mut c_void, c_int) -> *const c_char = std::mem::transmute(f);
                query(std::ptr::null_mut(), EGL_EXTENSIONS);
            }
        }
    }
    std::env::remove_var(LIST);
}

fn main() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    few_arenas();
    STARTED.get_or_init(|| {
        let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        (Instant::now(), epoch.as_secs_f64() * 1000.0)
    });
    lean_webkit();
    #[cfg(target_os = "linux")]
    no_gpu_driver_here();
    let cache = Cache::open_default().expect("the ttuyrmsh cache: run ttuyrmsh once first");
    let me = Session::load().map(|s| s.me).unwrap_or_default();
    let app = App {
        cache: Arc::new(cache),
        names: RwLock::new(Names::load()),
        me,
        live: OnceLock::new(),
        read_here: Mutex::new(HashMap::new()),
    };
    list::load_nicks(&app);
    let offline = std::env::var_os("TTUYRMSH_GUI_OFFLINE").is_some();
    if !offline {
        if let Some(b) = live::backend() {
            let _ = app.live.set(b);
        }
    }
    // JSON is a JS expression: the page finds its first screen ready
    let first = format!(
        "window.__TTUYRMSH_CHATS__ = {}; window.__TTUYRMSH_LIVE__ = {}; window.__TTUYRMSH_ME__ = {}; window.__TTUYRMSH_MYNAME__ = {}; window.__TTUYRMSH_EMOJI__ = {:?}; window.__TTUYRMSH_PERSON__ = \"{}/person/\";",
        serde_json::to_string(&chat_rows(&app).unwrap_or_default()).unwrap_or_else(|_| "null".into()),
        app.live.get().is_some(),
        serde_json::to_string(&app.me).unwrap_or_else(|_| "\"\"".into()),
        serde_json::to_string(&app.names.read().ok().and_then(|n| n.get(&app.me).map(str::to_string)).unwrap_or_else(|| "Me".into()))
            .unwrap_or_else(|_| "\"Me\"".into()),
        emoji_src("ID").unwrap_or_default(),
        media_base(),
    );
    // for the benchmark: open this chat straight away
    let open = std::env::var("TTUYRMSH_GUI_OPEN").unwrap_or_default();
    // ...and scroll this many pages up its history
    let scroll: u32 = std::env::var("TTUYRMSH_GUI_SCROLL").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    // ...and send this many messages from the composer (bench/gui.py: Notes only)
    let send: u32 = std::env::var("TTUYRMSH_GUI_SEND").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    // ...and read every panel once (Saved, Reminders, calls, calendar)
    let panels = u8::from(std::env::var_os("TTUYRMSH_GUI_PANELS").is_some());
    // ...and without the calendar pane (to weigh it)
    let agenda = u8::from(std::env::var_os("TTUYRMSH_GUI_NO_AGENDA").is_none());

    tauri::Builder::default()
        .manage(app)
        .invoke_handler(tauri::generate_handler![
            chats,
            messages,
            ready,
            open_url,
            code_langs,
            code_colors,
            live::open_chat,
            live::mark_read,
            live::draft,
            live::send,
            live::typing,
            live::react,
            live::edit,
            live::delete,
            live::save,
            live::saved_ids,
            live::pin,
            live::remind,
            live::mark_unread,
            live::forward,
            live::versions,
            live::join,
            live::chat_info,
            live::open_image,
            live::open_file,
            live::older,
            live::shared,
            live::around,
            find::search,
            panels::activity_list,
            panels::saved_list,
            panels::set_due,
            panels::reminders_list,
            panels::reminder_done,
            panels::reminder_remove,
            panels::scheduled_list,
            panels::scheduled_cancel,
            panels::scheduled_edit,
            panels::chat_with,
            panels::agenda,
            panels::respond,
            panels::delete_event,
            panels::create_meeting,
            people::people_search,
            people::presence,
            people::profile,
            people::create_group,
            people::rename,
            people::group_picture_choices,
            people::pick_group_picture,
            people::set_group_picture,
            apps::create_poll,
            people::add_member,
            people::remove_member,
            people::leave,
            people::set_status,
            people::set_note,
            people::statuses,
            alerts::viewing,
            alerts::notify_prefs,
            alerts::meetings_on,
            about,
            claude::privates,
            claude::remove_private,
            claude::summarize,
            claude::rewrites,
            claude::rewrite,
            claude::frames,
            claude::frame_open,
            claude::frame_span,
            claude::frame_close,
            claude::frame_say,
            claude::frame_answer,
            claude::frame_stop,
            claude::frame_progress,
            claude::claude_end,
            list::sections,
            list::move_chat,
            list::section_new,
            list::section_change,
            list::section_delete,
            list::section_reorder,
            list::mute,
            list::hide,
            list::chat_unread,
            list::set_nick,
            list::set_tags,
            list::icons,
            list::set_icon,
            live::pick_files,
            paste::paste_image,
            paste::paste_files,
            paste::drop_files,
            live::emoji_groups,
            live::emoji_group,
            live::emoji_find,
            live::emoji_keys,
            live::custom_emoji,
            live::link_preview,
            live::card_view,
            live::card_action,
            live::active,
        ])
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol("media", |ctx, req, responder| {
            let h = ctx.app_handle().clone();
            let path = req.uri().path().to_string();
            tauri::async_runtime::spawn(async move {
                responder.respond(live::media_response(&h, &path).await);
            });
        })
        .setup(move |a| {
            let url = if open.is_empty() {
                "index.html".to_string()
            } else {
                format!("index.html?scroll={scroll}&send={send}&panels={panels}&agenda={agenda}#{open}")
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
        .build(tauri::generate_context!())
        .expect("ttuyrmsh-gui")
        .run(|h, ev| {
            // no longer one of your devices: presence moves on at once
            if let tauri::RunEvent::Exit = ev {
                live::leaving(h);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teams_images_go_through_the_app_scheme() {
        let html = sanitize(
            r#"<p>olha<img src="https://x.asyncgw.teams.microsoft.com/v1/objects/0-a/views/imgo" itemtype="http://schema.skype.com/AMSImage" width="608" height="92" alt="imagem"></p>"#,
        );
        let thumb = media_url("https://x.asyncgw.teams.microsoft.com/v1/objects/0-a/views/imgpsh_thumbnail_sx");
        assert!(html.contains(&format!(r#"src="{thumb}""#)), "{html}");
        assert!(html.contains(r#"width="608""#) && html.contains(r#"class="pic""#), "{html}");
    }

    #[test]
    fn code_keeps_its_colors() {
        let sent = crate::live::outgoing("<pre class=\"language-yaml x\">a:&nbsp;b<br>é: \"🙂\"</pre>");
        assert!(sent.contains("CodeBlockEditor") && sent.contains("a</span>:&nbsp;<span"), "{sent}");
        assert_eq!(sanitize(&sent), r#"<pre class="language-yaml"><code><span class="hljs-function">a</span>: <span class="hljs-string">b</span><br><span class="hljs-function">é</span>: <span class="hljs-string">"🙂"</span></code></pre>"#);
        assert_eq!(code_colors("yaml", "é: \"🙂\" # x"), [(0, 1, "hljs-function"), (3, 7, "hljs-string"), (8, 11, "hljs-comment")]);
    }

    #[test]
    fn the_organizations_emoji_there_and_back() {
        let _ = AMS.set("https://br-prod.asyncgw.teams.microsoft.com".into());
        let sent = crate::live::outgoing(r#"<div>a <img class="emoji" data-id="cafe;0-brs-d1-00ff" alt=":cafe:" src="media://localhost/x"></div>"#);
        assert!(sent.contains("schema.skype.com/CustomEmoji") && sent.contains(r#"itemid="cafe;0-brs-d1-00ff""#), "{sent}");
        let shown = sanitize(&sent);
        assert!(shown.contains(r#"class="emoji""#) && shown.contains(r#"data-id="cafe;0-brs-d1-00ff""#) && shown.contains(r#"alt=":cafe:""#) && !shown.contains("pic"), "{shown}");
        // an edited message is sent with the same picture
        let img = &sent[sent.find("<img").unwrap()..sent.find("</span>").unwrap()];
        assert!(crate::live::outgoing(&shown).contains(img));
    }

    #[test]
    fn scripts_and_handlers_do_not_survive() {
        let html = sanitize(r#"<p onclick="x()">a<script>alert(1)</script><img src="javascript:alert(1)"><a href="javascript:x">l</a></p>"#);
        assert!(!html.contains("script") && !html.contains("onclick") && !html.contains("javascript"), "{html}");
    }

    #[test]
    fn emoji_become_pictures_and_mentions_a_class() {
        let html = sanitize(
            r#"<span itemscope="" itemtype="http://schema.skype.com/Mention" itemid="0">Ana</span> <img itemtype="http://schema.skype.com/Emoji" alt="😀" src="https://x/e.png">"#,
        );
        assert_eq!(html, r#"<span class="mention" data-item="0">Ana</span> 😀"#);
        // with an id, and typed as text: Teams' picture, from our folder
        let html = sanitize(r#"<p><span class="animated-emoticon-50-cool"><img itemtype="http://schema.skype.com/Emoji" itemid="cool" alt="😎" title="Cool" src="https://x/e.png" style="width:50px; height:50px"></span> 🔥</p>"#);
        assert!(html.contains(r#"class="emoji big""#) && html.contains(r#"data-id="cool""#) && html.contains(&format!(r#"src="{}""#, emoji_src("cool").unwrap())) && html.contains("emoji/fire"), "{html}");
        assert!(!html.contains("https://"), "{html}");
    }
}

#[cfg(test)]
mod i18n {
    /// The texts the page shows, t("…") in its scripts.
    fn keys(js: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = js;
        while let Some(i) = rest.find("t(\"") {
            let before = rest[..i].chars().last();
            rest = &rest[i + 3..];
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let mut end = 0;
            let b = rest.as_bytes();
            while b[end] != b'"' {
                end += if b[end] == b'\\' { 2 } else { 1 };
            }
            out.push(serde_json::from_str::<String>(&format!("\"{}\"", &rest[..end])).unwrap());
        }
        out
    }

    #[test]
    fn every_text_has_its_translations() {
        let ui = concat!(env!("CARGO_MANIFEST_DIR"), "/ui/");
        let read = |f: &str| std::fs::read_to_string(format!("{ui}{f}")).unwrap();
        let texts: Vec<String> = ["app.js", "code.js", "format.js", "emoji.js", "agenda.js", "activity.js", "settings.js"].iter().flat_map(|f| keys(&read(f))).collect();
        assert!(texts.len() > 250, "{}", texts.len());
        for lang in ["pt", "es"] {
            let dict = read(&format!("i18n-{lang}.js"));
            let missing: Vec<&String> = texts.iter().filter(|k| !dict.contains(&format!("  {}: ", serde_json::to_string(k).unwrap()))).collect();
            assert!(missing.is_empty(), "{lang} lacks {missing:?}");
        }
    }
}

#[cfg(test)]
mod quote_tests {
    #[test]
    fn a_reply_quote_keeps_the_quoted_id() {
        let html = r#"<blockquote itemscope="" itemtype="http://schema.skype.com/Reply" itemid="1765000000000"><strong>Bia</strong><p>oi</p></blockquote><blockquote itemid="x" onclick="y()">z</blockquote>"#;
        let out = super::sanitize(html);
        assert!(out.contains(r#"<blockquote class="quote" data-mid="1765000000000">"#), "{out}");
        assert!(out.contains("<blockquote>z</blockquote>"), "{out}");
    }
}

#[cfg(test)]
mod ui_tests {
    /// The page's scripts share one global scope: a name declared at the
    /// top of two of them is a SyntaxError that stops the second script
    /// from loading at all (the agenda went missing that way once).
    #[test]
    fn ui_scripts_declare_each_name_once() {
        let ui = concat!(env!("CARGO_MANIFEST_DIR"), "/ui");
        let mut seen: std::collections::HashMap<String, String> = Default::default();
        let mut clashes = Vec::new();
        for f in ["i18n.js", "i18n-pt.js", "i18n-es.js", "panes.js", "app.js", "code.js", "format.js", "emoji.js", "agenda.js", "activity.js", "settings.js"] {
            let src = std::fs::read_to_string(format!("{ui}/{f}")).unwrap();
            for line in src.lines() {
                let rest = ["const ", "let ", "var ", "function ", "async function ", "class "].iter().find_map(|k| line.strip_prefix(k));
                let Some(rest) = rest else { continue };
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect();
                if name.is_empty() {
                    continue;
                }
                if let Some(other) = seen.insert(name.clone(), f.to_string()) {
                    clashes.push(format!("{name}: {other} and {f}"));
                }
            }
        }
        assert!(clashes.is_empty(), "declared twice: {clashes:?}");
    }
}
