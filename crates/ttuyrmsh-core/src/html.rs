//! Tiny HTML <-> text helpers for message bodies. Deliberately simple:
//! Teams only emits a small, predictable subset of HTML.

/// Teams message HTML -> readable plain text.
///
/// Whitespace in the source collapses like a browser would; `<br>` and block
/// ends become newlines; quoted replies become `> Name: text` lines; emoji
/// images become their `alt` text; mentions get an `@`.
pub fn to_plain(html: &str) -> String {
    let mut w = Writer::default();
    let mut rest = html;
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

/// The quoted part of a reply, as Teams embeds it at the top of the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyQuote {
    pub author: String,
    pub author_mri: Option<String>,
    /// id of the quoted message = its arrival time in ms
    pub message_id: Option<String>,
    pub text: String,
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
}

impl Writer {
    fn at_line_start(&self) -> bool {
        self.out.is_empty() || self.out.ends_with('\n') || self.out.ends_with("> ")
    }

    fn text(&mut self, raw: &str) {
        let decoded = decode_entities(raw);
        if self.pre > 0 {
            self.out.push_str(&decoded.replace('\r', ""));
            return;
        }
        for c in decoded.chars() {
            if c.is_whitespace() && c != '\u{a0}' {
                if !self.at_line_start() && !self.out.ends_with(' ') {
                    self.out.push(' ');
                }
            } else if c == '\u{a0}' {
                self.out.push(' ');
            } else {
                self.out.push(c);
            }
        }
    }

    fn newline(&mut self) {
        let trimmed = self.out.trim_end_matches(' ').len();
        self.out.truncate(trimmed);
        match self.quotes.last() {
            Some(true) => self.out.push(' '),
            Some(false) => self.out.push_str("\n> "),
            None => self.out.push('\n'),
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
        match (name.as_str(), closing) {
            ("br", _) => self.newline(),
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
                match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        let n = *n;
                        self.out.push_str(&format!("{n}. "));
                    }
                    _ => self.out.push_str("• "),
                }
            }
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
                let emoji = tag.contains("schema.skype.com/Emoji") || tag.contains("emoticon");
                match attr(tag, "alt").filter(|a| !a.is_empty()) {
                    // custom Teams emoticons carry a name: show it Slack-style
                    Some(alt) if emoji && alt.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') => {
                        if !self.at_line_start() && !self.out.ends_with(' ') {
                            self.out.push(' ');
                        }
                        self.out.push(':');
                        self.out.push_str(alt);
                        self.out.push(':');
                    }
                    // Unicode emoji carry the character itself
                    Some(alt) if emoji || !alt.is_ascii() && alt.chars().count() <= 3 => {
                        self.out.push_str(&decode_entities(alt))
                    }
                    _ => self.out.push_str("[image]"),
                }
            }
            ("span", false) if tag.contains("schema.skype.com/Mention") => self.out.push('@'),
            _ => {}
        }
    }

    fn finish(self) -> String {
        let mut lines: Vec<&str> = self.out.lines().map(str::trim_end).collect();
        // collapse runs of blank lines
        lines.dedup_by(|a, b| (a.is_empty() && b.is_empty()) || (*a == ">" && *b == ">"));
        lines.join("\n").trim().to_string()
    }
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

fn decode_entities(s: &str) -> String {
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

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// What the user types -> Teams HTML, with a small Markdown subset (the
/// formatting bar of Teams, minus the mouse):
///
/// - `**bold**`, `*italic*` / `_italic_`, `~~strike~~`, `` `code` ``
/// - ```` ``` ```` fenced code blocks
/// - `> quote`, `- item` / `* item`, `1. item`, `---` rule
/// - `[text](https://…)` and bare `https://…` links
///
/// Lines are kept: consecutive lines become `<br>`s of one paragraph, a
/// blank line starts a new one.
pub fn from_markdown(text: &str) -> String {
    #[derive(PartialEq)]
    enum Block {
        None,
        Para,
        Quote,
        Ul,
        Ol,
    }
    fn close(out: &mut String, block: &Block) {
        out.push_str(match block {
            Block::None => "",
            Block::Para => "</p>",
            Block::Quote => "</p></blockquote>",
            Block::Ul => "</ul>",
            Block::Ol => "</ol>",
        });
    }
    fn ordered_item(line: &str) -> Option<&str> {
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        let rest = &line[digits..];
        (digits > 0 && digits < 4)
            .then(|| rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")))
            .flatten()
    }

    let mut out = String::new();
    let mut block = Block::None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if let Some(lang) = trimmed.strip_prefix("```") {
            close(&mut out, &block);
            block = Block::None;
            let mut code: Vec<&str> = Vec::new();
            for l in lines.by_ref() {
                if l.trim_start().starts_with("```") {
                    break;
                }
                code.push(l);
            }
            let lang = lang.trim();
            let class = if lang.is_empty() { String::new() } else { format!(" class=\"language-{}\"", escape(lang)) };
            out.push_str(&format!("<pre{class}><code>{}</code></pre>", escape(&code.join("\n"))));
            continue;
        }
        if trimmed.is_empty() {
            close(&mut out, &block);
            block = Block::None;
            continue;
        }
        if ["---", "***", "___"].contains(&trimmed.trim_end()) {
            close(&mut out, &block);
            block = Block::None;
            out.push_str("<hr>");
            continue;
        }
        let (kind, content) = if let Some(q) = trimmed.strip_prefix("> ").or(if trimmed == ">" { Some("") } else { None }) {
            (Block::Quote, q)
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")).or_else(|| trimmed.strip_prefix("• ")) {
            (Block::Ul, item)
        } else if let Some(item) = ordered_item(trimmed) {
            (Block::Ol, item)
        } else {
            (Block::Para, line)
        };
        let inline = inline_markdown(content);
        if kind == block {
            match kind {
                Block::Ul | Block::Ol => out.push_str(&format!("<li>{inline}</li>")),
                _ => out.push_str(&format!("<br>{inline}")),
            }
            continue;
        }
        close(&mut out, &block);
        out.push_str(&match kind {
            Block::Para => format!("<p>{inline}"),
            Block::Quote => format!("<blockquote><p>{inline}"),
            Block::Ul => format!("<ul><li>{inline}</li>"),
            Block::Ol => format!("<ol><li>{inline}</li>"),
            Block::None => unreachable!(),
        });
        block = kind;
    }
    close(&mut out, &block);
    if out.is_empty() {
        out.push_str("<p></p>");
    }
    out
}

/// Inline Markdown of one line -> HTML: code spans, links, then emphasis.
fn inline_markdown(line: &str) -> String {
    let mut out = String::new();
    let mut text = String::new(); // pending plain text, formatted at flush
    let flush = |text: &mut String, out: &mut String| {
        out.push_str(&emphasis(&escape(text)));
        text.clear();
    };
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        // `code`
        if c == '`' {
            if let Some(end) = rest[1..].find('`').filter(|&e| e > 0) {
                flush(&mut text, &mut out);
                out.push_str(&format!("<code>{}</code>", escape(&rest[1..1 + end])));
                rest = &rest[end + 2..];
                continue;
            }
        }
        // [text](url)
        if c == '[' {
            if let Some((label, url, used)) = md_link(rest) {
                flush(&mut text, &mut out);
                out.push_str(&link(url, &emphasis(&escape(label))));
                rest = &rest[used..];
                continue;
            }
        }
        // bare URL, at a word start
        if (rest.starts_with("https://") || rest.starts_with("http://"))
            && text.chars().last().is_none_or(|p| !p.is_alphanumeric())
        {
            let mut end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            // trailing punctuation is usually the sentence's, not the URL's
            while end > 0 && rest[..end].ends_with(['.', ',', ';', ':', '!', '?', ')', '"', '\'']) {
                end -= 1;
            }
            flush(&mut text, &mut out);
            let url = &rest[..end];
            out.push_str(&link(url, &escape(url)));
            rest = &rest[end..];
            continue;
        }
        text.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut text, &mut out);
    out
}

fn md_link(s: &str) -> Option<(&str, &str, usize)> {
    let close = s.find("](")?;
    let label = &s[1..close];
    let after = &s[close + 2..];
    let end = after.find(')')?;
    let url = &after[..end];
    let ok = !label.is_empty()
        && !label.contains('[')
        && (url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:"))
        && !url.contains(char::is_whitespace);
    ok.then_some((label, url, close + 2 + end + 1))
}

fn link(url: &str, label_html: &str) -> String {
    let url = escape(url);
    format!(r#"<a href="{url}" rel="noreferrer noopener" target="_blank" title="{url}">{label_html}</a>"#)
}

/// `**b**`, `~~s~~`, `*i*`, `_i_` on already escaped text. A delimiter pair
/// counts when the inside doesn't start or end with a space; `_` also needs
/// word boundaries outside, so snake_case_names stay as they are.
fn emphasis(s: &str) -> String {
    let s = wrap_pairs(s, "**", "strong", false);
    let s = wrap_pairs(&s, "~~", "s", false);
    let s = wrap_pairs(&s, "*", "em", false);
    wrap_pairs(&s, "_", "em", true)
}

fn wrap_pairs(s: &str, delim: &str, tag: &str, word_bounded: bool) -> String {
    let mut out = String::new();
    let mut rest = s;
    loop {
        let Some(open) = rest.find(delim) else { break };
        let before = rest[..open].chars().last();
        let inner_start = open + delim.len();
        let found = rest[inner_start..].match_indices(delim).find(|&(i, _)| {
            let inner = &rest[inner_start..inner_start + i];
            let after = rest[inner_start + i + delim.len()..].chars().next();
            !inner.is_empty()
                && !inner.starts_with(' ')
                && !inner.ends_with(' ')
                && (!word_bounded || after.is_none_or(|c| !c.is_alphanumeric()))
        });
        let opens_ok = !word_bounded || before.is_none_or(|c| !c.is_alphanumeric());
        match found {
            Some((i, _)) if opens_ok => {
                let inner = &rest[inner_start..inner_start + i];
                out.push_str(&rest[..open]);
                out.push_str(&format!("<{tag}>{inner}</{tag}>"));
                rest = &rest[inner_start + i + delim.len()..];
            }
            _ => {
                out.push_str(&rest[..inner_start]);
                rest = &rest[inner_start..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Plain text typed by the user -> the HTML Teams expects.
pub fn from_plain(text: &str) -> String {
    format!("<p>{}</p>", escape(text).replace('\n', "<br>"))
}

/// A reply: Teams' quote block pointing at the original, then the text.
pub fn reply_html(
    message_id: &str,
    sender_mri: &str,
    sender_name: &str,
    quoted_html: &str,
    text: &str,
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
        body = from_markdown(text),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn forward_quote_keeps_lines() {
        let html = r#"<p>olha isso</p><blockquote itemtype="http://schema.skype.com/Forward"> <p>linha 1</p> <p>&nbsp;</p> <p>linha 2</p> </blockquote>"#;
        assert_eq!(to_plain(html), "olha isso\n> linha 1\n>\n> linha 2");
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
            "<pre class=\"language-rust\"><code>fn main() {\n  x &lt; 1;\n}</code></pre>"
        );
        let l = from_markdown("veja https://x.com/a?b=1&c=2. e [docs](https://d.io/x_y)");
        assert!(l.contains(r#"<a href="https://x.com/a?b=1&amp;c=2" "#), "{l}");
        assert!(l.contains(r#">https://x.com/a?b=1&amp;c=2</a>. e "#), "{l}");
        assert!(l.contains(r#"<a href="https://d.io/x_y" "#) && l.contains(">docs</a>"), "{l}");
        // and back
        assert_eq!(to_plain(&from_markdown("1. um\n2. dois\n---\n- x")), "1. um\n2. dois\n──────────\n• x");
    }

    #[test]
    fn emoji_mentions_code() {
        assert_eq!(
            to_plain(r#"<p><span itemtype="http://schema.skype.com/Mention" itemid="0">Ana</span> ok <img itemtype="http://schema.skype.com/Emoji" alt="😎" src="x"></p>"#),
            "@Ana ok 😎"
        );
        assert_eq!(to_plain(r#"<p><img alt="image" src="x"></p><p>olha</p>"#), "[image]\nolha");
        assert_eq!(
            to_plain(r#"tudo certo<img itemtype="http://schema.skype.com/Emoji" alt="thisisfine" src="x">"#),
            "tudo certo :thisisfine:"
        );
        assert_eq!(to_plain(r#"<p><img alt="imagem" src="x"></p>"#), "[image]");
        assert_eq!(to_plain(r#"<img alt="🙏" src="x">"#), "🙏");
        assert_eq!(to_plain("<p>veja:</p><pre>fn  main() {\n  x\n}</pre>"), "veja:\nfn  main() {\n  x\n}");
    }
}
