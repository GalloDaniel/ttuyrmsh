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
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ttuyrmsh_core::emoji::{Catalog, Emoji};
use ttuyrmsh_core::activity::{self, CardPart};
use ttuyrmsh_core::{html, media, share, system, teams};
use std::collections::HashMap;
use ttuyrmsh_core::session::Session;
use ttuyrmsh_core::sync::{ChatSync, Event};
use ttuyrmsh_core::trouter::{self, Push};

use crate::{chat_rows, row, App, ChatRow, MessageRow};

const SYNC_CURSOR: &str = "gui_sync_cursor";
/// cache meta: the chat list was read whole once
const LISTED: &str = "gui_chat_list";
const ENDPOINT: &str = "endpoint_id_gui";
/// how far back a start catches up on what came while closed
const CATCH_UP_MS: u64 = 3 * 24 * 3600 * 1000;
/// polling: the safety net when push is up, the mechanism when it is not
const POLL: Duration = Duration::from_secs(5);
const POLL_PUSHED: Duration = Duration::from_secs(180);
const POLL_AFTER_ERROR: Duration = Duration::from_secs(30);

/// History, as the TUI: a page this often, while there was no input for
/// `HISTORY_IDLE_MS`; after an error; once everything is in.
const HISTORY_PAUSE: Duration = Duration::from_secs(3);
const HISTORY_BACKOFF: Duration = Duration::from_secs(30);
const HISTORY_RECHECK: Duration = Duration::from_secs(10 * 60);
const HISTORY_IDLE_MS: u64 = 5000;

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

pub(crate) struct Backend {
    pub(crate) http: ttuyrmsh_core::reqwest::Client,
    pub(crate) session: Mutex<Session>,
    pub(crate) wake: Notify,
    pushed: AtomicBool,
    /// people whose presence was asked for, pushed while the connection
    /// lives: (its public path, those subscribed)
    presence: std::sync::Mutex<(Option<String>, std::collections::HashSet<String>)>,
    /// Teams' media service for this account (the organization's emoji)
    pub(crate) ams: Option<String>,
    /// the last key, click or scroll in the window (ms; 0: none yet)
    last_input_ms: std::sync::atomic::AtomicU64,
    /// the organization's emoji, once asked: (key, name, picture)
    custom: tokio::sync::OnceCell<Vec<(String, String, String)>>,
}

impl Backend {
    /// Presence of `mris` comes by push from now on (and on each new
    /// connection): subscribes the ones not subscribed yet.
    pub(crate) fn follow_presence(self: &Arc<Self>, mris: &[String]) {
        let (surl, new): (Option<String>, Vec<String>) = {
            let Ok(mut p) = self.presence.lock() else { return };
            let new = mris.iter().filter(|m| p.1.insert((*m).clone())).cloned().collect();
            (p.0.clone(), new)
        };
        if let (Some(surl), false) = (surl, new.is_empty()) {
            let b = self.clone();
            tauri::async_runtime::spawn(async move {
                let mut s = b.session.lock().await;
                if let Err(e) = teams::subscribe_presence(&b.http, &mut s, &trouter::endpoint_id(ENDPOINT), &surl, &new).await {
                    eprintln!("ttuyrmsh-gui: presence by push: {e:#}");
                }
            });
        }
    }

    async fn client(&self, app: &App) -> Result<ChatClient> {
        let mut s = self.session.lock().await;
        s.ensure_fresh(&self.http).await?;
        Ok(ChatClient::new(self.http.clone(), &s).with_cache(app.cache.clone()))
    }
}

/// The network side, when there is a session.
pub fn backend() -> Option<Arc<Backend>> {
    let Ok(session) = Session::load() else {
        eprintln!("ttuyrmsh-gui: no session (run `ttuyrmsh login`): showing the cache only");
        return None;
    };
    let ams = session.ams.clone();
    if let Some(a) = &ams {
        let _ = crate::AMS.set(a.clone());
    }
    Some(Arc::new(Backend {
        ams,
        custom: Default::default(),
        last_input_ms: Default::default(),
        http: chatsvc::http_client(),
        session: Mutex::new(session),
        wake: Notify::new(),
        pushed: AtomicBool::new(false),
        presence: std::sync::Mutex::new((None, Default::default())),
    }))
}

/// Push and sync, when the app has a network side.
pub fn start(h: AppHandle) {
    let Some(b) = h.state::<App>().live.get().cloned() else { return };
    tauri::async_runtime::spawn(push(h.clone(), b.clone()));
    tauri::async_runtime::spawn(crate::alerts::meetings(h.clone()));
    tauri::async_runtime::spawn(sync(h.clone(), b.clone()));
    if std::env::var_os("TTUYRMSH_GUI_NO_BACKFILL").is_none() {
        tauri::async_runtime::spawn(history(h, b));
    }
}

pub(crate) fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

pub(crate) fn live(app: &App) -> Result<Arc<Backend>, String> {
    app.live.get().cloned().ok_or_else(|| "offline".to_string())
}

/// Opening a chat: its latest page from the service (the cache may have
/// missed some: it was closed, or the sync started later), then read.
/// The page hears "history" when the cache got messages it did not show.
#[tauri::command]
pub async fn open_chat(h: AppHandle, conv: String) -> Result<(), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let client = b.client(&app).await.map_err(err)?;
    let before = app.cache.newest_id(&conv).ok().flatten();
    let (page, restarted) = client.latest_page_tracked(&conv, 50).await.map_err(err)?;
    let newest = page.messages.iter().filter(|m| m.is_chat()).max_by_key(|m| m.sort_key().0);
    if restarted.is_some() || newest.map(|m| m.sort_key().0) > before {
        let _ = h.emit("history", &conv);
    }
    if let Some(m) = newest {
        read(&app, &b, &client, &conv, m).await;
    }
    Ok(())
}

/// New messages came while the chat is open and the window has focus.
#[tauri::command]
pub async fn mark_read(h: AppHandle, conv: String) -> Result<(), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let Some(c) = app.cache.conversations(crate::CHATS).map_err(err)?.into_iter().find(|c| c.id == conv) else {
        return Ok(());
    };
    let Some(m) = c.last_message.clone() else { return Ok(()) };
    let client = b.client(&app).await.map_err(err)?;
    read(&app, &b, &client, &conv, &m).await;
    Ok(())
}

/// Moves the read marker to `m` when the chat is unread (others see read
/// receipts, so only then), and clears a "Mark as unread".
async fn read(app: &App, b: &Backend, client: &ChatClient, conv: &str, m: &ttuyrmsh_core::chatsvc::Message) {
    let c = app.cache.conversations(crate::CHATS).ok().and_then(|cs| cs.into_iter().find(|c| c.id == conv));
    let ms = m.sort_key().0;
    let behind = c.as_ref().is_none_or(|c| c.read_horizon_ms() < ms && m.sender_mri() != Some(app.me.as_str()));
    let already = app.read_here.lock().ok().and_then(|r| r.get(conv).copied()).is_some_and(|r| r >= ms);
    if behind && !already {
        if let Err(e) = client.mark_read(conv, m).await {
            eprintln!("ttuyrmsh-gui: mark read: {e:#}");
            return;
        }
    }
    if c.as_ref().is_some_and(|c| c.marked_unread()) {
        let _ = client.clear_unread_mark(conv).await;
    }
    if let Ok(mut r) = app.read_here.lock() {
        r.insert(conv.to_string(), ms);
    }
    // the sync brings the new marker (and the list says read meanwhile)
    b.wake.notify_one();
}

#[derive(Serialize)]
pub struct Draft {
    html: String,
    cmid: String,
}

/// What the composer's HTML looks like once sent, for the echo the page
/// shows at once (it finds the server's copy by `cmid`).
#[tauri::command]
pub fn draft(html: String) -> Draft {
    Draft { html: crate::sanitize(&outgoing(&html)), cmid: chatsvc::new_client_message_id() }
}

/// The composer's HTML, cut down to what Teams' own composer sends. The
/// page's mention chips arrive as "@Name" text, which `with_mentions`
/// turns into Teams mentions.
pub(crate) fn outgoing(html: &str) -> String {
    let tags: std::collections::HashSet<&str> = [
        "p", "div", "br", "b", "strong", "i", "em", "u", "s", "strike", "del", "ul", "ol", "li", "blockquote", "pre",
        "code", "a", "span", "img", "h1", "h2", "h3", "hr", "table", "thead", "tbody", "tr", "td", "th",
    ]
    .into_iter()
    .collect();
    let clean = ammonia::Builder::default()
        .tags(tags)
        .tag_attributes(std::collections::HashMap::from([
            ("a", std::collections::HashSet::from(["href"])),
            ("td", std::collections::HashSet::from(["colspan", "rowspan"])),
            ("th", std::collections::HashSet::from(["colspan", "rowspan"])),
            ("img", std::collections::HashSet::from(["alt", "data-id", "data-at", "data-full", "width", "height"])),
        ]))
        .allowed_classes(
            [("pre", crate::code_classes().into_iter().collect()), ("span", crate::marks::classes("span").into_iter().collect())]
                .into_iter()
                .chain(crate::marks::block_classes())
                .collect(),
        )
        .url_schemes(["http", "https", "mailto"].into_iter().collect())
        .link_rel(None)
        .clean(html)
        .to_string();
    // WebKit's editor writes lines as <div>s and a blank one as <div><br></div>
    let clean = clean.replace("<div><br></div>", "<p>&nbsp;</p>").replace("<div", "<p").replace("</div>", "</p>");
    let clean = crate::marks::to_styles(&clean);
    // the emoji picked in the box, as Teams writes them, the images of a
    // message being edited, and the marks of pasted ones (`place_image`);
    // no other image
    let clean = crate::marks::each_tag(&clean, |tag| {
        let tag = tag.strip_prefix("img")?;
        if let Some(n) = crate::attr(tag, "data-at").and_then(|n| n.parse::<usize>().ok()) {
            return Some(format!(r#"<img data-at="{n}">"#));
        }
        if let Some(pic) = crate::attr(tag, "data-full").and_then(|full| kept_image(tag, full)) {
            return Some(pic);
        }
        let alt = ttuyrmsh_core::html::decode_entities(crate::attr(tag, "alt").unwrap_or(""));
        Some(ttuyrmsh_core::html::emoji_html(&ttuyrmsh_core::html::decode_entities(crate::attr(tag, "data-id").unwrap_or("")), &alt, crate::ams()))
    });
    let clean = if clean.trim_start().starts_with('<') { clean } else { format!("<p>{clean}</p>") };
    ttuyrmsh_core::code::finish(&clean)
}

/// An image already in a message, as it was sent: `full` is the page's
/// `data-full`. Only Teams' own.
fn kept_image(tag: &str, full: &str) -> Option<String> {
    let url = String::from_utf8(B64.decode(full).ok()?).ok()?;
    let id = url.split_once("/v1/objects/")?.1.split('/').next()?;
    if !media::is_teams_media(&url) || id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let dim = |k| crate::attr(tag, k).and_then(|v| v.parse::<u32>().ok()).map(|v| format!(r#" {k}="{v}""#)).unwrap_or_default();
    Some(format!(
        r#"<img src="{}"{}{} alt="image" id="{id}" itemscope="png" itemtype="http://schema.skype.com/AMSImage">"#,
        html::escape(&url),
        dim("width"),
        dim("height"),
    ))
}

/// The message a reply quotes.
#[derive(serde::Deserialize)]
pub struct Quote {
    id: String,
    mri: String,
    html: String,
}

/// A person's name as others may see it: never your nickname for them.
/// `written`: the name on their message, when theirs is not known.
fn public_name(names: &ttuyrmsh_core::profiles::Names, mri: &str, written: impl FnOnce() -> Option<String>) -> String {
    names.real(mri).map(str::to_string).or_else(written).unwrap_or_default()
}

/// The composer's HTML as sent: Teams' subset, its "@Name"s as mentions;
/// (body, the `mentions` property).
pub(crate) fn composed(html: &str, people: Vec<Person>) -> (String, String) {
    let people: Vec<html::Mention> = people.into_iter().map(|p| html::Mention { name: p.name, mri: p.mri, contact: false }).collect();
    html::with_mentions(&outgoing(html), &people)
}

/// Someone mentioned in the composer.
#[derive(serde::Deserialize)]
pub struct Person {
    name: String,
    mri: String,
}

/// A file picked or pasted, waiting in the composer.
#[derive(Serialize, serde::Deserialize, Clone)]
pub struct Attachment {
    pub path: String,
    pub name: String,
    pub image: bool,
    /// where the page shows a pasted image from
    pub src: Option<String>,
    /// a pasted image's place in the text: the number of its mark
    /// (`<img data-at="0">`); without one it goes at the end
    pub at: Option<usize>,
}

/// Uploads an image to `conv` and puts it in the message's HTML.
async fn add_image(b: &Backend, s: &Session, conv: &str, body: &mut String, a: &Attachment, bytes: Vec<u8>) -> Result<(), String> {
    let html = ttuyrmsh_core::upload::image(&b.http, s, conv, &a.name, bytes).await.map_err(err)?;
    place_image(body, a.at, &html);
    Ok(())
}

/// `html` is a paragraph of its own; at a mark, only what is in it.
fn place_image(body: &mut String, at: Option<usize>, html: &str) {
    let mark = at.map(|n| format!(r#"<img data-at="{n}">"#)).filter(|m| body.contains(m.as_str()));
    match mark {
        Some(m) => *body = body.replacen(&m, html.trim_start_matches("<p>").trim_end_matches("</p>"), 1),
        None => body.push_str(html),
    }
}

/// The images pasted in the text of a message being edited.
pub(crate) async fn add_images(h: &AppHandle, conv: &str, body: &mut String, images: &[Attachment]) -> Result<(), String> {
    if images.is_empty() {
        return Ok(());
    }
    let b = live(&h.state::<App>())?;
    let s = fresh_session(&b).await?;
    for a in images {
        let bytes = std::fs::read(&a.path).map_err(|e| format!("reading {}: {e}", a.name))?;
        add_image(&b, &s, conv, body, a, bytes).await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn send(
    h: AppHandle,
    conv: String,
    html: String,
    people: Vec<Person>,
    cmid: String,
    reply: Option<Quote>,
    attachments: Vec<Attachment>,
    at_ms: Option<i64>,
) -> Result<Option<String>, String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut body = outgoing(&html);
    if let Some(q) = &reply {
        let written = || q.id.parse().ok().and_then(|id| cached_message(&app, &conv, id).ok()).and_then(|m| m.imdisplayname);
        let name = public_name(&*app.names.read().map_err(|_| "names")?, &q.mri, written);
        body = html::reply_with(&q.id, &q.mri, &name, &q.html, &body);
    }
    let people: Vec<html::Mention> = people.into_iter().map(|p| html::Mention { name: p.name, mri: p.mri, contact: false }).collect();
    let (mut body, mentions) = html::with_mentions(&body, &people);
    let s = fresh_session(&b).await?;
    let client = b.client(&app).await.map_err(err)?;
    let mut files = Vec::new();
    let mut readers: Option<Vec<String>> = None;
    for a in &attachments {
        let bytes = std::fs::read(&a.path).map_err(|e| format!("reading {}: {e}", a.name))?;
        if a.image && ttuyrmsh_core::upload::image_kind(&bytes).is_some() {
            add_image(&b, &s, &conv, &mut body, a, bytes).await?;
        } else {
            // the lock only for the token: the upload may take long
            // shared with the people in the chat
            if readers.is_none() {
                readers = Some(share::readers(&client.thread_info(&conv).await.map_err(err)?.members, &app.me));
            }
            let token = b.session.lock().await.token_for(&b.http, share::GRAPH_RESOURCE).await.map_err(err)?;
            files.push(share::file(&b.http, &token, &a.name, bytes, readers.as_deref().unwrap_or_default()).await.map_err(err)?);
        }
    }
    if let Some(at) = at_ms {
        let at = chrono::DateTime::from_timestamp_millis(at).ok_or("a bad time")?;
        let id = client.schedule(&conv, &app.me, &s.display_name, &body, &mentions, &cmid, at).await.map_err(err)?;
        return Ok(Some(id));
    }
    let mut props = serde_json::json!({ "importance": "", "subject": "", "mentions": mentions });
    if !files.is_empty() {
        props["files"] = serde_json::json!(serde_json::Value::Array(files).to_string());
    }
    let sent = client.send_with_properties(&conv, &body, &s.display_name, &cmid, props).await.map_err(err)?;
    b.wake.notify_one();
    // the chat list shows a new message ~0.2 s after Teams took it (measured
    // 2026-12-17): that look finds nothing, and with the push up the next
    // one may be minutes away
    tauri::async_runtime::spawn(async move {
        for ms in [500, 2500] {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            b.wake.notify_one();
        }
    });
    Ok(sent)
}

/// Files to attach, from the system's file chooser (their bytes stay in
/// Rust: the page only lists them).
#[tauri::command]
pub async fn pick_files(h: AppHandle) -> Result<Vec<Attachment>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    h.dialog().file().set_title("Attach files").pick_files(move |p| {
        let _ = tx.send(p);
    });
    let picked = rx.await.map_err(|e| e.to_string())?.unwrap_or_default();
    Ok(picked
        .into_iter()
        .filter_map(|f| f.into_path().ok())
        .map(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
            let image = std::fs::read(&p).ok().is_some_and(|b| ttuyrmsh_core::upload::image_kind(&b).is_some());
            Attachment { path: p.to_string_lossy().into_owned(), name, image, src: None, at: None }
        })
        .collect())
}

/// Teams' emoji catalog in the page's language; without it (no network
/// yet), the names we carry, not kept so that it is asked again.
async fn emoji_catalog(h: &AppHandle, lang: &str) -> Arc<Catalog> {
    static KEPT: tokio::sync::Mutex<Option<(String, Arc<Catalog>)>> = tokio::sync::Mutex::const_new(None);
    let mut kept = KEPT.lock().await;
    if let Some((_, c)) = kept.as_ref().filter(|(l, _)| l == lang) {
        return c.clone();
    }
    let app = h.state::<App>();
    let code = match lang {
        "pt" => "pt-br",
        "es" => "es-es",
        _ => "en-us",
    };
    match Catalog::load(app.live.get().map(|b| &b.http), code).await {
        Ok(c) => {
            let c = Arc::new(c);
            *kept = Some((lang.to_string(), c.clone()));
            c
        }
        Err(_) => Arc::new(Catalog::bundled()),
    }
}

/// An emoji for the page: (id, glyph, name, code, has skin tones).
type EmojiRow = (String, String, String, String, bool);

fn emoji_row(e: &Emoji) -> EmojiRow {
    (e.id.clone(), e.glyph.clone(), e.name.clone(), e.code.clone(), e.tones)
}

/// Teams' keys for emoji ids kept by an older picker (`eyes` -> `1f440_eyes`);
/// the organization's own (`name;id`) and unknown ones stay.
#[tauri::command]
pub fn emoji_keys(ids: Vec<String>) -> Vec<String> {
    ids.into_iter().map(|id| if id.contains(';') { id } else { ttuyrmsh_core::reactions::key_of(&id).unwrap_or(id) }).collect()
}

/// The picker's groups, by name.
#[tauri::command]
pub async fn emoji_groups(h: AppHandle, lang: String) -> Vec<String> {
    emoji_catalog(&h, &lang).await.groups.iter().map(|g| g.0.clone()).collect()
}

/// One group's emoji.
#[tauri::command]
pub async fn emoji_group(h: AppHandle, lang: String, n: usize) -> Vec<EmojiRow> {
    emoji_catalog(&h, &lang).await.groups.get(n).map(|g| g.1.iter().map(emoji_row).collect()).unwrap_or_default()
}

/// The emoji a search finds, the best first.
#[tauri::command]
pub async fn emoji_find(h: AppHandle, lang: String, q: String, most: usize) -> Vec<EmojiRow> {
    emoji_catalog(&h, &lang).await.find(&q, most).into_iter().map(emoji_row).collect()
}

/// The organization's own emoji, for the reaction picker: (key, name,
/// picture as a media:// address). Asked once a run.
#[tauri::command]
pub async fn custom_emoji(h: AppHandle) -> Result<Vec<(String, String, String)>, String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    b.custom
        .get_or_try_init(|| async {
            let mut s = b.session.lock().await;
            s.ensure_fresh(&b.http).await.map_err(err)?;
            let list = teams::custom_emoji(&b.http, &mut s).await.map_err(err)?;
            Ok::<_, String>(
                list.into_iter()
                    .filter_map(|(k, n)| ttuyrmsh_core::reactions::custom_picture(&k, b.ams.as_deref()).map(|u| (k, n, crate::media_url(&u))))
                    .collect(),
            )
        })
        .await
        .cloned()
}

/// A link's card from Teams' preview service (for a message whose link
/// came without one); `None`: nothing to show. Kept for the run.
#[tauri::command]
pub async fn link_preview(h: AppHandle, url: String) -> Result<Option<ttuyrmsh_core::links::LinkPreview>, String> {
    static SEEN: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Option<ttuyrmsh_core::links::LinkPreview>>>> = std::sync::OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(c) = seen.lock().ok().and_then(|s| s.get(&url).cloned()) {
        return Ok(c);
    }
    let app = h.state::<App>();
    let b = live(&app)?;
    let s = fresh_session(&b).await?;
    let card = ttuyrmsh_core::links::fetch(&b.http, &s, &url).await.map_err(err)?;
    let card = crate::link_cards(card.into_iter().collect()).pop();
    if let Ok(mut m) = seen.lock() {
        m.insert(url, card.clone());
    }
    Ok(card)
}

/// A bot's card message as the page draws it: its title, then each card.
#[derive(Serialize)]
pub struct CardsOut {
    title: Option<String>,
    cards: Vec<CardOut>,
}

/// One card as the page draws it: its parts, the HTML ones sanitized; what
/// it is now (`rev`, sent back with a click); and whether the message's
/// menu offers "Refresh card" (a refresh Teams doesn't ask for on its own).
#[derive(Serialize)]
pub struct CardOut {
    parts: Vec<CardPart>,
    rev: String,
    refresh: bool,
}

/// What a click got: the card as the bot shows it now, when it gave one
/// (else the page keeps the card as it is), and a line from the bot.
/// `changed`: the card was no longer the one clicked; `card` is it now.
#[derive(Serialize)]
pub struct ActionOut {
    card: Option<CardOut>,
    note: Option<String>,
    changed: bool,
}

/// A view of a card a bot gave you (a poll's results after your vote), for
/// the card as it was sent (its `card_rev`: an edit to the message makes it
/// stale), and when.
#[derive(Clone)]
struct CardView {
    sent: String,
    card: serde_json::Value,
    at: std::time::Instant,
}

/// The bots' views, by (chat, message, card). Asked again after a while, as
/// others vote too (Teams: not before a minute).
fn card_views() -> &'static std::sync::Mutex<HashMap<(String, u64, usize), CardView>> {
    static VIEWS: std::sync::OnceLock<std::sync::Mutex<HashMap<(String, u64, usize), CardView>>> = std::sync::OnceLock::new();
    VIEWS.get_or_init(Default::default)
}
const CARD_VIEW_FOR: Duration = Duration::from_secs(120);

/// The bot's view of a card, while the card is as it was sent.
fn view_of(key: &(String, u64, usize), sent: &str) -> Option<CardView> {
    card_views().lock().ok()?.get(key).filter(|v| v.sent == sent).cloned()
}

/// The bot's view of a card, as asked for `at`.
fn keep_view(key: (String, u64, usize), sent: String, card: serde_json::Value, at: std::time::Instant) {
    if let Ok(mut v) = card_views().lock() {
        v.insert(key, CardView { sent, card, at });
    }
}

/// How many are in each chat, as `chat_info` last saw it: whether a card
/// refreshes for everyone (up to 60).
fn chat_sizes() -> &'static std::sync::Mutex<HashMap<String, usize>> {
    static SIZES: std::sync::OnceLock<std::sync::Mutex<HashMap<String, usize>>> = std::sync::OnceLock::new();
    SIZES.get_or_init(Default::default)
}

fn card_out(card: &serde_json::Value, refresh: bool) -> CardOut {
    let parts = activity::card_view(card)
        .into_iter()
        .map(|p| match p {
            CardPart::Html { html } => CardPart::Html { html: crate::sanitize(&html) },
            p => p,
        })
        .collect();
    CardOut { parts, rev: activity::card_rev(card), refresh }
}

/// The message `id` of `conv`, from the cache, and the bot that sent it.
fn card_message(app: &App, conv: &str, id: u64) -> Result<(chatsvc::Message, String), String> {
    let m = app.cache.messages_before(conv, Some(id + 1), 1).map_err(err)?.into_iter().find(|m| m.sort_key().0 == id).ok_or("message not found")?;
    // only an app's own card is answered here, never a person's
    if !m.from_app() {
        return Err("only an app's card is answered here".into());
    }
    let bot = m.sender_mri().ok_or("no sender")?.to_string();
    Ok((m, bot))
}

/// A bot's card message as it is for you: each card as the bot shows it to
/// you (its refresh, which Teams asks for as the card is seen, for those it
/// is for), else as it was sent. `ask`: the menu's "Refresh card", which
/// asks whatever the card says.
#[tauri::command]
pub async fn card_view(h: AppHandle, conv: String, id: u64, ask: bool) -> Result<Option<CardsOut>, String> {
    let app = h.state::<App>();
    let (m, bot) = card_message(&app, &conv, id)?;
    let cards = m.bot_cards();
    if cards.is_empty() {
        return Ok(None);
    }
    // the chat's size matters only to a refresh for everyone
    let for_all = cards.iter().any(|c| activity::is_adaptive(c) && c["refresh"]["action"].is_object() && c["refresh"].get("userIds").is_none());
    let mut members = chat_sizes().lock().ok().and_then(|s| s.get(&conv).copied());
    if for_all && members.is_none() && !conv.starts_with("48:") {
        let (_, c) = client_of(&h).await?;
        members = c.thread_info(&conv).await.ok().map(|i| i.members.len());
        if let (Some(n), Ok(mut s)) = (members, chat_sizes().lock()) {
            s.insert(conv.clone(), n);
        }
    }
    let mut out = Vec::new();
    for (n, card) in cards.iter().enumerate() {
        let key = (conv.clone(), id, n);
        let sent = activity::card_rev(card);
        let had = view_of(&key, &sent);
        let refresh = if activity::is_adaptive(card) { activity::card_refresh(card, &app.me, members) } else { None };
        let (asked, trigger) = match &refresh {
            Some(activity::Refresh::Auto(a)) if ask => (Some(a), "manual"),
            Some(activity::Refresh::Auto(a)) if had.as_ref().is_none_or(|v| v.at.elapsed() >= CARD_VIEW_FOR) => (Some(a), "automatic"),
            Some(activity::Refresh::Manual(a)) if ask => (Some(a), "manual"),
            _ => (None, ""),
        };
        let mut shown = had.map(|v| v.card).unwrap_or_else(|| card.clone());
        if let Some(action) = asked {
            let (_, c) = client_of(&h).await?;
            let at = std::time::Instant::now();
            // kept only when the bot gave a card: a failed refresh leaves
            // the last view it gave, else the card as sent
            if let Ok(chatsvc::CardReply::Card(mine)) = c.card_action(&conv, &id.to_string(), &bot, activity::execute_value(action, &Default::default(), trigger)).await {
                keep_view(key, sent, mine.clone(), at);
                shown = mine;
            }
        }
        out.push(card_out(&shown, matches!(refresh, Some(activity::Refresh::Manual(_)))));
    }
    Ok(Some(CardsOut { title: m.card_title().map(|t| crate::sanitize(&t)), cards: out }))
}

/// A click on a button (`key`, from `card_view`) of card `card` of the
/// message, as the page drew it (`rev`), with what was chosen or typed in
/// it: sent to the bot as Teams does.
#[tauri::command]
pub async fn card_action(
    h: AppHandle,
    conv: String,
    id: u64,
    card: usize,
    rev: String,
    key: String,
    inputs: serde_json::Map<String, serde_json::Value>,
) -> Result<ActionOut, String> {
    let app = h.state::<App>();
    let (m, bot) = card_message(&app, &conv, id)?;
    let sent_card = m.bot_cards().into_iter().nth(card).ok_or("this card is no longer in the message")?;
    let k = (conv.clone(), id, card);
    let sent = activity::card_rev(&sent_card);
    let shown = view_of(&k, &sent).map(|v| v.card).unwrap_or(sent_card);
    let refresh = activity::card_refresh(&shown, &app.me, chat_sizes().lock().ok().and_then(|s| s.get(&conv).copied()));
    let manual = matches!(refresh, Some(activity::Refresh::Manual(_)));
    // the card changed under the click (an edit, a refresh): nothing is
    // sent, the page draws it as it is now
    if activity::card_rev(&shown) != rev {
        return Ok(ActionOut { card: Some(card_out(&shown, manual)), note: None, changed: true });
    }
    let action = activity::find_execute(&shown, &key).ok_or("this button is no longer on the card")?;
    let (_, c) = client_of(&h).await?;
    let asked = std::time::Instant::now();
    let reply = c.card_action(&conv, &id.to_string(), &bot, activity::execute_value(&action, &inputs, "manual")).await.map_err(err)?;
    Ok(match reply {
        chatsvc::CardReply::Card(card) => {
            // under the card as it is now: the bot may have edited the
            // message before it answered; a view asked for after the click
            // is newer
            let now = card_message(&app, &conv, id).ok().and_then(|(m, _)| m.bot_cards().into_iter().nth(k.2)).map_or(sent, |c| activity::card_rev(&c));
            let card = match view_of(&k, &now).filter(|v| v.at > asked) {
                Some(newer) => newer.card,
                None => {
                    keep_view(k, now, card.clone(), asked);
                    card
                }
            };
            ActionOut { card: Some(card_out(&card, manual)), note: None, changed: false }
        }
        chatsvc::CardReply::Message(s) => ActionOut { card: None, note: Some(s), changed: false },
        chatsvc::CardReply::Done => ActionOut { card: None, note: None, changed: false },
    })
}

/// The page saw a key, click or scroll (at most every half minute).
#[tauri::command]
pub fn active(h: AppHandle) {
    if let Some(b) = h.state::<App>().live.get() {
        b.last_input_ms.store(chrono::Utc::now().timestamp_millis() as u64, Ordering::Relaxed);
    }
}

/// On quitting: this app is no longer one of your devices for presence.
pub fn leaving(h: &AppHandle) {
    let Some(b) = h.state::<App>().live.get().cloned() else { return };
    if !b.pushed.load(Ordering::Relaxed) {
        return;
    }
    let _ = tauri::async_runtime::block_on(async move {
        let gone = async {
            let mut s = b.session.lock().await;
            teams::presence_endpoint_gone(&b.http, &mut s, &trouter::endpoint_id(ENDPOINT)).await
        };
        tokio::time::timeout(std::time::Duration::from_secs(3), gone).await
    });
}

/// The composer is being typed in (the page sends this every few seconds
/// at most): Teams shows "typing…" to the others.
#[tauri::command]
pub async fn typing(h: AppHandle, conv: String) -> Result<(), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let client = b.client(&app).await.map_err(err)?;
    let name = b.session.lock().await.display_name.clone();
    client.typing(&conv, &name, true).await.map_err(err)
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
    // at the keyboard or not (input in the window in the last 5 minutes):
    // presence shows you available or away, as Teams does
    let (atx, arx) = tokio::sync::watch::channel(true);
    {
        let b = b.clone();
        let opened = chrono::Utc::now().timestamp_millis() as u64;
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                let last = b.last_input_ms.load(Ordering::Relaxed).max(opened);
                let idle = (chrono::Utc::now().timestamp_millis() as u64).saturating_sub(last) >= trouter::IDLE_AFTER.as_millis() as u64;
                atx.send_if_modified(|a| std::mem::replace(a, !idle) != !idle);
                if atx.is_closed() {
                    break;
                }
            }
        });
    }
    tauri::async_runtime::spawn(trouter::keep_up(b.http.clone(), trouter::endpoint_id(ENDPOINT), tokens, tx, Some(arx)));
    while let Some(p) = rx.recv().await {
        match p {
            Push::Up(surl) => {
                b.pushed.store(true, Ordering::Relaxed);
                b.wake.notify_one();
                let _ = h.emit("push", true);
                // a new connection: its subscriptions anew
                let all: Vec<String> = match b.presence.lock() {
                    Ok(mut p) => {
                        p.0 = Some(surl);
                        std::mem::take(&mut p.1).into_iter().collect()
                    }
                    Err(_) => Vec::new(),
                };
                b.follow_presence(&all);
                // and this connection is one of your devices
                let b = b.clone();
                tauri::async_runtime::spawn(async move {
                    let mut s = b.session.lock().await;
                    if let Err(e) = teams::presence_endpoint(&b.http, &mut s, &trouter::endpoint_id(ENDPOINT)).await {
                        eprintln!("ttuyrmsh-gui: presence device: {e:#}");
                    }
                });
            }
            Push::Down(why) => {
                b.pushed.store(false, Ordering::Relaxed);
                eprintln!("ttuyrmsh-gui: push down ({why}): polling");
                let _ = h.emit("push", false);
            }
            Push::Event(body) if teams::presence_push(&body).is_some() => {
                let rows: HashMap<String, crate::people::PresenceRow> =
                    teams::presence_push(&body).unwrap_or_default().into_iter().map(|(m, p)| (m, p.into())).collect();
                let _ = h.emit("presence", rows);
            }
            Push::Event(body) if trouter::incoming_call(&body).is_some() => {
                if let Some(c) = trouter::incoming_call(&body) {
                    crate::alerts::ringing(&h, &c);
                }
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

/// Every chat's history into the cache, the newest first, for search and
/// for opening chats at once (`backfill.rs`): one page every few seconds.
async fn history(h: AppHandle, b: Arc<Backend>) {
    use ttuyrmsh_core::backfill;
    let app = h.state::<App>();
    let mut backoff = HISTORY_BACKOFF;
    loop {
        let quiet = (chrono::Utc::now().timestamp_millis() as u64).saturating_sub(b.last_input_ms.load(Ordering::Relaxed));
        // the first start's list comes before any history (`list_chats`)
        if quiet < HISTORY_IDLE_MS || app.cache.meta(LISTED).ok().flatten().is_none() {
            tokio::time::sleep(HISTORY_PAUSE).await;
            continue;
        }
        let delay = match async { backfill::step(&b.client(&app).await?, &app.cache).await }.await {
            Ok(p) if p.complete() => HISTORY_RECHECK,
            Ok(_) => {
                backoff = HISTORY_BACKOFF;
                HISTORY_PAUSE
            }
            Err(e) if backfill::is_throttle(&e) => {
                let d = backoff;
                backoff = (backoff * 2).min(HISTORY_RECHECK);
                d
            }
            Err(e) => {
                eprintln!("ttuyrmsh-gui: history: {e:#}");
                HISTORY_BACKOFF
            }
        };
        tokio::time::sleep(delay).await;
    }
}

/// Whether the sync alone would leave chats out: it tells what changes from
/// its cursor on, so a first start (no list yet) or one after longer than
/// `CATCH_UP_MS` needs the list itself.
fn needs_list(listed: bool, cursor: Option<u64>, now: u64) -> bool {
    !listed || cursor.is_none_or(|c| c + CATCH_UP_MS < now)
}

/// The most recent chats, as Teams lists them, into the cache and the page.
async fn list_chats(h: &AppHandle, app: &App, b: &Backend) -> Result<()> {
    let convs = b.client(app).await?.conversations().await?;
    let people = convs.iter().filter(|c| c.is_chat()).flat_map(|c| {
        let last = c.last_message.as_ref().and_then(|m| m.sender_mri()).map(str::to_string);
        [c.other_member(&app.me), last]
    });
    resolve(app, b, people.flatten().collect()).await;
    app.cache.set_meta(LISTED, "1")?;
    let _ = h.emit("synced", Synced { chats: chat_rows(app)?, messages: Vec::new() });
    Ok(())
}

async fn sync(h: AppHandle, b: Arc<Backend>) {
    let app = h.state::<App>();
    let now = chrono::Utc::now().timestamp_millis() as u64;
    let saved = app.cache.meta(SYNC_CURSOR).ok().flatten().and_then(|v| v.parse::<u64>().ok());
    let mut sync = ChatSync::new(saved.map_or(now, |c| c.clamp(now - CATCH_UP_MS, now)));
    let mut list = needs_list(app.cache.meta(LISTED).ok().flatten().is_some(), saved, now);
    // the bell's stream, as last seen: it comes with the chats
    let mut feed = None;
    loop {
        let tick = async {
            if list {
                list_chats(&h, &app, &b).await?;
                list = false;
            }
            sync.tick(&b.client(&app).await?).await
        };
        let failed = match tick.await {
            Ok(events) => {
                let _ = app.cache.set_meta(SYNC_CURSOR, &sync.cursor_ms().to_string());
                if !events.is_empty() {
                    deliver(&h, &app, &b, events).await;
                }
                let now = app.cache.conversation(ttuyrmsh_core::feed::FEED_ID).ok().flatten().and_then(|c| c.version);
                if std::mem::replace(&mut feed, now) != now {
                    let _ = h.emit("activity", ());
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
/// Names for the people (MRIs) not known yet.
pub(crate) async fn resolve(app: &App, b: &Backend, mris: Vec<String>) {
    let mut wanted: Vec<String> = mris.into_iter().filter(|m| app.names.read().is_ok_and(|n| n.real(m).is_none())).collect();
    wanted.sort();
    wanted.dedup();
    if wanted.is_empty() {
        return;
    }
    let mut names = app.names.read().map(|n| n.clone()).unwrap_or_default();
    let s = b.session.lock().await.clone();
    if names.resolve(&b.http, &s, wanted).await.is_ok() {
        if let Ok(mut n) = app.names.write() {
            *n = names;
        }
    }
}

#[derive(Serialize)]
pub struct Older {
    rows: Vec<crate::MessageRow>,
    /// false at the chat's first message
    more: bool,
}

/// The messages before `before`, oldest first: from the disk while the
/// cache's chain says it has no holes there, then Teams' own older pages
/// (which the cache keeps, the chain growing down with them).
#[tauri::command]
pub async fn older(h: AppHandle, conv: String, before: u64, limit: u32) -> Result<Older, String> {
    let app = h.state::<App>();
    let limit = limit.clamp(1, 200);
    let rows = |raw: &[ttuyrmsh_core::chatsvc::Message]| raw.iter().filter_map(|m| crate::row(&app, m)).collect::<Vec<_>>();
    let disk = || -> Result<Older, String> {
        let raw = app.cache.messages_before(&conv, Some(before), limit).map_err(err)?;
        Ok(Older { more: raw.len() as u32 >= limit, rows: rows(&raw) })
    };
    let (Some(chain), Ok(b)) = (app.cache.chain(&conv).map_err(err)?, live(&app)) else { return disk() };
    if before > chain.floor {
        let raw: Vec<_> = app
            .cache
            .messages_before(&conv, Some(before), limit)
            .map_err(err)?
            .into_iter()
            .filter(|m| m.sort_key().0 >= chain.floor)
            .collect();
        if !raw.is_empty() {
            return Ok(Older { rows: rows(&raw), more: true });
        }
    }
    let Some(link) = chain.link else { return Ok(Older { rows: Vec::new(), more: false }) };
    let client = b.client(&app).await.map_err(err)?;
    let page = client.older_page_tracked(&conv, &link).await.map_err(err)?;
    let raw: Vec<_> = page.messages.into_iter().filter(|m| m.sort_key().0 < before).collect();
    resolve(&app, &b, raw.iter().filter_map(|m| m.sender_mri().map(str::to_string)).collect()).await;
    let more = page.older.is_some();
    Ok(Older { rows: rows(&raw), more })
}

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
        .collect();
    resolve(app, b, wanted).await;
    let messages = events
        .into_iter()
        .filter_map(|e| {
            let (conversation, message, new) = match e {
                Event::NewMessage { conversation, message } => {
                    crate::alerts::message(app, &conversation, &message);
                    crate::alerts::meeting_bar(h, app, &conversation, &message);
                    (conversation, message, true)
                }
                Event::Changed { conversation, message, .. } => (conversation, message, false),
                Event::ReadElsewhere { .. } => return None,
            };
            Some(Changed { conv: conversation.id.clone(), new, row: row(app, &message)? })
        })
        .collect();
    let chats = chat_rows(app).unwrap_or_default();
    let _ = h.emit("synced", Synced { chats, messages });
}

// ---- what a message's menu does -------------------------------------------

pub(crate) async fn client_of(h: &AppHandle) -> Result<(Arc<Backend>, ChatClient), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let c = b.client(&app).await.map_err(err)?;
    Ok((b, c))
}

#[tauri::command]
pub async fn react(h: AppHandle, conv: String, id: String, key: String, add: bool) -> Result<(), String> {
    let (b, c) = client_of(&h).await?;
    // a name kept from before (the picker's recents had "eyes" for 1f440_eyes);
    // taking one back goes by the key it has
    let key = if key.contains(';') || !add { key } else { ttuyrmsh_core::reactions::key_of(&key).unwrap_or(key) };
    c.react(&conv, &id, &key, add).await.map_err(err)?;
    b.wake.notify_one();
    Ok(())
}

/// Replaces one of your messages; returns the new body as the page shows it.
#[tauri::command]
pub async fn edit(h: AppHandle, conv: String, id: String, html: String, people: Vec<Person>, images: Vec<Attachment>) -> Result<String, String> {
    let (b, c) = client_of(&h).await?;
    let name = b.session.lock().await.display_name.clone();
    let (mut body, mentions) = composed(&html, people);
    add_images(&h, &conv, &mut body, &images).await?;
    c.edit(&conv, &id, &body, &name, &mentions).await.map_err(err)?;
    b.wake.notify_one();
    Ok(crate::sanitize(&body))
}

#[tauri::command]
pub async fn delete(h: AppHandle, conv: String, id: String) -> Result<(), String> {
    let (b, c) = client_of(&h).await?;
    c.delete(&conv, &id).await.map_err(err)?;
    b.wake.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn save(h: AppHandle, conv: String, id: String, save: bool) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    c.set_saved(&conv, &id, save).await.map_err(err)
}

/// Ids of your saved messages.
#[tauri::command]
pub async fn saved_ids(h: AppHandle) -> Result<Vec<String>, String> {
    let (_, c) = client_of(&h).await?;
    Ok(c.saved().await.map_err(err)?.into_iter().map(|s| s.message_id).collect())
}

#[tauri::command]
pub async fn pin(h: AppHandle, conv: String, id: String, pin: bool) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    c.set_pinned(&conv, &id, pin).await.map_err(err)
}

#[tauri::command]
pub async fn remind(h: AppHandle, conv: String, id: String, at_ms: i64) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    c.remind(&conv, &id, at_ms).await.map_err(err)
}

pub(crate) fn cached_message(app: &App, conv: &str, id: u64) -> Result<ttuyrmsh_core::chatsvc::Message, String> {
    app.cache
        .messages_before(conv, Some(id + 1), 1)
        .map_err(err)?
        .into_iter()
        .find(|m| m.sort_key().0 == id)
        .ok_or_else(|| "not in the cache".to_string())
}

/// Unread from this message on (Teams' "Mark as unread").
#[tauri::command]
pub async fn mark_unread(h: AppHandle, conv: String, id: u64) -> Result<(), String> {
    let (b, c) = client_of(&h).await?;
    let app = h.state::<App>();
    let m = cached_message(&app, &conv, id)?;
    c.mark_unread(&conv, &m).await.map_err(err)?;
    if let Ok(mut r) = app.read_here.lock() {
        r.remove(&conv);
    }
    b.wake.notify_one();
    Ok(())
}

/// Forwards message `id` to `targets`, with `comment` (plain text) above
/// it, as Teams does.
#[tauri::command]
pub async fn forward(h: AppHandle, conv: String, id: String, targets: Vec<String>, comment: Option<String>) -> Result<(), String> {
    let (b, c) = client_of(&h).await?;
    let comment = comment.filter(|c| !c.trim().is_empty()).map(|c| {
        c.lines()
            .map(|l| format!("<p>{}</p>", if l.trim().is_empty() { "&nbsp;".to_string() } else { l.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }))
            .collect::<String>()
    });
    c.forward_many(&conv, &[id], &targets, comment.as_deref()).await.map_err(err)?;
    b.wake.notify_one();
    Ok(())
}

/// Earlier versions of a message, oldest first (edits, the deleted text).
#[tauri::command]
pub fn versions(h: AppHandle, conv: String, id: u64) -> Result<Vec<MessageRow>, String> {
    let app = h.state::<App>();
    let all = app.cache.versions(&conv, id).map_err(err)?;
    Ok(all
        .iter()
        .filter_map(|m| {
            // a deleted message's earlier versions still show their text
            let mut m = m.clone();
            if m.is_deleted() {
                m.properties["deletetime"] = serde_json::Value::Null;
            }
            row(&app, &m)
        })
        .collect())
}

/// A meeting chat's meeting, in the browser.
#[tauri::command]
pub async fn join(h: AppHandle, conv: String) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    let url = c.meeting_join_url(&conv).await.map_err(err)?.ok_or("this chat has no meeting")?;
    system::open_url(&url).map_err(err)
}

#[derive(Serialize)]
pub struct ChatInfo {
    pinned: Vec<String>,
    /// (MRI, the name shown here, their own: what a mention sends)
    members: Vec<(String, String, String)>,
    meeting: bool,
    /// how far each member has read: (MRI, ms), for "Seen" (chats of up to
    /// 20, as Teams)
    horizons: Vec<(String, u64)>,
}

/// "Seen" only in chats this small, as Teams.
const SEEN_MAX_MEMBERS: usize = 20;

#[tauri::command]
pub async fn chat_info(h: AppHandle, conv: String) -> Result<ChatInfo, String> {
    let (b, c) = client_of(&h).await?;
    let info = c.thread_info(&conv).await.map_err(err)?;
    if let Ok(mut s) = chat_sizes().lock() {
        s.insert(conv.clone(), info.members.len());
    }
    let horizons = if info.members.len() <= SEEN_MAX_MEMBERS && !conv.starts_with("48:") {
        c.read_horizons(&conv).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let app = h.state::<App>();
    let missing: Vec<String> = info.members.iter().filter(|m| app.names.read().is_ok_and(|n| n.real(m).is_none())).cloned().collect();
    if !missing.is_empty() {
        let mut names = app.names.read().map(|n| n.clone()).unwrap_or_default();
        let s = b.session.lock().await.clone();
        if names.resolve(&b.http, &s, missing).await.is_ok() {
            if let Ok(mut n) = app.names.write() {
                *n = names;
            }
        }
    }
    let names = app.names.read().map_err(|_| "names".to_string())?;
    Ok(ChatInfo {
        pinned: info.pinned,
        members: info.members.iter().map(|m| (m.clone(), names.get(m).unwrap_or("").to_string(), names.real(m).unwrap_or("").to_string())).collect(),
        meeting: info.meeting.is_some_and(|m| m.join_url.is_some()),
        horizons,
    })
}

/// The chat's files and links (its Shared tab), newest first, from the cache.
#[tauri::command]
pub async fn shared(h: AppHandle, conv: String) -> Result<Vec<ttuyrmsh_core::shared::SharedItem>, String> {
    let cache = h.state::<App>().cache.clone();
    tokio::task::spawn_blocking(move || ttuyrmsh_core::shared::read_shared(&cache, &conv)).await.map_err(|e| e.to_string())
}

/// Messages around `id` (it included), oldest first: where a jump lands.
/// Older pages come from Teams until it shows, as far as `pages`.
#[tauri::command]
pub async fn around(h: AppHandle, conv: String, id: u64, pages: u32) -> Result<Vec<crate::MessageRow>, String> {
    let app = h.state::<App>();
    let mut fetched = 0;
    loop {
        let before = app.cache.messages_before(&conv, Some(id + 1), 30).map_err(err)?;
        if before.last().is_some_and(|m| m.sort_key().0 == id) {
            let after = app.cache.messages_after(&conv, id, 30).map_err(err)?;
            return Ok(before.iter().chain(after.iter()).filter_map(|m| crate::row(&app, m)).collect());
        }
        // not on the disk: Teams' older pages, down the chain
        let chain = app.cache.chain(&conv).map_err(err)?;
        let Some(link) = chain.filter(|c| c.floor > id).and_then(|c| c.link) else { return Ok(Vec::new()) };
        if fetched >= pages {
            return Ok(Vec::new());
        }
        fetched += 1;
        let b = live(&app)?;
        b.client(&app).await.map_err(err)?.older_page_tracked(&conv, &link).await.map_err(err)?;
    }
}

/// The original of an image (`data-full`, base64url), in the system's viewer.
#[tauri::command]
pub async fn open_image(h: AppHandle, full: String) -> Result<(), String> {
    let url = String::from_utf8(B64.decode(full).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let app = h.state::<App>();
    let b = live(&app)?;
    let s = fresh_session(&b).await?;
    let path = media::fetch_original(&b.http, &s, &url).await.map_err(err)?;
    system::open_file(&path).map_err(err)
}

/// A shared file: downloaded to the downloads folder, then opened.
#[tauri::command]
pub async fn open_file(h: AppHandle, url: String, name: String) -> Result<String, String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let token = b.session.lock().await.token_for(&b.http, share::GRAPH_RESOURCE).await.map_err(err)?;
    let dir = share::downloads_dir().map_err(err)?;
    let path = share::download(&b.http, &token, &url, &name, &dir).await.map_err(err)?;
    system::open_file(&path).map_err(err)?;
    Ok(path.to_string_lossy().into_owned())
}

pub(crate) async fn fresh_session(b: &Backend) -> Result<Session, String> {
    let mut s = b.session.lock().await;
    s.ensure_fresh(&b.http).await.map_err(err)?;
    Ok(s.clone())
}

fn photo(found: Result<Option<Vec<u8>>, String>) -> tauri::http::Response<Vec<u8>> {
    let r = tauri::http::Response::builder();
    match found {
        Ok(Some(bytes)) => {
            let kind = ttuyrmsh_core::upload::image_kind(&bytes).unwrap_or("jpeg");
            r.header("Content-Type", format!("image/{kind}")).header("Cache-Control", "max-age=86400").body(bytes).unwrap()
        }
        Ok(None) => r.status(404).body(Vec::new()).unwrap(),
        Err(_) => r.status(503).body(Vec::new()).unwrap(),
    }
}

/// The first chats are drawn before we are connected: their photos wait for it.
async fn connected(h: &AppHandle) -> Result<Arc<Backend>, String> {
    for _ in 0..60 {
        if let Ok(b) = live(&h.state::<App>()) {
            return Ok(b);
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    Err("offline".into())
}

/// A person's photo: what is kept, at once; an old one is asked for again
/// meanwhile, for the next time.
async fn person_photo(h: &AppHandle, who: &str, big: bool) -> Result<Option<Vec<u8>>, String> {
    use ttuyrmsh_core::photos::{self, Kept};
    async fn ask(h: AppHandle, who: String, big: bool) -> Result<Option<Vec<u8>>, String> {
        connected(&h).await?;
        let (b, token) = crate::panels::graph_token(&h).await?;
        photos::person(&b.http, &token, &who, big).await.map_err(err)
    }
    if !photos::is_person(who) {
        return Ok(None);
    }
    // the same person asked for twice at once (two forwards of theirs):
    // one question to Graph, the second waits and reads what it kept
    static ASKING: std::sync::Mutex<Vec<(String, Arc<tokio::sync::Mutex<()>>)>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{big}:{}", who.to_ascii_lowercase());
    let turn = {
        let mut asking = ASKING.lock().map_err(|_| "photos".to_string())?;
        asking.retain(|(_, m)| Arc::strong_count(m) > 1);
        match asking.iter().find(|(k, _)| *k == key) {
            Some((_, m)) => m.clone(),
            None => {
                let m = Arc::new(tokio::sync::Mutex::new(()));
                asking.push((key, m.clone()));
                m
            }
        }
    };
    let _turn = turn.lock().await;
    match photos::person_kept(who, big) {
        Kept::Known(found, old) => {
            if old {
                tauri::async_runtime::spawn(ask(h.clone(), who.to_string(), big));
            }
            Ok(found)
        }
        Kept::Unknown => ask(h.clone(), who.to_string(), big).await,
    }
}

async fn group_picture(h: &AppHandle, url: &str) -> Result<Option<Vec<u8>>, String> {
    use ttuyrmsh_core::photos::{self, Kept};
    if let Kept::Known(found, _) = photos::group_kept(url) {
        return Ok(found);
    }
    let b = connected(h).await?;
    let s = fresh_session(&b).await?;
    photos::group(&b.http, &s, url).await.map_err(err)
}

/// Serves `media://localhost/<base64url>`: an image of a message, fetched
/// once (with the token only for Teams' own media) and kept in the private
/// image folder. The page asks only for images on screen.
pub async fn media_response(h: &AppHandle, path: &str) -> tauri::http::Response<Vec<u8>> {
    let fail = |code: u16| tauri::http::Response::builder().status(code).body(Vec::new()).unwrap();
    if let Some(id) = path.strip_prefix("/emoji/") {
        let app = h.state::<App>();
        return match ttuyrmsh_core::emoji::picture(app.live.get().map(|b| &b.http), id).await {
            Ok(Some(bytes)) => tauri::http::Response::builder()
                .header("Content-Type", "image/png")
                .header("Cache-Control", "max-age=31536000, immutable")
                .body(bytes)
                .unwrap(),
            _ => fail(404),
        };
    }
    if let Some(who) = path.strip_prefix("/person/") {
        let (who, big) = who.strip_prefix("big/").map_or((who, false), |w| (w, true));
        return photo(person_photo(h, who, big).await);
    }
    if let Some(url) = path.strip_prefix("/group/").and_then(|u| B64.decode(u).ok()).and_then(|v| String::from_utf8(v).ok()) {
        return photo(group_picture(h, &url).await);
    }
    if let Some(file) = path.strip_prefix("/pasted/") {
        let Some(bytes) = crate::paste::kept(file) else { return fail(404) };
        let kind = ttuyrmsh_core::upload::image_kind(&bytes).unwrap_or("png");
        return tauri::http::Response::builder().header("Content-Type", format!("image/{kind}")).body(bytes).unwrap();
    }
    let Some(url) = B64.decode(path.trim_start_matches('/')).ok().and_then(|v| String::from_utf8(v).ok()) else {
        return fail(400);
    };
    let app = h.state::<App>();
    let Ok(b) = live(&app) else { return fail(503) };
    let Ok(s) = fresh_session(&b).await else { return fail(503) };
    let Ok(file) = media::fetch_image(&b.http, &s, &url).await else { return fail(502) };
    let Ok(bytes) = std::fs::read(&file) else { return fail(500) };
    let ty = match file.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        _ => "image/jpeg",
    };
    tauri::http::Response::builder()
        .header("Content-Type", ty)
        .header("Cache-Control", "max-age=86400")
        .body(bytes)
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::outgoing;

    #[test]
    fn a_nickname_is_never_sent() {
        let mut names = ttuyrmsh_core::profiles::Names::default();
        names.insert("8:orgid:ana".into(), "Ana Souza".into());
        names.set_nicks([("8:orgid:ana".to_string(), "Aninha".to_string()), ("8:orgid:bia".to_string(), "Bibi".to_string())].into());
        assert_eq!(super::public_name(&names, "8:orgid:ana", || None), "Ana Souza");
        assert_eq!(super::public_name(&names, "8:orgid:bia", || Some("Bia Rocha".into())), "Bia Rocha");
        assert_eq!(super::public_name(&names, "8:orgid:bia", || None), "");
    }

    #[test]
    fn the_whole_list_on_a_first_start_or_after_long() {
        let now = 1_800_000_000_000;
        assert!(super::needs_list(false, None, now));
        // a start before this was asked left a cursor and half a list
        assert!(super::needs_list(false, Some(now - 1000), now));
        assert!(!super::needs_list(true, Some(now - 1000), now));
        assert!(super::needs_list(true, Some(now - super::CATCH_UP_MS - 1), now));
    }

    #[test]
    fn an_edit_keeps_the_images() {
        let img = r#"<img src="https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-br-d1-ab/views/imgo" width="600" height="400" alt="image" id="0-br-d1-ab" itemscope="png" itemtype="http://schema.skype.com/AMSImage">"#;
        let sent = format!("<p>a {img} b</p>");
        assert_eq!(outgoing(&crate::sanitize(&sent)), sent);
        assert_eq!(ttuyrmsh_core::upload::references(&sent), ["0-br-d1-ab"]);
        // not Teams' own: its text, as before
        let web = crate::sanitize(r#"<p><img src="https://example.com/v1/objects/0-a/views/imgo"></p>"#);
        assert_eq!(outgoing(&web), "<p>image</p>");
    }

    #[test]
    fn the_editor_html_becomes_what_teams_sends() {
        assert_eq!(outgoing("oi"), "<p>oi</p>");
        assert_eq!(outgoing("<div><b>a</b></div><div><br></div><div>b</div>"), "<p><b>a</b></p><p>&nbsp;</p><p>b</p>");
        assert_eq!(outgoing(r#"<p style="color:red" onclick="x()">a<script>x()</script></p>"#), "<p>a</p>");
        assert_eq!(outgoing(r#"<a href="https://x.y" target="_blank">l</a>"#), r#"<a href="https://x.y">l</a>"#);
        assert_eq!(outgoing(r#"<a href="javascript:x()">l</a>"#), "<a>l</a>");
        let yes = outgoing(r#"<div>a <img class="emoji" data-id="yes-tone2" alt="👍🏼" src="media://localhost/emoji/yes-tone2"><img src="https://x.y/z.png" alt="z"></div>"#);
        assert!(yes.contains(r#"itemid="yes-tone2""#) && yes.contains("20_f_s3.png") && yes.ends_with("</span>z</p>"), "{yes}");
        let back = crate::sanitize(&yes);
        assert!(back.contains(r#"class="emoji""#) && back.contains(r#"data-id="yes-tone2""#) && back.contains(r#"alt="👍🏼""#), "{back}");
        // a pasted image keeps its place until it is uploaded
        let mut body = outgoing(r#"<div>a <img class="att" data-at="0" src="media://localhost/pasted/x.png"> b</div>"#);
        assert_eq!(body, r#"<p>a <img data-at="0"> b</p>"#);
        super::place_image(&mut body, Some(0), r#"<p><img id="0-a"></p>"#);
        super::place_image(&mut body, None, r#"<p><img id="0-b"></p>"#);
        assert_eq!(body, r#"<p>a <img id="0-a"> b</p><p><img id="0-b"></p>"#);
        assert_eq!(outgoing("<ul><li>a</li></ul><blockquote>q</blockquote>"), "<ul><li>a</li></ul><blockquote>q</blockquote>");
    }
}
