//! Call history: the `48:calllogs` stream, one `call-log` entry (JSON in a
//! property) per call, as Teams' Calls app lists them.

use anyhow::Result;
use serde_json::Value;

use crate::chatsvc::{ChatClient, Message};

pub const CALLLOGS_ID: &str = "48:calllogs";

/// One call, as you saw it.
#[derive(Debug, Clone, PartialEq)]
pub struct CallLog {
    /// they called you
    pub incoming: bool,
    /// "accepted", "missed", "declined"…
    pub state: String,
    /// more than two people (a group call or a meeting)
    pub group: bool,
    /// the other side of a two-party call: (MRI, name when the log has it)
    pub other: Option<(String, Option<String>)>,
    /// the chat of a group call
    pub thread: Option<String>,
    /// RFC 3339
    pub start: Option<String>,
    /// seconds connected (none when it never connected)
    pub seconds: Option<i64>,
}

impl CallLog {
    pub fn from_message(m: &Message, me: &str) -> Option<CallLog> {
        let v: Value = match m.properties.get("call-log")? {
            Value::String(s) => serde_json::from_str(s).ok()?,
            v => v.clone(),
        };
        let s = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let incoming = v["callDirection"].as_str() == Some("incoming");
        let group = v["callType"].as_str().is_some_and(|t| t != "twoParty");
        let party = |p: &Value| s(&p["id"]).map(|id| (id, s(&p["displayName"])));
        let (from, to) = (party(&v["originatorParticipant"]), party(&v["targetParticipant"]));
        // the other side: whoever of the two is not you
        let other = if group { None } else { [from, to].into_iter().flatten().find(|(id, _)| id != me) };
        let time = |k: &str| s(&v[k]).and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok());
        let seconds = match (time("connectTime"), time("endTime")) {
            (Some(a), Some(b)) => Some((b - a).num_seconds().max(0)),
            _ => None,
        };
        Some(CallLog {
            incoming,
            state: s(&v["callState"]).unwrap_or_default(),
            group,
            other,
            thread: s(&v["threadId"]),
            start: s(&v["startTime"]),
            seconds,
        })
    }

    /// They called and you did not answer (a call of yours nobody answered
    /// is not "missed").
    pub fn missed(&self) -> bool {
        self.incoming && (self.state == "missed" || (self.seconds.is_none() && self.state != "declined"))
    }
}

impl ChatClient {
    /// Your latest calls, newest first.
    pub async fn call_logs(&self, me: &str, limit: u32) -> Result<Vec<CallLog>> {
        let mut msgs = self.messages(CALLLOGS_ID, limit).await?;
        msgs.sort_by_key(|m| std::cmp::Reverse(m.sort_key().0));
        Ok(msgs.iter().filter_map(|m| CallLog::from_message(m, me)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(log: Value) -> Message {
        serde_json::from_value(json!({ "id": "1", "content": "", "messagetype": "Text", "properties": { "call-log": log.to_string() } })).unwrap()
    }

    #[test]
    fn a_two_party_call_and_a_missed_one() {
        let me = "8:orgid:me";
        let answered = msg(json!({
            "callDirection": "incoming", "callState": "accepted", "callType": "twoParty",
            "startTime": "2026-12-14T13:00:00.000Z", "connectTime": "2026-12-14T13:00:05.000Z", "endTime": "2026-12-14T13:12:05.000Z",
            "originatorParticipant": { "id": "8:orgid:ana", "displayName": "Ana" },
            "targetParticipant": { "id": me, "displayName": null },
        }));
        let c = CallLog::from_message(&answered, me).unwrap();
        assert_eq!((c.incoming, c.group, c.seconds, c.missed()), (true, false, Some(720), false));
        assert_eq!(c.other, Some(("8:orgid:ana".into(), Some("Ana".into()))));
        let missed = msg(json!({
            "callDirection": "incoming", "callState": "missed", "callType": "twoParty",
            "startTime": "2026-12-14T14:00:00.000Z", "connectTime": null, "endTime": "2026-12-14T14:00:30.000Z",
            "originatorParticipant": { "id": "8:orgid:bia", "displayName": "Bia" },
            "targetParticipant": { "id": me },
        }));
        assert!(CallLog::from_message(&missed, me).unwrap().missed());
        // you called Caio: the other side is the target
        let out = msg(json!({
            "callDirection": "outgoing", "callState": "accepted", "callType": "twoParty",
            "originatorParticipant": { "id": me }, "targetParticipant": { "id": "8:orgid:caio", "displayName": null },
        }));
        assert_eq!(CallLog::from_message(&out, me).unwrap().other, Some(("8:orgid:caio".into(), None)));
        // a group call has its chat
        let group = msg(json!({ "callDirection": "outgoing", "callState": "accepted", "callType": "multiParty", "threadId": "19:x@thread.v2" }));
        let g = CallLog::from_message(&group, me).unwrap();
        assert_eq!((g.group, g.thread.as_deref(), g.other), (true, Some("19:x@thread.v2"), None));
    }
}
