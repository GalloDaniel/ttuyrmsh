//! The Teams chat service ("chatsvc", ex-Skype messaging API):
//! `{chatService}/v1/users/ME/conversations/...`

use anyhow::{anyhow, bail, Context, Result};
use rand::Rng;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::profiles::Names;
use crate::session::Session;

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// The "chat with yourself" (Notes) conversation.
pub const NOTES_ID: &str = "48:notes";
const TARGET_TYPES: &str = "Passport|Skype|Lync|Thread|PSTN|Agent";

pub fn new_client_message_id() -> String {
    rand::thread_rng().gen::<u64>().to_string()
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .build()
        .expect("http client")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversationKind {
    OneOnOne,
    Group,
    Meeting,
    Channel,
    /// 48:notifications, 48:calllogs, ...
    System,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Conversation {
    pub id: String,
    #[serde(rename = "threadProperties", default)]
    pub thread_properties: Value,
    #[serde(default)]
    pub properties: Value,
    #[serde(rename = "lastMessage", default)]
    pub last_message: Option<Message>,
    /// time of the conversation's last change (ms): messages, reads, members
    #[serde(default)]
    pub version: Option<u64>,
    /// time of the last change to any of its messages (ms), edits and
    /// reactions on old ones included
    #[serde(rename = "lastUpdatedMessageVersion", default)]
    pub last_updated_message_version: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    pub key: String,
    /// MRIs of the people who reacted
    pub users: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub messagetype: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    /// URL ending in the sender MRI (".../contacts/8:orgid:<guid>")
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub imdisplayname: Option<String>,
    #[serde(default)]
    pub originalarrivaltime: Option<String>,
    #[serde(default)]
    pub composetime: Option<String>,
    #[serde(default)]
    pub clientmessageid: Option<String>,
    /// time of the last change (ms): edits, deletions, reactions
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub properties: Value,
}

impl Message {
    pub fn sender_mri(&self) -> Option<&str> {
        self.from.as_deref().and_then(|f| f.rsplit('/').next())
    }

    pub fn time(&self) -> Option<&str> {
        self.originalarrivaltime
            .as_deref()
            .or(self.composetime.as_deref())
    }

    /// Message ids are the server arrival time in ms, which gives a stable order
    /// even when edits/deletes bump a message in the API's own ordering.
    pub fn sort_key(&self) -> (u64, &str) {
        let id = self.id.as_deref().and_then(|i| i.parse().ok()).unwrap_or(0);
        (id, self.time().unwrap_or(""))
    }

    pub fn is_edited(&self) -> bool {
        self.properties
            .get("edittime")
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
    }

    /// Reactions with at least one person, in the order Teams lists them.
    pub fn reactions(&self) -> Vec<Reaction> {
        let Some(list) = self.properties.get("emotions") else {
            return Vec::new();
        };
        // usually an array, occasionally a JSON string
        let list: Value = match list {
            Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
            v => v.clone(),
        };
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let key = e.get("key")?.as_str()?.to_string();
                let users: Vec<String> = e
                    .get("users")?
                    .as_array()?
                    .iter()
                    .filter_map(|u| u.get("mri").and_then(Value::as_str).map(str::to_string))
                    .collect();
                (!users.is_empty()).then_some(Reaction { key, users })
            })
            .collect()
    }

    /// (itemid, MRI) of each mention, from the `mentions` property.
    pub fn mention_mris(&self) -> Vec<(String, String)> {
        let list: Vec<Value> = match &self.properties["mentions"] {
            Value::String(t) => serde_json::from_str(t).unwrap_or_default(),
            Value::Array(a) => a.clone(),
            _ => Vec::new(),
        };
        list.iter()
            .filter_map(|x| {
                let item = match &x["itemid"] {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => return None,
                };
                Some((item, x["mri"].as_str()?.to_string()))
            })
            .collect()
    }

    /// For forwarded messages, the original sender's MRI (the first one).
    pub fn forwarded_from(&self) -> Option<String> {
        self.forwarded_senders().into_iter().next()
    }

    /// Who wrote each forwarded message, in the order of its Forward
    /// quotes (`originalMessageContext`, `originalMessageContext1`, …).
    pub fn forwarded_senders(&self) -> Vec<String> {
        self.forwarded().into_iter().map(|(sender, _)| sender).collect()
    }

    /// Each forwarded message's sender (MRI) and when it was first sent
    /// (RFC 3339), in the order of its Forward quotes.
    pub fn forwarded(&self) -> Vec<(String, Option<String>)> {
        let mut out = Vec::new();
        for n in 0.. {
            let key = if n == 0 { "originalMessageContext".to_string() } else { format!("originalMessageContext{n}") };
            let Some(ctx) = self.properties.get(&key) else { break };
            let ctx: Value = match ctx {
                Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
                v => v.clone(),
            };
            let sender = ctx.get("originalSender").and_then(Value::as_str).unwrap_or_default().to_string();
            out.push((sender, ctx.get("originalSentTime").and_then(Value::as_str).map(str::to_string)));
        }
        out
    }

    /// Adds or removes `mri`'s `key` reaction locally (optimistic UI update).
    pub fn toggle_reaction_local(&mut self, key: &str, mri: &str, add: bool) {
        if !self.properties.is_object() {
            self.properties = json!({});
        }
        let mut list = match self.properties.get("emotions") {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_default(),
            _ => Vec::new(),
        };
        let pos = list.iter().position(|e| e["key"] == key);
        let idx = match pos {
            Some(i) => i,
            None => {
                list.push(json!({ "key": key, "users": [] }));
                list.len() - 1
            }
        };
        let users = list[idx]["users"].as_array().cloned().unwrap_or_default();
        let mut users: Vec<Value> = users.into_iter().filter(|u| u["mri"] != mri).collect();
        if add {
            let now = chrono::Utc::now().timestamp_millis();
            users.push(json!({ "mri": mri, "time": now, "value": now.to_string() }));
        }
        list[idx]["users"] = Value::Array(users);
        self.properties["emotions"] = Value::Array(list);
    }

    /// Deleted: `deletetime` set, or nothing left to show (no text, no
    /// files; a message that is only a file has empty content).
    pub fn is_deleted(&self) -> bool {
        self.properties.get("deletetime").is_some()
            || (self.content.as_deref().is_none_or(|c| c.trim().is_empty())
                && !self.is_card()
                && self.files().is_empty())
    }

    /// A chat message someone deleted: shown as "message deleted" in its
    /// place (what it said may still be in the cache's versions).
    pub fn is_removed(&self) -> bool {
        self.properties.get("deletetime").is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
            && matches!(
                self.messagetype.as_deref(),
                Some("Text") | Some("RichText") | Some("RichText/Html") | Some("RichText/Media_Card")
            )
    }

    /// Plain chat text (as opposed to thread events, typing signals, call logs...).
    pub fn is_chat(&self) -> bool {
        !self.is_deleted()
            && matches!(
            self.messagetype.as_deref(),
            Some("Text") | Some("RichText") | Some("RichText/Html") | Some("RichText/Media_Card")
        )
    }
}

impl Conversation {
    fn tp(&self, key: &str) -> Option<&str> {
        self.thread_properties.get(key).and_then(Value::as_str)
    }

    pub fn kind(&self) -> ConversationKind {
        let id = self.id.as_str();
        let thread_type = self.tp("threadType").unwrap_or("");
        if id == NOTES_ID {
            ConversationKind::OneOnOne
        } else if id.starts_with("48:") {
            ConversationKind::System
        } else if thread_type == "meeting" || id.starts_with("19:meeting_") {
            ConversationKind::Meeting
        } else if id.ends_with("@unq.gbl.spaces") || id.starts_with("8:") {
            ConversationKind::OneOnOne
        } else if matches!(thread_type, "space" | "topic")
            || id.ends_with("@thread.tacv2")
            || id.ends_with("@thread.skype")
        {
            ConversationKind::Channel
        } else {
            ConversationKind::Group
        }
    }

    pub fn thread_type(&self) -> &str {
        self.tp("threadType").unwrap_or("chat")
    }

    pub fn topic(&self) -> Option<&str> {
        self.tp("topic").filter(|t| !t.is_empty())
    }

    /// For 1:1 chats, the other person's MRI ("8:orgid:<guid>").
    /// The id is "19:<guidA>_<guidB>@unq.gbl.spaces", or the MRI itself.
    pub fn other_member(&self, me: &str) -> Option<String> {
        if self.id.starts_with("8:") {
            return Some(self.id.clone());
        }
        let inner = self
            .id
            .strip_prefix("19:")?
            .strip_suffix("@unq.gbl.spaces")?;
        let my_guid = me.rsplit(':').next()?;
        inner
            .split('_')
            .find(|g| *g != my_guid)
            .map(|g| format!("8:orgid:{g}"))
    }

    /// Best effort human title: topic, else the other person's name for
    /// 1:1s; your nickname for the chat (or the other person) first.
    pub fn title(&self, me: &str, names: &Names) -> String {
        let nick = names.nick(&self.id).or_else(|| self.other_member(me).and_then(|m| names.nick(&m)));
        if let Some(n) = nick {
            return n.to_string();
        }
        self.real_title(me, names)
    }

    /// Its title as Teams has it, the other person's own name for a 1:1.
    pub fn real_title(&self, me: &str, names: &Names) -> String {
        // your own chat, as Teams calls it: "Your Name (You)"
        if self.id == NOTES_ID {
            return format!("{} (You)", names.real(me).unwrap_or("Notes"));
        }
        if let Some(t) = self.topic() {
            return t.to_string();
        }
        if let Some(n) = self.other_member(me).and_then(|m| names.real(&m)) {
            return n.to_string();
        }
        if let Some(m) = &self.last_message {
            if m.sender_mri() != Some(me) {
                if let Some(n) = m.imdisplayname.as_deref().filter(|n| !n.is_empty()) {
                    return n.to_string();
                }
            }
        }
        match self.kind() {
            ConversationKind::OneOnOne => "(1:1)".into(),
            ConversationKind::Meeting => "(meeting)".into(),
            _ => "(untitled)".into(),
        }
    }

    /// Server arrival time (unix ms) of the last message, from its id.
    pub fn last_message_ms(&self) -> u64 {
        self.last_message.as_ref().map(|m| m.sort_key().0).unwrap_or(0)
    }

    /// Hidden from the chat list (Teams' "Hide", `unpinnedTime`) until a
    /// message comes after it.
    pub fn is_hidden(&self) -> bool {
        let v = self.properties.get("unpinnedTime");
        let at = v.and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0);
        at > 0 && at >= self.last_message_ms()
    }

    /// Muted (Teams' "Mute": the `alerts` property "false"): no
    /// notifications for it.
    pub fn is_muted(&self) -> bool {
        self.properties.get("alerts").and_then(Value::as_str) == Some("false")
    }

    /// Teams' "Copy link" of a chat.
    pub fn link(&self) -> String {
        let id = self.id.replace(':', "%3A").replace('@', "%40");
        format!("https://teams.microsoft.com/l/chat/{id}/conversations?context=%7B%22contextType%22%3A%22chat%22%7D")
    }

    /// Conversations a chat client cares about: everything but channels and
    /// the 48:* system feeds (except Notes).
    pub fn is_chat(&self) -> bool {
        !matches!(self.kind(), ConversationKind::System | ConversationKind::Channel)
    }

    /// Id (ms) of the last message we have read, from the consumption horizon
    /// ("<lastReadId>;<readAt>;<clientMessageId>").
    pub fn read_horizon_ms(&self) -> u64 {
        self.properties
            .get("consumptionhorizon")
            .and_then(Value::as_str)
            .and_then(|h| h.split(';').next())
            .and_then(|id| id.parse().ok())
            .unwrap_or(0)
    }

    /// When the read marker was last moved (ms), its second field.
    pub fn read_at_ms(&self) -> u64 {
        let h = self.properties.get("consumptionhorizon").and_then(Value::as_str).unwrap_or("");
        h.split(';').nth(1).and_then(|t| t.parse().ok()).unwrap_or(0)
    }

    /// "Mark as unread" (`consumptionHorizonBookmark`, "<id - 1>;<at>;<cmid>")
    /// that no read since has cleared. Cleared, it reads "0;<at>;0".
    pub fn marked_unread(&self) -> bool {
        let b = self.properties.get("consumptionHorizonBookmark").and_then(Value::as_str).unwrap_or("");
        let mut f = b.split(';').map(|t| t.parse::<u64>().unwrap_or(0));
        let (id, at) = (f.next().unwrap_or(0), f.next().unwrap_or(0));
        id > 0 && at > self.read_at_ms()
    }

    pub fn is_unread(&self, me: &str) -> bool {
        if self.marked_unread() {
            return true;
        }
        match &self.last_message {
            Some(m) => {
                m.is_chat()
                    && m.sender_mri() != Some(me)
                    && m.sort_key().0 > self.read_horizon_ms()
            }
            None => false,
        }
    }

    /// Link that opens this conversation in Teams web.
    pub fn web_url(&self) -> String {
        format!("https://teams.microsoft.com/l/chat/{}/0", encode(&self.id))
    }

    pub fn last_activity(&self) -> Option<&str> {
        self.last_message.as_ref().and_then(Message::time)
    }
}

/// A page of history: messages oldest first, and the link to the page
/// before it (None at the start of the conversation).
pub struct Page {
    pub messages: Vec<Message>,
    pub older: Option<String>,
}

/// A Teams reminder ("Remind me") on a message, from the `48:reminders`
/// stream: one per message, kept up to date there.
#[derive(Debug, Clone, PartialEq)]
pub struct ReminderRef {
    /// its entry in the `48:reminders` stream
    pub item_id: String,
    pub conversation: String,
    pub message_id: String,
    /// topic of the chat, when it has one
    pub topic: Option<String>,
    /// who wrote the message, and its start
    pub sender: Option<String>,
    pub preview: Option<String>,
    /// when Teams reminds you (ms)
    pub due_ms: i64,
    /// when you marked it done (ms); 0 while open
    pub done_ms: i64,
}

impl ReminderRef {
    pub fn is_done(&self) -> bool {
        self.done_ms > 0
    }

    /// Past its time and not done ("Vencimento" in Teams).
    pub fn is_overdue(&self, now_ms: i64) -> bool {
        !self.is_done() && self.due_ms <= now_ms
    }

    /// Taken away: "Remove reminder" on a done one marks the record, on an
    /// open one Teams writes a `deleteReminder` record over it.
    fn removed(m: &Value) -> bool {
        let p = &m["properties"];
        matches!(&p["isReminderDeleted"], Value::Bool(true)) || p["isReminderDeleted"] == "true" || p["activity"]["activitySubtype"] == "deleteReminder"
    }

    /// The reminder a record speaks of, removed or not.
    fn record(m: &Value) -> Option<Self> {
        let a = &m["properties"]["activity"];
        if a["activityType"] != "reminder" {
            return None;
        }
        let num = |v: &Value| v.as_i64().or_else(|| v.as_str().and_then(|t| t.parse().ok()));
        let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(str::to_string);
        let conversation = a["sourceThreadId"].as_str()?.to_string();
        let message_id = num(&a["sourceMessageId"])?.to_string();
        Some(ReminderRef {
            item_id: m["id"].as_str().unwrap_or_default().to_string(),
            conversation,
            message_id,
            topic: text(&a["sourceThreadTopic"]),
            sender: text(&a["sourceUserImDisplayName"]),
            preview: text(&a["messagePreview"]),
            due_ms: num(&m["properties"]["duedate"]).unwrap_or(0),
            done_ms: num(&m["properties"]["completeddate"]).unwrap_or(0),
        })
    }
}

/// A message saved for later (Teams' "Saved"): where it lives.
#[derive(Debug, Clone)]
pub struct SavedRef {
    pub conversation: String,
    pub message_id: String,
    /// topic of the chat, when it has one
    pub topic: Option<String>,
    /// when it was saved (ms)
    pub saved_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Meeting {
    pub subject: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub join_url: Option<String>,
    pub organizer: Option<String>,
    pub cancelled: bool,
}

/// What `/v1/threads/{id}` tells about a conversation.
#[derive(Debug, Clone, Default)]
pub struct ThreadInfo {
    /// member MRIs (people only)
    pub members: Vec<String>,
    /// each member's role ("Admin", "User", …), as the thread has it
    pub roles: std::collections::HashMap<String, String>,
    pub topic: Option<String>,
    pub meeting: Option<Meeting>,
    /// ids of the pinned messages, most recently pinned first
    pub pinned: Vec<String>,
}

/// Messages one forward can carry: the server allows 6 with a comment and
/// fails (500) on a 6th message without one; Teams lets you pick 5.
pub const FORWARD_MAX: usize = 5;

/// How much of a conversation the store holds without holes: every message
/// from `floor` to the newest one stored. Below it, `link` is the service's
/// link to the page before; `None` once the start of the conversation was
/// reached. Messages stored below `floor` sit past a hole: not shown until
/// paging from the service reaches them again.
#[derive(Debug, Clone, PartialEq)]
pub struct Chain {
    pub floor: u64,
    pub link: Option<String>,
}

/// Where a `ChatClient` keeps what the service sends, raw, as it comes
/// (ttuyrmsh-core's SQLite cache): every message and conversation fetched,
/// and how far back each conversation is known without holes.
pub trait Store: Send + Sync {
    fn put_messages(&self, raws: &[Value]) -> Result<()>;
    fn put_conversations(&self, raws: &[Value]) -> Result<()>;
    /// Id of the newest stored message of `conv`.
    fn newest_id(&self, conv: &str) -> Result<Option<u64>>;
    fn chain(&self, conv: &str) -> Result<Option<Chain>>;
    fn set_chain(&self, conv: &str, chain: &Chain) -> Result<()>;
    /// Forget that `conv` is complete down to some point.
    fn break_chain(&self, conv: &str) -> Result<()>;
}

pub struct ChatClient {
    http: reqwest::Client,
    pub(crate) base: String,
    token: String,
    /// where what comes back is written, raw (see `Store`)
    cache: Option<std::sync::Arc<dyn Store>>,
}

impl ChatClient {
    pub fn new(http: reqwest::Client, session: &Session) -> Self {
        Self {
            http,
            base: session.chat_service.clone(),
            token: session.skype_token.clone(),
            cache: None,
        }
    }

    /// Writes every message and conversation fetched to `cache`.
    pub fn with_cache(mut self, cache: std::sync::Arc<dyn Store>) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Messages as the service sent them: into the cache (errors ignored:
    /// the cache is a copy), then parsed.
    fn take_messages(&self, v: &mut Value) -> Result<Vec<Message>> {
        let raws = match v["messages"].take() {
            Value::Array(a) => a,
            _ => Vec::new(),
        };
        if let Some(c) = &self.cache {
            let _ = c.put_messages(&raws);
        }
        serde_json::from_value(Value::Array(raws)).context("messages")
    }

    pub(crate) fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{}", self.base, path))
            .header("Authentication", format!("skypetoken={}", self.token))
            .header("X-Skypetoken", &self.token)
            .header("BehaviorOverride", "redirectAs404")
            .header("Accept", "application/json; ver=1.0;")
            .header("Origin", "https://teams.microsoft.com")
            .header("Referer", "https://teams.microsoft.com/")
    }

    pub(crate) async fn get_json(&self, path: &str) -> Result<Value> {
        let resp = self.req(reqwest::Method::GET, path).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            bail!("GET {path}: HTTP {status}: {body}");
        }
        serde_json::from_str(&body).with_context(|| format!("GET {path}: bad JSON"))
    }

    /// Most recently active conversations first.
    pub async fn conversations(&self) -> Result<Vec<Conversation>> {
        self.conversations_since(0).await
    }

    /// Conversations with activity at or after `since_ms` (unix ms), most recent first.
    pub async fn conversations_since(&self, since_ms: u64) -> Result<Vec<Conversation>> {
        let path = format!(
            "/v1/users/ME/conversations?view=msnp24Equivalent&pageSize=200&startTime={since_ms}&targetType={TARGET_TYPES}"
        );
        let mut v = self.get_json(&path).await?;
        let raws = match v["conversations"].take() {
            Value::Array(a) => a,
            _ => Vec::new(),
        };
        if let Some(c) = &self.cache {
            let _ = c.put_conversations(&raws);
        }
        let mut convs: Vec<Conversation> = serde_json::from_value(Value::Array(raws)).context("conversations")?;
        convs.sort_by(|a, b| b.last_activity().cmp(&a.last_activity()));
        Ok(convs)
    }

    /// One page of the whole chat list, into the cache: the first page
    /// (`link` None) or the one a previous page linked to. Returns how
    /// many conversations came and the link to the next (older) page.
    pub async fn conversations_page(&self, link: Option<&str>) -> Result<(usize, Option<String>)> {
        let path = match link {
            None => format!("/v1/users/ME/conversations?view=msnp24Equivalent&pageSize=200&startTime=0&targetType={TARGET_TYPES}"),
            Some(l) => match l.strip_prefix(&self.base).filter(|p| p.starts_with("/v1/")) {
                Some(p) => p.to_string(),
                None => bail!("unexpected chat list link"),
            },
        };
        let mut v = self.get_json(&path).await?;
        let raws = match v["conversations"].take() {
            Value::Array(a) => a,
            _ => Vec::new(),
        };
        if let Some(c) = &self.cache {
            c.put_conversations(&raws)?;
        }
        // an empty page is the end, whatever the link says
        let next = v["_metadata"]["backwardLink"]
            .as_str()
            .filter(|l| !l.is_empty() && !raws.is_empty())
            .map(str::to_string);
        Ok((raws.len(), next))
    }

    /// Latest `page_size` messages, oldest first (deleted ones included; see `is_chat`).
    pub async fn messages(&self, conv_id: &str, page_size: u32) -> Result<Vec<Message>> {
        self.messages_since(conv_id, 1, page_size).await
    }

    /// The latest `page_size` messages, with the link to older ones.
    pub async fn latest_page(&self, conv_id: &str, page_size: u32) -> Result<Page> {
        let path = format!(
            "/v1/users/ME/conversations/{}/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize={page_size}&startTime=1",
            encode(conv_id)
        );
        self.page(&path).await
    }

    /// The latest `page_size` messages as the service sent them (for
    /// `inventory`: fields `Message` does not read yet).
    pub async fn latest_page_raw(&self, conv_id: &str, page_size: u32) -> Result<Vec<Value>> {
        let path = format!(
            "/v1/users/ME/conversations/{}/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize={page_size}&startTime=1",
            encode(conv_id)
        );
        let v = self.get_json(&path).await?;
        Ok(v["messages"].as_array().cloned().unwrap_or_default())
    }

    /// The latest page, keeping the cache's chain for `conv_id` honest
    /// (see `Chain`). Also returns the new floor when the chain
    /// started over at this page: anything shown below it sits past a hole.
    pub async fn latest_page_tracked(&self, conv_id: &str, page_size: u32) -> Result<(Page, Option<u64>)> {
        let before = self.cache.as_ref().and_then(|c| c.newest_id(conv_id).ok().flatten());
        let page = self.latest_page(conv_id, page_size).await?;
        let mut restarted = None;
        if let Some(cache) = &self.cache {
            let oldest = page.messages.first().map(|m| m.sort_key().0);
            // does the cache run into this page without a hole?
            let touches = match (before, oldest) {
                (Some(newest), Some(oldest)) => oldest <= newest,
                _ => true,
            };
            if !touches || cache.chain(conv_id).ok().flatten().is_none() {
                let floor = oldest.unwrap_or(0);
                let _ = cache.set_chain(conv_id, &Chain { floor, link: page.older.clone() });
                restarted = Some(floor);
            }
        }
        Ok((page, restarted))
    }

    /// The page behind `link`; when it continues the cache's chain for
    /// `conv_id`, the chain grows down to it.
    pub async fn older_page_tracked(&self, conv_id: &str, link: &str) -> Result<Page> {
        let page = self.older_page(link).await?;
        if let Some(cache) = &self.cache {
            if cache.chain(conv_id).ok().flatten().is_some_and(|c| c.link.as_deref() == Some(link)) {
                let floor = page.messages.first().map_or(0, |m| m.sort_key().0);
                let _ = cache.set_chain(conv_id, &Chain { floor, link: page.older.clone() });
            }
        }
        Ok(page)
    }

    /// The page behind a `Page::older` link.
    pub async fn older_page(&self, link: &str) -> Result<Page> {
        // the link is absolute; follow it only on our own chat service
        let Some(path) = link.strip_prefix(&self.base).filter(|p| p.starts_with("/v1/")) else {
            bail!("unexpected history link");
        };
        self.page(path).await
    }

    async fn page(&self, path: &str) -> Result<Page> {
        let mut v = self.get_json(path).await?;
        let mut messages = self.take_messages(&mut v)?;
        messages.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        // an empty page means the start was reached, whatever the link says
        let older = v["_metadata"]["backwardLink"]
            .as_str()
            .filter(|l| !l.is_empty() && !messages.is_empty())
            .map(str::to_string);
        Ok(Page { messages, older })
    }

    /// One message by id.
    pub async fn message(&self, conv_id: &str, message_id: &str) -> Result<Message> {
        let v = self
            .get_json(&format!(
                "/v1/users/ME/conversations/{}/messages/{}?view=supportsMessageProperties",
                encode(conv_id),
                encode(message_id)
            ))
            .await?;
        if let Some(c) = &self.cache {
            let _ = c.put_messages(std::slice::from_ref(&v));
        }
        serde_json::from_value(v).context("message")
    }

    /// Saves a message for later, or un-saves it (Teams' bookmark).
    pub async fn set_saved(&self, conv_id: &str, message_id: &str, saved: bool) -> Result<()> {
        let id: u64 = message_id.parse().context("message id")?;
        let path = format!("/v1/users/ME/conversations/{}/rcmetadata/{id}", encode(conv_id));
        let body = json!({ "s": if saved { 1 } else { 0 }, "mid": id });
        let resp = self.req(reqwest::Method::PUT, &path).json(&body).send().await?;
        let status = resp.status();
        // taking away what is no longer saved: done already
        if !saved && status == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        if !status.is_success() {
            bail!("save: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }

    /// Saved messages, most recently saved first. The `48:saved` stream has
    /// one record per message ever saved, turned from `saved` to `unSaved`
    /// a few seconds after it is taken away; past its first 200 records,
    /// three older pages (800 records in all).
    pub async fn saved(&self) -> Result<Vec<SavedRef>> {
        let mut v = self
            .get_json("/v1/users/ME/conversations/48%3Asaved/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize=200&startTime=1")
            .await?;
        let mut records: Vec<Value> = v["messages"].as_array().cloned().unwrap_or_default();
        for _ in 0..3 {
            let Some(path) = v["_metadata"]["backwardLink"].as_str().filter(|l| !l.is_empty()).and_then(|l| l.strip_prefix(&self.base)).filter(|p| p.starts_with("/v1/")).map(str::to_string) else { break };
            if v["messages"].as_array().is_none_or(|a| a.is_empty()) {
                break;
            }
            v = self.get_json(&path).await?;
            records.extend(v["messages"].as_array().cloned().unwrap_or_default());
        }
        let mut out = Vec::new();
        for m in &records {
            let a = &m["properties"]["activity"];
            if a["activityType"] != "savedMessage" || a["activitySubtype"] != "saved" {
                continue;
            }
            let (Some(conversation), Some(message_id)) = (
                a["sourceThreadId"].as_str(),
                a["sourceMessageId"].as_u64().map(|n| n.to_string()).or_else(|| a["sourceMessageId"].as_str().map(str::to_string)),
            ) else {
                continue;
            };
            if out.iter().any(|r: &SavedRef| r.message_id == message_id) {
                continue;
            }
            out.push(SavedRef {
                conversation: conversation.to_string(),
                message_id,
                topic: a["sourceThreadTopic"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
                saved_ms: m["id"].as_str().and_then(|i| i.parse().ok()).unwrap_or(0),
            });
        }
        out.sort_by_key(|r| std::cmp::Reverse(r.saved_ms));
        Ok(out)
    }

    /// Your reminders, the soonest first; done ones after, the latest done
    /// first.
    pub async fn reminders(&self) -> Result<Vec<ReminderRef>> {
        let v = self
            .get_json("/v1/users/ME/conversations/48%3Areminders/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize=200&startTime=1")
            .await?;
        Ok(reminders_from(&v))
    }

    /// Members, topic and meeting details of a conversation.
    pub async fn thread_info(&self, conv_id: &str) -> Result<ThreadInfo> {
        // Notes has a thread (its pins live there); other 48: streams not
        if conv_id.starts_with("48:") && conv_id != NOTES_ID {
            return Ok(ThreadInfo::default());
        }
        let v = self
            .get_json(&format!("/v1/threads/{}?view=msnp24Equivalent", encode(conv_id)))
            .await?;
        let people: Vec<&Value> = v["members"].as_array().into_iter().flatten().filter(|m| m["id"].as_str().is_some_and(|id| id.starts_with("8:"))).collect();
        let members = people.iter().filter_map(|m| m["id"].as_str()).map(str::to_string).collect();
        let roles = people
            .iter()
            .filter_map(|m| Some((m["id"].as_str()?.to_string(), m["role"].as_str().filter(|r| !r.is_empty())?.to_string())))
            .collect();
        let meeting = v["properties"]["meeting"]
            .as_str()
            .and_then(|m| serde_json::from_str::<Value>(m).ok())
            .map(|m| {
                let s = |k: &str| m[k].as_str().filter(|v| !v.is_empty()).map(str::to_string);
                Meeting {
                    subject: s("subject"),
                    start: s("startTime"),
                    end: s("endTime"),
                    join_url: s("meetingJoinUrl"),
                    organizer: s("organizerId").map(|id| format!("8:orgid:{id}")),
                    cancelled: m["isCancelled"].as_bool().unwrap_or(false),
                }
            });
        // a JSON string: [{"itemId": "<message id>", "itemType": "Message"}]
        let pinned = v["properties"]["pinnedItems"]
            .as_str()
            .and_then(|p| serde_json::from_str::<Vec<Value>>(p).ok())
            .into_iter()
            .flatten()
            .filter(|i| i["itemType"].as_str() == Some("Message"))
            .filter_map(|i| i["itemId"].as_str().map(str::to_string))
            .collect();
        Ok(ThreadInfo {
            members,
            roles,
            topic: v["properties"]["topic"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
            meeting,
            pinned,
        })
    }

    /// Pins (for everyone) or unpins a message. The thread keeps the whole
    /// list, so it is read fresh, changed and written back; a pin goes first.
    pub async fn set_pinned(&self, conv_id: &str, message_id: &str, pin: bool) -> Result<()> {
        let mut ids = self.thread_info(conv_id).await?.pinned;
        ids.retain(|i| i != message_id);
        if pin {
            ids.insert(0, message_id.to_string());
        }
        let items: Vec<Value> = ids.iter().map(|i| json!({ "itemId": i, "itemType": "Message" })).collect();
        let body = json!({ "pinnedItems": serde_json::to_string(&items)? });
        let path = format!("/v1/threads/{}/properties?name=pinnedItems", encode(conv_id));
        self.put_ok(&path, &body, if pin { "pin" } else { "unpin" }).await
    }

    /// Teams' "Remind me": Teams reminds you of the message at `at_ms`
    /// (in its activity feed, on every device); again on one it reminds of
    /// moves it; 0 marks it done.
    pub async fn remind(&self, conv_id: &str, message_id: &str, at_ms: i64) -> Result<()> {
        let mid: u64 = message_id.parse().context("reminders need a server message id")?;
        let path = format!("/v1/users/ME/conversations/{}/rcmetadata/{mid}", encode(conv_id));
        self.put_ok(&path, &json!({ "r": at_ms, "mid": mid }), "remind").await
    }

    /// Teams' "Mark as completed" on a reminder.
    pub async fn complete_reminder(&self, conv_id: &str, message_id: &str) -> Result<()> {
        self.remind(conv_id, message_id, 0).await
    }

    /// Teams' "Remove reminder": off the message; a done one the message
    /// no longer has (404 RcmNotFound) is taken out of the `48:reminders`
    /// stream instead, as Teams does.
    pub async fn remove_reminder(&self, r: &ReminderRef) -> Result<()> {
        let mid: u64 = r.message_id.parse().context("reminders need a server message id")?;
        let path = format!("/v1/users/ME/conversations/{}/rcmetadata/{mid}", encode(&r.conversation));
        match self.put_ok(&path, &json!({ "dr": true, "mid": mid }), "remove reminder").await {
            Err(e) if format!("{e:#}").contains("RcmNotFound") && !r.item_id.is_empty() => {
                let path = format!("/v1/users/ME/conversations/48%3Areminders/messages/{}/properties?name=isReminderDeleted", encode(&r.item_id));
                self.put_ok(&path, &json!({ "isReminderDeleted": "true" }), "remove reminder").await
            }
            res => res,
        }
    }

    /// Teams' "Mark as unread": the chat shows unread from `message` on,
    /// until it is read again.
    pub async fn mark_unread(&self, conv_id: &str, message: &Message) -> Result<()> {
        let id = message.sort_key().0;
        if id == 0 {
            bail!("the message has no server id yet");
        }
        let cmid = message.clientmessageid.clone().unwrap_or_else(|| id.to_string());
        let now = chrono::Utc::now().timestamp_millis();
        let body = json!({ "consumptionHorizonBookmark": format!("{};{now};{cmid}", id - 1) });
        let path = format!("/v1/users/ME/conversations/{}/properties?name=consumptionHorizonBookmark", encode(conv_id));
        self.put_ok(&path, &body, "mark unread").await
    }

    /// Clears a "Mark as unread", as opening the chat in Teams does (the
    /// read marker alone does not, when it is already at the last message).
    pub async fn clear_unread_mark(&self, conv_id: &str) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        let body = json!({ "consumptionHorizonBookmark": format!("0;{now};0") });
        let path = format!("/v1/users/ME/conversations/{}/properties?name=consumptionHorizonBookmark", encode(conv_id));
        self.put_ok(&path, &body, "clear unread").await
    }

    /// Teams' "Hide" on a chat: out of the list until something new comes
    /// (`unpinnedTime`), and its history up to now hidden
    /// (`historyHiddenTime`), as Teams web sets them.
    pub async fn hide_chat(&self, conv_id: &str) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        let base = format!("/v1/users/ME/conversations/{}/properties", encode(conv_id));
        self.put_ok(&format!("{base}?name=unpinnedTime"), &json!({ "unpinnedTime": now }), "hide").await?;
        self.put_ok(&format!("{base}?name=historyHiddenTime"), &json!({ "historyHiddenTime": now.to_string() }), "hide").await
    }

    /// Teams' "Mute" on a chat: the `alerts` property, "false" while
    /// muted (no notifications for it), as Teams web's
    /// setChatConversationMuteStatus sets it. Not on Notes (48:notes):
    /// the service takes it on threads only.
    pub async fn set_muted(&self, conv_id: &str, muted: bool) -> Result<()> {
        let path = format!("/v1/users/ME/conversations/{}/properties?name=alerts", encode(conv_id));
        self.put_ok(&path, &json!({ "alerts": if muted { "false" } else { "true" } }), "mute").await
    }

    /// How far each member has read (`consumptionhorizons`): (mri, id of
    /// the last message read, in ms). Members who turned read receipts off
    /// are not there.
    pub async fn read_horizons(&self, conv_id: &str) -> Result<Vec<(String, u64)>> {
        let v = self.get_json(&format!("/v1/threads/{}/consumptionhorizons", encode(conv_id))).await?;
        Ok(parse_horizons(&v))
    }

    /// Undoes `hide_chat`: both marks back to 0 (the service takes no
    /// property away), so the chat and its history show again.
    pub async fn unhide_chat(&self, conv_id: &str) -> Result<()> {
        let base = format!("/v1/users/ME/conversations/{}/properties", encode(conv_id));
        self.put_ok(&format!("{base}?name=historyHiddenTime"), &json!({ "historyHiddenTime": "0" }), "unhide").await?;
        self.put_ok(&format!("{base}?name=unpinnedTime"), &json!({ "unpinnedTime": 0 }), "unhide").await
    }

    async fn put_ok(&self, path: &str, body: &Value, what: &str) -> Result<()> {
        let resp = self.req(reqwest::Method::PUT, path).json(body).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("{what}: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }

    /// Up to `page_size` messages at or after `since_ms`, oldest first.
    pub async fn messages_since(
        &self,
        conv_id: &str,
        since_ms: u64,
        page_size: u32,
    ) -> Result<Vec<Message>> {
        let path = format!(
            "/v1/users/ME/conversations/{}/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize={page_size}&startTime={since_ms}",
            encode(conv_id)
        );
        let mut v = self.get_json(&path).await?;
        let mut msgs = self.take_messages(&mut v)?;
        // a full page: there may be more since `since_ms` than we got, so
        // the cache can no longer vouch for this conversation having no holes
        if msgs.len() >= page_size as usize {
            if let Some(c) = &self.cache {
                let _ = c.break_chain(conv_id);
            }
        }
        msgs.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        Ok(msgs)
    }

    /// The official join link of a meeting chat (from the thread's `meeting`
    /// property; it carries the organizer, which Teams web needs).
    pub async fn meeting_join_url(&self, conv_id: &str) -> Result<Option<String>> {
        Ok(self.thread_info(conv_id).await?.meeting.and_then(|m| m.join_url))
    }

    /// Moves our read marker to `message` (others see it as a read receipt).
    pub async fn mark_read(&self, conv_id: &str, message: &Message) -> Result<()> {
        let id = message.sort_key().0;
        if id == 0 {
            return Ok(());
        }
        let cmid = message.clientmessageid.clone().unwrap_or_else(|| id.to_string());
        let now = chrono::Utc::now().timestamp_millis();
        let body = json!({ "consumptionhorizon": format!("{id};{now};{cmid}") });
        let path = format!(
            "/v1/users/ME/conversations/{}/properties?name=consumptionhorizon",
            encode(conv_id)
        );
        let resp = self
            .req(reqwest::Method::PUT, &path)
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("mark read: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }

    /// Sends an HTML message. `client_message_id` (see `new_client_message_id`)
    /// comes back on the server copy, which lets a UI match its local echo.
    /// Replaces the text of one of your messages (Teams shows "edited").
    /// `mentions`: the `mentions` property (see `html::with_mentions`).
    pub async fn edit(&self, conv_id: &str, message_id: &str, html: &str, display_name: &str, mentions: &str) -> Result<()> {
        let html = &crate::html::teams_emoji(html);
        let body = json!({
            "content": html,
            "messagetype": "RichText/Html",
            "contenttype": "text",
            "amsreferences": crate::upload::references(html),
            "imdisplayname": display_name,
            "properties": { "importance": "", "subject": "", "mentions": mentions },
        });
        let path = format!("/v1/users/ME/conversations/{}/messages/{}", encode(conv_id), encode(message_id));
        let resp = self.req(reqwest::Method::PUT, &path).json(&body).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("edit: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }

    /// Deletes one of your messages (Teams shows "This message has been
    /// deleted"; the cache keeps what it said).
    pub async fn delete(&self, conv_id: &str, message_id: &str) -> Result<()> {
        let path = format!(
            "/v1/users/ME/conversations/{}/messages/{}?behavior=softDelete",
            encode(conv_id),
            encode(message_id)
        );
        let resp = self.req(reqwest::Method::DELETE, &path).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("delete: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }

    // ---------- new chats and groups ----------

    /// Makes a group chat of `members` (you included), everyone an admin as
    /// Teams does; returns its id. Nobody sees it before a message.
    pub async fn create_group(&self, members: &[String], topic: Option<&str>) -> Result<String> {
        let members: Vec<Value> = members.iter().map(|m| json!({ "id": m, "role": "Admin" })).collect();
        let mut props = json!({ "threadType": "chat", "fixedRoster": "false", "chatFilesIndexId": "2" });
        if let Some(t) = topic.filter(|t| !t.trim().is_empty()) {
            props["topic"] = json!(t.trim());
        }
        let resp = self
            .req(reqwest::Method::POST, "/v1/threads")
            .json(&json!({ "members": members, "properties": props }))
            .send()
            .await?;
        let status = resp.status();
        let location = resp
            .headers()
            .get("Location")
            .and_then(|l| l.to_str().ok())
            .map(str::to_string);
        if !status.is_success() {
            bail!("new group: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        // ".../v1/threads/19:…@thread.v2"
        location
            .as_deref()
            .and_then(|l| l.rsplit('/').next())
            .map(|id| url::form_urlencoded::parse(format!("x={id}").as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default())
            .filter(|id| id.starts_with("19:"))
            .ok_or_else(|| anyhow!("new group: no id in the answer"))
    }

    /// Makes our 1:1 chat with Teams' test-call bot (Teams makes it on the
    /// first test call; a call adds the bot naming it). Only that bot.
    pub async fn create_echo_chat(&self, me: &str) -> Result<()> {
        const ECHO_BOT: &str = "28:cf28171e-fcfd-47e4-a1d6-79460b0b3ca0";
        let members = json!([{ "id": me, "role": "Admin" }, { "id": ECHO_BOT, "role": "Admin" }]);
        let props = json!({ "threadType": "chat", "fixedRoster": true, "uniquerosterthread": true, "chatFilesIndexId": "2" });
        let req = self.req(reqwest::Method::POST, "/v1/threads").json(&json!({ "members": members, "properties": props }));
        self.ok(req, "the test bot's chat").await
    }

    /// Renames a group chat (empty: back to the members' names).
    pub async fn rename(&self, conv_id: &str, topic: &str) -> Result<()> {
        let path = format!("/v1/threads/{}/properties?name=topic", encode(conv_id));
        self.ok(self.req(reqwest::Method::PUT, &path).json(&json!({ "topic": topic.trim() })), "rename").await
    }

    /// Sets a group's picture to a view `group_picture::upload` made.
    pub async fn set_picture(&self, conv_id: &str, view: &str) -> Result<()> {
        if !crate::media::is_teams_media(view) {
            bail!("group picture: not on Teams' media service");
        }
        let path = format!("/v1/threads/{}/properties?name=picture", encode(conv_id));
        self.ok(self.req(reqwest::Method::PUT, &path).json(&json!({ "picture": crate::group_picture::property(view) })), "group picture").await
    }

    /// An invoke of an app's bot in a chat, as Teams sends it (a message
    /// extension's `composeExtension/submitAction`, for one): the bot's
    /// answer. `aad` is your token for api.spaces.skype.com, which the app
    /// uses to act as you (Polls makes the form in your Forms). `lang`
    /// ("pt-br") is the language the app answers and posts in.
    #[allow(clippy::too_many_arguments)]
    pub async fn app_invoke(&self, conv_id: &str, bot: &str, app: &str, name: &str, value: Value, me_name: &str, aad: &str, lang: &str) -> Result<Value> {
        let body = json!({
            "name": name,
            "appId": app,
            "value": value,
            "imdisplayname": me_name,
            "userAadToken": aad,
            "conversation": { "id": conv_id },
        });
        let path = format!("/v1/agents/{}/invoke", encode(bot));
        let lang = if !lang.is_empty() && lang.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') { lang } else { "en-us" };
        let req = self.req(reqwest::Method::POST, &path).header("ClientInfo", format!("lcid={lang}")).header("Accept-Language", lang);
        let resp = req.json(&body).send().await.map_err(|e| {
            if e.is_connect() {
                anyhow!("Teams couldn't be reached ({e}); nothing was sent")
            } else {
                anyhow!("no answer came ({e}); look in Teams before trying again")
            }
        })?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| anyhow!("the answer didn't arrive whole ({e}); look in Teams before trying again"))?;
        if !status.is_success() {
            bail!("{name}: HTTP {status}: {}", text.chars().take(300).collect::<String>());
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| anyhow!("{name}: an answer that can't be read ({e})"))
    }

    /// Adds someone to a group chat.
    pub async fn add_member(&self, conv_id: &str, mri: &str) -> Result<()> {
        let path = format!("/v1/threads/{}/members/{}", encode(conv_id), encode(mri));
        self.ok(self.req(reqwest::Method::PUT, &path).json(&json!({ "role": "Admin" })), "add member").await
    }

    /// Takes someone out of a group chat; yourself: you leave it.
    pub async fn remove_member(&self, conv_id: &str, mri: &str) -> Result<()> {
        let path = format!("/v1/threads/{}/members/{}", encode(conv_id), encode(mri));
        self.ok(self.req(reqwest::Method::DELETE, &path), "remove member").await
    }

    async fn ok(&self, req: reqwest::RequestBuilder, what: &str) -> Result<()> {
        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("{what}: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }

    pub async fn send_html(
        &self,
        conv_id: &str,
        html: &str,
        display_name: &str,
        client_message_id: &str,
    ) -> Result<Option<String>> {
        let props = json!({ "importance": "", "subject": "" });
        self.send_with_properties(conv_id, html, display_name, client_message_id, props)
            .await
    }

    pub async fn send_with_properties(
        &self,
        conv_id: &str,
        html: &str,
        display_name: &str,
        client_message_id: &str,
        properties: Value,
    ) -> Result<Option<String>> {
        // emoji as Teams' own pictures, as Teams sends them
        let html = &crate::html::teams_emoji(html);
        let body = json!({
            "content": html,
            "messagetype": "RichText/Html",
            "contenttype": "text",
            "amsreferences": crate::upload::references(html),
            "clientmessageid": client_message_id,
            "imdisplayname": display_name,
            "properties": properties,
        });
        let path = format!("/v1/users/ME/conversations/{}/messages", encode(conv_id));
        let resp = self
            .req(reqwest::Method::POST, &path)
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("send: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        // the new message's id is its arrival time
        let v: Value = resp.json().await.unwrap_or_default();
        Ok(v.get("OriginalArrivalTime").and_then(Value::as_u64).map(|t| t.to_string()))
    }

    /// Sends `bot` an `Action.Execute` of the card it posted as `message_id`
    /// (`value` from `activity::execute_value`), as Teams does: an
    /// `adaptiveCard/action` invoke through the chat service. A poll's vote,
    /// its refresh.
    pub async fn card_action(&self, conv_id: &str, message_id: &str, bot: &str, value: Value) -> Result<CardReply> {
        let body = json!({
            "name": "adaptiveCard/action",
            "value": value,
            "messageType": "RichText/Media_Card",
            "serverMessageId": message_id,
            "conversation": { "id": conv_id },
        });
        let path = format!("/v1/agents/{}/invoke", encode(bot));
        // each error says whether it may have been taken: only one that
        // never left, or that the app refused, surely wasn't
        let resp = self.req(reqwest::Method::POST, &path).json(&body).send().await.map_err(|e| {
            if e.is_connect() {
                anyhow!("Teams couldn't be reached ({e}); nothing was sent")
            } else {
                anyhow!("no answer came ({e}); look in Teams before trying again")
            }
        })?;
        let status = resp.status();
        // a body cut short says nothing of whether it was taken
        let text = resp.text().await.map_err(|e| anyhow!("the answer didn't arrive whole ({e}); look in Teams before trying again"))?;
        if !status.is_success() {
            bail!("HTTP {status}: {text}");
        }
        card_reply(&text)
    }

    /// Tells the chat you are typing (`still`) or stopped without sending.
    /// Other clients show "typing…" for a few seconds after each signal.
    pub async fn typing(&self, conv_id: &str, display_name: &str, still: bool) -> Result<()> {
        let body = json!({
            "content": "",
            "messagetype": if still { "Control/Typing" } else { "Control/ClearTyping" },
            "contenttype": "Application/Message",
            "imdisplayname": display_name,
        });
        let path = format!("/v1/users/ME/conversations/{}/messages", encode(conv_id));
        self.req(reqwest::Method::POST, &path)
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// Forwards messages of `source_id` (ids, any order) to `targets` as
    /// Teams does: one message per target, each forwarded message a quote
    /// in it, oldest first. Returns the new message ids. At most
    /// `FORWARD_MAX` messages a call; `comment` (HTML) goes above them.
    pub async fn forward_many(&self, source_id: &str, message_ids: &[String], targets: &[String], comment: Option<&str>) -> Result<Vec<String>> {
        let mut ids: Vec<&String> = message_ids.iter().collect();
        ids.sort_by_key(|i| i.parse::<u64>().unwrap_or(0));
        let mut body = json!({
            "targetThreadIds": targets,
            "messageIds": ids,
            "templateId": "basic_forward_message_template",
        });
        // a message of its own, as a send's body
        if let Some(c) = comment.filter(|c| !c.trim().is_empty()) {
            body["additionalMessage"] = json!({
                "content": crate::html::teams_emoji(c),
                "messagetype": "RichText/Html",
                "contenttype": "text",
                "clientmessageid": new_client_message_id(),
                "properties": { "importance": "", "subject": "" },
            });
        }
        let path = format!("/v1/users/ME/conversations/{}/messages/forward", encode(source_id));
        let resp = self.req(reqwest::Method::POST, &path).json(&body).send().await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("forward: HTTP {status}: {text}");
        }
        let results: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
        let mut out = Vec::new();
        for r in &results {
            match r["statusCode"].as_u64() {
                Some(200..=299) => out.extend(r["messageId"].as_str().map(str::to_string)),
                code => bail!("forward to a chat failed: status {}", code.map_or("?".into(), |c| c.to_string())),
            }
        }
        Ok(out)
    }

    /// Adds (`add`) or removes our reaction `key` on a message.
    pub async fn react(&self, conv_id: &str, message_id: &str, key: &str, add: bool) -> Result<()> {
        let path = format!(
            "/v1/users/ME/conversations/{}/messages/{}/properties?name=emotions",
            encode(conv_id),
            encode(message_id)
        );
        let (method, body) = if add {
            let now = chrono::Utc::now().timestamp_millis();
            (reqwest::Method::PUT, json!({ "emotions": { "key": key, "value": now } }))
        } else {
            (reqwest::Method::DELETE, json!({ "emotions": { "key": key } }))
        };
        let resp = self.req(method, &path).json(&body).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("reaction: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
        Ok(())
    }
}

/// The id of the 1:1 chat between two people: both object ids, in order.
/// The chat service makes it with its first message.
pub fn one_on_one_id(a: &str, b: &str) -> String {
    let (a, b) = (a.rsplit(':').next().unwrap_or(a), b.rsplit(':').next().unwrap_or(b));
    let (x, y) = if a <= b { (a, b) } else { (b, a) };
    format!("19:{x}_{y}@unq.gbl.spaces")
}

/// What a bot answers a card's action.
#[derive(Debug, Clone, PartialEq)]
pub enum CardReply {
    /// the card as it is now for you (a poll's results after voting)
    Card(Value),
    /// a line to show
    Message(String),
    /// taken, nothing to show
    Done,
}

/// The invoke's answer, `{statusCode, type, value}`: a card, a message or
/// an error (`value.message`). Taken with nothing to show only when the
/// body is empty; one that can't be read is an error.
fn card_reply(text: &str) -> Result<CardReply> {
    if text.trim().is_empty() {
        return Ok(CardReply::Done);
    }
    let v: Value = serde_json::from_str(text).map_err(|e| anyhow!("an answer that can't be read ({e}); look in Teams before trying again"))?;
    let code = v["statusCode"].as_u64().unwrap_or(200);
    let value = &v["value"];
    if code >= 400 {
        let why = value["message"].as_str().or(value.as_str()).unwrap_or("").trim();
        bail!("the app refused it ({code}){}", if why.is_empty() { String::new() } else { format!(": {why}") });
    }
    if value["type"].as_str() == Some("AdaptiveCard") {
        return Ok(CardReply::Card(value.clone()));
    }
    Ok(value.as_str().map(str::trim).filter(|s| !s.is_empty()).map_or(CardReply::Done, |s| CardReply::Message(s.to_string())))
}

fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The reminders in a `48:reminders` page: one per message (the stream's
/// newest entry for it), the open ones soonest first, then the done ones.
fn reminders_from(page: &Value) -> Vec<ReminderRef> {
    let mut entries: Vec<(&Value, ReminderRef)> = page["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| Some((m, ReminderRef::record(m)?)))
        .collect();
    let order = |m: &Value| m["version"].as_str().and_then(|v| v.parse::<u64>().ok()).or_else(|| m["id"].as_str()?.parse().ok()).unwrap_or(0);
    entries.sort_by_key(|(m, _)| std::cmp::Reverse(order(m)));
    // the newest record of a message says what it is now: removed, or not
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut out: Vec<ReminderRef> = Vec::new();
    for (m, r) in entries {
        let key = (r.conversation.clone(), r.message_id.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        if !ReminderRef::removed(m) {
            out.push(r);
        }
    }
    out.sort_by_key(|r| if r.is_done() { (1, -r.done_ms) } else { (0, r.due_ms) });
    out
}

fn parse_horizons(v: &Value) -> Vec<(String, u64)> {
    v["consumptionhorizons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| {
            let id = h["id"].as_str()?;
            let read = h["consumptionhorizon"].as_str()?.split(';').next()?.parse().ok()?;
            Some((id.to_string(), read))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_bot_answers_a_card() {
        let reply = |v: Value| card_reply(&v.to_string());
        let card = json!({ "type": "AdaptiveCard", "body": [] });
        assert_eq!(reply(json!({ "statusCode": 200, "type": "application/vnd.microsoft.card.adaptive", "value": card })).unwrap(), CardReply::Card(card));
        assert_eq!(reply(json!({ "statusCode": 200, "type": "application/vnd.microsoft.activity.message", "value": " Obrigado! " })).unwrap(), CardReply::Message("Obrigado!".into()));
        assert_eq!(reply(json!({ "statusCode": 200 })).unwrap(), CardReply::Done);
        // only a body really empty is "taken, nothing to say"
        assert_eq!(card_reply("").unwrap(), CardReply::Done);
        assert_eq!(card_reply(" \n").unwrap(), CardReply::Done);
        assert!(card_reply(r#"{"statusCode": 200, "value": {"type": "Adapt"#).is_err());
        assert!(card_reply("<html>gateway</html>").is_err());
        let e = reply(json!({ "statusCode": 400, "type": "application/vnd.microsoft.error", "value": { "code": "BadRequest", "message": "Poll is closed" } }));
        assert_eq!(e.unwrap_err().to_string(), "the app refused it (400): Poll is closed");
    }

    #[test]
    fn nicknames_over_titles() {
        let conv = |id: &str, topic: &str| -> Conversation {
            serde_json::from_value(json!({ "id": id, "threadProperties": { "topic": topic } })).unwrap()
        };
        let me = "8:orgid:aaa";
        let one = conv("19:aaa_bbb@unq.gbl.spaces", "");
        let group = conv("19:g@thread.v2", "Billing squad");
        let mut names = Names::default();
        names.insert("8:orgid:bbb".into(), "Ana Souza".into());
        names.set_nicks([("8:orgid:bbb".to_string(), "Aninha".to_string()), ("19:g@thread.v2".to_string(), "billing".to_string())].into());
        assert_eq!((one.title(me, &names), one.real_title(me, &names)), ("Aninha".into(), "Ana Souza".into()));
        assert_eq!((group.title(me, &names), group.real_title(me, &names)), ("billing".into(), "Billing squad".into()));
        assert_eq!((names.get("8:orgid:bbb"), names.real("8:orgid:bbb")), (Some("Aninha"), Some("Ana Souza")));
    }

    #[test]
    fn reminders_one_per_message() {
        let item = |version: &str, mid: u64, sub: &str, due: i64, done: i64| json!({
            "id": version, "version": version,
            "properties": {
                "duedate": due, "completeddate": done,
                "activity": { "activityType": "reminder", "activitySubtype": sub, "sourceThreadId": "19:a@thread.v2",
                              "sourceMessageId": mid, "messagePreview": "oi", "sourceUserImDisplayName": "Ana", "sourceThreadTopic": "" }
            }
        });
        let page = json!({ "messages": [
            item("5", 1, "completeReminder", 900, 950),
            item("3", 1, "reminder", 900, 0),
            item("4", 2, "reminder", 2000, 0),
            item("2", 3, "reminder", 1000, 0),
            // an open one taken away: a deleteReminder record over it
            item("8", 5, "reminder", 1200, 0),
            item("9", 5, "deleteReminder", 1200, 0),
            json!({ "id": "7", "version": "7", "properties": { "isReminderDeleted": "true", "duedate": 1, "completeddate": 2,
                "activity": { "activityType": "reminder", "sourceThreadId": "19:a@thread.v2", "sourceMessageId": 4 } } }),
            { "id": "6", "properties": { "activity": { "activityType": "savedMessage" } } },
        ]});
        let r = reminders_from(&page);
        let ids: Vec<&str> = r.iter().map(|r| r.message_id.as_str()).collect();
        assert_eq!(ids, ["3", "2", "1"]);
        assert_eq!(r[2].item_id, "5");
        assert!(r[2].is_done() && !r[0].is_done());
        assert!(r[0].is_overdue(1500) && !r[1].is_overdue(1500) && !r[2].is_overdue(5000));
        assert_eq!((r[0].sender.as_deref(), r[0].preview.as_deref(), r[0].topic.as_deref()), (Some("Ana"), Some("oi"), None));
    }

    #[test]
    fn one_on_one_ids_sort_the_ids() {
        let id = "19:aaa_bbb@unq.gbl.spaces";
        assert_eq!(one_on_one_id("8:orgid:bbb", "8:orgid:aaa"), id);
        assert_eq!(one_on_one_id("8:orgid:aaa", "8:orgid:bbb"), id);
    }

    #[test]
    fn read_horizons_per_member() {
        let v = json!({
            "id": "19:x@thread.v2",
            "version": "1797000000000",
            "consumptionhorizons": [
                { "id": "8:orgid:ana", "consumptionhorizon": "1797000000500;1797000000600;77", "messageVisibilityTime": 1 },
                { "id": "8:orgid:bia", "consumptionhorizon": "0;0;0", "messageVisibilityTime": 1 },
                { "id": "8:orgid:caio" },
            ],
        });
        assert_eq!(parse_horizons(&v), vec![("8:orgid:ana".into(), 1797000000500), ("8:orgid:bia".into(), 0)]);
    }

    #[test]
    fn hidden_until_a_new_message() {
        let conv = |props: serde_json::Value, last: Option<&str>| -> Conversation {
            let last = last.map(|id| json!({ "id": id, "content": "", "messagetype": "Text" }));
            serde_json::from_value(json!({ "id": "19:x@thread.v2", "properties": props, "lastMessage": last })).unwrap()
        };
        assert!(!conv(json!({}), Some("1000")).is_hidden());
        // hidden at 2000, last message at 1000; as a number or a string
        assert!(conv(json!({ "unpinnedTime": 2000 }), Some("1000")).is_hidden());
        assert!(conv(json!({ "unpinnedTime": "2000" }), Some("1000")).is_hidden());
        // a message after it: back in the list; and shown again (0)
        assert!(!conv(json!({ "unpinnedTime": 2000 }), Some("3000")).is_hidden());
        assert!(!conv(json!({ "unpinnedTime": 0 }), None).is_hidden());
        // muted: alerts "false"; "true" (unmuted again) or none is not
        assert!(conv(json!({ "alerts": "false" }), None).is_muted());
        assert!(!conv(json!({ "alerts": "true" }), None).is_muted());
        assert!(!conv(json!({}), None).is_muted());
        assert_eq!(
            conv(json!({}), None).link(),
            "https://teams.microsoft.com/l/chat/19%3Ax%40thread.v2/conversations?context=%7B%22contextType%22%3A%22chat%22%7D"
        );
    }

    #[test]
    fn marked_unread_until_read_again() {
        let conv = |props: serde_json::Value| -> Conversation {
            serde_json::from_value(json!({ "id": "19:x@thread.v2", "properties": props })).unwrap()
        };
        // marked at 2000, last read at 1500: unread, even with no message
        let c = conv(json!({ "consumptionhorizon": "1000;1500;7", "consumptionHorizonBookmark": "999;2000;7" }));
        assert!(c.marked_unread() && c.is_unread("8:orgid:me"));
        // read again at 2500: cleared
        let c = conv(json!({ "consumptionhorizon": "1000;2500;7", "consumptionHorizonBookmark": "999;2000;7" }));
        assert!(!c.marked_unread() && !c.is_unread("8:orgid:me"));
        // cleared by opening it ("0;<at>;0"), the read marker unchanged
        let c = conv(json!({ "consumptionhorizon": "1000;1500;7", "consumptionHorizonBookmark": "0;2600;0" }));
        assert!(!c.marked_unread());
    }
}

