//! ttuyrmsh-mcp: `ttuyrmsh mcp`, an MCP server over stdio (JSON-RPC 2.0, one message a
//! line) for Claude Code and other agents. Chats, messages, search, sending,
//! reactions, attachments and the agenda, with your own login; it shares
//! the disk cache (WAL: many readers) and `session.json` (renewed by one
//! process at a time).

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use ttuyrmsh_core::chatsvc::{new_client_message_id, ChatClient, Conversation, ConversationKind, Message, NOTES_ID};
use ttuyrmsh_core::profiles::Names;
use ttuyrmsh_core::reqwest::Client;
use ttuyrmsh_core::session::Session;
use ttuyrmsh_core::{calendar, html, reactions, search, share};

/// The protocol version answered when the client asks for none we know.
const PROTOCOL: &str = "2025-06-18";

struct Server {
    http: Client,
    session: Session,
    cache: Option<std::sync::Arc<ttuyrmsh_core::cache::Cache>>,
    names: Names,
}

pub async fn run(http: Client) -> Result<()> {
    let mut session = Session::load()?;
    session.ensure_fresh(&http).await?;
    let mut server = Server { http, session, cache: ttuyrmsh_core::cache::open_or_warn(), names: Names::load() };
    // stdin on a thread of its own: its lines come through a channel
    let (tx, mut lines) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    while let Some(line) = lines.recv().await {
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let mut answers = Vec::new();
                for msg in batch {
                    if let Some(a) = server.handle(msg).await {
                        answers.push(a);
                    }
                }
                (!answers.is_empty()).then(|| Value::Array(answers))
            }
            Ok(msg) => server.handle(msg).await,
            Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("parse error: {e}") } })),
        };
        if let Some(a) = answer {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            writeln!(out, "{a}")?;
            out.flush()?;
        }
    }
    Ok(())
}

impl Server {
    /// One request: its answer (notifications get none).
    async fn handle(&mut self, msg: Value) -> Option<Value> {
        let id = msg.get("id").cloned()?;
        let method = msg["method"].as_str().unwrap_or("");
        let params = &msg["params"];
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "ttuyrmsh", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Microsoft Teams through the user's own login. Chats are named by id, by \"me\" (the user's own Notes chat) or by part of their title. Sending, replying and reacting are seen by the people in the chat.",
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools() })),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                // a tool's failure is the tool's answer, not a protocol error
                Ok(match self.call(name, &args).await {
                    Ok(v) => json!({ "content": [{ "type": "text", "text": pretty(&v) }], "structuredContent": wrap(v), "isError": false }),
                    Err(e) => json!({ "content": [{ "type": "text", "text": format!("{e:#}") }], "isError": true }),
                })
            }
            _ => Err((-32601, format!("no method {method}"))),
        };
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
        })
    }

    async fn client(&mut self) -> Result<ChatClient> {
        self.session.ensure_fresh(&self.http).await?;
        let c = ChatClient::new(self.http.clone(), &self.session);
        Ok(match &self.cache {
            Some(cache) => c.with_cache(cache.clone()),
            None => c,
        })
    }

    async fn call(&mut self, name: &str, args: &Value) -> Result<Value> {
        let s = |k: &str| args[k].as_str().map(str::trim).filter(|v| !v.is_empty());
        let n = |k: &str, default: u64, max: u64| args[k].as_u64().unwrap_or(default).clamp(1, max);
        match name {
            "list_chats" => self.list_chats(s("query"), n("limit", 30, 200) as usize).await,
            "read_chat" => {
                let chat = self.resolve(s("chat").ok_or_else(|| anyhow!("chat is required"))?).await?;
                self.read_chat(&chat, n("limit", 30, 200) as u32).await
            }
            "search_messages" => {
                let query = s("query").ok_or_else(|| anyhow!("query is required"))?;
                let chat = match s("chat") {
                    Some(c) => Some(self.resolve(c).await?),
                    None => None,
                };
                self.search(query, chat.as_deref(), n("limit", 20, 100) as u32, args["server"].as_bool().unwrap_or(false)).await
            }
            "send_message" => {
                let chat = self.resolve(s("chat").ok_or_else(|| anyhow!("chat is required"))?).await?;
                let text = s("text").ok_or_else(|| anyhow!("text is required"))?;
                self.send(&chat, text, s("reply_to")).await
            }
            "react" => {
                let chat = self.resolve(s("chat").ok_or_else(|| anyhow!("chat is required"))?).await?;
                let id = s("message_id").ok_or_else(|| anyhow!("message_id is required"))?;
                let reaction = s("reaction").unwrap_or("like");
                // a name such as "eyes" is not a key Teams knows: it would be a reaction nobody sees
                let key = reactions::key_of(reaction).ok_or_else(|| anyhow!("unknown reaction {reaction:?}: give an emoji or a Teams reaction name"))?;
                let remove = args["remove"].as_bool().unwrap_or(false);
                self.client().await?.react(&chat, id, &key, !remove).await?;
                Ok(json!({ "chat": chat, "message_id": id, "reaction": key, "added": !remove }))
            }
            "summarize_chat" => {
                let chat = self.resolve(s("chat").ok_or_else(|| anyhow!("chat is required"))?).await?;
                let span = match (args["hours"].as_u64(), args["messages"].as_u64()) {
                    (Some(h), _) => ttuyrmsh_core::ai::Span::Hours(h.clamp(1, 24 * 90) as u32),
                    (None, Some(n)) => ttuyrmsh_core::ai::Span::Messages((n as usize).clamp(1, ttuyrmsh_core::ai::SUMMARY_MAX)),
                    (None, None) => ttuyrmsh_core::ai::Span::Messages(ttuyrmsh_core::ai::SUMMARY_MESSAGES),
                };
                self.summarize(&chat, span).await
            }
            "save_draft" => {
                let chat = self.resolve(s("chat").ok_or_else(|| anyhow!("chat is required"))?).await?;
                let text = s("text").ok_or_else(|| anyhow!("text is required"))?;
                let cache = self.cache.as_ref().ok_or_else(|| anyhow!("drafts need the cache (~/.local/share/ttuyrmsh)"))?;
                let p = cache.add_private(&chat, "draft", text)?;
                Ok(json!({ "chat": chat, "draft": p.id, "sent": false, "note": "only the user sees it, in ttuyrmsh, and decides whether to send it" }))
            }
            "download_file" => {
                let chat = self.resolve(s("chat").ok_or_else(|| anyhow!("chat is required"))?).await?;
                let id = s("message_id").ok_or_else(|| anyhow!("message_id is required"))?;
                self.download(&chat, id, s("name")).await
            }
            "agenda" => self.agenda(args["days"].as_i64().unwrap_or(1).clamp(1, 31)).await,
            "whoami" => Ok(json!({ "name": self.session.display_name, "mri": self.session.me })),
            _ => bail!("no tool {name}"),
        }
    }

    /// A chat by id, "me" / "notes", or part of its title (one match).
    async fn resolve(&mut self, chat: &str) -> Result<String> {
        if matches!(chat.to_lowercase().as_str(), "me" | "notes") {
            return Ok(NOTES_ID.to_string());
        }
        if chat.contains(':') {
            return Ok(chat.to_string());
        }
        let convs = self.conversations().await?;
        let want = fold(chat);
        let found: Vec<(String, String)> = convs.iter().map(|c| (c.id.clone(), self.title(c))).filter(|(_, t)| fold(t).contains(&want)).collect();
        match found.as_slice() {
            [(id, _)] => Ok(id.clone()),
            [] => bail!("no chat called \"{chat}\" (list_chats shows them)"),
            many => {
                // an exact title wins over partial ones
                if let Some((id, _)) = many.iter().find(|(_, t)| fold(t) == want) {
                    return Ok(id.clone());
                }
                let names: Vec<&str> = many.iter().take(8).map(|(_, t)| t.as_str()).collect();
                bail!("\"{chat}\" matches {} chats: {}; say which (or pass its id)", many.len(), names.join(", "))
            }
        }
    }

    async fn conversations(&mut self) -> Result<Vec<Conversation>> {
        let convs: Vec<Conversation> = self.client().await?.conversations().await?;
        let convs: Vec<Conversation> = convs.into_iter().filter(|c| !matches!(c.kind(), ConversationKind::System | ConversationKind::Channel)).collect();
        let me = self.session.me.clone();
        let wanted: Vec<String> = convs.iter().filter_map(|c| c.other_member(&me)).filter(|m| self.names.get(m).is_none()).collect();
        if !wanted.is_empty() {
            let _ = self.names.resolve(&self.http, &self.session, wanted.into_iter()).await;
        }
        Ok(convs)
    }

    async fn title_of(&mut self, chat: &str) -> Result<String> {
        let convs = self.conversations().await?;
        Ok(convs.iter().find(|c| c.id == chat).map(|c| self.title(c)).unwrap_or_default())
    }

    fn title(&self, c: &Conversation) -> String {
        c.title(&self.session.me, &self.names)
    }

    async fn list_chats(&mut self, query: Option<&str>, limit: usize) -> Result<Value> {
        let convs = self.conversations().await?;
        let want = query.map(fold);
        let me = self.session.me.clone();
        let list: Vec<Value> = convs
            .iter()
            .map(|c| (c, self.title(c)))
            .filter(|(_, t)| want.as_ref().is_none_or(|w| fold(t).contains(w)))
            .take(limit)
            .map(|(c, title)| {
                let last = c.last_message.as_ref().filter(|m| m.is_chat());
                json!({
                    "chat": c.id,
                    "title": title,
                    "kind": format!("{:?}", c.kind()).to_lowercase(),
                    "last_activity": c.last_activity(),
                    "last_message": last.map(|m| json!({
                        "from": if m.sender_mri() == Some(me.as_str()) { "me".to_string() } else { m.imdisplayname.clone().unwrap_or_default() },
                        "text": m.preview(),
                    })),
                })
            })
            .collect();
        Ok(json!(list))
    }

    fn message_json(&self, m: &Message) -> Value {
        let me = self.session.me.as_str();
        let content = m.card_html().or_else(|| m.content.clone()).unwrap_or_default();
        let (reply, body) = match html::split_reply(&content) {
            Some((q, rest)) => {
                // some clients write "Display Name": the person is in the MRI
                let from = match q.author_mri.as_deref() {
                    Some(mri) if html::placeholder_author(&q.author) && mri == me => "me".to_string(),
                    Some(mri) if html::placeholder_author(&q.author) => self.names.get(mri).unwrap_or("someone").to_string(),
                    _ => q.author,
                };
                (Some(json!({ "message_id": q.message_id, "from": from, "text": q.text })), rest)
            }
            None => (None, content),
        };
        json!({
            "id": m.id,
            "time": m.time(),
            "from": if m.sender_mri() == Some(me) { "me".to_string() } else { m.imdisplayname.clone().unwrap_or_default() },
            "from_mri": m.sender_mri(),
            "text": ttuyrmsh_core::tomd::to_markdown(&body).text.trim(),
            "reply_to": reply,
            "files": m.files().iter().map(|f| json!({ "name": f.name })).collect::<Vec<_>>(),
            "edited": m.is_edited(),
        })
    }

    async fn read_chat(&mut self, chat: &str, limit: u32) -> Result<Value> {
        let mut msgs = self.client().await?.messages(chat, limit).await?;
        msgs.retain(|m| m.is_chat());
        msgs.sort_by_key(|m| m.sort_key().0);
        Ok(json!({ "chat": chat, "messages": msgs.iter().map(|m| self.message_json(m)).collect::<Vec<_>>() }))
    }

    /// A chat's messages summarized by Claude Code (`claude -p`).
    async fn summarize(&mut self, chat: &str, span: ttuyrmsh_core::ai::Span) -> Result<Value> {
        // one page: the service gives at most 200
        let mut msgs = self.client().await?.messages(chat, 200).await?;
        msgs.retain(|m| m.is_chat());
        msgs.sort_by_key(|m| m.sort_key().0);
        let msgs = span.pick(&msgs, |m| m.time(), chrono::Utc::now());
        if msgs.is_empty() {
            return Ok(json!({ "chat": chat, "summary": "", "messages": 0 }));
        }
        let lines = msgs.iter().map(|m| {
            let j = self.message_json(m);
            (j["time"].as_str().unwrap_or("").to_string(), j["from"].as_str().unwrap_or("").to_string(), j["text"].as_str().unwrap_or("").to_string())
        });
        let transcript = ttuyrmsh_core::ai::transcript(lines);
        let title = self.title_of(chat).await.unwrap_or_default();
        let answer = ttuyrmsh_core::ai::ask(&ttuyrmsh_core::ai::summary_prompt(&title, &transcript), &ttuyrmsh_core::ai::Ask::default()).await?;
        Ok(json!({ "chat": chat, "summary": answer.text, "messages": msgs.len(), "covers": span.label(msgs.len()) }))
    }

    async fn search(&mut self, query: &str, chat: Option<&str>, limit: u32, server: bool) -> Result<Value> {
        let found: Vec<(String, Message)> = if server {
            self.session.ensure_fresh(&self.http).await?;
            search::messages(&self.http, &mut self.session, query, chat, 0, limit.min(25)).await?.messages
        } else {
            let cache = self.cache.clone().ok_or_else(|| anyhow!("no disk cache: pass server: true"))?;
            cache.search_in(query, chat, limit)?
        };
        Ok(json!(found.iter().map(|(c, m)| json!({ "chat": c, "message": self.message_json(m) })).collect::<Vec<_>>()))
    }

    async fn send(&mut self, chat: &str, text: &str, reply_to: Option<&str>) -> Result<Value> {
        let client = self.client().await?;
        let body = match reply_to {
            Some(id) => {
                let q = client.message(chat, id).await.context("the message to reply to")?;
                let quoted = q.content.clone().unwrap_or_default();
                let quoted = html::split_reply(&quoted).map_or(quoted.clone(), |(_, rest)| rest);
                html::reply_html(id, q.sender_mri().unwrap_or(""), q.imdisplayname.as_deref().unwrap_or(""), &quoted, text)
            }
            None => html::from_markdown(text),
        };
        let sent = client.send_with_properties(chat, &body, &self.session.display_name, &new_client_message_id(), json!({})).await?;
        Ok(json!({ "chat": chat, "message_id": sent }))
    }

    async fn download(&mut self, chat: &str, id: &str, name: Option<&str>) -> Result<Value> {
        let m = self.client().await?.message(chat, id).await?;
        let files = m.files();
        let f = match name {
            Some(n) => files.iter().find(|f| f.name == n),
            None => files.first(),
        }
        .ok_or_else(|| anyhow!("that message has no such file"))?;
        let url = f.url.clone().ok_or_else(|| anyhow!("{} has no address", f.name))?;
        let token = self.session.token_for(&self.http, share::GRAPH_RESOURCE).await?;
        let path = share::download(&self.http, &token, &url, &f.name, &share::downloads_dir()?).await?;
        Ok(json!({ "path": path.display().to_string(), "name": f.name }))
    }

    async fn agenda(&mut self, days: i64) -> Result<Value> {
        self.session.ensure_fresh(&self.http).await?;
        let token = self.session.token_for(&self.http, share::GRAPH_RESOURCE).await?;
        let now = chrono::Utc::now();
        let found = calendar::events(&self.http, &token, now - chrono::Duration::hours(12), now + chrono::Duration::days(days)).await?;
        let list: Vec<Value> = found
            .iter()
            .map(|(e, _)| e)
            .filter(|e| e.end > now && !e.cancelled)
            .map(|e| {
                json!({
                    "subject": e.subject, "start": e.start.to_rfc3339(), "end": e.end.to_rfc3339(), "all_day": e.all_day,
                    "response": e.response.as_str(), "organizer": e.organizer, "location": e.location,
                    "join_url": e.join_url, "chat": e.chat,
                })
            })
            .collect();
        Ok(json!(list))
    }
}

/// Lowercase, accents off: "Reunião" finds "reuniao".
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// Structured content must be an object.
fn wrap(v: Value) -> Value {
    if v.is_object() { v } else { json!({ "result": v }) }
}

fn tools() -> Value {
    let chat = json!({ "type": "string", "description": "a chat id, \"me\" for your own Notes chat, or part of the chat's title" });
    json!([
        { "name": "list_chats", "description": "Your Teams chats, most recent first: id, title, kind and the last message.",
          "inputSchema": { "type": "object", "properties": { "query": { "type": "string", "description": "only chats whose title has this" }, "limit": { "type": "integer", "default": 30 } } } },
        { "name": "read_chat", "description": "The latest messages of a chat, oldest first, as Markdown (with ids, senders, replies and file names).",
          "inputSchema": { "type": "object", "properties": { "chat": chat, "limit": { "type": "integer", "default": 30 } }, "required": ["chat"] } },
        { "name": "search_messages", "description": "Find messages by their words: in the local cache (fast), or with server: true in Teams' own search (also what was never downloaded).",
          "inputSchema": { "type": "object", "properties": { "query": { "type": "string" }, "chat": chat, "limit": { "type": "integer", "default": 20 }, "server": { "type": "boolean", "default": false } }, "required": ["query"] } },
        { "name": "send_message", "description": "Send a message (Markdown) to a chat, optionally as a reply to one of its messages. The people in the chat see it.",
          "inputSchema": { "type": "object", "properties": { "chat": chat, "text": { "type": "string" }, "reply_to": { "type": "string", "description": "the id of the message to reply to" } }, "required": ["chat", "text"] } },
        { "name": "react", "description": "React to a message (like, heart, laugh, surprised, sad, angry, or any emoji); remove: true takes it back.",
          "inputSchema": { "type": "object", "properties": { "chat": chat, "message_id": { "type": "string" }, "reaction": { "type": "string", "default": "like" }, "remove": { "type": "boolean", "default": false } }, "required": ["chat", "message_id"] } },
        { "name": "summarize_chat", "description": "A summary of a chat by Claude: what was discussed and decided, what is open, what was asked of you. The last N messages (default 80) or the last N hours.",
          "inputSchema": { "type": "object", "properties": { "chat": chat, "messages": { "type": "integer" }, "hours": { "type": "integer" } }, "required": ["chat"] } },
        { "name": "save_draft", "description": "Propose a reply (Markdown) in a chat without sending it: the user sees it in ttuyrmsh, only on this computer, and sends it, changes it or drops it.",
          "inputSchema": { "type": "object", "properties": { "chat": chat, "text": { "type": "string" } }, "required": ["chat", "text"] } },
        { "name": "download_file", "description": "Download a file attached to a message into the Downloads folder; answers its path, to read it from disk.",
          "inputSchema": { "type": "object", "properties": { "chat": chat, "message_id": { "type": "string" }, "name": { "type": "string", "description": "which file, when the message has several" } }, "required": ["chat", "message_id"] } },
        { "name": "agenda", "description": "Your calendar from now on: meetings with their join links and chat ids.",
          "inputSchema": { "type": "object", "properties": { "days": { "type": "integer", "default": 1 } } } },
        { "name": "whoami", "description": "Who is logged in.", "inputSchema": { "type": "object", "properties": {} } },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_have_schemas_and_names_fold() {
        let t = tools();
        let names: Vec<&str> = t.as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["list_chats", "read_chat", "search_messages", "send_message", "react", "summarize_chat", "save_draft", "download_file", "agenda", "whoami"]);
        assert!(t.as_array().unwrap().iter().all(|x| x["inputSchema"]["type"] == "object"));
        assert_eq!(fold("Reunião Ação"), "reuniao acao");
        assert_eq!(wrap(json!([1])), json!({ "result": [1] }));
    }
}
