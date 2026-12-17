//! The message box: one line with its action buttons (format, emoji,
//! attach, send), or expanded with Teams' formatting toolbar; the "…"
//! menu, color menus, the emoji panel, the link and attach popups; keys,
//! clicks and drawing.

use super::*;
use crate::composer::{self, Composer};
use ttuyrmsh_core::draft::{flag, Kind, COLORS, HIGHLIGHTS};

/// A button of the message box.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tool {
    Bold,
    Italic,
    Underline,
    Strike,
    Bullets,
    Numbered,
    Highlight,
    Color,
    Quote,
    Link,
    CodeBlock,
    More,
    /// ✦ Claude's rewrites
    Claude,
    /// ⏱ when Teams sends it
    Schedule,
    Discard,
    // the action buttons
    Format,
    Emoji,
    Attach,
    Send,
}

/// The formatting toolbar, left to right; `None` is a separator.
const TOOLBAR: [Option<(Tool, &str)>; 16] = [
    Some((Tool::Bold, "B")),
    Some((Tool::Italic, "I")),
    Some((Tool::Underline, "U")),
    Some((Tool::Strike, "S")),
    None,
    Some((Tool::Bullets, "•≡")),
    Some((Tool::Numbered, "1≡")),
    None,
    Some((Tool::Highlight, "ab")),
    Some((Tool::Color, "A")),
    None,
    Some((Tool::Quote, "❝")),
    Some((Tool::Link, "⛓")),
    Some((Tool::CodeBlock, "{}")),
    Some((Tool::More, "⋯")),
    Some((Tool::Claude, "✦")),
];

const ACTIONS: [Option<(Tool, &str)>; 6] = [Some((Tool::Format, "Aa")), Some((Tool::Emoji, "☺")), Some((Tool::Attach, "📎")), Some((Tool::Schedule, "⏱")), None, Some((Tool::Send, "➤"))];

/// Width of a button row: each button " x ", separators "│".
fn row_width(items: &[Option<(Tool, &str)>]) -> usize {
    items.iter().map(|t| t.map_or(1, |(_, l)| width_of(l) + 2)).sum()
}

/// A menu, panel or prompt open over the message box.
pub(super) enum Popup {
    Menu { kind: Menu, sel: usize, x: u16 },
    Emoji { query: String, sel: usize },
    /// a link: its text (when nothing is selected) and address; `field`:
    /// which one is being typed
    Link { text: String, url: String, field: usize, has_text: bool },
    /// ⏱ the day and time to send at; `field`: 0 the day, 1 the time
    When { at: chrono::NaiveDateTime, field: usize },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Menu {
    More,
    Paragraph,
    TableInsert,
    TableDelete,
    Attach,
    Colors,
    Highlights,
    /// a message's ⋯ menu, and its submenus
    Message,
    Forward,
    Remind,
    /// a reminder's ⋯ in the Reminders panel, and its times
    Reminder,
    ReminderMove,
    /// ✦ Claude's rewrites of the draft (Alt+R)
    Claude,
    /// ⏱ when Teams sends it (Alt+W)
    Schedule,
}

impl Menu {
    /// The menu a submenu goes back to.
    fn parent(self) -> Option<Menu> {
        match self {
            Menu::Paragraph | Menu::TableInsert | Menu::TableDelete | Menu::Claude => Some(Menu::More),
            Menu::Forward | Menu::Remind => Some(Menu::Message),
            Menu::ReminderMove => Some(Menu::Reminder),
            _ => None,
        }
    }

    /// Opened from a message (placed by its ⋯ button), not the box.
    pub(super) fn of_message(self) -> bool {
        matches!(self, Menu::Message | Menu::Forward | Menu::Remind | Menu::Reminder | Menu::ReminderMove)
    }
}

/// What a message's menu does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MsgAct {
    Reply,
    /// a waiting one's (yours are edited from the bar's ✎)
    Edit,
    ForwardOne,
    ForwardMany,
    CopyLink,
    CopyText,
    Save,
    /// which of `REMIND` (when)
    Remind(u8),
    /// its open reminder: removed
    RemoveReminder,
    Delete,
    Pin,
    Unread,
    History,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Sep,
    Sub(Menu),
    Para(Kind),
    CodeBlock,
    ClearFormat,
    Indent(i8),
    Rule,
    Table,
    InsertRow(bool),
    InsertCol(bool),
    DeleteRow,
    DeleteCol,
    DeleteTable,
    Undo,
    Redo,
    ChooseFiles,
    PasteImage,
    Color(u8),
    Highlight(u8),
    Msg(MsgAct),
    /// on the selected reminder of the panel
    Rem(super::reminders::RemAct),
    /// the selected reminder's message, in its chat
    RemOpen,
    /// ✦ the draft rewritten by Claude
    Rewrite(crate::ai::Rewrite),
    /// ⏱ a ready time (`schedule::PRESETS`), the picker, or send now
    ScheduleAt(u8),
    SchedulePick,
    ScheduleOff,
}

/// A menu line: label, key, what it does, usable now, color swatch.
struct Item {
    label: String,
    key: &'static str,
    act: Act,
    on: bool,
    swatch: Option<Color>,
}

fn item(label: &str, key: &'static str, act: Act, on: bool) -> Item {
    Item { label: label.to_string(), key, act, on, swatch: None }
}

fn sep() -> Item {
    item("", "", Act::Sep, false)
}

/// "Remind me" choices, as Teams offers them.
pub(super) const REMIND: [&str; 5] = ["In 20 minutes", "In 1 hour", "In 3 hours", "Tomorrow", "Next week"];

/// A "Remind me" choice from `now`: its label and when. Hours from now are
/// rounded up to the minute; tomorrow and next week (Monday) at 9:00.
pub(super) fn remind_at(n: u8, now: chrono::DateTime<chrono::Local>) -> (&'static str, chrono::DateTime<chrono::Local>) {
    use chrono::{Datelike, Duration, TimeZone, Timelike};
    let label = REMIND[(n as usize).min(REMIND.len() - 1)];
    let nine = |days: i64| {
        let d = (now + Duration::days(days)).date_naive().and_hms_opt(9, 0, 0).unwrap_or_default();
        chrono::Local.from_local_datetime(&d).earliest().unwrap_or(now + Duration::days(days))
    };
    let at = match n {
        0 => now + Duration::minutes(20),
        1 => now + Duration::hours(1),
        2 => now + Duration::hours(3),
        3 => return (label, nine(1)),
        _ => return (label, nine(7 - now.weekday().num_days_from_monday() as i64)),
    };
    let up = if at.second() > 0 || at.nanosecond() > 0 { Duration::seconds(60 - at.second() as i64) } else { Duration::zero() };
    (label, (at + up).with_nanosecond(0).unwrap_or(at))
}

/// The emoji panel's columns.
const EMOJI_COLS: usize = 10;
const EMOJI_ROWS: usize = 5;

impl App {
    fn menu_items(&self, m: Menu) -> Vec<Item> {
        let c = &self.compose;
        let table = c.in_table();
        match m {
            Menu::More => vec![
                item("Paragraph", "›", Act::Sub(Menu::Paragraph), true),
                item("Code block", "", Act::CodeBlock, true),
                item("Clear all formatting", "", Act::ClearFormat, true),
                sep(),
                item("Decrease indent", "Shift+Tab", Act::Indent(-1), true),
                item("Increase indent", "Tab", Act::Indent(1), true),
                sep(),
                item("Insert horizontal rule", "", Act::Rule, true),
                sep(),
                item("Insert table", "Alt+T", Act::Table, !table),
                item("Insert column or row", "›", Act::Sub(Menu::TableInsert), table),
                item("Delete column, row or table", "›", Act::Sub(Menu::TableDelete), table),
                sep(),
                item("Undo", "Ctrl+Z", Act::Undo, c.can_undo()),
                item("Redo", "Ctrl+Y", Act::Redo, c.can_redo()),
                sep(),
                item("✦ Claude: rewrite, tone, translate", "Alt+R", Act::Sub(Menu::Claude), !c.is_empty()),
            ],
            Menu::Claude => crate::ai::Rewrite::ALL
                .iter()
                .zip(["1", "2", "3", "4", "5", "6"])
                .map(|(r, k)| item(r.label(), k, Act::Rewrite(*r), !c.is_empty()))
                .collect(),
            Menu::Schedule => {
                let now = chrono::Local::now();
                let mut v = vec![];
                v.push(item("⏱ Teams sends it then, even with this PC off", "", Act::SchedulePick, false));
                for (n, label) in schedule::PRESETS.iter().enumerate() {
                    let at = schedule::preset_at(n as u8, now);
                    v.push(item(&format!("{label:<19}{}", at.format("%a %d/%m %H:%M")), "", Act::ScheduleAt(n as u8), true));
                }
                v.push(sep());
                v.push(item("Pick a day and time…", "", Act::SchedulePick, true));
                if let Some(at) = self.sched.at {
                    v.push(item(&format!("Send now, not {}", schedule::when_label(at)), "", Act::ScheduleOff, true));
                }
                v
            }
            Menu::Paragraph => vec![
                item("Paragraph", "", Act::Para(Kind::Para), true),
                item("Heading 1", "", Act::Para(Kind::H1), true),
                item("Heading 2", "", Act::Para(Kind::H2), true),
                item("Heading 3", "", Act::Para(Kind::H3), true),
            ],
            Menu::TableInsert => vec![
                item("Insert row above", "", Act::InsertRow(false), table),
                item("Insert row below", "Enter", Act::InsertRow(true), table),
                item("Insert column left", "", Act::InsertCol(false), table),
                item("Insert column right", "", Act::InsertCol(true), table),
            ],
            Menu::TableDelete => vec![
                item("Delete row", "", Act::DeleteRow, table),
                item("Delete column", "", Act::DeleteCol, table),
                item("Delete table", "", Act::DeleteTable, table),
            ],
            Menu::Attach => vec![
                item("Choose files…", "", Act::ChooseFiles, true),
                item("Paste image", "Alt+V", Act::PasteImage, true),
            ],
            Menu::Colors => std::iter::once(item("Automatic", "", Act::Color(0), true))
                .chain(COLORS.iter().enumerate().map(|(i, (name, _))| Item {
                    swatch: Some(composer::color_of(i as u8 + 1)),
                    ..item(name, "", Act::Color(i as u8 + 1), true)
                }))
                .collect(),
            Menu::Message => {
                let Some(m) = self.selected_message() else { return Vec::new() };
                if m.is_removed() {
                    return vec![item("Edit history", "H", Act::Msg(MsgAct::History), true)];
                }
                // waiting in Teams' scheduled send: as Teams, edit or delete
                if bubbles::is_scheduled(&m) {
                    return vec![item("✎ Edit", "E", Act::Msg(MsgAct::Edit), true), item("Delete", "D", Act::Msg(MsgAct::Delete), true)];
                }
                let own = bubbles::is_own(&m, &self.me);
                let saved = self.saved_ids.contains(&bubbles::key(&m));
                let mut v = Vec::new();
                if own {
                    // on the bar, others' messages have ❝ where yours have ✎
                    v.push(item("Reply", "R", Act::Msg(MsgAct::Reply), true));
                }
                v.extend([
                    item("Forward", "F ›", Act::Sub(Menu::Forward), true),
                    item("Copy link", "C", Act::Msg(MsgAct::CopyLink), m.id.is_some()),
                    item("Copy text", "Y", Act::Msg(MsgAct::CopyText), true),
                    item(if saved { "Remove from saved" } else { "Save this message" }, "S", Act::Msg(MsgAct::Save), true),
                    item("Remind me", "›", Act::Sub(Menu::Remind), true),
                ]);
                if own {
                    v.push(item("Delete", "D", Act::Msg(MsgAct::Delete), true));
                }
                let pinned = self.open.as_ref().and_then(|c| self.info.get(c)).is_some_and(|i| m.id.as_ref().is_some_and(|id| i.thread.pinned.contains(id)));
                v.push(item(if pinned { "Unpin" } else { "Pin for everyone" }, "P", Act::Msg(MsgAct::Pin), m.id.is_some()));
                v.push(sep());
                v.push(item("Mark as unread", "U", Act::Msg(MsgAct::Unread), m.id.is_some()));
                if m.is_edited() {
                    v.push(item("Edit history", "H", Act::Msg(MsgAct::History), true));
                }
                v
            }
            Menu::Forward => vec![
                item("This message", "F", Act::Msg(MsgAct::ForwardOne), true),
                item("Several messages…", "", Act::Msg(MsgAct::ForwardMany), true),
            ],
            Menu::Remind => {
                let mut v: Vec<Item> = (0..REMIND.len() as u8)
                    .map(|n| {
                        let (label, at) = remind_at(n, chrono::Local::now());
                        Item { label: format!("{label} ({})", at.format("%a %H:%M")), ..item("", "", Act::Msg(MsgAct::Remind(n)), true) }
                    })
                    .collect();
                // one already set: it can go, as in Teams
                if self.selected_reminder_of_message().is_some() {
                    v.push(sep());
                    v.push(item("Remove reminder", "", Act::Msg(MsgAct::RemoveReminder), true));
                }
                v
            }
            Menu::Reminder => {
                use super::reminders::RemAct;
                let done = self.selected_reminder().is_some_and(|r| r.is_done());
                vec![
                    item("Mark as done", "X", Act::Rem(RemAct::Done), !done),
                    item("Move reminder", "›", Act::Sub(Menu::ReminderMove), true),
                    item("Remove reminder", "D", Act::Rem(RemAct::Remove), true),
                    sep(),
                    item("Go to the message", "Enter", Act::RemOpen, true),
                ]
            }
            Menu::ReminderMove => (0..REMIND.len() as u8)
                .map(|n| {
                    let (label, at) = remind_at(n, chrono::Local::now());
                    let act = Act::Rem(super::reminders::RemAct::Move(n));
                    Item { label: format!("{label} ({})", at.format("%a %H:%M")), ..item("", "", act, true) }
                })
                .collect(),
            Menu::Highlights => std::iter::once(item("No highlight", "", Act::Highlight(0), true))
                .chain(HIGHLIGHTS.iter().enumerate().map(|(i, (name, _))| Item {
                    swatch: Some(composer::highlight_of(i as u8 + 1)),
                    ..item(name, "", Act::Highlight(i as u8 + 1), true)
                }))
                .collect(),
        }
    }

    /// A button pressed (click or key).
    pub(super) fn tool(&mut self, t: Tool) {
        self.focus = Focus::Input;
        self.selected_msg = None;
        let x = self.box_hits.iter().find(|(_, b)| *b == t).map_or(self.input_area.x + 1, |(r, _)| r.x);
        match t {
            Tool::Bold => self.compose.toggle_flag(flag::BOLD),
            Tool::Italic => self.compose.toggle_flag(flag::ITALIC),
            Tool::Underline => self.compose.toggle_flag(flag::UNDERLINE),
            Tool::Strike => self.compose.toggle_flag(flag::STRIKE),
            Tool::Bullets => self.compose.toggle_kind(Kind::Bullet),
            Tool::Numbered => self.compose.toggle_kind(Kind::Numbered),
            Tool::Quote => self.compose.toggle_kind(Kind::Quote),
            Tool::CodeBlock => self.compose.toggle_kind(Kind::Code),
            Tool::Highlight => self.popup = Some(Popup::Menu { kind: Menu::Highlights, sel: 0, x }),
            Tool::Color => self.popup = Some(Popup::Menu { kind: Menu::Colors, sel: 0, x }),
            Tool::More => self.popup = Some(Popup::Menu { kind: Menu::More, sel: 0, x }),
            Tool::Claude => self.popup = Some(Popup::Menu { kind: Menu::Claude, sel: 0, x }),
            Tool::Attach => self.popup = Some(Popup::Menu { kind: Menu::Attach, sel: 0, x }),
            Tool::Emoji => self.popup = Some(Popup::Emoji { query: String::new(), sel: 0 }),
            Tool::Link => {
                let here = self.compose.link_here();
                let has_text = self.compose.selection().is_none() && here.is_none();
                let url = here.map_or_else(String::new, |(u, _, _)| u);
                self.popup = Some(Popup::Link { text: String::new(), url, field: if has_text { 0 } else { 1 }, has_text });
            }
            Tool::Discard => {
                if !self.compose.is_empty() || !self.attachments.is_empty() {
                    let mut c = std::mem::take(&mut self.compose);
                    // Ctrl+Z brings it back
                    c.checkpoint(composer::Edit::None);
                    c.d = ttuyrmsh_core::draft::Draft::new();
                    c.move_to(0);
                    c.anchor = None;
                    self.compose = c;
                    self.attachments.clear();
                    self.status = "message discarded · Ctrl+Z brings it back".into();
                }
            }
            Tool::Format => {
                self.formatting = !self.formatting;
                self.popup = None;
            }
            Tool::Send => self.send(),
            Tool::Schedule => self.open_when(x),
        }
    }

    fn act(&mut self, a: Act) {
        let c = &mut self.compose;
        match a {
            Act::Sep => return,
            Act::Sub(m) => {
                let x = match &self.popup {
                    Some(Popup::Menu { x, .. }) => *x,
                    _ => self.input_area.x + 1,
                };
                self.popup = Some(Popup::Menu { kind: m, sel: 0, x });
                return;
            }
            Act::Para(k) => {
                if k == Kind::Para {
                    c.clear_blocks();
                } else {
                    c.toggle_kind(k);
                }
            }
            Act::CodeBlock => c.toggle_kind(Kind::Code),
            Act::ClearFormat => c.clear_format(),
            Act::Indent(by) => c.indent(by),
            Act::Rule => c.insert_rule(),
            Act::Table => c.insert_table(3, 3),
            Act::InsertRow(below) => c.insert_row(below),
            Act::InsertCol(right) => c.insert_col(right),
            Act::DeleteRow => c.delete_row(),
            Act::DeleteCol => c.delete_col(),
            Act::DeleteTable => c.delete_table(),
            Act::Undo => c.undo_redo(true),
            Act::Redo => c.undo_redo(false),
            Act::Color(n) => c.set_color(n),
            Act::Highlight(n) => c.set_highlight(n),
            Act::Rewrite(r) => {
                self.popup = None;
                return self.rewrite(r);
            }
            Act::ScheduleAt(n) => {
                if self.set_send_at(schedule::preset_at(n, chrono::Local::now())) {
                    self.popup = None;
                }
                return;
            }
            Act::SchedulePick => return self.open_pick(),
            Act::ScheduleOff => {
                self.popup = None;
                self.sched.at = None;
                self.status = "it sends now again".into();
                return;
            }
            Act::ChooseFiles => {
                self.popup = None;
                return self.choose_files();
            }
            Act::PasteImage => {
                self.popup = None;
                return self.attach_clipboard();
            }
            Act::Msg(a) => {
                self.popup = None;
                return self.message_act(a);
            }
            Act::Rem(a) => {
                self.popup = None;
                return self.reminder_action(a);
            }
            Act::RemOpen => {
                self.popup = None;
                return self.open_reminder_message(self.reminders_sel);
            }
        }
        self.popup = None;
    }

    /// A message menu's choice, on the selected message.
    fn message_act(&mut self, a: MsgAct) {
        match a {
            MsgAct::Reply => self.reply_selected(),
            MsgAct::Edit => self.edit_selected(),
            MsgAct::ForwardOne => self.start_forward(),
            MsgAct::ForwardMany => self.start_picking(),
            MsgAct::CopyLink => self.copy_link(),
            MsgAct::CopyText => self.copy_selected(),
            MsgAct::Save => self.toggle_save(),
            MsgAct::Delete => self.delete_selected(),
            MsgAct::History => self.open_history(),
            MsgAct::Unread => self.mark_unread(),
            MsgAct::Remind(n) => self.remind_selected(n),
            MsgAct::RemoveReminder => self.remove_reminder_of_message(),
            MsgAct::Pin => self.pin_selected(),
        }
    }

    /// The ⋯ menu of the selected message, by its button (`x`, `y`).
    pub(super) fn open_message_menu(&mut self, x: u16, y: u16) {
        self.menu_row = y;
        self.popup = Some(Popup::Menu { kind: Menu::Message, sel: 0, x });
    }

    /// The system's file chooser, in the background.
    fn choose_files(&mut self) {
        self.status = "choosing files…".into();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let res = crate::util::choose_files();
            let _ = tx.send(Msg::Status(String::new()));
            let _ = tx.send(Msg::Chosen(res));
        });
    }

    // ---------- keys ----------

    pub(super) fn key_input(&mut self, k: KeyEvent) {
        if self.popup.is_some() {
            return self.key_popup(k);
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let suggesting = !self.mention_matches().is_empty();
        let c = &mut self.compose;
        // Shift with a move key selects
        if shift && matches!(k.code, KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End | KeyCode::Up | KeyCode::Down) {
            let anchor = c.anchor.filter(|_| c.selection().is_some()).unwrap_or(c.cursor);
            let to = match k.code {
                KeyCode::Left if ctrl || alt => c.word_left(),
                KeyCode::Right if ctrl || alt => c.word_right(),
                KeyCode::Left => c.cursor.saturating_sub(1),
                KeyCode::Right => (c.cursor + 1).min(c.len()),
                KeyCode::Up => c.line_move(false),
                KeyCode::Down => c.line_move(true),
                KeyCode::Home => c.line_start(),
                _ => c.line_end(),
            };
            c.move_to(to);
            c.anchor = Some(anchor);
            return;
        }
        if c.selection().is_some() {
            match k.code {
                KeyCode::Esc => return c.anchor = None,
                KeyCode::Char('x') if ctrl => return self.copy_selection(true),
                _ => {}
            }
        }
        if ctrl && k.code == KeyCode::Char('a') {
            // Ctrl+A: all of it (again: back to the line start)
            if c.selection() == Some((0, c.len())) {
                c.anchor = None;
                let s = c.line_start();
                c.move_to(s);
            } else {
                c.select_all();
            }
            return;
        }
        self.key_input_inner(k, suggesting);
        self.search_people();
    }

    fn key_input_inner(&mut self, k: KeyEvent, suggesting: bool) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        // expanded, as in Teams: Enter is a new line, Ctrl/Alt+Enter sends
        let send_key = if self.formatting { alt || ctrl } else { !alt && !shift };
        let unselect = |c: &mut Composer| c.anchor = None;
        match k.code {
            KeyCode::Tab | KeyCode::Down if suggesting => self.mention_sel += 1,
            KeyCode::BackTab | KeyCode::Up if suggesting => {
                let n = self.mention_matches().len();
                self.mention_sel = (self.mention_sel + n - 1) % n;
            }
            KeyCode::Enter if suggesting && !alt && !shift => self.pick_mention(),
            KeyCode::Esc if suggesting => self.mention_closed = self.mention_query().map(|(at, _)| at),
            KeyCode::Esc if self.editing.is_some() => {
                if self.editing.take().is_some_and(|m| bubbles::is_scheduled(&m)) {
                    self.sched.at = None;
                }
                self.clear_input();
            }
            KeyCode::Esc if self.reply_to.is_some() => self.reply_to = None,
            KeyCode::Tab | KeyCode::BackTab => {
                let back = k.code == KeyCode::BackTab;
                let c = &mut self.compose;
                if c.next_cell(back) {
                    return;
                }
                if c.block().kind.is_list() || (back && c.block().indent > 0) {
                    c.indent(if back { -1 } else { 1 });
                    return;
                }
                self.focus = Focus::List;
            }
            // Claude answering here: Esc stops it, the next one leaves
            KeyCode::Esc if self.talkback.active.is_some_and(|a| self.talkback.asking.contains(&a)) => {
                if let Some(a) = self.talkback.active {
                    crate::ai::stop(&crate::ai::frame_tag(a));
                }
                self.status = "✦ stopping Claude…".into();
            }
            KeyCode::Esc if self.talkback.active.is_some() => {
                self.talkback.active = None;
                self.status = "back to the chat".into();
            }
            KeyCode::Esc => self.focus = Focus::List,
            KeyCode::Up if self.compose.is_empty() => self.select_last_message(),
            // a frame: to Claude, never to the chat
            KeyCode::Enter if send_key && self.talkback.active.is_some() => self.send_talkback(),
            KeyCode::Enter if send_key => self.send(),
            KeyCode::Char('t') if ctrl => self.toggle_talkback(),
            KeyCode::Char('r') if alt => self.tool(Tool::Claude),
            KeyCode::Char('w') if alt => self.tool(Tool::Schedule),
            KeyCode::Enter => self.compose.newline(),
            KeyCode::Char('o') if ctrl => self.open_in_browser(),
            KeyCode::Char('v') if alt => self.attach_clipboard(),
            KeyCode::Char('x') if alt => self.tool(Tool::Format),
            KeyCode::Char('e') if alt => self.tool(Tool::Emoji),
            KeyCode::Char('a') if alt => self.tool(Tool::Attach),
            KeyCode::Char('c') if alt => self.tool(Tool::Color),
            KeyCode::Char('h') if alt => self.tool(Tool::Highlight),
            KeyCode::Char('m') if alt => self.tool(Tool::More),
            KeyCode::Char('b') if ctrl => self.tool(Tool::Bold),
            KeyCode::Char('i') if alt => self.tool(Tool::Italic),
            KeyCode::Char('u') if alt => self.tool(Tool::Underline),
            KeyCode::Char('s') if alt => self.tool(Tool::Strike),
            KeyCode::Char('e') if ctrl => self.compose.toggle_flag(flag::CODE),
            KeyCode::Char('l') if alt => self.tool(Tool::Bullets),
            KeyCode::Char('n') if alt => self.tool(Tool::Numbered),
            KeyCode::Char('q') if alt => self.tool(Tool::Quote),
            KeyCode::Char('k') if alt => self.tool(Tool::Link),
            KeyCode::Char('t') if alt => self.act(Act::Table),
            KeyCode::Backspace if self.compose.is_empty() && !self.attachments.is_empty() => {
                self.attachments.pop();
            }
            KeyCode::Char('z') if ctrl => self.compose.undo_redo(true),
            KeyCode::Char('y') if ctrl => self.compose.undo_redo(false),
            KeyCode::Char('u') if ctrl => {
                let s = self.compose.line_start();
                self.compose.delete_to(s);
            }
            // word-wise editing: Ctrl or Alt with Backspace/Delete/arrows,
            // plus the readline Alt+B / Alt+F / Alt+D. Ctrl+Backspace
            // arrives as Ctrl+H in many terminals.
            KeyCode::Char('w') if ctrl => {
                let to = self.compose.word_left();
                self.compose.delete_to(to);
            }
            KeyCode::Backspace if ctrl || alt => {
                let to = self.compose.word_left();
                self.compose.delete_to(to);
            }
            KeyCode::Char('h') if ctrl => {
                let to = self.compose.word_left();
                self.compose.delete_to(to);
            }
            KeyCode::Delete if ctrl || alt => {
                let to = self.compose.word_right();
                self.compose.delete_to(to);
            }
            KeyCode::Char('d') if alt => {
                let to = self.compose.word_right();
                self.compose.delete_to(to);
            }
            KeyCode::Left if ctrl || alt => {
                let to = self.compose.word_left();
                self.compose.move_to(to);
                unselect(&mut self.compose);
            }
            KeyCode::Char('b') if alt => {
                let to = self.compose.word_left();
                self.compose.move_to(to);
            }
            KeyCode::Right if ctrl || alt => {
                let to = self.compose.word_right();
                self.compose.move_to(to);
                unselect(&mut self.compose);
            }
            KeyCode::Char('f') if alt => {
                let to = self.compose.word_right();
                self.compose.move_to(to);
            }
            KeyCode::Char(ch) if !ctrl && !alt => self.compose.type_char(ch),
            KeyCode::Backspace => self.compose.backspace(),
            KeyCode::Delete => self.compose.delete_forward(),
            KeyCode::Left => {
                let c = &mut self.compose;
                let to = c.selection().map_or(c.cursor.saturating_sub(1), |(a, _)| a);
                c.move_to(to);
                unselect(c);
            }
            KeyCode::Right => {
                let c = &mut self.compose;
                let to = c.selection().map_or(c.cursor + 1, |(_, b)| b);
                c.move_to(to);
                unselect(c);
            }
            KeyCode::Up | KeyCode::Down => {
                let c = &mut self.compose;
                let to = c.line_move(k.code == KeyCode::Down);
                c.move_to(to);
                unselect(c);
            }
            KeyCode::Home => {
                let c = &mut self.compose;
                let to = c.line_start();
                c.move_to(to);
                unselect(c);
            }
            KeyCode::End => {
                let c = &mut self.compose;
                let to = c.line_end();
                c.move_to(to);
                unselect(c);
            }
            _ => {}
        }
    }

    pub(super) fn key_popup(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match &self.popup {
            Some(Popup::Menu { kind, sel, x }) => {
                let (kind, sel, x) = (*kind, *sel, *x);
                let items = self.menu_items(kind);
                // the arrows skip separators and what cannot be used here
                let usable: Vec<usize> = items.iter().enumerate().filter(|(_, i)| i.act != Act::Sep && i.on).map(|(n, _)| n).collect();
                if usable.is_empty() {
                    self.popup = None;
                    return;
                }
                let at = usable.iter().position(|&n| n == sel).unwrap_or(0);
                let to = |n: usize| Some(Popup::Menu { kind, sel: usable[n % usable.len()], x });
                // a message menu: its keys pick at once
                let letter = match k.code {
                    KeyCode::Char(c) if kind.of_message() && !ctrl => Some(c.to_ascii_uppercase()),
                    KeyCode::Delete if kind == Menu::Message => Some('D'),
                    _ => None,
                };
                if let Some(it) = letter.and_then(|l| items.iter().find(|i| i.on && i.key.starts_with(l))) {
                    return self.act(it.act);
                }
                match k.code {
                    // a submenu goes back to its menu
                    KeyCode::Esc | KeyCode::Left if kind.parent().is_some() => {
                        self.popup = kind.parent().map(|kind| Popup::Menu { kind, sel: 0, x })
                    }
                    KeyCode::Esc => self.popup = None,
                    KeyCode::Up => self.popup = to(at + usable.len() - 1),
                    KeyCode::Down | KeyCode::Tab => self.popup = to(at + 1),
                    KeyCode::Enter | KeyCode::Right | KeyCode::Char(' ') => {
                        let it = &items[usable[at]];
                        if it.on {
                            self.act(it.act);
                        }
                    }
                    _ => {}
                }
            }
            Some(Popup::Emoji { query, sel }) => {
                let found = emoji_matches(query);
                let last = found.len().saturating_sub(1);
                let (mut query, mut sel) = (query.clone(), (*sel).min(last));
                match k.code {
                    KeyCode::Esc => return self.popup = None,
                    KeyCode::Enter => {
                        if let Some(e) = found.get(sel) {
                            self.popup = None;
                            self.compose.paste(e.emoji);
                        }
                        return;
                    }
                    KeyCode::Left => sel = sel.saturating_sub(1),
                    KeyCode::Right => sel = (sel + 1).min(last),
                    KeyCode::Up => sel = sel.saturating_sub(EMOJI_COLS),
                    KeyCode::Down => sel = (sel + EMOJI_COLS).min(last),
                    KeyCode::Backspace => {
                        query.pop();
                        sel = 0;
                    }
                    KeyCode::Char(c) if !ctrl => {
                        query.push(c);
                        sel = 0;
                    }
                    _ => {}
                }
                self.popup = Some(Popup::Emoji { query, sel });
            }
            Some(Popup::When { .. }) => self.key_pick(k),
            Some(Popup::Link { .. }) => {
                let Some(Popup::Link { text, url, field, has_text }) = self.popup.as_mut() else { return };
                match k.code {
                    KeyCode::Esc => self.popup = None,
                    KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down if *has_text => *field = 1 - *field,
                    KeyCode::Enter => {
                        let (t, u) = (text.clone(), url.trim().to_string());
                        self.popup = None;
                        self.apply_link(&t, &u);
                    }
                    KeyCode::Backspace => {
                        if *field == 0 {
                            text.pop();
                        } else {
                            url.pop();
                        }
                    }
                    KeyCode::Char(c) if !ctrl => {
                        if *field == 0 {
                            text.push(c)
                        } else {
                            url.push(c)
                        }
                    }
                    _ => {}
                }
            }
            None => {}
        }
    }

    /// The link popup's Enter: an address made whole (`www.x` -> https),
    /// on the selection, the link under the cursor, or new text.
    fn apply_link(&mut self, text: &str, url: &str) {
        if url.is_empty() {
            return;
        }
        let url = if url.contains("://") || url.starts_with("mailto:") { url.to_string() } else { format!("https://{url}") };
        if !url.starts_with("http://") && !url.starts_with("https://") && !url.starts_with("mailto:") {
            self.status = "links go to http(s) or mailto addresses".into();
            return;
        }
        if self.compose.selection().is_none() {
            if let Some((_, a, b)) = self.compose.link_here() {
                self.compose.anchor = Some(a);
                self.compose.cursor = b;
            }
        }
        self.compose.set_link(&url, text);
    }

    // ---------- mouse ----------

    /// A click on the box: a button, a menu item, the text. True if it was
    /// the box's.
    pub(super) fn click_box(&mut self, x: u16, y: u16) -> bool {
        let at = |r: &Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        if self.popup.is_some() {
            if let Some(&(_, n)) = self.popup_hits.iter().find(|(r, _)| at(r)) {
                match &self.popup {
                    Some(Popup::Menu { kind, x, .. }) => {
                        let (kind, x) = (*kind, *x);
                        self.popup = Some(Popup::Menu { kind, sel: n, x });
                        if let Some(it) = self.menu_items(kind).get(n).filter(|i| i.on) {
                            self.act(it.act);
                        }
                    }
                    Some(Popup::Emoji { query, .. }) => {
                        if let Some(e) = emoji_matches(query).get(n) {
                            self.popup = None;
                            self.compose.paste(e.emoji);
                        }
                    }
                    Some(Popup::Link { .. }) => {
                        if let Some(Popup::Link { field, .. }) = self.popup.as_mut() {
                            *field = n;
                        }
                    }
                    Some(Popup::When { .. }) => self.click_pick(n),
                    None => {}
                }
                return true;
            }
            if self.popup_area.is_some_and(|r| at(&r)) {
                return true;
            }
            self.popup = None;
        }
        if let Some(&(_, t)) = self.box_hits.iter().find(|(r, _)| at(r)) {
            self.tool(t);
            return true;
        }
        if at(&self.input_area) && self.open.is_some() {
            self.selected_msg = None;
            self.focus = Focus::Input;
            // place the cursor; a drag from here selects
            if let Some(i) = self.input_index_at(x, y) {
                self.compose.move_to(i);
                self.compose.anchor = Some(i);
                self.input_drag = true;
            }
            return true;
        }
        false
    }

    pub(super) fn drag_box(&mut self, x: u16, y: u16) {
        let t = self.input_text;
        let shown = t.height as usize;
        // past the top or bottom edge: the box scrolls with the cursor
        let i = if y < t.y && self.input_offset > 0 {
            self.input_rows.get(self.input_offset - 1).and_then(|r| r.index_at(0))
        } else if y >= t.bottom() && self.input_offset + shown < self.input_rows.len() {
            self.input_rows.get(self.input_offset + shown).and_then(|r| r.end.map(|e| e.1).or(r.index_at(u16::MAX)))
        } else {
            self.input_index_at(x, y.clamp(t.y, t.bottom().saturating_sub(1)))
        };
        if let Some(i) = i {
            self.compose.cursor = i;
        }
    }

    /// The char under a mouse position in the box's text.
    fn input_index_at(&self, x: u16, y: u16) -> Option<usize> {
        let t = self.input_text;
        if self.input_rows.is_empty() {
            return Some(self.compose.len());
        }
        let row = (y.saturating_sub(t.y) as usize + self.input_offset).min(self.input_rows.len() - 1);
        // a row without text (a table's rule): the one above
        (0..=row).rev().find_map(|r| self.input_rows[r].index_at(x.saturating_sub(t.x)))
    }

    // ---------- drawing ----------

    /// The box's height for a pane `width` wide, laying out its text.
    pub(super) fn box_layout(&self, width: u16) -> BoxLayout {
        let inner = width.saturating_sub(2) as usize;
        let actions = row_width(&ACTIONS) + 1;
        if !self.formatting {
            let one = self.compose.layout(inner.saturating_sub(actions));
            if one.rows.len() <= 1 {
                return BoxLayout { lay: one, text_w: inner.saturating_sub(actions), inline: true, height: 3 };
            }
        }
        let lay = self.compose.layout(inner);
        let rows = lay.rows.len().max(1);
        let (min, max) = if self.formatting { (3, 12) } else { (1, 8) };
        let text = rows.clamp(min, max) as u16;
        let height = text + 1 + self.formatting as u16 + 2;
        BoxLayout { lay, text_w: inner, inline: false, height }
    }

    /// Draws the box in `area` (`b` from `box_layout` at its width).
    pub(super) fn draw_box(&mut self, f: &mut Frame, area: Rect, b: BoxLayout, conv_id: &str, pane: Rect) {
        let focused = self.focus == Focus::Input;
        self.box_hits.clear();
        let input_width = area.width.saturating_sub(2) as usize;
        let title = match &self.reply_to {
            _ if self.editing.as_ref().is_some_and(bubbles::is_scheduled) => {
                format!(" ✎ ⏱ changing it: Enter saves · sends {} · Alt+W another time · Esc cancels ", self.sched.at.map(schedule::when_label).unwrap_or_default())
            }
            _ if self.sched.at.is_some() => format!(" ⏱ Enter schedules it for {} · Alt+W changes it ", self.sched.at.map(schedule::when_label).unwrap_or_default()),
            _ if self.talkback.active.is_some_and(|a| self.talkback.asking.contains(&a)) => {
                let a = self.talkback.active.unwrap_or_default();
                format!(" ✦ {} · Esc stops it ", super::talkback::work_label(a, self.talkback.since.get(&a).copied()))
            }
            _ if self.talkback.active.is_some() => " ✦ → Claude, about the framed messages · only you see this · Enter asks · Esc back to the chat ".to_string(),
            _ if self.editing.is_some() => {
                let save = if self.formatting { "Alt+Enter" } else { "Enter" };
                format!(" ✎ editing your message · {save} saves · Esc cancels ")
            }
            Some(m) => {
                let name = self.sender_name(m);
                let quoted = m.preview();
                let room = input_width.saturating_sub(name.chars().count() + 30).max(10);
                format!(" ↩ replying to {name}: {} · Esc cancels ", fit(&quoted, room).trim_end())
            }
            // scrolled up, their typing bubble is out of sight: said here
            None if self.scroll > 0 => match self.typing_line(conv_id) {
                Some(t) => format!(" message · ↑{} · {t} ", self.scroll),
                None => format!(" message · ↑{} ", self.scroll),
            },
            None => " message ".into(),
        };
        let border = if self.sched.at.is_some() {
            Style::new().fg(Color::Rgb(120, 170, 230)).add_modifier(Modifier::BOLD)
        } else if self.talkback.active.is_some() { Style::new().fg(Color::Rgb(190, 150, 230)).add_modifier(Modifier::BOLD) } else { self.border(focused) };
        let mut block = Block::bordered().title(title).border_style(border);
        if !self.attachments.is_empty() {
            let names: Vec<String> = self
                .attachments
                .iter()
                .map(|(p, image)| format!("{} {}", if *image { "📷" } else { "📎" }, p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
                .collect();
            let room = input_width.saturating_sub(24).max(8);
            let chips = format!(" {} · Backspace removes ", fit(&names.join("  "), room).trim_end());
            block = block.title_bottom(Line::styled(chips, Style::new().fg(Color::Rgb(150, 190, 230))));
        }
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.input_area = area;

        // rows: toolbar, text, actions
        let (toolbar, text, actions) = if b.inline {
            (None, Rect { width: b.text_w as u16, ..inner }, Rect { y: inner.y, height: 1, ..inner })
        } else {
            let tb = self.formatting as u16;
            let text = Rect { y: inner.y + tb, height: inner.height.saturating_sub(tb + 1), ..inner };
            (self.formatting.then_some(Rect { height: 1, ..inner }), text, Rect { y: inner.bottom().saturating_sub(1), height: 1, ..inner })
        };
        if let Some(r) = toolbar {
            self.draw_buttons(f, r, &TOOLBAR, false);
            // the bin on the right
            let bin = Rect { x: r.right().saturating_sub(4), width: 4, ..r };
            f.render_widget(Paragraph::new(" 🗑 ").style(Style::new().fg(Color::Rgb(170, 175, 190))), bin);
            self.box_hits.push((bin, Tool::Discard));
        }
        self.draw_buttons(f, actions, &ACTIONS, true);

        // the text
        let shown = text.height.max(1) as usize;
        let lay = b.lay;
        let offset = lay.cursor.0.saturating_sub(shown - 1);
        let lines: Vec<Line> = if self.compose.is_empty() {
            vec![Line::styled("Type a message", Style::new().fg(Color::Rgb(110, 110, 120)))]
        } else {
            lay.rows.iter().skip(offset).take(shown).map(|r| r.line()).collect()
        };
        f.render_widget(Paragraph::new(lines), text);
        self.input_rows = lay.rows;
        self.input_offset = offset;
        self.input_text = text;
        if focused && self.popup.is_none() {
            f.set_cursor_position((text.x + lay.cursor.1.min(text.width.saturating_sub(1)), text.y + (lay.cursor.0 - offset) as u16));
        }
        self.draw_popup(f, area, pane);
    }

    /// A row of buttons; `right`: flush to the row's right end.
    fn draw_buttons(&mut self, f: &mut Frame, r: Rect, items: &[Option<(Tool, &str)>], right: bool) {
        let w = row_width(items) as u16;
        let mut x = if right { r.right().saturating_sub(w + 1) } else { r.x };
        for it in items {
            match it {
                None => {
                    if x + 1 <= r.right() {
                        f.render_widget(Paragraph::new("│").style(Style::new().fg(Color::Rgb(70, 70, 80))), Rect { x, width: 1, ..r });
                    }
                    x += 1;
                }
                Some((t, label)) => {
                    let bw = width_of(label) as u16 + 2;
                    if x + bw > r.right() {
                        break;
                    }
                    let st = self.button_style(*t);
                    let br = Rect { x, width: bw, ..r };
                    f.render_widget(Paragraph::new(format!(" {label} ")).style(st), br);
                    self.box_hits.push((br, *t));
                    x += bw;
                }
            }
        }
    }

    /// How a button looks: on (the style is active here), its own style.
    fn button_style(&self, t: Tool) -> Style {
        let c = &self.compose;
        let idle = Style::new().fg(Color::Rgb(175, 178, 192));
        let on = Style::new().fg(Color::White).bg(Color::Rgb(70, 66, 130));
        let kind = c.block().kind;
        let active = match t {
            Tool::Bold => c.has_flag(flag::BOLD),
            Tool::Italic => c.has_flag(flag::ITALIC),
            Tool::Underline => c.has_flag(flag::UNDERLINE),
            Tool::Strike => c.has_flag(flag::STRIKE),
            Tool::Bullets => kind == Kind::Bullet,
            Tool::Numbered => kind == Kind::Numbered,
            Tool::Quote => kind == Kind::Quote,
            Tool::CodeBlock => kind == Kind::Code,
            Tool::Link => c.link_here().is_some(),
            Tool::Format => self.formatting,
            Tool::Attach => !self.attachments.is_empty(),
            Tool::Schedule => self.sched.at.is_some() || matches!(self.popup, Some(Popup::When { .. }) | Some(Popup::Menu { kind: Menu::Schedule, .. })),
            _ => false,
        };
        let st = if active { on } else { idle };
        match t {
            Tool::Bold => st.add_modifier(Modifier::BOLD),
            Tool::Italic => st.add_modifier(Modifier::ITALIC),
            Tool::Underline => st.add_modifier(Modifier::UNDERLINED),
            Tool::Strike => st.add_modifier(Modifier::CROSSED_OUT),
            Tool::Color => st.fg(Color::Rgb(230, 120, 120)).add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            Tool::Highlight => st.bg(composer::highlight_of(3)).fg(Color::Rgb(20, 20, 20)),
            Tool::Send if !c.d.is_blank() || !self.attachments.is_empty() => st.fg(Color::Rgb(150, 140, 255)).add_modifier(Modifier::BOLD),
            _ => st,
        }
    }

    /// The open menu or panel, above the box (inside the pane).
    pub(super) fn draw_popup(&mut self, f: &mut Frame, input: Rect, pane: Rect) {
        self.popup_hits.clear();
        self.popup_area = None;
        let Some(p) = &self.popup else { return };
        let panel = Style::new().bg(Color::Rgb(40, 42, 50)).fg(Color::Rgb(220, 220, 225));
        let dim = Style::new().fg(Color::Rgb(120, 120, 130));
        let sel_st = Style::new().bg(Color::Rgb(70, 66, 130)).fg(Color::White);
        let (lines, width, x_at, hits): (Vec<Line>, u16, u16, Vec<(u16, u16, u16, usize)>) = match p {
            Popup::Menu { kind, sel, x } => {
                let items = self.menu_items(*kind);
                let lw = items.iter().map(|i| width_of(&i.label) + 2 * i.swatch.is_some() as usize).max().unwrap_or(4);
                let kw = items.iter().map(|i| width_of(i.key)).max().unwrap_or(0);
                let w = (lw + kw + 5) as u16;
                let mut lines = Vec::new();
                let mut hits = Vec::new();
                for (n, it) in items.iter().enumerate() {
                    if it.act == Act::Sep {
                        lines.push(Line::styled("─".repeat(w as usize), dim));
                        continue;
                    }
                    let st = if n == *sel { sel_st } else if it.on { Style::new() } else { dim };
                    let mut spans = vec![Span::styled(" ", st)];
                    let mut used = 1;
                    if let Some(c) = it.swatch {
                        spans.push(Span::styled("■ ", st.fg(c)));
                        used += 2;
                    }
                    spans.push(Span::styled(it.label.clone(), st));
                    used += width_of(&it.label);
                    let pad = (w as usize).saturating_sub(used + width_of(it.key) + 1);
                    spans.push(Span::styled(" ".repeat(pad), st));
                    spans.push(Span::styled(format!("{} ", it.key), if n == *sel { st } else { dim }));
                    hits.push((lines.len() as u16, 0, w, n));
                    lines.push(Line::from(spans));
                }
                (lines, w, *x, hits)
            }
            Popup::Emoji { query, sel } => {
                let found = emoji_matches(query);
                let w = (EMOJI_COLS * 3 + 1) as u16;
                let mut lines = vec![Line::from(vec![Span::styled(" 🔍 ", dim), Span::raw(query.clone()), Span::styled("▏", dim)])];
                let mut hits = Vec::new();
                let sel = (*sel).min(found.len().saturating_sub(1));
                let first_row = (sel / EMOJI_COLS).saturating_sub(EMOJI_ROWS - 1);
                for r in first_row..first_row + EMOJI_ROWS {
                    let mut spans = vec![Span::raw(" ")];
                    for c in 0..EMOJI_COLS {
                        let n = r * EMOJI_COLS + c;
                        let Some(e) = found.get(n) else { break };
                        let st = if n == sel { sel_st } else { Style::new() };
                        spans.push(Span::styled(e.emoji.to_string(), st));
                        spans.push(Span::raw(" "));
                        hits.push((lines.len() as u16, 1 + 3 * c as u16, 4 + 3 * c as u16, n));
                    }
                    lines.push(Line::from(spans));
                }
                let name = found.get(sel).map_or("nothing found", |e| e.name);
                lines.push(Line::styled(format!(" {}", fit(name, w as usize - 2)), dim));
                (lines, w, self.box_hits.iter().find(|(_, t)| *t == Tool::Emoji).map_or(input.x, |(r, _)| r.x), hits)
            }
            Popup::When { at, field } => {
                let w = 36u16;
                let on = Style::new().bg(Color::Rgb(70, 66, 130)).fg(Color::White).add_modifier(Modifier::BOLD);
                let day = at.format("%a %d/%m").to_string();
                let time = at.format("%H:%M").to_string();
                let row = |label: &str, value: &str, here: bool| {
                    Line::from(vec![
                        Span::styled(format!(" {label:<6}"), dim),
                        Span::styled("‹ ", dim),
                        Span::styled(format!(" {value} "), if here { on } else { Style::new() }),
                        Span::styled(" ›", dim),
                    ])
                };
                let (dw, tw) = (width_of(&day) as u16, width_of(&time) as u16);
                let hits = vec![
                    (0, 7, 9, 10),
                    (0, 11 + dw, 13 + dw, 11),
                    (0, 0, w, 0),
                    (1, 7, 9, 20),
                    (1, 11 + tw, 13 + tw, 21),
                    (1, 0, w, 1),
                    (3, 0, 9, 99),
                ];
                let lines = vec![
                    row("Day", &day, *field == 0),
                    row("Time", &time, *field == 1),
                    Line::styled(" ↑↓ change · ←→ day/time", dim),
                    Line::from(vec![Span::styled(" ✓ Set ", on), Span::styled("  Enter · Esc back", dim)]),
                ];
                let x = self.box_hits.iter().find(|(_, t)| *t == Tool::Schedule).map_or(input.x + 1, |(r, _)| r.x);
                (lines, w, x, hits)
            }
            Popup::Link { text, url, field, has_text } => {
                let w = 46u16.min(pane.width.saturating_sub(2));
                let mut lines = Vec::new();
                let mut hits = Vec::new();
                let row = |label: &str, value: &str, on: bool| {
                    let st = if on { Style::new().fg(Color::White).add_modifier(Modifier::UNDERLINED) } else { Style::new() };
                    Line::from(vec![Span::styled(format!(" {label:<8}"), dim), Span::styled(value.to_string(), st), Span::styled(if on { "▏" } else { "" }, dim)])
                };
                if *has_text {
                    hits.push((0, 0, w, 0));
                    lines.push(row("Text", text, *field == 0));
                }
                hits.push((lines.len() as u16, 0, w, 1));
                lines.push(row("Address", url, *field == 1));
                lines.push(Line::styled(" Enter inserts · Tab switches · Esc cancels", dim));
                (lines, w, input.x + 1, hits)
            }
        };
        let h = lines.len() as u16 + 2;
        let w = width + 2;
        let x = x_at.min(pane.right().saturating_sub(w)).max(pane.x);
        // above the conversation's bottom border
        let floor = input.y.saturating_sub(1);
        let by_message = matches!(p, Popup::Menu { kind, .. } if kind.of_message());
        let y = if by_message && self.menu_row + 1 + h <= floor {
            // under the message's ⋯ button, else above it
            self.menu_row + 1
        } else if by_message {
            self.menu_row.saturating_sub(h).max(pane.y)
        } else {
            floor.saturating_sub(h).max(pane.y)
        };
        let r = Rect::new(x, y, w.min(pane.width), h.min(floor.saturating_sub(y)));
        f.render_widget(ratatui::widgets::Clear, r);
        let block = Block::bordered().border_style(Style::new().fg(Color::Rgb(90, 90, 110))).style(panel);
        let inner = block.inner(r);
        f.render_widget(Paragraph::new(lines).block(block), r);
        self.popup_area = Some(r);
        for (row, x0, x1, n) in hits {
            if row < inner.height {
                self.popup_hits.push((Rect::new(inner.x + x0, inner.y + row, x1.saturating_sub(x0).min(inner.width), 1), n));
            }
        }
    }
}

/// The emoji panel's matches.
fn emoji_matches(query: &str) -> Vec<&'static picker::Entry> {
    let p = picker::Picker { msg: String::new(), query: query.to_string(), sel: 0 };
    p.matches()
}

/// The box laid out for one width: its text rows and cursor, the text
/// width, whether the action buttons share the text's single row, and
/// the box's height.
pub(super) struct BoxLayout {
    lay: composer::Layout,
    text_w: usize,
    inline: bool,
    pub height: u16,
}

// sending, drafts, "typing…" and mentions
impl App {
    pub(super) fn send(&mut self) {
        let text = self.compose.plain().trim().to_string();
        let blank = self.compose.d.is_blank();
        let Some(conv) = self.open.clone().filter(|c| !is_panel(c)) else { return };
        if let Some(old) = self.editing.take() {
            if blank {
                self.editing = Some(old);
                return;
            }
            return self.send_edit(conv, old);
        }
        if blank && self.attachments.is_empty() {
            return;
        }
        if self.attachments.is_empty() && text.starts_with('/') && self.command(&conv, &text) {
            return;
        }
        // a time set with Alt+W: Teams sends it then
        if let Some(at) = self.sched.at {
            return self.send_scheduled(conv, at);
        }
        self.leave_armed = None;
        // the message itself ends "typing…" on the other side
        self.my_typing = None;
        // a new group: made with this message
        let group = match self.fresh.get_mut(&conv) {
            Some(f) if f.creating => {
                self.status = "the group is still being made…".into();
                return;
            }
            Some(f) => {
                f.creating = f.members.is_some();
                f.members.clone().map(|m| (m, f.named.then(|| f.title.clone())))
            }
            None => None,
        };
        let (html, mentions) = self.draft_html();
        // shown as image boxes until the server copy comes back
        let echo_html = self.with_image_boxes(&html);
        self.reply_to = None;
        let files_stub = self.files_stub();
        let attachments = std::mem::take(&mut self.attachments);
        let cmid = new_client_message_id();
        let now = chrono::Utc::now();
        let echo = Message {
            id: Some(now.timestamp_millis().to_string()),
            messagetype: Some("RichText/Html".into()),
            content: Some(echo_html),
            from: Some(self.me.clone()),
            imdisplayname: Some(self.display_name.clone()),
            originalarrivaltime: Some(now.to_rfc3339()),
            composetime: None,
            clientmessageid: Some(cmid.clone()),
            version: None,
            properties: json!({ "ttuyrmsh": "pending", "files": files_stub }),
        };
        merge(self.history.entry(conv.clone()).or_default(), vec![echo]);
        self.clear_input();

        let (b, tx, name, me) = (self.backend.clone(), self.tx.clone(), self.display_name.clone(), self.me.clone());
        tokio::spawn(async move {
            let mut conv = conv;
            let result = async {
                let client = b.client().await?;
                if let Some((people, topic)) = &group {
                    let mut all = vec![me.clone()];
                    all.extend(people.iter().cloned());
                    let id = client.create_group(&all, topic.as_deref()).await?;
                    let _ = tx.send(Msg::Created(conv.clone(), id.clone()));
                    conv = id;
                }
                let mut html = html;
                let mut files = Vec::new();
                // a file is shared with the people in the chat
                let readers = if attachments.iter().any(|(_, image)| !image) {
                    ttuyrmsh_core::share::readers(&client.thread_info(&conv).await?.members, &me)
                } else {
                    Vec::new()
                };
                for (p, image) in &attachments {
                    let bytes = std::fs::read(p).with_context(|| format!("reading {}", p.display()))?;
                    let file = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                    if *image {
                        let s = b.session.lock().await.clone();
                        html.push_str(&ttuyrmsh_core::upload::image(&b.http, &s, &conv, &file, bytes).await?);
                    } else {
                        // the lock only for the token: the upload may take long
                        let token = b.session.lock().await.token_for(&b.http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?;
                        files.push(ttuyrmsh_core::share::file(&b.http, &token, &file, bytes, &readers).await?);
                    }
                }
                let mut props = json!({ "importance": "", "subject": "", "mentions": mentions });
                if !files.is_empty() {
                    props["files"] = json!(serde_json::Value::Array(files).to_string());
                }
                client.send_with_properties(&conv, &html, &name, &cmid, props).await.map(drop)
            }
            .await;
            b.wake.notify_one();
            let _ = tx.send(Msg::Sent { conv, cmid, result });
        });
    }

    /// `/section <name>` anywhere; `/rename`, `/add @…`, `/remove @…`,
    /// `/leave`, `/members` in a group chat. False: not a command, send the text as it is.
    pub(super) fn command(&mut self, conv: &str, text: &str) -> bool {
        let (cmd, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let arg = arg.trim().to_string();
        // Teams' "New section": made, and this chat goes in it
        if cmd == "/section" {
            if arg.is_empty() {
                self.status = "/section <name>: a new section, with this chat in it".into();
                return true;
            }
            self.new_section(conv, arg);
            self.clear_input();
            return true;
        }
        if !matches!(cmd, "/rename" | "/add" | "/remove" | "/leave" | "/members") {
            return false;
        }
        let group = self.conv(conv).is_some_and(|c| c.kind() == ConversationKind::Group);
        if !group || self.fresh.contains_key(conv) {
            self.status = if group { "send a first message to make the group, then change it".into() } else { format!("{cmd} works in group chats") };
            return true;
        }
        if cmd != "/leave" {
            self.leave_armed = None;
        }
        // the people picked with @ in the command
        let people: Vec<html::Mention> = self.compose.mentioned();
        let conv = conv.to_string();
        match cmd {
            "/members" => {
                let members = self.info.get(&conv).map(|i| i.thread.members.clone()).unwrap_or_default();
                let mut list: Vec<String> = members.iter().map(|m| if *m == self.me { "you".to_string() } else { self.names.get(m).unwrap_or("?").to_string() }).collect();
                list.sort();
                self.status = format!("{} members: {}", list.len(), list.join(", "));
            }
            "/rename" => self.group_action(&conv, GroupAction::Rename(arg)),
            "/add" | "/remove" if people.is_empty() => {
                self.status = format!("{cmd}: type @ and pick the people");
                return true;
            }
            "/add" => self.group_action(&conv, GroupAction::Add(people)),
            "/remove" => self.group_action(&conv, GroupAction::Remove(people)),
            _ => {
                // /leave: Enter twice
                if self.leave_armed.as_deref() != Some(conv.as_str()) {
                    self.leave_armed = Some(conv);
                    self.status = "Enter again to leave this group (you stop getting its messages)".into();
                    return true;
                }
                self.leave_armed = None;
                self.group_action(&conv, GroupAction::Leave);
            }
        }
        self.clear_input();
        true
    }

    /// The edited text replaces the message's (a reply keeps its quote);
    /// shown at once, put back if the server says no.
    pub(super) fn send_edit(&mut self, conv: String, old: Message) {
        if bubbles::is_scheduled(&old) {
            return self.send_scheduled_edit(old);
        }
        let original = old.content.clone().unwrap_or_default();
        let (body, mentions) = self.compose.d.to_html();
        let html = match html::reply_block(&original) {
            Some(quote) => format!("{quote}{body}"),
            None => body,
        };
        let Some(id) = old.id.clone() else { return };
        // the text before this edit, for its history (the sync may never
        // have seen it, when the edit comes right after sending)
        if let Some(cache) = &self.backend.cache {
            let _ = cache.keep_version(&conv, &old);
        }
        let mut new = old.clone();
        new.content = Some(html.clone());
        if let Some(p) = new.properties.as_object_mut() {
            p.insert("edittime".into(), json!(chrono::Utc::now().timestamp_millis().to_string()));
        }
        merge(self.history.entry(conv.clone()).or_default(), vec![new]);
        self.clear_input();
        let (b, tx, name) = (self.backend.clone(), self.tx.clone(), self.display_name.clone());
        tokio::spawn(async move {
            let res = async { b.client().await?.edit(&conv, &id, &html, &name, &mentions).await }.await;
            b.wake.notify_one();
            if let Err(e) = res {
                let _ = tx.send(Msg::ChangeFailed { conv, old: Box::new(old), error: format!("not edited: {e:#}") });
            }
        });
    }

    /// The HTML the message box would send now (without its images), and
    /// its `mentions` property.
    pub(super) fn draft_html(&self) -> (String, String) {
        let (body, mentions) = if self.compose.d.is_blank() { (String::new(), "[]".to_string()) } else { self.compose.d.to_html() };
        match &self.reply_to {
            Some(m) => {
                // their own name, never your nickname for them
                let mri = m.sender_mri().unwrap_or_default();
                let name = if mri == self.me {
                    self.display_name.clone()
                } else {
                    m.imdisplayname.clone().filter(|n| !n.is_empty()).or_else(|| self.names.real(mri).map(str::to_string)).unwrap_or_default()
                };
                (html::reply_with(&bubbles::key(m), m.sender_mri().unwrap_or_default(), &name, m.content.as_deref().unwrap_or(""), &body), mentions)
            }
            None => (body, mentions),
        }
    }

    /// `html` plus a box for each attached image, as their bubble shows
    /// them until the server's copy arrives.
    pub(super) fn with_image_boxes(&self, html: &str) -> String {
        self.attachments.iter().filter(|(_, image)| *image).fold(html.to_string(), |mut h, (p, _)| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            h.push_str(&format!(
                r#"<p><img src="" alt="{}" itemtype="http://schema.skype.com/AMSImage"></p>"#,
                html::escape(&name)
            ));
            h
        })
    }

    /// The non-image attachments as a `files` property, for the bubble shown
    /// before the server's copy (and the preview).
    pub(super) fn files_stub(&self) -> String {
        let list: Vec<serde_json::Value> = self
            .attachments
            .iter()
            .filter(|(_, image)| !image)
            .map(|(p, _)| json!({ "@type": "http://schema.skype.com/File", "fileName": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }))
            .collect();
        serde_json::Value::Array(list).to_string()
    }

    /// Alt+V: the clipboard's image, attached (saved to the private
    /// temporary folder; PowerShell on WSL takes a moment).
    pub(super) fn attach_clipboard(&mut self) {
        self.status = "reading the clipboard…".into();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let res = (|| {
                let bytes = crate::util::clipboard_image()?;
                let name = format!("pasted-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S"));
                let path = ttuyrmsh_core::media::image_dir()?.join(name);
                ttuyrmsh_core::session::write_private(&path, &bytes)?;
                Ok(path)
            })();
            let _ = tx.send(Msg::Status(String::new()));
            let _ = tx.send(Msg::Attach(res));
        });
    }

    /// Leaving the open chat for `to`: what was being written stays with
    /// its chat, and `to`'s comes back.
    pub(super) fn swap_draft(&mut self, to: &str) {
        let draft = Draft {
            compose: std::mem::take(&mut self.compose),
            formatting: std::mem::take(&mut self.formatting),
            reply_to: self.reply_to.take(),
            attachments: std::mem::take(&mut self.attachments),
        };
        let kept = !draft.compose.is_empty() || draft.reply_to.is_some() || !draft.attachments.is_empty();
        if let (Some(from), true) = (self.open.clone(), kept) {
            self.drafts.insert(from, draft);
        }
        self.mention_closed = None;
        self.popup = None;
        if let Some(d) = self.drafts.remove(to) {
            self.compose = d.compose;
            self.formatting = d.formatting;
            self.reply_to = d.reply_to;
            self.attachments = d.attachments;
        }
    }

    pub(super) fn clear_input(&mut self) {
        self.mention_closed = None;
        self.compose = Composer::default();
        self.popup = None;
        // back to one line, as Teams after sending
        self.formatting = false;
        self.scroll = 0;
    }

    /// Your own "typing…" for the open chat: sent while the draft changes
    /// (at most every `TYPING_EVERY`), cleared when the draft is emptied or
    /// you leave the chat without sending. Not for edits, `/commands` or
    /// chats that do not exist yet.
    pub(super) fn signal_typing(&mut self, before: Option<Vec<char>>) {
        let here = self
            .open
            .clone()
            .filter(|c| !is_panel(c) && !self.fresh.contains_key(c) && self.editing.is_none() && self.talkback.active.is_none());
        let draft = self.compose.text().iter().find(|c| !c.is_whitespace()).is_some_and(|&c| c != '/');
        let changed = before.is_some_and(|b| b != self.compose.text());
        if let Some((conv, at)) = self.my_typing.clone() {
            let stale = at.elapsed() >= TYPING_FOR;
            if stale || here.as_deref() != Some(conv.as_str()) || !draft {
                self.my_typing = None;
                if !stale {
                    self.send_typing(conv, false);
                }
            }
        }
        let (Some(conv), true, true) = (here, draft, changed) else { return };
        if self.my_typing.as_ref().is_some_and(|(_, at)| at.elapsed() < TYPING_EVERY) {
            return;
        }
        self.my_typing = Some((conv.clone(), std::time::Instant::now()));
        self.send_typing(conv, true);
    }

    pub(super) fn send_typing(&self, conv: String, still: bool) {
        let (b, name) = (self.backend.clone(), self.display_name.clone());
        tokio::spawn(async move {
            if let Ok(client) = b.client().await {
                let _ = client.typing(&conv, &name, still).await;
            }
        });
    }

    /// The @ being typed before the cursor: (its index, what follows it).
    /// Up to three words, so full names can be typed.
    pub(super) fn mention_query(&self) -> Option<(usize, String)> {
        let t = self.compose.text();
        let cursor = self.compose.cursor;
        let mut i = cursor;
        let mut spaces = 0;
        while i > 0 {
            let c = t[i - 1];
            if self.compose.d.marks[i - 1].mention > 0 {
                return None;
            }
            if c == '@' {
                let at = i - 1;
                let starts_word = at == 0 || t[at - 1].is_whitespace() || "([".contains(t[at - 1]);
                let q: String = t[i..cursor].iter().collect();
                return (starts_word && !q.is_empty() && !q.starts_with(' ') && self.mention_closed != Some(at)).then_some((at, q));
            }
            if c == '\n' || c == '`' || c == ttuyrmsh_core::draft::CELL {
                return None;
            }
            if c == ' ' {
                spaces += 1;
                if spaces > 2 {
                    return None;
                }
            }
            i -= 1;
        }
        None
    }

    /// People for the @ being typed: this chat's members first, then
    /// everyone else whose name is known; every typed word starts a word
    /// of the name (accents and case ignored).
    pub(super) fn mention_matches(&self) -> Vec<html::Mention> {
        let Some((_, q)) = self.mention_query() else { return Vec::new() };
        // @#tag: the tagged people in this chat, at once
        if let Some(tag) = q.strip_prefix('#') {
            return self.tag_mentions(&fold(tag));
        }
        let words: Vec<String> = fold(&q).split_whitespace().map(str::to_string).collect();
        let fits = |name: &str| {
            let name_words: Vec<String> = fold(name).split_whitespace().map(str::to_string).collect();
            words.iter().all(|w| name_words.iter().any(|n| n.starts_with(w.as_str())))
        };
        let open = self.open.as_deref().unwrap_or("");
        let mut members: Vec<String> = self.info.get(open).map(|i| i.thread.members.clone()).unwrap_or_default();
        members.extend(self.conv(open).and_then(|c| c.other_member(&self.me)));
        // who is outside the chat (a contact card) is known only once its
        // members are; your notes have no one else
        let known = open == ttuyrmsh_core::chatsvc::NOTES_ID || !members.is_empty();
        let mut out: Vec<html::Mention> = Vec::new();
        // a nickname finds them too; the mention carries their own name
        let mut add = |mri: &str, name: &str| {
            let nick = self.names.nick(mri);
            if mri != self.me && !name.is_empty() && (fits(name) || nick.is_some_and(&fits)) && !out.iter().any(|m| m.mri == mri) {
                let contact = known && !members.iter().any(|m| m == mri);
                out.push(html::Mention { name: name.to_string(), mri: mri.to_string(), contact });
            }
        };
        for m in &members {
            if let Some(n) = self.names.real(m) {
                add(m, n);
            }
        }
        let mut others: Vec<(&str, &str)> = self.names.iter().filter(|(m, _)| m.starts_with("8:orgid:")).collect();
        others.sort_by_key(|(_, n)| fold(n));
        for (m, n) in others {
            add(m, n);
        }
        // then the organization, best match first: the answer for this
        // query, else for the longest one before it while it comes
        let fq = fold(q.trim());
        let found = self
            .people_found
            .iter()
            .filter(|(k, _)| fq.starts_with(k.as_str()))
            .max_by_key(|(k, _)| k.len())
            .map(|(_, v)| v);
        for (m, n) in found.into_iter().flatten() {
            add(m, n);
        }
        out.truncate(6);
        out
    }

    /// Asks the organization for the @ being typed (2+ letters), one
    /// question at a time; answers are kept per query.
    pub(super) fn search_people(&mut self) {
        let q = match (&self.new_chat, &self.members) {
            (Some(n), _) if self.focus == Focus::NewChat => n.query.clone(),
            (_, Some(Members { mode: MembersMode::Add(q, _), .. })) if self.focus == Focus::Members => q.clone(),
            _ => match self.mention_query() {
                Some((_, q)) if !q.starts_with('#') => q,
                _ => return,
            },
        };
        let fq = fold(q.trim());
        if fq.chars().count() < 2 || self.people_found.contains_key(&fq) || self.people_asking.is_some() {
            return;
        }
        self.people_asking = Some(fq.clone());
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        let query = q.trim().to_string();
        tokio::spawn(async move {
            let res = async {
                let s = b.session.lock().await.clone();
                let found = ttuyrmsh_core::profiles::search(&b.http, &s, &query).await?;
                Ok(found.into_iter().filter_map(|p| Some((p.mri, p.display_name?))).collect())
            }
            .await;
            let _ = tx.send(Msg::People(fq, res));
        });
    }

    /// Enter on a suggestion: "@Name " in place of what was typed.
    pub(super) fn pick_mention(&mut self) {
        let found = self.mention_matches();
        let (Some((at, _)), false) = (self.mention_query(), found.is_empty()) else { return };
        let p = found[self.mention_sel % found.len()].clone();
        self.mention_sel = 0;
        if let Some(tag) = p.mri.strip_prefix('#') {
            let people = self.tagged_here(tag);
            let mut at = at;
            for (mri, name) in people {
                self.compose.put_mention(at, html::Mention { name, mri, contact: false });
                at = self.compose.cursor;
            }
            return;
        }
        self.compose.put_mention(at, p);
    }

    /// Ctrl+C / Ctrl+X on a selection in the message box.
    pub(super) fn copy_selection(&mut self, cut: bool) {
        let Some((a, b)) = self.compose.selection() else { return };
        let text: String = self.compose.text()[a..b].iter().map(|&c| if c == ttuyrmsh_core::draft::CELL { '\t' } else { c }).collect();
        self.status = match copy_to_clipboard(&text) {
            Ok(_) if cut => format!("cut {} characters", b - a),
            Ok(_) => format!("copied {} characters", b - a),
            Err(e) => format!("copy failed: {e:#}"),
        };
        if cut {
            self.compose.checkpoint(composer::Edit::None);
            self.compose.take_selection();
        }
    }

    /// The people for the @ being typed, in a row above the message box.
    pub(super) fn draw_suggestions(&mut self, f: &mut Frame, area: Rect) {
        if area.height == 0 {
            return;
        }
        let found = self.mention_matches();
        if !found.is_empty() {
            let sel = self.mention_sel % found.len();
            let mut spans = vec![Span::styled(" @ ", Style::new().fg(Color::Rgb(250, 180, 80)).add_modifier(Modifier::BOLD))];
            for (i, p) in found.iter().enumerate() {
                let st = if i == sel {
                    Style::new().bg(Color::Rgb(70, 80, 120)).fg(Color::White).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().bg(Color::Rgb(36, 40, 48)).fg(Color::Rgb(190, 195, 210))
                };
                let card = if p.contact { "🪪 " } else { "" };
                spans.push(Span::styled(format!(" {card}{} ", p.name), st));
                spans.push(Span::raw(" "));
            }
            f.render_widget(Paragraph::new(Line::from(spans)), area);
        }
    }
}
