//! The chat list's own actions: Teams' sections, mute, hide, read and
//! unread, and our layer on top (nicknames and tags, only on this computer,
//! in the cache's `own` table, as the TUI keeps them).

use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Manager};
use ttuyrmsh_core::teams::{self, FolderAction, FolderChange, FolderKind, FolderSort};

use crate::live::{client_of, err, live};
use crate::App;

#[derive(Serialize)]
pub struct SectionRow {
    id: String,
    name: String,
    /// "favorites", "user" or "recent" (everything not in another)
    kind: &'static str,
    /// "recent", "custom" or "alpha"
    sort: &'static str,
    /// only its unread chats show
    unread: bool,
    items: Vec<String>,
}

/// Teams' sections of the chat list, in its order.
#[tauri::command]
pub async fn sections(h: AppHandle) -> Result<Vec<SectionRow>, String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let folders = {
        let mut s = b.session.lock().await;
        teams::folders(&b.http, &mut s).await.map_err(err)?
    };
    Ok(folders
        .into_iter()
        .filter_map(|f| {
            let kind = match f.kind {
                FolderKind::Favorites => "favorites",
                FolderKind::UserCreated => "user",
                FolderKind::RecentChats => "recent",
                _ => return None,
            };
            let sort = match f.sort {
                FolderSort::MostRecent => "recent",
                FolderSort::Custom => "custom",
                FolderSort::Alphabetical => "alpha",
            };
            let name = if kind == "recent" { "Chats".to_string() } else { f.name };
            Some(SectionRow { id: f.id, name, kind, sort, unread: f.unread_only, items: f.items })
        })
        .collect())
}

/// A new section, named; its id.
#[tauri::command]
pub async fn section_new(h: AppHandle, name: String) -> Result<String, String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut s = b.session.lock().await;
    teams::add_folder(&b.http, &mut s, &name).await.map_err(err)
}

/// The section's menu: a new name, another order ("recent", "custom"), or
/// only its unread chats. What is left out stays.
#[tauri::command]
pub async fn section_change(h: AppHandle, id: String, name: Option<String>, sort: Option<String>, unread: Option<bool>) -> Result<(), String> {
    let sort = match sort.as_deref() {
        None => None,
        Some("recent") => Some(FolderSort::MostRecent),
        Some("custom") => Some(FolderSort::Custom),
        Some(other) => return Err(format!("no such order: {other}")),
    };
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut s = b.session.lock().await;
    let change = FolderChange { name, sort, unread_only: unread };
    teams::update_folder(&b.http, &mut s, &id, &change).await.map_err(err)
}

/// A section away; its chats go back to Chats.
#[tauri::command]
pub async fn section_delete(h: AppHandle, id: String) -> Result<(), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut s = b.session.lock().await;
    teams::delete_folder(&b.http, &mut s, &id).await.map_err(err)
}

/// Chat `conv` before `before` (none: last) in section `id`, whose order is
/// your own.
#[tauri::command]
pub async fn section_reorder(h: AppHandle, id: String, conv: String, before: Option<String>) -> Result<(), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut s = b.session.lock().await;
    teams::reorder_folder(&b.http, &mut s, &id, &conv, before.as_deref()).await.map_err(err)
}

/// Out of section `from` and into `to` (none: back to Chats).
#[tauri::command]
pub async fn move_chat(h: AppHandle, conv: String, from: Option<String>, to: Option<String>) -> Result<(), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut actions = Vec::new();
    if let Some(to) = &to {
        actions.push(FolderAction::Add { folder: to, item: &conv });
    }
    if let Some(from) = &from {
        actions.push(FolderAction::Remove { folder: from, item: &conv });
    }
    let mut s = b.session.lock().await;
    teams::change_folders(&b.http, &mut s, &actions).await.map_err(err)
}

#[tauri::command]
pub async fn mute(h: AppHandle, conv: String, on: bool) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    c.set_muted(&conv, on).await.map_err(err)?;
    let app = h.state::<App>();
    app.cache.set_conversation_property(&conv, "alerts", json!(if on { "false" } else { "true" })).map_err(err)
}

/// Teams' Hide: out of the list until something new comes.
#[tauri::command]
pub async fn hide(h: AppHandle, conv: String, on: bool) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    if on {
        c.hide_chat(&conv).await.map_err(err)?;
    } else {
        c.unhide_chat(&conv).await.map_err(err)?;
    }
    let app = h.state::<App>();
    let now = chrono::Utc::now().timestamp_millis();
    app.cache.set_conversation_property(&conv, "unpinnedTime", json!(if on { now } else { 0 })).map_err(err)
}

/// "Mark as unread" on a whole chat: from its last message.
#[tauri::command]
pub async fn chat_unread(h: AppHandle, conv: String) -> Result<(), String> {
    let (b, c) = client_of(&h).await?;
    let app = h.state::<App>();
    let Some(m) = app.cache.conversations(crate::CHATS).map_err(err)?.into_iter().find(|c| c.id == conv).and_then(|c| c.last_message)
    else {
        return Ok(());
    };
    c.mark_unread(&conv, &m).await.map_err(err)?;
    let (id, now) = (m.sort_key().0, chrono::Utc::now().timestamp_millis());
    let _ = app.cache.set_conversation_property(&conv, "consumptionHorizonBookmark", json!(format!("{};{now};0", id.saturating_sub(1))));
    if let Ok(mut r) = app.read_here.lock() {
        r.remove(&conv);
    }
    b.wake.notify_one();
    Ok(())
}

/// Your nickname for a person or a chat (`key`); empty takes it away.
/// The new chat list.
#[tauri::command]
pub fn set_nick(h: AppHandle, key: String, nick: String) -> Result<Vec<crate::ChatRow>, String> {
    let app = h.state::<App>();
    let nick = nick.trim();
    let values: Vec<String> = if nick.is_empty() { Vec::new() } else { vec![nick.to_string()] };
    app.cache.set_own("nick", &key, &values).map_err(err)?;
    load_nicks(&app);
    crate::chat_rows(&app).map_err(err)
}

/// Tags of a person or a chat ("#billing, backend"). The new chat list.
#[tauri::command]
pub fn set_tags(h: AppHandle, key: String, tags: String) -> Result<Vec<crate::ChatRow>, String> {
    let app = h.state::<App>();
    app.cache.set_own("tag", &key, &parse_tags(&tags)).map_err(err)?;
    crate::chat_rows(&app).map_err(err)
}

/// The icons you gave to sections and groups: their id -> the icon.
#[tauri::command]
pub fn icons(h: AppHandle) -> Result<std::collections::HashMap<String, String>, String> {
    Ok(h.state::<App>().cache.own("icon").map_err(err)?.into_iter().collect())
}

/// A section's or a group's icon (one of the page's); empty takes it away.
#[tauri::command]
pub fn set_icon(h: AppHandle, key: String, icon: String) -> Result<(), String> {
    h.state::<App>().cache.set_own("icon", &key, &[icon]).map_err(err)
}

pub(crate) fn load_nicks(app: &App) {
    let nicks = app.cache.own("nick").unwrap_or_default().into_iter().filter(|(_, n)| !n.is_empty()).collect();
    if let Ok(mut names) = app.names.write() {
        names.set_nicks(nicks);
    }
}

/// "#billing, backend" as tags: lower case, no '#', no repeats.
pub(crate) fn parse_tags(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in s.split(|c: char| c == ',' || c.is_whitespace()) {
        let t = t.trim().trim_start_matches('#').to_lowercase();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn tags_as_typed() {
        assert_eq!(super::parse_tags("#Billing, backend  #billing"), ["billing", "backend"]);
        assert!(super::parse_tags(" , ").is_empty());
    }
}
