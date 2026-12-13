//! What a message holds besides its HTML text: attached files, bot cards,
//! and the thread and call events the chat service mixes into a
//! conversation (members added, topic changed, call ended…). Shapes come
//! from `ttuyrmsh inventory`.

use base64::Engine;
use serde_json::Value;

use crate::chatsvc::Message;
use crate::html;

/// A file attached to a message (SharePoint / OneDrive).
#[derive(Debug, Clone, PartialEq)]
pub struct FileRef {
    pub name: String,
    /// extension as Teams reports it: "pdf", "xlsx"…
    pub kind: String,
    /// where to open it: the share link, else the file's own URL
    pub url: Option<String>,
}

/// A thread or call event, to show as a quiet line between bubbles.
/// People are MRIs, except where the event itself carries a name.
#[derive(Debug, Clone, PartialEq)]
pub enum Activity {
    Added { by: String, who: Vec<String> },
    /// `who` removed by `by`; someone removing themselves left
    Removed { by: String, who: Vec<String> },
    /// meeting guests joining / leaving: (MRI, name the event gives)
    Joined { who: Vec<(String, String)> },
    Left { who: Vec<(String, String)> },
    Topic { by: String, topic: String },
    Picture { by: String },
    Pinned { by: String, pinned: bool },
    App { by: String, name: String },
    MeetingSettings { by: String },
    CallStarted { by: String },
    /// longest time anyone was in the call, and how many took part
    CallEnded { secs: Option<u64>, people: Option<u32> },
    CallMissed { by: String },
    Recording { title: Option<String>, url: Option<String> },
    Transcript,
}

impl Activity {
    /// MRIs whose names the line needs.
    pub fn people(&self) -> Vec<String> {
        match self {
            Activity::Added { by, who } | Activity::Removed { by, who } => {
                std::iter::once(by).chain(who).cloned().collect()
            }
            Activity::Topic { by, .. }
            | Activity::Picture { by }
            | Activity::Pinned { by, .. }
            | Activity::App { by, .. }
            | Activity::MeetingSettings { by }
            | Activity::CallStarted { by }
            | Activity::CallMissed { by } => vec![by.clone()],
            _ => Vec::new(),
        }
    }
}

/// A message marked important or urgent by its sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Importance {
    High,
    Urgent,
}

impl Message {
    pub fn importance(&self) -> Option<Importance> {
        match self.properties.get("importance")?.as_str()?.to_ascii_lowercase().as_str() {
            "high" | "important" => Some(Importance::High),
            "urgent" => Some(Importance::Urgent),
            _ => None,
        }
    }

    /// Whether `me` is mentioned, by name or through @everyone.
    pub fn mentions(&self, me: &str) -> bool {
        let Some(Value::Array(list)) = self.prop_json("mentions") else { return false };
        list.iter().any(|m| m["mri"].as_str() == Some(me) || m["mentionType"].as_str() == Some("everyone"))
    }

    /// One line for chat lists and notifications: the text, else the
    /// card's title, else the files.
    pub fn preview(&self) -> String {
        let text = match self.card_html() {
            Some(card) => html::preview(&card),
            None => html::preview(self.content.as_deref().unwrap_or("")),
        };
        if !text.trim().is_empty() {
            return text;
        }
        let names: Vec<String> = self.files().into_iter().map(|f| f.name).collect();
        if names.is_empty() {
            text
        } else {
            format!("📎 {}", names.join(", "))
        }
    }

    fn prop_json(&self, key: &str) -> Option<Value> {
        match self.properties.get(key)? {
            Value::String(s) => serde_json::from_str(s).ok(),
            v => Some(v.clone()),
        }
    }

    /// Files attached to the message.
    pub fn files(&self) -> Vec<FileRef> {
        let Some(Value::Array(list)) = self.prop_json("files") else { return Vec::new() };
        list.iter()
            .filter_map(|f| {
                let s = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
                let name = s(&f["fileName"]).or_else(|| s(&f["title"]))?;
                let url = s(&f["fileInfo"]["shareUrl"])
                    .or_else(|| s(&f["objectUrl"]))
                    .or_else(|| s(&f["fileInfo"]["fileUrl"]));
                Some(FileRef { name, kind: s(&f["fileType"]).unwrap_or_default(), url })
            })
            .collect()
    }

    pub fn is_card(&self) -> bool {
        self.messagetype.as_deref() == Some("RichText/Media_Card")
    }

    /// A bot card as simple HTML (title, texts, facts, link buttons), for
    /// the same path as any message body. Not interactive.
    pub fn card_html(&self) -> Option<String> {
        if !self.is_card() {
            return None;
        }
        let content = self.content.as_deref().unwrap_or("");
        let mut parts: Vec<String> = Vec::new();
        if let Some(t) = xml_text(content, "Title").filter(|t| !t.is_empty()) {
            parts.push(format!("<p><b>{}</b></p>", html::escape(&t)));
        }
        let swift = attr(content, "Swift", "b64")
            .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if let Some(swift) = swift {
            for a in swift["attachments"].as_array().into_iter().flatten() {
                card_parts(&a["content"], &mut parts);
            }
        }
        if parts.is_empty() {
            parts.push("<p><i>(card)</i></p>".into());
        }
        Some(parts.join(""))
    }

    /// The event this message stands for, if it is one we know.
    pub fn activity(&self) -> Option<Activity> {
        let ty = self.messagetype.as_deref()?;
        let c = self.content.as_deref().unwrap_or("");
        let by = || xml_text(c, "initiator").unwrap_or_default();
        Some(match ty {
            "ThreadActivity/AddMember" => Activity::Added { by: by(), who: xml_texts(c, "target") },
            "ThreadActivity/DeleteMember" => Activity::Removed { by: by(), who: xml_texts(c, "target") },
            "ThreadActivity/MemberJoined" | "ThreadActivity/MemberLeft" => {
                let v: Value = serde_json::from_str(c).ok()?;
                let who = v["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| {
                        let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
                        (s("id"), s("friendlyname"))
                    })
                    .collect();
                if ty.ends_with("Joined") {
                    Activity::Joined { who }
                } else {
                    Activity::Left { who }
                }
            }
            "ThreadActivity/TopicUpdate" => Activity::Topic { by: by(), topic: xml_text(c, "value").unwrap_or_default() },
            "ThreadActivity/PictureUpdate" => Activity::Picture { by: by() },
            "ThreadActivity/PinnedItemsUpdate" => {
                let v: Value = serde_json::from_str(c).ok()?;
                Activity::Pinned {
                    by: v["userId"].as_str().unwrap_or("").to_string(),
                    pinned: v["operation"].as_str() != Some("unpinned"),
                }
            }
            "ThreadActivity/AddCustomApp" => Activity::App { by: by(), name: xml_text(c, "targetName").unwrap_or_default() },
            "ThreadActivity/MeetingPolicyUpdated" => Activity::MeetingSettings { by: by() },
            "Event/Call" => {
                let from = self.sender_mri().unwrap_or("").to_string();
                match attr(c, "partlist", "type").as_deref() {
                    _ if c.contains("<ended") => Activity::CallEnded {
                        secs: xml_texts(c, "duration")
                            .iter()
                            .filter_map(|d| d.parse::<f64>().ok())
                            .fold(None, |m: Option<f64>, d| Some(m.map_or(d, |m| m.max(d))))
                            .map(|d| d.round() as u64),
                        people: attr(c, "partlist", "count").and_then(|n| n.parse().ok()),
                    },
                    Some("missed") => Activity::CallMissed { by: from },
                    _ => Activity::CallStarted { by: from },
                }
            }
            "RichText/Media_CallRecording" => Activity::Recording {
                title: xml_text(c, "Title").filter(|t| !t.is_empty()),
                url: attr(c, "a", "href").filter(|u| u.starts_with("https://")),
            },
            "RichText/Media_CallTranscript" => Activity::Transcript,
            _ => return None,
        })
    }
}

/// Texts, facts and link buttons of an Adaptive Card, in order.
fn card_parts(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| card_parts(x, out)),
        Value::Object(o) => {
            match o.get("type").and_then(Value::as_str) {
                Some("TextBlock") => {
                    if let Some(t) = o.get("text").and_then(Value::as_str).filter(|t| !t.trim().is_empty()) {
                        out.push(format!("<p>{}</p>", html::escape(t)));
                    }
                    return;
                }
                Some("RichTextBlock") => {
                    let t: String = o
                        .get("inlines")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|i| i.as_str().or_else(|| i["text"].as_str()))
                        .collect();
                    if !t.trim().is_empty() {
                        out.push(format!("<p>{}</p>", html::escape(&t)));
                    }
                    return;
                }
                Some("FactSet") => {
                    for f in o.get("facts").and_then(Value::as_array).into_iter().flatten() {
                        let s = |k: &str| html::escape(f[k].as_str().unwrap_or(""));
                        out.push(format!("<p><b>{}</b> {}</p>", s("title"), s("value")));
                    }
                    return;
                }
                Some("Action.OpenUrl") => {
                    if let (Some(title), Some(url)) = (
                        o.get("title").and_then(Value::as_str),
                        o.get("url").and_then(Value::as_str).filter(|u| u.starts_with("https://")),
                    ) {
                        out.push(format!("<p><a href=\"{}\">{}</a></p>", html::escape(url), html::escape(title)));
                    }
                    return;
                }
                _ => {}
            }
            // containers, in reading order (the JSON map is sorted by key)
            for k in ["card", "body", "columns", "items", "actions"] {
                if let Some(x) = o.get(k) {
                    card_parts(x, out);
                }
            }
        }
        _ => {}
    }
}

/// Text of the first `<tag>…</tag>`, entities decoded.
fn xml_text(xml: &str, tag: &str) -> Option<String> {
    xml_texts(xml, tag).into_iter().next()
}

/// Texts of every `<tag>…</tag>` (not `<tagSomething>`), entities decoded.
fn xml_texts(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        // the tag name must end here: `<target>` is not `<targetName>`
        if !after.starts_with(['>', ' ', '/']) {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        if after[..gt].ends_with('/') {
            out.push(String::new());
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find(&close) else { break };
        out.push(html::decode_entities(&body[..end]).trim().to_string());
        rest = &body[end + close.len()..];
    }
    out
}

/// Attribute `name` of the first `<tag …>`.
fn attr(xml: &str, tag: &str, name: &str) -> Option<String> {
    let open = format!("<{tag} ");
    let start = xml.find(&open)? + open.len();
    let head = &xml[start..start + xml[start..].find('>')?];
    let key = format!("{name}=\"");
    let mut search = head;
    loop {
        let i = search.find(&key)?;
        // a whole attribute name, not the end of a longer one
        if i == 0 || search.as_bytes()[i - 1] == b' ' {
            let v = &search[i + key.len()..];
            return Some(html::decode_entities(&v[..v.find('"')?]));
        }
        search = &search[i + key.len()..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(ty: &str, content: &str, properties: Value) -> Message {
        serde_json::from_value(json!({
            "id": "1", "messagetype": ty, "content": content, "properties": properties,
            "from": "https://x/v1/users/ME/contacts/8:orgid:a",
            "originalarrivaltime": "2026-12-13T10:00:00.000Z",
        }))
        .unwrap()
    }

    #[test]
    fn file_only_messages_are_chat() {
        let files = json!([{ "fileName": "report.xlsx", "fileType": "xlsx",
            "fileInfo": { "shareUrl": "https://contoso.sharepoint.com/s/x" } }]).to_string();
        let m = msg("RichText/Html", "", json!({ "files": files }));
        assert!(!m.is_deleted() && m.is_chat());
        assert_eq!(
            m.files(),
            [FileRef { name: "report.xlsx".into(), kind: "xlsx".into(), url: Some("https://contoso.sharepoint.com/s/x".into()) }]
        );
        // empty content and no files: still deleted
        assert!(msg("RichText/Html", "", json!({ "files": "[]" })).is_deleted());
    }

    #[test]
    fn thread_events() {
        let m = msg(
            "ThreadActivity/AddMember",
            "<addmember><eventtime>1</eventtime><initiator>8:orgid:a</initiator><target>8:orgid:b</target><target>8:orgid:c</target></addmember>",
            json!({}),
        );
        assert_eq!(m.activity(), Some(Activity::Added { by: "8:orgid:a".into(), who: vec!["8:orgid:b".into(), "8:orgid:c".into()] }));
        let m = msg("ThreadActivity/AddCustomApp", "<AddCustomApp><initiator>8:orgid:a</initiator><target>x</target><targetName>Polls &amp; more</targetName></AddCustomApp>", json!({}));
        assert_eq!(m.activity(), Some(Activity::App { by: "8:orgid:a".into(), name: "Polls & more".into() }));
        let m = msg("ThreadActivity/MemberJoined", r#"{"eventtime":1,"initiator":"8:orgid:a","members":[{"id":"8:teamsvisitor:x","friendlyname":"Guest"}]}"#, json!({}));
        assert_eq!(m.activity(), Some(Activity::Joined { who: vec![("8:teamsvisitor:x".into(), "Guest".into())] }));
        assert!(!m.is_chat());
    }

    #[test]
    fn importance_and_mentions() {
        let m = msg("RichText/Html", "<p>x</p>", json!({ "importance": "urgent",
            "mentions": r#"[{"mri":"8:orgid:me","mentionType":"person"}]"# }));
        assert_eq!(m.importance(), Some(Importance::Urgent));
        assert!(m.mentions("8:orgid:me") && !m.mentions("8:orgid:other"));
        let all = msg("RichText/Html", "<p>x</p>", json!({ "mentions": r#"[{"mri":"x","mentionType":"everyone"}]"# }));
        assert!(all.mentions("8:orgid:other"));
        assert_eq!(all.importance(), None);
    }

    #[test]
    fn calls() {
        let ended = msg(
            "Event/Call",
            r#"<ended/><partlist alt="" count="2"><part identity="a"><duration>61.4</duration></part><part identity="b"><duration>3599.6</duration></part></partlist>"#,
            json!({}),
        );
        assert_eq!(ended.activity(), Some(Activity::CallEnded { secs: Some(3600), people: Some(2) }));
        let started = msg("Event/Call", r#"<partlist type="started" alt=""><part identity="a"></part></partlist>"#, json!({}));
        assert_eq!(started.activity(), Some(Activity::CallStarted { by: "8:orgid:a".into() }));
    }

    #[test]
    fn cards_become_html() {
        let card = json!({ "attachments": [{ "content": { "type": "AdaptiveCard", "body": [
            { "type": "TextBlock", "text": "Build <failed>" },
            { "type": "ColumnSet", "columns": [{ "items": [{ "type": "FactSet", "facts": [{ "title": "Branch", "value": "main" }] }] }] }
        ], "actions": [{ "type": "Action.OpenUrl", "title": "Open", "url": "https://ci.example/1" }] } }] });
        let b64 = base64::engine::general_purpose::STANDARD.encode(card.to_string());
        let m = msg("RichText/Media_Card", &format!(r#"<URIObject type="x"><Title>CI</Title><Swift b64="{b64}" /></URIObject>"#), json!({}));
        assert!(m.is_chat());
        assert_eq!(
            m.card_html().unwrap(),
            "<p><b>CI</b></p><p>Build &lt;failed&gt;</p><p><b>Branch</b> main</p><p><a href=\"https://ci.example/1\">Open</a></p>"
        );
    }
}
