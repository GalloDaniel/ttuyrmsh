//! Desktop notifications, as the TUI's: a message from someone else (a
//! muted chat only for an @ to you; not the chat you are looking at), a
//! call someone started, a meeting about to begin. Nothing for what
//! arrived while closed. `TTUYRMSH_GUI_NO_NOTIFY` turns them off.

use std::collections::HashSet;
use std::sync::Mutex;

use chrono::Utc;
use tauri::{AppHandle, Manager};
use ttuyrmsh_core::activity::Activity;
use ttuyrmsh_core::calendar;
use ttuyrmsh_core::chatsvc::{Conversation, ConversationKind, Message};
use ttuyrmsh_core::notify::desktop_notify;
use ttuyrmsh_core::profiles::Names;

use crate::App;

/// What the page shows: the open chat, and whether the window has focus.
#[derive(Default)]
pub struct Viewing {
    conv: Option<String>,
    focused: bool,
}

pub static VIEWING: Mutex<Viewing> = Mutex::new(Viewing { conv: None, focused: false });

fn on() -> bool {
    std::env::var_os("TTUYRMSH_GUI_NO_NOTIFY").is_none()
}

/// What the settings say (the page sends them at start and on change).
pub struct Prefs {
    /// "all", "mentions" (and calls in a 1:1) or "off"
    chats: String,
    meetings: bool,
    /// the message's text in the notification
    preview: bool,
    /// your status is Do not disturb (or presenting): nothing but @ you
    dnd: bool,
}

pub static PREFS: Mutex<Prefs> = Mutex::new(Prefs { chats: String::new(), meetings: true, preview: true, dnd: false });

#[tauri::command]
pub fn notify_prefs(chats: String, meetings: bool, preview: bool, dnd: bool) {
    if let Ok(mut p) = PREFS.lock() {
        *p = Prefs { chats, meetings, preview, dnd };
    }
}

/// The page tells what it shows (on opening a chat, on focus and blur).
#[tauri::command]
pub fn viewing(conv: Option<String>, focused: bool) {
    if let Ok(mut v) = VIEWING.lock() {
        *v = Viewing { conv, focused };
    }
}

/// Someone is calling us (the push ring): a notification (unless they are
/// all off, or Do not disturb), and the page offers to answer in Teams web.
pub fn ringing(h: &AppHandle, call: &ttuyrmsh_core::trouter::IncomingCall) {
    use tauri::Emitter;
    let app = h.state::<App>();
    let name = app.names.read().ok().and_then(|n| n.get(&call.from).map(str::to_string)).filter(|n| !n.is_empty()).unwrap_or_else(|| call.name.clone());
    let kind = if call.video { "video call" } else { "call" };
    let quiet = PREFS.lock().map(|p| p.chats == "off" || p.dnd).unwrap_or(false);
    if on() && !quiet {
        desktop_notify(&format!("📞 {name} is calling you"), "", &format!("{kind} · answer in Teams"));
    }
    let conv = (!call.group).then(|| ttuyrmsh_core::chatsvc::one_on_one_id(&app.me, &call.from));
    let _ = h.emit("ring", serde_json::json!({ "name": name, "video": call.video, "conv": conv }));
}

/// A new message came: notify when it is news.
pub fn message(app: &App, c: &Conversation, m: &Message) {
    if !on() {
        return;
    }
    let looking = VIEWING.lock().is_ok_and(|v| v.focused && v.conv.as_deref() == Some(c.id.as_str()));
    let Ok(names) = app.names.read() else { return };
    if let Some((title, who, text)) = news(&app.me, &names, c, m, looking, crate::started_ms()) {
        let Ok(p) = PREFS.lock() else { return };
        let at_me = title.starts_with("@ ") || title.starts_with("📞");
        if p.chats == "off" || ((p.chats == "mentions" || p.dnd) && !at_me) {
            return;
        }
        desktop_notify(&title, &who, if p.preview { &text } else { "…" });
    }
}

/// (title, who, text) when message `m` of chat `c` is news: not yours,
/// not from before `since_ms`, not in the chat you are `looking` at, and
/// in a muted chat only an @ to you (or a call in a 1:1).
fn news(me: &str, names: &Names, c: &Conversation, m: &Message, looking: bool, since_ms: u64) -> Option<(String, String, String)> {
    if m.sort_key().0 < since_ms {
        return None;
    }
    let title = c.title(me, names);
    let name_of = |mri: &str| names.get(mri).map(str::to_string).or_else(|| m.imdisplayname.clone()).unwrap_or_else(|| "Someone".into());
    if let Some(Activity::CallStarted { by }) = m.activity() {
        let quiet = c.is_muted() && c.kind() != ConversationKind::OneOnOne;
        return (by != me && !quiet).then(|| (format!("📞 {title}"), name_of(&by), "started a call".to_string()));
    }
    let sender = m.sender_mri()?;
    if sender == me || !m.is_chat() || looking {
        return None;
    }
    let at_me = m.mentions(me);
    if c.is_muted() && !at_me {
        return None;
    }
    Some((if at_me { format!("@ {title}") } else { title }, name_of(sender), m.preview()))
}

/// Meetings about to begin, at their reminder: the next day's events from
/// Outlook every 15 minutes, checked every 30 s.
pub async fn meetings(h: AppHandle) {
    if !on() {
        return;
    }
    let mut events: Vec<calendar::Event> = Vec::new();
    let mut fetched: Option<std::time::Instant> = None;
    let mut reminded: HashSet<String> = HashSet::new();
    loop {
        if fetched.is_none_or(|t| t.elapsed().as_secs() >= 15 * 60) {
            if let Some(b) = h.state::<App>().live.get().cloned() {
                let token = {
                    let mut s = b.session.lock().await;
                    match s.ensure_fresh(&b.http).await {
                        Ok(_) => s.token_for(&b.http, ttuyrmsh_core::share::GRAPH_RESOURCE).await.ok(),
                        Err(_) => None,
                    }
                };
                if let Some(token) = token {
                    let now = Utc::now();
                    if let Ok(found) = calendar::events(&b.http, &token, now - chrono::Duration::hours(1), now + chrono::Duration::days(1)).await {
                        events = found.into_iter().map(|(e, _)| e).collect();
                        fetched = Some(std::time::Instant::now());
                    }
                }
            }
        }
        let now = Utc::now();
        for e in &events {
            let Some(min) = e.reminder else { continue };
            if !PREFS.lock().is_ok_and(|p| p.meetings && !p.dnd) || !e.counts() || e.all_day || now < e.start - chrono::Duration::minutes(min) || now >= e.start || !reminded.insert(e.id.clone()) {
                continue;
            }
            let left = (e.start - now).num_minutes().max(0) + 1;
            desktop_notify(&format!("📅 {}", e.subject), "", &format!("in {left} min"));
        }
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ME: &str = "8:orgid:me";

    fn chat(muted: bool) -> Conversation {
        serde_json::from_value(json!({
            "id": "19:g@thread.v2",
            "threadProperties": { "topic": "Projeto", "threadType": "chat" },
            "properties": { "alerts": if muted { "false" } else { "true" } },
        }))
        .unwrap()
    }

    fn msg(id: u64, from: &str, html: &str) -> Message {
        serde_json::from_value(json!({
            "id": id.to_string(), "messagetype": "RichText/Html", "content": html, "imdisplayname": "Ana",
            "from": format!("https://x/v1/users/ME/contacts/{from}"), "properties": {},
        }))
        .unwrap()
    }

    #[test]
    fn news_is_from_others_after_start_and_not_where_you_look() {
        let names = Names::default();
        let from_ana = msg(200, "8:orgid:ana", "<p>oi</p>");
        let got = news(ME, &names, &chat(false), &from_ana, false, 100).unwrap();
        assert_eq!((got.0.as_str(), got.1.as_str(), got.2.as_str()), ("Projeto", "Ana", "oi"));
        // catch-up, yours, the chat you look at, a muted chat
        assert!(news(ME, &names, &chat(false), &from_ana, false, 300).is_none());
        assert!(news(ME, &names, &chat(false), &msg(200, ME, "<p>eu</p>"), false, 100).is_none());
        assert!(news(ME, &names, &chat(false), &from_ana, true, 100).is_none());
        assert!(news(ME, &names, &chat(true), &from_ana, false, 100).is_none());
        // ...but an @ to you comes through a mute
        let at_me = msg(200, "8:orgid:ana", &format!(r#"<p><span itemtype="http://schema.skype.com/Mention" itemid="0">Você</span></p>"#));
        let mut at_me = at_me;
        at_me.properties = json!({ "mentions": json!([{ "mri": ME, "itemid": "0" }]).to_string() });
        assert_eq!(news(ME, &names, &chat(true), &at_me, false, 100).map(|n| n.0), Some("@ Projeto".to_string()));
    }
}

// ---- "Meeting started": the bar across the top, as Teams' ---------------------------

/// How long a meeting's call counts as on without its end coming.
const CALL_ON_MS: u64 = 4 * 3600 * 1000;

#[derive(serde::Serialize, Clone)]
pub struct MeetingOn {
    conv: String,
    title: String,
    /// when its call started (ms)
    at: u64,
    on: bool,
}

/// A meeting chat's call started (true) or ended (false), by someone else.
fn meeting_call(me: &str, c: &Conversation, m: &Message) -> Option<bool> {
    if c.kind() != ConversationKind::Meeting {
        return None;
    }
    match m.activity()? {
        Activity::CallStarted { by } => (by != me).then_some(true),
        Activity::CallEnded { .. } => Some(false),
        _ => None,
    }
}

/// A new message came: tells the page when it starts or ends a meeting's call.
pub fn meeting_bar(h: &AppHandle, app: &App, c: &Conversation, m: &Message) {
    use tauri::Emitter;
    let Some(on) = meeting_call(&app.me, c, m) else { return };
    let Ok(names) = app.names.read() else { return };
    let _ = h.emit("meeting_call", MeetingOn { conv: c.id.clone(), title: c.title(&app.me, &names), at: m.sort_key().0, on });
}

/// The meetings whose call is on now, from the cache (newest first): for
/// the bar when the app opens during one.
#[tauri::command]
pub fn meetings_on(h: AppHandle) -> Vec<MeetingOn> {
    let app = h.state::<App>();
    let now = Utc::now().timestamp_millis().max(0) as u64;
    let Ok(convs) = app.cache.conversations(crate::CHATS) else { return Vec::new() };
    let Ok(names) = app.names.read() else { return Vec::new() };
    let mut on: Vec<MeetingOn> = convs
        .iter()
        .filter(|c| c.kind() == ConversationKind::Meeting && now.saturating_sub(c.last_message_ms()) < CALL_ON_MS)
        .filter_map(|c| {
            let recent = app.cache.messages_before(&c.id, None, 40).ok()?;
            // the newest start or end of its call
            let (m, started) = recent.iter().rev().find_map(|m| meeting_call(&app.me, c, m).map(|s| (m, s)))?;
            let at = m.sort_key().0;
            (started && now.saturating_sub(at) < CALL_ON_MS).then(|| MeetingOn { conv: c.id.clone(), title: c.title(&app.me, &names), at, on: true })
        })
        .collect();
    on.sort_by(|a, b| b.at.cmp(&a.at));
    on
}

#[cfg(test)]
mod meeting_tests {
    use super::*;
    use serde_json::json;

    fn conv(id: &str) -> Conversation {
        serde_json::from_value(json!({ "id": id, "threadProperties": { "threadType": "meeting" } })).unwrap()
    }
    fn event(content: &str, from: &str) -> Message {
        serde_json::from_value(json!({ "id": "1", "messagetype": "Event/Call", "content": content, "from": format!("https://x/v1/users/ME/contacts/{from}") })).unwrap()
    }

    #[test]
    fn a_meetings_call() {
        let started = event(r#"<partlist type="started" alt=""><part identity="8:orgid:a"></part></partlist>"#, "8:orgid:a");
        let ended = event(r#"<partlist type="ended" alt=""><part identity="8:orgid:a"><duration>60</duration></part></partlist><ended/>"#, "8:orgid:a");
        let meeting = conv("19:meeting_x@thread.v2");
        assert_eq!(meeting_call("8:orgid:me", &meeting, &started), Some(true));
        assert_eq!(meeting_call("8:orgid:me", &meeting, &ended), Some(false));
        // one you started yourself: you are in it
        assert_eq!(meeting_call("8:orgid:a", &meeting, &started), None);
    }
}
