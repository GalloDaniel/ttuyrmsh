//! A made-up ttuyrmsh home, for screenshots and demos: Ana, Bia and Caio
//! chatting about a release, in the shapes Teams sends. Nothing real.
//!
//!     cargo run --profile fast -p ttuyrmsh-core --example demo -- /tmp/demo
//!     XDG_DATA_HOME=/tmp/demo/data XDG_CACHE_HOME=/tmp/demo/cache \
//!       XDG_CONFIG_HOME=/tmp/demo/config HTTPS_PROXY=http://127.0.0.1:9 ttuyrmsh
//!
//! The session is fake and expires in a year: the app draws from the cache
//! and every request fails at the dead proxy, so nothing leaves the machine.

use std::path::Path;

use chrono::{Duration, Utc};
use serde_json::{json, Value};
use ttuyrmsh_core::cache::{Cache, Chain};
use ttuyrmsh_core::html::{from_markdown, reply_with};

const ME: &str = "8:orgid:00000000-0000-0000-0000-0000000000aa";
const ANA: &str = "8:orgid:00000000-0000-0000-0000-00000000000a";
const BIA: &str = "8:orgid:00000000-0000-0000-0000-00000000000b";
const CAIO: &str = "8:orgid:00000000-0000-0000-0000-00000000000c";
const DAN: &str = "8:orgid:00000000-0000-0000-0000-00000000000d";
const BASE: &str = "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/contacts/";

fn name(mri: &str) -> &'static str {
    match mri {
        ME => "Rafa Dev",
        ANA => "Ana Souza",
        BIA => "Bia Lima",
        CAIO => "Caio Prado",
        _ => "Dan Reis",
    }
}

fn one_on_one(other: &str) -> String {
    let (a, b) = (ME.rsplit(':').next().unwrap(), other.rsplit(':').next().unwrap());
    let (x, y) = if a <= b { (a, b) } else { (b, a) };
    format!("19:{x}_{y}@unq.gbl.spaces")
}

struct Chat {
    id: String,
    props: Value,
    msgs: Vec<Value>,
}

impl Chat {
    fn new(id: &str, props: Value) -> Self {
        Chat { id: id.into(), props, msgs: Vec::new() }
    }

    /// A message `ago` minutes back, in Markdown.
    fn say(&mut self, ago: i64, from: &str, md: &str) -> String {
        self.html(ago, from, &from_markdown(md), json!({}))
    }

    fn html(&mut self, ago: i64, from: &str, html: &str, props: Value) -> String {
        let t = Utc::now() - Duration::minutes(ago);
        let id = t.timestamp_millis().to_string();
        let iso = t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
        let mut p = json!({ "importance": "", "subject": "" });
        if let Value::Object(extra) = props {
            for (k, v) in extra {
                p[k] = v;
            }
        }
        self.msgs.push(json!({
            "id": id, "version": id, "clientmessageid": format!("{id}1"),
            "conversationid": self.id, "conversationLink": format!("https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/{}", self.id),
            "type": "Message", "messagetype": "RichText/Html", "contenttype": "text",
            "content": html, "from": format!("{BASE}{from}"), "imdisplayname": name(from),
            "originalarrivaltime": iso, "composetime": iso, "properties": p,
        }));
        id
    }

    fn react(&mut self, id: &str, key: &str, who: &[&str]) {
        let m = self.msgs.iter_mut().find(|m| m["id"] == id).unwrap();
        let users: Vec<Value> = who.iter().map(|w| json!({ "mri": w, "time": 1, "value": "1" })).collect();
        let list = m["properties"]["emotions"].as_array().cloned().unwrap_or_default();
        let mut list = list;
        list.push(json!({ "key": key, "users": users }));
        m["properties"]["emotions"] = json!(list);
    }

    fn raw(&self, read_all: bool) -> Value {
        let last = self.msgs.last().cloned().unwrap_or(Value::Null);
        let horizon = if read_all { last["id"].as_str().unwrap_or("0").to_string() } else { "0".into() };
        json!({
            "id": self.id, "version": last["id"].as_str().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0),
            "threadProperties": self.props,
            "properties": { "consumptionhorizon": format!("{horizon};0;0") },
            "lastMessage": last,
        })
    }
}

fn main() -> anyhow::Result<()> {
    let root = std::env::args().nth(1).expect("usage: demo <dir>");
    let root = Path::new(&root);
    for d in ["data/ttuyrmsh", "cache/ttuyrmsh", "config/ttuyrmsh"] {
        std::fs::create_dir_all(root.join(d))?;
    }
    let cache = Cache::open(&root.join("data/ttuyrmsh/cache.db"))?;

    let mut release = Chat::new("19:demo0release0000000000000000000@thread.v2", json!({ "threadType": "chat", "topic": "Release 2.4 🚀" }));
    release.say(95, CAIO, "Morning! Where are we with **2.4**?");
    let q = release.say(93, ANA, "Migrations are done. Two things left:\n\n1. the flaky `sync` test\n2. changelog");
    release.say(90, BIA, "I'll take the changelog ✍️");
    let fix = release.say(42, ANA, "Found the flaky one: the cursor moved *before* the write.\n\n```rust\nlet cursor = page.version;\ncache.put(&page)?;\nstate.cursor = cursor; // now after the write\n```");
    release.react(&fix, "heart", &[BIA, CAIO]);
    release.react(&fix, "like", &[ME]);
    let quote = reply_with(&q, ANA, "Ana Souza", "Migrations are done. Two things left", &from_markdown("Both done, then? 🎉 I can cut the release after lunch."));
    release.html(12, CAIO, &quote, json!({}));
    let last = release.say(3, BIA, "Changelog is up for review: <https://example.com/changelog>");
    release.react(&last, "like", &[CAIO]);
    // its link card, as the sender's Teams leaves it in the message
    if let Some(m) = release.msgs.iter_mut().find(|m| m["id"] == last) {
        m["properties"]["links"] = json!(json!([{
            "@type": "http://schema.skype.com/HyperLink", "url": "https://example.com/changelog", "previewenabled": true,
            "preview": { "title": "Changelog: what is new in 2.4", "description": "Faster sync, link previews and calls that ring." },
        }]).to_string());
    }

    let mut ana = Chat::new(&one_on_one(ANA), json!({ "threadType": "chat" }));
    ana.say(300, ANA, "Got a minute later for the review?");
    ana.say(298, ME, "Sure, after the standup");
    ana.say(25, ANA, "Thanks for pairing today 🙏");

    let mut bia = Chat::new(&one_on_one(BIA), json!({ "threadType": "chat" }));
    bia.say(1500, BIA, "Lunch tomorrow?");
    bia.say(1490, ME, "Yes! 12:30?");
    bia.say(8, BIA, "Can you look at my PR before 5?");

    let mut weekly = Chat::new("19:meeting_demo0weekly000000000000@thread.v2", json!({ "threadType": "meeting", "topic": "Weekly sync" }));
    weekly.say(2900, DAN, "Agenda is in the invite. See you all!");
    weekly.say(2880, CAIO, "Recording will be in the channel files");

    let mut caio = Chat::new(&one_on_one(CAIO), json!({ "threadType": "chat" }));
    caio.say(4400, CAIO, "Shipping the hotfix tonight");

    let mut notes = Chat::new("48:notes", json!({ "threadType": "streamofnotes" }));
    notes.say(6000, ME, "- [ ] renew the certificate\n- [x] book the flights");

    let chats = [(&release, false), (&bia, false), (&ana, true), (&weekly, true), (&caio, true), (&notes, true)];
    for (c, read) in chats {
        cache.put_messages(&c.msgs)?;
        cache.put_conversations(&[c.raw(read)])?;
        // the whole history is here: nothing to page from the service
        let floor = c.msgs.first().and_then(|m| m["id"].as_str()).and_then(|i| i.parse().ok()).unwrap_or(0);
        cache.set_chain(&c.id, &Chain { floor, link: None })?;
    }

    // the agenda: a meeting on now, two later today, one tomorrow
    let now = Utc::now();
    let event = |id: &str, subject: &str, start_min: i64, len: i64, chat: Option<&str>| {
        let start = now + Duration::minutes(start_min);
        let end = start + Duration::minutes(len);
        let t = |d: chrono::DateTime<Utc>| json!({ "dateTime": d.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": "UTC" });
        let join = chat.map(|c| format!("https://teams.microsoft.com/l/meetup-join/{}/0", c.replace(':', "%3a").replace('@', "%40")));
        let raw = json!({
            "id": id, "subject": subject, "start": t(start), "end": t(end), "isAllDay": false, "isCancelled": false,
            "showAs": "busy", "isOrganizer": false, "responseStatus": { "response": "accepted" },
            "organizer": { "emailAddress": { "name": "Dan Reis" } }, "isOnlineMeeting": join.is_some(),
            "onlineMeeting": join.as_ref().map(|j| json!({ "joinUrl": j })), "type": "singleInstance",
            "attendees": [{ "emailAddress": { "name": "Ana Souza" } }, { "emailAddress": { "name": "Bia Lima" } }, { "emailAddress": { "name": "Caio Prado" } }],
        });
        (id.to_string(), start.timestamp_millis(), end.timestamp_millis(), raw)
    };
    let events = [
        event("e1", "Weekly sync", -10, 30, Some(&weekly.id)),
        event("e2", "Release 2.4 go/no-go", 70, 30, Some(&release.id)),
        event("e3", "Focus time", 120, 90, None),
        event("e4", "1:1 Ana / Rafa", 24 * 60 - 120, 30, Some(&ana.id)),
    ];
    let day = 24 * 3600 * 1000;
    cache.put_events(now.timestamp_millis() - 2 * day, now.timestamp_millis() + 14 * day, &events)?;

    let names: serde_json::Map<String, Value> =
        [ME, ANA, BIA, CAIO, DAN].iter().map(|m| (m.to_string(), json!(name(m)))).collect();
    std::fs::write(root.join("cache/ttuyrmsh/profiles.json"), serde_json::to_vec(&names)?)?;

    let year = Utc::now().timestamp() + 365 * 24 * 3600;
    let session = json!({
        "tenant": "00000000-0000-0000-0000-000000000000", "refresh_token": "demo", "skype_token": "demo",
        "skype_expires_at": year, "chat_service": "https://amer.ng.msg.teams.microsoft.com", "region": "amer",
        "me": ME, "display_name": name(ME), "access_token": "demo", "access_expires_at": year,
        "middle_tier": "https://teams.microsoft.com/api/mt/amer",
    });
    std::fs::write(root.join("config/ttuyrmsh/session.json"), serde_json::to_vec_pretty(&session)?)?;
    println!("demo home in {}", root.display());
    Ok(())
}
