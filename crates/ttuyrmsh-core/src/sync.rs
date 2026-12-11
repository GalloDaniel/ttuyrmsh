//! Incremental sync: "what changed since the cursor?"
//!
//! Each `tick` asks the chat service for conversations active since the cursor,
//! then fetches the new messages of those. Message ids are server arrival times
//! in ms, so the cursor is simply the highest id seen. Queries overlap the
//! cursor a little and the `seen` set drops what was already delivered.
//!
//! Today ticks run on a timer (polling). The trouter push channel will only
//! decide *when* to tick; this logic stays the same.

use std::collections::BTreeSet;

use anyhow::Result;

use crate::chatsvc::{ChatClient, Conversation, Message};

#[derive(Debug, Clone)]
pub enum Event {
    NewMessage {
        conversation: Box<Conversation>,
        message: Message,
    },
}

pub struct ChatSync {
    start_ms: u64,
    cursor_ms: u64,
    /// (id ms, conversation id) already delivered, kept only near the cursor.
    /// Ids alone can collide across conversations.
    seen: BTreeSet<(u64, String)>,
}

/// Each query starts this far before the cursor, so a message that reaches the
/// service late (stamped earlier than one we already saw) is still picked up.
const OVERLAP_MS: u64 = 30 * 1000;
/// How far behind the cursor we keep `seen` ids; must exceed OVERLAP_MS.
const SEEN_WINDOW_MS: u64 = 5 * 60 * 1000;

impl ChatSync {
    /// Starts delivering messages that arrive from `start_ms` on.
    pub fn new(start_ms: u64) -> Self {
        Self {
            start_ms,
            cursor_ms: start_ms,
            seen: BTreeSet::new(),
        }
    }

    pub fn starting_now() -> Self {
        Self::new(chrono::Utc::now().timestamp_millis() as u64)
    }

    pub fn cursor_ms(&self) -> u64 {
        self.cursor_ms
    }

    pub async fn tick(&mut self, client: &ChatClient) -> Result<Vec<Event>> {
        let since = self.cursor_ms.saturating_sub(OVERLAP_MS).max(self.start_ms);
        let convs = client.conversations_since(since).await?;
        let mut events = Vec::new();
        let mut max_id = self.cursor_ms;
        for conv in convs {
            if !conv.is_chat() || conv.last_message_ms() < since {
                continue;
            }
            let msgs = client.messages_since(&conv.id, since, 50).await?;
            for message in msgs {
                let id = message.sort_key().0;
                if id < since || !self.seen.insert((id, conv.id.clone())) {
                    continue;
                }
                max_id = max_id.max(id);
                if message.is_chat() {
                    events.push(Event::NewMessage {
                        conversation: Box::new(conv.clone()),
                        message,
                    });
                }
            }
        }
        self.cursor_ms = max_id;
        let floor = max_id.saturating_sub(SEEN_WINDOW_MS);
        self.seen = self.seen.split_off(&(floor, String::new()));
        events.sort_by_key(|e| match e {
            Event::NewMessage { message, .. } => message.sort_key().0,
        });
        Ok(events)
    }
}
