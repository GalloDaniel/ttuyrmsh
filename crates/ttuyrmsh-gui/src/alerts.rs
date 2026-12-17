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
