//! Your calendar, through Microsoft Graph (the token Teams' own login
//! gives has `Calendars.ReadWrite`): the events of a range, answering an
//! invitation, and new Teams meetings.

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use reqwest::Client;
use serde_json::{json, Value};

const GRAPH: &str = "https://graph.microsoft.com/v1.0";
/// What the agenda reads of an event.
const SELECT: &str = "id,subject,start,end,isAllDay,isCancelled,showAs,responseStatus,organizer,isOrganizer,location,onlineMeeting,isOnlineMeeting,isReminderOn,reminderMinutesBeforeStart,webLink,type,seriesMasterId,attendees,responseRequested,bodyPreview";

/// Your answer to an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Response {
    /// yours
    Organizer,
    Accepted,
    Tentative,
    Declined,
    /// not answered yet
    None,
}

impl Response {
    fn of(s: &str) -> Response {
        match s {
            "organizer" => Response::Organizer,
            "accepted" => Response::Accepted,
            "tentativelyAccepted" => Response::Tentative,
            "declined" => Response::Declined,
            _ => Response::None,
        }
    }

    /// The agenda's mark: ✓ ? ✗, or · while unanswered.
    pub fn mark(self) -> &'static str {
        match self {
            Response::Organizer | Response::Accepted => "✓",
            Response::Tentative => "?",
            Response::Declined => "✗",
            Response::None => "·",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Response::Organizer => "organizer",
            Response::Accepted => "accepted",
            Response::Tentative => "tentative",
            Response::Declined => "declined",
            Response::None => "not answered",
        }
    }
}

/// One event, as the agenda shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: String,
    pub subject: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub all_day: bool,
    pub cancelled: bool,
    /// "busy", "tentative", "free", "oof", "workingElsewhere"
    pub show_as: String,
    pub response: Response,
    pub organizer: String,
    pub location: String,
    pub join_url: Option<String>,
    /// the meeting's chat, from its join link
    pub chat: Option<String>,
    /// minutes before the start; `None` when off
    pub reminder: Option<i64>,
    pub web_link: Option<String>,
    pub attendees: usize,
    /// the attendees' names, as the invitation has them
    pub people: Vec<String>,
    /// each attendee: name, address, and their answer ("accepted",
    /// "tentativelyAccepted", "declined", "none"…)
    pub guests: Vec<Guest>,
    /// one occurrence of a series
    pub recurring: bool,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Guest {
    pub name: String,
    pub email: String,
    pub response: String,
}

impl Event {
    pub fn from_graph(v: &Value) -> Option<Event> {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let time = |k: &str| -> Option<DateTime<Utc>> {
            // asked in UTC ("Prefer: outlook.timezone"): no offset in the text
            let t = v[k]["dateTime"].as_str()?;
            let t = t.split('.').next()?;
            chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S").ok().map(|n| n.and_utc())
        };
        let join_url = v["onlineMeeting"]["joinUrl"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string);
        Some(Event {
            id: s("id"),
            subject: Some(s("subject")).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "(no title)".into()),
            start: time("start")?,
            end: time("end")?,
            all_day: v["isAllDay"].as_bool().unwrap_or(false),
            cancelled: v["isCancelled"].as_bool().unwrap_or(false),
            show_as: s("showAs"),
            response: if v["isOrganizer"].as_bool() == Some(true) {
                Response::Organizer
            } else {
                Response::of(v["responseStatus"]["response"].as_str().unwrap_or(""))
            },
            organizer: v["organizer"]["emailAddress"]["name"].as_str().unwrap_or("").to_string(),
            location: v["location"]["displayName"].as_str().unwrap_or("").to_string(),
            chat: join_url.as_deref().and_then(meeting_chat),
            join_url,
            reminder: if v["isReminderOn"].as_bool() == Some(true) { v["reminderMinutesBeforeStart"].as_i64() } else { None },
            web_link: v["webLink"].as_str().map(str::to_string),
            attendees: v["attendees"].as_array().map_or(0, Vec::len),
            people: v["attendees"].as_array().into_iter().flatten().filter_map(|a| a["emailAddress"]["name"].as_str()).filter(|n| !n.is_empty()).map(str::to_string).collect(),
            guests: v["attendees"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| Guest {
                    name: a["emailAddress"]["name"].as_str().unwrap_or("").to_string(),
                    email: a["emailAddress"]["address"].as_str().unwrap_or("").to_string(),
                    response: a["status"]["response"].as_str().unwrap_or("none").to_string(),
                })
                .collect(),
            recurring: matches!(v["type"].as_str(), Some("occurrence" | "exception" | "seriesMaster")),
            preview: s("bodyPreview"),
        })
    }

    /// The day it is on, here: an all-day event's own date (it has no
    /// time zone: midnight UTC would be the day before in Brazil).
    pub fn day(&self) -> chrono::NaiveDate {
        if self.all_day {
            self.start.date_naive()
        } else {
            self.start.with_timezone(&chrono::Local).date_naive()
        }
    }

    /// Whether it is on `day` (an all-day event of several days is on each).
    pub fn on(&self, day: chrono::NaiveDate) -> bool {
        if self.all_day {
            self.start.date_naive() <= day && day < self.end.date_naive().max(self.start.date_naive().succ_opt().unwrap_or(day))
        } else {
            self.day() == day
        }
    }

    /// Busy time: not cancelled, not declined, not "free".
    pub fn counts(&self) -> bool {
        !self.cancelled && self.response != Response::Declined && self.show_as != "free"
    }
}

/// The chat of a Teams meeting, from its join link
/// (`…/meetup-join/19%3ameeting_…%40thread.v2/0?context=…`).
pub fn meeting_chat(join_url: &str) -> Option<String> {
    let rest = join_url.split("/meetup-join/").nth(1)?;
    let id = rest.split('/').next()?;
    let id = url::form_urlencoded::parse(format!("i={id}").as_bytes()).next()?.1.into_owned();
    id.starts_with("19:").then_some(id)
}

/// The events of `[from, to)`, each with Graph's JSON (to keep in the
/// cache), by start. Recurring meetings come as their occurrences.
pub async fn events(http: &Client, token: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<(Event, Value)>> {
    let fmt = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut url = format!(
        "{GRAPH}/me/calendarView?startDateTime={}&endDateTime={}&$select={SELECT}&$orderby=start/dateTime&$top=100",
        fmt(from),
        fmt(to)
    );
    let mut out = Vec::new();
    for _ in 0..20 {
        let resp = http
            .get(&url)
            .bearer_auth(token)
            .header("Prefer", "outlook.timezone=\"UTC\"")
            .send()
            .await
            .context("reading the calendar")?;
        let status = resp.status();
        let v: Value = resp.json().await.context("reading the calendar")?;
        if !status.is_success() {
            bail!("calendar: {status} {}", v["error"]["message"].as_str().unwrap_or(""));
        }
        for raw in v["value"].as_array().into_iter().flatten() {
            if let Some(e) = Event::from_graph(raw) {
                out.push((e, raw.clone()));
            }
        }
        match v["@odata.nextLink"].as_str() {
            Some(next) if next.starts_with(GRAPH) => url = next.to_string(),
            _ => break,
        }
    }
    Ok(out)
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Graph's path for an answer.
fn respond_path(id: &str, r: Response) -> Result<String> {
    let verb = match r {
        Response::Accepted => "accept",
        Response::Tentative => "tentativelyAccept",
        Response::Declined => "decline",
        _ => bail!("not an answer"),
    };
    Ok(format!("{GRAPH}/me/events/{}/{verb}", enc(id)))
}

fn respond_body(comment: Option<&str>) -> Value {
    match comment.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => json!({ "comment": c, "sendResponse": true }),
        None => json!({ "sendResponse": true }),
    }
}

/// Accepts, tentatively accepts or declines an invitation; the organizer
/// is told (with the comment, when there is one).
pub async fn respond(http: &Client, token: &str, id: &str, r: Response, comment: Option<&str>) -> Result<()> {
    let resp = http.post(respond_path(id, r)?).bearer_auth(token).json(&respond_body(comment)).send().await.context("answering")?;
    if !resp.status().is_success() {
        let status = resp.status();
        let v: Value = resp.json().await.unwrap_or_default();
        bail!("answering: {status} {}", v["error"]["message"].as_str().unwrap_or(""));
    }
    Ok(())
}

/// A new Teams meeting: the body Graph wants (times in UTC, a Teams link).
fn meeting_body(subject: &str, start: DateTime<Utc>, minutes: i64, attendees: &[String]) -> Value {
    let t = |d: DateTime<Utc>| json!({ "dateTime": d.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": "UTC" });
    json!({
        "subject": subject,
        "start": t(start),
        "end": t(start + Duration::minutes(minutes)),
        "attendees": attendees.iter().map(|a| json!({ "emailAddress": { "address": a }, "type": "required" })).collect::<Vec<_>>(),
        "isOnlineMeeting": true,
        "onlineMeetingProvider": "teamsForBusiness",
    })
}

/// Makes a Teams meeting in your calendar; the attendees (e-mail
/// addresses) get the invitation.
pub async fn create_meeting(http: &Client, token: &str, subject: &str, start: DateTime<Utc>, minutes: i64, attendees: &[String]) -> Result<(Event, Value)> {
    let resp = http
        .post(format!("{GRAPH}/me/events"))
        .bearer_auth(token)
        .header("Prefer", "outlook.timezone=\"UTC\"")
        .json(&meeting_body(subject, start, minutes, attendees))
        .send()
        .await
        .context("making the meeting")?;
    let status = resp.status();
    let v: Value = resp.json().await.context("making the meeting")?;
    if !status.is_success() {
        bail!("making the meeting: {status} {}", v["error"]["message"].as_str().unwrap_or(""));
    }
    let e = Event::from_graph(&v).ok_or_else(|| anyhow!("the new meeting came back unreadable"))?;
    Ok((e, v))
}

/// Deletes an event of yours (a meeting you organize is cancelled for
/// everyone in it).
pub async fn delete(http: &Client, token: &str, id: &str) -> Result<()> {
    let resp = http.delete(format!("{GRAPH}/me/events/{}", enc(id))).bearer_auth(token).send().await.context("deleting")?;
    if !resp.status().is_success() {
        bail!("deleting the event: {}", resp.status());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> Value {
        json!({
            "id": "AAMk1", "subject": "Daily",
            "start": { "dateTime": "2026-12-15T13:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-15T13:15:00.0000000", "timeZone": "UTC" },
            "isAllDay": false, "isCancelled": false, "showAs": "busy", "isOrganizer": false,
            "responseStatus": { "response": "tentativelyAccepted" },
            "organizer": { "emailAddress": { "name": "Ana", "address": "ana@example.com" } },
            "location": { "displayName": "Microsoft Teams Meeting" },
            "onlineMeeting": { "joinUrl": "https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0?context=%7b%7d" },
            "isReminderOn": true, "reminderMinutesBeforeStart": 15,
            "attendees": [{}, {}], "bodyPreview": "pauta",
        })
    }

    #[test]
    fn an_event_as_graph_sends_it() {
        let e = Event::from_graph(&graph()).unwrap();
        assert_eq!(e.start.to_rfc3339(), "2026-12-15T13:00:00+00:00");
        assert_eq!((e.end - e.start).num_minutes(), 15);
        assert_eq!((e.response, e.response.mark(), e.reminder, e.attendees), (Response::Tentative, "?", Some(15), 2));
        assert_eq!(e.chat.as_deref(), Some("19:meeting_abc@thread.v2"));
        assert!(e.counts());
        let mut v = graph();
        v["isOrganizer"] = json!(true);
        v["isReminderOn"] = json!(false);
        let e = Event::from_graph(&v).unwrap();
        assert_eq!((e.response, e.reminder), (Response::Organizer, None));
        v["responseStatus"]["response"] = json!("declined");
        v["isOrganizer"] = json!(false);
        assert!(!Event::from_graph(&v).unwrap().counts());
    }

    #[test]
    fn answers_and_new_meetings_as_graph_wants_them() {
        assert_eq!(respond_path("A/B=", Response::Tentative).unwrap(), "https://graph.microsoft.com/v1.0/me/events/A%2FB%3D/tentativelyAccept");
        assert!(respond_path("x", Response::None).is_err());
        assert_eq!(respond_body(Some(" vou atrasar ")), json!({ "comment": "vou atrasar", "sendResponse": true }));
        assert_eq!(respond_body(Some("")), json!({ "sendResponse": true }));
        let start = DateTime::parse_from_rfc3339("2026-12-15T13:00:00Z").unwrap().with_timezone(&Utc);
        let b = meeting_body("Review", start, 30, &["bia@example.com".into()]);
        assert_eq!(b["end"], json!({ "dateTime": "2026-12-15T13:30:00", "timeZone": "UTC" }));
        assert_eq!(b["attendees"][0]["emailAddress"]["address"], "bia@example.com");
        assert_eq!((b["isOnlineMeeting"].as_bool(), b["onlineMeetingProvider"].as_str()), (Some(true), Some("teamsForBusiness")));
    }
}
