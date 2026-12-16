//! Server search: Teams' own message search (Microsoft Search on
//! Substrate, the request Teams web's search box sends), for what the
//! cache never downloaded.

use anyhow::{bail, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};

use crate::chatsvc::Message;
use crate::session::Session;

pub const SUBSTRATE_RESOURCE: &str = "https://substrate.office.com";
const QUERY_URL: &str = "https://substrate.office.com/searchservice/api/v2/query";
const EXT: &str = "Extension_SkypeSpaces_ConversationPost_Extension_";

/// One page of messages found, newest first, as (conversation, message),
/// and how many there are in all.
pub struct Found {
    pub messages: Vec<(String, Message)>,
    pub total: u64,
}

/// The query Teams sends: its words (quotes and brackets out, so they
/// stay words), soft-deleted messages left out, optionally one chat.
fn query_string(words: &str, conv: Option<&str>) -> String {
    let words: String = words.chars().map(|c| if matches!(c, '"' | '(' | ')' | ':' | '\\') { ' ' } else { c }).collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    match conv {
        Some(c) => format!("NOT (isClientSoftDeleted:TRUE) AND {words} AND ClientThreadId:\"{c}\""),
        None => format!("NOT (isClientSoftDeleted:TRUE) AND {words}"),
    }
}

fn request(words: &str, conv: Option<&str>, from: u32, size: u32) -> Value {
    let id = || {
        let n: u128 = rand_u128();
        let h = format!("{n:032x}");
        format!("{}-{}-4{}-a{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
    };
    let fields: Vec<String> = ["FromSkypeInternalId_String", "ThreadType_String", "SkypeGroupId_String", "ParentMessageId_String"].iter().map(|f| format!("{EXT}{f}")).collect();
    json!({
        "EntityRequests": [{
            "entityType": "Message",
            "contentSources": ["Teams"],
            "fields": fields,
            "propertySet": "Optimized",
            "query": { "queryString": query_string(words, conv), "displayQueryString": words },
            "from": from,
            "size": size,
        }],
        "cvid": id(),
        "logicalId": id(),
        "scenario": {
            "Name": "powerbar",
            "Dimensions": [
                { "DimensionName": "QueryType", "DimensionValue": "Messages" },
                { "DimensionName": "FormFactor", "DimensionValue": "general.web.reactSearch" },
            ],
        },
    })
}

fn rand_u128() -> u128 {
    use std::hash::{BuildHasher, Hasher};
    let s = std::collections::hash_map::RandomState::new();
    let mut a = s.build_hasher();
    a.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let mut b = s.build_hasher();
    b.write_u64(a.finish());
    ((a.finish() as u128) << 64) | b.finish() as u128
}

/// A result as a message the rest of the app reads: its id in the chat,
/// sender, time and the preview Microsoft Search gives (plain text).
fn message_of(r: &Value) -> Option<(String, Message)> {
    let s = &r["Source"];
    let conv = s["ClientThreadId"].as_str()?.to_string();
    let id = s["InternetMessageId"].as_str().filter(|i| i.chars().all(|c| c.is_ascii_digit()))?;
    let from = s["Extensions"]["SkypeSpaces_ConversationPost_Extension_FromSkypeInternalId"].as_str().unwrap_or("");
    let preview = s["Preview"].as_str().unwrap_or("");
    let m = json!({
        "id": id,
        "conversationid": conv,
        "messagetype": "Text",
        "content": crate::html::escape(preview),
        "from": format!("https://notifications.skype.net/v1/users/ME/contacts/{from}"),
        "imdisplayname": s["From"]["EmailAddress"]["Name"],
        "originalarrivaltime": s["DateTimeSent"],
        "composetime": s["DateTimeSent"],
        "properties": {},
    });
    Some((conv, serde_json::from_value(m).ok()?))
}

fn parse(v: &Value) -> Found {
    let set = &v["EntitySets"][0]["ResultSets"][0];
    Found {
        messages: set["Results"].as_array().into_iter().flatten().filter_map(message_of).collect(),
        total: set["Total"].as_u64().unwrap_or(0),
    }
}

/// Messages with these words on Teams' side, newest first; `from` pages.
pub async fn messages(http: &Client, session: &mut Session, words: &str, conv: Option<&str>, from: u32, size: u32) -> Result<Found> {
    if words.split_whitespace().next().is_none() {
        return Ok(Found { messages: Vec::new(), total: 0 });
    }
    let token = session.token_for(http, SUBSTRATE_RESOURCE).await?;
    let resp = http
        .post(QUERY_URL)
        .bearer_auth(token)
        .json(&request(words, conv, from, size))
        .send()
        .await
        .context("searching")?;
    let status = resp.status();
    if !status.is_success() {
        bail!("search: {status}");
    }
    Ok(parse(&resp.json().await.context("reading the search results")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_and_results_as_teams_has_them() {
        assert_eq!(query_string("deploy  \"amanhã\"", None), "NOT (isClientSoftDeleted:TRUE) AND deploy amanhã");
        assert_eq!(query_string("deploy", Some("19:x@thread.v2")), "NOT (isClientSoftDeleted:TRUE) AND deploy AND ClientThreadId:\"19:x@thread.v2\"");
        let r = request("deploy", None, 25, 25);
        assert_eq!((r["EntityRequests"][0]["from"].as_u64(), r["EntityRequests"][0]["contentSources"][0].as_str()), (Some(25), Some("Teams")));
        assert_eq!(r["cvid"].as_str().map(str::len), Some(36));
        let v = json!({ "EntitySets": [{ "EntityType": "Message", "ResultSets": [{ "Total": 2, "Results": [{ "Source": {
            "ClientThreadId": "19:x@thread.v2", "InternetMessageId": "1765000000000", "Preview": "o deploy <é> amanhã",
            "DateTimeSent": "2026-12-14T12:00:00Z", "From": { "EmailAddress": { "Name": "Ana", "Address": "ana@example.com" } },
            "Extensions": { "SkypeSpaces_ConversationPost_Extension_FromSkypeInternalId": "8:orgid:ana" },
        } }, { "Source": { "ClientThreadId": "19:x@thread.v2", "InternetMessageId": "<not a teams id>" } }] }] }] });
        let found = parse(&v);
        assert_eq!((found.total, found.messages.len()), (2, 1));
        let (conv, m) = &found.messages[0];
        assert_eq!((conv.as_str(), m.id.as_deref(), m.sender_mri()), ("19:x@thread.v2", Some("1765000000000"), Some("8:orgid:ana")));
        assert_eq!(crate::html::to_plain(m.content.as_deref().unwrap()), "o deploy <é> amanhã");
        assert_eq!(m.imdisplayname.as_deref(), Some("Ana"));
    }
}
