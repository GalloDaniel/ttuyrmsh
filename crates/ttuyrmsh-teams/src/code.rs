//! Code blocks as Teams' own editor writes them: a marker paragraph, then
//! `<pre class="language-x">` with its colors already in the message, as
//! spans of five classes (`hljs-keyword`, `-string`, `-function`,
//! `-comment`, `-default`): whoever reads does not color, so who sends
//! must. What falls in which class was read off received messages: keys of
//! JSON and YAML are functions, as are constants; numbers stay plain.

use std::borrow::Cow;
use std::ops::Range;

use crate::html::{attr, decode_entities, escape};

/// The languages offered: (Teams' id, its name).
pub const LANGS: &[(&str, &str)] = &[
    ("plaintext", "Plain text"),
    ("bash", "Bash"),
    ("c", "C"),
    ("cpp", "C++"),
    ("csharp", "C#"),
    ("css", "CSS"),
    ("dart", "Dart"),
    ("go", "Go"),
    ("html", "HTML"),
    ("java", "Java"),
    ("javascript", "JavaScript"),
    ("json", "JSON"),
    ("jsx", "JSX"),
    ("kotlin", "Kotlin"),
    ("markdown", "Markdown"),
    ("php", "PHP"),
    ("python", "Python"),
    ("ruby", "Ruby"),
    ("rust", "Rust"),
    ("scss", "SCSS"),
    ("shell", "Shell"),
    ("sql", "SQL"),
    ("swift", "Swift"),
    ("typescript", "TypeScript"),
    ("xml", "XML"),
    ("yaml", "YAML"),
];

/// The classes the colors come in.
pub const CLASSES: [&str; 5] = ["hljs-keyword", "hljs-string", "hljs-function", "hljs-comment", "hljs-default"];
const KEYWORD: &str = CLASSES[0];
const STRING: &str = CLASSES[1];
const FUNCTION: &str = CLASSES[2];
const COMMENT: &str = CLASSES[3];

/// Teams' id for a language as people write it after ```.
pub fn lang_id(name: &str) -> Option<&'static str> {
    let n = name.trim().to_ascii_lowercase();
    let n = match n.as_str() {
        "sh" | "zsh" | "console" => "bash",
        "h" => "c",
        "c++" | "cc" | "hpp" => "cpp",
        "cs" | "c#" => "csharp",
        "golang" => "go",
        "js" | "node" => "javascript",
        "ts" | "tsx" => "typescript",
        "kt" => "kotlin",
        "md" => "markdown",
        "py" => "python",
        "rb" => "ruby",
        "rs" => "rust",
        "yml" => "yaml",
        "text" | "txt" | "plain" => "plaintext",
        other => other,
    };
    LANGS.iter().map(|l| l.0).find(|id| *id == n)
}

// ---- in a message -----------------------------------------------------------------

const MARKER: &str = "http://schema.skype.com/CodeBlockEditor";

/// The HTML without the empty paragraphs Teams' editor leaves before its
/// code blocks (they would show as blank lines).
pub fn without_markers(html: &str) -> Cow<'_, str> {
    if !html.contains(MARKER) {
        return Cow::Borrowed(html);
    }
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(MARKER) {
        let (Some(open), Some(end)) = (rest[..at].rfind("<p"), rest[at..].find("</p>")) else { break };
        out.push_str(&rest[..open]);
        rest = &rest[at + end + 4..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The HTML with plain spaces in its code blocks, where Teams writes
/// no-break ones: copied as they are, they break the code.
pub fn plain_spaces(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<pre") {
        let end = rest[start..].find("</pre>").map_or(rest.len(), |i| start + i);
        out.push_str(&rest[..start]);
        out.push_str(&rest[start..end].replace("&nbsp;", " ").replace('\u{a0}', " "));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The message's HTML with its code blocks as Teams' editor sends them:
/// the marker, the language (plain text when none is said) and the colors.
pub fn finish(html: &str) -> String {
    if !html.contains("<pre") {
        return html.to_string();
    }
    let html = without_markers(html);
    let mut out = String::with_capacity(html.len() * 2);
    let mut rest: &str = &html;
    let mut n = 0;
    while let Some(start) = rest.find("<pre") {
        let Some(open_end) = rest[start..].find('>').map(|i| start + i + 1) else { break };
        let Some(close) = rest[open_end..].find("</pre>").map(|i| open_end + i) else { break };
        let said = attr(&rest[start + 1..open_end - 1], "class").and_then(language).or_else(|| {
            // Markdown's renderers put it on the <code>
            let inner = &rest[open_end..close];
            let code = inner.strip_prefix("<code")?;
            attr(&code[..code.find('>')?], "class").and_then(language)
        });
        let lang = said.and_then(lang_id).unwrap_or("plaintext");
        let text = plain(&rest[open_end..close]);
        let id = block_id(&text, n);
        n += 1;
        out.push_str(&rest[..start]);
        out.push_str(&format!(r#"<p itemtype="{MARKER}" id="{id}">&nbsp;</p><pre class="language-{lang}" itemid="{id}"><code>{}</code></pre>"#, colored(lang, &text)));
        rest = &rest[close + "</pre>".len()..];
    }
    out.push_str(rest);
    out
}

/// "language-x" among a class attribute's names ("language-was-…" is how
/// it was picked).
fn language(class: &str) -> Option<&str> {
    class.split_whitespace().filter_map(|c| c.strip_prefix("language-")).find(|l| !l.starts_with("was-"))
}

/// A block's text: its line breaks, no tags, plain spaces.
pub fn plain(inner: &str) -> String {
    let mut out = String::new();
    let mut rest = inner;
    while let Some(lt) = rest.find('<') {
        out.push_str(&decode_entities(&rest[..lt]));
        let Some(gt) = rest[lt..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim_end_matches('/').trim().to_ascii_lowercase();
        if matches!(tag.as_str(), "br" | "/p" | "/div") || tag.starts_with("br ") {
            out.push('\n');
        }
        rest = &rest[lt + gt + 1..];
    }
    out.push_str(&decode_entities(rest));
    let out = out.replace('\u{a0}', " ").replace('\r', "");
    out.trim_end_matches('\n').to_string()
}

/// An id for a block, like the editor's (its content's, so the same
/// message always makes the same HTML).
fn block_id(text: &str, n: usize) -> String {
    use sha2::{Digest, Sha256};
    let h: String = Sha256::digest(format!("{n}\n{text}").as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("codeBlockEditor-{}-{}-4{}-a{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

fn colored(lang: &str, text: &str) -> String {
    let code = |s: &str| escape(s).replace(' ', "&nbsp;").replace('\n', "<br>");
    let mut out = String::new();
    let mut at = 0;
    for (r, class) in colors(lang, text) {
        out.push_str(&code(&text[at..r.start]));
        // a span ends with its line
        for (i, line) in text[r.clone()].split('\n').enumerate() {
            if i > 0 {
                out.push_str("<br>");
            }
            if !line.is_empty() {
                out.push_str(&format!(r#"<span class="{class}">{}</span>"#, code(line)));
            }
        }
        at = r.end;
    }
    out.push_str(&code(&text[at..]));
    out
}

// ---- the colors ---------------------------------------------------------------------

pub type Colors = Vec<(Range<usize>, &'static str)>;

/// What stands out in `text`, in order: byte ranges and their class.
pub fn colors(lang: &str, text: &str) -> Colors {
    match lang {
        "plaintext" => Vec::new(),
        "json" => json(text),
        "yaml" => yaml(text),
        "html" | "xml" => markup(text),
        "css" | "scss" => css(text),
        "markdown" => markdown(text),
        _ => program(&Rules::of(lang), text),
    }
}

struct Rules {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static str,
    /// quotes whose strings go on over lines
    long: &'static str,
    keywords: &'static str,
    /// what comes before a name being defined
    defines: &'static [&'static str],
    /// names of commands, without "("
    commands: &'static str,
    any_case: bool,
    /// capitalized names are types and constants
    types: bool,
}

const C_LIKE: Rules = Rules { line: &["//"], block: Some(("/*", "*/")), quotes: "\"'", long: "", keywords: "", defines: &[], commands: "", any_case: false, types: true };
const JS: &str = "async await break case catch class const continue debugger default delete do else export extends false finally for from function get if import in instanceof let new null of return set static super switch this throw true try typeof undefined var void while with yield";

impl Rules {
    fn of(lang: &str) -> Rules {
        match lang {
            "bash" | "shell" => Rules {
                line: &["#"], block: None, quotes: "\"'", long: "\"'", types: false, defines: &["function"],
                keywords: "case do done elif else esac fi for function if in local return select then until while",
                commands: "alias awk cat cd chmod chown cp curl docker echo eval exec exit export find git grep head kill kubectl ls mkdir mv printf ps pwd read rm sed set sort source ssh sudo tail tar tee test touch trap unset wget xargs",
                ..C_LIKE
            },
            "sql" => Rules {
                line: &["--"], quotes: "'\"`", long: "'", any_case: true, types: false,
                keywords: "add all alter and any as asc begin between by case cascade check column commit constraint create cross default delete desc distinct drop else end except exists explain false for foreign from full function group having if ilike in index inner insert intersect interval into is join key lateral left like limit materialized not null offset on or order outer over partition primary references returning right rollback select set table then to transaction trigger true truncate union unique update using values view when where with",
                ..C_LIKE
            },
            "ruby" => Rules {
                line: &["#"], block: None, quotes: "\"'`", long: "\"'`", defines: &["def"],
                keywords: "alias and attr_accessor attr_reader attr_writer begin break case class def defined? do else elsif end ensure extend false for if in include module next nil not or private protected public raise redo require require_relative rescue retry return self super then true undef unless until when while yield",
                ..C_LIKE
            },
            "python" => Rules {
                line: &["#"], block: None, types: false, defines: &["def", "class"],
                keywords: "False None True and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return self try while with yield",
                ..C_LIKE
            },
            "rust" => Rules {
                defines: &["fn"], long: "\"",
                keywords: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize",
                ..C_LIKE
            },
            "go" => Rules {
                quotes: "\"'`", long: "`", defines: &["func"],
                keywords: "bool break byte case chan const continue default defer else error fallthrough false float32 float64 for func go goto if import int int32 int64 interface map nil package range return rune select string struct switch true type uint var",
                ..C_LIKE
            },
            "javascript" | "jsx" => Rules { quotes: "\"'`", long: "`", defines: &["function"], keywords: JS, ..C_LIKE },
            "typescript" => Rules {
                quotes: "\"'`", long: "`", defines: &["function"],
                keywords: "abstract any as async await boolean break case catch class const continue declare default delete do else enum export extends false finally for from function get if implements import in infer instanceof interface is keyof let namespace never new null number object of private protected public readonly return satisfies set static string super switch this throw true try type typeof undefined unknown var void while yield",
                ..C_LIKE
            },
            "php" => Rules {
                line: &["//", "#"], long: "\"'", defines: &["function"],
                keywords: "abstract array as break case catch class const continue default do echo else elseif extends false final finally fn for foreach function global if implements include instanceof interface isset match namespace new null private protected public readonly require require_once return self static string switch this throw trait true try unset use var void while yield",
                ..C_LIKE
            },
            "java" | "kotlin" | "dart" => Rules {
                defines: &["fun"],
                keywords: "abstract as assert async await boolean break by byte case catch char class companion const continue data default do double dynamic else enum extends false final finally float for fun get if implements import in instanceof int interface is late lateinit long mixin native new null object open override package private protected public required return sealed set short static super suspend switch synchronized this throw throws true try typealias val var void volatile when while with yield",
                ..C_LIKE
            },
            "csharp" => Rules {
                keywords: "abstract as async await base bool break byte case catch char class const continue decimal default delegate do double else enum event explicit extern false finally float for foreach get if implicit in int interface internal is lock long namespace new null object operator out override params private protected public readonly record ref return sealed set short static string struct switch this throw true try typeof uint using var virtual void when where while yield",
                ..C_LIKE
            },
            "swift" => Rules {
                defines: &["func"], quotes: "\"",
                keywords: "as associatedtype async await break case catch class continue default defer deinit do else enum extension false fileprivate final for func guard if import in init inout internal is lazy let mutating nil open operator override private protocol public repeat return self Self static struct subscript super switch throw throws true try typealias var weak where while",
                ..C_LIKE
            },
            _ => Rules {
                keywords: "auto bool break case catch char class const constexpr continue default define delete do double else endif enum extern false float for friend if ifdef ifndef include inline int long namespace new nullptr operator override private protected public register return short signed sizeof static struct switch template this throw true try typedef typename union unsigned using virtual void volatile while NULL",
                ..C_LIKE
            },
        }
    }
}

fn has(words: &str, w: &str) -> bool {
    words.split(' ').any(|k| k == w)
}

/// Where the string opened at `i` ends (past its quote); None when it is
/// not a string: never closed, or not on its line.
fn string_end(text: &str, i: usize, long: bool) -> Option<usize> {
    let quote = text[i..].chars().next()?;
    let mut escaped = false;
    for (j, c) in text[i + quote.len_utf8()..].char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '\n' if !long => return None,
            c if c == quote => return Some(i + quote.len_utf8() + j + c.len_utf8()),
            _ => {}
        }
    }
    None
}

fn line_end(text: &str, i: usize) -> usize {
    text[i..].find('\n').map_or(text.len(), |n| i + n)
}

fn word_end(text: &str, i: usize) -> usize {
    text[i..].find(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(text.len(), |n| i + n)
}

fn program(rules: &Rules, text: &str) -> Colors {
    let mut out: Colors = Vec::new();
    let (mut i, mut before, mut defining) = (0, '\n', false);
    while let Some(c) = text[i..].chars().next() {
        let rest = &text[i..];
        let next = i + c.len_utf8();
        let mut take = |end: usize, class: &'static str| {
            out.push((i..end, class));
            end
        };
        let end = if rules.line.iter().any(|l| rest.starts_with(l)) && (c != '#' || before.is_whitespace()) {
            take(line_end(text, i), COMMENT)
        } else if let Some((_, close)) = rules.block.filter(|(open, _)| rest.starts_with(open)) {
            take(rest[2..].find(close).map_or(text.len(), |n| i + 2 + n + close.len()), COMMENT)
        } else if let Some(triple) = ["\"\"\"", "'''"].into_iter().find(|t| rest.starts_with(t)) {
            take(rest[3..].find(triple).map_or(text.len(), |n| i + n + 6), STRING)
        } else if rules.quotes.contains(c) {
            // Rust's 'a and an apostrophe open nothing
            match string_end(text, i, rules.long.contains(c)).filter(|&e| c != '\'' || rules.defines != ["fn"] || text[i..e].chars().count() <= 4 || rest[1..].starts_with('\\')) {
                Some(e) => take(e, STRING),
                None => next,
            }
        } else if c == ':' && rules.defines == ["def"] && before != ':' && !before.is_alphanumeric() && rest[1..].starts_with(|c: char| c.is_alphabetic() || c == '_') {
            take(word_end(text, next), STRING) // :symbol
        } else if c.is_alphanumeric() || c == '_' {
            let mut e = word_end(text, i);
            if text[e..].starts_with('?') && has(rules.keywords, &text[i..e + 1]) {
                e += 1;
            }
            let w = &text[i..e];
            let low = w.to_ascii_lowercase();
            let member = matches!(before, '.' | '$' | '@' | '-' | '/');
            let keyword = !member && has(rules.keywords, if rules.any_case { &low } else { w });
            let call = text[e..].starts_with('(');
            let command = !member && has(rules.commands, w) && text[e..].chars().next().is_none_or(char::is_whitespace);
            if keyword {
                take(e, KEYWORD);
            } else if !c.is_ascii_digit() && (defining || call || command || (rules.types && c.is_uppercase())) {
                take(e, FUNCTION);
            }
            defining = keyword && rules.defines.contains(&w);
            e
        } else {
            next
        };
        before = text[..end].chars().next_back().unwrap_or('\n');
        i = end;
    }
    out
}

fn json(text: &str) -> Colors {
    let mut out: Colors = Vec::new();
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let mut end = i + c.len_utf8();
        if text[i..].starts_with("//") {
            end = line_end(text, i);
            out.push((i..end, COMMENT));
        } else if c == '"' {
            if let Some(e) = string_end(text, i, false) {
                end = e;
                out.push((i..e, if text[e..].trim_start().starts_with(':') { FUNCTION } else { STRING }));
            }
        } else if c.is_alphabetic() {
            end = word_end(text, i);
            if matches!(&text[i..end], "true" | "false" | "null") {
                out.push((i..end, KEYWORD));
            }
        }
        i = end;
    }
    out
}

/// Lines of `text` with where each starts.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split('\n').scan(0, |at, l| {
        let start = *at;
        *at += l.len() + 1;
        Some((start, l))
    })
}

fn yaml(text: &str) -> Colors {
    let mut out: Colors = Vec::new();
    for (start, line) in lines(text) {
        // a comment: "#" first or after a space, outside quotes
        let (mut quote, mut before, mut end) = (None, ' ', line.len());
        for (i, c) in line.char_indices() {
            match quote {
                Some(q) => {
                    if c == q {
                        quote = None;
                    }
                }
                None if (c == '"' || c == '\'') && !before.is_alphanumeric() => quote = Some(c),
                None if c == '#' && before.is_whitespace() => {
                    end = i;
                    break;
                }
                None => {}
            }
            before = c;
        }
        let body = line[..end].trim_end();
        let mut at = body.len() - body.trim_start().len();
        while body[at..].starts_with("- ") {
            at += 2;
            at += body[at..].len() - body[at..].trim_start().len();
        }
        // "key:" ends the line or has a space after it
        // a quoted key or value keeps its own ":"
        let past = if body[at..].starts_with(['"', '\'']) { string_end(body, at, false).map_or(0, |e| e - at) } else { 0 };
        let colon = body[at + past..].match_indices(':').map(|(i, _)| at + past + i).find(|&i| body[i + 1..].is_empty() || body[i + 1..].starts_with(' '));
        if let Some(k) = colon.filter(|&k| k > at && !body[at..].starts_with(['{', '['])) {
            out.push((start + at..start + k, FUNCTION));
            at = k + 1;
            at += body[at..].len() - body[at..].trim_start().len();
        }
        let value = &body[at..];
        if matches!(value, "true" | "false" | "null" | "~") {
            out.push((start + at..start + body.len(), KEYWORD));
        } else if !value.is_empty() && value != "---" && value != "-" && value.parse::<f64>().is_err() {
            out.push((start + at..start + body.len(), STRING));
        }
        if end < line.len() {
            out.push((start + end..start + line.len(), COMMENT));
        }
    }
    out
}

fn markup(text: &str) -> Colors {
    let mut out: Colors = Vec::new();
    let mut i = 0;
    while let Some(lt) = text[i..].find('<').map(|n| i + n) {
        if text[lt..].starts_with("<!--") {
            i = text[lt..].find("-->").map_or(text.len(), |n| lt + n + 3);
            out.push((lt..i, COMMENT));
            continue;
        }
        let name = |c: char| c.is_alphanumeric() || "_-:.".contains(c);
        let start = lt + 1 + text[lt + 1..].find(|c| !"/!?".contains(c)).unwrap_or(0);
        let end = text[start..].find(|c| !name(c)).map_or(text.len(), |n| start + n);
        i = end.max(lt + 1);
        if end == start {
            continue;
        }
        out.push((start..end, KEYWORD));
        // its attributes
        while let Some(c) = text[i..].chars().next().filter(|&c| c != '>') {
            let mut e = i + c.len_utf8();
            if c == '"' || c == '\'' {
                if let Some(s) = string_end(text, i, true) {
                    e = s;
                    out.push((i..e, STRING));
                }
            } else if name(c) {
                e = text[i..].find(|c| !name(c)).map_or(text.len(), |n| i + n);
                out.push((i..e, FUNCTION));
            }
            i = e;
        }
    }
    out
}

fn css(text: &str) -> Colors {
    let mut out: Colors = Vec::new();
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let name = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
        let mut end = i + c.len_utf8();
        if text[i..].starts_with("/*") {
            end = text[i + 2..].find("*/").map_or(text.len(), |n| i + n + 4);
            out.push((i..end, COMMENT));
        } else if text[i..].starts_with("//") && !text[..i].ends_with(':') {
            end = line_end(text, i);
            out.push((i..end, COMMENT));
        } else if c == '"' || c == '\'' {
            if let Some(e) = string_end(text, i, false) {
                end = e;
                out.push((i..e, STRING));
            }
        } else if name(c) || "@.#$".contains(c) {
            end = text[end..].find(|c| !name(c)).map_or(text.len(), |n| end + n);
            let after = text[end..].trim_start();
            // a property, or a selector: "a:hover {" has its brace first
            let stop = after.find([';', '{', '}', '\n']).map(|n| after.as_bytes()[n]);
            if c == '@' {
                out.push((i..end, KEYWORD));
            } else if c == '$' || (after.starts_with(':') && stop != Some(b'{')) || stop == Some(b'{') {
                out.push((i..end, FUNCTION));
            }
        }
        i = end;
    }
    out
}

fn markdown(text: &str) -> Colors {
    let mut out: Colors = Vec::new();
    let mut fenced = false;
    for (start, line) in lines(text) {
        let fence = line.trim_start().starts_with("```");
        if fence || fenced {
            out.push((start..start + line.len(), STRING));
            fenced ^= fence;
        } else if line.starts_with('#') {
            out.push((start..start + line.len(), KEYWORD));
        } else if line.starts_with('>') {
            out.push((start..start + line.len(), COMMENT));
        } else {
            let mut i = 0;
            while let Some(a) = line[i..].find('`').map(|n| i + n) {
                let Some(b) = line[a + 1..].find('`').map(|n| a + n + 2) else { break };
                out.push((start + a..start + b, STRING));
                i = b;
            }
        }
    }
    out.retain(|(r, _)| !r.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colored parts, as "k:word".
    fn seen(lang: &str, text: &str) -> Vec<String> {
        colors(lang, text).into_iter().map(|(r, c)| format!("{}:{}", &c[5..6], &text[r])).collect()
    }

    #[test]
    fn colors_as_teams() {
        assert_eq!(seen("yaml", "nome: teste 1\nn: 3 # três\n- \"a: b\"\nok: true\nurl: http://x"), ["f:nome", "s:teste 1", "f:n", "c:# três", "s:\"a: b\"", "f:ok", "k:true", "f:url", "s:http://x"]);
        assert_eq!(seen("json", r#"{"a": "b\"c", "n": [1, null]}"#), ["f:\"a\"", r#"s:"b\"c""#, "f:\"n\"", "k:null"]);
        assert_eq!(seen("ruby", "def soma(a) # dois\n  User.find(:id, \"x#{a}\")\nend"), ["k:def", "f:soma", "c:# dois", "f:User", "f:find", "s::id", "s:\"x#{a}\"", "k:end"]);
        assert_eq!(seen("sql", "SELECT count(*) from t where n = 'it' -- fim"), ["k:SELECT", "f:count", "k:from", "k:where", "s:'it'", "c:-- fim"]);
        assert_eq!(seen("rust", "fn f<'a>(x: &'a str) { 'é'; /* oi */ }"), ["k:fn", "f:f", "k:str", "s:'é'", "c:/* oi */"]);
        assert_eq!(seen("python", "def f():\n  \"\"\"doc\n  é\"\"\"\n  return None"), ["k:def", "f:f", "s:\"\"\"doc\n  é\"\"\"", "k:return", "k:None"]);
        assert_eq!(seen("bash", "cd /tmp && echo \"oi\" # sim\nif x; then y#z; fi"), ["f:cd", "f:echo", "s:\"oi\"", "c:# sim", "k:if", "k:then", "k:fi"]);
        assert_eq!(seen("html", "<!-- a --><a href=\"x\">if</a>"), ["c:<!-- a -->", "k:a", "f:href", "s:\"x\"", "k:a"]);
        assert_eq!(seen("css", ".a:hover { color: red; }"), ["f:.a", "f:hover", "f:color"]);
        assert!(seen("plaintext", "if (x) return \"a\"").is_empty());
    }

    /// In order, never over each other, on char borders, for anything.
    #[test]
    fn colors_of_anything() {
        let bits = ["\"", "'", "`", "/*", "*/", "//", "#", "é", "🙂", " ", "\n", "<", ">", "<!--", "a", ":", "- ", "\\", "\"\"\"", "{", "}", "@", "$", "def ", "defined?", "---", "("];
        let mut x = 7u32;
        for round in 0..3000 {
            let mut text = String::new();
            for _ in 0..round % 14 {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                text.push_str(bits[(x >> 16) as usize % bits.len()]);
            }
            for (lang, _) in LANGS {
                let mut at = 0;
                for (r, _) in colors(lang, &text) {
                    assert!(r.start >= at && r.end > r.start && text.get(r.clone()).is_some(), "{lang} {text:?} {r:?}");
                    at = r.end;
                }
            }
        }
    }

    #[test]
    fn blocks_as_the_editor_sends_them() {
        let h = finish("<p>a</p><pre class=\"language-yaml\">x: teste 1\n\n&lt;b&gt;<br></pre><p><code>c</code></p>");
        let id = attr(&h[h.find("<pre").unwrap()..], "itemid").unwrap().to_string();
        assert_eq!(h, format!(
            r#"<p>a</p><p itemtype="http://schema.skype.com/CodeBlockEditor" id="{id}">&nbsp;</p><pre class="language-yaml" itemid="{id}"><code><span class="hljs-function">x</span>:&nbsp;<span class="hljs-string">teste&nbsp;1</span><br><br><span class="hljs-string">&lt;b&gt;</span></code></pre><p><code>c</code></p>"#
        ));
        // again, the same; and what shows has no blank line before it
        assert_eq!(finish(&h), h);
        assert!(without_markers(&h).starts_with("<p>a</p><pre"));
        assert_eq!(plain_spaces("<p>a&nbsp;b</p><pre>a&nbsp;b</pre>&nbsp;"), "<p>a&nbsp;b</p><pre>a b</pre>&nbsp;");
        assert_eq!(finish("<p>só texto</p>"), "<p>só texto</p>");
        assert!(finish("<pre><code class=\"language-rb\">x</code></pre>").contains("<pre class=\"language-ruby\""));
        assert!(finish("<pre class=\"language-json language-was-auto-selected\">1</pre>").contains("\"language-json\""));
        assert!(finish("<pre class=\"language-cobol\">x</pre>").contains("\"language-plaintext\""));
    }
}
