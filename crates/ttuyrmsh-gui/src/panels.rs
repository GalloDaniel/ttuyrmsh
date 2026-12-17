//! The panels beside the chats, as the TUI has them: Saved (with our own
//! due dates), Reminders, scheduled messages, the call log and the
//! calendar; and the bell's Activity.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tauri::{AppHandle, Manager};
use ttuyrmsh_core::calendar::{self, Response};
use ttuyrmsh_core::{due, feed, reactions, share};

use crate::live::{client_of, err, live, resolve};
use crate::{App, MessageRow};

/// The chats' titles, for items that only carry an id.
fn titles(app: &App) -> HashMap<String, String> {
    let Ok(names) = app.names.read() else { return HashMap::new() };
    app.cache.conversations(5000).unwrap_or_default().into_iter().map(|c| (c.id.clone(), c.title(&app.me, &names))).collect()
}

// ---- activity --------------------------------------------------------------

#[derive(Serialize)]
pub struct ActivityRow {
    id: String,
    at_ms: i64,
    /// "mention", "reaction", "reply", "meeting" or "other"
    kind: &'static str,
    sub: String,
    conv: Option<String>,
    msg: Option<String>,
    /// the chat's title, as the list has it
    title: Option<String>,
    name: String,
    /// who did it, for their photo
    mri: Option<String>,
    /// how many did it
    count: u32,
    preview: String,
    read: bool,
    /// a reaction: its emoji and its picture (media://)
    emoji: Option<String>,
    picture: Option<String>,
    start_ms: Option<i64>,
    event: Option<String>,
}

#[derive(Serialize)]
pub struct ActivityList {
    items: Vec<ActivityRow>,
    /// when Teams' own Activity was last looked at (ms)
    seen_ms: u64,
}

/// What Teams' bell lists, the latest first. Reading only: what you open
/// here stays unread in Teams' own Activity.
#[tauri::command]
pub async fn activity_list(h: AppHandle) -> Result<ActivityList, String> {
    let (b, c) = client_of(&h).await?;
    let app = h.state::<App>();
    let list = c.activity_feed().await.map_err(err)?;
    let titles = titles(&app);
    let names = app.names.read().map_err(|_| "names")?;
    let items = list
        .into_iter()
        .map(|i| {
            let reaction = i.kind == feed::Kind::Reaction;
            ActivityRow {
                kind: match i.kind {
                    feed::Kind::Mention => "mention",
                    feed::Kind::Reaction => "reaction",
                    feed::Kind::Reply => "reply",
                    feed::Kind::Meeting => "meeting",
                    feed::Kind::Other => "other",
                },
                title: i.conversation.as_ref().and_then(|c| titles.get(c).cloned()).or(i.topic),
                name: i.mri.as_deref().and_then(|m| names.get(m)).map(str::to_string).unwrap_or(i.name),
                mri: i.mri,
                emoji: reaction.then(|| reactions::emoji_for(&i.sub)),
                picture: reaction.then(|| reactions::custom_picture(&i.sub, b.ams.as_deref()).map(|u| crate::media_url(&u)).or_else(|| crate::reaction_src(&i.sub))).flatten(),
                id: i.id,
                at_ms: i.at_ms,
                sub: i.sub,
                conv: i.conversation,
                msg: i.message_id,
                count: i.count,
                preview: i.preview,
                read: i.read,
                start_ms: i.start_ms,
                event: i.event,
            }
        })
        .collect();
    let seen_ms = app.cache.conversation(feed::FEED_ID).ok().flatten().map_or(0, |c| c.read_at_ms());
    Ok(ActivityList { items, seen_ms })
}

// ---- saved -----------------------------------------------------------------

#[derive(Serialize)]
pub struct SavedRow {
    conv: String,
    title: String,
    id: String,
    saved_ms: u64,
    /// our due date ("2026-12-20"), only here
    due: Option<String>,
    /// the message, when it could be read
    row: Option<MessageRow>,
}

/// Your saved messages, newest saved first.
#[tauri::command]
pub async fn saved_list(h: AppHandle) -> Result<Vec<SavedRow>, String> {
    let (b, c) = client_of(&h).await?;
    let app = h.state::<App>();
    let refs = c.saved().await.map_err(err)?;
    let dues: HashMap<String, String> = app.cache.own("due").unwrap_or_default().into_iter().collect();
    let mut out = Vec::new();
    let mut fetched = Vec::new();
    for r in refs.iter().take(200) {
        let id: u64 = r.message_id.parse().unwrap_or(0);
        let m = match crate::live::cached_message(&app, &r.conversation, id) {
            Ok(m) => Some(m),
            // not on the disk: read from Teams (a few at a time is enough)
            Err(_) if fetched.len() < 60 => {
                let m = c.message(&r.conversation, &r.message_id).await.ok();
                fetched.extend(m.iter().filter_map(|m| m.sender_mri().map(str::to_string)));
                m
            }
            Err(_) => None,
        };
        out.push((r.clone(), m));
    }
    resolve(&app, &b, fetched).await;
    let titles = titles(&app);
    Ok(out
        .into_iter()
        .map(|(r, m)| SavedRow {
            title: titles.get(&r.conversation).cloned().or(r.topic.clone()).unwrap_or_else(|| "Chat".into()),
            due: dues.get(&due::key(&r.conversation, &r.message_id)).cloned(),
            row: m.as_ref().and_then(|m| crate::row(&app, m)),
            conv: r.conversation,
            id: r.message_id,
            saved_ms: r.saved_ms,
        })
        .collect())
}

/// A saved message's due date, as typed ("tomorrow", "+3", "fri",
/// "20/12"); empty takes it away. The date kept, or none.
#[tauri::command]
pub fn set_due(h: AppHandle, conv: String, id: String, date: String) -> Result<Option<String>, String> {
    let app = h.state::<App>();
    let key = due::key(&conv, &id);
    if date.trim().is_empty() {
        app.cache.set_own("due", &key, &[]).map_err(err)?;
        return Ok(None);
    }
    let today = chrono::Local::now().date_naive();
    let d = due::parse(&date, today).ok_or("not a date: try tomorrow, +3, fri or 20/12")?;
    let text = d.format("%Y-%m-%d").to_string();
    app.cache.set_own("due", &key, std::slice::from_ref(&text)).map_err(err)?;
    Ok(Some(text))
}

// ---- reminders -------------------------------------------------------------

#[derive(Serialize)]
pub struct ReminderRow {
    item_id: String,
    conv: String,
    title: String,
    id: String,
    sender: String,
    preview: String,
    due_ms: i64,
    done_ms: i64,
}

#[tauri::command]
pub async fn reminders_list(h: AppHandle) -> Result<Vec<ReminderRow>, String> {
    let (_, c) = client_of(&h).await?;
    let app = h.state::<App>();
    let titles = titles(&app);
    let mut list = c.reminders().await.map_err(err)?;
    list.sort_by_key(|r| (r.is_done(), r.due_ms));
    Ok(list
        .into_iter()
        .map(|r| ReminderRow {
            title: r.topic.clone().or_else(|| titles.get(&r.conversation).cloned()).unwrap_or_else(|| "Chat".into()),
            sender: r.sender.unwrap_or_default(),
            preview: r.preview.unwrap_or_default(),
            item_id: r.item_id,
            conv: r.conversation,
            id: r.message_id,
            due_ms: r.due_ms,
            done_ms: r.done_ms,
        })
        .collect())
}

/// Teams' "Mark as completed".
#[tauri::command]
pub async fn reminder_done(h: AppHandle, conv: String, id: String) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    c.complete_reminder(&conv, &id).await.map_err(err)
}

/// Teams' "Remove reminder".
#[tauri::command]
pub async fn reminder_remove(h: AppHandle, conv: String, id: String) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    // already gone (taken away a moment ago): nothing to do
    let Some(r) = c.reminders().await.map_err(err)?.into_iter().find(|r| r.conversation == conv && r.message_id == id) else { return Ok(()) };
    c.remove_reminder(&r).await.map_err(err)
}

// ---- scheduled messages ----------------------------------------------------

#[derive(Serialize)]
pub struct ScheduledRow {
    id: String,
    conv: String,
    at_ms: i64,
    html: String,
}

/// What waits to be sent, every chat, soonest first.
#[tauri::command]
pub async fn scheduled_list(h: AppHandle) -> Result<Vec<ScheduledRow>, String> {
    let (_, c) = client_of(&h).await?;
    Ok(c.scheduled()
        .await
        .map_err(err)?
        .into_iter()
        .map(|s| ScheduledRow { at_ms: s.send_at.timestamp_millis(), html: crate::sanitize(&s.html), id: s.id, conv: s.conv })
        .collect())
}

#[tauri::command]
pub async fn scheduled_cancel(h: AppHandle, id: String) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    c.cancel_scheduled(&id).await.map_err(err)
}

/// A waiting message's new text (the composer's HTML) and time.
#[tauri::command]
pub async fn scheduled_edit(h: AppHandle, id: String, html: String, people: Vec<crate::live::Person>, images: Vec<crate::live::Attachment>, at_ms: i64) -> Result<(), String> {
    let (b, c) = client_of(&h).await?;
    let app = h.state::<App>();
    let s = c.scheduled().await.map_err(err)?.into_iter().find(|s| s.id == id).ok_or("it was sent or cancelled")?;
    let (mut body, mentions) = crate::live::composed(&html, people);
    crate::live::add_images(&h, &s.conv, &mut body, &images).await?;
    let name = b.session.lock().await.display_name.clone();
    let at = DateTime::<Utc>::from_timestamp_millis(at_ms).ok_or("a bad time")?;
    c.update_scheduled(&s, &app.me, &name, &body, &mentions, at).await.map_err(err)
}

/// Your 1:1 chat with someone (Notes for yourself): its id and title. A
/// new one is made by its first message.
#[tauri::command]
pub fn chat_with(h: AppHandle, mri: String) -> (String, String) {
    let app = h.state::<App>();
    let id = if mri == app.me {
        ttuyrmsh_core::chatsvc::NOTES_ID.to_string()
    } else {
        ttuyrmsh_core::chatsvc::one_on_one_id(&app.me, &mri)
    };
    let title = app.names.read().ok().and_then(|n| n.get(&mri).map(str::to_string)).unwrap_or_else(|| "Chat".into());
    (id, title)
}

// ---- calendar ----------------------------------------------------------------

#[derive(Serialize)]
pub struct EventRow {
    id: String,
    subject: String,
    start_ms: i64,
    end_ms: i64,
    all_day: bool,
    cancelled: bool,
    show_as: String,
    /// "organizer", "accepted", "tentative", "declined", "none"
    response: &'static str,
    organizer: String,
    location: String,
    join_url: Option<String>,
    chat: Option<String>,
    web_link: Option<String>,
    attendees: usize,
    people: Vec<String>,
    /// (name, address, answer)
    guests: Vec<(String, String, String)>,
    recurring: bool,
    preview: String,
}

fn response_name(r: Response) -> &'static str {
    match r {
        Response::Organizer => "organizer",
        Response::Accepted => "accepted",
        Response::Tentative => "tentative",
        Response::Declined => "declined",
        Response::None => "none",
    }
}

pub(crate) async fn graph_token(h: &AppHandle) -> Result<(std::sync::Arc<crate::live::Backend>, String), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let token = {
        let mut s = b.session.lock().await;
        s.ensure_fresh(&b.http).await.map_err(err)?;
        s.token_for(&b.http, share::GRAPH_RESOURCE).await.map_err(err)?
    };
    Ok((b, token))
}

/// Your events in [from, to) (ms), from Outlook; the cache keeps them.
#[tauri::command]
pub async fn agenda(h: AppHandle, from_ms: i64, to_ms: i64) -> Result<Vec<EventRow>, String> {
    let app = h.state::<App>();
    let ts = |ms| DateTime::<Utc>::from_timestamp_millis(ms).ok_or("a bad time");
    let found = match graph_token(&h).await {
        Ok((b, token)) => {
            let found = calendar::events(&b.http, &token, ts(from_ms)?, ts(to_ms)?).await.map_err(err)?;
            let rows: Vec<_> =
                found.iter().map(|(e, raw)| (e.id.clone(), e.start.timestamp_millis(), e.end.timestamp_millis(), raw.clone())).collect();
            let _ = app.cache.put_events(from_ms, to_ms, &rows);
            found.into_iter().map(|(e, _)| e).collect()
        }
        // offline: what the cache has
        Err(_) => app.cache.events(from_ms, to_ms).map_err(err)?.iter().filter_map(calendar::Event::from_graph).collect::<Vec<_>>(),
    };
    Ok(found
        .into_iter()
        .map(|e| EventRow {
            start_ms: e.start.timestamp_millis(),
            end_ms: e.end.timestamp_millis(),
            response: response_name(e.response),
            id: e.id,
            subject: e.subject,
            all_day: e.all_day,
            cancelled: e.cancelled,
            show_as: e.show_as,
            organizer: e.organizer,
            location: e.location,
            join_url: e.join_url,
            chat: e.chat,
            web_link: e.web_link,
            attendees: e.attendees,
            people: e.people,
            guests: e.guests.into_iter().map(|g| (g.name, g.email, g.response)).collect(),
            recurring: e.recurring,
            preview: e.preview,
        })
        .collect())
}

/// Accept, tentative or decline, with an optional message to the organizer.
#[tauri::command]
pub async fn respond(h: AppHandle, id: String, answer: String, comment: Option<String>) -> Result<(), String> {
    let r = match answer.as_str() {
        "accepted" => Response::Accepted,
        "tentative" => Response::Tentative,
        "declined" => Response::Declined,
        _ => return Err("accepted, tentative or declined".into()),
    };
    let (b, token) = graph_token(&h).await?;
    calendar::respond(&b.http, &token, &id, r, comment.as_deref().filter(|c| !c.trim().is_empty())).await.map_err(err)
}

/// A Teams meeting in your calendar; the attendees (addresses) are invited.
#[tauri::command]
pub async fn create_meeting(h: AppHandle, subject: String, start_ms: i64, minutes: i64, attendees: Vec<String>) -> Result<(), String> {
    if subject.trim().is_empty() {
        return Err("a title first".into());
    }
    if !(5..=24 * 60).contains(&minutes) {
        return Err("from 5 minutes to a day".into());
    }
    let start = DateTime::<Utc>::from_timestamp_millis(start_ms).ok_or("a bad time")?;
    let (b, token) = graph_token(&h).await?;
    calendar::create_meeting(&b.http, &token, subject.trim(), start, minutes, &attendees).await.map_err(err)?;
    Ok(())
}

/// Deletes an event (yours: Outlook tells the attendees).
#[tauri::command]
pub async fn delete_event(h: AppHandle, id: String) -> Result<(), String> {
    let (b, token) = graph_token(&h).await?;
    calendar::delete(&b.http, &token, &id).await.map_err(err)
}
