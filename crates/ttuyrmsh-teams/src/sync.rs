//! Incremental sync: "what changed since the cursor?"
//!
//! Each `tick` asks the chat service for conversations active since the
//! cursor, then for the messages of those changed since then. The service
//! filters messages by `version`, the time of their last change, so an edit,
//! a deletion or a reaction on an old message comes back too: the old id
//! with a new version. The cursor is the highest version seen. Queries
//! overlap the cursor a little and the `seen` set drops what was already
//! delivered.
//!
//! `tick` does the requests; `apply` is the pure part (what is new, what
//! changed, where the cursor goes), tested below.
//!
//! Today ticks run on a timer (polling). The trouter push channel will only
//! decide *when* to tick; this logic stays the same.

use std::collections::{BTreeSet, HashMap};

use anyhow::Result;
use serde_json::Value;

use crate::chatsvc::{ChatClient, Conversation, Message};

/// What happened to a message already delivered (or older than the sync).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Edited,
    Deleted,
    /// reactions, or any other change that is neither an edit nor a deletion
    Reactions,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// a message (or a thread/call event) that just arrived
    NewMessage {
        conversation: Box<Conversation>,
        message: Message,
    },
    /// a message seen before changed: here is its new state
    Changed {
        conversation: Box<Conversation>,
        message: Message,
        change: Change,
    },
    /// the conversation was read further on another device or client
    ReadElsewhere { conversation: Box<Conversation> },
}

impl Event {
    pub fn conversation(&self) -> &Conversation {
        match self {
            Event::NewMessage { conversation, .. }
            | Event::Changed { conversation, .. }
            | Event::ReadElsewhere { conversation } => conversation,
        }
    }

    fn order(&self) -> u64 {
        match self {
            Event::NewMessage { message, .. } | Event::Changed { message, .. } => version_ms(message),
            Event::ReadElsewhere { conversation } => conversation.read_horizon_ms(),
        }
    }
}

pub struct ChatSync {
    start_ms: u64,
    cursor_ms: u64,
    /// (version ms, conversation id, message id) already handled, kept only
    /// near the cursor
    seen: BTreeSet<(u64, String, u64)>,
    /// (message id, conversation id) delivered as new, kept only near the
    /// cursor: a later version of one is a change, not a new message
    delivered: BTreeSet<(u64, String)>,
    /// read horizon of each conversation, as last seen
    horizons: HashMap<String, u64>,
}

/// Each query starts this far before the cursor, so a message that reaches the
/// service late (stamped earlier than one we already saw) is still picked up.
const OVERLAP_MS: u64 = 30 * 1000;
/// How far behind the cursor we keep `seen` ids; must exceed OVERLAP_MS.
const SEEN_WINDOW_MS: u64 = 5 * 60 * 1000;

/// When the message last changed: `version`, else its id (arrival time).
fn version_ms(m: &Message) -> u64 {
    m.version
        .as_deref()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| m.sort_key().0)
}

/// A time property in ms (the service sends numbers, sometimes strings).
fn prop_ms(m: &Message, key: &str) -> Option<u64> {
    match m.properties.get(key)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

impl ChatSync {
    /// Starts delivering messages that arrive from `start_ms` on.
    pub fn new(start_ms: u64) -> Self {
        Self {
            start_ms,
            cursor_ms: start_ms,
            seen: BTreeSet::new(),
            delivered: BTreeSet::new(),
            horizons: HashMap::new(),
        }
    }

    pub fn starting_now() -> Self {
        Self::new(chrono::Utc::now().timestamp_millis() as u64)
    }

    pub fn cursor_ms(&self) -> u64 {
        self.cursor_ms
    }

    /// Where the next query starts.
    fn since(&self) -> u64 {
        self.cursor_ms.saturating_sub(OVERLAP_MS).max(self.start_ms)
    }

    pub async fn tick(&mut self, client: &ChatClient) -> Result<Vec<Event>> {
        let since = self.since();
        let convs = client.conversations_since(since).await?;
        let mut batch = Vec::new();
        for conv in convs.into_iter().filter(Conversation::is_chat) {
            // only read, renamed…: no message changed, no request for them
            let msgs = if conv.last_updated_message_version.is_none_or(|v| v >= since) {
                client.messages_since(&conv.id, since, 50).await?
            } else {
                Vec::new()
            };
            batch.push((conv, msgs));
        }
        Ok(self.apply(batch))
    }

    /// The pure part of `tick`: what the service returned -> events, and
    /// the cursor moved past it.
    pub fn apply(&mut self, batch: Vec<(Conversation, Vec<Message>)>) -> Vec<Event> {
        let since = self.since();
        let mut events = Vec::new();
        let mut max_version = self.cursor_ms;
        for (conv, msgs) in batch {
            // every change of the conversation up to its version was read
            // in this batch: the cursor can move past it
            max_version = max_version.max(conv.version.unwrap_or(0));
            let horizon = conv.read_horizon_ms();
            let known = self.horizons.insert(conv.id.clone(), horizon);
            if known.is_some_and(|k| horizon > k) {
                events.push(Event::ReadElsewhere { conversation: Box::new(conv.clone()) });
            }
            for message in msgs {
                let id = message.sort_key().0;
                let version = version_ms(&message);
                if version < since || !self.seen.insert((version, conv.id.clone(), id)) {
                    continue;
                }
                max_version = max_version.max(version);
                let shown = message.is_chat() || message.activity().is_some();
                // new: arrived inside this window and not delivered before
                if id >= since && self.delivered.insert((id, conv.id.clone())) {
                    if shown {
                        events.push(Event::NewMessage { conversation: Box::new(conv.clone()), message });
                    }
                    continue;
                }
                let change = if message.properties.get("deletetime").is_some() {
                    Change::Deleted
                } else if prop_ms(&message, "edittime").is_some_and(|t| t >= since) {
                    Change::Edited
                } else {
                    Change::Reactions
                };
                if shown || change == Change::Deleted {
                    events.push(Event::Changed { conversation: Box::new(conv.clone()), message, change });
                }
            }
        }
        self.cursor_ms = max_version;
        let floor = max_version.saturating_sub(SEEN_WINDOW_MS);
        self.seen = self.seen.split_off(&(floor, String::new(), 0));
        self.delivered = self.delivered.split_off(&(floor, String::new()));
        events.sort_by_key(Event::order);
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const T0: u64 = 1_800_000_000_000;

    fn conv(id: &str, horizon: u64) -> Conversation {
        serde_json::from_value(json!({
            "id": id,
            "properties": { "consumptionhorizon": format!("{horizon};{horizon};0") },
        }))
        .unwrap()
    }

    fn msg(id: u64, version: u64, properties: Value) -> Message {
        serde_json::from_value(json!({
            "id": id.to_string(),
            "version": version.to_string(),
            "messagetype": "RichText/Html",
            "content": "<p>hi</p>",
            "from": "https://x/v1/users/ME/contacts/8:orgid:a",
            "properties": properties,
        }))
        .unwrap()
    }

    fn kinds(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .map(|e| match e {
                Event::NewMessage { message, .. } => format!("new {}", message.sort_key().0 as i64 - T0 as i64),
                Event::Changed { message, change, .. } => format!("{change:?} {}", message.sort_key().0 as i64 - T0 as i64),
                Event::ReadElsewhere { conversation } => format!("read {}", conversation.id),
            })
            .collect()
    }

    #[test]
    fn new_messages_once_across_the_overlap() {
        let mut s = ChatSync::new(T0);
        let e = s.apply(vec![(conv("a", 0), vec![msg(T0 + 10, T0 + 10, json!({}))])]);
        assert_eq!(kinds(&e), ["new 10"]);
        assert_eq!(s.cursor_ms(), T0 + 10);
        // the next query overlaps: the same message comes back, plus a new one
        let e = s.apply(vec![(
            conv("a", 0),
            vec![msg(T0 + 10, T0 + 10, json!({})), msg(T0 + 20, T0 + 20, json!({}))],
        )]);
        assert_eq!(kinds(&e), ["new 20"]);
        // same id in another conversation is another message
        let e = s.apply(vec![(conv("b", 0), vec![msg(T0 + 20, T0 + 20, json!({}))])]);
        assert_eq!(kinds(&e), ["new 20"]);
    }

    #[test]
    fn changes_to_old_and_delivered_messages() {
        let mut s = ChatSync::new(T0);
        s.apply(vec![(conv("a", 0), vec![msg(T0 + 10, T0 + 10, json!({}))])]);
        let later = T0 + 60_000;
        let e = s.apply(vec![(
            conv("a", 0),
            vec![
                // an old message (before the sync started) got a reaction
                msg(T0 - 3_600_000, later, json!({ "emotions": [] })),
                // the one delivered above was edited
                msg(T0 + 10, later + 1, json!({ "edittime": later + 1 })),
                // and one was deleted
                msg(T0 - 7_200_000, later + 2, json!({ "deletetime": later + 2 })),
            ],
        )]);
        assert_eq!(kinds(&e), ["Reactions -3600000", "Edited 10", "Deleted -7200000"]);
        // seen again in the overlap: nothing
        let e = s.apply(vec![(conv("a", 0), vec![msg(T0 + 10, later + 1, json!({ "edittime": later + 1 }))])]);
        assert!(e.is_empty());
    }

    #[test]
    fn a_message_edited_before_it_was_delivered_is_new() {
        let mut s = ChatSync::new(T0);
        let e = s.apply(vec![(conv("a", 0), vec![msg(T0 + 10, T0 + 15, json!({ "edittime": T0 + 15 }))])]);
        assert_eq!(kinds(&e), ["new 10"]);
    }

    #[test]
    fn read_elsewhere_only_when_the_horizon_moves() {
        let mut s = ChatSync::new(T0);
        // first sight of the conversation: just remembered
        assert!(s.apply(vec![(conv("a", T0), vec![])]).is_empty());
        assert!(s.apply(vec![(conv("a", T0), vec![])]).is_empty());
        let e = s.apply(vec![(conv("a", T0 + 5), vec![])]);
        assert_eq!(kinds(&e), ["read a"]);
    }

    #[test]
    fn the_cursor_follows_the_conversation_version() {
        let mut s = ChatSync::new(T0);
        let mut c = conv("a", T0 + 40_000);
        c.version = Some(T0 + 40_000);
        s.apply(vec![(c, vec![])]);
        // a read with no message: the next query starts after it anyway
        assert_eq!(s.cursor_ms(), T0 + 40_000);
    }

    #[test]
    fn hidden_types_are_not_delivered_but_move_the_cursor() {
        let mut s = ChatSync::new(T0);
        let mut typing = msg(T0 + 10, T0 + 10, json!({}));
        typing.messagetype = Some("Control/Typing".into());
        assert!(s.apply(vec![(conv("a", 0), vec![typing])]).is_empty());
        assert_eq!(s.cursor_ms(), T0 + 10);
    }

    #[test]
    fn memory_stays_near_the_cursor() {
        let mut s = ChatSync::new(T0);
        for i in 0..100u64 {
            let t = T0 + i * 60_000;
            s.apply(vec![(conv("a", 0), vec![msg(t, t, json!({}))])]);
        }
        // a 5 minute window at one message a minute
        assert!(s.seen.len() <= 6 && s.delivered.len() <= 6, "{} {}", s.seen.len(), s.delivered.len());
    }
}
