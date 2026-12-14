//! A message being written, as rich text: what the message box edits
//! (formatting shows as formatting, no Markdown in sight), and its HTML
//! both ways, in the shapes the Teams client itself sends.
//!
//! The text is a list of chars; each char has a `Mark` (inline style) and
//! each line (split by '\n') a `Block` (paragraph, heading, list item,
//! quote, code, rule, table row). Table cells are split by `CELL`.

use crate::html::{self, escape, Mention};

/// Splits the cells of a table row (a private-use char, never in real text).
pub const CELL: char = html::TABLE_CELL;

pub mod flag {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const STRIKE: u8 = 8;
    pub const CODE: u8 = 16;
}

/// Font colors, as Teams' color picker sends them: (name, CSS color).
pub const COLORS: [(&str, &str); 8] = [
    ("red", "#B6424C"),
    ("orange", "#CD5937"),
    ("yellow", "#FDC030"),
    ("lime", "#BDCB4C"),
    ("green", "#2B9B62"),
    ("teal", "#37797B"),
    ("blue", "#1E53A3"),
    ("purple", "#A5397A"),
];

/// Highlight (marker) colors, as Teams sends them.
pub const HIGHLIGHTS: [(&str, &str); 7] = [
    ("red", "#DF9299"),
    ("orange", "#F4A593"),
    ("yellow", "#FDD472"),
    ("lime", "#E5F18F"),
    ("green", "#82CDA8"),
    ("blue", "#C7D4E8"),
    ("pink", "#EBD3E1"),
];

/// A char's inline style. Colors, link and mention are 1 + an index
/// (0: none): into `COLORS`, `HIGHLIGHTS`, `Draft::links`, `Draft::mentions`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Hash)]
pub struct Mark {
    pub flags: u8,
    pub color: u8,
    pub highlight: u8,
    pub link: u16,
    pub mention: u16,
}

impl Mark {
    pub fn has(&self, f: u8) -> bool {
        self.flags & f != 0
    }

    /// What typing right after this char continues: the style, not the
    /// link or the mention.
    pub fn typing(self) -> Mark {
        Mark { link: 0, mention: 0, ..self }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Kind {
    #[default]
    Para,
    H1,
    H2,
    H3,
    Bullet,
    Numbered,
    Quote,
    Code,
    /// a horizontal rule (its line has no text)
    Rule,
    /// a table row; `head`: the header row
    Row { head: bool },
}

impl Kind {
    pub fn is_list(self) -> bool {
        matches!(self, Kind::Bullet | Kind::Numbered)
    }

    pub fn is_row(self) -> bool {
        matches!(self, Kind::Row { .. })
    }

    /// The kind of a line made by Enter at the end of this one.
    fn next(self) -> Kind {
        match self {
            Kind::H1 | Kind::H2 | Kind::H3 | Kind::Rule => Kind::Para,
            Kind::Row { .. } => Kind::Row { head: false },
            k => k,
        }
    }
}

/// A line's kind and indent (list nesting; paragraph margin).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Block {
    pub kind: Kind,
    pub indent: u8,
    /// continues the line before it after a line break (`<br>`): the same
    /// paragraph or list item, not a new one
    pub soft: bool,
}

impl Block {
    pub fn of(kind: Kind) -> Self {
        Block { kind, indent: 0, soft: false }
    }
}

pub const MAX_INDENT: u8 = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub text: Vec<char>,
    /// one per char (a '\n' has the default)
    pub marks: Vec<Mark>,
    /// one per line
    pub blocks: Vec<Block>,
    pub links: Vec<String>,
    pub mentions: Vec<Mention>,
}

impl Default for Draft {
    fn default() -> Self {
        Draft { text: Vec::new(), marks: Vec::new(), blocks: vec![Block::default()], links: Vec::new(), mentions: Vec::new() }
    }
}

impl Draft {
    pub fn new() -> Self {
        Self::default()
    }

    /// Plain text, as typed.
    pub fn plain(&self) -> String {
        self.text.iter().map(|&c| if c == CELL { '\t' } else { c }).collect()
    }

    /// Nothing worth sending: only blank text, no rule, no table.
    pub fn is_blank(&self) -> bool {
        self.text.iter().all(|c| c.is_whitespace() || *c == CELL)
            && !self.blocks.iter().any(|b| matches!(b.kind, Kind::Rule | Kind::Row { .. }))
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.blocks.len() == 1 && self.blocks[0] == Block::default()
    }

    pub fn line_count(&self) -> usize {
        self.blocks.len()
    }

    /// The line char `i` is on (`i` may be the length: the last line).
    pub fn line_of(&self, i: usize) -> usize {
        self.text[..i.min(self.text.len())].iter().filter(|&&c| c == '\n').count()
    }

    pub fn line_start(&self, line: usize) -> usize {
        if line == 0 {
            return 0;
        }
        let mut n = 0;
        for (i, &c) in self.text.iter().enumerate() {
            if c == '\n' {
                n += 1;
                if n == line {
                    return i + 1;
                }
            }
        }
        self.text.len()
    }

    /// Where line `line` ends: its '\n', or the end of the text.
    pub fn line_end(&self, line: usize) -> usize {
        let s = self.line_start(line);
        self.text[s..].iter().position(|&c| c == '\n').map_or(self.text.len(), |p| s + p)
    }

    pub fn line_range(&self, line: usize) -> std::ops::Range<usize> {
        self.line_start(line)..self.line_end(line)
    }

    pub fn line_text(&self, line: usize) -> &[char] {
        &self.text[self.line_range(line)]
    }

    /// The number a numbered item shows: 1 + the items before it in the
    /// same list at the same indent.
    pub fn number_of(&self, line: usize) -> usize {
        let b = self.blocks[line];
        let mut n = 1;
        let mut l = line;
        while l > 0 {
            l -= 1;
            let p = self.blocks[l];
            if p.soft && p.kind.is_list() {
                continue;
            }
            if !p.kind.is_list() || p.indent < b.indent {
                break;
            }
            if p.indent == b.indent {
                if p.kind != Kind::Numbered {
                    break;
                }
                n += 1;
            }
        }
        n
    }

    /// Inserts `s` at `at`, every char with `mark`. Each '\n' makes a line
    /// like the one it splits (a heading's next line is a paragraph).
    pub fn insert(&mut self, at: usize, s: &[char], mark: Mark) {
        let at = at.min(self.text.len());
        let line = self.line_of(at);
        let new = s.iter().filter(|&&c| c == '\n').count();
        if new > 0 {
            let b = self.blocks[line];
            let next = Block { kind: b.kind.next(), indent: b.indent, soft: false };
            self.blocks.splice(line + 1..line + 1, std::iter::repeat_n(next, new));
        }
        self.text.splice(at..at, s.iter().copied());
        self.marks.splice(at..at, s.iter().map(|&c| if c == '\n' { Mark::default() } else { mark }));
    }

    /// Removes `a..b`; lines it joins take the first one's block.
    pub fn remove(&mut self, a: usize, b: usize) {
        let (a, b) = (a.min(self.text.len()), b.min(self.text.len()));
        if a >= b {
            return;
        }
        let line = self.line_of(a);
        let gone = self.text[a..b].iter().filter(|&&c| c == '\n').count();
        // whole lines, from a line's start through a line break: the line
        // after keeps its own block
        let whole = gone > 0 && a == self.line_start(line) && self.text[b - 1] == '\n';
        let first = if whole { line } else { line + 1 };
        self.blocks.drain(first..first + gone);
        self.text.drain(a..b);
        self.marks.drain(a..b);
    }

    /// Changes the marks of `a..b` (not of line breaks).
    pub fn set_marks(&mut self, a: usize, b: usize, f: impl Fn(&mut Mark)) {
        for i in a..b.min(self.text.len()) {
            if self.text[i] != '\n' {
                f(&mut self.marks[i]);
            }
        }
    }

    /// Whether every char (not line breaks) of `a..b` passes `f`.
    pub fn all_marks(&self, a: usize, b: usize, f: impl Fn(&Mark) -> bool) -> bool {
        let mut any = false;
        for i in a..b.min(self.text.len()) {
            if self.text[i] != '\n' {
                any = true;
                if !f(&self.marks[i]) {
                    return false;
                }
            }
        }
        any
    }

    pub fn add_link(&mut self, url: &str) -> u16 {
        if let Some(i) = self.links.iter().position(|l| l == url) {
            return i as u16 + 1;
        }
        self.links.push(url.to_string());
        self.links.len() as u16
    }

    pub fn add_mention(&mut self, p: Mention) -> u16 {
        if let Some(i) = self.mentions.iter().position(|m| *m == p) {
            return i as u16 + 1;
        }
        self.mentions.push(p);
        self.mentions.len() as u16
    }

    /// The chars around `i` with the same mention (`i` inside it).
    pub fn mention_run(&self, i: usize) -> Option<(usize, usize)> {
        let m = self.marks.get(i)?.mention;
        if m == 0 {
            return None;
        }
        let mut a = i;
        while a > 0 && self.marks[a - 1].mention == m {
            a -= 1;
        }
        let mut b = i + 1;
        while b < self.marks.len() && self.marks[b].mention == m {
            b += 1;
        }
        Some((a, b))
    }

    /// Lines with no text and the paragraph kind at both ends are dropped,
    /// so is whitespace at the very start and end.
    pub fn trimmed(&self) -> Draft {
        let mut d = self.clone();
        let blank = |d: &Draft, l: usize| d.blocks[l].kind == Kind::Para && d.line_text(l).iter().all(|c| c.is_whitespace());
        while d.line_count() > 1 && blank(&d, d.line_count() - 1) {
            let s = d.line_start(d.line_count() - 1);
            d.remove(s - 1, d.text.len());
        }
        while d.line_count() > 1 && blank(&d, 0) {
            let e = d.line_end(0);
            d.remove(0, e + 1);
        }
        d
    }

    // ---------- HTML ----------

    /// The HTML to send and the `mentions` property (a JSON string).
    pub fn to_html(&self) -> (String, String) {
        let d = self.trimmed();
        let mut w = HtmlOut { d: &d, out: String::new(), mentions: Vec::new() };
        w.blocks();
        (w.out, serde_json::Value::Array(w.mentions).to_string())
    }

    /// A message's HTML as a draft (to edit it); `people` are its mentions.
    /// Also says what could not come along ("images").
    pub fn from_html(html_text: &str, people: &[Mention]) -> (Draft, Vec<&'static str>) {
        let mut r = HtmlIn { people, ..HtmlIn::default() };
        let mut rest = html_text;
        loop {
            let Some(lt) = rest.find('<') else {
                r.text(rest);
                break;
            };
            let Some(gt) = rest[lt..].find('>') else {
                r.text(rest);
                break;
            };
            r.text(&rest[..lt]);
            r.tag(&rest[lt + 1..lt + gt]);
            rest = &rest[lt + gt + 1..];
        }
        let lost = r.lost.clone();
        (r.finish(), lost)
    }
}

// ---------- draft -> HTML ----------

struct HtmlOut<'a> {
    d: &'a Draft,
    out: String,
    mentions: Vec<serde_json::Value>,
}

impl HtmlOut<'_> {
    fn blocks(&mut self) {
        let d = self.d;
        let n = d.line_count();
        let mut l = 0;
        while l < n {
            let b = d.blocks[l];
            match b.kind {
                Kind::Bullet | Kind::Numbered => {
                    let end = (l..n).find(|&i| !d.blocks[i].kind.is_list()).unwrap_or(n);
                    self.list(l, end);
                    l = end;
                }
                Kind::Quote => {
                    let end = (l..n).find(|&i| d.blocks[i].kind != Kind::Quote).unwrap_or(n);
                    self.out.push_str("<blockquote>");
                    for i in l..end {
                        if d.blocks[i].soft && i > l {
                            self.out.truncate(self.out.len() - "</p>".len());
                            self.out.push_str("<br>");
                        } else {
                            self.out.push_str("<p>");
                        }
                        if d.line_range(i).is_empty() {
                            self.out.push_str("&nbsp;");
                        }
                        self.inline(d.line_range(i));
                        self.out.push_str("</p>");
                    }
                    self.out.push_str("</blockquote>");
                    l = end;
                }
                Kind::Code => {
                    let end = (l..n).find(|&i| d.blocks[i].kind != Kind::Code).unwrap_or(n);
                    let lines: Vec<String> = (l..end).map(|i| escape(&d.line_text(i).iter().collect::<String>())).collect();
                    self.out.push_str(&format!("<pre><code>{}</code></pre>", lines.join("\n")));
                    l = end;
                }
                Kind::Row { .. } => {
                    let end = (l..n).find(|&i| !d.blocks[i].kind.is_row()).unwrap_or(n);
                    self.table(l, end);
                    l = end;
                }
                Kind::Rule => {
                    self.out.push_str("<hr>");
                    l += 1;
                }
                Kind::H1 | Kind::H2 | Kind::H3 => {
                    let h = match b.kind {
                        Kind::H1 => 1,
                        Kind::H2 => 2,
                        _ => 3,
                    };
                    self.out.push_str(&format!("<h{h}>"));
                    self.inline(d.line_range(l));
                    l = self.soft_lines(l + 1, b.kind);
                    self.out.push_str(&format!("</h{h}>"));
                }
                Kind::Para => {
                    if b.indent > 0 {
                        self.out.push_str(&format!("<p style=\"margin-left:{}px\">", 40 * b.indent as u32));
                    } else {
                        self.out.push_str("<p>");
                    }
                    let r = d.line_range(l);
                    if r.is_empty() {
                        self.out.push_str("&nbsp;");
                    }
                    self.inline(r);
                    l = self.soft_lines(l + 1, Kind::Para);
                    self.out.push_str("</p>");
                }
            }
        }
    }

    /// From line `l`, the soft lines of `kind` (each after a `<br>`);
    /// gives the line after them.
    fn soft_lines(&mut self, mut l: usize, kind: Kind) -> usize {
        while l < self.d.line_count() && self.d.blocks[l].soft && self.d.blocks[l].kind == kind {
            self.out.push_str("<br>");
            self.inline(self.d.line_range(l));
            l += 1;
        }
        l
    }

    /// Lines `a..b`, all list items: nested lists by indent.
    fn list(&mut self, a: usize, b: usize) {
        let tag = |k: Kind| if k == Kind::Numbered { "ol" } else { "ul" };
        // open lists: (tag, indent)
        let mut open: Vec<(&str, u8)> = Vec::new();
        for l in a..b {
            let blk = self.d.blocks[l];
            if blk.soft && l > a {
                self.out.push_str("<br>");
                self.inline(self.d.line_range(l));
                continue;
            }
            let t = tag(blk.kind);
            while open.last().is_some_and(|&(_, ind)| ind > blk.indent) {
                let (t, _) = open.pop().unwrap();
                self.out.push_str(&format!("</li></{t}>"));
            }
            match open.last() {
                Some(&(ot, ind)) if ind == blk.indent && ot == t => self.out.push_str("</li>"),
                Some(&(ot, ind)) if ind == blk.indent => {
                    self.out.push_str(&format!("</li></{ot}>"));
                    open.pop();
                }
                _ => {}
            }
            if open.last().is_none_or(|&(_, ind)| ind < blk.indent) {
                self.out.push_str(&format!("<{t}>"));
                open.push((t, blk.indent));
            }
            self.out.push_str("<li>");
            self.inline(self.d.line_range(l));
        }
        while let Some((t, _)) = open.pop() {
            self.out.push_str(&format!("</li></{t}>"));
        }
    }

    fn table(&mut self, a: usize, b: usize) {
        self.out.push_str("<table><tbody>");
        for l in a..b {
            let head = self.d.blocks[l] == Block::of(Kind::Row { head: true });
            let cell = if head { "th" } else { "td" };
            self.out.push_str("<tr>");
            let r = self.d.line_range(l);
            let mut start = r.start;
            for i in r.start..=r.end {
                if i == r.end || self.d.text[i] == CELL {
                    self.out.push_str(&format!("<{cell}>"));
                    self.inline(start..i);
                    self.out.push_str(&format!("</{cell}>"));
                    start = i + 1;
                }
            }
            self.out.push_str("</tr>");
        }
        self.out.push_str("</tbody></table>");
    }

    /// Chars of one line as inline HTML: a run per mark.
    fn inline(&mut self, r: std::ops::Range<usize>) {
        let d = self.d;
        let mut i = r.start;
        while i < r.end {
            let m = d.marks[i];
            let mut j = i + 1;
            while j < r.end && d.marks[j] == m {
                j += 1;
            }
            let raw = self.run_text(i, j, r.start, r.end);
            let nbsp = |s: String| s.replace(NBSP_MARK, "&nbsp;");
            if m.mention > 0 {
                let p = &d.mentions[m.mention as usize - 1];
                let id = self.mentions.len();
                self.out.push_str(&html::mention_span(id, p, &nbsp(escape(&raw))));
                self.mentions.push(html::mention_entry(id, p));
                i = j;
                continue;
            }
            let link = (m.link > 0).then(|| d.links[m.link as usize - 1].clone()).filter(|u| html::safe_url(u));
            let mut close = Vec::new();
            if let Some(u) = &link {
                let u = escape(u);
                self.out.push_str(&format!(r#"<a href="{u}" rel="noreferrer noopener" target="_blank" title="{u}">"#));
                close.push("</a>");
            }
            let mut css = Vec::new();
            if m.color > 0 {
                css.push(format!("color:{}", COLORS[m.color as usize - 1].1));
            }
            if m.highlight > 0 {
                css.push(format!("background-color:{}", HIGHLIGHTS[m.highlight as usize - 1].1));
            }
            if !css.is_empty() {
                self.out.push_str(&format!("<span style=\"{}\">", css.join("; ")));
                close.push("</span>");
            }
            for (f, open, end) in [
                (flag::BOLD, "<strong>", "</strong>"),
                (flag::ITALIC, "<em>", "</em>"),
                (flag::UNDERLINE, "<u>", "</u>"),
                (flag::STRIKE, "<s>", "</s>"),
                (flag::CODE, "<code>", "</code>"),
            ] {
                if m.has(f) {
                    self.out.push_str(open);
                    close.push(end);
                }
            }
            // bare addresses become links, as in Teams
            if link.is_none() && !m.has(flag::CODE) {
                self.out.push_str(&nbsp(html::autolink(&raw)));
            } else {
                self.out.push_str(&nbsp(escape(&raw)));
            }
            for c in close.iter().rev() {
                self.out.push_str(c);
            }
            i = j;
        }
    }

    /// The text of `a..b`, with `NBSP_MARK` for spaces HTML would collapse
    /// (at a line's ends, or after another space).
    fn run_text(&self, a: usize, b: usize, line_a: usize, line_b: usize) -> String {
        (a..b)
            .map(|i| {
                let c = self.d.text[i];
                let keep = c == ' ' && (i == line_a || i + 1 == line_b || self.d.text[i - 1] == ' ');
                if keep { NBSP_MARK } else { c }
            })
            .collect()
    }
}

/// Stands for `&nbsp;` until the text is escaped.
const NBSP_MARK: char = '\u{E00F}';

// ---------- HTML -> draft ----------

#[derive(Default)]
struct HtmlIn<'a> {
    people: &'a [Mention],
    lines: Vec<(Block, Vec<(char, Mark)>)>,
    /// the next text starts a new line
    need_line: bool,
    open: [u16; 5],
    /// open spans: (color, highlight, mention) they set (0: unchanged)
    spans: Vec<(u8, u8, bool)>,
    link: u16,
    links: Vec<String>,
    mentions: Vec<Mention>,
    /// inside a mention span: its text so far
    mention_text: Option<String>,
    /// open lists: ordered?
    lists: Vec<bool>,
    quotes: usize,
    /// inside a reply's quote: skipped
    reply: usize,
    pre: usize,
    heading: Option<Kind>,
    margin: u8,
    row: Option<bool>,
    cells: usize,
    cells_in_row: usize,
    lost: Vec<&'static str>,
}

impl HtmlIn<'_> {
    /// The block new text goes into here.
    fn context(&self) -> Block {
        if self.pre > 0 {
            return Block::of(Kind::Code);
        }
        if let Some(head) = self.row {
            return Block::of(Kind::Row { head });
        }
        if let Some(&ordered) = self.lists.last() {
            let kind = if ordered { Kind::Numbered } else { Kind::Bullet };
            return Block { kind, indent: (self.lists.len() as u8 - 1).min(MAX_INDENT), soft: false };
        }
        if self.quotes > 0 {
            return Block::of(Kind::Quote);
        }
        if let Some(h) = self.heading {
            return Block::of(h);
        }
        Block { kind: Kind::Para, indent: self.margin, soft: false }
    }

    fn mark(&self) -> Mark {
        let mut flags = 0;
        for (i, f) in [flag::BOLD, flag::ITALIC, flag::UNDERLINE, flag::STRIKE, flag::CODE].into_iter().enumerate() {
            if self.open[i] > 0 {
                flags |= f;
            }
        }
        let color = self.spans.iter().rev().map(|s| s.0).find(|&c| c > 0).unwrap_or(0);
        let highlight = self.spans.iter().rev().map(|s| s.1).find(|&c| c > 0).unwrap_or(0);
        Mark { flags, color, highlight, link: self.link, mention: 0 }
    }

    fn start_line(&mut self, b: Block) {
        self.lines.push((b, Vec::new()));
        self.need_line = false;
    }

    /// The line text goes on, made if needed.
    fn line(&mut self) -> &mut Vec<(char, Mark)> {
        if self.need_line || self.lines.is_empty() {
            let b = self.context();
            self.start_line(b);
        }
        &mut self.lines.last_mut().unwrap().1
    }

    fn push(&mut self, c: char, m: Mark) {
        self.line().push((c, m));
    }

    fn text(&mut self, raw: &str) {
        // nothing between a table's cells
        if self.reply > 0 || raw.is_empty() || (self.row.is_some() && self.cells == 0) {
            return;
        }
        let decoded = html::decode_entities(raw);
        if let Some(t) = &mut self.mention_text {
            t.push_str(&decoded);
            return;
        }
        let m = self.mark();
        if self.pre > 0 {
            for c in decoded.chars().filter(|&c| c != '\r') {
                if c == '\n' {
                    self.start_line(Block::of(Kind::Code));
                } else {
                    self.push(c, m);
                }
            }
            return;
        }
        for c in decoded.chars() {
            if c.is_whitespace() && c != '\u{a0}' {
                // collapse like a browser; nothing at a line's start
                let at_start = self.need_line || self.lines.last().is_none_or(|l| l.1.is_empty());
                let after_space = self.lines.last().and_then(|l| l.1.last()).is_some_and(|(p, _)| *p == ' ' || *p == CELL);
                if !at_start && !after_space {
                    self.push(' ', m);
                }
            } else if c == '\u{a0}' {
                self.push(' ', m);
            } else {
                self.push(c, m);
            }
        }
    }

    /// A block element starts or ends: what follows is on a new line.
    fn block_edge(&mut self) {
        if self.cells == 0 {
            self.need_line = true;
        }
    }

    fn tag(&mut self, tag: &str) {
        let closing = tag.starts_with('/');
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if self.reply > 0 {
            match (name.as_str(), closing) {
                ("blockquote", false) => self.reply += 1,
                ("blockquote", true) => self.reply -= 1,
                _ => {}
            }
            return;
        }
        let slot = match name.as_str() {
            "b" | "strong" => Some(0),
            "i" | "em" => Some(1),
            "u" | "ins" => Some(2),
            "s" | "strike" | "del" => Some(3),
            "code" if self.pre == 0 => Some(4),
            _ => None,
        };
        if let Some(i) = slot {
            self.open[i] = if closing { self.open[i].saturating_sub(1) } else { self.open[i] + 1 };
            return;
        }
        match (name.as_str(), closing) {
            ("p" | "div", false) => {
                self.block_edge();
                self.margin = margin(tag);
            }
            ("p" | "div", true) => {
                // an empty paragraph is a blank line
                if self.cells == 0 && self.need_line {
                    let b = self.context();
                    self.start_line(b);
                }
                self.block_edge();
                self.margin = 0;
            }
            ("br", _) => {
                if self.cells > 0 {
                    let m = self.mark();
                    self.push(' ', m);
                } else {
                    // the line so far ends here, even an empty one; the
                    // next one goes on the same paragraph or item
                    self.line();
                    let mut b = self.context();
                    b.soft = b.kind != Kind::Code;
                    self.start_line(b);
                }
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                self.block_edge();
                self.heading = Some(match name.as_str() {
                    "h1" => Kind::H1,
                    "h2" => Kind::H2,
                    _ => Kind::H3,
                });
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => {
                self.heading = None;
                self.block_edge();
            }
            ("ul", false) => {
                self.block_edge();
                self.lists.push(false);
            }
            ("ol", false) => {
                self.block_edge();
                self.lists.push(true);
            }
            ("ul" | "ol", true) => {
                self.lists.pop();
                self.block_edge();
            }
            ("li", _) => self.block_edge(),
            ("blockquote", false) if tag.contains("schema.skype.com/Reply") => self.reply = 1,
            ("blockquote", false) => {
                self.block_edge();
                self.quotes += 1;
            }
            ("blockquote", true) => {
                self.quotes = self.quotes.saturating_sub(1);
                self.block_edge();
            }
            ("pre", false) => {
                self.block_edge();
                self.pre += 1;
            }
            ("pre", true) => {
                self.pre = self.pre.saturating_sub(1);
                self.block_edge();
            }
            ("hr", _) => {
                self.start_line(Block::of(Kind::Rule));
                self.need_line = true;
            }
            ("tr", false) => {
                self.block_edge();
                self.row = Some(false);
                let b = self.context();
                self.start_line(b);
            }
            ("tr", true) => {
                self.row = None;
                self.need_line = true;
            }
            ("td" | "th", false) => {
                if name == "th" {
                    self.row = Some(true);
                    if let Some(l) = self.lines.last_mut() {
                        l.0 = Block::of(Kind::Row { head: true });
                    }
                }
                if self.cells_in_row > 0 {
                    self.push(CELL, Mark::default());
                }
                self.cells += 1;
                self.cells_in_row += 1;
            }
            ("td" | "th", true) => self.cells = self.cells.saturating_sub(1),
            ("a", false) => {
                self.link = html::attr(tag, "href").map(html::decode_entities).filter(|u| html::safe_url(u)).map_or(0, |u| {
                    if let Some(i) = self.links.iter().position(|l| *l == u) {
                        i as u16 + 1
                    } else {
                        self.links.push(u);
                        self.links.len() as u16
                    }
                });
            }
            ("a", true) => self.link = 0,
            ("span", false) => {
                let mention = tag.contains("schema.skype.com/Mention");
                if mention {
                    self.mention_text = Some(String::new());
                }
                let style = html::attr(tag, "style").unwrap_or("");
                let color = css(style, "color").and_then(|c| nearest(c, &COLORS)).unwrap_or(0);
                let highlight = css(style, "background-color").and_then(|c| nearest(c, &HIGHLIGHTS)).unwrap_or(0);
                self.spans.push((color, highlight, mention));
            }
            ("span", true) => {
                if let Some((_, _, true)) = self.spans.pop() {
                    self.end_mention();
                }
            }
            ("img", false) => {
                let emoji = tag.contains("schema.skype.com/Emoji") || tag.contains("emoticon");
                // the contact card's 🪪 belongs to the mention after it
                if tag.contains("itemid=\"idcard\"") {
                    return;
                }
                match html::attr(tag, "alt").filter(|a| !a.is_empty()) {
                    Some(alt) if emoji || !alt.is_ascii() && alt.chars().count() <= 3 => {
                        let m = self.mark();
                        for c in html::decode_entities(alt).chars() {
                            self.push(c, m);
                        }
                    }
                    _ => {
                        if !self.lost.contains(&"images") {
                            self.lost.push("images");
                        }
                    }
                }
            }
            _ => {}
        }
        if name == "tr" && !closing {
            self.cells_in_row = 0;
        }
    }

    fn end_mention(&mut self) {
        let Some(text) = self.mention_text.take() else { return };
        let name = text.trim();
        let mut m = self.mark();
        if let Some(p) = self.people.iter().find(|p| p.name == name) {
            m.mention = if let Some(i) = self.mentions.iter().position(|x| x == p) {
                i as u16 + 1
            } else {
                self.mentions.push(p.clone());
                self.mentions.len() as u16
            };
        }
        for c in name.chars() {
            self.push(c, m);
        }
    }

    fn finish(mut self) -> Draft {
        // trailing spaces of each line go, and blank lines at the ends
        for (_, l) in &mut self.lines {
            while l.last().is_some_and(|(c, _)| *c == ' ') {
                l.pop();
            }
            // nor spaces before a cell's end
            let mut i = 1;
            while i < l.len() {
                if l[i].0 == CELL && l[i - 1].0 == ' ' {
                    l.remove(i - 1);
                    i = (i - 1).max(1);
                } else {
                    i += 1;
                }
            }
        }
        let mut d = Draft { links: self.links, mentions: self.mentions, blocks: Vec::new(), ..Draft::default() };
        for (n, (b, l)) in self.lines.into_iter().enumerate() {
            if n > 0 {
                d.text.push('\n');
                d.marks.push(Mark::default());
            }
            d.blocks.push(b);
            for (c, m) in l {
                d.text.push(c);
                d.marks.push(m);
            }
        }
        if d.blocks.is_empty() {
            d.blocks.push(Block::default());
        }
        d.trimmed()
    }
}

/// The palette (color, highlight) of a received span's inline style, for
/// showing: grays, black and white are left to the theme (text pasted
/// from elsewhere often carries black, unreadable on a dark terminal).
pub fn span_colors(style: &str) -> (u8, u8) {
    let pick = |prop: &str, palette: &[(&str, &str)]| {
        css(style, prop)
            .filter(|c| rgb(c).is_some_and(|[r, g, b]| r.max(g).max(b) - r.min(g).min(b) >= 40))
            .and_then(|c| nearest(c, palette))
            .unwrap_or(0)
    };
    (pick("color", &COLORS), pick("background-color", &HIGHLIGHTS))
}

/// `margin-left:80px` -> indent 2.
fn margin(tag: &str) -> u8 {
    let style = html::attr(tag, "style").unwrap_or("");
    css(style, "margin-left")
        .and_then(|v| v.trim_end_matches("px").trim().parse::<f32>().ok())
        .map_or(0, |px| ((px / 40.0).round() as u8).min(MAX_INDENT))
}

/// A property's value in an inline style.
fn css<'a>(style: &'a str, prop: &str) -> Option<&'a str> {
    style.split(';').find_map(|d| {
        let (k, v) = d.split_once(':')?;
        (k.trim().eq_ignore_ascii_case(prop)).then(|| v.trim())
    })
}

/// 1 + the palette entry closest to a CSS color (`#rrggbb`, `rgb(r,g,b)`).
fn nearest(color: &str, palette: &[(&str, &str)]) -> Option<u8> {
    let c = rgb(color)?;
    palette
        .iter()
        .enumerate()
        .filter_map(|(i, (_, p))| rgb(p).map(|p| (i, p)))
        .min_by_key(|(_, p)| {
            // "redmean": closer to what the eye sees than plain RGB distance
            let r = (p[0] as i64 + c[0] as i64) / 2;
            let d = |k: usize| (p[k] as i64 - c[k] as i64).pow(2);
            (512 + r) * d(0) + 1024 * d(1) + (767 - r) * d(2)
        })
        .map(|(i, _)| i as u8 + 1)
}

/// `#rrggbb` or `rgb(r, g, b)` as bytes.
pub fn rgb(color: &str) -> Option<[u8; 3]> {
    let c = color.trim();
    if let Some(h) = c.strip_prefix('#').filter(|h| h.len() == 6) {
        let v = u32::from_str_radix(h, 16).ok()?;
        return Some([(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    }
    let inner = c.strip_prefix("rgb(")?.strip_suffix(')')?;
    let parts: Vec<u8> = inner.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    (parts.len() == 3).then(|| [parts[0], parts[1], parts[2]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(s: &str) -> Draft {
        let mut d = Draft::new();
        d.insert(0, &s.chars().collect::<Vec<_>>(), Mark::default());
        d
    }

    fn bold(d: &mut Draft, a: usize, b: usize) {
        d.set_marks(a, b, |m| m.flags |= flag::BOLD);
    }

    #[test]
    fn lines_and_blocks_follow_edits() {
        let mut d = plain("um\ndois\ntrês");
        assert_eq!(d.line_count(), 3);
        d.blocks[1] = Block::of(Kind::Bullet);
        d.insert(d.line_end(1), &['\n'], Mark::default());
        assert_eq!(d.blocks.iter().map(|b| b.kind).collect::<Vec<_>>(), [Kind::Para, Kind::Bullet, Kind::Bullet, Kind::Para]);
        // joining keeps the first line's block
        let e = d.line_end(0);
        d.remove(e, e + 1);
        assert_eq!(d.blocks[0].kind, Kind::Para);
        assert_eq!(d.line_count(), 3);
        assert_eq!(d.plain(), "umdois\n\ntrês");
        assert_eq!(d.line_of(d.len()), 2);
    }

    #[test]
    fn simple_html() {
        let mut d = plain("oi  tudo <bem>?");
        bold(&mut d, 0, 2);
        let (h, m) = d.to_html();
        assert_eq!(h, "<p><strong>oi</strong> &nbsp;tudo &lt;bem&gt;?</p>");
        assert_eq!(m, "[]");
        assert_eq!(plain("").to_html().0, "<p>&nbsp;</p>");
    }

    #[test]
    fn blocks_html() {
        let mut d = plain("Título\num\ndois\nsub\ntrês\ncitado\nlet x = 1;\n\nfim");
        let kinds = [Kind::H2, Kind::Bullet, Kind::Bullet, Kind::Numbered, Kind::Bullet, Kind::Quote, Kind::Code, Kind::Rule, Kind::Para];
        for (i, k) in kinds.into_iter().enumerate() {
            d.blocks[i] = Block::of(k);
        }
        d.blocks[3].indent = 1;
        assert_eq!(
            d.to_html().0,
            "<h2>Título</h2><ul><li>um</li><li>dois<ol><li>sub</li></ol></li><li>três</li></ul>\
             <blockquote><p>citado</p></blockquote><pre><code>let x = 1;</code></pre><hr><p>fim</p>"
        );
    }

    #[test]
    fn inline_html() {
        let mut d = plain("a b c d https://x.io/a?b=1&c=2");
        d.set_marks(0, 1, |m| m.color = 1);
        d.set_marks(2, 3, |m| m.highlight = 3);
        let l = d.add_link("https://ex.com/?q=1");
        d.set_marks(4, 5, |m| m.link = l);
        d.set_marks(6, 7, |m| m.flags = flag::CODE | flag::ITALIC);
        assert_eq!(
            d.to_html().0,
            r#"<p><span style="color:#B6424C">a</span> <span style="background-color:#FDD472">b</span> <a href="https://ex.com/?q=1" rel="noreferrer noopener" target="_blank" title="https://ex.com/?q=1">c</a> <em><code>d</code></em> <a href="https://x.io/a?b=1&amp;c=2" rel="noreferrer noopener" target="_blank" title="https://x.io/a?b=1&amp;c=2">https://x.io/a?b=1&amp;c=2</a></p>"#
        );
    }

    #[test]
    fn mentions_html() {
        let mut d = plain("oi Ana Souza!");
        let ana = Mention { name: "Ana Souza".into(), mri: "8:orgid:a".into(), contact: false };
        let m = d.add_mention(ana.clone());
        d.set_marks(3, 12, |x| x.mention = m);
        let (h, list) = d.to_html();
        assert_eq!(h, r#"<p>oi <span itemscope="" itemtype="http://schema.skype.com/Mention" itemid="0">Ana Souza</span>!</p>"#);
        assert!(list.contains(r#""mri":"8:orgid:a""#));
        // and back
        let (back, lost) = Draft::from_html(&h, &[ana]);
        assert!(lost.is_empty());
        assert_eq!(back.plain(), "oi Ana Souza!");
        assert_eq!(back.marks[5].mention, 1);
        assert_eq!(back.marks[2].mention, 0);
    }

    #[test]
    fn table_html() {
        let mut d = plain(&format!("a{CELL}b\n1{CELL}2"));
        d.blocks[0] = Block::of(Kind::Row { head: true });
        d.blocks[1] = Block::of(Kind::Row { head: false });
        let h = d.to_html().0;
        assert_eq!(h, "<table><tbody><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></tbody></table>");
        let (back, _) = Draft::from_html(&h, &[]);
        assert_eq!(back, d);
    }

    #[test]
    fn round_trips() {
        let mut d = plain("Título\num\ndois\nsub\ncitado\nlet x = 1;\n  dentro\n\nfim  ok\n\nrecuo");
        let kinds = [Kind::H1, Kind::Bullet, Kind::Bullet, Kind::Numbered, Kind::Quote, Kind::Code, Kind::Code, Kind::Rule, Kind::Para, Kind::Para, Kind::Para];
        for (i, k) in kinds.into_iter().enumerate() {
            d.blocks[i] = Block::of(k);
        }
        d.blocks[3].indent = 1;
        d.blocks[10].indent = 2;
        bold(&mut d, 0, 3);
        d.set_marks(d.line_start(8), d.line_start(8) + 3, |m| {
            m.flags |= flag::UNDERLINE | flag::STRIKE;
            m.color = 7;
            m.highlight = 2;
        });
        let (h, _) = d.to_html();
        let (back, lost) = Draft::from_html(&h, &[]);
        assert!(lost.is_empty());
        assert_eq!(back.plain(), d.plain(), "{h}");
        assert_eq!(back.blocks, d.blocks, "{h}");
        assert_eq!(back.marks, d.marks, "{h}");
    }

    #[test]
    fn teams_html_in() {
        let h = r#"<p>Oi<br>linha&nbsp;2</p><p>&nbsp;</p><p style="margin-left:40px; margin-top:0px">dentro</p><h2 style="margin-left:0"><span style="font-size:inherit"><strong>T</strong></span></h2><pre class="language-bash" itemid="x"><code>ls<br>pwd</code></pre><p><span style="color:#FF0000">r</span> <img itemtype="http://schema.skype.com/Emoji" alt="😀" src="x"> <img src="https://x/y.png"></p>"#;
        let (d, lost) = Draft::from_html(h, &[]);
        assert_eq!(d.plain(), "Oi\nlinha 2\n\ndentro\nT\nls\npwd\nr 😀");
        assert_eq!(d.blocks[3], Block { kind: Kind::Para, indent: 1, soft: false });
        assert!(d.blocks[1].soft);
        assert_eq!(d.to_html().0.split("</p>").next(), Some("<p>Oi<br>linha 2"));
        assert_eq!(d.blocks[4].kind, Kind::H2);
        assert_eq!(d.blocks[5].kind, Kind::Code);
        assert_eq!(d.blocks[6].kind, Kind::Code);
        assert!(d.marks[d.line_start(4)].has(flag::BOLD));
        assert_eq!(d.marks[d.line_start(7)].color, 1);
        assert_eq!(lost, ["images"]);
    }

    #[test]
    fn reply_quote_is_skipped() {
        let h = r#"<blockquote itemscope="" itemtype="http://schema.skype.com/Reply" itemid="1"><strong itemprop="mri" itemid="8:x">Bia</strong><p itemprop="preview">oi</p></blockquote><p>resposta</p>"#;
        assert_eq!(Draft::from_html(h, &[]).0.plain(), "resposta");
    }

    #[test]
    fn trimmed_and_blank() {
        let d = plain("\n\n  oi\n\n");
        assert_eq!(d.trimmed().plain(), "  oi");
        assert!(plain(" \n ").is_blank());
        let mut r = plain("");
        r.blocks[0] = Block::of(Kind::Rule);
        assert!(!r.is_blank());
        assert_eq!(r.to_html().0, "<hr>");
    }

    #[test]
    fn whole_lines_keep_the_next_block() {
        let mut d = plain(&format!("\na{CELL}b"));
        d.blocks[1] = Block::of(Kind::Row { head: false });
        d.remove(0, 1);
        assert_eq!(d.blocks, [Block::of(Kind::Row { head: false })]);
        // a break inside a list item stays in it
        let (l, _) = Draft::from_html("<ol><li>um<br>mais</li><li>dois</li></ol>", &[]);
        assert_eq!((0..3).map(|i| l.number_of(i)).collect::<Vec<_>>()[2], 2);
        assert_eq!(l.to_html().0, "<ol><li>um<br>mais</li><li>dois</li></ol>");
    }

    #[test]
    fn numbers() {
        let mut d = plain("a\nb\nc\nd");
        for l in 0..4 {
            d.blocks[l] = Block::of(Kind::Numbered);
        }
        d.blocks[1].indent = 1;
        assert_eq!((0..4).map(|l| d.number_of(l)).collect::<Vec<_>>(), [1, 1, 2, 3]);
    }

    /// Every cached message HTML -> draft -> HTML keeps its text (images
    /// aside); failures print their shape only (letters masked).
    /// `cargo test --release -p ttuyrmsh-core -- --ignored draft_round_trip --nocapture`
    #[test]
    #[ignore]
    fn draft_round_trip() {
        let cache = crate::cache::Cache::open_default().unwrap();
        let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").replace(['│', '•', '>', '@', '🪪'], "").split_whitespace().collect::<Vec<_>>().join(" ");
        let mask = |s: &str| s.chars().map(|c| if c.is_alphanumeric() { 'x' } else { c }).collect::<String>();
        let (mut total, mut bad) = (0, 0);
        for conv in cache.conversations(1000).unwrap() {
            for m in cache.messages_before(&conv.id, None, 100_000).unwrap() {
                if !m.is_chat() || m.is_deleted() {
                    continue;
                }
                let content = m.content.clone().unwrap_or_default();
                let body = html::split_reply(&content).map_or(content.clone(), |(_, rest)| rest);
                let raw = &m.properties["mentions"];
                let list: Vec<serde_json::Value> = match raw {
                    serde_json::Value::String(t) => serde_json::from_str(t).unwrap_or_default(),
                    serde_json::Value::Array(a) => a.clone(),
                    _ => Vec::new(),
                };
                let people: Vec<Mention> = list
                    .iter()
                    .filter_map(|x| Some(Mention { name: x["displayName"].as_str()?.into(), mri: x["mri"].as_str()?.into(), contact: false }))
                    .collect();
                let (d, lost) = Draft::from_html(&body, &people);
                if !lost.is_empty() {
                    continue;
                }
                total += 1;
                let (a, b) = (squash(&html::to_plain(&body)), squash(&html::to_plain(&d.to_html().0)));
                if a != b {
                    bad += 1;
                    if bad <= 15 {
                        println!("--\n{}\n{}", mask(&a), mask(&b));
                        if std::env::var("SHOW_HTML").is_ok() {
                            // tags as they are, text masked
                            let mut t = String::new();
                            let mut in_tag = false;
                            for c in body.chars() {
                                in_tag = (in_tag || c == '<') && c != '>';
                                t.push(if !in_tag && c.is_alphanumeric() { 'x' } else { c });
                            }
                            println!("{}", t.chars().take(600).collect::<String>());
                        }
                    }
                }
            }
        }
        println!("{bad} of {total} changed");
        // known: code inside a forwarded quote leaves the quote (to_plain
        // then trims the ':' before it), a reply quote mid-message
        assert!(bad * 1000 <= total, "{bad} of {total}");
    }

    #[test]
    fn colors() {
        assert_eq!(nearest("#FF0000", &COLORS), Some(1));
        assert_eq!(nearest("rgb(30, 83, 163)", &COLORS), Some(7));
        assert_eq!(css("color:#1E53A3; font-size:inherit", "font-size"), Some("inherit"));
    }
}
