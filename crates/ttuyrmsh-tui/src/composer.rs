//! The message box's editor: a rich text `Draft` with a cursor, a
//! selection, undo, the style the next keystroke gets, Teams' typing
//! shortcuts (`**bold**`, `- list`…), tables, and its layout on screen.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ttuyrmsh_core::draft::{flag, Block, Draft, Kind, Mark, CELL, COLORS, HIGHLIGHTS, MAX_INDENT};
use ttuyrmsh_core::html::Mention;
use unicode_width::UnicodeWidthChar;

/// Kind of the last edit: runs of the same kind undo together.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edit {
    None,
    Typing,
    Deleting,
}

#[derive(Clone)]
pub struct Composer {
    pub d: Draft,
    pub cursor: usize,
    /// the other end of the selection
    pub anchor: Option<usize>,
    /// the style for what is typed next, set by a format key with nothing
    /// selected
    pub pending: Option<Mark>,
    undo: Vec<(Draft, usize)>,
    redo: Vec<(Draft, usize)>,
    last_edit: Edit,
}

impl Default for Composer {
    fn default() -> Self {
        Composer { d: Draft::new(), cursor: 0, anchor: None, pending: None, undo: Vec::new(), redo: Vec::new(), last_edit: Edit::None }
    }
}

impl Composer {
    pub fn from_draft(d: Draft) -> Self {
        let cursor = d.len();
        Composer { d, cursor, ..Composer::default() }
    }

    pub fn text(&self) -> &[char] {
        &self.d.text
    }

    pub fn len(&self) -> usize {
        self.d.len()
    }

    /// Nothing typed and no structure (an empty list item counts as
    /// something: it can be undone with Backspace).
    pub fn is_empty(&self) -> bool {
        self.d.is_empty()
    }

    pub fn plain(&self) -> String {
        self.d.plain()
    }

    /// The people mentioned in what is still there.
    pub fn mentioned(&self) -> Vec<Mention> {
        let mut out: Vec<Mention> = Vec::new();
        for m in &self.d.marks {
            if m.mention > 0 {
                let p = &self.d.mentions[m.mention as usize - 1];
                if !out.contains(p) {
                    out.push(p.clone());
                }
            }
        }
        out
    }

    // ---------- selection, cursor, undo ----------

    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?.min(self.len());
        (a != self.cursor).then(|| (a.min(self.cursor), a.max(self.cursor)))
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.len();
    }

    pub fn move_to(&mut self, i: usize) {
        self.cursor = i.min(self.len());
        self.pending = None;
        self.last_edit = Edit::None;
    }

    pub fn checkpoint(&mut self, kind: Edit) {
        if kind == Edit::None || kind != self.last_edit {
            self.undo.push((self.d.clone(), self.cursor));
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit = kind;
    }

    /// The whole draft replaced (as one step Ctrl+Z undoes), the cursor at
    /// its end.
    pub fn replace(&mut self, d: Draft) {
        self.checkpoint(Edit::None);
        self.d = d;
        self.cursor = self.d.len();
        self.anchor = None;
        self.pending = None;
    }

    pub fn undo_redo(&mut self, undo: bool) {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some((d, cursor)) = from.pop() {
            to.push((std::mem::replace(&mut self.d, d), self.cursor));
            self.cursor = cursor.min(self.d.len());
        }
        self.anchor = None;
        self.pending = None;
        self.last_edit = Edit::None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn line(&self) -> usize {
        self.d.line_of(self.cursor)
    }

    pub fn block(&self) -> Block {
        self.d.blocks[self.line()]
    }

    pub fn line_start(&self) -> usize {
        self.d.line_start(self.line())
    }

    pub fn line_end(&self) -> usize {
        self.d.line_end(self.line())
    }

    /// Start of the word left of the cursor: skip separators, then the
    /// word (letters, digits, `_`).
    pub fn word_left(&self) -> usize {
        let t = self.text();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut i = self.cursor;
        while i > 0 && !word(t[i - 1]) {
            i -= 1;
        }
        while i > 0 && word(t[i - 1]) {
            i -= 1;
        }
        i
    }

    pub fn word_right(&self) -> usize {
        let t = self.text();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut i = self.cursor;
        while i < t.len() && !word(t[i]) {
            i += 1;
        }
        while i < t.len() && word(t[i]) {
            i += 1;
        }
        i
    }

    /// The cursor one line up or down, at the same column when it can.
    pub fn line_move(&self, down: bool) -> usize {
        let line = self.line();
        let col = self.cursor - self.d.line_start(line);
        let target = if down {
            if line + 1 >= self.d.line_count() {
                return self.len();
            }
            line + 1
        } else {
            if line == 0 {
                return 0;
            }
            line - 1
        };
        let r = self.d.line_range(target);
        r.start + col.min(r.len())
    }

    /// The style typing continues here.
    pub fn typing_mark(&self) -> Mark {
        if let Some(p) = self.pending {
            return p;
        }
        let t = self.text();
        let stop = |c: char| c == '\n' || c == CELL;
        if self.cursor > 0 && !stop(t[self.cursor - 1]) {
            return self.d.marks[self.cursor - 1].typing();
        }
        if self.cursor < t.len() && !stop(t[self.cursor]) {
            return self.d.marks[self.cursor].typing();
        }
        Mark::default()
    }

    // ---------- typing and deleting ----------

    /// Removes the selection (no undo step: the caller makes one).
    pub fn take_selection(&mut self) -> bool {
        let Some((a, b)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.cursor = self.remove(a, b);
        self.anchor = None;
        true
    }

    /// Removes `a..b`; a mention cut into goes whole. Table cells keep
    /// their separators unless the whole row goes. Returns where the
    /// removed text began (before `a` when a mention was cut into).
    pub fn remove(&mut self, mut a: usize, mut b: usize) -> usize {
        if let Some((s, _)) = self.d.mention_run(a) {
            a = s;
        }
        if b > 0 {
            if let Some((_, e)) = self.d.mention_run(b - 1) {
                b = e;
            }
        }
        // inside one table row: the text goes, the cell borders stay
        let (la, lb) = (self.d.line_of(a), self.d.line_of(b));
        if la == lb && self.d.blocks[la].kind.is_row() {
            for i in (a..b).rev() {
                if self.d.text[i] != CELL {
                    self.d.remove(i, i + 1);
                    if self.cursor > i {
                        self.cursor -= 1;
                    }
                }
            }
            return a;
        }
        self.d.remove(a, b);
        a
    }

    /// Inserts typed text with the current style; inside a mention, the
    /// mention becomes plain text.
    fn put(&mut self, s: &[char]) {
        let mark = self.typing_mark();
        if self.cursor > 0 && self.cursor < self.len() {
            let (l, r) = (self.d.marks[self.cursor - 1].mention, self.d.marks[self.cursor].mention);
            if l > 0 && l == r {
                if let Some((a, b)) = self.d.mention_run(self.cursor) {
                    self.d.set_marks(a, b, |m| m.mention = 0);
                }
            }
        }
        self.d.insert(self.cursor, s, mark);
        self.cursor += s.len();
    }

    /// A typed char, then Teams' shortcuts it completes.
    pub fn type_char(&mut self, c: char) {
        self.checkpoint(if c.is_whitespace() { Edit::None } else { Edit::Typing });
        self.take_selection();
        self.put(&[c]);
        let before = (self.d.clone(), self.cursor);
        if self.autoformat(c) {
            // Ctrl+Z gives the typed text back
            self.undo.push(before);
            self.last_edit = Edit::None;
        }
    }

    /// Pasted text: as it is, no shortcuts. In a table row, line breaks
    /// become spaces.
    pub fn paste(&mut self, s: &str) {
        // a link: over the selection it links that text, else it goes in
        // as a link (as Teams)
        let url = s.trim();
        if (url.starts_with("https://") || url.starts_with("http://")) && !url.contains(char::is_whitespace) && !self.block().kind.is_row() {
            return self.set_link(url, "");
        }
        self.checkpoint(Edit::None);
        self.take_selection();
        let row = self.block().kind.is_row();
        let chars: Vec<char> = s
            .replace("\r\n", "\n")
            .chars()
            .filter(|&c| c != CELL)
            .map(|c| if c == '\n' && row { ' ' } else if c == '\t' { ' ' } else { c })
            .collect();
        self.put(&chars);
    }

    /// Enter in the box (when it is not sending): a new paragraph or list
    /// item; on an empty list item, quote or code line, out of it; in a
    /// table, a new row; `---` alone becomes a rule, ``` a code block.
    pub fn newline(&mut self) {
        self.checkpoint(Edit::None);
        self.take_selection();
        let line = self.line();
        let b = self.d.blocks[line];
        let text: String = self.d.line_text(line).iter().collect();
        if b.kind.is_row() {
            return self.insert_row(true);
        }
        if text.trim().is_empty() && matches!(b.kind, Kind::Bullet | Kind::Numbered | Kind::Quote | Kind::Code) && !b.soft {
            if b.indent > 0 && b.kind.is_list() {
                self.d.blocks[line].indent -= 1;
            } else {
                self.d.blocks[line] = Block::default();
            }
            return;
        }
        // ``` then Enter: a code block
        if b.kind == Kind::Para && !b.soft && text.trim().starts_with("```") && !text.trim()[3..].contains(char::is_whitespace) {
            let r = self.d.line_range(line);
            self.d.remove(r.start, r.end);
            self.d.blocks[line] = Block::of(Kind::Code);
            self.cursor = r.start;
            return;
        }
        if b.kind == Kind::Para && matches!(text.trim(), "---" | "***" | "___") {
            let r = self.d.line_range(line);
            self.d.remove(r.start, r.end);
            self.d.blocks[line] = Block::of(Kind::Rule);
            self.cursor = r.start;
            self.d.insert(self.cursor, &['\n'], Mark::default());
            self.cursor += 1;
            return;
        }
        let mark = self.typing_mark();
        self.d.insert(self.cursor, &['\n'], mark);
        self.cursor += 1;
        // Enter on a rule's line: the rule stays above
        if b.kind == Kind::Rule {
            self.d.blocks[line + 1] = Block::default();
        }
    }

    /// Backspace: the selection; at a line's start, its list mark, quote
    /// or indent first; a rule above goes whole; a mention goes whole.
    pub fn backspace(&mut self) {
        if self.selection().is_some() {
            self.checkpoint(Edit::None);
            self.take_selection();
            return;
        }
        let line = self.line();
        let b = self.d.blocks[line];
        if self.cursor == self.line_start() {
            if b.kind != Kind::Para && !b.kind.is_row() && !b.soft {
                self.checkpoint(Edit::None);
                if b.kind == Kind::Rule {
                    // the rule's own line
                    let r = self.d.line_range(line);
                    let end = if r.end < self.len() { r.end + 1 } else { r.end };
                    self.d.remove(r.start.saturating_sub((r.end == self.len() && r.start > 0) as usize), end);
                    self.cursor = self.cursor.min(self.len());
                } else if b.kind.is_list() && b.indent > 0 {
                    self.d.blocks[line].indent -= 1;
                } else {
                    self.d.blocks[line] = Block { kind: Kind::Para, indent: 0, soft: false };
                }
                return;
            }
            if b.kind == Kind::Para && b.indent > 0 && !b.soft {
                self.checkpoint(Edit::None);
                self.d.blocks[line].indent -= 1;
                return;
            }
            if line > 0 {
                let above = self.d.blocks[line - 1];
                // a rule or table row above: the rule goes, a row stays
                if above.kind == Kind::Rule {
                    self.checkpoint(Edit::None);
                    let s = self.d.line_start(line - 1);
                    self.d.remove(s, s + 1);
                    self.cursor = s;
                    return;
                }
                if above.kind.is_row() || b.kind.is_row() {
                    self.move_to(self.cursor - 1);
                    return;
                }
            }
        }
        if self.cursor == 0 {
            return;
        }
        if self.text()[self.cursor - 1] == CELL {
            // into the previous cell
            self.move_to(self.cursor - 1);
            return;
        }
        self.checkpoint(Edit::Deleting);
        let a = self.cursor - 1;
        // right after a mention: its last word, as Teams ("Ana Souza"
        // becomes "Ana", still a mention); the last word takes it whole
        if let Some((s, e)) = self.d.mention_run(a).filter(|(_, e)| *e == self.cursor) {
            let run = &self.text()[s..e];
            let lead = run.iter().take_while(|c| **c == '@').count();
            if let Some(i) = run.iter().rposition(|c| *c == ' ').filter(|&i| i > lead) {
                // not `remove`, which takes a mention whole
                self.d.remove(s + i, e);
                self.cursor = s + i;
                return;
            }
        }
        let start = self.d.mention_run(a).map_or(a, |(s, _)| s);
        self.cursor = self.remove(start, self.cursor);
    }

    pub fn delete_forward(&mut self) {
        if self.selection().is_some() {
            return self.backspace();
        }
        if self.cursor >= self.len() {
            return;
        }
        let c = self.text()[self.cursor];
        let line = self.line();
        if c == CELL || (c == '\n' && (self.d.blocks[line].kind.is_row() || self.d.blocks.get(line + 1).is_some_and(|b| b.kind.is_row()))) {
            return;
        }
        if c == '\n' && self.d.blocks.get(line + 1).is_some_and(|b| b.kind == Kind::Rule) {
            self.checkpoint(Edit::None);
            let r = self.d.line_range(line + 1);
            self.d.remove(r.start - 1, r.end);
            return;
        }
        self.checkpoint(Edit::Deleting);
        let end = self.d.mention_run(self.cursor).map_or(self.cursor + 1, |(_, e)| e);
        self.cursor = self.remove(self.cursor, end);
    }

    /// Deletes from the cursor to `to` (word deletes, Ctrl+U).
    pub fn delete_to(&mut self, to: usize) {
        self.checkpoint(Edit::None);
        let (a, b) = (self.cursor.min(to), self.cursor.max(to));
        self.cursor = self.remove(a, b);
    }

    // ---------- formatting ----------

    /// The selection, else nothing (formatting then applies to typing).
    fn range(&self) -> Option<(usize, usize)> {
        self.selection()
    }

    /// Bold, italic… on the selection (off if all of it has it), else for
    /// what is typed next.
    pub fn toggle_flag(&mut self, f: u8) {
        match self.range() {
            Some((a, b)) => {
                self.checkpoint(Edit::None);
                let on = !self.d.all_marks(a, b, |m| m.has(f));
                self.d.set_marks(a, b, |m| if on { m.flags |= f } else { m.flags &= !f });
            }
            None => {
                let mut m = self.typing_mark();
                m.flags ^= f;
                self.pending = Some(m);
            }
        }
    }

    /// Whether the selection (or what is typed next) has `f`.
    pub fn has_flag(&self, f: u8) -> bool {
        match self.range() {
            Some((a, b)) => self.d.all_marks(a, b, |m| m.has(f)),
            None => self.typing_mark().has(f),
        }
    }

    /// Font color (1 + palette index; 0: automatic).
    pub fn set_color(&mut self, c: u8) {
        self.set_mark(|m| m.color = c);
    }

    pub fn set_highlight(&mut self, c: u8) {
        self.set_mark(|m| m.highlight = c);
    }

    fn set_mark(&mut self, f: impl Fn(&mut Mark) + Copy) {
        match self.range() {
            Some((a, b)) => {
                self.checkpoint(Edit::None);
                self.d.set_marks(a, b, f);
            }
            None => {
                let mut m = self.typing_mark();
                f(&mut m);
                self.pending = Some(m);
            }
        }
    }

    /// The lines the selection touches, else the cursor's.
    fn lines(&self) -> std::ops::RangeInclusive<usize> {
        match self.selection() {
            Some((a, b)) => self.d.line_of(a)..=self.d.line_of(b.saturating_sub(1).max(a)),
            None => self.line()..=self.line(),
        }
    }

    /// Lists, quote, code, headings: on for those lines, or back to a
    /// paragraph when they all have it already. Table rows stay rows.
    pub fn toggle_kind(&mut self, kind: Kind) {
        self.checkpoint(Edit::None);
        let lines = self.lines();
        let all = lines.clone().all(|l| self.d.blocks[l].kind == kind);
        for l in lines {
            let b = &mut self.d.blocks[l];
            if b.kind.is_row() || b.kind == Kind::Rule {
                continue;
            }
            *b = if all { Block::default() } else { Block { kind, indent: if kind.is_list() || kind == Kind::Para { b.indent } else { 0 }, soft: false } };
        }
    }

    /// The lines back to plain paragraphs (their text keeps its style).
    pub fn clear_blocks(&mut self) {
        self.checkpoint(Edit::None);
        for l in self.lines() {
            let k = self.d.blocks[l].kind;
            if !k.is_row() && k != Kind::Rule {
                self.d.blocks[l] = Block::default();
            }
        }
    }

    pub fn indent(&mut self, by: i8) {
        self.checkpoint(Edit::None);
        for l in self.lines() {
            let b = &mut self.d.blocks[l];
            if matches!(b.kind, Kind::Para | Kind::Bullet | Kind::Numbered) {
                b.indent = (b.indent as i8 + by).clamp(0, MAX_INDENT as i8) as u8;
            }
        }
    }

    /// Back to plain paragraphs and plain text (mentions stay mentions,
    /// links links).
    pub fn clear_format(&mut self) {
        self.checkpoint(Edit::None);
        let (a, b) = self.selection().unwrap_or_else(|| {
            let r = self.d.line_range(self.line());
            (r.start, r.end)
        });
        self.d.set_marks(a, b, |m| *m = Mark { link: m.link, mention: m.mention, ..Mark::default() });
        for l in self.lines() {
            let k = self.d.blocks[l].kind;
            if !k.is_row() && k != Kind::Rule {
                self.d.blocks[l] = Block::default();
            }
        }
        self.pending = None;
    }

    /// A link: on the selection, else `text` (or the address) inserted.
    pub fn set_link(&mut self, url: &str, text: &str) {
        self.checkpoint(Edit::None);
        let l = self.d.add_link(url);
        match self.selection() {
            Some((a, b)) => self.d.set_marks(a, b, |m| m.link = l),
            None => {
                let shown: Vec<char> = if text.trim().is_empty() { url.chars().collect() } else { text.chars().collect() };
                let mark = Mark { link: l, ..self.typing_mark() };
                self.d.insert(self.cursor, &shown, mark);
                self.cursor += shown.len();
                // what comes after is not the link
                self.pending = Some(Mark { link: 0, ..mark });
            }
        }
        self.anchor = None;
    }

    /// The link under the cursor or selection: (address, its text range).
    pub fn link_here(&self) -> Option<(String, usize, usize)> {
        let i = self.selection().map_or(self.cursor.saturating_sub(1), |(a, _)| a);
        let l = self.d.marks.get(i)?.link;
        if l == 0 {
            return None;
        }
        let mut a = i;
        while a > 0 && self.d.marks[a - 1].link == l {
            a -= 1;
        }
        let mut b = i + 1;
        while b < self.len() && self.d.marks[b].link == l {
            b += 1;
        }
        Some((self.d.links[l as usize - 1].clone(), a, b))
    }

    /// `@query` at `at..cursor` becomes a mention of `p`, then a space.
    pub fn put_mention(&mut self, at: usize, p: Mention) {
        self.checkpoint(Edit::None);
        self.d.remove(at, self.cursor);
        self.cursor = at;
        let id = self.d.add_mention(p.clone());
        let name: Vec<char> = p.name.chars().collect();
        let mark = Mark { mention: id, ..self.typing_mark() };
        self.d.insert(self.cursor, &name, mark);
        self.cursor += name.len();
        self.d.insert(self.cursor, &[' '], Mark { mention: 0, link: 0, ..mark });
        self.cursor += 1;
        self.pending = None;
    }

    /// A rule under the cursor's line, and the cursor after it.
    pub fn insert_rule(&mut self) {
        self.checkpoint(Edit::None);
        self.anchor = None;
        let line = self.line();
        let at_empty = self.d.line_text(line).is_empty() && self.d.blocks[line].kind == Kind::Para;
        if at_empty {
            self.d.blocks[line] = Block::of(Kind::Rule);
            let e = self.d.line_end(line);
            self.d.insert(e, &['\n'], Mark::default());
            self.cursor = e + 1;
        } else {
            let e = self.d.line_end(line);
            self.d.insert(e, &['\n', '\n'], Mark::default());
            self.d.blocks[line + 1] = Block::of(Kind::Rule);
            self.d.blocks[line + 2] = Block::default();
            self.cursor = e + 2;
        }
    }

    // ---------- tables ----------

    /// The table lines around the cursor's line.
    fn table(&self) -> Option<std::ops::Range<usize>> {
        let line = self.line();
        if !self.d.blocks[line].kind.is_row() {
            return None;
        }
        let mut a = line;
        while a > 0 && self.d.blocks[a - 1].kind.is_row() {
            a -= 1;
        }
        let mut b = line + 1;
        while b < self.d.line_count() && self.d.blocks[b].kind.is_row() {
            b += 1;
        }
        Some(a..b)
    }

    pub fn in_table(&self) -> bool {
        self.table().is_some()
    }

    /// The cursor's cell number in its row.
    fn cell(&self) -> usize {
        self.d.text[self.line_start()..self.cursor].iter().filter(|&&c| c == CELL).count()
    }

    fn cells_in(&self, line: usize) -> usize {
        self.d.line_text(line).iter().filter(|&&c| c == CELL).count() + 1
    }

    /// Where cell `n` of `line` starts and ends.
    fn cell_range(&self, line: usize, n: usize) -> (usize, usize) {
        let r = self.d.line_range(line);
        let mut start = r.start;
        let mut k = 0;
        for i in r.clone() {
            if self.d.text[i] == CELL {
                if k == n {
                    return (start, i);
                }
                k += 1;
                start = i + 1;
            }
        }
        (start, r.end)
    }

    /// A table of `rows` × `cols` below the cursor's line (on it, when it
    /// is empty), the first row its header; the cursor in the first cell.
    pub fn insert_table(&mut self, rows: usize, cols: usize) {
        self.checkpoint(Edit::None);
        self.anchor = None;
        let line = self.line();
        let empty = self.d.line_text(line).is_empty() && self.d.blocks[line].kind == Kind::Para;
        let row: Vec<char> = std::iter::repeat_n(CELL, cols.max(1) - 1).collect();
        let mut s: Vec<char> = Vec::new();
        for r in 0..rows {
            if r > 0 || !empty {
                s.push('\n');
            }
            s.extend(&row);
        }
        // a paragraph after it, to go on writing
        let at_end = line + 1 == self.d.line_count();
        if at_end {
            s.push('\n');
        }
        let e = self.d.line_end(line);
        self.d.insert(e, &s, Mark::default());
        let first = if empty { line } else { line + 1 };
        for r in 0..rows {
            self.d.blocks[first + r] = Block::of(Kind::Row { head: r == 0 });
        }
        if at_end {
            self.d.blocks[first + rows] = Block::default();
        }
        self.cursor = self.d.line_start(first);
    }

    /// A row like the cursor's, below or above it.
    pub fn insert_row(&mut self, below: bool) {
        let Some(_) = self.table() else { return };
        self.checkpoint(Edit::None);
        let line = self.line();
        let cols = self.cells_in(line);
        let mut s: Vec<char> = std::iter::repeat_n(CELL, cols - 1).collect();
        if below {
            s.insert(0, '\n');
            let e = self.d.line_end(line);
            self.d.insert(e, &s, Mark::default());
            self.d.blocks[line + 1] = Block::of(Kind::Row { head: false });
            self.cursor = e + 1;
        } else {
            s.push('\n');
            let st = self.d.line_start(line);
            let b = self.d.blocks[line];
            self.d.insert(st, &s, Mark::default());
            // the first row stays the header
            self.d.blocks[line] = b;
            self.d.blocks[line + 1] = Block::of(Kind::Row { head: false });
            self.cursor = st;
        }
    }

    /// A column right or left of the cursor's cell, in every row.
    pub fn insert_col(&mut self, right: bool) {
        let Some(t) = self.table() else { return };
        self.checkpoint(Edit::None);
        let n = self.cell();
        let here = self.line();
        for l in t.rev() {
            let (a, b) = self.cell_range(l, n.min(self.cells_in(l) - 1));
            self.d.insert(if right { b } else { a }, &[CELL], Mark::default());
        }
        let (a, _) = self.cell_range(here, if right { n + 1 } else { n });
        self.cursor = a;
    }

    pub fn delete_row(&mut self) {
        let Some(t) = self.table() else { return };
        self.checkpoint(Edit::None);
        if t.len() == 1 {
            return self.delete_table_now(t);
        }
        let line = self.line();
        let r = self.d.line_range(line);
        let was_head = self.d.blocks[line] == Block::of(Kind::Row { head: true });
        if r.end < self.len() {
            self.d.remove(r.start, r.end + 1);
        } else {
            self.d.remove(r.start - 1, r.end);
        }
        let l = line.min(t.end - 2);
        if was_head {
            self.d.blocks[t.start] = Block::of(Kind::Row { head: true });
        }
        self.cursor = self.d.line_start(l);
    }

    pub fn delete_col(&mut self) {
        let Some(t) = self.table() else { return };
        self.checkpoint(Edit::None);
        if self.cells_in(self.line()) == 1 {
            return self.delete_table_now(t);
        }
        let n = self.cell();
        let here = t.start;
        for l in t.rev() {
            let cells = self.cells_in(l);
            if n >= cells {
                continue;
            }
            let (a, b) = self.cell_range(l, n);
            // the cell and one border
            let (a, b) = if n + 1 < cells { (a, b + 1) } else { (a - 1, b) };
            self.d.remove(a, b);
        }
        self.cursor = self.d.line_start(here);
    }

    pub fn delete_table(&mut self) {
        if let Some(t) = self.table() {
            self.checkpoint(Edit::None);
            self.delete_table_now(t);
        }
    }

    fn delete_table_now(&mut self, t: std::ops::Range<usize>) {
        let a = self.d.line_start(t.start);
        let b = self.d.line_end(t.end - 1);
        if b < self.len() {
            self.d.remove(a, b + 1);
        } else if a > 0 {
            self.d.remove(a - 1, b);
        } else {
            self.d.remove(a, b);
            self.d.blocks[0] = Block::default();
        }
        self.cursor = a.min(self.len());
        self.cursor = self.d.line_start(self.d.line_of(self.cursor));
    }

    /// Tab in a table: the next cell (a new row after the last one);
    /// Shift+Tab the one before. False: not in a table.
    pub fn next_cell(&mut self, back: bool) -> bool {
        let Some(t) = self.table() else { return false };
        let line = self.line();
        let n = self.cell();
        let cells = self.cells_in(line);
        let target = if back {
            if n > 0 {
                Some((line, n - 1))
            } else if line > t.start {
                Some((line - 1, self.cells_in(line - 1) - 1))
            } else {
                None
            }
        } else if n + 1 < cells {
            Some((line, n + 1))
        } else if line + 1 < t.end {
            Some((line + 1, 0))
        } else {
            self.insert_row(true);
            return true;
        };
        if let Some((l, c)) = target {
            let (a, b) = self.cell_range(l, c);
            // the cell's text selected, as in Teams
            self.anchor = Some(a);
            self.cursor = b;
            self.last_edit = Edit::None;
        }
        true
    }

    // ---------- Teams' typing shortcuts ----------

    /// After typing `c`: `- `, `1. `, `> `, `# ` at a line's start make a
    /// list, quote or heading (``` then Enter a code block: `newline`); `**b**`,
    /// `*i*`, `_i_`, `~~s~~`, `` `c` `` the style. True if it did one.
    fn autoformat(&mut self, c: char) -> bool {
        let line = self.line();
        let b = self.d.blocks[line];
        let ls = self.d.line_start(line);
        let before: String = self.d.text[ls..self.cursor].iter().collect();
        if b.kind == Kind::Para && !b.soft {
            let kind = match before.as_str() {
                "- " | "* " => Some(Kind::Bullet),
                "> " => Some(Kind::Quote),
                "# " => Some(Kind::H1),
                "## " => Some(Kind::H2),
                "### " => Some(Kind::H3),
                s if c == ' ' && s.strip_suffix(". ").is_some_and(|n| !n.is_empty() && n.chars().all(|d| d.is_ascii_digit())) => Some(Kind::Numbered),
                _ => None,
            };
            if let Some(kind) = kind {
                self.d.remove(ls, self.cursor);
                self.cursor = ls;
                self.d.blocks[line] = Block { kind, indent: if kind.is_list() { b.indent } else { 0 }, soft: false };
                return true;
            }
        }
        if b.kind == Kind::Code || !matches!(c, '*' | '_' | '~' | '`') {
            return false;
        }
        let t: Vec<char> = self.d.text[ls..self.cursor].to_vec();
        let n = t.len();
        let double = n >= 2 && t[n - 2] == c && c != '`';
        // single `~` is no style; a single closing mark right after the
        // same mark waits for the second one
        if c == '~' && !double {
            return false;
        }
        let close = if double { 2 } else { 1 };
        let f = match (c, double) {
            ('*' | '_', true) => flag::BOLD,
            ('*' | '_', false) => flag::ITALIC,
            ('~', _) => flag::STRIKE,
            _ => flag::CODE,
        };
        let content_end = n - close;
        // the opening mark: the nearest one before with content between
        let mut found = None;
        let mut j = content_end;
        while j >= close {
            j -= 1;
            let start = j + 1 - close;
            let opening = t[start..=j].iter().all(|&x| x == c);
            if !opening {
                continue;
            }
            let content = &t[j + 1..content_end];
            let edge_ok = content.first().is_some_and(|x| !x.is_whitespace() && *x != c)
                && content.last().is_some_and(|x| !x.is_whitespace())
                && !content.contains(&CELL);
            // not glued to a word before (snake_case, 2*3) nor more marks
            let free = start == 0 || !(t[start - 1].is_alphanumeric() || t[start - 1] == c);
            if edge_ok && free {
                found = Some(start);
            }
            break;
        }
        let Some(start) = found else { return false };
        let (open_at, content_at, close_at) = (ls + start, ls + start + close, ls + content_end);
        self.d.set_marks(content_at, close_at, |m| m.flags |= f);
        self.d.remove(close_at, close_at + close);
        self.d.remove(open_at, open_at + close);
        self.cursor -= 2 * close;
        // typing goes on without it
        let mut m = self.d.marks[self.cursor - 1].typing();
        m.flags &= !f;
        self.pending = Some(m);
        true
    }

    // ---------- on screen ----------

    /// The draft as rows `width` wide: text styled as it will look, the
    /// cursor's (row, column).
    pub fn layout(&self, width: usize) -> Layout {
        layout(&self.d, width.max(4), self.cursor, self.selection())
    }
}

/// One screen row of the box: its spans, which char sits at which column,
/// and where a cursor at the row's end goes.
#[derive(Default, Debug)]
pub struct Row {
    pub spans: Vec<Span<'static>>,
    /// (column, char index), in column order
    pub cells: Vec<(u16, usize)>,
    /// (column, char index) right after the row's last char, for the last
    /// row of each line
    pub end: Option<(u16, usize)>,
}

impl Row {
    pub fn line(&self) -> Line<'static> {
        Line::from(self.spans.clone())
    }

    /// The char index for a click at column `x`.
    pub fn index_at(&self, x: u16) -> Option<usize> {
        if let Some((ex, ei)) = self.end {
            if x >= ex {
                return Some(ei);
            }
        }
        let mut best = None;
        for &(cx, i) in &self.cells {
            if cx <= x {
                best = Some(i);
            } else {
                break;
            }
        }
        best.or_else(|| self.cells.first().map(|c| c.1)).or(self.end.map(|e| e.1))
    }
}

pub struct Layout {
    pub rows: Vec<Row>,
    /// (row, column)
    pub cursor: (usize, u16),
}

pub const SELECTION_BG: Color = Color::Rgb(60, 85, 140);
const LINK_FG: Color = Color::Rgb(135, 175, 255);
const CODE_FG: Color = Color::Rgb(240, 180, 140);
const CODE_BG: Color = Color::Rgb(40, 40, 46);
const MENTION_FG: Color = Color::Rgb(180, 160, 255);
const QUOTE_FG: Color = Color::Rgb(170, 170, 180);
const DIM: Color = Color::Rgb(110, 110, 120);

/// A palette color as the terminal shows it: dark ones lifted so they
/// read on a dark background.
pub fn screen_color(css: &str) -> Color {
    let Some([r, g, b]) = ttuyrmsh_core::draft::rgb(css) else { return Color::Reset };
    let lum = (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000;
    if lum < 120 {
        let up = |c: u8| (c as u32 + (255 - c as u32) * 2 / 5) as u8;
        Color::Rgb(up(r), up(g), up(b))
    } else {
        Color::Rgb(r, g, b)
    }
}

pub fn color_of(c: u8) -> Color {
    COLORS.get(c.wrapping_sub(1) as usize).map_or(Color::Reset, |(_, css)| screen_color(css))
}

pub fn highlight_of(c: u8) -> Color {
    HIGHLIGHTS.get(c.wrapping_sub(1) as usize).map_or(Color::Reset, |(_, css)| {
        let [r, g, b] = ttuyrmsh_core::draft::rgb(css).unwrap_or([0, 0, 0]);
        Color::Rgb(r, g, b)
    })
}

/// A char's style on screen.
pub fn mark_style(m: Mark, base: Style) -> Style {
    let mut st = base;
    if m.has(flag::BOLD) {
        st = st.add_modifier(Modifier::BOLD);
    }
    if m.has(flag::ITALIC) {
        st = st.add_modifier(Modifier::ITALIC);
    }
    if m.has(flag::UNDERLINE) {
        st = st.add_modifier(Modifier::UNDERLINED);
    }
    if m.has(flag::STRIKE) {
        st = st.add_modifier(Modifier::CROSSED_OUT);
    }
    if m.has(flag::CODE) {
        st = st.fg(CODE_FG).bg(CODE_BG);
    }
    if m.color > 0 {
        st = st.fg(color_of(m.color));
    }
    if m.highlight > 0 {
        st = st.bg(highlight_of(m.highlight)).fg(Color::Rgb(20, 20, 20));
    }
    if m.link > 0 {
        st = st.fg(LINK_FG).add_modifier(Modifier::UNDERLINED);
    }
    if m.mention > 0 {
        st = st.fg(MENTION_FG).add_modifier(Modifier::BOLD);
    }
    st
}

fn kind_style(k: Kind) -> Style {
    match k {
        Kind::H1 => Style::new().fg(Color::White).add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        Kind::H2 => Style::new().fg(Color::Rgb(225, 225, 255)).add_modifier(Modifier::BOLD),
        Kind::H3 => Style::new().fg(Color::Rgb(200, 200, 215)).add_modifier(Modifier::BOLD),
        Kind::Quote => Style::new().fg(QUOTE_FG),
        Kind::Code => Style::new().fg(CODE_FG).bg(CODE_BG),
        Kind::Row { head: true } => Style::new().add_modifier(Modifier::BOLD),
        _ => Style::new(),
    }
}

/// What goes before a line's text, and before its wrapped rows.
fn prefix(d: &Draft, line: usize) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let b = d.blocks[line];
    let dim = Style::new().fg(DIM);
    match b.kind {
        Kind::Bullet | Kind::Numbered => {
            let pad = "  ".repeat(b.indent as usize);
            let mark = if b.kind == Kind::Bullet {
                (if b.indent % 2 == 0 { "• " } else { "◦ " }).to_string()
            } else {
                format!("{}. ", d.number_of(line))
            };
            let blank = " ".repeat(mark.chars().count());
            let first = if b.soft { blank.clone() } else { mark };
            (vec![Span::raw(pad.clone()), Span::styled(first, dim)], vec![Span::raw(pad), Span::raw(blank)])
        }
        Kind::Quote => {
            let bar = Span::styled("▎ ", Style::new().fg(Color::Rgb(120, 130, 170)));
            (vec![bar.clone()], vec![bar])
        }
        Kind::Para if b.indent > 0 => {
            let pad = "    ".repeat(b.indent as usize);
            (vec![Span::raw(pad.clone())], vec![Span::raw(pad)])
        }
        _ => (Vec::new(), Vec::new()),
    }
}

fn spans_width(s: &[Span]) -> usize {
    s.iter().map(|s| unicode_width::UnicodeWidthStr::width(s.content.as_ref())).sum()
}

/// A char on its way to a row: (index, char, style, width).
type Glyph = (usize, char, Style, usize);

fn layout(d: &Draft, width: usize, cursor: usize, sel: Option<(usize, usize)>) -> Layout {
    let mut rows: Vec<Row> = Vec::new();
    let selected = |i: usize| sel.is_some_and(|(a, b)| i >= a && i < b);
    let mut l = 0;
    while l < d.line_count() {
        let b = d.blocks[l];
        if b.kind.is_row() {
            let mut end = l + 1;
            while end < d.line_count() && d.blocks[end].kind.is_row() {
                end += 1;
            }
            if table_rows(d, l, end, width, &selected, &mut rows) {
                l = end;
                continue;
            }
        }
        let r = d.line_range(l);
        if b.kind == Kind::Rule {
            let st = if selected(r.start.saturating_sub(1)) && r.start > 0 { Style::new().fg(DIM).bg(SELECTION_BG) } else { Style::new().fg(DIM) };
            rows.push(Row { spans: vec![Span::styled("─".repeat(width), st)], cells: Vec::new(), end: Some((0, r.start)) });
            l += 1;
            continue;
        }
        let base = kind_style(b.kind);
        let (first, rest) = prefix(d, l);
        let glyphs: Vec<Glyph> = r
            .clone()
            .map(|i| {
                let c = d.text[i];
                let mut st = mark_style(d.marks[i], base);
                if selected(i) {
                    st = st.bg(SELECTION_BG).fg(Color::White);
                }
                if c == CELL {
                    (i, '│', st.fg(DIM), 3)
                } else {
                    (i, c, st, c.width().unwrap_or(0))
                }
            })
            .collect();
        let pw = spans_width(&first).max(spans_width(&rest));
        let avail = width.saturating_sub(pw).max(1);
        let pieces = wrap(&glyphs, avail, b.kind == Kind::Code);
        let n = pieces.len();
        for (k, piece) in pieces.into_iter().enumerate() {
            let mut spans = if k == 0 { first.clone() } else { rest.clone() };
            let mut x = spans_width(&spans) as u16;
            let mut cells = Vec::new();
            for (i, c, st, w) in piece {
                cells.push((x, i));
                if c == '│' && d.text[i] == CELL {
                    spans.push(Span::styled(" │ ", st));
                } else {
                    spans.push(Span::styled(c.to_string(), st));
                }
                x += w as u16;
            }
            let end = (k + 1 == n).then_some((x, r.end));
            if b.kind == Kind::Code {
                let used = x as usize;
                if used < width {
                    spans.push(Span::styled(" ".repeat(width - used), base));
                }
            }
            rows.push(Row { spans, cells, end });
        }
        l += 1;
    }
    let mut cur = (0, 0);
    'find: for (ri, row) in rows.iter().enumerate() {
        for &(x, i) in &row.cells {
            if i == cursor {
                cur = (ri, x);
                break 'find;
            }
        }
        if let Some((x, i)) = row.end {
            if i == cursor {
                cur = (ri, x);
                break 'find;
            }
        }
    }
    Layout { rows, cursor: cur }
}

/// Glyphs in rows of `width` columns: at spaces when it can, mid-word
/// when a word is too long (always, for code).
fn wrap(g: &[Glyph], width: usize, hard: bool) -> Vec<Vec<Glyph>> {
    let mut out: Vec<Vec<Glyph>> = vec![Vec::new()];
    let mut w = 0;
    for &gl in g {
        if w + gl.3 > width && !out.last().unwrap().is_empty() {
            let row = out.last_mut().unwrap();
            // move the word being cut to the next row
            let cut = if hard { None } else { row.iter().rposition(|x| x.1 == ' ').map(|p| p + 1).filter(|&p| p < row.len()) };
            let moved: Vec<Glyph> = match cut {
                Some(p) => row.split_off(p),
                None => Vec::new(),
            };
            w = moved.iter().map(|x| x.3).sum();
            out.push(moved);
        }
        out.last_mut().unwrap().push(gl);
        w += gl.3;
    }
    out
}

/// A table's rows (`a..b`) with its columns lined up, a rule under the
/// header. False if it does not fit `width`: it is then drawn as text.
fn table_rows(d: &Draft, a: usize, b: usize, width: usize, selected: &dyn Fn(usize) -> bool, rows: &mut Vec<Row>) -> bool {
    let cells: Vec<Vec<std::ops::Range<usize>>> = (a..b)
        .map(|l| {
            let r = d.line_range(l);
            let mut v = Vec::new();
            let mut s = r.start;
            for i in r.clone() {
                if d.text[i] == CELL {
                    v.push(s..i);
                    s = i + 1;
                }
            }
            v.push(s..r.end);
            v
        })
        .collect();
    let cols = cells.iter().map(Vec::len).max().unwrap_or(1);
    let w = |r: &std::ops::Range<usize>| r.clone().map(|i| d.text[i].width().unwrap_or(0)).sum::<usize>();
    let mut col_w = vec![1usize; cols];
    for row in &cells {
        for (j, c) in row.iter().enumerate() {
            col_w[j] = col_w[j].max(w(c));
        }
    }
    // "│ a │ b │"
    let total = col_w.iter().sum::<usize>() + 3 * cols + 1;
    if total > width {
        return false;
    }
    let border = Style::new().fg(DIM);
    for (k, row) in cells.iter().enumerate() {
        let l = a + k;
        let base = kind_style(d.blocks[l].kind);
        let mut spans = vec![Span::styled("│ ", border)];
        let mut x = 2u16;
        let mut map = Vec::new();
        for j in 0..cols {
            let used = match row.get(j) {
                Some(c) => {
                    for i in c.clone() {
                        let mut st = mark_style(d.marks[i], base);
                        if selected(i) {
                            st = st.bg(SELECTION_BG).fg(Color::White);
                        }
                        map.push((x, i));
                        spans.push(Span::styled(d.text[i].to_string(), st));
                        x += d.text[i].width().unwrap_or(0) as u16;
                    }
                    // the border after the cell: a cursor there is at
                    // the cell's end
                    if c.end < d.line_end(l) {
                        map.push((x, c.end));
                    }
                    w(c)
                }
                None => 0,
            };
            let pad = col_w[j] - used;
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(" │ ", border));
            x += pad as u16 + 3;
        }
        if let Some(last) = spans.last_mut() {
            *last = Span::styled(" │", border);
        }
        let last = row.last().cloned().unwrap_or(0..0);
        let last_x = 2 + (0..row.len() - 1).map(|j| col_w[j] + 3).sum::<usize>() as u16 + w(&last) as u16;
        rows.push(Row { spans, cells: map, end: Some((last_x, last.end)) });
        if d.blocks[l] == Block::of(Kind::Row { head: true }) {
            let rule: Vec<String> = col_w.iter().map(|&cw| "─".repeat(cw + 2)).collect();
            rows.push(Row { spans: vec![Span::styled(format!("├{}┤", rule.join("┼")), border)], cells: Vec::new(), end: None });
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_before_a_space() {
        // "cê " once sliced "ê" in half looking for "1. " (crashed the TUI)
        let mut c = Composer::default();
        for ch in "cê é quase um pai pra mim. É 12. ".chars() {
            c.type_char(ch);
        }
        assert_eq!(c.plain(), "cê é quase um pai pra mim. É 12. ");
        let mut c = Composer::default();
        for ch in "12. x".chars() {
            c.type_char(ch);
        }
        assert_eq!((c.plain().as_str(), c.block().kind), ("x", Kind::Numbered));
    }

    /// Random edits must never panic: thousands of steps, checking the
    /// draft stays consistent and lays out at a few widths.
    #[test]
    fn random_edits_never_panic() {
        let seeds: u64 = std::env::var("FUZZ_SEEDS").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        for seed in 0..seeds {
            let mut rng = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let mut next = |n: usize| {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                (rng % n as u64) as usize
            };
            let mut c = Composer::default();
            let mut log = Vec::new();
            for _ in 0..300 {
                let op = next(40);
                log.push(op);
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut c2 = c.clone();
                    let len = c2.len();
                    match op {
                        0..=9 => c2.type_char(['a', ' ', '*', '`', '-', '#', '>', '1', '.', '~', '_', 'é', '🚀'][op % 13]),
                        10 => c2.newline(),
                        11 => c2.backspace(),
                        12 => c2.delete_forward(),
                        13 => c2.move_to(op * 7 % (len + 1)),
                        14 => {
                            c2.anchor = Some(len / 3);
                            c2.cursor = len;
                        }
                        15 => c2.select_all(),
                        16 => c2.toggle_flag(flag::BOLD),
                        17 => c2.toggle_flag(flag::CODE),
                        18 => c2.set_color(3),
                        19 => c2.set_highlight(2),
                        20 => c2.toggle_kind(Kind::Bullet),
                        21 => c2.toggle_kind(Kind::Quote),
                        22 => c2.toggle_kind(Kind::Code),
                        23 => c2.indent(1),
                        24 => c2.indent(-1),
                        25 => c2.clear_format(),
                        26 => c2.set_link("https://example.com", "ex"),
                        27 => c2.put_mention(c2.cursor, Mention { name: "Ana B".into(), mri: "8:orgid:x".into(), contact: false }),
                        28 => c2.insert_rule(),
                        29 => c2.insert_table(2, 2),
                        30 => c2.insert_row(true),
                        31 => c2.insert_col(false),
                        32 => c2.delete_row(),
                        33 => c2.delete_col(),
                        34 => c2.delete_table(),
                        35 => {
                            c2.next_cell(false);
                        }
                        36 => c2.undo_redo(true),
                        37 => c2.undo_redo(false),
                        38 => c2.paste("x\ny  z\n"),
                        _ => {
                            let to = c2.word_left();
                            c2.delete_to(to);
                        }
                    }
                    assert!(c2.cursor <= c2.len(), "cursor past the end");
                    assert_eq!(c2.d.marks.len(), c2.d.text.len(), "marks out of step");
                    assert_eq!(c2.d.blocks.len(), c2.d.line_count(), "blocks out of step");
                    for w in [1, 5, 40] {
                        c2.layout(w);
                    }
                    let _ = c2.d.to_html();
                    let _ = c2.line_move(true);
                    let _ = c2.line_move(false);
                    let _ = c2.word_right();
                    c2
                }));
                match res {
                    Ok(c2) => c = c2,
                    Err(_) => panic!("seed {seed}: ops {log:?} on {:?}", c.d.text.iter().collect::<String>()),
                }
            }
        }
    }

    fn typed(s: &str) -> Composer {
        let mut c = Composer::default();
        for ch in s.chars() {
            if ch == '\n' {
                c.newline();
            } else {
                c.type_char(ch);
            }
        }
        c
    }

    #[test]
    fn shortcuts_make_styles() {
        let c = typed("oi **forte** e *it* `x` ~~não~~ fim");
        assert_eq!(c.plain(), "oi forte e it x não fim");
        let at = |s: &str| c.plain().find(s).map(|b| c.plain()[..b].chars().count()).unwrap();
        assert!(c.d.marks[at("forte")].has(flag::BOLD));
        assert!(c.d.marks[at("it ")].has(flag::ITALIC));
        assert!(c.d.marks[at("x ")].has(flag::CODE));
        assert!(c.d.marks[at("não")].has(flag::STRIKE));
        // typing goes on plain
        assert_eq!(c.d.marks[at(" e")].flags, 0);
        assert_eq!(c.d.marks[at(" fim")].flags, 0);
    }

    #[test]
    fn no_false_shortcuts() {
        for s in ["2 * 3 * 4", "snake_case_name", "a ** b", "**", "x*y*"] {
            assert_eq!(typed(s).plain(), s);
        }
    }

    #[test]
    fn line_shortcuts() {
        // Enter on an empty item, quote line or code line leaves it
        let c = typed("- um\ndois\n\n1. a\n\n> q\n\n# T\n```\ncode");
        let kinds: Vec<Kind> = c.d.blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [Kind::Bullet, Kind::Bullet, Kind::Numbered, Kind::Quote, Kind::H1, Kind::Code]);
        assert_eq!(c.plain(), "um\ndois\na\nq\nT\ncode");
    }

    #[test]
    fn undo_gives_the_typed_marks_back() {
        let mut c = typed("**x*");
        c.type_char('*');
        assert_eq!(c.plain(), "x");
        c.undo_redo(true);
        assert_eq!(c.plain(), "**x**");
    }

    #[test]
    fn backspace_takes_the_list_first() {
        let mut c = typed("- a\n");
        assert_eq!(c.block().kind, Kind::Bullet);
        c.backspace();
        assert_eq!(c.block().kind, Kind::Para);
        c.backspace();
        assert_eq!(c.plain(), "a");
    }

    #[test]
    fn rule_and_tables() {
        let mut c = typed("---\nfim");
        assert_eq!(c.d.blocks[0].kind, Kind::Rule);
        assert_eq!(c.plain(), "\nfim");
        c = Composer::default();
        c.insert_table(2, 2);
        for ch in "a".chars() {
            c.type_char(ch);
        }
        assert!(c.next_cell(false));
        c.paste("b");
        assert!(c.next_cell(false));
        c.paste("1");
        assert_eq!(c.d.to_html().0, "<table><tbody><tr><th>a</th><th>b</th></tr><tr><td>1</td><td></td></tr></tbody></table>");
        c.insert_col(true);
        assert_eq!(c.plain().matches('\t').count(), 4);
        c.delete_col();
        assert_eq!(c.plain().matches('\t').count(), 2);
        // Backspace never eats a border
        c.move_to(c.d.line_start(1) + 2);
        c.backspace();
        c.backspace();
        assert_eq!(c.plain().matches('\t').count(), 2);
        c.delete_table();
        assert!(!c.in_table());
    }

    #[test]
    fn pasted_links_are_links() {
        let mut c = typed("veja ");
        c.paste("https://example.com/a?b=1\n");
        assert!(c.d.to_html().0.contains(r#"title="https://example.com/a?b=1">https://example.com/a?b=1</a>"#), "{:?}", c.d.to_html());
        let mut c = typed("a demanda aqui");
        c.anchor = Some(2);
        c.move_to(9);
        c.anchor = Some(2);
        c.paste("https://example.com/d/1");
        let html = c.d.to_html().0;
        assert!(html.contains(r#"<a href="https://example.com/d/1""#) && html.contains(">demanda</a>") && html.contains(" aqui"), "{html}");
    }

    #[test]
    fn mentions_go_a_word_at_a_time() {
        let mut c = typed("oi @an");
        c.put_mention(3, Mention { name: "Ana Souza".into(), mri: "8:a".into(), contact: false });
        assert_eq!(c.plain(), "oi Ana Souza ");
        // the space, then the last word: still a mention of Ana, as Teams
        c.backspace();
        c.backspace();
        assert_eq!(c.plain(), "oi Ana");
        assert_eq!(c.mentioned().len(), 1);
        c.backspace();
        assert_eq!(c.plain(), "oi ");
        assert!(c.mentioned().is_empty());
    }

    #[test]
    fn layout_wraps_and_finds_the_cursor() {
        let c = typed("- uma linha longa");
        let lay = c.layout(10);
        let rows: Vec<String> = lay.rows.iter().map(|r| r.line().to_string()).collect();
        assert_eq!(rows, ["• uma ", "  linha ", "  longa"]);
        assert_eq!(lay.cursor, (2, 7));
        assert_eq!(lay.rows[1].index_at(4), Some(6));
    }
}
