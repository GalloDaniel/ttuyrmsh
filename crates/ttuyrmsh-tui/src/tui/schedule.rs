//! ⏱ Scheduled send, Teams' own: the service keeps the message and sends
//! it at the time, with the computer off. Alt+W (or ⏱ in the box) sets
//! the time; Enter then schedules instead of sending. What is waiting shows
//! at the end of its chat; Delete on it cancels.

use super::*;
use ttuyrmsh_core::scheduled::Scheduled;

/// How far ahead Teams lets a message wait (desktop; web: 7 days).
const MAX_DAYS: i64 = 120;
/// The list is read again at most this often (and after each change).
const REFRESH: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Sched {
    /// what waits, every chat
    pub(super) list: Vec<Scheduled>,
    /// the message box sends at this time
    pub(super) at: Option<chrono::DateTime<chrono::Local>>,
    pub(super) fetched: Option<std::time::Instant>,
    pub(super) loading: bool,
}

/// The menu's ready times.
pub(super) const PRESETS: [&str; 4] = ["In 1 hour", "Tomorrow morning", "Tomorrow afternoon", "Monday morning"];

/// When preset `n` is, from `now`: in an hour (on the next 5 minutes),
/// tomorrow at 9 or at 14, next Monday at 9.
pub(super) fn preset_at(n: u8, now: chrono::DateTime<chrono::Local>) -> chrono::DateTime<chrono::Local> {
    use chrono::{Datelike, Timelike};
    let at = |days: i64, hour: u32| {
        let d = (now + chrono::Duration::days(days)).date_naive().and_hms_opt(hour, 0, 0).unwrap_or_default();
        d.and_local_timezone(chrono::Local).earliest().unwrap_or(now + chrono::Duration::days(days))
    };
    match n {
        0 => {
            let t = now + chrono::Duration::hours(1);
            let up = (5 - t.minute() % 5) % 5;
            (t + chrono::Duration::minutes(up as i64)).with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(t)
        }
        1 => at(1, 9),
        2 => at(1, 14),
        _ => at(7 - now.weekday().num_days_from_monday() as i64, 9),
    }
}

/// The picker's day (`field` 0) or time (1, by 15 minutes) moved by `by`.
fn step(at: chrono::NaiveDateTime, field: usize, by: i64) -> chrono::NaiveDateTime {
    use chrono::Timelike;
    if field == 0 {
        return at + chrono::Duration::days(by);
    }
    // on the quarter first, then by quarters
    let off = (at.minute() % 15) as i64;
    let base = at - chrono::Duration::minutes(off) - chrono::Duration::seconds(at.second() as i64);
    let by = if off != 0 && by > 0 { by } else if off != 0 { by + 1 } else { by };
    base + chrono::Duration::minutes(15 * by)
}

/// "Tue 15/12 10:00", or "today 10:00", "tomorrow 9:30".
pub(super) fn when_label(t: chrono::DateTime<chrono::Local>) -> String {
    let today = chrono::Local::now().date_naive();
    let day = match (t.date_naive() - today).num_days() {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        _ => t.format("%a %d/%m").to_string(),
    };
    format!("{day} {}", t.format("%H:%M"))
}

impl App {
    pub(super) fn load_scheduled(&mut self) {
        if self.sched.loading {
            return;
        }
        self.sched.loading = true;
        self.sched.fetched = Some(std::time::Instant::now());
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.scheduled().await }.await;
            let _ = tx.send(Msg::ScheduledList(res));
        });
    }

    /// Each sync tick: the list, once a minute.
    pub(super) fn scheduled_tick(&mut self) {
        if self.sched.fetched.is_none_or(|t| t.elapsed() >= REFRESH) {
            self.load_scheduled();
        }
    }

    pub(super) fn scheduled_loaded(&mut self, res: Result<Vec<Scheduled>>) {
        self.sched.loading = false;
        match res {
            Ok(list) => self.sched.list = list,
            // quietly: the next tick tries again
            Err(e) => tracing_status(&mut self.status, &e),
        }
    }

    /// A chat's waiting messages, as lines at its end.
    pub(super) fn scheduled_lines(&self, conv: &str) -> Vec<Message> {
        self.sched
            .list
            .iter()
            .filter(|s| s.conv == conv)
            .map(|s| {
                let at = s.send_at.timestamp_millis();
                let label = when_label(s.send_at.with_timezone(&chrono::Local));
                serde_json::from_value(json!({
                    "id": at.to_string(),
                    "clientmessageid": format!("scheduled-{}", s.id),
                    "messagetype": "RichText/Html",
                    "content": s.html,
                    "from": format!("https://notifications.skype.net/v1/users/ME/contacts/{}", self.me),
                    "imdisplayname": self.display_name,
                    "originalarrivaltime": s.send_at.to_rfc3339(),
                    "properties": { "ttuyrmsh": "scheduled", "scheduled_id": s.id, "when": label },
                }))
                .expect("a scheduled message is a message")
            })
            .collect()
    }

    /// The waiting message a bubble stands for.
    pub(super) fn scheduled_of(&self, m: &Message) -> Option<Scheduled> {
        let id = m.properties.get("scheduled_id")?.as_str()?;
        self.sched.list.iter().find(|s| s.id == id).cloned()
    }

    /// Keys on a selected waiting message: e (or Enter) changes it, d or
    /// Delete cancels it (asked first), m or ⋯ its menu, y copies.
    pub(super) fn key_scheduled(&mut self, k: KeyEvent) {
        if !matches!(k.code, KeyCode::Char('d') | KeyCode::Delete) {
            self.delete_armed = None;
        }
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.move_message_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_message_selection(1),
            KeyCode::Esc => {
                self.selected_msg = None;
                self.focus = Focus::Input;
            }
            KeyCode::Char('e') | KeyCode::Enter => self.edit_selected(),
            KeyCode::Char('d') | KeyCode::Delete => self.delete_selected(),
            KeyCode::Char('y') => self.copy_selected(),
            KeyCode::Char('m') | KeyCode::Char('.') => {
                // by its ⋯, as a click there
                let key = self.selected_msg.clone().unwrap_or_default();
                let at = self.hits.iter().find(|h| h.target == bubbles::Target::More(key.clone())).map(|h| (h.x0, h.y));
                let (x, y) = at.unwrap_or((self.chat_area.x + 4, self.chat_area.bottom().saturating_sub(4)));
                self.open_message_menu(x, y);
            }
            _ => self.status = "⏱ waiting for Teams to send it: e changes it · d cancels it · ⋯ menu".into(),
        }
    }

    /// Enter after `e` on a waiting message: its new text, and the time
    /// chosen (Alt+W changes it too).
    pub(super) fn send_scheduled_edit(&mut self, old: Message) {
        let Some(s) = self.scheduled_of(&old) else {
            self.status = "⏱ it is not waiting any more".into();
            return;
        };
        let (html, mentions) = self.compose.d.to_html();
        let at = self.sched.at.map(|t| t.to_utc()).unwrap_or(s.send_at);
        self.clear_input();
        self.sched.at = None;
        // here at once; the list is read again after
        if let Some(w) = self.sched.list.iter_mut().find(|w| w.id == s.id) {
            w.html = html.clone();
            w.send_at = at;
        }
        self.status = "⏱ changing it…".into();
        let (b, tx, name, me) = (self.backend.clone(), self.tx.clone(), self.display_name.clone(), self.me.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.update_scheduled(&s, &me, &name, &html, &mentions, at).await }.await;
            let label = when_label(at.with_timezone(&chrono::Local));
            let _ = tx.send(Msg::ScheduleChanged(res.map(|_| format!("⏱ changed: Teams sends it {label}"))));
        });
    }

    /// Alt+W (or ⏱): the times to pick from, as a menu by the button.
    pub(super) fn open_when(&mut self, x: u16) {
        let editing_one = self.editing.as_ref().is_some_and(bubbles::is_scheduled);
        if (self.editing.is_some() && !editing_one) || self.talkback.active.is_some() || self.open.as_deref().is_none_or(is_panel) {
            self.status = "scheduling is for a new message in a chat".into();
            return;
        }
        self.popup = Some(msgbox::Popup::Menu { kind: msgbox::Menu::Schedule, sel: 1, x });
    }

    /// The day and time picker, from the menu: where it was, else
    /// tomorrow at 9.
    pub(super) fn open_pick(&mut self) {
        let at = self.sched.at.map(|t| t.naive_local()).unwrap_or_else(|| preset_at(1, chrono::Local::now()).naive_local());
        self.popup = Some(msgbox::Popup::When { at, field: 0 });
    }

    /// Keys in the picker: ↑↓ change, ←→ or Tab day/time, Enter sets it.
    pub(super) fn key_pick(&mut self, k: KeyEvent) {
        let Some(msgbox::Popup::When { at, field }) = self.popup.as_mut() else { return };
        match k.code {
            KeyCode::Esc => self.popup = Some(msgbox::Popup::Menu { kind: msgbox::Menu::Schedule, sel: 1, x: self.input_area.x + 1 }),
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => *field = 1 - *field,
            KeyCode::Up | KeyCode::Char('+') | KeyCode::Char('k') => *at = step(*at, *field, 1),
            KeyCode::Down | KeyCode::Char('-') | KeyCode::Char('j') => *at = step(*at, *field, -1),
            KeyCode::PageUp => *at = step(*at, *field, 4 + 3 * (*field == 0) as i64),
            KeyCode::PageDown => *at = step(*at, *field, -(4 + 3 * (*field == 0) as i64)),
            KeyCode::Enter => {
                let at = *at;
                self.pick_done(at);
            }
            _ => {}
        }
    }

    /// The picker's ‹ › and its rows, clicked (see `draw_popup`).
    pub(super) fn click_pick(&mut self, n: usize) {
        let Some(msgbox::Popup::When { at, field }) = self.popup.as_mut() else { return };
        match n {
            0 | 1 => *field = n,
            10 => *at = step(*at, 0, -1),
            11 => *at = step(*at, 0, 1),
            20 => *at = step(*at, 1, -1),
            21 => *at = step(*at, 1, 1),
            _ => {
                let at = *at;
                self.pick_done(at);
            }
        }
    }

    fn pick_done(&mut self, at: chrono::NaiveDateTime) {
        match at.and_local_timezone(chrono::Local).earliest() {
            Some(at) if self.set_send_at(at) => self.popup = None,
            Some(_) => {}
            None => self.status = "that time does not exist here (the clock changes)".into(),
        }
    }

    /// The box sends at `at` from now on: false when it cannot.
    pub(super) fn set_send_at(&mut self, at: chrono::DateTime<chrono::Local>) -> bool {
        let now = chrono::Local::now();
        if at <= now {
            self.status = "that time has passed".into();
            return false;
        }
        if at > now + chrono::Duration::days(MAX_DAYS) {
            self.status = format!("Teams schedules up to {MAX_DAYS} days ahead");
            return false;
        }
        self.sched.at = Some(at);
        self.status = format!("⏱ Enter now schedules it for {}: Teams sends it then, even with this computer off", when_label(at));
        true
    }

    /// Enter with a time set: the message goes to Teams' scheduled send.
    pub(super) fn send_scheduled(&mut self, conv: String, at: chrono::DateTime<chrono::Local>) {
        if !self.attachments.is_empty() {
            self.status = "scheduled messages go without attachments here: send it now, or remove them".into();
            return;
        }
        if self.fresh.contains_key(&conv) {
            self.status = "a new chat starts with a message sent now".into();
            return;
        }
        let (html, mentions) = self.draft_html();
        self.reply_to = None;
        self.clear_input();
        self.sched.at = None;
        let cmid = new_client_message_id();
        self.status = format!("⏱ scheduling for {}…", when_label(at));
        let (b, tx, name, me) = (self.backend.clone(), self.tx.clone(), self.display_name.clone(), self.me.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.schedule(&conv, &me, &name, &html, &mentions, &cmid, at.to_utc()).await }.await;
            let _ = tx.send(Msg::ScheduleChanged(res.map(|_| format!("⏱ scheduled for {}: Teams sends it then", when_label(at)))));
        });
    }

    /// Delete on a waiting message: it will not be sent.
    pub(super) fn cancel_scheduled(&mut self, id: String) {
        // out of sight at once; the list is read again after
        self.sched.list.retain(|s| s.id != id);
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.cancel_scheduled(&id).await }.await;
            let _ = tx.send(Msg::ScheduleChanged(res.map(|_| "⏱ cancelled: it will not be sent".to_string())));
        });
    }

    pub(super) fn schedule_changed(&mut self, res: Result<String>) {
        self.status = match res {
            Ok(s) => s,
            Err(e) => format!("⏱ {e:#}"),
        };
        self.sched.fetched = None;
        self.load_scheduled();
    }
}

/// A failed read of the list: said only when nothing else is.
fn tracing_status(status: &mut String, e: &anyhow::Error) {
    if status.is_empty() {
        *status = format!("scheduled messages: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn ready_times_and_steps() {
        // a Tuesday, 10:42
        let now = chrono::Local.with_ymd_and_hms(2026, 12, 15, 10, 42, 30).unwrap();
        let f = |t: chrono::DateTime<chrono::Local>| t.format("%a %d/%m %H:%M").to_string();
        assert_eq!(f(preset_at(0, now)), "Tue 15/12 11:45");
        assert_eq!(f(preset_at(1, now)), "Wed 16/12 09:00");
        assert_eq!(f(preset_at(2, now)), "Wed 16/12 14:00");
        assert_eq!(f(preset_at(3, now)), "Mon 21/12 09:00");
        let at = now.naive_local();
        assert_eq!(step(at, 1, 1).format("%H:%M").to_string(), "10:45");
        assert_eq!(step(at, 1, -1).format("%H:%M").to_string(), "10:30");
        assert_eq!(step(step(at, 1, 1), 1, 1).format("%H:%M").to_string(), "11:00");
        assert_eq!(step(at, 0, 1).format("%d %H:%M").to_string(), "16 10:42");
    }
}
