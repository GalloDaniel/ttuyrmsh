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
        let mut parts: Vec<String> = self.card_title().into_iter().collect();
        for card in self.bot_cards() {
            parts.push(parts_html(&card_view(&card)));
        }
        parts.retain(|p| !p.is_empty());
        if parts.is_empty() {
            parts.push("<p><i>(card)</i></p>".into());
        }
        Some(parts.join(""))
    }

    /// A bot's card message's title, as HTML; "Card" is Teams' placeholder
    /// for a card without a title of its own.
    pub fn card_title(&self) -> Option<String> {
        if !self.is_card() {
            return None;
        }
        let t = xml_text(self.content.as_deref()?, "Title").filter(|t| !t.is_empty() && t != "Card")?;
        Some(format!("<p><b>{}</b></p>", html::escape(&t)))
    }

    /// What a bot's card message carries (`<Swift b64="…">`): the activity,
    /// its cards in `attachments`.
    fn swift(&self) -> Option<Value> {
        let b = attr(self.content.as_deref()?, "Swift", "b64")?;
        serde_json::from_slice(&base64::engine::general_purpose::STANDARD.decode(b).ok()?).ok()
    }

    /// The cards a bot's card message carries, in order (Adaptive Cards and
    /// others): what `card_view` reads, one by one.
    pub fn bot_cards(&self) -> Vec<Value> {
        if !self.is_card() {
            return Vec::new();
        }
        let Some(swift) = self.swift() else { return Vec::new() };
        swift["attachments"].as_array().into_iter().flatten().map(|a| a["content"].clone()).collect()
    }

    /// A bot's card with something to answer here: an `Action.Execute`
    /// (a poll's vote, its refresh…). Only an app's own message (`28:`): a
    /// card a person posted never becomes an invoke in your name.
    pub fn has_card_actions(&self) -> bool {
        self.from_app() && self.bot_cards().iter().any(|c| is_adaptive(c) && has_execute(c))
    }

    /// Sent by an app (a bot, `28:…`), not a person.
    pub fn from_app(&self) -> bool {
        self.sender_mri().is_some_and(|s| s.starts_with("28:"))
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
/// what it asks (its inputs) and its buttons. The text clients get it all
/// as HTML (`parts_html`); the GUI draws the inputs and buttons.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CardPart {
    /// texts, facts, images, links
    Html { html: String },
    /// a field, a choice, a toggle
    Input(Box<CardInput>),
    /// an input hidden until a button shows it (which only works in
    /// Teams): sent with the value it came with, as Teams does
    Hidden { id: String, value: String },
    Buttons { buttons: Vec<CardButton> },
}

/// An `Input.*` of a card, as the page draws and checks it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct CardInput {
    pub id: String,
    /// "text", "number", "date", "time", "toggle" or "choice"
    pub input: String,
    pub label: String,
    /// `isRequired`, and what to say when it is left empty (`errorMessage`)
    pub required: bool,
    pub error: String,
    pub placeholder: String,
    /// as it comes: a choice's are its values, comma separated
    pub value: String,
    /// text: several lines, at most so many characters, matching `regex`
    pub multiline: bool,
    pub max_length: Option<u64>,
    pub regex: String,
    /// number, date, time: the range, as the card gives it
    pub min: String,
    pub max: String,
    /// choice: several at once
    pub multi: bool,
    pub choices: Vec<CardChoice>,
    /// toggle: its text, and what it sends on and off
    pub title: String,
    pub on: String,
    pub off: String,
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
    /// `Action.Execute`: where it is in the card (a JSON pointer, for
    /// `find_execute`), answered here; with neither, it only works in Teams
    /// (submit, dialogs, sub-cards, or a card with an input not drawn here)
    pub execute: Option<String>,
    /// it sends the card's inputs (`associatedInputs` isn't "none"), so
    /// they are checked first
    pub inputs: bool,
    pub enabled: bool,
    /// the card's main action (Teams' "positive" style)
    pub positive: bool,
}

/// The inputs drawn here; a card with any other keeps its buttons for Teams.
const INPUTS: [(&str, &str); 6] =
    [("Input.Text", "text"), ("Input.Number", "number"), ("Input.Date", "date"), ("Input.Time", "time"), ("Input.Toggle", "toggle"), ("Input.ChoiceSet", "choice")];

/// The parts of a card.
pub fn card_view(card: &Value) -> Vec<CardPart> {
    let mut out = Vec::new();
    let mut undrawn = false;
    card_parts(card, "", &mut out, &mut undrawn);
    // an input in a container the walk doesn't know would go unsent
    let reached = out.iter().filter(|p| matches!(p, CardPart::Input(i) if !i.id.is_empty()) || matches!(p, CardPart::Hidden { .. })).count();
    if undrawn || reached < inputs_in(card) {
        // what it asks can't all be answered here: Teams only
        for p in &mut out {
            if let CardPart::Buttons { buttons } = p {
                buttons.iter_mut().for_each(|b| b.execute = None);
            }
        }
    }
    out
}

/// How many inputs with an id a card has, outside its buttons (a sub-card's
/// go with its own).
fn inputs_in(v: &Value) -> usize {
    match v {
        Value::Array(a) => a.iter().map(inputs_in).sum(),
        Value::Object(o) if o.get("type").and_then(Value::as_str).is_some_and(|t| t.starts_with("Input.")) => {
            usize::from(o.get("id").and_then(Value::as_str).is_some_and(|i| !i.is_empty()))
        }
        Value::Object(o) => o.iter().filter(|(k, _)| k.as_str() != "actions").map(|(_, x)| inputs_in(x)).sum(),
        _ => 0,
    }
}

/// Parts as HTML, for the text clients: the choices one per line, the
/// buttons that only work in Teams named on one line.
pub fn parts_html(parts: &[CardPart]) -> String {
    let mut out = String::new();
    for p in parts {
        match p {
            CardPart::Html { html } => out.push_str(html),
            CardPart::Input(i) => {
                if !i.label.is_empty() {
                    out.push_str(&format!("<p>{}</p>", html::escape(&i.label)));
                }
                match i.input.as_str() {
                    "choice" => {
                        let mark = if i.multi { "☐" } else { "○" };
                        for c in &i.choices {
                            out.push_str(&format!("<p>{mark} {}</p>", html::escape(&c.title)));
                        }
                    }
                    "toggle" => out.push_str(&format!("<p>☐ {}</p>", html::escape(&i.title))),
                    _ => {}
                }
            }
            CardPart::Hidden { .. } => {}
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

/// A JSON pointer one step down.
fn below(at: &str, key: &str) -> String {
    format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"))
}

/// Texts, facts, images, links, inputs and buttons of a card, in order:
/// what stands out in bold, each row of columns on one line. `at` is where
/// `v` is in the card; `undrawn` is set by an input not drawn here.
fn card_parts(v: &Value, at: &str, out: &mut Vec<CardPart>, undrawn: &mut bool) {
    let html = |out: &mut Vec<CardPart>, html: String| out.push(CardPart::Html { html });
    match v {
        Value::Array(a) => a.iter().enumerate().for_each(|(n, x)| card_parts(x, &below(at, &n.to_string()), out, undrawn)),
        Value::Object(o) => {
            // hidden until a button shows it: only its inputs' values count
            if o.get("isVisible").and_then(Value::as_bool) == Some(false) {
                hidden_inputs(v, out, undrawn);
                return;
            }
            let ty = o.get("type").and_then(Value::as_str);
            if let Some(t) = ty.filter(|t| t.starts_with("Input.")) {
                match input(o, t) {
                    Some(i) => out.push(CardPart::Input(Box::new(i))),
                    None => *undrawn = true,
                }
                return;
            }
            match ty {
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
                    let here = below(at, "columns");
                    for (n, c) in o.get("columns").and_then(Value::as_array).into_iter().flatten().enumerate() {
                        let mut parts = Vec::new();
                        card_parts(c, &below(&here, &n.to_string()), &mut parts, undrawn);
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
                    actions(o.get("actions"), &below(at, "actions"), out);
                    return;
                }
                Some("Action.OpenUrl") => {
                    actions(Some(v), at, out);
                    return;
                }
                _ => {}
            }
            // containers, in reading order (the JSON map is sorted by key):
            // a table's rows and cells, a carousel's pages too
            for k in ["card", "body", "columns", "rows", "cells", "pages", "items"] {
                if let Some(x) = o.get(k) {
                    card_parts(x, &below(at, k), out, undrawn);
                }
            }
            if ty == Some("AdaptiveCard") {
                actions(o.get("actions"), &below(at, "actions"), out);
            }
        }
        _ => {}
    }
}

/// An `Input.*` drawn here, as the page needs it; `None` for the others.
fn input(o: &serde_json::Map<String, Value>, ty: &str) -> Option<CardInput> {
    let input = INPUTS.iter().find(|(t, _)| *t == ty)?.1;
    let s = |k: &str| match o.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    };
    let b = |k: &str| o.get(k).and_then(Value::as_bool) == Some(true);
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
    if input == "choice" && choices.is_empty() && o.get("choices.data").is_some() {
        // choices the bot looks up as you type: Teams only
        return None;
    }
    let or = |v: String, d: &str| if v.is_empty() { d.to_string() } else { v };
    Some(CardInput {
        id: s("id"),
        input: input.to_string(),
        label: s("label"),
        required: b("isRequired"),
        error: s("errorMessage"),
        placeholder: s("placeholder"),
        value: s("value"),
        multiline: b("isMultiline"),
        max_length: o.get("maxLength").and_then(Value::as_u64).filter(|n| *n > 0),
        regex: s("regex"),
        min: s("min"),
        max: s("max"),
        multi: b("isMultiSelect"),
        choices,
        title: s("title"),
        on: or(s("valueOn"), "true"),
        off: or(s("valueOff"), "false"),
    })
}

/// The inputs under a hidden element, with the values they came with; one
/// not drawn here sets `undrawn`.
fn hidden_inputs(v: &Value, out: &mut Vec<CardPart>, undrawn: &mut bool) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| hidden_inputs(x, out, undrawn)),
        Value::Object(o) => {
            let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
            if ty.starts_with("Input.") {
                match input(o, ty) {
                    Some(i) if !i.id.is_empty() => {
                        let value = if i.input == "toggle" && i.value != i.on { i.off } else { i.value };
                        out.push(CardPart::Hidden { id: i.id, value });
                    }
                    Some(_) => {}
                    None => *undrawn = true,
                }
                return;
            }
            // not into a sub-card's: those go with its own buttons
            o.iter().filter(|(k, _)| k.as_str() != "actions").for_each(|(_, x)| hidden_inputs(x, out, undrawn));
        }
        _ => {}
    }
}

/// A card's buttons (`v`, at `at` in the card): links, actions answered
/// here (`Action.Execute`), and those that only work in Teams (submit,
/// dialogs, sub-cards, showing or hiding a part of the card).
fn actions(v: Option<&Value>, at: &str, out: &mut Vec<CardPart>) {
    let list: Vec<(&Value, String)> = match v {
        Some(Value::Array(a)) => a.iter().enumerate().map(|(n, x)| (x, below(at, &n.to_string()))).collect(),
        Some(x @ Value::Object(_)) => vec![(x, at.to_string())],
        _ => return,
    };
    let buttons: Vec<CardButton> = list
        .into_iter()
        .filter_map(|(a, path)| {
            let title = a["title"].as_str().map(str::trim).filter(|t| !t.is_empty())?.to_string();
            let enabled = a["isEnabled"].as_bool() != Some(false);
            let positive = a["style"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("positive"));
            let inputs = !a["associatedInputs"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("none"));
            let button = |url: Option<String>, execute: Option<String>| CardButton { title: title.clone(), url, execute, inputs, enabled, positive };
            match a["type"].as_str() {
                Some("Action.OpenUrl") => a["url"].as_str().filter(|u| u.starts_with("https://")).map(|u| button(Some(u.to_string()), None)),
                Some("Action.Execute") => Some(button(None, Some(path))),
                Some("Action.Submit" | "Action.ShowCard" | "Action.ToggleVisibility") => Some(button(None, None)),
                _ => None,
            }
        })
        .collect();
    if !buttons.is_empty() {
        out.push(CardPart::Buttons { buttons });
    }
}

/// An Adaptive Card (not a hero card, a thumbnail…).
pub fn is_adaptive(card: &Value) -> bool {
    card["type"].as_str() == Some("AdaptiveCard")
}

fn has_execute(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.get("type").and_then(Value::as_str) == Some("Action.Execute") || o.values().any(has_execute),
        Value::Array(a) => a.iter().any(has_execute),
        _ => false,
    }
}

/// The card's `Action.Execute` at `key` (`CardButton::execute`).
pub fn find_execute(card: &Value, key: &str) -> Option<Value> {
    card.pointer(key).filter(|a| a["type"].as_str() == Some("Action.Execute")).cloned()
}

/// A card as it is now: changes when the bot edits it, or gives another.
pub fn card_rev(card: &Value) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    card.to_string().hash(&mut h);
    format!("{:016x}", h.finish())
}

/// A card's refresh: the bot's view of it for you, asked for as Teams does.
#[derive(Debug, Clone, PartialEq)]
pub enum Refresh {
    /// as the card is seen
    Auto(Value),
    /// only from the message's menu ("Refresh card")
    Manual(Value),
}

/// Teams refreshes on its own only in chats of up to so many.
pub const REFRESH_MAX_MEMBERS: usize = 60;

/// The card's refresh (`refresh.action`) for you, in a chat of `members`
/// (when known), as Microsoft documents it: on its own for the people
/// `userIds` lists, for everyone when it lists no one (`userIds` left out)
/// in a chat of up to 60, and not at all with `userIds: []`; from the menu
/// otherwise.
pub fn card_refresh(card: &Value, me: &str, members: Option<usize>) -> Option<Refresh> {
    let r = &card["refresh"];
    if r["action"]["type"].as_str() != Some("Action.Execute") {
        return None;
    }
    let action = r["action"].clone();
    let auto = match r["userIds"].as_array() {
        None => members.is_some_and(|n| n <= REFRESH_MAX_MEMBERS),
        Some(ids) => {
            let guid = me.rsplit(':').next().unwrap_or(me);
            ids.iter().filter_map(Value::as_str).any(|u| u.eq_ignore_ascii_case(me) || u.eq_ignore_ascii_case(guid))
        }
    };
    Some(if auto { Refresh::Auto(action) } else { Refresh::Manual(action) })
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
                { "type": "Input.ChoiceSet", "id": "selectedAnswers", "isRequired": true, "choices": [{ "title": "M", "value": "a" }, { "title": "G", "value": "b" }] },
                { "type": "ActionSet", "actions": [
                    { "type": "Action.Execute", "verb": "close", "title": "Close poll", "isEnabled": false, "associatedInputs": "none" },
                    { "type": "Action.Submit", "title": "Edit poll", "data": { "msteams": { "type": "task/fetch" } } },
                    { "type": "Action.OpenUrl", "title": "Site", "url": "https://poll.example" },
                ] },
            ],
            "actions": [vote] });
        let b = |title: &str, url: Option<&str>, execute: Option<&str>, inputs: bool, enabled: bool, positive: bool| CardButton {
            title: title.into(), url: url.map(Into::into), execute: execute.map(Into::into), inputs, enabled, positive,
        };
        let choice = CardInput {
            id: "selectedAnswers".into(), input: "choice".into(), required: true, on: "true".into(), off: "false".into(),
            choices: vec![CardChoice { title: "M".into(), value: "a".into() }, CardChoice { title: "G".into(), value: "b".into() }],
            ..Default::default()
        };
        assert_eq!(
            card_view(&card),
            vec![
                CardPart::Html { html: "<p>Qual tamanho?</p>".into() },
                CardPart::Input(Box::new(choice)),
                CardPart::Buttons { buttons: vec![
                    b("Close poll", None, Some("/body/2/actions/0"), false, false, false),
                    b("Edit poll", None, None, true, true, false),
                    b("Site", Some("https://poll.example"), None, true, true, false),
                ] },
                CardPart::Buttons { buttons: vec![b("Submit", None, Some("/actions/0"), true, true, true)] },
            ]
        );
        // the click: the action found again where it is, the answer in its data
        let action = find_execute(&card, "/actions/0").unwrap();
        let inputs = json!({ "selectedAnswers": "a" }).as_object().unwrap().clone();
        assert_eq!(
            execute_value(&action, &inputs, "manual"),
            json!({ "trigger": "manual", "action": { "type": "Action.Execute", "id": "pollSubmitVote", "verb": "pollSubmitVote", "title": "Submit",
                "style": "positive", "associatedInputs": "Auto", "data": { "pollGuid": "g", "selectedAnswers": "a" } } })
        );
        // an action that wants no inputs gets none
        let bare = json!({ "type": "Action.Execute", "verb": "x", "associatedInputs": "none" });
        assert_eq!(execute_value(&bare, &inputs, "manual")["action"], bare);
        // not an Execute there, or nothing there
        assert_eq!(find_execute(&card, "/body/2/actions/1"), None);
        assert_eq!(find_execute(&card, "/actions/9"), None);
        // the message: a bot's card, with something to answer
        let b64 = base64::engine::general_purpose::STANDARD.encode(json!({ "attachments": [{ "content": card }] }).to_string());
        let mut m = msg("RichText/Media_Card", &format!(r#"<URIObject><Swift b64="{b64}" /></URIObject>"#), json!({}));
        // a person's card is never answered here: only an app's
        assert!(!m.has_card_actions());
        m.from = Some("https://x/v1/users/ME/contacts/28:bot".into());
        assert!(m.has_card_actions());
        assert_eq!(m.bot_cards(), vec![card]);
        assert!(!msg("RichText/Html", "<p>oi</p>", json!({})).has_card_actions());
    }

    #[test]
    fn two_buttons_of_one_verb_are_told_apart() {
        // the same verb, the choice in the data: each button is where it is
        let card = json!({ "type": "AdaptiveCard", "body": [], "actions": [
            { "type": "Action.Execute", "verb": "vote", "title": "Yes", "data": { "choice": 1 } },
            { "type": "Action.Execute", "verb": "vote", "title": "No", "data": { "choice": 2 } },
        ] });
        let keys: Vec<String> = match &card_view(&card)[..] {
            [CardPart::Buttons { buttons }] => buttons.iter().filter_map(|b| b.execute.clone()).collect(),
            v => panic!("{v:?}"),
        };
        assert_eq!(keys, ["/actions/0", "/actions/1"]);
        assert_eq!(find_execute(&card, &keys[1]).unwrap()["data"]["choice"], 2);
        // a key in a column, a "/" in a key: a pointer that finds its way back
        assert_eq!(below("/body", "a/b~c"), "/body/a~1b~0c");
        let deep = json!({ "type": "AdaptiveCard", "body": [{ "type": "ColumnSet", "columns": [{ "type": "Column", "items": [
            { "type": "ActionSet", "actions": [{ "type": "Action.Execute", "verb": "go", "title": "Go" }] },
        ] }] }] });
        let key = match &card_view(&deep)[..] {
            [CardPart::Buttons { buttons }] => buttons[0].execute.clone().unwrap(),
            v => panic!("{v:?}"),
        };
        assert_eq!(key, "/body/0/columns/0/items/0/actions/0");
        assert_eq!(find_execute(&deep, &key).unwrap()["verb"], "go");
    }

    #[test]
    fn a_form_shows_what_it_asks() {
        let card = json!({ "type": "AdaptiveCard", "body": [
            { "type": "Input.Date", "id": "from", "label": "From", "isRequired": true, "errorMessage": "Pick a day", "min": "2026-01-01" },
            { "type": "Input.Time", "id": "at", "value": "09:00" },
            { "type": "Input.Number", "id": "days", "min": 1, "max": 30, "value": 2 },
            { "type": "Input.Toggle", "id": "paid", "title": "Paid", "valueOn": "yes", "valueOff": "no" },
            { "type": "Input.Text", "id": "why", "maxLength": 200, "regex": "^\\w+", "isMultiline": true },
            { "type": "Container", "isVisible": false, "items": [
                { "type": "Input.Text", "id": "note", "value": "x" },
                { "type": "Input.Toggle", "id": "urgent", "title": "Urgent" },
            ] },
        ], "actions": [{ "type": "Action.Execute", "verb": "send", "title": "Send" }] });
        let parts = card_view(&card);
        let inputs: Vec<&CardInput> = parts.iter().filter_map(|p| if let CardPart::Input(i) = p { Some(&**i) } else { None }).collect();
        let kinds: Vec<&str> = inputs.iter().map(|i| i.input.as_str()).collect();
        assert_eq!(kinds, ["date", "time", "number", "toggle", "text"]);
        assert!(inputs[0].required && inputs[0].label == "From" && inputs[0].error == "Pick a day" && inputs[0].min == "2026-01-01");
        assert_eq!((inputs[1].value.as_str(), inputs[2].min.as_str(), inputs[2].max.as_str(), inputs[2].value.as_str()), ("09:00", "1", "30", "2"));
        assert_eq!((inputs[3].on.as_str(), inputs[3].off.as_str(), inputs[3].title.as_str()), ("yes", "no", "Paid"));
        assert_eq!((inputs[4].max_length, inputs[4].regex.as_str(), inputs[4].multiline), (Some(200), "^\\w+", true));
        // hidden ones: sent as they came, a toggle that isn't on as off
        let hidden: Vec<(&str, &str)> =
            parts.iter().filter_map(|p| if let CardPart::Hidden { id, value } = p { Some((id.as_str(), value.as_str())) } else { None }).collect();
        assert_eq!(hidden, [("note", "x"), ("urgent", "false")]);
        assert!(matches!(parts.last(), Some(CardPart::Buttons { buttons }) if buttons[0].execute.is_some()));
        assert_eq!(parts_html(&parts), "<p>From</p><p>☐ Paid</p><p><i>[Send] in Teams</i></p>");
    }

    #[test]
    fn an_input_not_drawn_here_keeps_the_card_for_teams() {
        for odd in [json!({ "type": "Input.Rating", "id": "r" }), json!({ "type": "Input.ChoiceSet", "id": "who", "choices.data": { "type": "Data.Query", "dataset": "graph.microsoft.com/users" } })] {
            for hidden in [false, true] {
                let mut odd = odd.clone();
                if hidden {
                    odd = json!({ "type": "Container", "isVisible": false, "items": [odd] });
                }
                let card = json!({ "type": "AdaptiveCard", "body": [odd], "actions": [{ "type": "Action.Execute", "verb": "send", "title": "Send" }] });
                match &card_view(&card)[..] {
                    [CardPart::Buttons { buttons }] => assert_eq!(buttons[0].execute, None, "{card}"),
                    v => panic!("{v:?}"),
                }
            }
        }
    }

    #[test]
    fn inputs_in_a_table_or_a_carousel_are_drawn() {
        let name = json!({ "type": "Input.Text", "id": "why", "isRequired": true });
        let send = json!([{ "type": "Action.Execute", "verb": "send", "title": "Send" }]);
        let table = json!({ "type": "Table", "columns": [{ "width": 1 }], "rows": [{ "type": "TableRow", "cells": [{ "type": "TableCell", "items": [name] }] }] });
        let carousel = json!({ "type": "Carousel", "pages": [{ "type": "CarouselPage", "items": [name] }] });
        for holder in [table, carousel] {
            let card = json!({ "type": "AdaptiveCard", "body": [holder], "actions": send });
            match &card_view(&card)[..] {
                [CardPart::Input(i), CardPart::Buttons { buttons }] => {
                    assert_eq!((i.id.as_str(), i.required), ("why", true));
                    assert_eq!(buttons[0].execute.as_deref(), Some("/actions/0"));
                }
                v => panic!("{v:?}"),
            }
        }
        // in a container not known here: the card stays for Teams
        let odd = json!({ "type": "Accordion", "sections": [{ "items": [name] }] });
        match &card_view(&json!({ "type": "AdaptiveCard", "body": [odd], "actions": send }))[..] {
            [CardPart::Buttons { buttons }] => assert_eq!(buttons[0].execute, None),
            v => panic!("{v:?}"),
        }
        // a sub-card's input goes with its own buttons, not these
        let sub = json!({ "type": "Action.ShowCard", "title": "More", "card": { "type": "AdaptiveCard", "body": [name] } });
        let card = json!({ "type": "AdaptiveCard", "body": [], "actions": [send[0], sub] });
        match &card_view(&card)[..] {
            [CardPart::Buttons { buttons }] => assert_eq!(buttons.iter().map(|b| b.execute.is_some()).collect::<Vec<_>>(), [true, false]),
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn a_button_that_shows_a_part_is_named_for_teams() {
        let card = json!({ "type": "AdaptiveCard",
            "body": [{ "type": "Container", "id": "more", "isVisible": false, "items": [{ "type": "Input.Text", "id": "why" }] }],
            "actions": [{ "type": "Action.ToggleVisibility", "title": "Add a reason", "targetElements": ["more"] },
                        { "type": "Action.Execute", "verb": "send", "title": "Send" }] });
        let parts = card_view(&card);
        match &parts[..] {
            [CardPart::Hidden { id, .. }, CardPart::Buttons { buttons }] => {
                assert_eq!(id, "why");
                assert_eq!((buttons[0].title.as_str(), buttons[0].execute.is_some()), ("Add a reason", false));
                assert!(buttons[1].execute.is_some());
            }
            v => panic!("{v:?}"),
        }
        assert!(parts_html(&parts).contains("[Add a reason] [Send] in Teams"));
    }

    #[test]
    fn a_card_is_refreshed_as_microsoft_documents() {
        let card = |ids: Option<Value>| {
            let mut r = json!({ "action": { "type": "Action.Execute", "verb": "refresh" } });
            if let Some(ids) = ids {
                r["userIds"] = ids;
            }
            json!({ "type": "AdaptiveCard", "refresh": r, "body": [] })
        };
        let auto = |r: Option<Refresh>| match r {
            Some(Refresh::Auto(_)) => "auto",
            Some(Refresh::Manual(_)) => "manual",
            None => "none",
        };
        let me = "8:orgid:aaaa";
        // left out: everyone, in chats of up to 60
        assert_eq!(auto(card_refresh(&card(None), me, Some(60))), "auto");
        assert_eq!(auto(card_refresh(&card(None), me, Some(61))), "manual");
        assert_eq!(auto(card_refresh(&card(None), me, None)), "manual");
        // empty: no one on their own, the menu's "Refresh card" for all
        assert_eq!(auto(card_refresh(&card(Some(json!([]))), me, Some(3))), "manual");
        // listed: those listed, by MRI or by the bare id
        assert_eq!(auto(card_refresh(&card(Some(json!(["8:orgid:AAAA"]))), me, Some(500))), "auto");
        assert_eq!(auto(card_refresh(&card(Some(json!(["aaaa"]))), me, Some(500))), "auto");
        assert_eq!(auto(card_refresh(&card(Some(json!(["8:orgid:bbbb"]))), me, Some(3))), "manual");
        assert_eq!(auto(card_refresh(&json!({ "type": "AdaptiveCard" }), me, Some(3))), "none");
    }

    #[test]
    fn every_card_of_a_message_and_its_title() {
        let one = json!({ "type": "AdaptiveCard", "body": [{ "type": "TextBlock", "text": "One" }] });
        let two = json!({ "type": "AdaptiveCard", "body": [{ "type": "TextBlock", "text": "Two" }], "actions": [{ "type": "Action.Execute", "verb": "x", "title": "Go" }] });
        let b64 = base64::engine::general_purpose::STANDARD.encode(json!({ "attachments": [{ "content": one }, { "content": two }] }).to_string());
        let mut m = msg("RichText/Media_Card", &format!(r#"<URIObject><Title>Report</Title><Swift b64="{b64}" /></URIObject>"#), json!({}));
        m.from = Some("https://x/v1/users/ME/contacts/28:bot".into());
        assert_eq!(m.card_title().as_deref(), Some("<p><b>Report</b></p>"));
        assert_eq!(m.bot_cards(), vec![one.clone(), two.clone()]);
        assert!(m.has_card_actions());
        assert_ne!(card_rev(&one), card_rev(&two));
        assert_eq!(card_rev(&one), card_rev(&one.clone()));
    }
}
