//! Teams' scheduled send: a message kept by the service and sent at a
//! time, with the computer off. It is a draft in the user's drafts stream
//! (`/v1/users/ME/drafts`): `draftType` "ScheduledDraft", `draftDetails`
//! `sendAt` (ms), `innerThreadId` the chat, the message itself inside.
//! Cancelling deletes the draft; a cancelled or sent one stays listed a
//! while, with a `deletetime` and no content. Notes' drafts go to its real thread
//! (`threadProperties.originalThreadId`, `19:teamsstream_notes_…`).

use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::chatsvc::{ChatClient, NOTES_ID};

/// A message waiting to be sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Scheduled {
    /// the draft's id (cancel with it)
    pub id: String,
    /// the chat it goes to, as the chat list names it (`48:notes` for Notes)
    pub conv: String,
    pub send_at: DateTime<Utc>,
    pub html: String,
    /// kept by an edit
    pub client_message_id: String,
}

/// The scheduled drafts of a `/drafts` answer, soonest first: not the
/// cancelled ones, nor regular drafts. `notes` is Notes' real thread.
pub fn parse(v: &Value, notes: Option<&str>) -> Vec<Scheduled> {
    let mut out: Vec<Scheduled> = v["drafts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["draftType"] == "ScheduledDraft")
        // sent or cancelled: kept a while with a `deletetime` and no content
        .filter(|d| d["properties"].get("deletetime").is_none_or(|t| t.is_null() || t == ""))
        .filter(|d| d["content"].as_str().is_some_and(|c| !c.is_empty()))
        .filter_map(|d| {
            let ms: i64 = d["draftDetails"]["sendAt"].as_str()?.parse().ok()?;
            let inner = d["innerThreadId"].as_str()?;
            // a reply in a channel: "<thread>;messageid=<root>"
            let inner = inner.split(';').next().unwrap_or(inner);
            let conv = if Some(inner) == notes || inner.starts_with("19:teamsstream_notes_") { NOTES_ID.to_string() } else { inner.to_string() };
            Some(Scheduled {
                id: d["id"].as_str()?.to_string(),
                conv,
                send_at: DateTime::from_timestamp_millis(ms)?,
                html: d["content"].as_str().unwrap_or("").to_string(),
                client_message_id: d["clientmessageid"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect();
    out.sort_by_key(|s| s.send_at);
    out
}

/// The drafts stream (`19:teamsstream_drafts_…`) is made with the first
/// draft: before it, `/drafts` is a 404 `LocationLookupFailed`, which means
/// nothing is scheduled, not a failure.
fn no_drafts_yet(status: reqwest::StatusCode, body: &str) -> bool {
    status == reqwest::StatusCode::NOT_FOUND && body.contains("LocationLookupFailed")
}

/// The body that schedules `html` in `thread` (the real thread id) at `at`,
/// as Teams sends it.
#[allow(clippy::too_many_arguments)]
pub fn body(thread: &str, me: &str, display_name: &str, html: &str, mentions: &str, client_message_id: &str, base: &str, now: DateTime<Utc>, at: DateTime<Utc>) -> Value {
    let iso = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    json!({
        "draftDetails": { "sendAt": at.timestamp_millis().to_string() },
        "draftType": "ScheduledDraft",
        "innerThreadId": thread,
        "message": {
            "id": "-1", "type": "Message", "conversationid": thread,
            "conversationLink": format!("{base}/v1/users/ME/conversations/{thread}"),
            "from": me, "fromUserId": me,
            "composetime": iso(now), "originalarrivaltime": iso(now),
            "content": crate::html::teams_emoji(html), "messagetype": "RichText/Html", "contenttype": "Text",
            "imdisplayname": display_name, "clientmessageid": client_message_id,
            "callId": "", "state": 0, "version": "0",
            "amsreferences": crate::upload::references(html),
            "properties": {
                "importance": "", "subject": "", "title": "", "cards": "[]", "links": "[]", "mentions": mentions,
                "onbehalfof": null, "files": "[]", "policyViolation": null, "formatVariant": "TEAMS",
                "draftId": client_message_id,
            },
            "crossPostChannels": [],
            "draftDetails": { "sendAt": iso(at) },
            "threadtype": "streamofdrafts",
            "innerThreadId": thread,
        },
    })
}

/// A scheduling body made an edit of draft `id`.
pub fn edited(mut body: Value, id: &str, now: DateTime<Utc>) -> Value {
    let m = &mut body["message"];
    m["id"] = json!(id);
    m["version"] = json!(now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string());
    m["properties"]["draftId"] = json!(id);
    m["properties"]["edittime"] = json!(now.timestamp_millis());
    body
}

impl ChatClient {
    /// Notes' real thread id (drafts need it, not `48:notes`).
    pub async fn notes_thread(&self) -> Result<String> {
        let v = self.get_json("/v1/users/ME/conversations/48%3Anotes?view=msnp24Equivalent").await?;
        match v["threadProperties"]["originalThreadId"].as_str() {
            Some(t) if t.starts_with("19:teamsstream_notes_") => Ok(t.to_string()),
            _ => bail!("Notes' thread was not found"),
        }
    }

    /// The messages waiting to be sent, soonest first.
    pub async fn scheduled(&self) -> Result<Vec<Scheduled>> {
        let path = "/v1/users/ME/drafts";
        let resp = self.req(reqwest::Method::GET, path).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if no_drafts_yet(status, &body) {
            return Ok(Vec::new());
        }
        if !status.is_success() {
            bail!("GET {path}: HTTP {status}: {body}");
        }
        let v: Value = serde_json::from_str(&body).map_err(|e| anyhow::anyhow!("GET {path}: bad JSON: {e}"))?;
        Ok(parse(&v, None))
    }

    /// Schedules `html` (with its `mentions`, as JSON) in chat `conv` for
    /// `at`; the draft's id.
    #[allow(clippy::too_many_arguments)]
    pub async fn schedule(&self, conv: &str, me: &str, display_name: &str, html: &str, mentions: &str, client_message_id: &str, at: DateTime<Utc>) -> Result<String> {
        let now = Utc::now();
        if at <= now {
            bail!("that time has passed");
        }
        let thread = if conv == NOTES_ID { self.notes_thread().await? } else { conv.to_string() };
        let body = body(&thread, me, display_name, html, mentions, client_message_id, &self.base, now, at);
        let resp = self.req(reqwest::Method::POST, "/v1/users/ME/drafts").json(&body).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("schedule: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        let v: Value = resp.json().await.unwrap_or_default();
        match &v["OriginalArrivalTime"] {
            Value::Number(n) => Ok(n.to_string()),
            Value::String(s) => Ok(s.clone()),
            _ => bail!("schedule: no id in the answer"),
        }
    }

    /// A waiting message changed: its text, its time or both (as Teams
    /// does it: the same body, with the draft's id and an edit time).
    #[allow(clippy::too_many_arguments)]
    pub async fn update_scheduled(&self, s: &Scheduled, me: &str, display_name: &str, html: &str, mentions: &str, at: DateTime<Utc>) -> Result<()> {
        let now = Utc::now();
        if at <= now {
            bail!("that time has passed");
        }
        let thread = if s.conv == NOTES_ID { self.notes_thread().await? } else { s.conv.clone() };
        let body = edited(body(&thread, me, display_name, html, mentions, &s.client_message_id, &self.base, now, at), &s.id, now);
        let resp = self.req(reqwest::Method::PUT, &format!("/v1/users/ME/drafts/{}", s.id)).json(&body).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("change: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }

    /// Cancels a scheduled message: it will not be sent.
    pub async fn cancel_scheduled(&self, id: &str) -> Result<()> {
        let resp = self.req(reqwest::Method::DELETE, &format!("/v1/users/ME/drafts/{id}")).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("cancel: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_drafts_as_teams_lists_them() {
        let notes = "19:teamsstream_notes_x@thread.v2";
        let v = json!({ "drafts": [
            { "id": "1", "draftType": "ScheduledDraft", "innerThreadId": "19:a_b@unq.gbl.spaces", "content": "<p>oi Ana</p>",
              "draftDetails": { "sendAt": "1797418800000" }, "properties": { "draftId": "9" } },
            { "id": "2", "draftType": "ScheduledDraft", "innerThreadId": notes, "content": "<p>lembrar</p>",
              "draftDetails": { "sendAt": "1797400000000" }, "properties": {} },
            { "id": "3", "draftType": "ScheduledDraft", "innerThreadId": "19:c@thread.v2", "content": "x",
              "draftDetails": { "sendAt": "1797400000000" }, "properties": { "deletetime": "1797300000000" } },
            { "id": "4", "draftType": "RegularDraft", "innerThreadId": "19:c@thread.v2", "content": "y", "properties": {} },
        ]});
        let s = parse(&v, Some(notes));
        assert_eq!(s.iter().map(|s| (s.id.as_str(), s.conv.as_str())).collect::<Vec<_>>(), [("2", NOTES_ID), ("1", "19:a_b@unq.gbl.spaces")]);
        assert_eq!(s[1].send_at.timestamp_millis(), 1_797_418_800_000);

        let now = DateTime::from_timestamp_millis(1_797_300_000_000).unwrap();
        let b = body(notes, "8:orgid:me", "Eu", "<p>oi</p>", "[]", "77", "https://x", now, now + chrono::Duration::hours(1));
        assert_eq!((b["innerThreadId"].as_str(), b["message"]["conversationid"].as_str()), (Some(notes), Some(notes)));
        assert_eq!(b["draftDetails"]["sendAt"], "1797303600000");
        assert_eq!(b["message"]["draftDetails"]["sendAt"], "2026-12-15T03:00:00.000Z");
        assert_eq!((b["message"]["threadtype"].as_str(), b["message"]["properties"]["draftId"].as_str()), (Some("streamofdrafts"), Some("77")));
        let e = edited(b, "555", now);
        assert_eq!((e["message"]["id"].as_str(), e["message"]["properties"]["draftId"].as_str(), e["message"]["clientmessageid"].as_str()), (Some("555"), Some("555"), Some("77")));
        assert_eq!(e["message"]["properties"]["edittime"], 1_797_300_000_000i64);
    }

    #[test]
    fn no_drafts_stream_yet_is_nothing_scheduled() {
        // as Teams answered an account that never had a draft
        let never = r#"{"errorCode":404,"message":"{\"subCode\":\"LocationLookupFailed\",\"details\":\"Location lookup failed for thread 19:teamsstream_drafts_00000000-0000-0000-0000-000000000000@thread.v2\",\"errorCode\":null,\"errorSubCode\":null}","standardizedError":{"errorCode":404,"errorSubCode":1,"errorDescription":"LocationLookupFailed-Location lookup failed for thread 19:teamsstream_drafts_00000000-0000-0000-0000-000000000000@thread.v2"}}"#;
        assert!(no_drafts_yet(reqwest::StatusCode::NOT_FOUND, never));
        // any other failure is still one
        assert!(!no_drafts_yet(reqwest::StatusCode::NOT_FOUND, r#"{"errorCode":404,"message":"Not found"}"#));
        assert!(!no_drafts_yet(reqwest::StatusCode::INTERNAL_SERVER_ERROR, never));
    }
}
