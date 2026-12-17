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
                Some(FileRef { name, kind: s(&f["fileType"]).unwrap_or_default(), url })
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
        // "Card" is Teams' placeholder for a card without a title of its own
        if let Some(t) = xml_text(content, "Title").filter(|t| !t.is_empty() && t != "Card") {
            parts.push(format!("<p><b>{}</b></p>", html::escape(&t)));
        }
        if let Some(swift) = self.swift() {
            for a in swift["attachments"].as_array().into_iter().flatten() {
                parts.push(parts_html(&card_view(&a["content"])));
            }
        }
        parts.retain(|p| !p.is_empty());
        if parts.is_empty() {
            parts.push("<p><i>(card)</i></p>".into());
        }
        Some(parts.join(""))
    }

    /// What a bot's card message carries (`<Swift b64="…">`): the activity,
    /// its cards in `attachments`.
    fn swift(&self) -> Option<Value> {
        let b = attr(self.content.as_deref()?, "Swift", "b64")?;
        serde_json::from_slice(&base64::engine::general_purpose::STANDARD.decode(b).ok()?).ok()
    }

    /// The Adaptive Card a bot sent, when the message is one.
    pub fn adaptive_card(&self) -> Option<Value> {
        if !self.is_card() {
            return None;
        }
        let swift = self.swift()?;
        swift["attachments"].as_array()?.iter().map(|a| &a["content"]).find(|c| c["type"].as_str() == Some("AdaptiveCard")).cloned()
    }

    /// A bot's card with something to answer here: an `Action.Execute`
    /// (a poll's vote, its refresh…).
    pub fn has_card_actions(&self) -> bool {
        self.adaptive_card().is_some_and(|c| has_execute(&c))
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
                    "adaptive" => parts_html(&card_view(content)),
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

/// A piece of an Adaptive Card, in reading order: what it says (HTML),
/// what it asks (a choice, a field) and its buttons. The text clients get
/// it all as HTML (`parts_html`); the GUI draws the inputs and buttons.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CardPart {
    /// texts, facts, images, links
    Html { html: String },
    /// `Input.ChoiceSet`: one of the choices, or several when `multi`
    Choice { id: String, multi: bool, choices: Vec<CardChoice>, value: String },
    /// `Input.Text`
    Text { id: String, placeholder: String, multiline: bool, value: String },
    Buttons { buttons: Vec<CardButton> },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CardChoice {
    pub title: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CardButton {
    pub title: String,
    /// `Action.OpenUrl`: the link
    pub url: Option<String>,
    /// `Action.Execute`: its key for `find_execute`, answered here; with
    /// neither, it only works in Teams (submit, dialogs, sub-cards)
    pub execute: Option<String>,
    pub enabled: bool,
    /// the card's main action (Teams' "positive" style)
    pub positive: bool,
}

/// The parts of an Adaptive Card.
pub fn card_view(card: &Value) -> Vec<CardPart> {
    let mut out = Vec::new();
    card_parts(card, &mut out);
    out
}

/// Parts as HTML, for the text clients: the choices one per line, the
/// buttons that only work in Teams named on one line.
pub fn parts_html(parts: &[CardPart]) -> String {
    let mut out = String::new();
    for p in parts {
        match p {
            CardPart::Html { html } => out.push_str(html),
            CardPart::Choice { multi, choices, .. } => {
                let mark = if *multi { "☐" } else { "○" };
                for c in choices {
                    out.push_str(&format!("<p>{mark} {}</p>", html::escape(&c.title)));
                }
            }
            CardPart::Text { .. } => {}
            CardPart::Buttons { buttons } => {
                let mut in_teams = Vec::new();
                for b in buttons {
                    match &b.url {
                        Some(u) => out.push_str(&format!("<p><a href=\"{}\">{}</a></p>", html::escape(u), html::escape(&b.title))),
                        None => in_teams.push(html::escape(&b.title)),
                    }
                }
                if !in_teams.is_empty() {
                    out.push_str(&format!("<p><i>[{}] in Teams</i></p>", in_teams.join("] [")));
                }
            }
        }
    }
    out
}

/// Texts, facts, images, links, inputs and buttons of an Adaptive Card, in
/// order: what stands out in bold, each row of columns on one line.
fn card_parts(v: &Value, out: &mut Vec<CardPart>) {
    let html = |out: &mut Vec<CardPart>, html: String| out.push(CardPart::Html { html });
    match v {
        Value::Array(a) => a.iter().for_each(|x| card_parts(x, out)),
        Value::Object(o) => {
            // hidden until a button shows it
            if o.get("isVisible").and_then(Value::as_bool) == Some(false) {
                return;
            }
            let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            match o.get("type").and_then(Value::as_str) {
                Some("TextBlock") => {
                    if let Some(t) = o.get("text").and_then(Value::as_str).filter(|t| !t.trim().is_empty()) {
                        let low = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_lowercase);
                        let strong = low("weight").as_deref() == Some("bolder") || matches!(low("size").as_deref(), Some("medium" | "large" | "extralarge"));
                        // a TextBlock's text is Markdown
                        let body = html::from_markdown(t);
                        let body = body.strip_prefix("<p>").and_then(|b| b.strip_suffix("</p>")).filter(|b| !b.contains("<p>")).map(str::to_string);
                        html(out, match (body, strong) {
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
                        html(out, format!("<p>{}</p>", html::escape(&t)));
                    }
                    return;
                }
                Some("FactSet") => {
                    for f in o.get("facts").and_then(Value::as_array).into_iter().flatten() {
                        let s = |k: &str| html::escape(f[k].as_str().unwrap_or(""));
                        html(out, format!("<p><b>{}</b> {}</p>", s("title"), s("value")));
                    }
                    return;
                }
                Some("Image") => {
                    let alt = o.get("altText").and_then(Value::as_str).map(str::trim).filter(|a| !a.is_empty());
                    if let (Some(alt), Some(url)) = (alt, o.get("url").and_then(Value::as_str).filter(|u| u.starts_with("https://"))) {
                        html(out, format!("<p><a href=\"{}\">🖼 {}</a></p>", html::escape(url), html::escape(alt)));
                    }
                    return;
                }
                Some("Input.ChoiceSet") => {
                    // a poll's or a form's options
                    let choices: Vec<CardChoice> = o
                        .get("choices")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|c| {
                            let title = c["title"].as_str().map(str::trim).filter(|t| !t.is_empty())?;
                            Some(CardChoice { title: title.to_string(), value: c["value"].as_str().unwrap_or(title).to_string() })
                        })
                        .collect();
                    if !choices.is_empty() {
                        let multi = o.get("isMultiSelect").and_then(Value::as_bool) == Some(true);
                        out.push(CardPart::Choice { id: s("id"), multi, choices, value: s("value") });
                    }
                    return;
                }
                Some("Input.Text") => {
                    let multiline = o.get("isMultiline").and_then(Value::as_bool) == Some(true);
                    out.push(CardPart::Text { id: s("id"), placeholder: s("placeholder"), multiline, value: s("value") });
                    return;
                }
                Some("Media") => {
                    let url = o.get("sources").and_then(Value::as_array).and_then(|s| s.first()).and_then(|s| s["url"].as_str()).filter(|u| u.starts_with("https://"));
                    if let Some(url) = url {
                        html(out, format!("<p><a href=\"{}\">▶ media</a></p>", html::escape(url)));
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
                    let cols: Vec<Vec<CardPart>> = cols.into_iter().filter(|c| !c.is_empty()).collect();
                    let line = |c: &Vec<CardPart>| match c.as_slice() {
                        [CardPart::Html { html }] if html.starts_with("<p>") && html.matches("<p>").count() == 1 => {
                            Some(html.trim_start_matches("<p>").trim_end_matches("</p>").to_string())
                        }
                        _ => None,
                    };
                    let lines: Vec<String> = cols.iter().filter_map(line).collect();
                    if cols.len() > 1 && lines.len() == cols.len() {
                        html(out, format!("<p>{}</p>", lines.join(" · ")));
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

/// A card's buttons: links, actions answered here (`Action.Execute`), and
/// those that only work in Teams (submit, dialogs, sub-cards).
fn actions(v: Option<&Value>, out: &mut Vec<CardPart>) {
    let list: Vec<&Value> = match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(x @ Value::Object(_)) => vec![x],
        _ => return,
    };
    let buttons: Vec<CardButton> = list
        .into_iter()
        .filter_map(|a| {
            let title = a["title"].as_str().map(str::trim).filter(|t| !t.is_empty())?.to_string();
            let enabled = a["isEnabled"].as_bool() != Some(false);
            let positive = a["style"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("positive"));
            let button = |url: Option<String>, execute: Option<String>| CardButton { title: title.clone(), url, execute, enabled, positive };
            match a["type"].as_str() {
                Some("Action.OpenUrl") => a["url"].as_str().filter(|u| u.starts_with("https://")).map(|u| button(Some(u.to_string()), None)),
                Some("Action.Execute") => Some(button(None, action_key(a))),
                Some("Action.Submit" | "Action.ShowCard") => Some(button(None, None)),
                _ => None,
            }
        })
        .collect();
    if !buttons.is_empty() {
        out.push(CardPart::Buttons { buttons });
    }
}

/// How a card's action is found again: its id, else its verb, else its title.
fn action_key(a: &Value) -> Option<String> {
    ["id", "verb", "title"].iter().find_map(|k| a[*k].as_str().filter(|s| !s.is_empty()).map(str::to_string))
}

fn has_execute(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.get("type").and_then(Value::as_str) == Some("Action.Execute") || o.values().any(has_execute),
        Value::Array(a) => a.iter().any(has_execute),
        _ => false,
    }
}

/// The card's `Action.Execute` whose key is `key` (`CardButton::execute`).
pub fn find_execute(card: &Value, key: &str) -> Option<Value> {
    match card {
        Value::Object(o) => {
            if o.get("type").and_then(Value::as_str) == Some("Action.Execute") && action_key(card).as_deref() == Some(key) {
                return Some(card.clone());
            }
            o.values().find_map(|v| find_execute(v, key))
        }
        Value::Array(a) => a.iter().find_map(|v| find_execute(v, key)),
        _ => None,
    }
}

/// The action that asks the bot for your own view of its card (`refresh`),
/// when it is for you: Teams sends it as the card is seen, for the people
/// it lists, or for everyone when it lists no one.
pub fn card_refresh(card: &Value, me: &str) -> Option<Value> {
    let r = &card["refresh"];
    if r["action"]["type"].as_str() != Some("Action.Execute") {
        return None;
    }
    let ids: Vec<&str> = r["userIds"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let guid = me.rsplit(':').next().unwrap_or(me);
    (ids.is_empty() || ids.iter().any(|u| u.eq_ignore_ascii_case(me) || u.eq_ignore_ascii_case(guid))).then(|| r["action"].clone())
}

/// What Teams sends a bot for an `Action.Execute` (`value` of an
/// `adaptiveCard/action` invoke): the action, with the card's inputs in its
/// data unless it asks for none; `trigger` "manual" for a click,
/// "automatic" for a refresh.
pub fn execute_value(action: &Value, inputs: &serde_json::Map<String, Value>, trigger: &str) -> Value {
    let mut action = action.clone();
    let none = action["associatedInputs"].as_str().is_some_and(|a| a.eq_ignore_ascii_case("none"));
    if !none && !inputs.is_empty() {
        if action["data"].is_null() {
            action["data"] = Value::Object(Default::default());
        }
        if let Some(data) = action["data"].as_object_mut() {
            for (k, v) in inputs {
                data.insert(k.clone(), v.clone());
            }
        }
    }
    serde_json::json!({ "action": action, "trigger": trigger })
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

    #[test]
    fn a_poll_shows_its_choices() {
        // Easy Poll's card, trimmed: Teams' placeholder title "Card", the
        // question and its choices in an Input.ChoiceSet, the vote button
        let card = json!({ "attachments": [{ "content": { "type": "AdaptiveCard", "body": [
            { "type": "ColumnSet", "columns": [
                { "type": "Column", "items": [{ "type": "Container", "items": [
                    { "type": "TextBlock", "text": "Poll", "size": "large", "weight": "bolder" },
                    { "type": "RichTextBlock", "inlines": [{ "type": "TextRun", "text": "Open | Non-anonymous" }] },
                ] }] },
                { "type": "Column", "items": [{ "type": "ActionSet", "actions": [{ "type": "Action.Execute", "title": "Show results" }] }] },
            ] },
            { "type": "Container", "items": [
                { "type": "TextBlock", "text": "Qual tamanho?", "weight": "bolder" },
                { "type": "Input.ChoiceSet", "id": "selectedAnswers", "style": "expanded", "choices": [
                    { "title": "M (médio)", "value": "a" }, { "title": "G <grande>", "value": "b" },
                ] },
                { "type": "Input.ChoiceSet", "isMultiSelect": true, "choices": [{ "title": "um", "value": "1" }] },
            ] },
        ], "actions": [{ "type": "Action.Execute", "title": "Submit" }] } }] });
        let b64 = base64::engine::general_purpose::STANDARD.encode(card.to_string());
        let m = msg("RichText/Media_Card", &format!(r#"<URIObject type="SWIFT.1">Card - access it on…<Title>Card</Title><Swift b64="{b64}" /></URIObject>"#), json!({}));
        assert_eq!(
            m.card_html().unwrap(),
            concat!(
                "<p><b>Poll</b></p><p>Open | Non-anonymous</p><p><i>[Show results] in Teams</i></p>",
                "<p><b>Qual tamanho?</b></p><p>○ M (médio)</p><p>○ G &lt;grande&gt;</p><p>☐ um</p>",
                "<p><i>[Submit] in Teams</i></p>",
            )
        );
    }

    #[test]
    fn a_poll_is_answered_here() {
        let vote = json!({ "type": "Action.Execute", "id": "pollSubmitVote", "verb": "pollSubmitVote", "title": "Submit", "style": "positive",
            "associatedInputs": "Auto", "data": { "pollGuid": "g" } });
        let card = json!({ "type": "AdaptiveCard",
            "refresh": { "userIds": [], "action": { "type": "Action.Execute", "id": "refresh", "verb": "refresh", "data": { "pollGuid": "g" } } },
            "body": [
                { "type": "TextBlock", "text": "Qual tamanho?" },
                { "type": "Input.ChoiceSet", "id": "selectedAnswers", "choices": [{ "title": "M", "value": "a" }, { "title": "G", "value": "b" }] },
                { "type": "ActionSet", "actions": [
                    { "type": "Action.Execute", "verb": "close", "title": "Close poll", "isEnabled": false },
                    { "type": "Action.Submit", "title": "Edit poll", "data": { "msteams": { "type": "task/fetch" } } },
                    { "type": "Action.OpenUrl", "title": "Site", "url": "https://poll.example" },
                ] },
            ],
            "actions": [vote] });
        let b = |title: &str, url: Option<&str>, execute: Option<&str>, enabled: bool, positive: bool| CardButton {
            title: title.into(), url: url.map(Into::into), execute: execute.map(Into::into), enabled, positive,
        };
        assert_eq!(
            card_view(&card),
            vec![
                CardPart::Html { html: "<p>Qual tamanho?</p>".into() },
                CardPart::Choice { id: "selectedAnswers".into(), multi: false, value: "".into(), choices: vec![
                    CardChoice { title: "M".into(), value: "a".into() }, CardChoice { title: "G".into(), value: "b".into() },
                ] },
                CardPart::Buttons { buttons: vec![
                    b("Close poll", None, Some("close"), false, false),
                    b("Edit poll", None, None, true, false),
                    b("Site", Some("https://poll.example"), None, true, false),
                ] },
                CardPart::Buttons { buttons: vec![b("Submit", None, Some("pollSubmitVote"), true, true)] },
            ]
        );
        // the click: the action found again, the chosen answer in its data
        let action = find_execute(&card, "pollSubmitVote").unwrap();
        let inputs = json!({ "selectedAnswers": "a" }).as_object().unwrap().clone();
        assert_eq!(
            execute_value(&action, &inputs, "manual"),
            json!({ "trigger": "manual", "action": { "type": "Action.Execute", "id": "pollSubmitVote", "verb": "pollSubmitVote", "title": "Submit",
                "style": "positive", "associatedInputs": "Auto", "data": { "pollGuid": "g", "selectedAnswers": "a" } } })
        );
        // an action that wants no inputs gets none
        let bare = json!({ "type": "Action.Execute", "verb": "x", "associatedInputs": "none" });
        assert_eq!(execute_value(&bare, &inputs, "manual")["action"], bare);
        assert_eq!(find_execute(&card, "nope"), None);
        // the refresh: for everyone when it lists no one, else for those listed
        assert_eq!(card_refresh(&card, "8:orgid:me").unwrap()["verb"], "refresh");
        let mut only = card.clone();
        only["refresh"]["userIds"] = json!(["8:orgid:other"]);
        assert_eq!(card_refresh(&only, "8:orgid:me"), None);
        only["refresh"]["userIds"] = json!(["8:orgid:ME"]);
        assert!(card_refresh(&only, "8:orgid:me").is_some());
        // the message: a bot's card, with something to answer
        let b64 = base64::engine::general_purpose::STANDARD.encode(json!({ "attachments": [{ "content": card }] }).to_string());
        let m = msg("RichText/Media_Card", &format!(r#"<URIObject><Swift b64="{b64}" /></URIObject>"#), json!({}));
        assert!(m.has_card_actions());
        assert_eq!(m.adaptive_card().unwrap()["refresh"]["action"]["id"], "refresh");
        assert!(!msg("RichText/Html", "<p>oi</p>", json!({})).has_card_actions());
    }
}
