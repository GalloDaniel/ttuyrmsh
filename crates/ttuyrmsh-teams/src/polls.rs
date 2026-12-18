//! Polls, as Teams makes them: Microsoft's Polls app (Microsoft Forms) is a
//! bot with a message extension. Teams opens a Forms page in a dialog; the
//! page hands the extension the poll as data (`composeExtension/submitAction`)
//! and the bot answers with the card to post. Sending that card back with
//! `botMessagePreviewAction: "send"` has the bot post it in the chat, as you
//! "via Polls". We fill the same data from our own dialog: no Forms page.

use crate::chatsvc::ChatClient;
use crate::session::Session;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

/// The Polls app and its bot, the same in every organization.
pub const APP: &str = "0e3bedea-4720-48b5-9e13-5a1ce1387d45";
pub const BOT: &str = "28:fd931076-bbfb-4a38-a85c-1f0fb5b61bee";
/// The extension's command, "Create a new poll".
const COMMAND: &str = "collectFormData";

/// The most options Forms' dialog takes.
pub const MAX_OPTIONS: usize = 10;

/// A poll to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPoll {
    pub question: String,
    pub options: Vec<String>,
    /// more than one option may be chosen
    pub multi: bool,
    /// the voters' names are kept (only the creator sees them)
    pub names: bool,
    /// those who vote see the results
    pub share: bool,
}

impl NewPoll {
    /// The question and options trimmed, without empty options; an error
    /// says what is missing.
    pub fn checked(&self) -> Result<NewPoll> {
        let question = self.question.trim().to_string();
        let options: Vec<String> = self.options.iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect();
        if question.is_empty() {
            bail!("a poll needs a question");
        }
        if options.len() < 2 {
            bail!("a poll needs two options at least");
        }
        if options.len() > MAX_OPTIONS {
            bail!("a poll takes {MAX_OPTIONS} options at most");
        }
        let mut seen = std::collections::HashSet::new();
        if !options.iter().all(|o| seen.insert(o.to_lowercase())) {
            bail!("two options are the same");
        }
        Ok(NewPoll { question, options, ..self.clone() })
    }

    /// Forms' flags: 32, +4 when names are not kept, +16 when the
    /// results are shared (as its dialog sends them).
    fn setting_flag(&self) -> u32 {
        32 + if self.names { 0 } else { 4 } + if self.share { 16 } else { 0 }
    }

    /// What Forms' page hands the extension.
    pub fn form_data(&self) -> Value {
        let choice = |o: &String| json!({ "Description": o, "IsAnswerKey": false, "IsGenerated": false });
        let info = json!({ "ChoiceType": if self.multi { 2 } else { 1 }, "Choices": self.options.iter().map(choice).collect::<Vec<_>>() });
        json!({
            "questions": [{
                "choices": [],
                "questionInfo": info.to_string(),
                "title": self.question,
                "id": form_id(),
                "type": "Question.Choice",
                "isQuiz": false,
                "fileUploadSPOInfo": {},
                "image": {},
                "order": 600,
            }],
            "allowOther": false,
            "settingFlag": self.setting_flag(),
            "title": self.question,
            "trackingId": uuid(),
            "isMultiChoice": self.multi,
            "options": self.options.iter().map(|o| json!({ "text": o, "isAnswerKey": false, "isGenerated": false })).collect::<Vec<_>>(),
            "questionId": form_id(),
        })
    }
}

/// An id as Forms makes them: "r" and 32 hex digits.
fn form_id() -> String {
    format!("r{}", uuid().replace('-', ""))
}

fn uuid() -> String {
    let b: [u8; 16] = rand::random();
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-4{}-a{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// Asks the bot for the card of `poll`: what will be posted, in `lang`
/// ("pt-br").
pub async fn preview(client: &ChatClient, conv: &str, me_name: &str, aad: &str, lang: &str, poll: &NewPoll) -> Result<Value> {
    let poll = poll.checked()?;
    let value = json!({ "commandId": COMMAND, "commandContext": "compose", "data": poll.form_data(), "context": { "theme": "default" } });
    let reply = client.app_invoke(conv, BOT, APP, "composeExtension/submitAction", value, me_name, aad, lang).await?;
    preview_of(&reply)
}

/// Has the bot post the card `preview` gave.
pub async fn send(client: &ChatClient, conv: &str, me_name: &str, aad: &str, lang: &str, preview: Value) -> Result<()> {
    let value = json!({
        "commandId": COMMAND,
        "commandContext": "compose",
        "context": { "theme": "default" },
        "botMessagePreviewAction": "send",
        "botActivityPreview": preview,
    });
    let reply = client.app_invoke(conv, BOT, APP, "composeExtension/submitAction", value, me_name, aad, lang).await?;
    refused(&reply)
}

/// Adds Polls to the chat when it isn't there, as Teams does the first time
/// someone makes a poll in a chat: with the app's definition, from the
/// chat's apps or else from yours. True when it was added now.
pub async fn ensure_app(http: &reqwest::Client, s: &Session, conv: &str) -> Result<bool> {
    let mt = s.middle_tier_url();
    let get = |url: String| async move {
        let resp = http.get(url).bearer_auth(&s.access_token).header("X-Skypetoken", &s.skype_token).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("Polls: the chat's apps: HTTP {status}");
        }
        resp.json::<Value>().await.context("Polls: the chat's apps")
    };
    let chat = get(format!("{mt}/beta/chats/{}/apps/chatentitlements", encode(conv))).await?;
    if is_installed(&chat) {
        return Ok(false);
    }
    let mut def = definition(&chat["value"]["definitions"]);
    if def.is_none() {
        let resp = http
            .post(format!("{mt}/beta/users/apps/aggregatedEntitlements?appbarview=userpinned"))
            .bearer_auth(&s.access_token)
            .header("X-Skypetoken", &s.skype_token)
            .json(&json!({}))
            .send()
            .await?;
        if resp.status().is_success() {
            def = definition(&resp.json::<Value>().await.unwrap_or_default()["value"]["definitions"]);
        }
    }
    let mut def = def.context("Polls isn't among your Teams apps")?;
    if let Some(o) = def.as_object_mut() {
        o.remove("supportedLanguages");
    }
    let resp = http
        .post(format!("{mt}/beta/chats/{}/apps/entitlements", encode(conv)))
        .bearer_auth(&s.access_token)
        .header("X-Skypetoken", &s.skype_token)
        .json(&def)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        bail!("Polls couldn't be added to the chat: HTTP {status}");
    }
    Ok(true)
}

/// Polls among a chat's apps, in use (not taken out or hidden).
fn is_installed(chat: &Value) -> bool {
    chat["value"]["entitlements"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|e| e["id"] == APP && matches!(e["state"].as_str(), Some("Installed" | "InstalledAndPermanent")))
}

/// Polls' definition among `defs`: a list, or a map by app id.
fn definition(defs: &Value) -> Option<Value> {
    match defs {
        Value::Array(a) => a.iter().find(|d| d["id"] == APP).cloned(),
        Value::Object(o) => o.get(APP).cloned(),
        _ => None,
    }
    .filter(|d| d["bots"].is_array())
}

fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The activities of a `botMessagePreview` answer.
fn preview_of(reply: &Value) -> Result<Value> {
    refused(reply)?;
    let ext = &reply["composeExtension"];
    match (ext["type"].as_str(), ext["activityPreview"].as_array()) {
        (Some("botMessagePreview"), Some(a)) if a.iter().any(|x| x["attachments"].as_array().is_some_and(|c| !c.is_empty())) => Ok(Value::Array(a.clone())),
        _ => match ext["text"].as_str().filter(|t| !t.trim().is_empty()) {
            Some(why) => Err(anyhow!("Polls: {}", why.trim())),
            None => Err(anyhow!("Polls answered without a card")),
        },
    }
}

/// The bot's own refusal, `{statusCode >= 400, value: {message}}`.
fn refused(reply: &Value) -> Result<()> {
    let code = reply["statusCode"].as_u64().unwrap_or(200);
    if code >= 400 {
        let v = &reply["value"];
        let why = v["message"].as_str().or(v.as_str()).unwrap_or("").trim();
        bail!("Polls refused it ({code}){}", if why.is_empty() { String::new() } else { format!(": {why}") });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poll() -> NewPoll {
        NewPoll { question: " Almoço? ".into(), options: vec!["Sim".into(), " ".into(), "Não ".into()], multi: false, names: false, share: true }
    }

    #[test]
    fn a_poll_is_checked() {
        let p = poll().checked().unwrap();
        assert_eq!((p.question.as_str(), p.options.clone()), ("Almoço?", vec!["Sim".to_string(), "Não".into()]));
        let bad = |f: fn(&mut NewPoll)| {
            let mut p = poll();
            f(&mut p);
            p.checked().is_err()
        };
        assert!(bad(|p| p.question = "  ".into()));
        assert!(bad(|p| p.options = vec!["Sim".into(), "".into()]));
        assert!(bad(|p| p.options = vec!["Sim".into(), "sim".into()]));
        assert!(bad(|p| p.options = (0..11).map(|i| i.to_string()).collect()));
    }

    #[test]
    fn the_data_is_what_forms_sends() {
        let p = poll().checked().unwrap();
        let d = p.form_data();
        assert_eq!((d["settingFlag"].as_u64(), d["isMultiChoice"].as_bool(), d["title"].as_str()), (Some(52), Some(false), Some("Almoço?")));
        let q = &d["questions"][0];
        let info: Value = serde_json::from_str(q["questionInfo"].as_str().unwrap()).unwrap();
        assert_eq!(info["ChoiceType"], 1);
        assert_eq!(info["Choices"][1]["Description"], "Não");
        assert_eq!(d["options"][0]["text"], "Sim");
        assert!(q["id"].as_str().unwrap().starts_with('r') && q["id"].as_str().unwrap().len() == 33);
        let multi = NewPoll { multi: true, names: true, share: false, ..p };
        let d = multi.form_data();
        assert_eq!((d["settingFlag"].as_u64(), d["isMultiChoice"].as_bool()), (Some(32), Some(true)));
        assert!(d["questions"][0]["questionInfo"].as_str().unwrap().contains("\"ChoiceType\":2"));
    }

    #[test]
    fn what_the_bot_answers() {
        let card = json!([{ "type": "message/card", "attachments": [{ "contentType": "application/vnd.microsoft.card.adaptive", "content": {} }] }]);
        let ok = json!({ "composeExtension": { "type": "botMessagePreview", "activityPreview": card }, "responseType": "composeExtension" });
        assert_eq!(preview_of(&ok).unwrap(), card);
        let text = json!({ "composeExtension": { "type": "message", "text": " Sign in first " } });
        assert_eq!(preview_of(&text).unwrap_err().to_string(), "Polls: Sign in first");
        assert!(preview_of(&json!({ "statusCode": 403, "value": { "message": "no" } })).unwrap_err().to_string().contains("(403): no"));
        assert!(refused(&json!({})).is_ok());
    }

    #[test]
    fn whether_the_chat_has_polls() {
        let chat = |state: &str| json!({ "value": { "entitlements": [{ "id": "other", "state": "Installed" }, { "id": APP, "state": state }] } });
        assert!(is_installed(&chat("Installed")) && is_installed(&chat("InstalledAndPermanent")));
        assert!(!is_installed(&chat("InstalledAndHidden")) && !is_installed(&json!({})));
        let def = json!({ "id": APP, "bots": [] });
        assert_eq!(definition(&json!([{ "id": "x", "bots": [] }, def.clone()])), Some(def.clone()));
        assert_eq!(definition(&json!({ APP: def.clone() })), Some(def));
        assert_eq!(definition(&json!([{ "id": APP }])), None);
    }
}
