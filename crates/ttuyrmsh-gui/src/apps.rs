//! Teams apps used from the message box, made by hand: our own dialogs fill
//! what the app's page would (see `ttuyrmsh_core::polls`).

use serde::Deserialize;
use tauri::AppHandle;
use ttuyrmsh_core::polls::{self, NewPoll};

use crate::live::{client_of, err, fresh_session};

#[derive(Deserialize)]
pub struct PollForm {
    question: String,
    options: Vec<String>,
    multi: bool,
    names: bool,
    share: bool,
}

/// Polls' language for ours ("pt" -> "pt-br").
fn lang_of(ui: &str) -> &'static str {
    match ui {
        "pt" => "pt-br",
        "es" => "es-es",
        _ => "en-us",
    }
}

/// Makes a poll in a group chat, as Teams' Polls does: Polls is added to
/// the chat the first time, the bot makes the card, then posts it.
#[tauri::command]
pub async fn create_poll(h: AppHandle, conv: String, poll: PollForm, lang: String) -> Result<(), String> {
    if !conv.ends_with("@thread.v2") {
        return Err("polls are for group chats".into());
    }
    let poll = NewPoll { question: poll.question, options: poll.options, multi: poll.multi, names: poll.names, share: poll.share }.checked().map_err(err)?;
    let (b, c) = client_of(&h).await?;
    let s = fresh_session(&b).await?;
    polls::ensure_app(&b.http, &s, &conv).await.map_err(err)?;
    let lang = lang_of(&lang);
    let card = polls::preview(&c, &conv, &s.display_name, &s.access_token, lang, &poll).await.map_err(err)?;
    polls::send(&c, &conv, &s.display_name, &s.access_token, lang, card).await.map_err(err)?;
    b.wake.notify_one();
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn polls_language() {
        assert_eq!((super::lang_of("pt"), super::lang_of("es"), super::lang_of("en"), super::lang_of("")), ("pt-br", "es-es", "en-us", "en-us"));
    }
}
