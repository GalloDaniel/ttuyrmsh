//! Teams' Activity (the bell): the `48:notifications` stream, one entry
//! per mention of you, reaction to a message of yours, reply, calendar
//! change… An entry is written again when more of the same comes (another
//! reaction to the same message): same id, a new time and count.

use anyhow::Result;
use serde_json::Value;

use crate::chatsvc::ChatClient;

pub const FEED_ID: &str = "48:notifications";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `sub`: "person" (you), or "everyone", "channel", "team", "tag"
    Mention,
    /// `sub`: the reaction's key
    Reaction,
    Reply,
    /// `sub`: "privateMeetingCreated", "privateMeetingUpdated" or
    /// "privateMeetingCanceled"
    Meeting,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    /// when it last happened (ms)
    pub at_ms: i64,
    pub kind: Kind,
    pub sub: String,
    /// the chat and the message it is about, when it is about one
    pub conversation: Option<String>,
    pub message_id: Option<String>,
    pub topic: Option<String>,
    /// who did it (the last one)
    pub mri: Option<String>,
    pub name: String,
    /// how many did (reactions), at least 1
    pub count: u32,
    /// the message's start, or the meeting's title
    pub preview: String,
    /// read in Teams
    pub read: bool,
    /// a meeting: when it starts (ms), and its Outlook id
    pub start_ms: Option<i64>,
    pub event: Option<String>,
}

/// A value sent as JSON or as a string holding JSON.
fn unwrapped(v: &Value) -> Value {
    match v {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        v => v.clone(),
    }
}

fn ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp_millis())
}

impl Item {
    /// The entry a message of the stream holds; `None`: deleted, or none.
    pub fn from_message(m: &Value) -> Option<Item> {
        let a = unwrapped(&m["properties"]["activity"]);
        let text = |v: &Value| match v {
            Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        let kind_name = text(&a["activityType"])?;
        let sub = text(&a["activitySubtype"]).unwrap_or_default();
        let id = text(&m["id"])?;
        let context = unwrapped(&a["activityContext"]);
        let kind = if kind_name.starts_with("mention") {
            Kind::Mention
        } else if kind_name.starts_with("reaction") {
            Kind::Reaction
        } else if kind_name.starts_with("reply") {
            Kind::Reply
        } else if sub.starts_with("privateMeeting") {
            Kind::Meeting
        } else {
            Kind::Other
        };
        let place = unwrapped(&context["location"]);
        let start_ms = place["Custom"]
            .as_str()
            .and_then(|x| x.split_once("<StartDateTime>")?.1.split_once('<'))
            .and_then(|(t, _)| ms(t))
            .filter(|_| kind == Kind::Meeting);
        let event = a["customTapAction"].as_str().filter(|_| kind == Kind::Meeting).and_then(|u| {
            url::Url::parse(u).ok()?.query_pairs().find(|(k, _)| k == "eventId").map(|(_, v)| v.into_owned())
        });
        let conversation = text(&a["sourceThreadId"]);
        Some(Item {
            at_ms: a["activityTimestamp"].as_str().and_then(ms).or_else(|| id.parse().ok())?,
            kind,
            // an app's entry comes from the app; whom it speaks of is aside
            mri: text(&context["attributedToActorId"]).or_else(|| text(&a["sourceUserId"])).filter(|m| m.starts_with("8:")),
            name: text(&a["sourceUserImDisplayName"]).or_else(|| text(&a["sourceAppDisplayName"])).unwrap_or_default(),
            count: text(&a["count"]).and_then(|c| c.parse().ok()).unwrap_or(1).max(1),
            preview: text(&a["messagePreview"]).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" "),
            read: match &m["properties"]["isread"] {
                Value::Bool(b) => *b,
                v => v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("true")),
            },
            message_id: text(&a["sourceMessageId"]).filter(|_| conversation.is_some()),
            topic: text(&a["sourceThreadTopic"]),
            conversation,
            start_ms,
            event,
            sub,
            id,
        })
    }
}

impl ChatClient {
    /// Your activity, the latest first (the stream's newest 200 entries).
    pub async fn activity_feed(&self) -> Result<Vec<Item>> {
        let raws = self.latest_page_raw(FEED_ID, 200).await?;
        let mut items: Vec<Item> = raws.iter().filter_map(Item::from_message).collect();
        items.sort_by_key(|i| std::cmp::Reverse(i.at_ms));
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reaction_by_several() {
        let i = Item::from_message(&json!({
            "id": "1765000000000",
            "properties": { "isread": false, "activity": {
                "activityType": "reactionInChat", "activitySubtype": "heart", "activityTimestamp": "2025-12-06T06:00:00.5Z",
                "sourceThreadId": "19:g@thread.v2", "sourceMessageId": 1764999999999u64, "sourceThreadTopic": "Design",
                "sourceUserId": "8:orgid:ana", "sourceUserImDisplayName": "Ana", "count": "3", "messagePreview": "bom dia \r\n\n pessoal",
            } },
        }))
        .unwrap();
        assert_eq!((i.kind, i.sub.as_str(), i.count, i.read), (Kind::Reaction, "heart", 3, false));
        assert_eq!((i.preview.as_str(), i.message_id.as_deref()), ("bom dia pessoal", Some("1764999999999")));
        // its own time, not its id's: it is written again as more react
        assert_eq!(i.at_ms, 1_765_000_800_500);
    }

    #[test]
    fn a_meeting_by_a_person_through_the_calendar_app() {
        // the activity may come as a string holding JSON, as its parts do
        let a = json!({
            "activityType": "msGraph", "activitySubtype": "privateMeetingUpdated", "activityTimestamp": "2025-12-06T06:00:00Z",
            "sourceThreadId": "", "sourceMessageId": 1, "sourceUserId": "28:app:x", "sourceUserImDisplayName": "Bia",
            "sourceAppDisplayName": "Calendar", "messagePreview": "Refino ",
            "customTapAction": "https://teams.microsoft.com/l/meeting/details/?eventId=AAMk%2Fx%3D&orderBy=1",
            "activityContext": {
                "attributedToActorId": "8:orgid:bia",
                "location": json!({ "Custom": "<DateTimeRange><StartDateTime>2025-12-08T13:00:00Z</StartDateTime></DateTimeRange>" }).to_string(),
            },
        });
        let i = Item::from_message(&json!({ "id": "1", "properties": { "isread": "true", "activity": a.to_string() } })).unwrap();
        assert_eq!((i.kind, i.read, i.mri.as_deref()), (Kind::Meeting, true, Some("8:orgid:bia")));
        assert_eq!((i.conversation, i.message_id, i.event.as_deref()), (None, None, Some("AAMk/x=")));
        assert_eq!(i.start_ms, Some(1_765_198_800_000));
    }

    #[test]
    fn a_deleted_entry_is_none() {
        assert_eq!(Item::from_message(&json!({ "id": "1", "properties": { "deletetime": 1 } })), None);
    }
}
