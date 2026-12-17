//! What a message holds besides its HTML text: attached files, bot cards,
//! and the thread and call events the chat service mixes into a
//! conversation (members added, topic changed, call ended…). Shapes come
//! from `ttuyrmsh inventory`.

use base64::Engine;
use serde_json::Value;

use crate::chatsvc::Message;
use crate::html;
use crate::profiles::Names;

/// A file attached to a message (SharePoint / OneDrive).
#[derive(Debug, Clone, PartialEq)]
pub struct FileRef {
    pub name: String,
    /// extension as Teams reports it: "pdf", "xlsx"…
    pub kind: String,
    /// where to open it: the share link, else the file's own URL
    pub url: Option<String>,
    /// an image's reduced copy, on Teams' media service, shown in the
    /// file's place as Teams does
    pub preview: Option<FilePreview>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilePreview {
    pub url: String,
    /// width and height, as Teams gives them
    pub size: Option<(u32, u32)>,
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
    /// The line a chat shows for it ("Ana added Bia"), and a link when
    /// it has one (a recording).
    pub fn describe(&self, me: &str, names: &Names) -> (String, Option<String>) {
        let a = self;
        let name = |mri: &str| -> String {
            if mri == me {
                "you".into()
            } else {
                names.get(mri).unwrap_or("someone").to_string()
            }
        };
        let list = |v: Vec<String>| -> String {
            match v.len() {
                0 => "someone".into(),
                1 => v[0].clone(),
                n => format!("{} and {}", v[..n - 1].join(", "), v[n - 1]),
            }
        };
        let names = |mris: &[String]| list(mris.iter().map(|m| name(m)).collect());
        let guests = |who: &[(String, String)]| {
            list(who.iter().map(|(id, n)| if n.is_empty() { name(id) } else { n.clone() }).collect())
        };
        let text = match a {
            Activity::Added { by, who } => format!("{} added {}", name(by), names(who)),
            Activity::Removed { by, who } if who.len() == 1 && &who[0] == by => format!("{} left", name(by)),
            Activity::Removed { by, who } => format!("{} removed {}", name(by), names(who)),
            Activity::Joined { who } => format!("{} joined", guests(who)),
            Activity::Left { who } => format!("{} left", guests(who)),
            Activity::Topic { by, topic } => format!("{} renamed the chat to “{topic}”", name(by)),
            Activity::Picture { by } => format!("{} changed the picture", name(by)),
            Activity::Pinned { by, pinned } => {
                format!("{} {} a message", name(by), if *pinned { "pinned" } else { "unpinned" })
            }
            Activity::App { by, name: app } => format!("{} added the app {app}", name(by)),
            Activity::MeetingSettings { by } => format!("{} changed the meeting settings", name(by)),
            Activity::CallStarted { by } => format!("📞 {} started a call", name(by)),
            Activity::CallMissed { by } => format!("📞 missed call from {}", name(by)),
            Activity::CallEnded { secs, people } => {
                let mut t = "📞 call ended".to_string();
                if let Some(s) = secs.filter(|s| *s > 0) {
                    t.push_str(&match (s / 3600, s % 3600 / 60, s % 60) {
                        (0, 0, s) => format!(" · {s}s"),
                        (0, m, _) => format!(" · {m} min"),
                        (h, m, _) => format!(" · {h}h {m:02}min"),
                    });
                }
                if let Some(n) = people.filter(|n| *n > 1) {
                    t.push_str(&format!(" · {n} people"));
                }
                t
            }
            Activity::Recording { title, url } => {
                let t = match title {
                    Some(t) => format!("🎥 recording: {t}"),
                    None => "🎥 recording available".into(),
                };
                return (t, url.clone());
            }
            Activity::Transcript => "📝 transcript available".into(),
        };
        (text, None)
    }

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
                // an image sent as a file: Teams keeps a reduced one, which
                // it shows in the file's place
                let p = &f["filePreview"];
                let side = |v: &Value| v.as_u64().or_else(|| v.as_str()?.parse().ok()).filter(|n| (1..=20_000).contains(n)).map(|n| n as u32);
                let preview = s(&p["previewUrl"])
                    .filter(|u| crate::media::is_teams_media(u))
                    .map(|url| FilePreview { url, size: side(&p["previewWidth"]).zip(side(&p["previewHeight"])) });
                Some(FileRef { name, kind: s(&f["fileType"]).unwrap_or_default(), url, preview })
            })
            .collect()
    }

    pub fn is_card(&self) -> bool {
        self.messagetype.as_deref() == Some("RichText/Media_Card")
    }

    /// A card as simple HTML, for the same path as any message body (not
    /// interactive): a bot's card (its title, texts, facts, links), or a
    /// message's text followed by the cards it carries (`properties.cards`:
    /// link previews, apps' cards, voice messages, code snippets, Loop).
    pub fn card_html(&self) -> Option<String> {
        if !self.is_card() {
            let cards = self.attached_cards();
            if cards.is_empty() {
                return None;
            }
            return Some(format!("{}{}", self.content.as_deref().unwrap_or(""), cards.join("")));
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

    /// The cards in `properties.cards`, each as HTML; a link preview the
    /// sender hid is left out.
    fn attached_cards(&self) -> Vec<String> {
        let cards: Vec<Value> = match self.properties.get("cards") {
            Some(Value::String(s)) if s.len() > 2 => serde_json::from_str(s).unwrap_or_default(),
            Some(Value::Array(a)) => a.clone(),
            _ => return Vec::new(),
        };
        cards
            .iter()
            .filter(|c| c["previewHidden"].as_bool() != Some(true))
            .filter_map(|c| {
                let content = &c["content"];
                let ty = c["contentType"].as_str().unwrap_or("");
                let html = match ty.rsplit('.').next().unwrap_or("") {
                    "adaptive" => {
                        let mut parts = Vec::new();
                        card_parts(content, &mut parts);
                        parts.join("")
                    }
                    "audio" => format!("<p>🎤 Voice message{}</p>", content["duration"].as_str().and_then(iso_duration).map(|d| format!(" · {d}")).unwrap_or_default()),
                    "codesnippet" => {
                        let lang = content["language"].as_str().filter(|l| !l.is_empty() && *l != "Text").map(|l| format!(" ({l})")).unwrap_or_default();
                        let lines = content["lines"].as_u64().map(|n| format!(", {n} line{}", if n == 1 { "" } else { "s" })).unwrap_or_default();
                        format!("<p><i>‹/› Code snippet{lang}{lines}: open it in Teams</i></p>")
                    }
                    "fluidEmbedCard" => match content["componentUrl"].as_str().filter(|u| u.starts_with("https://")) {
                        Some(u) => format!("<p><a href=\"{}\">🔁 Loop component</a></p>", html::escape(u)),
                        None => "<p><i>🔁 Loop component</i></p>".into(),
                    },
                    _ => String::new(),
                };
                Some(html).filter(|h| !h.is_empty())
            })
            .collect()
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

/// "PT1M5S" as "1:05".
fn iso_duration(d: &str) -> Option<String> {
    let d = d.strip_prefix("PT")?;
    let (mut secs, mut num) = (0f64, String::new());
    for c in d.chars() {
        match c {
            'H' | 'M' | 'S' => {
                let n: f64 = num.parse().ok()?;
                secs += n * match c { 'H' => 3600.0, 'M' => 60.0, _ => 1.0 };
                num.clear();
            }
            _ => num.push(c),
        }
    }
    let s = secs.round() as u64;
    Some(if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) })
}

/// Texts, facts, images and links of an Adaptive Card, in order: what
/// stands out in bold, each row of columns on one line, buttons that only
/// work in Teams named on one line.
fn card_parts(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| card_parts(x, out)),
        Value::Object(o) => {
            // hidden until a button shows it
            if o.get("isVisible").and_then(Value::as_bool) == Some(false) {
                return;
            }
            match o.get("type").and_then(Value::as_str) {
                Some("TextBlock") => {
                    if let Some(t) = o.get("text").and_then(Value::as_str).filter(|t| !t.trim().is_empty()) {
                        let low = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_lowercase);
                        let strong = low("weight").as_deref() == Some("bolder") || matches!(low("size").as_deref(), Some("medium" | "large" | "extralarge"));
                        // a TextBlock's text is Markdown
                        let body = html::from_markdown(t);
                        let body = body.strip_prefix("<p>").and_then(|b| b.strip_suffix("</p>")).filter(|b| !b.contains("<p>")).map(str::to_string);
                        out.push(match (body, strong) {
                            (Some(b), true) => format!("<p><b>{b}</b></p>"),
                            (Some(b), false) => format!("<p>{b}</p>"),
                            (None, _) => html::from_markdown(t),
                        });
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
                Some("Image") => {
                    let alt = o.get("altText").and_then(Value::as_str).map(str::trim).filter(|a| !a.is_empty());
                    if let (Some(alt), Some(url)) = (alt, o.get("url").and_then(Value::as_str).filter(|u| u.starts_with("https://"))) {
                        out.push(format!("<p><a href=\"{}\">🖼 {}</a></p>", html::escape(url), html::escape(alt)));
                    }
                    return;
                }
                Some("Media") => {
                    let url = o.get("sources").and_then(Value::as_array).and_then(|s| s.first()).and_then(|s| s["url"].as_str()).filter(|u| u.starts_with("https://"));
                    if let Some(url) = url {
                        out.push(format!("<p><a href=\"{}\">▶ media</a></p>", html::escape(url)));
                    }
                    return;
                }
                Some("ColumnSet") => {
                    // a row: its columns side by side, when each is a line
                    let mut cols = Vec::new();
                    for c in o.get("columns").and_then(Value::as_array).into_iter().flatten() {
                        let mut parts = Vec::new();
                        card_parts(c, &mut parts);
                        cols.push(parts);
                    }
                    let cols: Vec<Vec<String>> = cols.into_iter().filter(|c| !c.is_empty()).collect();
                    if cols.len() > 1 && cols.iter().all(|c| c.len() == 1 && c[0].starts_with("<p>") && c[0].matches("<p>").count() == 1) {
                        let inner: Vec<&str> = cols.iter().map(|c| c[0].trim_start_matches("<p>").trim_end_matches("</p>")).collect();
                        out.push(format!("<p>{}</p>", inner.join(" · ")));
                    } else {
                        out.extend(cols.into_iter().flatten());
                    }
                    return;
                }
                Some("ActionSet") | None if o.contains_key("actions") && !o.contains_key("body") => {
                    actions(o.get("actions"), out);
                    return;
                }
                Some("Action.OpenUrl") => {
                    actions(Some(v), out);
                    return;
                }
                _ => {}
            }
            // containers, in reading order (the JSON map is sorted by key)
            for k in ["card", "body", "columns", "items"] {
                if let Some(x) = o.get(k) {
                    card_parts(x, out);
                }
            }
            if o.get("type").and_then(Value::as_str) == Some("AdaptiveCard") {
                actions(o.get("actions"), out);
            }
        }
        _ => {}
    }
}

/// A card's buttons: links as links; the rest (approve, submit…) only work
/// in Teams, named on one line.
fn actions(v: Option<&Value>, out: &mut Vec<String>) {
    let list: Vec<&Value> = match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(x @ Value::Object(_)) => vec![x],
        _ => return,
    };
    let mut in_teams = Vec::new();
    for a in list {
        let title = a["title"].as_str().map(str::trim).filter(|t| !t.is_empty());
        match (a["type"].as_str(), title) {
            (Some("Action.OpenUrl"), Some(t)) => {
                if let Some(url) = a["url"].as_str().filter(|u| u.starts_with("https://")) {
                    out.push(format!("<p><a href=\"{}\">{}</a></p>", html::escape(url), html::escape(t)));
                }
            }
            (Some("Action.Submit" | "Action.Execute" | "Action.ShowCard"), Some(t)) => in_teams.push(html::escape(t)),
            _ => {}
        }
    }
    if !in_teams.is_empty() {
        out.push(format!("<p><i>[{}] in Teams</i></p>", in_teams.join("] ["))); 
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
            [FileRef { name: "report.xlsx".into(), kind: "xlsx".into(), url: Some("https://contoso.sharepoint.com/s/x".into()), preview: None }]
        );
        // an image sent as a file: its reduced copy, only from Teams' media service
        let files = json!([
            { "fileName": "photo.jpeg", "fileType": "jpeg", "objectUrl": "https://contoso.sharepoint.com/p.jpeg",
              "filePreview": { "previewUrl": "https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/imgo", "previewWidth": 387, "previewHeight": "516" } },
            { "fileName": "odd.png", "fileType": "png", "filePreview": { "previewUrl": "https://example.com/p.png", "previewWidth": 9, "previewHeight": 9 } },
        ])
        .to_string();
        let got = msg("RichText/Html", "", json!({ "files": files })).files();
        assert_eq!(
            got[0].preview,
            Some(FilePreview { url: "https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/imgo".into(), size: Some((387, 516)) })
        );
        assert_eq!(got[1].preview, None);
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
    fn cards_a_message_carries() {
        let cards = json!([
            { "contentType": "application/vnd.microsoft.card.adaptive", "content": { "type": "AdaptiveCard", "body": [
                { "type": "TextBlock", "text": "Pedido **42**", "weight": "Bolder" },
                { "type": "ColumnSet", "columns": [
                    { "type": "Column", "items": [{ "type": "TextBlock", "text": "Status" }] },
                    { "type": "Column", "items": [{ "type": "TextBlock", "text": "aberto" }] },
                ] },
                { "type": "Image", "url": "https://img.example/a.png", "altText": "gráfico" },
                { "type": "Image", "url": "https://img.example/icon.png" },
                { "type": "TextBlock", "text": "detalhes", "isVisible": false },
                { "type": "ActionSet", "actions": [
                    { "type": "Action.Submit", "title": "Aprovar" }, { "type": "Action.Execute", "title": "Recusar" },
                    { "type": "Action.OpenUrl", "title": "Abrir", "url": "https://app.example/42" },
                ] },
            ] } },
            { "contentType": "application/vnd.microsoft.card.adaptive", "previewHidden": true, "content": { "type": "AdaptiveCard", "body": [{ "type": "TextBlock", "text": "hidden preview" }] } },
            { "contentType": "application/vnd.microsoft.card.audio", "content": { "duration": "PT1M5S", "media": [{ "url": "https://ams.example/v" }] } },
            { "contentType": "application/vnd.microsoft.card.codesnippet", "content": { "language": "Rust", "lines": 6 } },
            { "contentType": "application/vnd.microsoft.card.fluidEmbedCard", "content": { "componentUrl": "https://loop.example/c" } },
        ]);
        let m = msg("RichText/Html", "<p>veja</p>", json!({ "cards": cards.to_string() }));
        assert_eq!(
            m.card_html().unwrap(),
            concat!(
                "<p>veja</p>",
                "<p><b>Pedido <strong>42</strong></b></p><p>Status · aberto</p><p><a href=\"https://img.example/a.png\">🖼 gráfico</a></p>",
                "<p><a href=\"https://app.example/42\">Abrir</a></p><p><i>[Aprovar] [Recusar] in Teams</i></p>",
                "<p>🎤 Voice message · 1:05</p>",
                "<p><i>‹/› Code snippet (Rust), 6 lines: open it in Teams</i></p>",
                "<p><a href=\"https://loop.example/c\">🔁 Loop component</a></p>",
            )
        );
        // no cards: the message as it is
        assert_eq!(msg("RichText/Html", "<p>oi</p>", json!({ "cards": "[]" })).card_html(), None);
        assert_eq!(m.preview(), "veja Pedido 42 Status · aberto 🖼 gráfico Abrir [Aprovar] [Recusar] in Teams 🎤 Voice message · 1:05 ‹/› Code snippet (Rust), 6 lines: open it in Teams 🔁 Loop component");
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
