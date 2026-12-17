//! Tiny HTML <-> text helpers for message bodies. Deliberately simple:
//! Teams only emits a small, predictable subset of HTML.

/// Teams message HTML -> readable plain text.
///
/// Whitespace in the source collapses like a browser would; `<br>` and block
/// ends become newlines; quoted replies become `> Name: text` lines; emoji
/// images become their `alt` text; mentions get an `@`.
pub fn to_plain(html: &str) -> String {
    let mut w = Writer::default();
    feed(&mut w, html);
    w.finish()
}

/// Inline formatting in `to_rich` text. A mark is one char from Unicode's
/// supplementary private use area: `MARK_BASE + code`, where `code` holds
/// these flags plus, from bit 8 up, 1 + the index of the link (if any).
/// A mark sets the style of what follows, up to the next mark or the end of
/// the line: every line starts plain.
/// Rich text: a table row starts with `TABLE_ROW` and its cells are split
/// by `TABLE_CELL` (private-use chars, never in real text), so a front-end
/// can lay the columns out. Plain text keeps " │ " between cells.
pub const TABLE_ROW: char = '\u{E000}';
pub const TABLE_CELL: char = '\u{E001}';

pub mod style {
    pub const BOLD: u32 = 1;
    pub const ITALIC: u32 = 2;
    pub const UNDERLINE: u32 = 4;
    pub const STRIKE: u32 = 8;
    pub const CODE: u32 = 16;
    /// inside a code block
    pub const PRE: u32 = 32;
    pub const MENTION: u32 = 64;
    /// an image placeholder; its link is the image's URL
    pub const IMAGE: u32 = 128;
    pub const MARK_BASE: u32 = 0xF0000;
    const LINK_SHIFT: u32 = 8;

    /// The style code of a mark char.
    pub fn of(c: char) -> Option<u32> {
        (c as u32).checked_sub(MARK_BASE).filter(|&v| v <= 0xFFFD)
    }

    /// Index into `Rich::links` of the link a style code is in.
    pub fn link(code: u32) -> Option<usize> {
        ((code >> LINK_SHIFT) & 0xFF).checked_sub(1).map(|i| i as usize)
    }

    pub(super) fn with_link(flags: u32, link: Option<usize>) -> u32 {
        flags | link.map_or(0, |i| ((i as u32 + 1).min(0xFE)) << LINK_SHIFT)
    }

    /// Font color and highlight marks, a second kind: `COLOR_BASE + (color
    /// << 4) + highlight`, each 1 + an index into `palette::COLORS` /
    /// `palette::HIGHLIGHTS` (0: none). Like style marks, they last until
    /// the next one or the end of the line.
    pub const COLOR_BASE: u32 = 0x100000;

    /// Whether `code` styles a mention.
    pub fn is_mention(code: u32) -> bool {
        code & MENTION != 0
    }

    /// The (color, highlight) of a color mark.
    pub fn colors(c: char) -> Option<(u8, u8)> {
        (c as u32).checked_sub(COLOR_BASE).filter(|&v| v <= 0xFF).map(|v| ((v >> 4) as u8, (v & 0xF) as u8))
    }

    /// Any mark char.
    pub fn is_mark(c: char) -> bool {
        of(c).is_some() || colors(c).is_some()
    }
}

/// Message text with formatting: like `to_plain`, plus `style` marks.
pub struct Rich {
    pub text: String,
    /// link targets, by index (see `style::link`)
    pub links: Vec<String>,
    /// an image's width and height as the message gives them, by link index
    pub image_sizes: std::collections::HashMap<usize, (u32, u32)>,
}

/// Teams message HTML -> text with formatting marks (see `style`).
pub fn to_rich(html: &str) -> Rich {
    let mut w = Writer { rich: true, ..Writer::default() };
    feed(&mut w, html);
    let links = std::mem::take(&mut w.links);
    let image_sizes = std::mem::take(&mut w.image_sizes);
    Rich { text: w.finish(), links, image_sizes }
}

fn feed(w: &mut Writer, html: &str) {
    let html = crate::code::without_markers(html);
    let mut rest: &str = &html;
    loop {
        let Some(lt) = rest.find('<') else {
            w.text(rest);
            break;
        };
        let Some(gt) = rest[lt..].find('>') else {
            w.text(rest);
            break;
        };
        w.text(&rest[..lt]);
        w.tag(&rest[lt + 1..lt + gt]);
        rest = &rest[lt + gt + 1..];
    }
}

/// The quoted part of a reply, as Teams embeds it at the top of the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyQuote {
    pub author: String,
    pub author_mri: Option<String>,
    /// id of the quoted message = its arrival time in ms
    pub message_id: Option<String>,
    pub text: String,
}

/// Whether a quote's author is a stand-in for the name: empty, or the
/// "Display Name" some Teams clients write (the person is then only in the
/// `<strong>`'s MRI).
pub fn placeholder_author(author: &str) -> bool {
    let a = author.trim();
    a.is_empty() || a.eq_ignore_ascii_case("display name")
}

/// The HTML with the author of each reply quote named when it is a
/// placeholder: `name` gives the name for the MRI in the quote, else
/// "someone".
pub fn name_quote_authors(html: &str, name: impl Fn(&str) -> Option<String>) -> String {
    if !html.contains("schema.skype.com/Reply") {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<blockquote") {
        let Some(open_end) = rest[start..].find('>').map(|i| start + i) else { break };
        let Some(close) = rest[open_end..].find("</blockquote>").map(|i| open_end + i) else { break };
        out.push_str(&rest[..=open_end]);
        let inner = &rest[open_end + 1..close];
        let strong = inner.find("<strong").and_then(|a| {
            let tag_end = a + inner[a..].find('>')?;
            let text_end = tag_end + inner[tag_end..].find("</strong>")?;
            Some((a, tag_end, text_end))
        });
        match strong {
            Some((a, tag_end, text_end))
                if rest[start..open_end].contains("schema.skype.com/Reply") && placeholder_author(&to_plain(&inner[tag_end + 1..text_end])) =>
            {
                let who = attr(&inner[a..tag_end], "itemid").and_then(&name).unwrap_or_else(|| "someone".to_string());
                out.push_str(&inner[..=tag_end]);
                out.push_str(&escape(&who));
                out.push_str(&inner[text_end..]);
            }
            _ => out.push_str(inner),
        }
        rest = &rest[close..];
    }
    out.push_str(rest);
    out
}

/// The MRIs a message's reply quotes stand for with a placeholder author.
pub fn placeholder_quote_mris(html: &str) -> Vec<String> {
    match split_reply(html) {
        Some((q, _)) if placeholder_author(&q.author) => q.author_mri.into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The reply quote block of a message, as sent (`<blockquote …>…</blockquote>`).
pub fn reply_block(html: &str) -> Option<&str> {
    let start = html.find("<blockquote")?;
    let open_end = start + html[start..].find('>')?;
    if !html[start..open_end].contains("schema.skype.com/Reply") {
        return None;
    }
    let close = open_end + html[open_end..].find("</blockquote>")? + "</blockquote>".len();
    Some(&html[start..close])
}

/// Takes the forwarded messages (`<blockquote itemtype=".../Forward">`) out
/// of a message: the rest of its HTML, and each forward's inner HTML in order.
pub fn split_forwards(html: &str) -> (String, Vec<String>) {
    let mut rest = String::new();
    let mut forwards = Vec::new();
    let mut at = 0;
    while let Some(s) = html[at..].find("<blockquote").map(|i| at + i) {
        let Some(open_end) = html[s..].find('>').map(|i| s + i) else { break };
        if !html[s..open_end].contains("schema.skype.com/Forward") {
            rest.push_str(&html[at..=open_end]);
            at = open_end + 1;
            continue;
        }
        // its own </blockquote>: a forwarded reply has one inside
        let mut depth = 1;
        let mut i = open_end + 1;
        let close = loop {
            let open = html[i..].find("<blockquote").map(|x| i + x);
            let Some(c) = html[i..].find("</blockquote>").map(|x| i + x) else { break html.len() };
            match open {
                Some(o) if o < c => {
                    depth += 1;
                    i = o + 1;
                }
                _ => {
                    depth -= 1;
                    if depth == 0 {
                        break c;
                    }
                    i = c + 1;
                }
            }
        };
        rest.push_str(&html[at..s]);
        forwards.push(html[open_end + 1..close].to_string());
        at = (close + "</blockquote>".len()).min(html.len());
    }
    rest.push_str(&html[at..]);
    (rest, forwards)
}

/// Splits a reply into the quote block and the rest of the message HTML.
/// Returns `None` for messages that don't start with a reply quote.
pub fn split_reply(html: &str) -> Option<(ReplyQuote, String)> {
    let start = html.find("<blockquote")?;
    let open_end = start + html[start..].find('>')?;
    let open_tag = &html[start..open_end];
    if !open_tag.contains("schema.skype.com/Reply") {
        return None;
    }
    let close = open_end + html[open_end..].find("</blockquote>")?;
    let inner = &html[open_end + 1..close];
    let rest = format!("{}{}", &html[..start], &html[close + "</blockquote>".len()..]);

    let message_id = attr(open_tag, "itemid").map(str::to_string);
    let (author, author_mri) = match inner.find("<strong") {
        Some(a) => {
            let tag_end = a + inner[a..].find('>').unwrap_or(0);
            let mri = attr(&inner[a..tag_end], "itemid").map(str::to_string);
            let text_end = tag_end + inner[tag_end..].find("</strong>").unwrap_or(0);
            (to_plain(&inner[tag_end + 1..text_end]), mri)
        }
        None => (String::new(), None),
    };
    let text = match inner.find("itemprop=\"preview\"") {
        Some(p) => {
            let body_start = p + inner[p..].find('>').map_or(0, |i| i + 1);
            let body_end = body_start + inner[body_start..].find("</p>").unwrap_or(inner.len() - body_start);
            to_plain(&inner[body_start..body_end])
        }
        None => to_plain(inner),
    };
    Some((ReplyQuote { author, author_mri, message_id, text }, rest))
}

/// One-line preview: the message without quoted replies, whitespace collapsed.
pub fn preview(html: &str) -> String {
    let plain = to_plain(html);
    let mut out = String::new();
    for line in plain.lines().filter(|l| !l.starts_with('>')) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

#[derive(Default)]
struct Writer {
    out: String,
    /// open blockquotes; `true` = reply quote (kept on one line)
    quotes: Vec<bool>,
    pre: usize,
    /// open lists; `Some(n)` = ordered, n items so far
    lists: Vec<Option<u32>>,

    // ---- rich mode only ----
    rich: bool,
    /// open tags per style flag (bold, italic, underline, strike, code)
    open: [u16; 5],
    /// open spans: (mention, color, highlight they set (0 if none), made
    /// the link)
    spans: Vec<(bool, u8, u8, bool)>,
    /// colors of the last color mark on the current line
    marked_colors: Option<u8>,
    link: Option<usize>,
    links: Vec<String>,
    image_sizes: std::collections::HashMap<usize, (u32, u32)>,
    /// style of the last mark written on the current line (None: no mark yet)
    marked: Option<u32>,
    /// open table cells: paragraphs and breaks inside stay on the row
    cells: usize,
}

impl Writer {
    fn at_line_start(&self) -> bool {
        self.out.is_empty() || self.out.ends_with('\n') || self.out.ends_with("> ")
    }

    fn style(&self) -> u32 {
        use style::*;
        let mut flags = 0;
        for (i, flag) in [BOLD, ITALIC, UNDERLINE, STRIKE, CODE].into_iter().enumerate() {
            if self.open[i] > 0 {
                flags |= flag;
            }
        }
        if self.pre > 0 {
            flags |= PRE;
        }
        if self.spans.iter().any(|s| s.0) {
            flags |= MENTION;
        }
        style::with_link(flags, self.link)
    }

    /// Rich mode: writes a mark if the style changed. Called right before
    /// visible text only, so marks never end a line or make one non-blank.
    fn mark(&mut self) {
        if !self.rich {
            return;
        }
        let code = self.style();
        // a line starts plain: no mark needed for plain text
        if self.marked.unwrap_or(0) != code {
            self.out.push(char::from_u32(style::MARK_BASE + code).unwrap_or(' '));
            self.marked = Some(code);
        }
        let color = self.spans.iter().rev().map(|s| s.1).find(|&c| c > 0).unwrap_or(0);
        let highlight = self.spans.iter().rev().map(|s| s.2).find(|&c| c > 0).unwrap_or(0);
        let colors = (color << 4) | highlight;
        if self.marked_colors.unwrap_or(0) != colors {
            self.out.push(char::from_u32(style::COLOR_BASE + colors as u32).unwrap_or(' '));
            self.marked_colors = Some(colors);
        }
    }

    fn push_visible(&mut self, c: char) {
        if c == '\n' {
            self.out.push(c);
            self.marked = None;
            self.marked_colors = None;
        } else {
            self.mark();
            self.out.push(c);
        }
    }

    fn text(&mut self, raw: &str) {
        let decoded = decode_entities(raw);
        if self.pre > 0 {
            for c in decoded.chars().filter(|&c| c != '\r') {
                // Teams writes code's spaces as no-break ones: copied, they break it
                self.push_visible(if c == '\u{a0}' { ' ' } else { c });
            }
            return;
        }
        for c in decoded.chars() {
            if c.is_whitespace() && c != '\u{a0}' {
                if !self.at_line_start() && !self.out.ends_with(' ') {
                    self.push_visible(' ');
                }
            } else if c == '\u{a0}' {
                self.push_visible(' ');
            } else {
                self.push_visible(c);
            }
        }
    }

    fn newline(&mut self) {
        let trimmed = self.out.trim_end_matches(|c| c == ' ' || style::is_mark(c)).len();
        self.out.truncate(trimmed);
        self.marked = None;
        self.marked_colors = None;
        match self.quotes.last() {
            Some(true) => self.out.push(' '),
            Some(false) => self.out.push_str("\n> "),
            None => self.out.push('\n'),
        }
    }

    /// A picture: `[image]` in plain text; in rich text a box like
    /// "📷 image" linked to the picture. (Emoji with East Asian width W:
    /// 2 columns in every terminal, unlike ▣ and friends.)
    fn image(&mut self, tag: &str) {
        let src = attr(tag, "src").map(decode_entities).filter(|s| s.starts_with("http"));
        let (Some(src), true) = (src, self.rich) else {
            self.mark();
            self.out.push_str("[image]");
            return;
        };
        let gif = src.to_ascii_lowercase().split('?').next().is_some_and(|p| p.ends_with(".gif"))
            || tag.contains("giphy");
        if !self.at_line_start() && !self.out.ends_with(' ') {
            self.push_visible(' ');
        }
        self.links.push(src);
        let size = |name| attr(tag, name).and_then(|v| v.trim().parse::<u32>().ok()).filter(|&n| n > 0);
        if let (Some(w), Some(h)) = (size("width"), size("height")) {
            self.image_sizes.insert(self.links.len() - 1, (w, h));
        }
        let code = style::with_link(style::IMAGE, Some(self.links.len() - 1));
        self.out.push(char::from_u32(style::MARK_BASE + code).unwrap_or(' '));
        self.marked = Some(code);
        // no-break spaces: the box never wraps
        let label = if gif { "🎬\u{a0}GIF" } else { "📷\u{a0}image" };
        self.out.push_str(&format!("\u{a0}{label}\u{a0}"));
    }

    /// Keeps the open-tag counts of inline formatting.
    fn track_style(&mut self, name: &str, closing: bool, tag: &str) {
        let slot = match name {
            "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "th" => Some(0),
            "i" | "em" => Some(1),
            "u" | "ins" => Some(2),
            "s" | "strike" | "del" => Some(3),
            "code" => Some(4),
            _ => None,
        };
        if let Some(i) = slot {
            self.open[i] = if closing { self.open[i].saturating_sub(1) } else { self.open[i] + 1 };
        }
        match (name, closing) {
            ("span", false) => {
                let style = attr(tag, "style").unwrap_or("");
                let (mut color, highlight) = if self.rich { crate::palette::span_colors(style) } else { (0, 0) };
                if self.rich && self.pre > 0 && color == 0 {
                    // what stands out in code, in the palette's closest
                    color = match attr(tag, "class") {
                        Some("hljs-keyword") => 7,
                        Some("hljs-string") => 5,
                        Some("hljs-function") => 2,
                        Some("hljs-comment") => 6,
                        _ => 0,
                    };
                }
                let mention = tag.contains("schema.skype.com/Mention");
                // a mention is clickable: `mention:<itemid>`, which the
                // message's `mentions` property turns into the person
                let linked = mention && self.rich && self.link.is_none() && attr(tag, "itemid").is_some();
                if linked {
                    self.links.push(format!("{MENTION_LINK}{}", attr(tag, "itemid").unwrap_or_default()));
                    self.link = Some(self.links.len() - 1);
                }
                self.spans.push((mention, color, highlight, linked));
            }
            ("span", true) => {
                if self.spans.pop().is_some_and(|s| s.3) {
                    self.link = None;
                }
            }
            ("a", false) => {
                self.link = attr(tag, "href").map(|href| {
                    self.links.push(decode_entities(href));
                    self.links.len() - 1
                });
            }
            ("a", true) => self.link = None,
            _ => {}
        }
    }

    fn ensure_line_start(&mut self) {
        if !self.at_line_start() {
            self.newline();
        }
    }

    fn tag(&mut self, tag: &str) {
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        self.track_style(&name, closing, tag);
        match (name.as_str(), closing) {
            // inside a cell (rich text) a row stays one line
            ("br", _) if self.rich && self.cells > 0 => self.out.push(' '),
            ("p" | "div", true) if self.rich && self.cells > 0 => self.out.push(' '),
            ("br", _) => self.newline(),
            ("tr", false) if self.rich => {
                self.ensure_line_start();
                self.out.push(TABLE_ROW);
            }
            ("td" | "th", false) if self.rich => {
                // the row's first cell: only blanks (Teams puts line breaks
                // between the tags) and style marks since the row began
                let row_start = self.out.rfind(TABLE_ROW).map_or(0, |i| i + TABLE_ROW.len_utf8());
                let first = self.out[row_start..].chars().all(|c| c.is_whitespace() || style::of(c).is_some());
                if first {
                    let marks: String = self.out[row_start..].chars().filter(|c| !c.is_whitespace()).collect();
                    self.out.truncate(row_start);
                    self.out.push_str(&marks);
                } else {
                    self.out.push(TABLE_CELL);
                }
                self.cells += 1;
            }
            ("td" | "th", true) if self.rich => self.cells = self.cells.saturating_sub(1),
            ("p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => {
                if !self.at_line_start() {
                    self.newline()
                }
            }
            ("ol", false) => self.lists.push(Some(0)),
            ("ul", false) => self.lists.push(None),
            ("ol" | "ul", true) => {
                self.lists.pop();
            }
            ("li", false) => {
                self.ensure_line_start();
                let depth = self.lists.len().saturating_sub(1);
                self.out.push_str(&"  ".repeat(depth));
                match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        let n = *n;
                        self.out.push_str(&format!("{n}. "));
                    }
                    _ => self.out.push_str("• "),
                }
            }
            ("td" | "th", false) if !self.at_line_start() => self.out.push_str(" │ "),
            ("hr", _) => {
                self.ensure_line_start();
                self.out.push_str("──────────");
                self.newline();
            }
            ("blockquote", false) => {
                self.ensure_line_start();
                self.quotes.push(tag.contains("schema.skype.com/Reply"));
                self.out.push_str("> ");
            }
            ("blockquote", true) => {
                self.quotes.pop();
                loop {
                    let trimmed = self.out.trim_end_matches([' ', ':']).len();
                    self.out.truncate(trimmed);
                    if self.out.ends_with("\n>") {
                        self.out.truncate(self.out.len() - 2);
                    } else {
                        break;
                    }
                }
                self.out.push('\n');
                if let Some(false) = self.quotes.last() {
                    self.out.push_str("> ");
                }
            }
            ("strong", true) if self.quotes.last() == Some(&true) => self.out.push_str(": "),
            ("pre" | "codeblock", false) => {
                self.ensure_line_start();
                self.pre += 1;
            }
            ("pre" | "codeblock", true) => {
                self.pre = self.pre.saturating_sub(1);
                if !self.out.ends_with('\n') {
                    self.out.push('\n');
                }
            }
            ("img", false) => {
                let emoji = tag.contains("schema.skype.com/Emoji") || tag.contains(CUSTOM_EMOJI) || tag.contains("emoticon");
                match attr(tag, "alt").filter(|a| !a.is_empty()) {
                    // custom Teams emoticons carry a name: show it Slack-style
                    Some(alt) if emoji && alt.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') => {
                        if !self.at_line_start() && !self.out.ends_with(' ') {
                            self.out.push(' ');
                        }
                        self.mark();
                        self.out.push(':');
                        self.out.push_str(alt);
                        self.out.push(':');
                    }
                    // Unicode emoji carry the character itself
                    Some(alt) if emoji || !alt.is_ascii() && alt.chars().count() <= 3 => {
                        self.mark();
                        self.out.push_str(&decode_entities(alt))
                    }
                    _ => self.image(tag),
                }
            }
            // a shared contact card: "🪪 Name" (the 🪪 came before)
            ("span", false) if tag.contains("schema.skype.com/Mention") && tag.contains("Share_Contact_Card") => self.push_visible(' '),
            ("span", false) if tag.contains("schema.skype.com/Mention") => self.push_visible('@'),
            _ => {}
        }
    }

    fn finish(self) -> String {
        let mut lines: Vec<&str> = self
            .out
            .lines()
            // not no-break spaces: they pad image boxes
            .map(|l| l.trim_end_matches(|c: char| matches!(c, ' ' | '\t' | '\r') || style::is_mark(c)))
            .collect();
        // collapse runs of blank lines
        lines.dedup_by(|a, b| (a.is_empty() && b.is_empty()) || (*a == ">" && *b == ">"));
        lines.join("\n").trim_matches(|c: char| matches!(c, ' ' | '\n' | '\t' | '\r')).to_string()
    }
}

pub fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        let Some(semi) = after.find(';').filter(|&i| i <= 10) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let ent = &after[1..semi];
        let decoded = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// What the user types -> Teams HTML: GitHub Flavored Markdown, read the
/// way a chat box means it.
///
/// - `**bold**`, `*italic*` / `_italic_`, `~~strike~~`, `` `code` ``,
///   ```` ``` ```` fenced code (with a language), `> quote`, `- list`,
///   `1. list` (nested too), `- [ ] task` (☐ / ☑), `# headings`, tables,
///   `---` rule, `[text](https://…)` and bare `https://…` links.
/// - Chat rules on top of CommonMark: a single line break is kept (`<br>`),
///   a line after a quote ends it, and `---` under a line is a rule, not a
///   heading.
/// - Raw HTML is shown as typed; links go only to http(s) and mailto.
pub fn from_markdown(text: &str) -> String {
    use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

    let text = chat_blocks(text);
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut out = String::new();
    // inside a link whose target we refused: its text only
    let mut dropped_link = 0usize;
    // inside a link: no bare-URL linking of its text
    let mut in_link = 0usize;
    let mut code_lang: Option<String> = None;
    let mut in_table_head = false;
    for ev in Parser::new_ext(&text, opts) {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => out.push_str("<p>"),
                Tag::Heading { level, .. } => {
                    let n = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        _ => 3,
                    };
                    out.push_str(&format!("<h{n}>"));
                }
                Tag::BlockQuote(_) => out.push_str("<blockquote>"),
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    let class = if lang.is_empty() { String::new() } else { format!(" class=\"language-{}\"", escape(&lang)) };
                    out.push_str(&format!("<pre{class}><code>"));
                    code_lang = Some(lang);
                }
                Tag::List(Some(start)) => {
                    if start == 1 {
                        out.push_str("<ol>");
                    } else {
                        out.push_str(&format!("<ol start=\"{start}\">"));
                    }
                }
                Tag::List(None) => out.push_str("<ul>"),
                Tag::Item => out.push_str("<li>"),
                Tag::Table(_) => out.push_str("<table>"),
                Tag::TableHead => {
                    in_table_head = true;
                    out.push_str("<tr>");
                }
                Tag::TableRow => out.push_str("<tr>"),
                Tag::TableCell => out.push_str(if in_table_head { "<th>" } else { "<td>" }),
                Tag::Emphasis => out.push_str("<em>"),
                Tag::Strong => out.push_str("<strong>"),
                Tag::Strikethrough => out.push_str("<s>"),
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    if safe_url(&dest_url) {
                        let url = escape(&dest_url);
                        out.push_str(&format!(r#"<a href="{url}" rel="noreferrer noopener" target="_blank" title="{url}">"#));
                        in_link += 1;
                    } else {
                        dropped_link += 1;
                    }
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => out.push_str("</p>"),
                TagEnd::Heading(level) => {
                    let n = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        _ => 3,
                    };
                    out.push_str(&format!("</h{n}>"));
                }
                TagEnd::BlockQuote(_) => out.push_str("</blockquote>"),
                TagEnd::CodeBlock => {
                    // the parser keeps the last newline of the block
                    if out.ends_with('\n') {
                        out.pop();
                    }
                    out.push_str("</code></pre>");
                    code_lang = None;
                }
                TagEnd::List(true) => out.push_str("</ol>"),
                TagEnd::List(false) => out.push_str("</ul>"),
                TagEnd::Item => out.push_str("</li>"),
                TagEnd::Table => out.push_str("</table>"),
                TagEnd::TableHead => {
                    in_table_head = false;
                    out.push_str("</tr>");
                }
                TagEnd::TableRow => out.push_str("</tr>"),
                TagEnd::TableCell => out.push_str(if in_table_head { "</th>" } else { "</td>" }),
                TagEnd::Emphasis => out.push_str("</em>"),
                TagEnd::Strong => out.push_str("</strong>"),
                TagEnd::Strikethrough => out.push_str("</s>"),
                TagEnd::Link | TagEnd::Image => {
                    if dropped_link > 0 {
                        dropped_link -= 1;
                    } else {
                        in_link = in_link.saturating_sub(1);
                        out.push_str("</a>");
                    }
                }
                _ => {}
            },
            Event::Text(t) => {
                if code_lang.is_some() || in_link > 0 {
                    out.push_str(&escape(&t));
                } else {
                    out.push_str(&autolink(&t));
                }
            }
            Event::Code(t) => out.push_str(&format!("<code>{}</code>", escape(&t))),
            // typed HTML is text
            Event::Html(t) | Event::InlineHtml(t) => out.push_str(&escape(&t)),
            Event::SoftBreak | Event::HardBreak => out.push_str("<br>"),
            Event::Rule => out.push_str("<hr>"),
            Event::TaskListMarker(done) => out.push_str(if done { "☑ " } else { "☐ " }),
            _ => {}
        }
    }
    if out.is_empty() {
        out.push_str("<p></p>");
    }
    crate::code::finish(&out)
}

/// The chat box's block rules, as blank lines CommonMark understands: a
/// line after a quote ends the quote (no lazy continuation), and a `---`
/// line is a rule even right under text (not a setext heading). Fenced
/// code is left alone.
fn chat_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut prev_quote = false;
    let mut fence = false;
    for line in text.split('\n') {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
        }
        let quote = !fence && t.starts_with('>');
        let rule = !fence && t.len() >= 3 && t.chars().all(|c| c == '-');
        if !fence && ((prev_quote && !quote && !t.is_empty()) || rule) && !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
        if rule {
            out.push('\n');
        }
        prev_quote = quote;
    }
    out
}

/// Links that may leave the message: web pages and mail.
pub fn safe_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    (u.starts_with("https://") || u.starts_with("http://") || u.starts_with("mailto:"))
        && !url.contains(char::is_whitespace)
}

/// Escaped text with bare `http(s)://` URLs as links (GitHub's autolinks).
pub fn autolink(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("http") {
        let at_word_start = rest[..i].chars().last().is_none_or(|p| !p.is_alphanumeric());
        let cand = &rest[i..];
        if !(at_word_start && (cand.starts_with("https://") || cand.starts_with("http://"))) {
            out.push_str(&escape(&rest[..i + 4]));
            rest = &rest[i + 4..];
            continue;
        }
        out.push_str(&escape(&rest[..i]));
        let mut end = cand.find(char::is_whitespace).unwrap_or(cand.len());
        // trailing punctuation is usually the sentence's, not the URL's
        while end > 0 && cand[..end].ends_with(['.', ',', ';', ':', '!', '?', ')', '"', '\'']) {
            end -= 1;
        }
        let url = escape(&cand[..end]);
        out.push_str(&format!(r#"<a href="{url}" rel="noreferrer noopener" target="_blank" title="{url}">{url}</a>"#));
        rest = &cand[end..];
    }
    out.push_str(&escape(rest));
    out
}

/// Plain text typed by the user -> the HTML Teams expects.
pub fn from_plain(text: &str) -> String {
    format!("<p>{}</p>", escape(text).replace('\n', "<br>"))
}

/// A reply: Teams' quote block pointing at the original, then the text.
/// Someone mentioned in a message being written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub name: String,
    pub mri: String,
    /// not in the chat: Teams shares their contact card instead
    pub contact: bool,
}

/// A mention's link in `to_rich`: this plus its `itemid` (see the message's
/// `mentions` property for who it is).
pub const MENTION_LINK: &str = "mention:";

/// The ID card emoji Teams puts before a shared contact, as Teams sends it.
const IDCARD_SRC: &str = include_str!("idcard.uri");

/// Turns the first "@Name" of each mention in sent HTML (outside tags and
/// code) into a Teams mention, and gives the `mentions` property (a JSON
/// string, as Teams sends it). Mentions whose text is gone are left out.
/// Someone outside the chat becomes a shared contact card ("🪪 Name" also
/// counts, as an edit shows one).
pub fn with_mentions(html: &str, people: &[Mention]) -> (String, String) {
    let mut out = html.to_string();
    let mut list = Vec::new();
    for p in people {
        let needle = format!("@{}", escape(&p.name));
        let card = format!("🪪 {}", escape(&p.name));
        let found = match find_in_text(&out, &needle) {
            Some(at) => Some((at, needle.len())),
            None if p.contact => find_in_text(&out, &card).map(|at| (at, card.len())),
            None => None,
        };
        let Some((at, len)) = found else { continue };
        let id = list.len();
        out.replace_range(at..at + len, &mention_span(id, p, &escape(&p.name)));
        list.push(mention_entry(id, p));
    }
    (out, serde_json::Value::Array(list).to_string())
}

/// The HTML of mention number `id`, around `inner` (escaped text): a
/// contact card for someone outside the chat.
pub fn mention_span(id: usize, p: &Mention, inner: &str) -> String {
    if p.contact {
        format!(
            r#"<span title="ID card" type="(idcard)" class="animated-emoticon-20-idcard" itemscope="Share_Contact_Card"><img itemscope="" itemtype="http://schema.skype.com/Emoji" itemid="idcard" src="{}" title="ID card" alt="🪪" style="width:20px; height:20px"></span><span itemtype="http://schema.skype.com/Mention" itemscope="Share_Contact_Card" itemid="{id}">{inner}</span>"#,
            IDCARD_SRC.trim(),
        )
    } else {
        format!(r#"<span itemscope="" itemtype="http://schema.skype.com/Mention" itemid="{id}">{inner}</span>"#)
    }
}

/// Mention number `id` in the `mentions` property.
pub fn mention_entry(id: usize, p: &Mention) -> serde_json::Value {
    serde_json::json!({
        "@type": "http://schema.skype.com/Mention",
        "itemid": id.to_string(),
        "mri": p.mri,
        "mentionType": if p.contact { "share-contact" } else { "person" },
        "displayName": p.name,
    })
}

/// Where `needle` first sits in text: not inside a tag, not in code, not
/// already in a mention, and not followed by more of a word.
fn find_in_text(html: &str, needle: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = html[from..].find(needle).map(|i| i + from) {
        from = i + needle.len();
        let before = &html[..i];
        let in_tag = before.rfind('<') > before.rfind('>');
        let open = |t: &str| before.matches(&format!("<{t}")).count() > before.matches(&format!("</{t}")).count();
        let in_mention = before.rfind("schema.skype.com/Mention").is_some_and(|m| before[m..].find("</span>").is_none());
        let word_goes_on = html[from..].chars().next().is_some_and(|c| c.is_alphanumeric());
        if !in_tag && !open("code") && !in_mention && !word_goes_on {
            return Some(i);
        }
    }
    None
}

pub fn reply_html(
    message_id: &str,
    sender_mri: &str,
    sender_name: &str,
    quoted_html: &str,
    text: &str,
) -> String {
    reply_with(message_id, sender_mri, sender_name, quoted_html, &from_markdown(text))
}

/// A reply whose own part is already HTML.
pub fn reply_with(
    message_id: &str,
    sender_mri: &str,
    sender_name: &str,
    quoted_html: &str,
    body: &str,
) -> String {
    let mut quoted = preview(quoted_html);
    if quoted.chars().count() > 120 {
        quoted = quoted.chars().take(119).collect::<String>() + "…";
    }
    format!(
        r#"<blockquote itemscope="" itemtype="http://schema.skype.com/Reply" itemid="{id}"><strong itemprop="mri" itemid="{mri}">{name}</strong><span itemprop="time" itemid="{id}"></span><p itemprop="preview">{quoted}</p></blockquote>{body}"#,
        id = escape(message_id),
        mri = escape(sender_mri),
        name = escape(sender_name),
        quoted = escape(&quoted),
    )
}

/// The emoji Teams has pictures of, by their text: (emoji without U+FE0F,
/// the Teams id, the emoji as Teams writes it), by first character,
/// longest first.
fn emoji_table() -> &'static std::collections::HashMap<char, Vec<(String, &'static str, String)>> {
    static T: std::sync::OnceLock<std::collections::HashMap<char, Vec<(String, &'static str, String)>>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut m: std::collections::HashMap<char, Vec<(String, &'static str, String)>> = std::collections::HashMap::new();
        let mut add = |id: &'static str, alt: String| {
            let key: String = alt.chars().filter(|c| *c != '\u{fe0f}').collect();
            let Some(first) = key.chars().next() else { return };
            let list = m.entry(first).or_default();
            if !list.iter().any(|(k, _, _)| *k == key) {
                list.push((key, id, alt));
            }
        };
        // seen in messages: Teams' classic names first (animated), then code
        // point ones; not its seasonal and themed ones ("50th_smile",
        // "cactuslove"), which stand for a plain emoji too
        let classic = |id: &str| crate::reactions::NAMED.iter().any(|(n, _)| *n == id);
        let codes = |id: &str| crate::reactions::code_points(id).is_some();
        for (id, alt) in crate::emoji_ids::SEEN.iter().filter(|(id, _)| classic(id)) {
            add(id, alt.to_string());
        }
        for (id, alt) in crate::emoji_ids::SEEN.iter().filter(|(id, _)| !classic(id) && codes(id)) {
            add(id, alt.to_string());
        }
        for id in crate::reactions::KNOWN_KEYS.iter().filter(|k| !k.contains("-tone")) {
            if let Some(e) = crate::reactions::code_points(id) {
                add(id, e);
            }
        }
        // then Teams' whole catalog, by the key it sends for each emoji
        for (id, glyph) in crate::reactions::sent_keys() {
            add(id, glyph.to_string());
        }
        for list in m.values_mut() {
            list.sort_by_key(|(k, _, _)| std::cmp::Reverse(k.chars().count()));
        }
        m
    })
}

/// The kind of the organization's own emoji in a message.
pub const CUSTOM_EMOJI: &str = "http://schema.skype.com/CustomEmoji";

/// One of Teams' emoji as it writes them in a message; `id` may be one of
/// the organization's (`name;object id`, its picture on `ams`).
pub fn emoji_html(id: &str, alt: &str, ams: Option<&str>) -> String {
    if let Some(src) = crate::reactions::custom_picture(id, ams) {
        let (id, name) = (escape(id), escape(id.split(';').next().unwrap_or(id)));
        return format!(
            r#"<span title="{name}" type="{id}"><img itemscope="" itemtype="{CUSTOM_EMOJI}" itemid="{id}" src="{src}" alt="{name}" style="width:20px; height:20px"></span>"#
        );
    }
    let Some(src) = crate::emoji::picture_url(id, 20) else { return escape(alt) };
    let title = id.split_once('_').map_or(id, |(_, n)| n);
    let alt = escape(alt);
    format!(
        r#"<span title="{title}" type="({id})" class="animated-emoticon-20-{id}" itemscope=""><img itemscope="" itemtype="http://schema.skype.com/Emoji" itemid="{id}" src="{src}" title="{title}" alt="{alt}" style="width:20px; height:20px"></span>"#
    )
}

/// Emoji in a message's text as Teams writes them: its own pictures
/// (`<img itemtype=".../Emoji" itemid=…>` in an animated span), so the
/// others see them as Teams' own and not the system's glyphs. Only those
/// whose Teams id is known; never inside code; an emoji followed by a
/// skin tone or joined to another (ZWJ) stays text.
pub fn teams_emoji(html: &str) -> String {
    let table = emoji_table();
    let mut out = String::with_capacity(html.len());
    let mut code = 0usize; // inside <code>/<pre>
    let mut rest = html;
    while !rest.is_empty() {
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            let tag = &rest[..end];
            let name: String = tag.trim_start_matches(['<', '/']).chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
            if name == "code" || name == "pre" {
                if tag.starts_with("</") { code = code.saturating_sub(1) } else { code += 1 }
            }
            out.push_str(tag);
            rest = &rest[end..];
            continue;
        }
        let end = rest.find('<').unwrap_or(rest.len());
        let text = &rest[..end];
        rest = &rest[end..];
        if code > 0 {
            out.push_str(text);
            continue;
        }
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut i = 0;
        while i < chars.len() {
            let (at, c) = chars[i];
            let hit = table.get(&c).and_then(|list| {
                list.iter().find_map(|(key, id, alt)| {
                    // the key's characters, U+FE0F in the text skipped
                    let mut j = i;
                    for k in key.chars() {
                        while j < chars.len() && chars[j].1 == '\u{fe0f}' && k != '\u{fe0f}' {
                            j += 1;
                        }
                        if j >= chars.len() || chars[j].1 != k {
                            return None;
                        }
                        j += 1;
                    }
                    while j < chars.len() && chars[j].1 == '\u{fe0f}' {
                        j += 1;
                    }
                    let next = chars.get(j).map(|x| x.1);
                    let joined = next.is_some_and(|n| n == '\u{200d}' || ('\u{1f3fb}'..='\u{1f3ff}').contains(&n));
                    (!joined).then_some((j, *id, alt))
                })
            });
            match hit {
                Some((j, id, alt)) => {
                    out.push_str(&emoji_html(id, alt, None));
                    i = j;
                }
                None => {
                    let next = chars.get(i + 1).map_or(text.len(), |x| x.0);
                    out.push_str(&text[at..next]);
                    i += 1;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_organizations_emoji() {
        let ams = Some("https://br-prod.asyncgw.teams.microsoft.com");
        let h = emoji_html("cafe_bom;0-brs-d1-00ff", ":cafe_bom:", ams);
        assert_eq!(h, r#"<span title="cafe_bom" type="cafe_bom;0-brs-d1-00ff"><img itemscope="" itemtype="http://schema.skype.com/CustomEmoji" itemid="cafe_bom;0-brs-d1-00ff" src="https://br-prod.asyncgw.teams.microsoft.com/v1/objects/0-brs-d1-00ff/views/imgt2_anim" alt="cafe_bom" style="width:20px; height:20px"></span>"#);
        assert_eq!(to_plain(&format!("<p>oi {h}</p>")), "oi :cafe_bom:");
        // not an object id: only its text
        assert_eq!(emoji_html("x;../y", "<x>", ams), "&lt;x&gt;");
    }

    #[test]
    fn placeholder_quote_authors_get_a_name() {
        let quote = r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="1"><strong itemprop="mri" itemid="8:orgid:ana">Display Name</strong><span itemprop="time" itemid="1"></span><p itemprop="preview">deploy hoje?</p></blockquote>
<p>só depois do almoço</p>"#;
        let names = |m: &str| (m == "8:orgid:ana").then(|| "Ana & Bia".to_string());
        let named = name_quote_authors(quote, names);
        assert!(named.contains(r#"itemid="8:orgid:ana">Ana &amp; Bia</strong>"#), "{named}");
        assert_eq!(split_reply(&named).unwrap().0.author, "Ana & Bia");
        assert!(named.ends_with("<p>só depois do almoço</p>"));
        // nobody known: "someone", never "Display Name"
        assert!(name_quote_authors(quote, |_| None).contains(">someone</strong>"));
        // a written author, a forward and plain HTML stay as they are
        let written = quote.replace("Display Name", "Caio");
        assert_eq!(name_quote_authors(&written, names), written);
        let forward = r#"<blockquote itemtype="http://schema.skype.com/Forward"><strong itemid="8:orgid:ana">Display Name</strong></blockquote>"#;
        assert_eq!(name_quote_authors(forward, names), forward);
        assert_eq!(name_quote_authors("<p>oi</p>", names), "<p>oi</p>");
        assert_eq!(placeholder_quote_mris(quote), vec!["8:orgid:ana".to_string()]);
        assert!(placeholder_quote_mris(&written).is_empty());
    }

    #[test]
    fn mentions_are_links() {
        let r = to_rich(r#"<p>oi <span itemscope="" itemtype="http://schema.skype.com/Mention" itemid="3">Ana</span> e <a href="https://x.y">z</a></p>"#);
        assert_eq!(r.links, ["mention:3", "https://x.y"]);
        // the plain text is unchanged
        assert_eq!(to_plain(r#"<span itemscope="" itemtype="http://schema.skype.com/Mention" itemid="3">Ana</span>"#), "@Ana");
    }

    #[test]
    fn colors_as_marks() {
        let r = to_rich(r#"<p>a <span style="color:#FF0000">b</span> <span style="color:#000000; background-color:#FDD472">c</span></p>"#);
        let marks: Vec<(u8, u8)> = r.text.chars().filter_map(style::colors).collect();
        // red, back to none, then only the highlight (black is the theme's)
        assert_eq!(marks, [(1, 0), (0, 0), (0, 3)]);
        assert_eq!(to_plain(r#"<span style="color:#FF0000">b</span>"#), "b");
    }

    #[test]
    fn basics() {
        assert_eq!(to_plain("<p>oi &amp; tchau</p>"), "oi & tchau");
        assert_eq!(to_plain("a<br>b"), "a\nb");
        assert_eq!(to_plain("&#128512; &#x41;"), "😀 A");
        assert_eq!(to_plain("x & y"), "x & y");
        assert_eq!(from_plain("a<b\nc"), "<p>a&lt;b<br>c</p>");
    }

    #[test]
    fn whitespace_and_carriage_returns() {
        assert_eq!(to_plain("<p>Boa tarde,\r\n  pessoal.</p>\r\n<p>Todos</p>"), "Boa tarde, pessoal.\nTodos");
    }

    #[test]
    fn quoted_reply() {
        let html = r#"<blockquote itemscope="" itemtype="http://schema.skype.com/Reply" itemid="1"><strong itemprop="mri" itemid="8:orgid:x">Bia</strong><span itemprop="time" itemid="1"></span><p itemprop="preview">deploy hoje?</p></blockquote><p>só depois do almoço</p>"#;
        assert_eq!(to_plain(html), "> Bia: deploy hoje?\nsó depois do almoço");
        assert_eq!(preview(html), "só depois do almoço");
    }

    #[test]
    fn emoji_go_as_teams() {
        let h = teams_emoji("<p>oi 🙂 e 👍🏽 e 👨‍💻 &amp; ❤️ <code>🙂</code> 🌊</p>");
        assert!(h.contains(r#"itemid="smile""#) && h.contains(r#"alt="🙂""#), "{h}");
        assert!(h.contains(r#"itemid="1f30a_waterwave""#) && h.contains(r#"itemid="heart""#), "{h}");
        // a skin tone or a ZWJ sequence stays text; code too
        assert!(h.contains("👍🏽") && h.contains("👨‍💻") && h.contains("<code>🙂</code>") && h.contains("&amp;"), "{h}");
        // and back, as the readers do
        assert_eq!(to_plain(&h), "oi 🙂 e 👍🏽 e 👨‍💻 & ❤️ 🙂 🌊");
        assert_eq!(teams_emoji("<p>só texto</p>"), "<p>só texto</p>");
    }

    #[test]
    fn forward_quote_keeps_lines() {
        let html = r#"<p>olha isso</p><blockquote itemtype="http://schema.skype.com/Forward"> <p>linha 1</p> <p>&nbsp;</p> <p>linha 2</p> </blockquote>"#;
        assert_eq!(to_plain(html), "olha isso\n> linha 1\n>\n> linha 2");
    }

    #[test]
    fn forwards_split_out() {
        let fw = |t: &str| format!(r#"<blockquote itemtype="http://schema.skype.com/Forward">{t}</blockquote>"#);
        let reply = r#"<blockquote itemtype="http://schema.skype.com/Reply"><p>q</p></blockquote>"#;
        let html = format!("<p>olha</p>{}{}", fw(&format!("{reply}<p>um</p>")), fw("<p>dois</p>"));
        let (rest, f) = split_forwards(&html);
        assert_eq!(rest, "<p>olha</p>");
        assert_eq!(f, [format!("{reply}<p>um</p>"), "<p>dois</p>".to_string()]);
        let (rest, f) = split_forwards(reply);
        assert_eq!((rest.as_str(), f.len()), (reply, 0));
    }

    #[test]
    fn reply_roundtrip() {
        let html = reply_html("123", "8:orgid:x", "Ana <A>", "<p>oi &amp; tchau</p>", "resposta");
        assert_eq!(to_plain(&html), "> Ana <A>: oi & tchau\nresposta");
        assert_eq!(preview(&html), "resposta");
    }

    #[test]
    fn split_reply_parts() {
        let html = reply_html("1797013936480", "8:orgid:x", "Ana", "<p>o build passou</p>", "boa!");
        let (q, rest) = split_reply(&html).unwrap();
        assert_eq!(q.author, "Ana");
        assert_eq!(q.author_mri.as_deref(), Some("8:orgid:x"));
        assert_eq!(q.message_id.as_deref(), Some("1797013936480"));
        assert_eq!(q.text, "o build passou");
        assert_eq!(to_plain(&rest), "boa!");
        assert!(split_reply("<p>oi</p>").is_none());
        assert!(split_reply(r#"<blockquote itemtype="http://schema.skype.com/Forward"><p>x</p></blockquote>"#).is_none());
    }

    /// to_rich with marks shown as {code}
    fn rich(html: &str) -> (String, Vec<String>) {
        let r = to_rich(html);
        let text = r
            .text
            .chars()
            .map(|c| match style::of(c) {
                Some(code) => format!("{{{code}}}"),
                None => c.to_string(),
            })
            .collect();
        (text, r.links)
    }

    #[test]
    fn rich_text() {
        use style::*;
        let (t, links) = rich(&from_markdown(
            "a **b *bi*** ~~s~~ `c` [l](https://x.io)\n- **item**\n```\nfn x\n\n  y\n```",
        ));
        let link = with_link(0, Some(0));
        assert_eq!(
            t,
            format!(
                "a {{{b}}}b {{{bi}}}bi{{0}} {{{s}}}s{{0}} {{{c}}}c{{0}} {{{link}}}l\n• {{{b}}}item\n{{{pre}}}fn x\n\n{{{pre}}}  y",
                b = BOLD,
                bi = BOLD | ITALIC,
                s = STRIKE,
                c = CODE,
                pre = PRE | CODE,
            )
        );
        assert_eq!(links, ["https://x.io"]);
        assert_eq!(style::link(link), Some(0));
        // plain text stays plain, and to_plain has no marks
        assert_eq!(to_rich("<p>oi</p>").text, "oi");
        assert_eq!(to_plain(&from_markdown("**b** [l](https://x.io)")), "b l");
        // images: a linked box in rich text, [image] in plain text
        let img = r#"<p>olha<img src="https://x.asyncgw.teams.microsoft.com/v1/objects/0-a/views/imgo" itemtype="http://schema.skype.com/AMSImage" width="608" height="92" alt="imagem"></p>"#;
        let (t, links) = rich(img);
        assert_eq!(t, format!("olha {{{}}}\u{a0}📷\u{a0}image\u{a0}", with_link(IMAGE, Some(0))));
        assert_eq!(links, ["https://x.asyncgw.teams.microsoft.com/v1/objects/0-a/views/imgo"]);
        assert_eq!(to_plain(img), "olha[image]");
        assert_eq!(to_rich(img).image_sizes.get(&0), Some(&(608, 92)));
        let (t, _) = rich(r#"<img src="https://media2.giphy.com/m/giphy.gif" width="1" height="1">"#);
        assert!(t.ends_with("\u{a0}🎬\u{a0}GIF\u{a0}"), "{t}");
        // mentions
        let (t, _) = rich(r#"<p><span itemtype="http://schema.skype.com/Mention" itemid="0">Ana</span> oi</p>"#);
        assert_eq!(t, format!("{{{}}}@Ana{{0}} oi", with_link(MENTION, Some(0))));
    }

    #[test]
    fn markdown() {
        assert_eq!(from_markdown("oi"), "<p>oi</p>");
        assert_eq!(from_markdown("a <b> & c"), "<p>a &lt;b&gt; &amp; c</p>");
        assert_eq!(from_markdown("um\ndois\n\ntrês"), "<p>um<br>dois</p><p>três</p>");
        assert_eq!(
            from_markdown("**negrito** *itálico* _também_ ~~riscado~~ `a*b*c`"),
            "<p><strong>negrito</strong> <em>itálico</em> <em>também</em> <s>riscado</s> <code>a*b*c</code></p>"
        );
        // things that must stay as typed
        assert_eq!(from_markdown("snake_case_name e 2 * 3 * 4"), "<p>snake_case_name e 2 * 3 * 4</p>");
        assert_eq!(from_markdown("- um\n- dois"), "<ul><li>um</li><li>dois</li></ul>");
        assert_eq!(from_markdown("1. um\n2. dois"), "<ol><li>um</li><li>dois</li></ol>");
        assert_eq!(from_markdown("> citado\nresposta"), "<blockquote><p>citado</p></blockquote><p>resposta</p>");
        assert_eq!(from_markdown("a\n---\nb"), "<p>a</p><hr><p>b</p>");
        assert_eq!(
            from_markdown("```rust\nfn main() {\n  x < 1;\n}\n```"),
            crate::code::finish("<pre class=\"language-rust\"><code>fn main() {\n  x &lt; 1;\n}</code></pre>")
        );
        let l = from_markdown("veja https://x.com/a?b=1&c=2. e [docs](https://d.io/x_y)");
        assert!(l.contains(r#"<a href="https://x.com/a?b=1&amp;c=2" "#), "{l}");
        assert!(l.contains(r#">https://x.com/a?b=1&amp;c=2</a>. e "#), "{l}");
        assert!(l.contains(r#"<a href="https://d.io/x_y" "#) && l.contains(">docs</a>"), "{l}");
        // and back
        assert_eq!(to_plain(&from_markdown("1. um\n2. dois\n---\n- x")), "1. um\n2. dois\n──────────\n• x");
    }

    #[test]
    fn github_flavored_markdown() {
        // tables, with a header row
        assert_eq!(
            from_markdown("| a | b |\n|---|---|\n| 1 | **2** |"),
            "<table><tr><th>a</th><th>b</th></tr><tr><td>1</td><td><strong>2</strong></td></tr></table>"
        );
        // nested lists and task lists
        assert_eq!(
            from_markdown("- um\n  - dois\n- [x] feito\n- [ ] falta"),
            "<ul><li>um<ul><li>dois</li></ul></li><li>☑ feito</li><li>☐ falta</li></ul>"
        );
        assert_eq!(from_markdown("# Título\ntexto"), "<h1>Título</h1><p>texto</p>");
        assert_eq!(from_markdown("3. três\n4. quatro"), "<ol start=\"3\"><li>três</li><li>quatro</li></ol>");
        // typed HTML stays text; unsafe links lose their target
        assert_eq!(from_markdown("<b>oi</b>"), "<p>&lt;b&gt;oi&lt;/b&gt;</p>");
        assert_eq!(from_markdown("[x](javascript:alert(1))"), "<p>x</p>");
        // a URL inside a link is not linked twice
        let l = from_markdown("[https://a.io](https://a.io)");
        assert_eq!(l.matches("<a ").count(), 1, "{l}");
        // fenced code keeps --- and > as typed
        assert_eq!(from_markdown("```\n> a\n---\n```"), crate::code::finish("<pre><code>&gt; a\n---</code></pre>"));
    }

    #[test]
    fn reply_block_is_kept_whole() {
        let quote = r#"<blockquote itemscope="" itemtype="http://schema.skype.com/Reply" itemid="1"><strong>Ana</strong><p itemprop="preview">oi</p></blockquote>"#;
        let html = format!("{quote}<p>resposta</p>");
        assert_eq!(reply_block(&html), Some(quote));
        assert_eq!(reply_block("<blockquote><p>citação</p></blockquote>"), None);
    }

    #[test]
    fn table_with_line_breaks_between_tags() {
        // as Teams stores it: no empty first column
        let html = "<table>\n<tbody>\n<tr>\n<th>coluna A</th>\n<th>coluna B</th>\n</tr>\n<tr>\n<td>1</td>\n<td>dois</td>\n</tr>\n</tbody>\n</table>";
        let rich = to_rich(html);
        let rows: Vec<Vec<String>> = rich
            .text
            .lines()
            .filter(|l| l.starts_with(TABLE_ROW))
            .map(|r| r.chars().filter(|c| style::of(*c).is_none() && *c != TABLE_ROW).collect::<String>().split(TABLE_CELL).map(|c| c.trim().to_string()).collect())
            .collect();
        assert_eq!(rows, [["coluna A", "coluna B"], ["1", "dois"]]);
    }

    #[test]
    fn tables() {
        let html = "<table><tr><th>Name</th><th>Qty</th></tr><tr><td><p>apple</p></td><td>3</td></tr></table>";
        let rich = to_rich(html);
        let rows: Vec<&str> = rich.text.lines().filter(|l| l.starts_with(TABLE_ROW)).collect();
        assert_eq!(rows.len(), 2);
        let plain: Vec<String> = rows
            .iter()
            .map(|r| r.chars().filter(|c| style::of(*c).is_none() && *c != TABLE_ROW).collect::<String>())
            .map(|r| r.replace(TABLE_CELL, "|").trim().to_string())
            .collect();
        assert_eq!(plain, ["Name|Qty", "apple |3"]);
        assert_eq!(to_plain(html).lines().next(), Some("Name │ Qty"));
    }

    #[test]
    fn sends_mentions() {
        let ana = Mention { name: "Ana Souza".into(), mri: "8:orgid:a".into(), contact: false };
        let bo = Mention { name: "Bo".into(), mri: "8:orgid:b".into(), contact: false };
        let gone = Mention { name: "Cy".into(), mri: "8:orgid:c".into(), contact: false };
        let html = from_markdown("oi @Ana Souza e @Bo, `@Bo` @Bob");
        let (h, m) = with_mentions(&html, &[ana, bo, gone]);
        assert_eq!(
            h,
            r#"<p>oi <span itemscope="" itemtype="http://schema.skype.com/Mention" itemid="0">Ana Souza</span> e <span itemscope="" itemtype="http://schema.skype.com/Mention" itemid="1">Bo</span>, <code>@Bo</code> @Bob</p>"#
        );
        let m: serde_json::Value = serde_json::from_str(&m).unwrap();
        assert_eq!(m[1]["mri"], "8:orgid:b");
        assert_eq!(m[1]["itemid"], "1");
        assert_eq!(m.as_array().unwrap().len(), 2);
        assert_eq!(to_plain(&h), "oi @Ana Souza e @Bo, @Bo @Bob");
    }

    #[test]
    fn emoji_mentions_code() {
        assert_eq!(
            to_plain(r#"<p><span itemtype="http://schema.skype.com/Mention" itemid="0">Ana</span> ok <img itemtype="http://schema.skype.com/Emoji" alt="😎" src="x"></p>"#),
            "@Ana ok 😎"
        );
        assert_eq!(to_plain(r#"<p><img alt="image" src="x"></p><p>olha</p>"#), "[image]\nolha");

        // someone outside the chat: a shared contact card, shown "🪪 Name"
        let dee = Mention { name: "Dee".into(), mri: "8:orgid:d".into(), contact: true };
        let (h, list) = with_mentions("<p>fala com @Dee</p>", std::slice::from_ref(&dee));
        assert!(h.contains(r#"itemscope="Share_Contact_Card" itemid="0">Dee</span>"#));
        assert!(h.contains(r#"src="data:image/png;base64,"#));
        assert!(list.contains("share-contact"));
        assert_eq!(to_plain(&h), "fala com 🪪 Dee");
        // an edit shows the card as "🪪 Dee": it stays a card
        let (again, _) = with_mentions("<p>fala com 🪪 Dee</p>", &[dee]);
        assert_eq!(again, h);
        assert_eq!(
            to_plain(r#"tudo certo<img itemtype="http://schema.skype.com/Emoji" alt="thisisfine" src="x">"#),
            "tudo certo :thisisfine:"
        );
        assert_eq!(to_plain(r#"<p><img alt="imagem" src="x"></p>"#), "[image]");
        assert_eq!(to_plain(r#"<img alt="🙏" src="x">"#), "🙏");
        assert_eq!(to_plain("<p>veja:</p><pre>fn  main() {\n  x\n}</pre>"), "veja:\nfn  main() {\n  x\n}");
    }
}
