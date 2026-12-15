//! Search: the cache's messages first (instant, as far as the history was
//! fetched), then Teams' own search on demand, as the TUI's panel.

use std::collections::HashMap;

use serde::Serialize;
use tauri::{AppHandle, Manager};
use ttuyrmsh_core::chatsvc::{ConversationKind, Message};

use crate::live::{err, live};
use crate::{App, MessageRow};

#[derive(Serialize)]
pub struct Hit {
    conv: String,
    /// the chat's title as the list shows it
    title: String,
    row: MessageRow,
}

#[derive(Serialize)]
pub struct Hits {
    hits: Vec<Hit>,
    /// Teams' count of all its results (the cache's: what came)
    total: u64,
}

/// A page of messages with these words, newest first: from the cache, or
/// from Teams (`server`, `from` pages), in one chat when `conv` is given.
#[tauri::command]
pub async fn search(h: AppHandle, q: String, conv: Option<String>, server: bool, from: u32) -> Result<Hits, String> {
    let app = h.state::<App>();
    let (found, total): (Vec<(String, Message)>, u64) = if server {
        let b = live(&app)?;
        let f = {
            let mut s = b.session.lock().await;
            ttuyrmsh_core::search::messages(&b.http, &mut s, &q, conv.as_deref(), from, 25).await.map_err(err)?
        };
        let senders = f.messages.iter().filter_map(|(_, m)| m.sender_mri().map(str::to_string)).collect();
        crate::live::resolve(&app, &b, senders).await;
        (f.messages, f.total)
    } else {
        let cache = app.cache.clone();
        let found = tokio::task::spawn_blocking(move || cache.search_in(&q, conv.as_deref(), 100))
            .await
            .map_err(|e| e.to_string())?
            .map_err(err)?;
        let n = found.len() as u64;
        (found, n)
    };
    let titles = titles(&app);
    Ok(Hits {
        hits: found
            .into_iter()
            .filter_map(|(conv, m)| {
                let row = crate::row(&app, &m)?;
                let title = titles.get(&conv).cloned().unwrap_or_else(|| "Chat".into());
                Some(Hit { conv, title, row })
            })
            .collect(),
        total,
    })
}

fn titles(app: &App) -> HashMap<String, String> {
    let Ok(names) = app.names.read() else { return HashMap::new() };
    app.cache
        .conversations(5000)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| !matches!(c.kind(), ConversationKind::System))
        .map(|c| (c.id.clone(), c.title(&app.me, &names)))
        .collect()
}
