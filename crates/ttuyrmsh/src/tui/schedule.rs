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
    /// the time being typed
    pub(super) edit: Option<String>,
    pub(super) fetched: Option<std::time::Instant>,
    pub(super) loading: bool,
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
                    "messagetype": bubbles::PRIVATE_TYPE,
                    "content": s.html,
                    "from": format!("https://notifications.skype.net/v1/users/ME/contacts/{}", self.me),
                    "originalarrivaltime": s.send_at.to_rfc3339(),
                    "properties": { "role": "scheduled", "scheduled_id": s.id, "when": label, "markdown": html::to_plain(&s.html) },
                }))
                .expect("a scheduled message is a message")
            })
            .collect()
    }

    /// Alt+W (or ⏱): type when the box sends.
    pub(super) fn open_when(&mut self) {
        if self.editing.is_some() || self.talkback.on || self.open.as_deref().is_none_or(is_panel) {
            self.status = "scheduling is for a new message in a chat".into();
            return;
        }
        self.sched.edit = Some(String::new());
    }

    /// Keys while typing the time.
    pub(super) fn key_when(&mut self, k: KeyEvent) {
        let Some(text) = self.sched.edit.as_mut() else { return };
        match k.code {
            KeyCode::Esc => self.sched.edit = None,
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => text.clear(),
            KeyCode::Char(c) => text.push(c),
            KeyCode::Enter => {
                let text = text.trim().to_string();
                if text.is_empty() {
                    self.sched.edit = None;
                    self.sched.at = None;
                    self.status = "sends now again".into();
                    return;
                }
                let now = chrono::Local::now();
                let at = ttuyrmsh_core::due::parse_when(&text, now.naive_local()).and_then(|t| t.and_local_timezone(chrono::Local).earliest());
                match at {
                    Some(at) if at <= now => self.status = "that time has passed".into(),
                    Some(at) if at > now + chrono::Duration::days(MAX_DAYS) => self.status = format!("Teams schedules up to {MAX_DAYS} days ahead"),
                    Some(at) => {
                        self.sched.edit = None;
                        self.sched.at = Some(at);
                        self.status = format!("⏱ Enter schedules it for {} (Teams sends it, even with this computer off)", when_label(at));
                    }
                    None => self.status = format!("\"{text}\" is not a time: 10:00 · amanhã 9h · fri 14:00 · 20/12 8:00 · +2h"),
                }
            }
            _ => {}
        }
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
