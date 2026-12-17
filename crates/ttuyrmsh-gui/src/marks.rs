//! Colors, sizes and indents between a message and the page. Messages have
//! them as inline styles, which the page does not allow (its CSP, and the
//! dark theme needs its own tones): there they are classes.
//!
//! `fc-1`… font color and `hl-1`… highlight (places in the palette),
//! `fs-small` and `fs-large`, `ind-1`… steps of 40 px.

use std::sync::OnceLock;

use ttuyrmsh_core::draft::{margin, MAX_INDENT};
use ttuyrmsh_core::html::attr;
use ttuyrmsh_core::palette::{css, span_colors, COLORS, HIGHLIGHTS};

/// Teams' sizes: (class, CSS); its medium is none.
const SIZES: [(&str, &str); 2] = [("fs-small", "small"), ("fs-large", "x-large")];
const BLOCKS: [&str; 6] = ["p", "div", "h1", "h2", "h3", "li"];

/// The classes a tag may have.
pub fn classes(tag: &str) -> Vec<&'static str> {
    static SPAN: OnceLock<Vec<String>> = OnceLock::new();
    static BLOCK: OnceLock<Vec<String>> = OnceLock::new();
    let all = if tag == "span" {
        SPAN.get_or_init(|| {
            let of = |k: &str, n: usize| (1..=n).map(|i| format!("{k}-{i}")).collect::<Vec<_>>();
            let sizes = SIZES.iter().map(|s| s.0.to_string()).collect();
            [of("fc", COLORS.len()), of("hl", HIGHLIGHTS.len()), sizes].concat()
        })
    } else {
        BLOCK.get_or_init(|| (1..=MAX_INDENT).map(|i| format!("ind-{i}")).collect())
    };
    all.iter().map(String::as_str).collect()
}

/// `allowed_classes` entries of the blocks that indent.
pub fn block_classes() -> impl Iterator<Item = (&'static str, std::collections::HashSet<&'static str>)> {
    BLOCKS.into_iter().map(|b| (b, classes(b).into_iter().collect()))
}

/// Each tag of `html` through `f` (what is between its brackets), which
/// may give other HTML in its place.
pub fn each_tag(html: &str, f: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        let Some(gt) = rest[lt..].find('>').map(|i| lt + i) else { break };
        out.push_str(&rest[..lt]);
        match f(&rest[lt + 1..gt]) {
            Some(html) => out.push_str(&html),
            None => out.push_str(&rest[lt..=gt]),
        }
        rest = &rest[gt + 1..];
    }
    out.push_str(rest);
    out
}

/// A received message's styles as classes (before it is sanitized).
pub fn to_classes(html: &str) -> String {
    if !html.contains("style") {
        return html.to_string();
    }
    each_tag(html, |tag| {
        let style = attr(tag, "style")?;
        let name = tag.split_whitespace().next()?;
        let mut on = Vec::new();
        if name == "span" && attr(tag, "class").is_none() && attr(tag, "itemtype").is_none() {
            let (fg, hl) = span_colors(style);
            if fg > 0 {
                on.push(format!("fc-{fg}"));
            }
            if hl > 0 {
                on.push(format!("hl-{hl}"));
            }
            if let Some((class, _)) = css(style, "font-size").and_then(|s| SIZES.iter().find(|z| z.1 == s)) {
                on.push(class.to_string());
            }
        } else if BLOCKS.contains(&name) && margin(tag) > 0 {
            on.push(format!("ind-{}", margin(tag)));
        }
        (!on.is_empty()).then(|| format!(r#"<{name} class="{}"{}>"#, on.join(" "), &tag[name.len()..]))
    })
}

/// The composer's classes as Teams writes the styles (after it is
/// sanitized: its tags have no other attribute).
pub fn to_styles(html: &str) -> String {
    each_tag(html, |tag| {
        let name = tag.split_whitespace().next()?;
        if name != "span" && !BLOCKS.contains(&name) {
            return None;
        }
        let css: Vec<String> = attr(tag, "class")?
            .split_whitespace()
            .filter_map(|c| {
                if let Some(size) = SIZES.iter().find(|s| s.0 == c) {
                    return Some(format!("font-size:{}", size.1));
                }
                let (kind, n) = c.split_once('-')?;
                let n: usize = n.parse().ok().filter(|&n| n > 0)?;
                match kind {
                    "fc" => Some(format!("color:{}", COLORS.get(n - 1)?.1)),
                    "hl" => Some(format!("background-color:{}", HIGHLIGHTS.get(n - 1)?.1)),
                    "ind" => Some(format!("margin-left:{}px", 40 * n)),
                    _ => None,
                }
            })
            .collect();
        Some(if css.is_empty() { format!("<{name}>") } else { format!(r#"<{name} style="{}">"#, css.join("; ")) })
    })
}

#[cfg(test)]
mod tests {
    use crate::{live::outgoing, sanitize};

    #[test]
    fn there_and_back() {
        let page = r#"<h2 class="ind-2">t</h2><p><span class="fc-1 hl-3 fs-large">a</span> <span class="fs-small">b</span></p><hr><table><tbody><tr><td>1</td><td>x<br>y</td></tr></tbody></table>"#;
        let sent = outgoing(page);
        assert_eq!(sent, r##"<h2 style="margin-left:80px">t</h2><p><span style="color:#B6424C; background-color:#FDD472; font-size:x-large">a</span> <span style="font-size:small">b</span></p><hr><table><tbody><tr><td>1</td><td>x<br>y</td></tr></tbody></table>"##);
        assert_eq!(sanitize(&sent), page);
        assert_eq!(outgoing(r#"<div class="ind-1">a</div><div>b</div>"#), r#"<p style="margin-left:40px">a</p><p>b</p>"#);
    }

    #[test]
    fn nothing_else_gets_in() {
        // black is the theme's; other colors go to the palette's closest
        assert_eq!(sanitize(r##"<span style="color:#000000; position:fixed">a</span><span style="color:#FF0000">b</span>"##), r#"<span>a</span><span class="fc-1">b</span>"#);
        assert_eq!(outgoing(r#"<p class="x ind-9" style="position:fixed">a</p><span class="menu fc-0">b</span>"#), "<p>a</p><span>b</span>");
        assert_eq!(outgoing("<p>a &lt;span class=\"fc-1\"&gt;</p>"), "<p>a &lt;span class=\"fc-1\"&gt;</p>");
    }
}
