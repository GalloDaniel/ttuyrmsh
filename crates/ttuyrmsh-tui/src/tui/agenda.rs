//! 📅 The agenda: your calendar as one continuous list (days, free time
//! condensed, the "now" line), on the right when the terminal is wide, a
//! one-line strip above the conversation when it is narrow. Events come
//! from the cache at once and from Graph after; only the loaded days are
//! in memory.

use super::*;
use chrono::{Datelike, Local, NaiveDate, Utc};
use std::time::Instant;
use ttuyrmsh_core::calendar::{self, Event, Response};

/// From this terminal width the agenda is a pane; below, a strip.
pub(super) const WIDE: u16 = 130;
pub(super) const PANE_WIDTH: u16 = 36;
/// Days loaded around today at first; scrolling past them loads more.
const BEFORE: i64 = 1;
const AHEAD: i64 = 14;
/// Graph is asked again after this long.
const REFRESH: Duration = Duration::from_secs(300);
/// Free time shorter than this is not a line.
const GAP_MIN: i64 = 30;

#[derive(Default)]
pub(super) struct Agenda {
    events: Vec<Event>,
    /// the loaded days, `[from, to)`
    range: Option<(NaiveDate, NaiveDate)>,
    /// the selected event's id
    sel: Option<String>,
    /// F3 hides it
    pub(super) hidden: bool,
    pub(super) area: Rect,
    hits: Vec<(u16, String)>,
    /// the selected event's buttons: where, and what each does
    buttons: Vec<(Rect, Button)>,
    /// an answer or a deletion waiting for the same key again
    armed: Option<(String, Act)>,
    /// a message to go with an answer, being typed
    comment: Option<(String, Response, String)>,
    form: Option<NewMeeting>,
    fetched: Option<Instant>,
    loading: bool,
    /// events already reminded of
    reminded: HashSet<String>,
}

/// A button under the selected event.
#[derive(Clone, Copy, PartialEq)]
enum Button {
    Answer(Response),
    Join,
    More,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Answer(Response),
    Delete,
}

/// `n`: a new Teams meeting, field by field.
struct NewMeeting {
    field: usize,
    values: [String; 4],
}

const FIELDS: [&str; 4] = ["Title", "When", "Minutes", "With"];

enum Row {
    Day(NaiveDate),
    Now,
    Free(i64),
    Event(usize),
}

impl App {
    /// The agenda from the cache, then from Graph.
    pub(super) fn start_agenda(&mut self) {
        let today = Local::now().date_naive();
        let (from, to) = (today - chrono::Duration::days(BEFORE), today + chrono::Duration::days(AHEAD));
        if let Some(cache) = &self.backend.cache {
            if let Ok(raws) = cache.events(day_ms(from), day_ms(to)) {
                self.agenda.events = raws.iter().filter_map(Event::from_graph).collect();
                self.agenda.range = Some((from, to));
            }
        }
        self.load_agenda(from, to);
    }

    pub(super) fn load_agenda(&mut self, from: NaiveDate, to: NaiveDate) {
        if self.agenda.loading {
            return;
        }
        self.agenda.loading = true;
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async {
                let token = {
                    let mut s = b.session.lock().await;
                    s.ensure_fresh(&b.http).await?;
                    s.token_for(&b.http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?
                };
                let found = calendar::events(&b.http, &token, day_utc(from), day_utc(to)).await?;
                if let Some(cache) = &b.cache {
                    let rows: Vec<_> = found.iter().map(|(e, raw)| (e.id.clone(), e.start.timestamp_millis(), e.end.timestamp_millis(), raw.clone())).collect();
                    let _ = cache.put_events(day_ms(from), day_ms(to), &rows);
                }
                Ok(found.into_iter().map(|(e, _)| e).collect())
            }
            .await;
            let _ = tx.send(Msg::Agenda(from, to, res));
        });
    }

    pub(super) fn agenda_loaded(&mut self, from: NaiveDate, to: NaiveDate, res: Result<Vec<Event>>) {
        self.agenda.loading = false;
        self.agenda.fetched = Some(Instant::now());
        match res {
            Ok(found) => {
                let (f0, t0) = self.agenda.range.unwrap_or((from, to));
                // the new days replace what was there for them
                self.agenda.events.retain(|e| !(e.day() >= from && e.day() < to));
                self.agenda.events.extend(found);
                self.agenda.events.sort_by_key(|e| (e.day(), !e.all_day, e.start));
                self.agenda.events.dedup_by(|a, b| a.id == b.id);
                self.agenda.range = Some((f0.min(from), t0.max(to)));
            }
            Err(e) => self.status = format!("calendar: {e:#}"),
        }
    }

    /// Every sync tick: reminders, and Graph again now and then.
    pub(super) fn agenda_tick(&mut self) {
        let now = Utc::now();
        for e in &self.agenda.events {
            let Some(min) = e.reminder else { continue };
            if !e.counts() || e.all_day || now < e.start - chrono::Duration::minutes(min) || now >= e.start || !self.agenda.reminded.insert(e.id.clone()) {
                continue;
            }
            let left = (e.start - now).num_minutes().max(0) + 1;
            let join = if e.join_url.is_some() { " · Alt+J join" } else { "" };
            self.status = format!("📅 {} in {left} min{join}", fit(&e.subject, 50).trim_end());
            if self.notify {
                desktop_notify(&format!("📅 {}", e.subject), "", &format!("in {left} min{join}"));
            }
        }
        if self.agenda.fetched.is_some_and(|t| t.elapsed() >= REFRESH) {
            if let Some((from, to)) = self.agenda.range {
                self.load_agenda(from.max(Local::now().date_naive() - chrono::Duration::days(BEFORE)), to);
            }
        }
    }

    /// The meeting under way or starting within 15 minutes, for Alt+J.
    pub(super) fn meeting_to_join(&self) -> Option<&Event> {
        let now = Utc::now();
        self.agenda
            .events
            .iter()
            .filter(|e| e.join_url.is_some() && e.counts() && !e.all_day)
            .filter(|e| e.end > now && e.start - chrono::Duration::minutes(15) <= now)
            .min_by_key(|e| e.start)
    }

    pub(super) fn join_meeting(&mut self, e: &Event) {
        let Some(url) = e.join_url.clone() else {
            self.status = "this event has no Teams link".into();
            return;
        };
        let subject = e.subject.clone();
        self.status = format!("joining {}…", fit(&subject, 40).trim_end());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let status = match browser::open_app(&url) {
                Ok(true) => format!("opened {subject} in the ttuyrmsh browser window"),
                _ => {
                    open_url(&url);
                    format!("opened {subject} in your default browser")
                }
            };
            let _ = tx.send(Msg::Status(status));
        });
    }

    fn agenda_rows(&self) -> Vec<Row> {
        let Some((from, to)) = self.agenda.range else { return Vec::new() };
        let now = Utc::now();
        let today = Local::now().date_naive();
        let mut rows = Vec::new();
        let mut d = from;
        while d < to {
            rows.push(Row::Day(d));
            let mut busy_until: Option<chrono::DateTime<Utc>> = None;
            let mut now_done = d != today;
            for (i, e) in self.agenda.events.iter().enumerate().filter(|(_, e)| e.on(d)) {
                if !e.all_day {
                    if !now_done && e.start > now {
                        rows.push(Row::Now);
                        now_done = true;
                        busy_until = busy_until.map(|b| b.max(now)).or(Some(now));
                    }
                    if let Some(b) = busy_until {
                        let gap = (e.start - b).num_minutes();
                        if gap >= GAP_MIN {
                            rows.push(Row::Free(gap));
                        }
                    }
                    if e.counts() {
                        busy_until = Some(busy_until.map_or(e.end, |b| b.max(e.end)));
                    }
                }
                rows.push(Row::Event(i));
            }
            if !now_done {
                rows.push(Row::Now);
            }
            d = d.succ_opt().unwrap_or(to);
        }
        rows
    }

    /// The selected event, else the meeting under way or next (an all-day
    /// one only when nothing with a time is left).
    fn agenda_sel(&self) -> Option<usize> {
        let by_id = self.agenda.sel.as_ref().and_then(|id| self.agenda.events.iter().position(|e| &e.id == id));
        by_id.or_else(|| {
            let now = Utc::now();
            let today = Local::now().date_naive();
            let timed = |e: &Event| !e.all_day && e.end > now;
            self.agenda
                .events
                .iter()
                .enumerate()
                .filter(|(_, e)| timed(e))
                .min_by_key(|(_, e)| (!e.counts(), e.start))
                .map(|(i, _)| i)
                .or_else(|| self.agenda.events.iter().position(|e| e.all_day && e.on(today)))
        })
    }

    fn agenda_move(&mut self, delta: isize) {
        // an all-day event of several days once, where it first shows
        let mut seen = HashSet::new();
        let order: Vec<usize> = self.agenda_rows().iter().filter_map(|r| if let Row::Event(i) = r { Some(*i) } else { None }).filter(|i| seen.insert(*i)).collect();
        if order.is_empty() {
            return;
        }
        let at = self.agenda_sel().and_then(|i| order.iter().position(|&j| j == i)).unwrap_or(0);
        let next = (at as isize + delta).clamp(0, order.len() as isize - 1) as usize;
        self.agenda.sel = Some(self.agenda.events[order[next]].id.clone());
        self.agenda.armed = None;
        // near the loaded edge: a week more
        if let Some((from, to)) = self.agenda.range {
            if next + 3 >= order.len() {
                self.load_agenda(to, to + chrono::Duration::days(7));
            } else if next < 2 && delta < 0 {
                self.load_agenda(from - chrono::Duration::days(7), from);
            }
        }
    }

    pub(super) fn focus_agenda(&mut self) {
        self.agenda.hidden = false;
        self.focus = Focus::Agenda;
    }

    pub(super) fn key_agenda(&mut self, k: KeyEvent) {
        if self.agenda.form.is_some() {
            return self.key_new_meeting(k);
        }
        if let Some((id, r, mut text)) = self.agenda.comment.take() {
            match k.code {
                KeyCode::Enter => return self.answer(&id, r, Some(text)),
                KeyCode::Esc => return,
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c) => text.push(c),
                _ => {}
            }
            self.agenda.comment = Some((id, r, text));
            return;
        }
        let sel = self.agenda_sel().map(|i| self.agenda.events[i].clone());
        let armed = self.agenda.armed.take();
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.agenda_move(-1),
            KeyCode::Down => self.agenda_move(1),
            KeyCode::PageUp => self.agenda_move(-8),
            KeyCode::PageDown => self.agenda_move(8),
            KeyCode::Home => self.agenda.sel = None,
            KeyCode::Esc | KeyCode::Tab => self.focus = Focus::List,
            KeyCode::Char('r') => {
                self.status = "reloading the calendar…".into();
                if let Some((from, to)) = self.agenda.range {
                    self.load_agenda(from, to);
                }
            }
            KeyCode::Char('n') => {
                let start = next_half_hour(Local::now());
                let with = String::new();
                self.agenda.form = Some(NewMeeting { field: 0, values: [String::new(), start.format("%d/%m %H:%M").to_string(), "30".into(), with] });
            }
            _ => {
                let Some(e) = sel else { return };
                match k.code {
                    KeyCode::Enter => self.open_event_chat(&e),
                    KeyCode::Char('m') => self.open_selected_event_menu(),
                    KeyCode::Char('j') => self.join_meeting(&e),
                    KeyCode::Char(c @ ('a' | 't' | 'd' | 'A' | 'T' | 'D')) => {
                        if e.response == Response::Organizer {
                            self.status = "it is your meeting".into();
                            return;
                        }
                        let r = match c.to_ascii_lowercase() {
                            'a' => Response::Accepted,
                            't' => Response::Tentative,
                            _ => Response::Declined,
                        };
                        if c.is_uppercase() {
                            self.agenda.comment = Some((e.id.clone(), r, String::new()));
                        } else if armed == Some((e.id.clone(), Act::Answer(r))) {
                            self.answer(&e.id, r, None);
                        } else {
                            self.agenda.armed = Some((e.id.clone(), Act::Answer(r)));
                            let who = if e.organizer.is_empty() { "the organizer".to_string() } else { e.organizer.clone() };
                            self.status = format!("{c} again: {} ({who} is told) · {} to add a message", r.as_str(), c.to_ascii_uppercase());
                        }
                    }
                    KeyCode::Delete | KeyCode::Char('x') if e.response == Response::Organizer => {
                        if armed == Some((e.id.clone(), Act::Delete)) {
                            self.delete_event(&e);
                        } else {
                            self.agenda.armed = Some((e.id.clone(), Act::Delete));
                            self.status = if e.attendees > 0 {
                                format!("again: cancel {} for its {} people", fit(&e.subject, 30).trim_end(), e.attendees)
                            } else {
                                format!("again: delete {}", fit(&e.subject, 30).trim_end())
                            };
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn event(&self, id: &str) -> Option<Event> {
        self.agenda.events.iter().find(|e| e.id == id).cloned()
    }

    /// The event menu's choices (see `chatmenu.rs`).
    pub(super) fn event_act(&mut self, act: chatmenu::ChatAct) {
        use chatmenu::ChatAct as A;
        let id = match &act {
            A::EventJoin(id) | A::EventChat(id) | A::EventAnswer(id, _) | A::EventAnswerText(id, _) | A::EventWeb(id) | A::EventDelete(id) => id.clone(),
            _ => return,
        };
        let Some(e) = self.event(&id) else { return };
        match act {
            A::EventJoin(_) => self.join_meeting(&e),
            A::EventChat(_) => self.open_event_chat(&e),
            A::EventAnswer(_, r) => self.answer(&id, r, None),
            A::EventAnswerText(_, r) => {
                self.focus_agenda();
                self.agenda.comment = Some((id, r, String::new()));
            }
            A::EventWeb(_) => {
                if let Some(link) = &e.web_link {
                    open_url(link);
                }
            }
            A::EventDelete(_) => self.delete_event(&e),
            _ => {}
        }
    }

    /// The selected event's menu, by its row (the `m` key).
    fn open_selected_event_menu(&mut self) {
        let Some(id) = self.agenda.sel.clone() else { return };
        let y = self.agenda.hits.iter().find(|(_, i)| *i == id).map_or(self.agenda.area.y + 2, |(y, _)| *y + 1);
        let x = self.agenda.area.x.saturating_sub(10);
        self.open_event_menu(id, x, y);
    }

    /// A right-click on the agenda: that event, picked, and its menu.
    pub(super) fn right_click_agenda(&mut self, x: u16, y: u16) {
        self.focus = Focus::Agenda;
        if let Some((_, id)) = self.agenda.hits.iter().find(|(row, _)| *row == y).cloned() {
            self.agenda.sel = Some(id.clone());
            self.open_event_menu(id, x.saturating_sub(20), y + 1);
        }
    }

    fn open_event_chat(&mut self, e: &Event) {
        match e.chat.clone().filter(|c| self.conv(c).is_some()) {
            Some(c) => {
                self.select_id(Some(&c));
                self.open_conv(&c);
            }
            None => match e.web_link.clone() {
                Some(link) => {
                    open_url(&link);
                    self.status = "no chat for it here: opened it in Outlook".into();
                }
                None => self.status = "this event has no chat".into(),
            },
        }
    }

    fn answer(&mut self, id: &str, r: Response, comment: Option<String>) {
        // shown at once; the calendar read again says how it went
        if let Some(e) = self.agenda.events.iter_mut().find(|e| e.id == id) {
            e.response = r;
        }
        self.status = format!("{}…", r.as_str());
        let (b, tx, id) = (self.backend.clone(), self.tx.clone(), id.to_string());
        let range = self.agenda.range;
        tokio::spawn(async move {
            let res = async {
                let token = b.session.lock().await.token_for(&b.http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?;
                calendar::respond(&b.http, &token, &id, r, comment.as_deref()).await
            }
            .await;
            let _ = tx.send(Msg::Status(match res {
                Ok(()) => format!("{}: the organizer is told", r.as_str()),
                Err(e) => format!("could not answer: {e:#}"),
            }));
            if let Some((from, to)) = range {
                let _ = tx.send(Msg::AgendaReload(from, to));
            }
        });
    }

    fn delete_event(&mut self, e: &Event) {
        self.agenda.events.retain(|x| x.id != e.id);
        let (b, tx, id) = (self.backend.clone(), self.tx.clone(), e.id.clone());
        let range = self.agenda.range;
        tokio::spawn(async move {
            let res = async {
                let token = b.session.lock().await.token_for(&b.http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?;
                calendar::delete(&b.http, &token, &id).await
            }
            .await;
            let _ = tx.send(Msg::Status(match res {
                Ok(()) => "deleted".into(),
                Err(e) => format!("could not delete: {e:#}"),
            }));
            if let Some((from, to)) = range {
                let _ = tx.send(Msg::AgendaReload(from, to));
            }
        });
    }

    fn key_new_meeting(&mut self, k: KeyEvent) {
        let Some(f) = self.agenda.form.as_mut() else { return };
        match k.code {
            KeyCode::Esc => self.agenda.form = None,
            KeyCode::Up | KeyCode::BackTab => f.field = f.field.saturating_sub(1),
            KeyCode::Down | KeyCode::Tab => f.field = (f.field + 1).min(FIELDS.len() - 1),
            KeyCode::Enter if f.field + 1 < FIELDS.len() => f.field += 1,
            KeyCode::Enter => self.create_meeting(),
            KeyCode::Backspace => {
                f.values[f.field].pop();
            }
            KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => f.values[f.field].clear(),
            KeyCode::Char(c) => f.values[f.field].push(c),
            _ => {}
        }
    }

    fn create_meeting(&mut self) {
        let Some(f) = self.agenda.form.as_ref() else { return };
        let [title, when, minutes, with] = f.values.clone();
        if title.trim().is_empty() {
            self.status = "the meeting needs a title".into();
            return;
        }
        let Some(start) = parse_when(&when, Local::now()) else {
            self.status = "When: like 15/12 14:00, tomorrow 9:30 or 14:00".into();
            return;
        };
        let Some(minutes) = minutes.trim().parse::<i64>().ok().filter(|m| (5..=24 * 60).contains(m)) else {
            self.status = "Minutes: from 5 to 1440".into();
            return;
        };
        let mut emails: Vec<String> = with.split([',', ' ', ';']).map(str::trim).filter(|w| w.contains('@')).map(str::to_string).collect();
        // "chat": the open chat's people
        let members: Vec<String> = if with.split([',', ' ', ';']).any(|w| w.trim().eq_ignore_ascii_case("chat")) {
            self.open.as_ref().and_then(|c| self.info.get(c)).map(|i| i.thread.members.iter().filter(|m| **m != self.me).cloned().collect()).unwrap_or_default()
        } else {
            Vec::new()
        };
        self.agenda.form = None;
        self.status = "making the meeting…".into();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        let range = self.agenda.range;
        tokio::spawn(async move {
            let res = async {
                let mut s = b.session.lock().await;
                s.ensure_fresh(&b.http).await?;
                if !members.is_empty() {
                    let profiles = fetch_short_profiles(&b.http, &s, &members).await?;
                    emails.extend(profiles.into_iter().filter_map(|p| p.email));
                }
                let token = s.token_for(&b.http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?;
                drop(s);
                calendar::create_meeting(&b.http, &token, title.trim(), start.with_timezone(&Utc), minutes, &emails).await
            }
            .await;
            let _ = tx.send(Msg::Status(match res {
                Ok((e, _)) if e.attendees > 0 => format!("made {}: {} people invited", e.subject, e.attendees),
                Ok((e, _)) => format!("made {}", e.subject),
                Err(e) => format!("could not make the meeting: {e:#}"),
            }));
            if let Some((from, to)) = range {
                let _ = tx.send(Msg::AgendaReload(from, to));
            }
        });
    }

    pub(super) fn click_agenda(&mut self, x: u16, y: u16) {
        self.focus = Focus::Agenda;
        // the selected event's buttons
        if let Some((r, b)) = self.agenda.buttons.iter().find(|(r, _)| r.y == y && x >= r.x && x < r.right()).copied() {
            let Some(e) = self.agenda.sel.as_deref().and_then(|id| self.event(id)) else { return };
            return match b {
                Button::Answer(resp) => self.answer(&e.id, resp, None),
                Button::Join => self.join_meeting(&e),
                Button::More => self.open_event_menu(e.id.clone(), r.x.saturating_sub(20), y + 1),
            };
        }
        if let Some((_, id)) = self.agenda.hits.iter().find(|(row, _)| *row == y) {
            let id = id.clone();
            if self.agenda.sel.as_ref() == Some(&id) {
                if let Some(e) = self.agenda.events.iter().find(|e| e.id == id).cloned() {
                    self.open_event_chat(&e);
                }
            } else {
                self.agenda.sel = Some(id);
            }
        }
    }

    pub(super) fn scroll_agenda(&mut self, up: bool) {
        self.agenda_move(if up { -3 } else { 3 });
    }

    /// The pane: day by day, free time condensed, the "now" line.
    pub(super) fn draw_agenda(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Agenda;
        let title = if self.agenda.loading && self.agenda.events.is_empty() { " 📅 Agenda · loading… " } else { " 📅 Agenda " };
        let block = Block::bordered().title(title).border_style(self.border(focused));
        let inner = block.inner(area);
        f.render_widget(Clear, area);
        f.render_widget(block, area);
        self.agenda.area = area;
        self.agenda.hits.clear();
        self.agenda.buttons.clear();
        let width = inner.width as usize;
        let dim = Style::new().fg(Color::Rgb(130, 130, 140));
        let now = Utc::now();
        let today = Local::now().date_naive();
        let sel = self.agenda_sel();
        let mut lines: Vec<(Line, Option<String>)> = Vec::new();
        // the buttons' line, and each button's columns
        let mut button_row: Option<(usize, Vec<(u16, u16, Button)>)> = None;
        let mut sel_line = None;
        for r in self.agenda_rows() {
            match r {
                Row::Day(d) => {
                    let label = match (d - today).num_days() {
                        0 => format!("Today · {}", d.format("%a %d/%m")),
                        1 => format!("Tomorrow · {}", d.format("%a %d/%m")),
                        -1 => format!("Yesterday · {}", d.format("%a %d/%m")),
                        _ => d.format("%a %d/%m").to_string(),
                    };
                    let st = Style::new().fg(if d.weekday().number_from_monday() >= 6 { Color::Rgb(150, 150, 160) } else { Color::Rgb(150, 190, 230) }).add_modifier(Modifier::BOLD);
                    lines.push((Line::styled(fit(&format!(" {label}"), width), st), None));
                }
                Row::Now => {
                    let label = format!(" now {} ", Local::now().format("%H:%M"));
                    let rule = "─".repeat(width.saturating_sub(width_of(&label) + 1));
                    lines.push((Line::styled(format!("─{label}{rule}"), Style::new().fg(Color::Rgb(230, 100, 100))), None));
                }
                Row::Free(min) => {
                    let h = if min >= 60 { format!("{}h{:02}", min / 60, min % 60).replace("h00", "h") } else { format!("{min} min") };
                    lines.push((Line::styled(format!("        · free {h}"), dim), None));
                }
                Row::Event(i) => {
                    let e = &self.agenda.events[i];
                    // an event of several days is selected where it first shows
                    let on = Some(i) == sel && sel_line.is_none();
                    if on {
                        sel_line = Some(lines.len());
                    }
                    let live = !e.all_day && e.start <= now && e.end > now;
                    let past = if e.all_day { e.end.date_naive() <= today } else { e.end <= now };
                    let time = if e.all_day { "all day".to_string() } else { e.start.with_timezone(&Local).format("%H:%M").to_string() };
                    let mut st = if past || e.response == Response::Declined || e.cancelled { dim } else { Style::new() };
                    if e.cancelled {
                        st = st.add_modifier(Modifier::CROSSED_OUT);
                    }
                    if on && focused {
                        st = st.bg(Color::Rgb(45, 50, 70)).add_modifier(Modifier::BOLD);
                    }
                    let mark_color = match e.response {
                        Response::Tentative => Color::Rgb(230, 200, 90),
                        Response::None => Color::Rgb(150, 150, 150),
                        Response::Declined => Color::Rgb(200, 100, 100),
                        _ => Color::Rgb(110, 190, 120),
                    };
                    let lead = if live { "▶" } else { " " };
                    let head = format!("{lead}{time:>7} ");
                    // your tags on it (or on who comes) at the end, highlighted
                    let tags: String = self.event_tags(e).iter().map(|t| format!(" #{t}")).collect();
                    let tags = fit(&tags, width.saturating_sub(width_of(&head) + 12) / 2).trim_end().to_string();
                    let room = width.saturating_sub(width_of(&head) + 2 + width_of(&tags));
                    let subject = if tags.is_empty() { fit(&e.subject, room) } else { fit(&e.subject, room).trim_end().to_string() };
                    lines.push((
                        Line::from(vec![
                            Span::styled(head, if live { st.fg(Color::Rgb(110, 200, 120)) } else { st }),
                            Span::styled(format!("{} ", e.response.mark()), st.fg(mark_color)),
                            Span::styled(subject, if tags.is_empty() { st } else { st.add_modifier(Modifier::BOLD) }),
                            Span::styled(tags, st.fg(Color::Rgb(120, 180, 230))),
                        ]),
                        Some(e.id.clone()),
                    ));
                    // the selected one: how long, who and where
                    if on {
                        let mins = (e.end - e.start).num_minutes();
                        let len = if e.all_day { String::new() } else if mins >= 60 { format!("{}h{:02}", mins / 60, mins % 60).replace("h00", "h") } else { format!("{mins} min") };
                        let who = if e.response == Response::Organizer { "yours".to_string() } else { e.organizer.clone() };
                        let place = if e.join_url.is_some() { "Teams".to_string() } else { e.location.clone() };
                        let detail: Vec<String> = [len, who, place].into_iter().filter(|s| !s.is_empty()).collect();
                        lines.push((Line::styled(fit(&format!("          {}", detail.join(" · ")), width), dim), Some(e.id.clone())));
                        // what can be done, as buttons (the keys as well)
                        if focused {
                            let mut spans = vec![Span::raw("  ")];
                            let mut at = 2u16;
                            let mut cols = Vec::new();
                            let mut add = |label: String, key: &str, b: Button, spans: &mut Vec<Span<'static>>| {
                                let w = (width_of(key) + width_of(&label) + 2) as u16;
                                if (at + w) as usize > width {
                                    return;
                                }
                                spans.push(Span::styled(format!(" {key}"), bubbles::BUTTON_KEY));
                                spans.push(Span::styled(format!("{label} "), bubbles::BUTTON_LABEL));
                                spans.push(Span::raw(" "));
                                cols.push((at, at + w, b));
                                at += w + 1;
                            };
                            if e.response != Response::Organizer && !e.cancelled && !past {
                                for (r, mark, key) in [(Response::Accepted, "✓", "a"), (Response::Tentative, "?", "t"), (Response::Declined, "✗", "d")] {
                                    let label = if e.response == r { format!("{mark}•") } else { mark.to_string() };
                                    add(label, key, Button::Answer(r), &mut spans);
                                }
                            }
                            if e.join_url.is_some() && !e.cancelled && !past {
                                add(" join".into(), "j", Button::Join, &mut spans);
                            }
                            add("⋯".into(), "m", Button::More, &mut spans);
                            button_row = Some((lines.len(), cols));
                            lines.push((Line::from(spans), Some(e.id.clone())));
                        }
                    }
                }
            }
        }
        // what is being typed, at the bottom
        let mut bottom: Vec<Line> = Vec::new();
        if let Some((_, r, text)) = &self.agenda.comment {
            bottom.push(Line::styled(fit(&format!(" {} with a message:", r.as_str()), width), dim));
            bottom.push(Line::from(vec![Span::raw(format!(" {text}")), Span::styled("▏", Style::new().fg(Color::White))]));
            bottom.push(Line::styled(" Enter send · Esc", dim));
        }
        if let Some(form) = &self.agenda.form {
            bottom.push(Line::styled(" New Teams meeting", Style::new().add_modifier(Modifier::BOLD)));
            for (n, name) in FIELDS.iter().enumerate() {
                let on = n == form.field;
                let mut spans = vec![Span::styled(format!(" {name:<8}"), dim), Span::raw(fit(&form.values[n], width.saturating_sub(10)).trim_end().to_string())];
                if on {
                    spans.push(Span::styled("▏", Style::new().fg(Color::White)));
                }
                bottom.push(Line::from(spans));
            }
            let help = match form.field {
                1 => " 15/12 14:00 · tomorrow 9:30 · 14:00",
                3 => " e-mails, or chat (its people)",
                _ => " Enter next · Esc",
            };
            bottom.push(Line::styled(help, dim));
            bottom.push(Line::styled(" Enter on With makes it", dim));
        }
        let height = (inner.height as usize).saturating_sub(bottom.len());
        // the selection in view, a third from the top
        let skip = sel_line.unwrap_or(0).saturating_sub(height / 3).min(lines.len().saturating_sub(height));
        let mut out: Vec<Line> = Vec::new();
        for (k, (line, id)) in lines.into_iter().skip(skip).take(height).enumerate() {
            if let Some((row, cols)) = &button_row {
                if *row == k + skip {
                    for (a, b, btn) in cols {
                        self.agenda.buttons.push((Rect::new(inner.x + a, inner.y + k as u16, b - a, 1), *btn));
                    }
                }
            }
            if let Some(id) = id {
                self.agenda.hits.push((inner.y + k as u16, id));
            }
            out.push(line);
        }
        while out.len() < height {
            out.push(Line::from(""));
        }
        out.extend(bottom);
        f.render_widget(Paragraph::new(out), inner);
    }

    /// The narrow terminal's strip: what is under way or next, then after.
    pub(super) fn agenda_strip(&self) -> Option<Line<'static>> {
        let now = Utc::now();
        let next: Vec<&Event> = self
            .agenda
            .events
            .iter()
            .filter(|e| !e.all_day && e.counts() && e.end > now && e.start < now + chrono::Duration::hours(12))
            .take(2)
            .collect();
        let first = next.first()?;
        let at = |e: &Event| e.start.with_timezone(&Local).format("%H:%M").to_string();
        let when = if first.start <= now {
            "now".to_string()
        } else {
            let m = (first.start - now).num_minutes() + 1;
            if m < 60 { format!("in {m} min") } else { format!("in {}h{:02}", m / 60, m % 60) }
        };
        let mut spans = vec![
            Span::styled(" ▶ ", Style::new().fg(Color::Rgb(110, 200, 120))),
            Span::styled(format!("{} {} ", at(first), first.subject), Style::new().add_modifier(Modifier::BOLD)),
            Span::styled(format!("({when})"), Style::new().fg(Color::Rgb(150, 190, 230))),
        ];
        if let Some(then) = next.get(1) {
            spans.push(Span::styled(format!(" · then {} {}", at(then), then.subject), Style::new().fg(Color::Rgb(130, 130, 140))));
        }
        Some(Line::from(spans))
    }
}

/// Midnight of `d` here, in UTC.
fn day_utc(d: NaiveDate) -> chrono::DateTime<Utc> {
    d.and_hms_opt(0, 0, 0).and_then(|t| t.and_local_timezone(Local).earliest()).map_or_else(Utc::now, |t| t.with_timezone(&Utc))
}

fn day_ms(d: NaiveDate) -> i64 {
    day_utc(d).timestamp_millis()
}

fn next_half_hour(now: chrono::DateTime<Local>) -> chrono::DateTime<Local> {
    let m = now.minute_of_day();
    let next = (m / 30 + 1) * 30;
    now.date_naive().and_hms_opt(0, 0, 0).and_then(|t| t.and_local_timezone(Local).earliest()).map_or(now, |t| t + chrono::Duration::minutes(next as i64))
}

trait MinuteOfDay {
    fn minute_of_day(&self) -> u32;
}

impl MinuteOfDay for chrono::DateTime<Local> {
    fn minute_of_day(&self) -> u32 {
        use chrono::Timelike;
        self.hour() * 60 + self.minute()
    }
}

/// "15/12 14:00", "2026-12-15 14:00", "tomorrow 9:30" (amanhã too), or
/// "14:00" (today, or tomorrow when that is past).
fn parse_when(s: &str, now: chrono::DateTime<Local>) -> Option<chrono::DateTime<Local>> {
    let s = s.trim().to_lowercase();
    let (day, time) = match s.rsplit_once(' ') {
        Some((d, t)) => (Some(d.trim().to_string()), t.to_string()),
        None => (None, s.clone()),
    };
    let time = chrono::NaiveTime::parse_from_str(&time, "%H:%M").or_else(|_| chrono::NaiveTime::parse_from_str(&format!("{time}:00"), "%H:%M")).ok()?;
    let today = now.date_naive();
    let date = match day.as_deref() {
        None => {
            let t = today.and_time(time).and_local_timezone(Local).earliest()?;
            return Some(if t > now { t } else { t + chrono::Duration::days(1) });
        }
        Some("today" | "hoje") => today,
        Some("tomorrow" | "amanhã" | "amanha") => today.succ_opt()?,
        Some(d) => NaiveDate::parse_from_str(d, "%Y-%m-%d").or_else(|_| NaiveDate::parse_from_str(&format!("{d}/{}", today.year()), "%d/%m/%Y")).ok()?,
    };
    date.and_time(time).and_local_timezone(Local).earliest()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn when_a_new_meeting_starts() {
        let now = Local.with_ymd_and_hms(2026, 12, 14, 10, 52, 0).unwrap();
        let at = |s: &str| parse_when(s, now).map(|t| t.format("%Y-%m-%d %H:%M").to_string());
        assert_eq!(at("15/12 14:00").as_deref(), Some("2026-12-15 14:00"));
        assert_eq!(at("2027-01-05 9:30").as_deref(), Some("2027-01-05 09:30"));
        assert_eq!(at("tomorrow 9:30").as_deref(), Some("2026-12-15 09:30"));
        assert_eq!(at("amanhã 9").as_deref(), Some("2026-12-15 09:00"));
        assert_eq!(at("14:00").as_deref(), Some("2026-12-14 14:00"));
        // past already today: tomorrow
        assert_eq!(at("9:00").as_deref(), Some("2026-12-15 09:00"));
        assert_eq!(at("soon"), None);
        assert_eq!(next_half_hour(now).format("%H:%M").to_string(), "11:00");
    }
}
