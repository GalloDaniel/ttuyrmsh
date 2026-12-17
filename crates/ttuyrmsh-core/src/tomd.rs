//! Teams message HTML -> the Markdown `html::from_markdown` reads, so a
//! message can be edited as typed and sent back with its formatting.

use crate::html::{attr, decode_entities, from_markdown, to_plain};

/// Markdown text, and what the HTML had that Markdown here cannot carry.
pub struct Markdown {
    pub text: String,
    /// "mentions" (kept as @Name text), "images" (left out)
    pub lost: Vec<&'static str>,
}

/// Checked: the Markdown must read back as the same text. When it does
/// not (emphasis CommonMark will not take where it sits, odd HTML), it is
/// made again without emphasis, then as plain text: formatting may go,
/// text never does.
pub fn to_markdown(html: &str) -> Markdown {
    let want = same_text_key(html);
    let full = convert(html, true);
    if same_text_key(&from_markdown(&full.text)) == want {
        return full;
    }
    let mut bare = convert(html, false);
    if same_text_key(&from_markdown(&bare.text)) == want {
        bare.lost.push("some formatting");
        return bare;
    }
    let text = to_plain(html).lines().map(|l| escape(l, true)).collect::<Vec<_>>().join("\n");
    let mut lost = full.lost;
    lost.push("formatting");
    Markdown { text, lost }
}

/// The words a message shows, without layout (quote marks, table lines,
/// the ":" after quote headers) and images (left out on purpose).
fn same_text_key(html: &str) -> String {
    to_plain(html)
        .split_whitespace()
        .map(|w| w.trim_matches(':'))
        .filter(|w| !matches!(*w, "" | ">" | "│" | "|" | "[image]"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn convert(html: &str, marks: bool) -> Markdown {
    let mut w = Md { marks, ..Md::default() };
    let html = crate::code::plain_spaces(&crate::code::without_markers(html));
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
    w.finish()
}

#[derive(Default)]
struct Md {
    out: String,
    quote: usize,
    /// enclosing lists: (ordered, next number)
    lists: Vec<(bool, u64)>,
    /// columns of the open list item markers, for lines inside them
    indent: usize,
    /// inside <pre>: text as is
    pre: bool,
    /// inside inline <code>
    code: bool,
    /// open links: (target, where their text starts in `out`)
    links: Vec<(String, usize)>,
    table: Option<Table>,
    /// a <style>/<script>/<head> being skipped
    skip: usize,
    lost: Vec<&'static str>,
    /// a list item marker was just written: its text goes on that line
    after_marker: bool,
    /// emphasis opened but not written yet: it goes right before the next
    /// text that is not a space (`** a**` would not be bold)
    pending: String,
    /// write emphasis at all
    marks: bool,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<String>>,
    cell: Option<String>,
}

impl Md {
    fn finish(mut self) -> Markdown {
        let mut text = String::new();
        let mut blank = 0;
        for line in self.out.lines() {
            let line = line.trim_end();
            if line.is_empty() {
                blank += 1;
                if blank > 1 || text.is_empty() {
                    continue;
                }
            } else {
                blank = 0;
            }
            text.push_str(line);
            text.push('\n');
        }
        self.lost.dedup();
        Markdown { text: text.trim_end().to_string(), lost: std::mem::take(&mut self.lost) }
    }

    fn at_line_start(&self) -> bool {
        self.out.is_empty() || self.out.ends_with('\n')
    }

    /// What starts every line here: quote marks, then list indentation.
    fn prefix(&self) -> String {
        format!("{}{}", "> ".repeat(self.quote), " ".repeat(self.indent))
    }

    fn newline(&mut self) {
        if let Some(t) = self.table.as_mut() {
            if let Some(c) = t.cell.as_mut() {
                c.push(' ');
            }
            return;
        }
        self.out.push('\n');
        self.after_marker = false;
    }

    fn line_start(&mut self) {
        if !self.at_line_start() {
            self.newline();
        }
    }

    /// Ends the block: a blank line, unless inside a list item.
    fn block_end(&mut self) {
        if self.table.is_some() {
            return;
        }
        self.line_start();
        if self.lists.is_empty() && !self.out.is_empty() {
            let p = self.prefix();
            self.out.push_str(p.trim_end());
            self.out.push('\n');
        }
    }

    fn write(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if let Some(t) = self.table.as_mut() {
            if let Some(c) = t.cell.as_mut() {
                c.push_str(s);
            }
            return;
        }
        if self.at_line_start() {
            let p = self.prefix();
            self.out.push_str(&p);
        }
        self.out.push_str(s);
        self.after_marker = false;
    }

    fn text(&mut self, raw: &str) {
        if self.skip > 0 || raw.is_empty() {
            return;
        }
        let t = decode_entities(raw);
        if self.pre {
            for (i, line) in t.split('\n').enumerate() {
                if i > 0 {
                    self.newline();
                }
                if !line.is_empty() {
                    self.write(line);
                }
            }
            return;
        }
        // outside <pre>, line breaks and runs of spaces are one space
        let mut t: String = t.split(['\n', '\r', '\t']).collect::<Vec<_>>().join(" ");
        while t.contains("  ") {
            t = t.replace("  ", " ");
        }
        if (self.at_line_start() || self.after_marker) && self.table.is_none() {
            t = t.trim_start().to_string();
            if t.is_empty() {
                return;
            }
        }
        let text = if self.code || !self.links.is_empty() {
            t
        } else {
            escape(&t, self.at_line_start() || self.after_marker)
        };
        let text = if self.table.is_some() { text.replace('|', "\\|") } else { text };
        if !self.pending.is_empty() {
            let trimmed = text.trim_start();
            if trimmed.is_empty() {
                return self.write(&text);
            }
            let lead = text[..text.len() - trimmed.len()].to_string();
            let marks = std::mem::take(&mut self.pending);
            self.write(&lead);
            self.write(&marks);
            return self.write(trimmed);
        }
        self.write(&text);
    }

    /// `**`, `*` or `~~`: opening ones wait for text, closing ones go
    /// before any trailing spaces.
    fn flush_pending(&mut self) {
        let marks = std::mem::take(&mut self.pending);
        self.write(&marks);
    }

    fn mark(&mut self, m: &str, closing: bool) {
        if self.code || self.pre || !self.marks {
            return;
        }
        if !closing {
            self.pending.push_str(m);
            return;
        }
        if self.pending.ends_with(m) {
            // nothing inside: neither is written
            let keep = self.pending.len() - m.len();
            self.pending.truncate(keep);
            return;
        }
        let buf = match self.table.as_mut().and_then(|t| t.cell.as_mut()) {
            Some(c) => c,
            None => &mut self.out,
        };
        let trimmed = buf.trim_end_matches([' ', '\u{a0}']).len();
        let tail = buf.split_off(trimmed);
        buf.push_str(m);
        buf.push_str(&tail);
    }

    fn tag(&mut self, raw: &str) {
        let raw = raw.trim();
        if raw.starts_with('!') || raw.starts_with('?') {
            return;
        }
        let closing = raw.starts_with('/');
        let body = raw.trim_start_matches('/');
        let name: String = body
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(name.as_str(), "style" | "script" | "head" | "title") {
            if closing {
                self.skip = self.skip.saturating_sub(1);
            } else if !raw.ends_with('/') {
                self.skip += 1;
            }
            return;
        }
        if self.skip > 0 {
            return;
        }
        match (name.as_str(), closing) {
            ("p" | "div", false) => {
                if !self.after_marker && !self.at_line_start() {
                    self.block_end();
                }
            }
            ("p" | "div", true) => {
                if !self.lists.is_empty() {
                    self.line_start();
                } else {
                    self.block_end();
                }
            }
            ("br", _) => {
                if self.pre || self.table.is_some() {
                    self.newline();
                } else {
                    // a single line break is a <br> to `from_markdown`
                    self.out.push('\n');
                }
            }
            ("strong" | "b", c) => self.mark("**", c),
            ("em" | "i", c) => self.mark("*", c),
            ("s" | "strike" | "del", c) => self.mark("~~", c),
            ("code", false) if !self.pre => {
                self.flush_pending();
                self.code = true;
                self.write("`");
            }
            ("code", true) if !self.pre => {
                self.code = false;
                self.write("`");
            }
            ("pre", false) => {
                let lang = attr(body, "class")
                    .and_then(|c| c.split_whitespace().find_map(|w| w.strip_prefix("language-")))
                    .unwrap_or("")
                    .to_string();
                self.block_end();
                self.write(&format!("```{lang}"));
                self.newline();
                self.pre = true;
            }
            ("code", false) if self.pre => {
                // ``` with no language yet: take it from <code class>
                let lang = attr(body, "class").and_then(|c| c.split_whitespace().find_map(|w| w.strip_prefix("language-")));
                if let Some(lang) = lang {
                    if self.out.ends_with("```\n") {
                        self.out.truncate(self.out.len() - 1);
                        self.out.push_str(lang);
                        self.out.push('\n');
                    }
                }
            }
            ("pre", true) => {
                self.pre = false;
                self.line_start();
                self.write("```");
                self.block_end();
            }
            ("blockquote", false) => {
                self.block_end();
                self.quote += 1;
            }
            ("blockquote", true) => {
                self.line_start();
                self.quote = self.quote.saturating_sub(1);
                self.block_end();
            }
            ("ul", false) => {
                if self.lists.is_empty() {
                    self.block_end();
                }
                self.lists.push((false, 1));
            }
            ("ol", false) => {
                if self.lists.is_empty() {
                    self.block_end();
                }
                let start = attr(body, "start").and_then(|s| s.parse().ok()).unwrap_or(1);
                self.lists.push((true, start));
            }
            ("ul" | "ol", true) => {
                self.lists.pop();
                if self.lists.is_empty() {
                    self.block_end();
                } else {
                    self.line_start();
                }
            }
            ("li", false) => {
                self.line_start();
                // the markers of enclosing items set this one's indent
                let depth = self.lists.len();
                let indent: usize = self.lists[..depth.saturating_sub(1)]
                    .iter()
                    .map(|(ordered, n)| if *ordered { format!("{}. ", n.saturating_sub(1)).len() } else { 2 })
                    .sum();
                let marker = match self.lists.last_mut() {
                    Some((true, n)) => {
                        *n += 1;
                        format!("{}. ", *n - 1)
                    }
                    _ => "- ".to_string(),
                };
                self.indent = indent;
                self.write(&marker);
                self.indent = indent + marker.len();
                self.after_marker = true;
            }
            ("li", true) => {
                self.line_start();
                let depth = self.lists.len();
                self.indent = self.lists[..depth.saturating_sub(1)]
                    .iter()
                    .map(|(ordered, n)| if *ordered { format!("{}. ", n.saturating_sub(1)).len() } else { 2 })
                    .sum();
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                self.block_end();
                let n = name[1..].parse::<usize>().unwrap_or(1).min(3);
                self.write(&format!("{} ", "#".repeat(n)));
                self.after_marker = true;
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => self.block_end(),
            ("hr", _) => {
                self.block_end();
                self.write("---");
                self.block_end();
            }
            ("a", false) => {
                self.flush_pending();
                let href = attr(body, "href").map(decode_entities).unwrap_or_default();
                let start = match self.table.as_ref().and_then(|t| t.cell.as_ref()) {
                    Some(c) => c.len(),
                    None => {
                        if self.at_line_start() {
                            let p = self.prefix();
                            self.out.push_str(&p);
                        }
                        self.out.len()
                    }
                };
                self.links.push((href, start));
            }
            ("a", true) => {
                let Some((href, start)) = self.links.pop() else { return };
                let buf = match self.table.as_mut().and_then(|t| t.cell.as_mut()) {
                    Some(c) => c,
                    None => &mut self.out,
                };
                let label = buf.split_off(start.min(buf.len()));
                // a bare URL stays bare (it is linked again on sending)
                if href.is_empty() || label == href {
                    buf.push_str(&label);
                } else {
                    let label = if label.trim().is_empty() { href.clone() } else { label };
                    buf.push_str(&format!("[{}]({})", label.replace('[', "\\[").replace(']', "\\]"), href.replace(' ', "%20")));
                }
            }
            ("span", false) => {
                if attr(body, "itemtype").is_some_and(|t| t.contains("schema.skype.com/Mention")) {
                    self.write("@");
                    self.lost.push("mentions");
                }
            }
            ("img", _) => {
                let alt = attr(body, "alt").map(decode_entities).unwrap_or_default();
                // an emoji: Teams marks it, or a short alt with no letters
                let emoji = attr(body, "itemtype").is_some_and(|t| t.contains("schema.skype.com/Emoji"))
                    || (alt.chars().count() <= 8 && !alt.chars().any(char::is_alphanumeric) && !alt.is_ascii());
                if emoji && !alt.is_empty() {
                    self.flush_pending();
                    self.write(&alt);
                } else {
                    self.lost.push("images");
                }
            }
            ("table", false) => {
                self.block_end();
                self.table = Some(Table::default());
            }
            ("tr", false) => {
                if let Some(t) = self.table.as_mut() {
                    t.rows.push(Vec::new());
                }
            }
            ("td" | "th", false) => {
                if let Some(t) = self.table.as_mut() {
                    t.cell = Some(String::new());
                }
            }
            ("td" | "th", true) => {
                if let Some(t) = self.table.as_mut() {
                    let cell = t.cell.take().unwrap_or_default();
                    match t.rows.last_mut() {
                        Some(r) => r.push(cell.trim().to_string()),
                        None => t.rows.push(vec![cell.trim().to_string()]),
                    }
                }
            }
            ("table", true) => {
                if let Some(t) = self.table.take() {
                    self.write_table(t);
                }
                self.block_end();
            }
            _ => {}
        }
    }

    fn write_table(&mut self, t: Table) {
        let rows: Vec<Vec<String>> = t.rows.into_iter().filter(|r| !r.is_empty()).collect();
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        if cols == 0 {
            return;
        }
        let line = |r: &[String]| -> String {
            let cells: Vec<&str> = (0..cols).map(|i| r.get(i).map_or("", String::as_str)).collect();
            format!("| {} |", cells.join(" | "))
        };
        for (i, r) in rows.iter().enumerate() {
            self.line_start();
            self.write(&line(r));
            if i == 0 {
                self.newline();
                self.write(&format!("|{}", "---|".repeat(cols)));
            }
        }
        self.newline();
    }
}

/// Text that would read as Markdown gets backslashes: `*`, `` ` ``, `~`,
/// `[`, `]`, `\`, `_` at a word edge, and block marks at a line start.
fn escape(t: &str, line_start: bool) -> String {
    let chars: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len());
    if line_start {
        let rest: String = chars.iter().collect();
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let after = rest.chars().nth(digits);
        if digits > 0 && matches!(after, Some('.' | ')')) && rest.chars().nth(digits + 1).is_none_or(char::is_whitespace) {
            // "1. " would start a list
            out.push_str(&rest[..digits]);
            out.push('\\');
            out.push_str(&escape(&rest[digits..], false));
            return out;
        }
        if matches!(chars.first(), Some('#' | '>' | '-' | '+' | '=' | '|')) {
            out.push('\\');
        }
    }
    for (i, &c) in chars.iter().enumerate() {
        let word = |j: Option<usize>| j.and_then(|j| chars.get(j)).is_some_and(|c| c.is_alphanumeric());
        let needs = match c {
            '\\' | '*' | '`' | '~' | '[' | ']' => true,
            // `<tag …>` and `<a@b.c>` would be read as HTML or a link
            '<' => chars.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic() || matches!(n, '/' | '!' | '?')),
            '_' => !(word(i.checked_sub(1)) && word(Some(i + 1))),
            _ => false,
        };
        if needs {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::{from_markdown, to_plain};

    /// Markdown -> HTML -> Markdown -> HTML gives the same HTML.
    fn round_trip(md: &str) {
        let html = from_markdown(md);
        let back = to_markdown(&html);
        assert_eq!(from_markdown(&back.text), html, "markdown: {md:?} came back as {:?}", back.text);
    }

    #[test]
    fn formatting_survives() {
        for md in [
            "oi",
            "**negrito** *itálico* ~~riscado~~ `a*b*c`",
            "um\ndois\n\ntrês",
            "snake_case_name e 2 * 3 * 4 e [colchetes] e _sublinhado_ literal",
            "- um\n- dois\n  - dentro\n- três",
            "3. três\n4. quatro",
            "> citado\n\nresposta",
            "a\n\n---\n\nb",
            "```rust\nfn main() {\n  x < 1; // *não* formata\n}\n```",
            "veja https://x.com/a?b=1&c=2 e [docs](https://d.io/x_y)",
            "# Título\n\ntexto",
            "| a | b |\n|---|---|\n| 1 | **2** |\n| x\\|y | |",
            "- [x] feito\n- [ ] falta",
            "1\\. não é lista e \\# não é título",
            "- item com **negrito**\n- item com `código`",
            "**[link](https://a.io)** e **`código`**",
        ] {
            round_trip(md);
        }
    }

    #[test]
    fn checked_against_its_own_reading() {
        // bold CommonMark will not take here: kept as text, bold dropped
        let m = to_markdown("<p>nome<strong>(nota)</strong> fim</p>");
        assert_eq!(from_markdown(&m.text), "<p>nome(nota) fim</p>");
        assert_eq!(m.lost, ["some formatting"]);
        // HTML-looking text and mail in angle brackets stay text
        {
            let html = "<p>&lt;div class=\"x\"&gt; e &lt;ana@x.io&gt;</p>";
            let m = to_markdown(html);
            assert_eq!(to_plain(&from_markdown(&m.text)), to_plain(html), "{}", m.text);
            assert!(m.lost.is_empty());
        }
    }

    #[test]
    fn spaces_stay_outside_marks() {
        assert_eq!(to_markdown("<p><strong>um </strong>dois<em> três</em></p>").text, "**um** dois *três*");
        assert_eq!(to_markdown("<p>a<strong></strong>b <code><b>x</b></code></p>").text, "ab `x`");
    }

    #[test]
    fn teams_html() {
        let m = to_markdown(r#"<p>Oi <span itemtype="http://schema.skype.com/Mention" itemscope="" itemid="0">Ana</span>, olha <img itemtype="http://schema.skype.com/Emoji" alt="😎" src="x"> <img src="https://x/img.png" alt="image"></p><p>&lt;b&gt; &amp; fim</p>"#);
        assert_eq!(m.text, "Oi @Ana, olha 😎\n\n\\<b> & fim");
        assert_eq!(m.lost, ["mentions", "images"]);
        assert_eq!(to_plain(&from_markdown(&m.text)), "Oi @Ana, olha 😎\n\n<b> & fim".replace("\n\n", "\n"));
    }
}
