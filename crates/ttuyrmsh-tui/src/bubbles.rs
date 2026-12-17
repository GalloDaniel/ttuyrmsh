//! Conversation rendering as chat bubbles, Teams style: others on the left,
//! you on the right, one bubble per message (so replies, forwards and
//! reactions clearly belong to one), and one name/time header per run of
//! messages from the same person less than 5 minutes apart.
//!
//! Bubbles are background-colored blocks. Outside compact mode a half-block
//! row (▄ above, ▀ below) in the bubble color rounds them off and leaves a
//! visible gap between consecutive bubbles.

use std::hash::{Hash, Hasher};

use ttuyrmsh_core::activity::{Activity, Importance};
use ttuyrmsh_core::chatsvc::Message;
use ttuyrmsh_core::html;
use ttuyrmsh_core::profiles::Names;
use ttuyrmsh_core::reactions::{emoji_for, QUICK};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ttuyrmsh_core::html::style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::util::{clock_time, day_label, day_of, wrap};

pub struct Opts<'a> {
    pub me: &'a str,
    /// your own display name
    pub me_name: &'a str,
    pub names: &'a Names,
    /// columns available
    pub width: usize,
    /// key (see `key`) of the selected message
    pub selected: Option<&'a str>,
    /// group chat or meeting: show names, color bubbles per person
    pub group: bool,
    /// no half-block padding rows
    pub compact: bool,
    /// the emoji picker, open under the selected message
    pub picker: Option<&'a crate::picker::Picker>,
    /// versions shown under the selected message: (message key, entries)
    pub history: Option<(&'a str, &'a [crate::diff::Entry])>,
    /// picking messages to forward: the keys picked (a box by each message)
    pub picked: Option<&'a std::collections::HashSet<String>>,
    /// ids of the chat's pinned messages (a 📌 under each)
    pub pinned: &'a [String],
    /// ids of saved messages (🔖 by their time) and of messages with an
    /// open reminder (⏰)
    pub saved: &'a std::collections::HashSet<String>,
    pub reminded: &'a std::collections::HashSet<String>,
    /// MRIs of who is typing now: a bubble of bouncing dots for each
    pub typing: &'a [String],
    /// animation step of those dots (one per `TYPING_FRAME_MS`)
    pub frame: usize,
    /// for the day separators ("Today", "Yesterday")
    pub today: chrono::NaiveDate,
    /// the read marker when the chat was opened unread (ms): a "New
    /// messages" line above what came after it
    pub read_up_to: Option<u64>,
    /// "Seen" (or "Seen by 2 of 4") under your message when it is the last
    pub seen: Option<&'a str>,
    /// room under each image for its preview (`--previews`)
    pub previews: bool,
    /// conversations with Claude about some of the messages: a bar along
    /// them (the width above leaves it 2 columns)
    pub frames: &'a [FrameMark],
}

/// A frame to draw: the messages it takes in (ids), whether the message
/// box talks to it, whether Claude is answering in it.
pub struct FrameMark {
    pub id: i64,
    pub first: u64,
    pub last: u64,
    pub active: bool,
    pub busy: bool,
}

/// The most rows and columns a preview takes.
pub const PREVIEW_ROWS: usize = 12;
pub const PREVIEW_COLS: usize = 40;

/// Columns and rows for an image of `size` pixels (cells are about twice
/// as tall as wide), within `room` columns.
pub fn preview_cells(size: Option<(u32, u32)>, room: usize) -> (usize, usize) {
    let cols = PREVIEW_COLS.min(room).max(4);
    let Some((w, h)) = size else { return (cols, PREVIEW_ROWS * 2 / 3) };
    let (w, h) = (w.max(1) as f64, h.max(1) as f64);
    let rows = (cols as f64 * h / w / 2.0).round() as usize;
    if rows > PREVIEW_ROWS {
        // tall: fewer columns
        ((PREVIEW_ROWS as f64 * 2.0 * w / h).round().max(4.0) as usize, PREVIEW_ROWS)
    } else {
        (cols, rows.max(2))
    }
}

/// How long each step of the typing dots lasts.
pub const TYPING_FRAME_MS: u64 = 220;

/// A reply quote's author that is not a name: some Teams clients send the
/// literal "Display Name".
pub use html::placeholder_author;

/// A link to a person (`person:<mri>`): a click opens your chat with them.
pub const PERSON_LINK: &str = "person:";

/// (itemid, mri) of each mention in a message's `mentions` property.
fn mention_mris(m: &Message) -> Vec<(String, String)> {
    m.mention_mris()
}

/// Stable identity of a message in the UI: the server id, or for local
/// echoes the client message id.
pub fn key(m: &Message) -> String {
    m.id.clone()
        .or_else(|| m.clientmessageid.clone())
        .unwrap_or_default()
}

/// Something clickable in the rendered conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// a message bubble (by `key`)
    Message(String),
    Reply(String),
    /// edit one of your own messages
    Edit(String),
    /// the ⋯ menu: forward, copy link, save, delete, mark unread…
    More(String),
    /// open the emoji picker on a message
    ReactMenu(String),
    /// toggle reaction `key` on message `msg`
    React { msg: String, key: String },
    /// a link in a message
    Link(String),
    /// an image in a message (its URL): download and open
    Image(String),
    /// (layout) the room for an image's preview, one per row; a click opens
    /// it as `Image` does
    Preview(String),
    /// a file's ⤓: download it (its address, its name)
    Download { url: String, name: String },
    /// a reply's quote: go to the quoted message (its id)
    Quoted(String),
    /// an author's name: their card (their MRI)
    Person(String),
    /// (layout only) a row of buttons: each one's columns and target
    Bar(Vec<(usize, usize, Target)>),
}

/// A clickable range: line index into `Rendered::lines`, columns [x0, x1).
#[derive(Debug, Clone)]
pub struct Hit {
    pub line: usize,
    pub x0: usize,
    pub x1: usize,
    pub target: Target,
}

pub struct Rendered {
    pub lines: Vec<Line<'static>>,
    /// lines of the selected message (bubble + action bar)
    pub selected: Option<(usize, usize)>,
    /// innermost targets last
    pub hits: Vec<Hit>,
    /// emoji per row in the open picker (its arrow keys move by this)
    pub picker_cols: usize,
    /// the "New messages" line, when drawn
    pub new_line: Option<usize>,
}

const MINE_BG: Color = Color::Rgb(54, 54, 96);
const MINE_NAME: Color = Color::Rgb(170, 170, 255);
const OTHER_BG: Color = Color::Rgb(46, 46, 46);
const OTHER_NAME: Color = Color::Rgb(190, 190, 190);
const DIM: Color = Color::Rgb(150, 150, 150);
/// keys in the action bar
const MARKER: Color = Color::Cyan;
/// action bar buttons
pub const BUTTON_BG: Color = Color::Rgb(52, 56, 66);
/// a button (action bar, header): gray box, the key in the accent, the label
pub const BUTTON: Style = Style::new().bg(BUTTON_BG);
pub const BUTTON_KEY: Style = BUTTON.fg(MARKER).add_modifier(Modifier::BOLD);
pub const BUTTON_LABEL: Style = BUTTON.fg(Color::Rgb(200, 200, 200));
/// the saved-message star
pub const SAVED_FG: Color = Color::Rgb(235, 130, 190);
/// ❤ where the terminal draws it as text (see tui::strip_vs16)
const HEART_FG: Color = Color::Rgb(235, 70, 80);
const LINK_FG: Color = Color::Rgb(135, 175, 255);
const CODE_FG: Color = Color::Rgb(240, 180, 140);
const MENTION_FG: Color = Color::Rgb(180, 160, 255);

/// (bubble background, name color) per person in group chats.
const GROUP_PALETTE: [(Color, Color); 7] = [
    (Color::Rgb(28, 60, 44), Color::Rgb(110, 205, 150)),
    (Color::Rgb(70, 50, 24), Color::Rgb(235, 175, 90)),
    (Color::Rgb(26, 48, 76), Color::Rgb(110, 170, 245)),
    (Color::Rgb(68, 32, 58), Color::Rgb(235, 125, 195)),
    (Color::Rgb(72, 34, 34), Color::Rgb(245, 125, 125)),
    (Color::Rgb(24, 60, 64), Color::Rgb(100, 205, 215)),
    (Color::Rgb(58, 58, 26), Color::Rgb(215, 215, 105)),
];

fn lift(c: Color) -> Color {
    match c {
        Color::Rgb(r, g, b) => Color::Rgb(
            r.saturating_add(22),
            g.saturating_add(22),
            b.saturating_add(22),
        ),
        c => c,
    }
}

fn darken(c: Color) -> Color {
    match c {
        Color::Rgb(r, g, b) => Color::Rgb(
            r.saturating_sub(16),
            g.saturating_sub(16),
            b.saturating_sub(16),
        ),
        c => c,
    }
}

/// Teams-style quote card for replies: an inset darker box with the accent
/// bar, "Name  dd/mm/yyyy hh:mm" on top and the quoted text below.
fn reply_rows(q: &html::ReplyQuote, bg: Color, accent: Color, max_inner: usize) -> Vec<Row> {
    let qbg = darken(bg);
    let when = q
        .message_id
        .as_deref()
        .and_then(|id| id.parse::<i64>().ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| t.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string())
        .unwrap_or_default();
    let room = max_inner.saturating_sub(3).max(8);
    // the author is cut so the date still fits; a date alone that does
    // not fit goes
    let author_room = room.saturating_sub(width_of(&when) + 2);
    let head = if author_room >= 4 {
        format!("{}  {when}", crate::util::fit(&q.author, author_room).trim_end())
    } else {
        crate::util::fit(&q.author, room).trim_end().to_string()
    };
    let mut content: Vec<(String, Style)> = vec![(head.trim().to_string(), Style::new().fg(DIM).bg(qbg))];
    let mut text: Vec<String> = q.text.lines().flat_map(|l| wrap(l, room)).collect();
    if text.len() > 3 {
        text.truncate(3);
        text[2].push('…');
    }
    content.extend(text.into_iter().map(|l| (l, Style::new().fg(Color::Rgb(225, 225, 225)).bg(qbg))));
    let box_w = content.iter().map(|(t, _)| width_of(t)).max().unwrap_or(0).min(room) + 3;
    // half a row of the box's color above and below: padding, as the
    // bubbles have
    let edge = |block: &str| Row::new(vec![Span::styled(block.repeat(box_w), Style::new().fg(qbg).bg(bg))], box_w);
    std::iter::once(edge("▄"))
        .chain(content.into_iter()
        .map(|(t, style)| {
            let w = width_of(&t);
            Row::new(
                vec![
                    Span::styled("▎", Style::new().fg(accent).bg(qbg)),
                    Span::styled(" ", Style::new().bg(qbg)),
                    Span::styled(t, style),
                    Span::styled(" ".repeat(box_w.saturating_sub(w + 2)), Style::new().bg(qbg)),
                ],
                box_w.max(w + 2),
            )
        }))
        .chain(std::iter::once(edge("▀")))
        .map(|mut r: Row| {
            // the whole box goes to the quoted message
            if let Some(id) = &q.message_id {
                r.hits.push((0, r.width, Target::Quoted(id.clone())));
            }
            r
        })
        .collect()
}

fn person_colors(sender: &str, mine: bool, group: bool) -> (Color, Color) {
    if mine {
        (MINE_BG, MINE_NAME)
    } else if group {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        sender.hash(&mut h);
        GROUP_PALETTE[(h.finish() % GROUP_PALETTE.len() as u64) as usize]
    } else {
        (OTHER_BG, OTHER_NAME)
    }
}

fn width_of(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// A row inside a bubble: spans (without padding), their width, and
/// clickable things in it as (x0, x1, target), columns from the row start.
#[derive(Default)]
struct Row {
    spans: Vec<Span<'static>>,
    width: usize,
    hits: Vec<(usize, usize, Target)>,
    /// part of a code block: padded to the block's width
    pre: bool,
    /// horizontal rule: drawn across the whole bubble
    rule: bool,
}

impl Row {
    fn new(spans: Vec<Span<'static>>, width: usize) -> Self {
        Row { spans, width, ..Row::default() }
    }
}

/// One char of formatted text and its `style` code.
type Cell = (char, u32);

/// A line of `html::to_rich` text -> styled chars (lines start plain).
fn parse_rich_line(line: &str) -> Vec<Cell> {
    let mut code = 0;
    // font color and highlight, from bit 16 (see `COLOR_SHIFT`)
    let mut colors = 0;
    let mut out = Vec::with_capacity(line.len());
    for c in line.chars() {
        if let Some(k) = style::of(c) {
            code = k;
        } else if let Some((fg, hl)) = style::colors(c) {
            colors = ((fg as u32) << 4 | hl as u32) << COLOR_SHIFT;
        } else {
            out.push((c, code | colors));
        }
    }
    out
}

/// Where a cell's code keeps (color << 4 | highlight).
const COLOR_SHIFT: u32 = 16;

/// Word wrap of styled chars at `width` columns. Runs of spaces are kept
/// (code indentation) except where a line breaks; words longer than a line
/// are split.
fn wrap_cells(cells: &[Cell], width: usize) -> Vec<Vec<Cell>> {
    let width = width.max(1);
    let cw = |c: char| UnicodeWidthChar::width(c).unwrap_or(0);
    let mut lines = Vec::new();
    let mut line: Vec<Cell> = Vec::new();
    let mut lw = 0;
    let mut i = 0;
    while i < cells.len() {
        let space = cells[i].0 == ' ';
        let mut j = i;
        while j < cells.len() && (cells[j].0 == ' ') == space {
            j += 1;
        }
        let tok = &cells[i..j];
        let tw: usize = tok.iter().map(|c| cw(c.0)).sum();
        if lw + tw <= width {
            line.extend_from_slice(tok);
            lw += tw;
        } else if space {
            // break at the spaces, dropping them
            lines.push(std::mem::take(&mut line));
            lw = 0;
        } else if tw <= width {
            while line.last().is_some_and(|c| c.0 == ' ') {
                line.pop();
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            line.extend_from_slice(tok);
            lw = tw;
        } else {
            for &c in tok {
                let w = cw(c.0);
                if lw + w > width && !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                    lw = 0;
                }
                line.push(c);
                lw += w;
            }
        }
        i = j;
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

fn cell_style(code: u32, base: Style, bg: Color) -> Style {
    let mut st = base;
    for (flag, modifier) in [
        (style::BOLD, Modifier::BOLD),
        (style::ITALIC, Modifier::ITALIC),
        (style::UNDERLINE, Modifier::UNDERLINED),
        (style::STRIKE, Modifier::CROSSED_OUT),
    ] {
        if code & flag != 0 {
            st = st.add_modifier(modifier);
        }
    }
    if code & style::PRE != 0 {
        st = st.bg(darken(bg));
    } else if code & style::CODE != 0 {
        st = st.bg(darken(bg)).fg(CODE_FG);
    }
    let (fg, hl) = ((code >> (COLOR_SHIFT + 4)) & 0xF, (code >> COLOR_SHIFT) & 0xF);
    if fg > 0 {
        st = st.fg(crate::composer::color_of(fg as u8));
    }
    if hl > 0 {
        st = st.bg(crate::composer::highlight_of(hl as u8)).fg(Color::Rgb(20, 20, 20));
    }
    if code & style::MENTION != 0 {
        st = st.fg(MENTION_FG).add_modifier(Modifier::BOLD);
    }
    if code & style::IMAGE != 0 {
        // a box like the reaction chips
        st = Style::new().bg(lift(bg)).fg(Color::Rgb(225, 225, 225));
    } else if style::link(code).is_some() && !style::is_mention(code) {
        st = st.fg(LINK_FG).add_modifier(Modifier::UNDERLINED);
    }
    st
}

/// A row of styled chars after `prefix` (already `prefix_w` wide); links
/// become click targets.
fn styled_row(
    mut prefix: Vec<Span<'static>>,
    prefix_w: usize,
    cells: &[Cell],
    base: Style,
    bg: Color,
    links: &[String],
) -> Row {
    let mut width = prefix_w;
    let mut hits = Vec::new();
    let mut start = 0;
    while start < cells.len() {
        let code = cells[start].1;
        let mut end = start;
        while end < cells.len() && cells[end].1 == code {
            end += 1;
        }
        let text: String = cells[start..end].iter().map(|c| c.0).collect();
        let w = width_of(&text);
        if let Some(url) = style::link(code).and_then(|i| links.get(i)) {
            let target = if code & style::IMAGE != 0 {
                Target::Image(url.clone())
            } else {
                Target::Link(url.clone())
            };
            hits.push((width, width + w, target));
        }
        prefix.push(Span::styled(text, cell_style(code, base, bg)));
        width += w;
        start = end;
    }
    let pre = cells.first().is_some_and(|c| c.1 & style::PRE != 0);
    Row { spans: prefix, width, hits, pre, rule: false }
}

/// Code blocks: a box in a darker shade, as wide as its widest line.
fn pad_code_blocks(rows: &mut [Row], bg: Color) {
    let code_bg = Style::new().bg(darken(bg));
    let mut i = 0;
    while i < rows.len() {
        if !rows[i].pre {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < rows.len() && rows[j].pre {
            j += 1;
        }
        let block_w = rows[i..j].iter().map(|r| r.width).max().unwrap_or(0);
        for row in &mut rows[i..j] {
            row.spans.insert(0, Span::styled(" ", code_bg));
            for hit in &mut row.hits {
                hit.0 += 1;
                hit.1 += 1;
            }
            row.spans.push(Span::styled(" ".repeat(block_w - row.width + 1), code_bg));
            row.width = block_w + 2;
        }
        i = j;
    }
}

/// A block of a message, as Teams spaces them: a blank row goes between
/// two of different kinds (not between paragraphs).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Block {
    Text,
    Bullets,
    Numbers,
    Quote,
    Code,
    Table,
}

impl Block {
    /// A line of `to_rich`'s text; None when blank. An indented list item
    /// belongs to the list above it: `last`.
    fn of(raw: &str, last: Option<Block>) -> Option<Block> {
        if raw.starts_with(html::TABLE_ROW) {
            return Some(Block::Table);
        }
        let cells = parse_rich_line(raw);
        if cells.first().is_some_and(|c| c.1 & style::PRE != 0) {
            return Some(Block::Code);
        }
        let plain: String = cells.iter().map(|c| c.0).collect();
        let text = plain.trim_start();
        if text.is_empty() {
            return None;
        }
        if plain.starts_with('>') {
            return Some(Block::Quote);
        }
        let numbered = text.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        let list = if numbered { Some(Block::Numbers) } else { text.starts_with("• ").then_some(Block::Bullets) };
        match (list, last) {
            (Some(_), Some(l @ (Block::Bullets | Block::Numbers))) if plain.starts_with(' ') => Some(l),
            (Some(l), _) => Some(l),
            _ => Some(Block::Text),
        }
    }
}

/// Rows for a message's HTML (no reply quote, no forwards) in a bubble of
/// color `bg`; `people`: mention item ids and their MRIs.
#[allow(clippy::too_many_arguments)]
fn rich_rows(
    body: &str,
    people: &[(String, String)],
    max_inner: usize,
    text_style: Style,
    dim: Style,
    accent: Color,
    bg: Color,
    previews: bool,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut rich = html::to_rich(body);
    // mentions: `mention:<itemid>` -> `person:<mri>`, a click opens your
    // chat with them
    for l in rich.links.iter_mut() {
        if let Some(item) = l.strip_prefix(html::MENTION_LINK) {
            *l = people.iter().find(|(i, _)| i == item).map_or_else(String::new, |(_, mri)| format!("{PERSON_LINK}{mri}"));
        }
    }
    // a message that is only a file has no text: no empty line above the chip
    let lines: Vec<&str> = if rich.text.trim().is_empty() { Vec::new() } else { rich.text.split('\n').collect() };
    let mut i = 0;
    // the kind of the last block, for a blank row between different ones
    let mut last: Option<Block> = None;
    while i < lines.len() {
        let raw = lines[i];
        i += 1;
        let kind = Block::of(raw, last);
        if let Some(k) = kind {
            if last.is_some_and(|l| l != k && (l, k) != (Block::Text, Block::Text)) && rows.last().is_some_and(|r: &Row| r.width > 0) {
                rows.push(Row::default());
            }
            last = Some(k);
        }
        if raw.starts_with(html::TABLE_ROW) {
            // the whole table at once: columns need every row
            let mut table = vec![raw];
            while i < lines.len() && lines[i].starts_with(html::TABLE_ROW) {
                table.push(lines[i]);
                i += 1;
            }
            rows.extend(table_rows(&table, max_inner, text_style, bg, &rich.links));
            continue;
        }
        let cells = parse_rich_line(raw);
        let plain: String = cells.iter().map(|c| c.0).collect();
        if plain.starts_with('>') {
            let skip = cells.iter().take_while(|c| c.0 == '>' || c.0 == ' ').count();
            let quote_base = dim.add_modifier(Modifier::ITALIC);
            for l in wrap_cells(&cells[skip..], max_inner.saturating_sub(2)) {
                rows.push(styled_row(
                    vec![Span::styled("▎ ", Style::new().fg(accent).bg(bg))],
                    2,
                    &l,
                    quote_base,
                    bg,
                    &rich.links,
                ));
            }
        } else if plain == "──────────" {
            rows.push(Row { rule: true, width: 10, ..Row::default() });
        } else {
            let is_pre = cells.first().is_some_and(|c| c.1 & style::PRE != 0);
            // code lines leave room for the block's padding
            let room = if is_pre { max_inner.saturating_sub(2) } else { max_inner };
            for l in wrap_cells(&cells, room) {
                let mut row = styled_row(Vec::new(), 0, &l, text_style, bg, &rich.links);
                // a blank line inside a code block stays in the block
                row.pre |= is_pre;
                // an image alone on its line: padded, as the file cards
                let image_only = l.iter().any(|c| c.1 & style::IMAGE != 0)
                    && l.iter().all(|c| c.1 & style::IMAGE != 0 || c.0.is_whitespace());
                if image_only {
                    rows.extend(padded_row(row, bg));
                    // the preview's room, below: Teams' own images only
                    // (their reduced views), never a GIF
                    let link = l.iter().find_map(|c| (c.1 & style::IMAGE != 0).then(|| style::link(c.1)).flatten());
                    let gif = plain.contains("GIF");
                    if let Some(i) = link.filter(|_| previews && !gif) {
                        if let Some(url) = rich.links.get(i).filter(|u| ttuyrmsh_core::media::is_teams_media(u)) {
                            let (cols, n) = preview_cells(rich.image_sizes.get(&i).copied(), max_inner);
                            for _ in 0..n {
                                let mut r = Row::new(vec![Span::styled(" ".repeat(cols), Style::new().bg(bg))], cols);
                                r.hits.push((0, cols, Target::Preview(url.clone())));
                                rows.push(r);
                            }
                        }
                    }
                } else {
                    rows.push(row);
                }
            }
        }
    }
    pad_code_blocks(&mut rows, bg);
    rows
}

/// A forwarded message as Teams shows it: an inset box like the reply
/// quote's, "↪ Name" on top and the whole message below.
fn forward_rows(who: &str, inner: &str, people: &[(String, String)], bg: Color, accent: Color, max_inner: usize) -> Vec<Row> {
    let qbg = darken(bg);
    let room = max_inner.saturating_sub(3).max(8);
    let head = format!("↪ {}", crate::util::fit(who, room.saturating_sub(2)).trim_end());
    let mut inside = vec![Row::new(vec![Span::styled(head.clone(), Style::new().fg(DIM).bg(qbg))], width_of(&head))];
    let text = Style::new().fg(Color::Rgb(225, 225, 225)).bg(qbg);
    inside.extend(rich_rows(inner, people, room, text, Style::new().fg(DIM).bg(qbg), accent, qbg, false));
    let box_w = inside.iter().map(|r| r.width).max().unwrap_or(0).min(room) + 3;
    let edge = |block: &str| Row::new(vec![Span::styled(block.repeat(box_w), Style::new().fg(qbg).bg(bg))], box_w);
    let mut out = vec![edge("▄")];
    for mut r in inside {
        if r.rule {
            r.spans = vec![Span::styled("─".repeat(box_w - 3), Style::new().fg(DIM).bg(qbg))];
            r.width = box_w - 3;
        }
        let mut spans = vec![Span::styled("▎", Style::new().fg(accent).bg(qbg)), Span::styled(" ", Style::new().bg(qbg))];
        spans.append(&mut r.spans);
        spans.push(Span::styled(" ".repeat(box_w.saturating_sub(r.width + 2)), Style::new().bg(qbg)));
        let hits = r.hits.into_iter().map(|(a, b, t)| (a + 2, b + 2, t)).collect();
        out.push(Row { spans, width: box_w.max(r.width + 2), hits, pre: false, rule: false });
    }
    out.push(edge("▀"));
    out
}

/// What goes by a message's time at the top: "(edited)", 🔖 when saved,
/// ⏰ with a reminder (empty when none).
fn marks(m: &Message, o: &Opts) -> String {
    let id = m.id.as_deref().unwrap_or("");
    let mut v = Vec::new();
    if m.is_edited() && !m.is_removed() {
        v.push("(edited)");
    }
    if o.saved.contains(id) {
        v.push("🔖");
    }
    if o.reminded.contains(id) {
        v.push("⏰");
    }
    v.iter().map(|x| format!(" {x}")).collect()
}

/// `row` with half a row of each span's background above and below it
/// (spans in the bubble's color `bg` stay blank): a card's padding.
fn padded_row(row: Row, bg: Color) -> [Row; 3] {
    let edge = |block: &str| Row {
        spans: row
            .spans
            .iter()
            .map(|s| {
                let w = width_of(&s.content);
                match s.style.bg {
                    Some(c) if c != bg => Span::styled(block.repeat(w), Style::new().fg(c).bg(bg)),
                    _ => Span::styled(" ".repeat(w), Style::new().bg(bg)),
                }
            })
            .collect(),
        width: row.width,
        ..Row::default()
    };
    let (top, bottom) = (edge("▄"), edge("▀"));
    [top, row, bottom]
}

/// Rows for one message inside a bubble of color `bg`.
fn message_rows(m: &Message, o: &Opts, bg: Color, accent: Color, max_inner: usize) -> Vec<Row> {
    let dim = Style::new().fg(DIM).bg(bg);
    let state = m.properties.get("ttuyrmsh").and_then(|v| v.as_str());
    let text_style = match state {
        Some("pending") => Style::new().fg(DIM).bg(bg),
        Some("failed") => Style::new().fg(Color::LightRed).bg(bg),
        _ => Style::new().bg(bg),
    };
    let mut rows = Vec::new();
    if m.is_removed() {
        // 🗑 is a text-style emoji: counted one column, drawn two by most
        // terminals, so one more space keeps the gap
        let t = "🗑  message deleted";
        return vec![Row::new(vec![Span::styled(t, dim.add_modifier(Modifier::ITALIC))], width_of(t))];
    }

    if let Some(imp) = m.importance() {
        let (t, fg) = match imp {
            Importance::High => ("❗ IMPORTANT", Color::Rgb(240, 150, 80)),
            Importance::Urgent => ("❗❗ URGENT", Color::Rgb(250, 90, 90)),
        };
        rows.push(Row::new(vec![Span::styled(t, Style::new().fg(fg).bg(bg).add_modifier(Modifier::BOLD))], width_of(t)));
    }
    let card = m.card_html();
    let content = card.as_deref().or(m.content.as_deref()).unwrap_or("");
    let body = match html::split_reply(content) {
        Some((mut quote, rest)) => {
            // some clients send "Display Name" for the author: the name
            // comes from their MRI then
            if placeholder_author(&quote.author) {
                quote.author = match quote.author_mri.as_deref() {
                    Some(m) if m == o.me && !o.me_name.is_empty() => o.me_name.to_string(),
                    Some(m) => o.names.get(m).unwrap_or("someone").to_string(),
                    None => "someone".to_string(),
                };
            }
            rows.extend(reply_rows(&quote, bg, accent, max_inner));
            rows.push(Row::default());
            rest
        }
        None => content.to_string(),
    };
    // forwarded messages: boxes after the comment, as Teams shows them
    let (body, forwards) = html::split_forwards(&body);
    let people = mention_mris(m);
    rows.extend(rich_rows(&body, &people, max_inner, text_style, dim, accent, bg, o.previews));
    let senders = m.forwarded_senders();
    for (n, inner) in forwards.iter().enumerate() {
        if !rows.is_empty() {
            rows.push(Row::default());
        }
        let who = match senders.get(n).map(String::as_str) {
            Some(s) if s == o.me => "you",
            Some(s) => o.names.get(s).unwrap_or("someone"),
            None => "someone",
        };
        rows.extend(forward_rows(who, inner, &people, bg, accent, max_inner));
    }
    // link cards, as one quiet line each ("▎ site · title"): a click opens it
    for c in ttuyrmsh_core::links::previews(m).into_iter().take(2) {
        let what = match (&c.site, &c.title) {
            (Some(site), Some(t)) => format!("{site} · {t}"),
            (_, Some(t)) => t.clone(),
            (Some(site), None) => format!("{site} · {}", c.description.clone().unwrap_or_default()),
            (None, None) => c.description.clone().unwrap_or_default(),
        };
        let label = format!(" {} ", crate::util::fit(&what, max_inner.saturating_sub(4)).trim_end());
        let w = width_of(&label) + 1;
        let spans = vec![Span::styled("▎", Style::new().fg(accent).bg(bg)), Span::styled(label, dim.bg(bg))];
        rows.extend(padded_row(Row { spans, width: w, hits: vec![(0, w, Target::Link(c.url))], pre: false, rule: false }, bg));
    }
    let files = m.files();
    if !files.is_empty() && !rows.is_empty() {
        // a blank line between the text and the attachments
        rows.push(Row::default());
    }
    for f in files {
        // "📎 name" as a card: a click opens it (signed-in browser window),
        // ⤓ beside it downloads it
        let label = format!(" 📎 {} ", crate::util::fit(&f.name, max_inner.saturating_sub(9)).trim_end());
        let w = width_of(&label);
        let style = Style::new().bg(lift(bg)).fg(LINK_FG);
        let mut spans = vec![Span::styled(label, style)];
        let mut hits = Vec::new();
        let mut width = w;
        if let Some(url) = f.url {
            hits.push((0, w, Target::Link(url.clone())));
            spans.push(Span::styled(" ", Style::new().bg(bg)));
            spans.push(Span::styled(" ⤓ ", Style::new().bg(lift(bg)).fg(Color::Rgb(225, 225, 225))));
            hits.push((w + 1, w + 4, Target::Download { url, name: f.name.clone() }));
            width += 4;
        }
        let row = Row { spans, width, hits, pre: false, rule: false };
        rows.extend(padded_row(row, bg));
    }
    if rows.is_empty() {
        rows.push(Row::default());
    }
    if state == Some("failed") {
        rows.push(Row::new(
            vec![Span::styled("(not sent)", Style::new().fg(Color::LightRed).bg(bg))],
            10,
        ));
    }

    rows
}

/// A table: columns as wide as their widest cell, narrowed (widest first)
/// to fit the bubble, cells wrapped inside them, drawn with box lines; a
/// rule under the first row (the header).
fn table_rows(lines: &[&str], max_inner: usize, base: Style, bg: Color, links: &[String]) -> Vec<Row> {
    let trim = |c: &[Cell]| -> Vec<Cell> {
        let start = c.iter().position(|x| x.0 != ' ').unwrap_or(c.len());
        let end = c.iter().rposition(|x| x.0 != ' ').map_or(start, |e| e + 1);
        c[start..end.max(start)].to_vec()
    };
    let table: Vec<Vec<Vec<Cell>>> = lines
        .iter()
        .map(|l| {
            let cells: Vec<Cell> = parse_rich_line(l).into_iter().filter(|c| c.0 != html::TABLE_ROW).collect();
            cells.split(|c| c.0 == html::TABLE_CELL).map(trim).collect()
        })
        .collect();
    let ncols = table.iter().map(Vec::len).max().unwrap_or(1).max(1);
    if 3 * ncols + 3 * ncols + 1 > max_inner {
        // not even 3 columns per cell fit: rows as text, cells split by │
        let mut rows = Vec::new();
        for row in &table {
            let mut line: Vec<Cell> = Vec::new();
            for (i, cell) in row.iter().enumerate() {
                if i > 0 {
                    line.extend(" │ ".chars().map(|c| (c, 0)));
                }
                line.extend(cell.iter().copied());
            }
            for l in wrap_cells(&line, max_inner) {
                rows.push(styled_row(Vec::new(), 0, &l, base, bg, links));
            }
        }
        return rows;
    }
    let cw = |c: &[Cell]| c.iter().map(|x| UnicodeWidthChar::width(x.0).unwrap_or(0)).sum::<usize>();
    let mut widths = vec![1usize; ncols];
    for row in &table {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cw(cell));
        }
    }
    // "│ a │ b │": 3 columns of border per column, plus one
    let room = max_inner.saturating_sub(3 * ncols + 1).max(ncols * 3);
    while widths.iter().sum::<usize>() > room {
        let (i, w) = widths.iter().enumerate().max_by_key(|(_, w)| **w).map(|(i, w)| (i, *w)).unwrap_or((0, 0));
        if w <= 3 {
            break;
        }
        widths[i] -= 1;
    }
    let line_st = Style::new().fg(DIM).bg(bg);
    let rule = |l: &str, m: &str, r: &str| -> Row {
        let line = if l == "╞" { "═" } else { "─" };
        let mut t = l.to_string();
        for (i, w) in widths.iter().enumerate() {
            if i > 0 {
                t.push_str(m);
            }
            t.push_str(&line.repeat(w + 2));
        }
        t.push_str(r);
        let w = width_of(&t);
        Row::new(vec![Span::styled(t, line_st)], w)
    };
    let mut rows = vec![rule("┌", "┬", "┐")];
    for (r, row) in table.iter().enumerate() {
        let wrapped: Vec<Vec<Vec<Cell>>> = (0..ncols)
            .map(|i| row.get(i).map_or_else(|| vec![Vec::new()], |c| wrap_cells(c, widths[i])))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
        for k in 0..height {
            let mut spans = Vec::new();
            let mut hits = Vec::new();
            let mut x = 0;
            for (i, cell) in wrapped.iter().enumerate() {
                let sep = if i == 0 { "│ " } else { " │ " };
                spans.push(Span::styled(sep, line_st));
                x += width_of(sep);
                let part = cell.get(k).cloned().unwrap_or_default();
                let inner = styled_row(Vec::new(), 0, &part, base, bg, links);
                hits.extend(inner.hits.into_iter().map(|(a, b, t)| (x + a, x + b, t)));
                spans.extend(inner.spans);
                spans.push(Span::styled(" ".repeat(widths[i].saturating_sub(inner.width)), Style::new().bg(bg)));
                x += widths[i];
            }
            spans.push(Span::styled(" │", line_st));
            x += 2;
            rows.push(Row { spans, width: x, hits, pre: false, rule: false });
        }
        if r + 1 < table.len() {
            // the header's rule is doubled; one between every other row
            rows.push(if r == 0 { rule("╞", "╪", "╡") } else { rule("├", "┼", "┤") });
        }
    }
    rows.push(rule("└", "┴", "┘"));
    rows
}

/// Appends one bubble: optional ▄ edge, padded rows, optional ▀ edge.
fn draw_bubble(
    out: &mut Rendered,
    rows: Vec<Row>,
    msg: &str,
    mine: bool,
    bg: Color,
    o: &Opts,
) -> usize {
    let inner_w = rows.iter().map(|r| r.width).max().unwrap_or(1).max(1);
    let bubble_w = inner_w + 2;
    // others: 1 col margin on the left (4 with the pick boxes); mine:
    // flush right with 1 col margin
    let lead = if mine { o.width.saturating_sub(bubble_w + 1) } else if o.picked.is_some() { 4 } else { 1 };
    let start = out.lines.len();
    let frame = |middle: Vec<Span<'static>>| -> Line<'static> {
        let mut spans = vec![Span::raw(" ".repeat(lead))];
        spans.extend(middle);
        Line::from(spans)
    };
    // picking: a box by the message's first line, on the pane's left
    let pick_line = start + !o.compact as usize;
    let pick_box = o.picked.map(|p| {
        let on = p.contains(msg);
        let st = if on { Style::new().fg(MARKER).add_modifier(Modifier::BOLD) } else { Style::new().fg(DIM) };
        Span::styled(if on { "☑" } else { "☐" }, st)
    });
    if !o.compact {
        out.lines.push(frame(vec![Span::styled("▄".repeat(bubble_w), Style::new().fg(bg))]));
    }
    let mut inner_hits = Vec::new();
    for row in rows {
        let line = out.lines.len();
        inner_hits.extend(row.hits.into_iter().map(|(x0, x1, target)| Hit {
            line,
            x0: lead + 1 + x0,
            x1: lead + 1 + x1,
            target,
        }));
        let middle = if row.rule {
            vec![
                Span::styled(" ", Style::new().bg(bg)),
                Span::styled("─".repeat(inner_w), Style::new().fg(DIM).bg(bg)),
                Span::styled(" ", Style::new().bg(bg)),
            ]
        } else {
            let mut middle = vec![Span::styled(" ", Style::new().bg(bg))];
            middle.extend(row.spans);
            middle.push(Span::styled(" ".repeat(inner_w - row.width + 1), Style::new().bg(bg)));
            middle
        };
        let mut l = frame(middle);
        if let Some(b) = pick_box.clone().filter(|_| line == pick_line && lead >= 3) {
            // " ☐" in the margin's first columns
            l.spans.splice(0..1, [Span::raw(" "), b, Span::raw(" ".repeat(lead - 2))]);
        }
        out.lines.push(l);
    }
    if !o.compact {
        out.lines.push(frame(vec![Span::styled("▀".repeat(bubble_w), Style::new().fg(bg))]));
    }
    for line in start..out.lines.len() {
        out.hits.push(Hit { line, x0: lead, x1: lead + bubble_w, target: Target::Message(msg.to_string()) });
    }
    out.hits.extend(inner_hits);
    lead
}

/// The line under a bubble, from the bubble's left edge. Not selected:
/// the message's reactions as chips in the bubble's color (yours
/// highlighted). Selected: the same chips, then a bar as in Teams: the
/// quick reactions, ☺+ (every emoji), ❝ reply (✎ edit on your own) and
/// ⋯ (the rest, in a menu). Each item is clickable as a whole.
fn under_bubble(out: &mut Rendered, m: &Message, left: usize, selected: bool, bg: Color, accent: Color, o: &Opts) {
    let msg = key(m);
    let reactions = m.reactions();
    let (button, key_st, label) = (BUTTON, BUTTON_KEY, BUTTON_LABEL);
    let heart = |emoji: &str, st: Style| if emoji.starts_with('❤') { st.fg(HEART_FG) } else { st };
    let chip = |emoji: String, n: usize, by_me: bool| -> Vec<Span<'static>> {
        let st = if by_me {
            Style::new().bg(lift(lift(bg))).fg(accent).add_modifier(Modifier::BOLD)
        } else {
            Style::new().bg(bg).fg(Color::Rgb(225, 225, 225))
        };
        // a custom emoji with no picture shows its :name:, which can be
        // wider than a narrow pane
        let room = o.width.saturating_sub(8).max(3);
        let emoji = if width_of(&emoji) > room { crate::util::fit(&emoji, room).trim_end().to_string() } else { emoji };
        let e = Span::styled(emoji.clone(), heart(&emoji, st));
        vec![Span::styled(" ", st), e, Span::styled(format!(" {n} "), st)]
    };
    // pinned, then the reactions, in the same place selected or not
    let pin = m.id.as_ref().is_some_and(|id| o.pinned.contains(id));
    let pin = pin.then(|| (vec![Span::styled(" 📌 ", Style::new().bg(bg))], Target::Message(msg.clone())));
    let mut items: Vec<(Vec<Span<'static>>, Target)> = pin.into_iter().collect();
    items.extend(reactions
        .iter()
        .map(|r| {
            let by_me = r.users.iter().any(|u| u == o.me);
            (chip(emoji_for(&r.key), r.users.len(), by_me), Target::React { msg: msg.clone(), key: r.key.clone() })
        }));
    if selected {
        let mut push = |spans: Vec<Span<'static>>, target: Target| {
            let mut v = vec![Span::styled(" ", button)];
            v.extend(spans);
            v.push(Span::styled(" ", button));
            items.push((v, target));
        };
        if m.is_removed() {
            // only its history is left: in the ⋯ menu, as for the others
            push(vec![Span::styled("⋯", key_st)], Target::More(msg.clone()));
            return finish_under(out, items, left, !o.compact, o);
        }
        if is_scheduled(m) {
            // not sent yet: no reactions or replies, change it or cancel it
            push(vec![Span::styled("✎", label)], Target::Edit(msg.clone()));
            push(vec![Span::styled("⋯", key_st)], Target::More(msg.clone()));
            return finish_under(out, items, left, !o.compact, o);
        }
        // one bar: the quick reactions, then the buttons
        let mut bar: Vec<Span<'static>> = Vec::new();
        let mut targets = Vec::new();
        let mut x = 0;
        let mut add = |bar: &mut Vec<Span<'static>>, spans: Vec<Span<'static>>, target: Option<Target>| {
            let w: usize = spans.iter().map(|s| width_of(&s.content)).sum();
            if let Some(t) = target {
                targets.push((x, x + w, t));
            }
            x += w;
            bar.extend(spans);
        };
        let sep = Style::new().bg(BUTTON_BG).fg(Color::Rgb(90, 94, 106));
        add(&mut bar, vec![Span::styled(" ", button)], None);
        for (k, _) in QUICK.iter().take(4) {
            let e = emoji_for(k);
            let mine = reactions.iter().any(|r| r.key == *k && r.users.iter().any(|u| u == o.me));
            let st = if mine { button.bg(lift(BUTTON_BG)) } else { button };
            add(&mut bar, vec![Span::styled(" ", st), Span::styled(e.clone(), heart(&e, st)), Span::styled(" ", st)], Some(Target::React { msg: msg.clone(), key: k.to_string() }));
        }
        add(&mut bar, vec![Span::styled(" ☺+ ", label)], Some(Target::ReactMenu(msg.clone())));
        add(&mut bar, vec![Span::styled("│", sep)], None);
        if is_own(m, o.me) {
            add(&mut bar, vec![Span::styled(" ✎ ", label)], Some(Target::Edit(msg.clone())));
        } else {
            add(&mut bar, vec![Span::styled(" ❝ ", label)], Some(Target::Reply(msg.clone())));
        }
        add(&mut bar, vec![Span::styled(" ⋯ ", key_st), Span::styled(" ", button)], Some(Target::More(msg.clone())));
        items.push((bar, Target::Bar(targets)));
    }
    // padded selected or not, as Teams' reaction pills
    finish_under(out, items, left, !o.compact, o);
}

/// Lays out the items under a bubble: one line, wrapped when needed.
/// `padded`: half a row of each item's background above and below it
/// (▄ / ▀), as the bubbles have, so a bar does not hug its text.
fn finish_under(out: &mut Rendered, items: Vec<(Vec<Span<'static>>, Target)>, left: usize, padded: bool, o: &Opts) {
    if items.is_empty() {
        return;
    }
    let gap = 1;
    let width_of_item = |spans: &[Span]| spans.iter().map(|s| width_of(&s.content)).sum::<usize>();
    let width: usize = items.iter().map(|(spans, _)| width_of_item(spans)).sum::<usize>() + gap * (items.len() - 1);
    // from the bubble's left edge; pulled left when it would not fit; past
    // the pane's right edge, the items go on on the next line
    let start = left.min(o.width.saturating_sub(width + 1)).max(1);
    let end = o.width.saturating_sub(1);
    // rows of (spans, hits as (x0, x1, target))
    let mut rows: Vec<(Vec<Span<'static>>, Vec<(usize, usize, Target)>)> = Vec::new();
    let mut x = start;
    let mut spans = vec![Span::raw(" ".repeat(x))];
    let mut hits = Vec::new();
    for (item, target) in items {
        let w = width_of_item(&item);
        if x > start && x + gap + w > end {
            rows.push((std::mem::take(&mut spans), std::mem::take(&mut hits)));
            x = start;
            spans.push(Span::raw(" ".repeat(x)));
        } else if x > start {
            spans.push(Span::raw(" ".repeat(gap)));
            x += gap;
        }
        match target {
            // a bar: one hit per button
            Target::Bar(parts) => hits.extend(parts.into_iter().map(|(a, b, t)| (x + a, x + b, t))),
            target => hits.push((x, x + w, target)),
        }
        x += w;
        spans.extend(item);
    }
    rows.push((spans, hits));
    // the same columns in half blocks of each span's background
    let edge = |spans: &[Span<'static>], block: &str| -> Line<'static> {
        Line::from(
            spans
                .iter()
                .map(|s| {
                    let w = width_of(&s.content);
                    match s.style.bg {
                        Some(bg) => Span::styled(block.repeat(w), Style::new().fg(bg)),
                        None => Span::raw(" ".repeat(w)),
                    }
                })
                .collect::<Vec<_>>(),
        )
    };
    for (n, (spans, hits)) in rows.into_iter().enumerate() {
        if padded && n == 0 && out.lines.last().is_some_and(is_bottom_edge) {
            // the bubble's ▀ edge and the items' ▄ edge share one row: no
            // gap between the bubble and its reactions or bar
            let last = out.lines.pop().unwrap();
            out.lines.push(merge_edges(&last, &spans));
        } else if padded {
            out.lines.push(edge(&spans, "▄"));
        }
        let line = out.lines.len();
        out.hits.extend(hits.into_iter().map(|(x0, x1, target)| Hit { line, x0, x1, target }));
        let bottom = padded.then(|| edge(&spans, "▀"));
        out.lines.push(Line::from(spans));
        out.lines.extend(bottom);
    }
}

/// A bubble's bottom edge: only spaces and ▀.
fn is_bottom_edge(l: &Line) -> bool {
    l.spans.iter().any(|s| s.content.contains('▀')) && l.spans.iter().all(|s| s.content.chars().all(|c| c == ' ' || c == '▀'))
}

/// One row with `top`'s ▀ halves above and the backgrounds of `below`'s
/// spans in the lower halves.
fn merge_edges(top: &Line<'static>, below: &[Span<'static>]) -> Line<'static> {
    let cols = |spans: &[Span<'static>], half: fn(&Span) -> Option<Color>| -> Vec<Option<Color>> {
        spans.iter().flat_map(|s| std::iter::repeat_n(half(s), width_of(&s.content))).collect()
    };
    let upper = cols(&top.spans, |s| if s.content.contains('▀') { s.style.fg } else { None });
    let lower = cols(below, |s| s.style.bg);
    let mut out: Vec<Span<'static>> = Vec::new();
    for i in 0..upper.len().max(lower.len()) {
        let (u, l) = (upper.get(i).copied().flatten(), lower.get(i).copied().flatten());
        let (ch, style) = match (u, l) {
            (Some(u), Some(l)) => ("▀", Style::new().fg(u).bg(l)),
            (Some(u), None) => ("▀", Style::new().fg(u)),
            (None, Some(l)) => ("▄", Style::new().fg(l)),
            (None, None) => (" ", Style::new()),
        };
        match out.last_mut() {
            Some(last) if last.style == style && last.content.starts_with(ch) => last.content.to_mut().push_str(ch),
            _ => out.push(Span::styled(ch.to_string(), style)),
        }
    }
    Line::from(out)
}

const PANEL_BG: Color = Color::Rgb(40, 43, 52);

/// Rows of a panel opened under a message: spans and their own targets
/// (columns from the panel's inner left edge).
type PanelRow = (Vec<Span<'static>>, Vec<(usize, usize, Target)>);

/// Narrowest a panel is (when the pane allows): under a short message it
/// grows to the left.
const PANEL_MIN: usize = 40;

/// The picker or the history of the selected message, as a box of rows
/// starting at the bubble's left edge, padded to one width.
fn panels(out: &mut Rendered, m: &Message, left: usize, o: &Opts) {
    let k = key(m);
    // at least PANEL_MIN wide, moved left when the message is short
    let width = o.width.saturating_sub(left + 1).clamp(PANEL_MIN, 64).min(o.width.saturating_sub(2));
    let left = left.min(o.width.saturating_sub(width + 1)).max(1);
    let inner = width.saturating_sub(2);
    let rows = match (o.picker, o.history) {
        (Some(p), _) if p.msg == k => {
            let (rows, cols) = picker_rows(m, p, inner);
            out.picker_cols = cols;
            rows
        }
        (_, Some((h, entries))) if h == k => history_rows(entries, inner),
        _ => return,
    };
    let bg = Style::new().bg(PANEL_BG);
    for (spans, hits) in std::iter::once((Vec::new(), Vec::new())).chain(rows).chain(std::iter::once((Vec::new(), Vec::new()))) {
        let used: usize = spans.iter().map(|s| width_of(&s.content)).sum();
        let line = out.lines.len();
        for (x0, x1, target) in hits {
            out.hits.push(Hit { line, x0: left + 1 + x0, x1: left + 1 + x1, target });
        }
        let mut l = vec![Span::raw(" ".repeat(left)), Span::styled(" ", bg)];
        l.extend(spans.into_iter().map(|s| {
            let st = s.style.bg(s.style.bg.unwrap_or(PANEL_BG));
            Span::styled(s.content, st)
        }));
        l.push(Span::styled(" ".repeat(inner.saturating_sub(used) + 1), bg));
        out.lines.push(Line::from(l));
    }
}

/// Search line, a page of emoji, and a line with the picked one's name.
fn picker_rows(m: &Message, p: &crate::picker::Picker, inner: usize) -> (Vec<PanelRow>, usize) {
    const PAGE: usize = 5;
    let dim = Style::new().fg(DIM);
    let found = p.matches();
    let cols = (inner / 3).max(1);
    let mut rows: Vec<PanelRow> = Vec::new();
    let count = format!("{}", found.len());
    let search = format!("🔍 {}", p.query);
    let pad = inner.saturating_sub(width_of(&search) + 1 + width_of(&count));
    rows.push((
        vec![
            Span::raw(search),
            Span::styled("▏", Style::new().fg(MARKER)),
            Span::raw(" ".repeat(pad)),
            Span::styled(count, dim),
        ],
        Vec::new(),
    ));
    if found.is_empty() {
        rows.push((vec![Span::styled("no emoji has that name", dim)], Vec::new()));
        return (rows, cols);
    }
    let sel = p.sel.min(found.len() - 1);
    let total_rows = found.len().div_ceil(cols);
    let first = (sel / cols / PAGE) * PAGE;
    for r in first..(first + PAGE).min(total_rows) {
        let mut spans = Vec::new();
        let mut hits = Vec::new();
        for (c, e) in found.iter().enumerate().skip(r * cols).take(cols) {
            let st = if c == sel { Style::new().bg(lift(lift(PANEL_BG))) } else { Style::new() };
            let x = (c - r * cols) * 3;
            hits.push((x, x + 3, Target::React { msg: key(m), key: crate::picker::key_on(m, e) }));
            spans.push(Span::styled(" ", st));
            spans.push(Span::styled(e.emoji, st));
        }
        rows.push((spans, hits));
    }
    let page = format!("{}/{}", first / PAGE + 1, total_rows.div_ceil(PAGE));
    let name = found[sel].name;
    // the keys only when the name still has room beside them
    let hint = if inner >= 20 + width_of(&page) + 10 { " · ←↑↓→ Enter · Esc " } else { " " };
    let room = inner.saturating_sub(width_of(&page) + width_of(hint));
    let name = crate::util::fit(name, room).trim_end().to_string();
    let pad = inner.saturating_sub(width_of(&name) + width_of(hint) + width_of(&page));
    rows.push((
        vec![
            Span::styled(name, Style::new().fg(Color::Rgb(225, 225, 225))),
            Span::styled(hint, dim),
            Span::raw(" ".repeat(pad)),
            Span::styled(page, dim),
        ],
        Vec::new(),
    ));
    (rows, cols)
}

/// Each version: when, then its words, removed ones struck, added green.
fn history_rows(entries: &[crate::diff::Entry], inner: usize) -> Vec<PanelRow> {
    let mut rows: Vec<PanelRow> = vec![(vec![Span::styled("history · h or Esc closes", Style::new().fg(DIM))], Vec::new())];
    for (label, changes) in entries {
        rows.push((Vec::new(), Vec::new()));
        rows.push((vec![Span::styled(label.clone(), Style::new().fg(DIM).add_modifier(Modifier::BOLD))], Vec::new()));
        rows.extend(diff_lines(changes, inner).into_iter().map(|l| (l.spans, Vec::new())));
    }
    rows
}

/// Diff runs as wrapped lines: removed text red and struck out, added green.
pub(crate) fn diff_lines(changes: &[(crate::diff::Kind, String)], width: usize) -> Vec<Line<'static>> {
    use crate::diff::Kind;
    let style = |k: Kind| match k {
        Kind::Same => Style::new(),
        Kind::Removed => Style::new().fg(Color::LightRed).add_modifier(Modifier::CROSSED_OUT),
        Kind::Added => Style::new().fg(Color::LightGreen).add_modifier(Modifier::BOLD),
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut cur: Vec<Span<'static>> = Vec::new();
    let mut col = 0usize;
    for (kind, text) in changes {
        for (n, part) in text.split('\n').enumerate() {
            if n > 0 {
                lines.push(Line::from(std::mem::take(&mut cur)));
                col = 0;
            }
            for word in part.split_inclusive(' ') {
                let mut word = word.to_string();
                let mut w = width_of(&word);
                if col > 0 && col + w > width {
                    lines.push(Line::from(std::mem::take(&mut cur)));
                    col = 0;
                    if *kind == Kind::Same {
                        word = word.trim_start().to_string();
                        w = width_of(&word);
                    }
                }
                // a word wider than the panel: cut it
                while w > width {
                    let mut used = 0;
                    let cut = word
                        .char_indices()
                        .find(|(_, c)| {
                            used += UnicodeWidthChar::width(*c).unwrap_or(0);
                            used > width
                        })
                        .map_or(word.len(), |(i, _)| i);
                    let rest = word.split_off(cut);
                    lines.push(Line::from(Span::styled(word, style(*kind))));
                    word = rest;
                    w = width_of(&word);
                }
                col += w;
                cur.push(Span::styled(word, style(*kind)));
            }
        }
    }
    if !cur.is_empty() {
        lines.push(Line::from(cur));
    }
    lines
}

/// One of your messages that is on the server and can still change.
pub fn is_own(m: &Message, me: &str) -> bool {
    m.sender_mri() == Some(me)
        && m.is_chat()
        && !m.is_deleted()
        && m.properties.get("ttuyrmsh").is_none()
        && m.id.as_deref().is_some_and(|id| id.parse::<u64>().is_ok())
}

/// Renders the conversation: lines, the selected message's range and
/// the clickable targets.
/// A chat message drawn as a bubble: deleted ones stay as "message
/// deleted" for others' messages only (yours just go, as clutter).
pub fn shown(m: &Message, me: &str) -> bool {
    if is_private(m) {
        return true;
    }
    if m.is_removed() {
        return m.sender_mri() != Some(me);
    }
    m.is_chat()
}

pub fn render(history: &[Message], o: &Opts) -> Rendered {
    let mut out = Rendered { lines: Vec::new(), selected: None, hits: Vec::new(), picker_cols: 0, new_line: None };
    // the first message past the read marker that is not yours
    let unread = |m: &Message| o.read_up_to.is_some_and(|h| m.sort_key().0 > h) && m.sender_mri() != Some(o.me);
    // text columns inside a bubble: ~75% of the pane, minus 1 col padding each side
    let max_inner = (o.width * 3 / 4)
        .saturating_sub(2)
        .clamp(10, o.width.saturating_sub(4).max(10));

    // split into runs: same sender, less than 5 minutes apart; a thread or
    // call event ends a run and stands alone as a quiet line
    let mut runs: Vec<Vec<&Message>> = Vec::new();
    // events: a thread or call event, or (None) a private talkback line
    let mut events: Vec<(usize, &Message, Option<Activity>)> = Vec::new();
    for m in history {
        if is_private(m) {
            events.push((runs.len(), m, None));
            continue;
        }
        if let Some(a) = m.activity() {
            events.push((runs.len(), m, Some(a)));
            continue;
        }
        if !shown(m, o.me) {
            continue;
        }
        let same = events.last().is_none_or(|e| e.0 < runs.len())
            && !is_scheduled(m)
            && runs.last().and_then(|r| r.last()).is_some_and(|p| {
                !is_scheduled(p) &&
                p.sender_mri() == m.sender_mri()
                    && m.sort_key().0.saturating_sub(p.sort_key().0) <= 5 * 60 * 1000
                    // the new messages line goes between the two
                    && unread(p) == unread(m)
            });
        if same {
            runs.last_mut().unwrap().push(m);
        } else {
            runs.push(vec![m]);
        }
    }
    let mut events = events.into_iter().peekable();
    // whose messages are the last ones: their typing bubble joins them
    let mut last_sender: Option<String> = None;
    let today = o.today;
    let mut last_day = None;

    for (r, run) in runs.into_iter().enumerate() {
        while let Some((_, m, a)) = events.next_if(|e| e.0 <= r) {
            day_line(&mut out, &mut last_day, m, today, o);
            match a {
                Some(a) => activity_line(&mut out, m, &a, o),
                None => private_block(&mut out, m, o),
            }
        }
        let first = run[0];
        let waiting = is_scheduled(first);
        // a waiting one says its day in its time
        if !waiting {
            day_line(&mut out, &mut last_day, first, today, o);
        }
        if out.new_line.is_none() && unread(first) && !waiting {
            new_line(&mut out, o);
        }
        let sender = first.sender_mri().unwrap_or("");
        last_sender = Some(sender.to_string());
        let mine = sender == o.me;
        let (bg, accent) = person_colors(sender, mine, o.group);
        let sel_idx = o
            .selected
            .and_then(|k| run.iter().position(|m| key(m) == k));

        // header: "Name  14:15" (groups), "14:15" (1:1 and mine)
        if !out.lines.is_empty() {
            out.lines.push(Line::from(""));
        }
        let time = if waiting {
            format!("⏱ {}", first.properties.get("when").and_then(|w| w.as_str()).unwrap_or(""))
        } else {
            format!("{}{}", clock_time(first.time()), marks(first, o))
        };
        let dim = Style::new().fg(DIM);
        // the header is its first message's (a frame takes it in); the
        // name's link stays on top
        let (head_line, head_hits) = (out.lines.len(), out.hits.len());
        out.hits.insert(head_hits, Hit { line: head_line, x0: 0, x1: o.width, target: Target::Message(key(first)) });
        if mine {
            let pad = o.width.saturating_sub(width_of(&time) + 1);
            out.lines.push(Line::from(vec![Span::raw(" ".repeat(pad)), Span::styled(time, dim)]));
        } else if o.group {
            let name = first
                .imdisplayname
                .clone()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "?".into());
            // a long name in a narrow pane: cut, so the time still fits
            let name = crate::util::fit(&name, o.width.saturating_sub(width_of(&time) + 3)).trim_end().to_string();
            if let Some(mri) = first.sender_mri() {
                out.hits.push(Hit { line: out.lines.len(), x0: 1, x1: 1 + width_of(&name), target: Target::Person(mri.to_string()) });
            }
            out.lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(name, Style::new().fg(accent).add_modifier(Modifier::BOLD)),
                Span::styled(format!("  {time}"), dim),
            ]));
        } else {
            out.lines.push(Line::from(vec![Span::raw(" "), Span::styled(time, dim)]));
        }

        for (i, m) in run.iter().enumerate() {
            // past the first, a message edited, saved or with a reminder
            // says so by its own time, on a line of its own
            let mk = marks(m, o);
            if i > 0 && !mk.is_empty() {
                let t = format!("{}{mk}", clock_time(m.time()));
                let pad = if mine { o.width.saturating_sub(width_of(&t) + 1) } else { 1 };
                out.hits.push(Hit { line: out.lines.len(), x0: 0, x1: o.width, target: Target::Message(key(m)) });
                out.lines.push(Line::from(vec![Span::raw(" ".repeat(pad)), Span::styled(t, dim)]));
            }
            let selected = Some(i) == sel_idx;
            let bubble_bg = if selected { lift(bg) } else { bg };
            let rows = message_rows(m, o, bubble_bg, accent, max_inner);
            let start = out.lines.len();
            let k = key(m);
            let left = draw_bubble(&mut out, rows, &k, mine, bubble_bg, o);
            under_bubble(&mut out, m, left, selected && o.picked.is_none(), bubble_bg, accent, o);
            if selected && o.picked.is_none() {
                panels(&mut out, m, left, o);
            }
            if selected {
                out.selected = Some((start, out.lines.len()));
            }
        }
    }
    // read receipts, when yours is the last word
    if let (Some(seen), true) = (o.seen, last_sender.as_deref() == Some(o.me) && events.peek().is_none()) {
        let t = format!("👁 {seen}");
        let pad = o.width.saturating_sub(width_of(&t) + 1);
        out.lines.push(Line::from(vec![Span::raw(" ".repeat(pad)), Span::styled(t, Style::new().fg(DIM))]));
    }
    for (_, m, a) in events {
        day_line(&mut out, &mut last_day, m, today, o);
        match a {
            Some(a) => activity_line(&mut out, m, &a, o),
            None => private_block(&mut out, m, o),
        }
        last_sender = None;
    }
    for who in o.typing {
        typing_bubble(&mut out, who, last_sender.as_deref() == Some(who.as_str()), o);
        last_sender = Some(who.clone());
    }
    if !o.frames.is_empty() {
        frame_bars(&mut out, history, o);
    }
    out
}

/// Each frame as a bar in two columns along its messages and its own lines
/// (which sit under its last message), a head line above and a foot below;
/// every other line moves two columns right.
fn frame_bars(out: &mut Rendered, history: &[Message], o: &Opts) {
    // a message's key: its id, and its frame when it is a frame's line
    let mut of_key: std::collections::HashMap<String, (u64, Option<i64>)> = std::collections::HashMap::new();
    for m in history {
        let frame = m.properties.get("frame").and_then(|v| v.as_i64());
        // a line in no frame is no message of any
        if is_private(m) && frame.is_none() {
            continue;
        }
        of_key.insert(key(m), (m.sort_key().0, frame));
    }
    let mut owner: Vec<Option<(u64, Option<i64>)>> = vec![None; out.lines.len()];
    for h in &out.hits {
        if let (Target::Message(k), Some(slot)) = (&h.target, owner.get_mut(h.line)) {
            if let Some(v) = of_key.get(k) {
                *slot = Some(*v);
            }
        }
    }
    // (first line, last line, frame, messages in it)
    let mut ranges: Vec<(usize, usize, &FrameMark, usize)> = Vec::new();
    for f in o.frames {
        let inside = |&(id, fr): &(u64, Option<i64>)| fr.map_or((f.first..=f.last).contains(&id), |x| x == f.id);
        let mut lines = owner.iter().enumerate().filter(|(_, v)| v.as_ref().is_some_and(inside)).map(|(i, _)| i);
        let Some(a) = lines.next() else { continue };
        let b = lines.last().unwrap_or(a);
        let n = history.iter().filter(|m| !is_private(m) && shown(m, o.me) && (f.first..=f.last).contains(&m.sort_key().0)).count();
        ranges.push((a, b, f, n));
    }
    let color = |f: &FrameMark| Style::new().fg(if f.active { PRIVATE_FG } else { Color::Rgb(125, 100, 155) });
    let width = o.width + 2;
    let edge = |f: &FrameMark, corner: &str, text: String| {
        let text = crate::util::fit(&text, width.saturating_sub(3)).trim_end().to_string();
        let rule = "─".repeat(width.saturating_sub(3 + width_of(&text)));
        Line::from(vec![Span::styled(format!("{corner}─"), color(f)), Span::styled(text, color(f).add_modifier(Modifier::ITALIC)), Span::styled(rule, color(f))])
    };
    let mut map = Vec::with_capacity(out.lines.len());
    let mut lines = Vec::with_capacity(out.lines.len() + 2 * ranges.len());
    for (i, line) in std::mem::take(&mut out.lines).into_iter().enumerate() {
        for r in ranges.iter().filter(|r| r.0 == i) {
            let what = if r.3 == 1 { "1 message".to_string() } else { format!("{} messages", r.3) };
            let how = if r.2.active { "the box talks here · [ ] on a message pull the edges" } else { "t on one of them to ask" };
            lines.push(edge(r.2, "╭", format!(" ✦ Claude, about {what} · {how} ")));
        }
        map.push(lines.len());
        let bar = match ranges.iter().find(|r| (r.0..=r.1).contains(&i)) {
            Some(r) => Span::styled("┃ ", color(r.2)),
            None => Span::raw("  "),
        };
        let style = line.style;
        let mut spans = vec![bar];
        spans.extend(line.spans);
        lines.push(Line::from(spans).style(style));
        for r in ranges.iter().filter(|r| r.1 == i) {
            let text = if r.2.busy { " Claude is reading… ".to_string() } else if r.2.active { " Esc back to the chat ".to_string() } else { String::new() };
            lines.push(edge(r.2, "╰", text));
        }
    }
    let end = lines.len();
    out.lines = lines;
    let at = |l: usize| map.get(l).copied().unwrap_or(end);
    for h in &mut out.hits {
        h.line = at(h.line);
        h.x0 += 2;
        h.x1 += 2;
    }
    out.selected = out.selected.map(|(a, b)| (at(a), at(b)));
    out.new_line = out.new_line.map(at);
}

/// Someone typing, as Teams shows it: their name (in a group, unless their
/// messages are the last ones) and a bubble of three dots that bounce.
fn typing_bubble(out: &mut Rendered, who: &str, same_run: bool, o: &Opts) {
    let (bg, accent) = person_colors(who, false, o.group);
    if !same_run {
        if !out.lines.is_empty() {
            out.lines.push(Line::from(""));
        }
        if o.group {
            let name = o.names.get(who).unwrap_or("someone");
            let name = crate::util::fit(name, o.width.saturating_sub(3)).trim_end().to_string();
            out.lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(name, Style::new().fg(accent).add_modifier(Modifier::BOLD)),
            ]));
        }
    }
    let style = Style::new().fg(Color::Rgb(225, 225, 225)).bg(bg).add_modifier(Modifier::BOLD);
    let mut spans = Vec::new();
    for (i, dot) in typing_dots(o.frame).into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" ", Style::new().bg(bg)));
        }
        spans.push(Span::styled(dot.to_string(), style));
    }
    // not a message: nothing to click
    let hits = out.hits.len();
    draw_bubble(out, vec![Row::new(spans, 5)], "", false, bg, o);
    out.hits.truncate(hits);
}

/// The three dots at step `frame`: one at a time rises and falls, left to
/// right, then a short rest.
fn typing_dots(frame: usize) -> [char; 3] {
    const UP: [char; 3] = ['·', '˙', '·'];
    let mut dots = ['.'; 3];
    let step = frame % 7;
    for (i, d) in dots.iter_mut().enumerate() {
        // dot i moves on steps i..i+3
        if let Some(k) = step.checked_sub(i).filter(|k| *k < 3) {
            *d = UP[k];
        }
    }
    dots
}

/// "──── Today ────" before the first message of each day, as Teams
/// separates them.
fn day_line(out: &mut Rendered, last: &mut Option<chrono::NaiveDate>, m: &Message, today: chrono::NaiveDate, o: &Opts) {
    let Some(day) = day_of(m.time()) else { return };
    if *last == Some(day) {
        return;
    }
    *last = Some(day);
    let room = o.width.saturating_sub(2);
    let mut label = format!(" {} ", day_label(day, today));
    if width_of(&label) > room {
        // narrow pane: "Wed, 17 Sep 2025", then cut
        use chrono::Datelike;
        let short = day.format(if day.year() == today.year() { "%a, %-d %b" } else { "%a, %-d %b %Y" });
        label = crate::util::fit(&format!(" {short} "), room).trim_end().to_string();
    }
    let side = room.saturating_sub(width_of(&label)) / 2;
    if !out.lines.is_empty() {
        out.lines.push(Line::from(""));
    }
    let rule = Style::new().fg(Color::Rgb(70, 70, 70));
    out.lines.push(Line::from(vec![
        Span::raw(" "),
        Span::styled("─".repeat(side), rule),
        Span::styled(label.clone(), Style::new().fg(DIM)),
        Span::styled("─".repeat(room.saturating_sub(side + width_of(&label))), rule),
    ]));
}

/// "──── New messages ────" above the first unread one, as Teams marks it.
fn new_line(out: &mut Rendered, o: &Opts) {
    let label = " New messages ";
    let room = o.width.saturating_sub(2);
    let side = room.saturating_sub(width_of(label)) / 2;
    if !out.lines.is_empty() {
        out.lines.push(Line::from(""));
    }
    let red = Style::new().fg(Color::Rgb(220, 90, 90));
    out.new_line = Some(out.lines.len());
    out.lines.push(Line::from(vec![
        Span::raw(" "),
        Span::styled("─".repeat(side), red),
        Span::styled(label, red.add_modifier(Modifier::BOLD)),
        Span::styled("─".repeat(room.saturating_sub(side + width_of(label))), red),
    ]));
}

/// A thread or call event: one dim, centered line, clickable when it has
/// a link (recordings).
/// The message type of a talkback line: yours to Claude, Claude's, or a
/// reply Claude proposes (`properties.role`: "me", "claude", "draft").
/// Kept only on this computer, never sent.
pub const PRIVATE_TYPE: &str = "ttuyrmsh/Talkback";
const PRIVATE_BG: Color = Color::Rgb(38, 30, 48);
const PRIVATE_FG: Color = Color::Rgb(190, 150, 230);

pub fn is_private(m: &Message) -> bool {
    m.messagetype.as_deref() == Some(PRIVATE_TYPE)
}

/// One of yours waiting in Teams' scheduled send: a bubble like the
/// others, "⏱ when" for its time, only ✎ and ⋯ when selected.
pub fn is_scheduled(m: &Message) -> bool {
    m.properties.get("ttuyrmsh").and_then(|v| v.as_str()) == Some("scheduled")
}

/// A talkback line across the pane: a marked gutter, dimmed, in neither
/// lane; a proposed reply says how to use it.
fn private_block(out: &mut Rendered, m: &Message, o: &Opts) {
    let role = m.properties.get("role").and_then(|r| r.as_str()).unwrap_or("claude");
    let k = key(m);
    let selected = o.selected == Some(k.as_str());
    let label = match role {
        "me" => format!("✦ you → Claude · {}", clock_time(m.time())),
        "draft" if selected => "✦ reply Claude proposes · Enter use it · Delete discard".to_string(),
        "draft" => "✦ reply Claude proposes (select it to use it)".to_string(),
        _ => format!("✦ Claude · only you see this · {}", clock_time(m.time())),
    };
    let width = o.width.saturating_sub(3).max(10);
    let bg = if selected { Color::Rgb(56, 44, 72) } else { PRIVATE_BG };
    let text = Style::new().fg(if role == "me" { Color::Rgb(170, 170, 185) } else { Color::Rgb(215, 205, 230) });
    let rows = rich_rows(m.content.as_deref().unwrap_or(""), &[], width.saturating_sub(2), text, Style::new().fg(DIM), PRIVATE_FG, bg, false);
    if !out.lines.is_empty() {
        out.lines.push(Line::from(""));
    }
    let start = out.lines.len();
    let gutter = Span::styled("▌", Style::new().fg(PRIVATE_FG));
    out.lines.push(Line::from(vec![gutter.clone(), Span::styled(format!(" {}", crate::util::fit(&label, width).trim_end()), Style::new().fg(PRIVATE_FG).add_modifier(Modifier::ITALIC))]));
    for row in rows {
        let line = out.lines.len();
        for (x0, x1, t) in row.hits {
            out.hits.push(Hit { line, x0: x0 + 2, x1: x1 + 2, target: t });
        }
        let pad = width.saturating_sub(row.width);
        let mut spans = vec![gutter.clone(), Span::styled(" ", Style::new().bg(bg))];
        spans.extend(row.spans);
        spans.push(Span::styled(" ".repeat(pad), Style::new().bg(bg)));
        out.lines.push(Line::from(spans));
    }
    for line in start..out.lines.len() {
        out.hits.push(Hit { line, x0: 0, x1: o.width, target: Target::Message(k.clone()) });
    }
    if selected {
        out.selected = Some((start, out.lines.len()));
    }
}

fn activity_line(out: &mut Rendered, m: &Message, a: &Activity, o: &Opts) {
    let (text, url) = activity_text(a, o);
    if text.is_empty() {
        return;
    }
    let text = format!("{text} · {}", clock_time(m.time()));
    let text = crate::util::fit(&text, o.width.saturating_sub(4)).trim_end().to_string();
    let w = width_of(&text);
    let pad = o.width.saturating_sub(w) / 2;
    if !out.lines.is_empty() {
        out.lines.push(Line::from(""));
    }
    let style = if url.is_some() { Style::new().fg(LINK_FG) } else { Style::new().fg(DIM) };
    if let Some(url) = url {
        out.hits.push(Hit { line: out.lines.len(), x0: pad, x1: pad + w, target: Target::Link(url) });
    }
    out.lines.push(Line::from(vec![
        Span::raw(" ".repeat(pad)),
        Span::styled(text, style.add_modifier(Modifier::ITALIC)),
    ]));
}

fn activity_text(a: &Activity, o: &Opts) -> (String, Option<String>) {
    a.describe(o.me, o.names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group chat with every kind of bubble, drawn as text: compared to
    /// `tests/preview.txt`, to see a visual change as a diff. Digits are
    /// `#` (times follow the clock and the time zone). After a change meant
    /// to show: `TTUYRMSH_PREVIEW=write cargo test --profile fast preview`.
    #[test]
    fn preview() {
        let mk = |id: &str, from: &str, name: &str, content: &str, props: serde_json::Value| -> Message {
            serde_json::from_value(serde_json::json!({
                "id": id, "clientmessageid": id, "from": format!("https://x/v1/users/ME/contacts/{from}"),
                "imdisplayname": name, "content": content, "messagetype": "RichText/Html",
                "originalarrivaltime": "2026-03-02T13:00:00.000Z", "composetime": "2026-03-02T13:00:00.000Z",
                "properties": props,
            }))
            .unwrap()
        };
        let (me, ana, bia) = ("8:orgid:me", "8:orgid:ana", "8:orgid:bia");
        let reply = |author: &str, mri: &str, text: &str| {
            format!(r#"<blockquote itemscope="" itemtype="http://schema.skype.com/Reply" itemid="1772456400000"><strong itemprop="mri" itemid="{mri}">{author}</strong><span itemprop="time" itemid="1772456400000"></span><p itemprop="preview">{text}</p></blockquote>"#)
        };
        let msgs = vec![
            mk("1", ana, "Ana", "<p>bom dia! o <b>deploy</b> saiu?</p>", serde_json::json!({
                "emotions": [{"key": "like", "users": [{"mri": me}, {"mri": bia}]}, {"key": "heart", "users": [{"mri": bia}]}],
            })),
            mk("2", ana, "Ana", "<p>e o relatório também</p>", serde_json::json!({
                "files": "[{\"fileName\":\"relatorio.pdf\",\"objectUrl\":\"https://x.sharepoint.com/r.pdf\"}]",
            })),
            mk("3", me, "Eu", &format!("{}<p>saiu sim, <i>ontem</i> à noite: <a href=\"https://x.io\">notas</a></p>", reply("Display Name", ana, "bom dia! o deploy saiu?")), serde_json::json!({
                "edittime": "1772456500000",
            })),
            mk("4", bia, "Bia", r#"<p>olha isso</p><blockquote itemtype="http://schema.skype.com/Forward"><p>texto encaminhado da Caio</p><p>linha dois</p></blockquote>"#, serde_json::json!({
                "originalMessageContext": "{\"originalSender\":\"8:orgid:caio\"}",
            })),
            mk("5", bia, "Bia", r#"<p><span itemtype="http://schema.skype.com/Mention" itemid="0">Ana</span> vê se é isso</p><pre>cargo build --profile fast</pre>"#, serde_json::json!({
                "mentions": "[{\"itemid\":\"0\",\"mri\":\"8:orgid:ana\"}]",
            })),
        ];
        // the talkback: a line to Claude, its answer and a reply it proposes
        let private = |id: &str, role: &str, content: &str| -> Message {
            let mut m = mk(id, me, "Eu", content, serde_json::json!({ "role": role }));
            m.messagetype = Some(PRIVATE_TYPE.into());
            m
        };
        let mut msgs = msgs;
        msgs.push(private("6", "me", "<p>a Ana quer saber se o deploy é seguro: é?</p>"));
        msgs.push(private("7", "claude", "<p>O build passou e não há migração pendente.</p>"));
        msgs.push(private("8", "draft", "<p>Sim, pode subir hoje à tarde!</p>"));
        // one waiting in Teams' scheduled send
        msgs.push(mk("1797500000000", me, "Eu", "<p>Ana, lembrete: deploy às 16h</p>", serde_json::json!({ "ttuyrmsh": "scheduled", "when": "tomorrow 09:00" })));
        let mut names = Names::default();
        for (mri, n) in [(ana, "Ana"), (bia, "Bia"), ("8:orgid:caio", "Caio")] {
            names.insert(mri.into(), n.into());
        }
        let saved: std::collections::HashSet<String> = ["2".to_string(), "3".to_string()].into();
        let reminded: std::collections::HashSet<String> = ["3".to_string(), "4".to_string()].into();
        let pinned = vec!["2".to_string()];
        let typing = vec![bia.to_string()];
        let mut out = String::new();
        // as it is, and with Ana's first message selected (the bar); then
        // up to my reply, which Ana and Bia have seen
        for (selected, upto, seen) in [(None, 5, None), (Some("1"), 5, None), (None, 3, Some("Seen")), (Some("8"), 9, None)] {
            let msgs = &msgs[..upto];
            let typing: &[String] = if seen.is_some() { &[] } else { &typing };
            let o = Opts {
                me,
                me_name: "Eu",
                names: &names,
                width: 64,
                selected,
                group: true,
                compact: false,
                picker: None,
                history: None,
                picked: None,
                pinned: &pinned,
                typing,
                frame: 2,
                today: chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
                // read up to the 3rd: "New messages" above Bia's
                read_up_to: (selected.is_none() && seen.is_none()).then_some(3),
                seen,
                saved: &saved,
                reminded: &reminded,
                previews: false,
                frames: &[],
            };
            out.push_str(&format!("── selected: {selected:?}{}\n", if seen.is_some() { ", up to my reply, seen" } else { "" }));
            for l in render(msgs, &o).lines {
                let t: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
                out.push_str(t.trim_end());
                out.push('\n');
            }
        }
        // a frame around Ana's second message to Caio's, active, its lines
        // under Caio's (they take its id)
        {
            let in_frame = |role: &str, content: &str| -> Message {
                let mut m = private("4", role, content);
                m.properties["frame"] = serde_json::json!(1);
                m
            };
            let mut framed: Vec<Message> = msgs[..4].to_vec();
            framed.push(in_frame("me", "<p>o que a Ana pede?</p>"));
            framed.push(in_frame("claude", "<p>Que alguém confirme o deploy.</p>"));
            framed.push(msgs[4].clone());
            let frames = [FrameMark { id: 1, first: 2, last: 4, active: true, busy: false }];
            let o = Opts {
                me,
                me_name: "Eu",
                names: &names,
                width: 62,
                selected: None,
                group: true,
                compact: false,
                picker: None,
                history: None,
                picked: None,
                pinned: &pinned,
                typing: &[],
                frame: 2,
                today: chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
                read_up_to: None,
                seen: None,
                saved: &saved,
                reminded: &reminded,
                previews: false,
                frames: &frames,
            };
            out.push_str("── a frame on the 2nd to the 4th, active\n");
            for l in render(&framed, &o).lines {
                let t: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
                out.push_str(t.trim_end());
                out.push('\n');
            }
        }
        let out: String = out.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/preview.txt");
        if std::env::var("TTUYRMSH_PREVIEW").as_deref() == Ok("write") {
            std::fs::write(path, &out).unwrap();
            return;
        }
        let want = std::fs::read_to_string(path).unwrap_or_default();
        if out != want {
            let got = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/preview.got.txt");
            std::fs::write(got, &out).unwrap();
            panic!("the preview changed: diff {path} {got} (TTUYRMSH_PREVIEW=write takes it)");
        }
    }

    fn text(lines: &[Vec<Cell>]) -> Vec<String> {
        lines.iter().map(|l| l.iter().map(|c| c.0).collect()).collect()
    }

    /// Renders every message in the local cache at several widths: nothing
    /// may panic, and no line may be wider than the pane. Prints nothing.
    /// `cargo test --release -p ttuyrmsh-tui -- --ignored renders_the_cache`
    #[test]
    fn blocks_spaced_as_teams() {
        let html = "<p>intro</p><p>more</p><ul><li>a<ul><li>b</li></ul></li></ul><ol><li>one</li></ol><blockquote>q</blockquote><p>end</p>";
        let rows = rich_rows(html, &[], 40, Style::new(), Style::new(), Color::Blue, Color::Black, false);
        let text: Vec<String> = rows.iter().map(|r| r.spans.iter().map(|s| s.content.as_ref()).collect::<String>().trim().to_string()).collect();
        assert_eq!(text, ["intro", "more", "", "• a", "• b", "", "1. one", "", "▎ q", "", "end"]);
    }

    #[test]
    fn typing_dots_bounce() {
        let frames: Vec<String> = (0..7).map(|f| typing_dots(f).iter().collect()).collect();
        assert_eq!(frames, ["·..", "˙·.", "·˙·", ".·˙", "..·", "...", "..."]);
        assert_eq!(typing_dots(7), typing_dots(0));
    }

    #[test]
    #[ignore]
    fn renders_the_cache() {
        let cache = ttuyrmsh_core::cache::Cache::open_default().unwrap();
        let names = Names::default();
        // too wide lines, letters and digits masked: their shape tells
        // where they come from without showing any text
        let wide = std::sync::Mutex::new(std::collections::BTreeSet::new());
        let total = std::sync::atomic::AtomicUsize::new(0);
        // the disk on this thread (its connection is not shared), the
        // drawing on every core
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<Message>>(4);
        let rx = std::sync::Mutex::new(rx);
        let check = |msgs: Vec<Message>| {
            total.fetch_add(msgs.len(), std::sync::atomic::Ordering::Relaxed);
            // the last message selected with the picker open, and the last
            // edited one with its history: their panels are checked too
            let last = msgs.iter().rev().find(|m| m.is_chat()).map(key);
            let edited = msgs.iter().rev().find(|m| m.is_edited() && m.is_chat()).map(key);
            let picker = last.clone().map(|k| {
                let mut p = crate::picker::Picker::new(k);
                p.sel = 200;
                p
            });
            let entries = vec![("edited".to_string(), crate::diff::words("um texto qualquer", "outro texto bem mais comprido que o primeiro"))];
            // picking to forward: every other message picked
            let picked: std::collections::HashSet<String> = msgs.iter().step_by(2).map(key).collect();
            // a few pinned (a 📌 chip before the reactions)
            let pinned: Vec<String> = msgs.iter().step_by(7).filter_map(|m| m.id.clone()).collect();
            // some saved and reminded (🔖 ⏰ by their time)
            let marked: std::collections::HashSet<String> = msgs.iter().step_by(5).filter_map(|m| m.id.clone()).collect();
            let typing: Vec<String> = msgs.iter().rev().filter_map(|m| m.sender_mri().map(str::to_string)).take(1).chain(["8:orgid:someone".to_string()]).collect();
            for (width, sel) in [30, 60, 120].into_iter().flat_map(|w| [(w, None), (w, last.as_deref()), (w, edited.as_deref())]) {
                let o = Opts {
                    me: "8:orgid:nobody",
                    me_name: "Nobody",
                    names: &names,
                    width,
                    selected: sel,
                    group: true,
                    compact: false,
                    picker: picker.as_ref(),
                    history: edited.as_deref().map(|k| (k, entries.as_slice())),
                    // with no selection, the pick boxes
                    picked: sel.is_none().then_some(&picked),
                    pinned: &pinned,
                    saved: &marked,
                    reminded: &marked,
                    previews: true,
                    frames: &[],
                    // someone typing, at different steps of the dots
                    typing: &typing,
                    frame: width,
                    today: chrono::Local::now().date_naive(),
                    read_up_to: None,
                    seen: None,
                };
                let out = render(&msgs, &o);
                for l in out.lines.iter().filter(|l| l.width() > width) {
                    let shape: String = l
                        .spans
                        .iter()
                        .flat_map(|s| s.content.chars())
                        .map(|c| if c.is_alphanumeric() { 'x' } else { c })
                        .collect();
                    // widest content first: that line is the cause, the
                    // rest of its bubble is padded to it
                    if shape.chars().all(|c| matches!(c, ' ' | '▄' | '▀')) {
                        // a bubble's edge: as wide as its widest row
                        continue;
                    }
                    let content = shape.trim_end().chars().count();
                    wide.lock().unwrap().insert((std::cmp::Reverse(content), format!("{width}: {:?}", shape.trim_end())));
                }
            }
        };
        std::thread::scope(|scope| {
            let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
            for _ in 0..workers {
                scope.spawn(|| loop {
                    let next = rx.lock().unwrap().recv();
                    match next {
                        Ok(msgs) => check(msgs),
                        Err(_) => break,
                    }
                });
            }
            for conv in cache.conversations(1000).unwrap() {
                tx.send(cache.messages_before(&conv.id, None, 100_000).unwrap()).unwrap();
            }
            drop(tx);
        });
        let (total, wide) = (total.into_inner(), wide.into_inner().unwrap());
        eprintln!("rendered {total} messages");
        let worst: Vec<String> = wide.into_iter().take(6).map(|(_, s)| s).collect();
        assert!(worst.is_empty(), "lines wider than the pane, widest first:\n{}", worst.join("\n"));
    }

    /// Every cached chat message, HTML -> Markdown -> HTML, reads the
    /// same (whitespace aside). Prints only shapes, letters masked.
    /// `cargo test --release -p ttuyrmsh-tui -- --ignored markdown_round_trip`
    #[test]
    #[ignore]
    fn markdown_round_trip() {
        let cache = ttuyrmsh_core::cache::Cache::open_default().unwrap();
        // table separators and empty quoted lines are layout, not text
        let squash = |s: &str| {
            s.split_whitespace()
                .map(|w| w.trim_matches(':'))
                .filter(|w| !matches!(*w, "" | ">" | "│" | "|"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mask = |s: &str| -> String { s.chars().map(|c| if c.is_alphanumeric() { 'x' } else { c }).collect() };
        let (mut total, mut bad, mut downgraded) = (0, Vec::new(), 0);
        for conv in cache.conversations(1000).unwrap() {
            for m in cache.messages_before(&conv.id, None, 100_000).unwrap() {
                if !m.is_chat() || m.is_card() {
                    continue;
                }
                let content = m.content.as_deref().unwrap_or("");
                let body = html::split_reply(content).map_or_else(|| content.to_string(), |(_, rest)| rest);
                let md = ttuyrmsh_core::tomd::to_markdown(&body);
                if md.lost.contains(&"images") {
                    continue;
                }
                total += 1;
                if md.lost.iter().any(|l| l.ends_with("formatting")) {
                    downgraded += 1;
                }
                let (a, b) = (squash(&html::to_plain(&body)), squash(&html::to_plain(&html::from_markdown(&md.text))));
                if a != b && bad.len() < 12 {
                    // around the first word that differs
                    let (wa, wb): (Vec<&str>, Vec<&str>) = (a.split(' ').collect(), b.split(' ').collect());
                    let i = wa.iter().zip(&wb).take_while(|(x, y)| x == y).count();
                    let near = |w: &[&str]| w[i.saturating_sub(4)..(i + 6).min(w.len())].join(" ");
                    let at = md.text.find(wb.get(i).copied().unwrap_or("")).unwrap_or(0);
                    let md_near: String = md.text[..at].chars().rev().take(60).collect::<Vec<_>>().into_iter().rev().chain(md.text[at..].chars().take(80)).collect();
                    bad.push(format!("{:?}\n   {:?}\n   md {:?}", mask(&near(&wa)), mask(&near(&wb)), mask(&md_near)));
                }
            }
        }
        eprintln!("checked {total} messages, {downgraded} with formatting dropped");
        assert!(bad.is_empty(), "differ:\n{}", bad.join("\n"));
    }

    #[test]
    fn own_messages() {
        let msg = |from: &str, id: &str, props: serde_json::Value| -> Message {
            serde_json::from_value(serde_json::json!({
                "id": id,
                "messagetype": "RichText/Html",
                "content": "<p>oi</p>",
                "from": format!("https://x/v1/users/ME/contacts/{from}"),
                "properties": props,
            }))
            .unwrap()
        };
        let me = "8:orgid:me";
        assert!(is_own(&msg(me, "1700000000000", serde_json::json!({})), me));
        assert!(!is_own(&msg("8:orgid:other", "1700000000000", serde_json::json!({})), me));
        // not on the server yet, or gone
        assert!(!is_own(&msg(me, "1700000000000", serde_json::json!({ "ttuyrmsh": "pending" })), me));
        assert!(!is_own(&msg(me, "1700000000000", serde_json::json!({ "deletetime": "1" })), me));
    }

    #[test]
    fn tables_line_up() {
        let rich = html::to_rich("<table><tr><th>Name</th><th>Qty</th></tr><tr><td>apple pie</td><td>3</td></tr></table>");
        let lines: Vec<&str> = rich.text.lines().filter(|l| l.starts_with(html::TABLE_ROW)).collect();
        let rows = table_rows(&lines, 40, Style::new(), Color::Reset, &rich.links);
        let text: Vec<String> = rows.iter().map(|r| r.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
        assert_eq!(
            text,
            [
                "┌───────────┬─────┐",
                "│ Name      │ Qty │",
                "╞═══════════╪═════╡",
                "│ apple pie │ 3   │",
                "└───────────┴─────┘",
            ]
        );
        assert!(rows.iter().all(|r| r.width == 19));
        // too narrow: the wide column wraps
        let rows = table_rows(&lines, 16, Style::new(), Color::Reset, &rich.links);
        assert!(rows.len() > 5 && rows.iter().all(|r| r.width <= 16));
        // narrower than any grid: plain rows
        let rows = table_rows(&lines, 10, Style::new(), Color::Reset, &rich.links);
        assert!(rows.iter().all(|r| r.width <= 10));
    }

    #[test]
    fn wraps_styled_text() {
        let cells: Vec<Cell> = "um dois três quatro".chars().map(|c| (c, style::BOLD)).collect();
        assert_eq!(text(&wrap_cells(&cells, 8)), ["um dois", "três", "quatro"]);
        // indentation survives, long words split
        let code: Vec<Cell> = "    x = 1".chars().map(|c| (c, style::PRE)).collect();
        assert_eq!(text(&wrap_cells(&code, 20)), ["    x = 1"]);
        let long: Vec<Cell> = "abcdefghij".chars().map(|c| (c, 0)).collect();
        assert_eq!(text(&wrap_cells(&long, 4)), ["abcd", "efgh", "ij"]);
        assert_eq!(text(&wrap_cells(&[], 4)), [""]);
        // styles stay on their chars
        let line = parse_rich_line(&ttuyrmsh_core::html::to_rich("<p>a <b>b</b> c</p>").text);
        assert_eq!(line.iter().map(|c| c.1).collect::<Vec<_>>(), [0, 0, style::BOLD, 0, 0]);
    }
}
