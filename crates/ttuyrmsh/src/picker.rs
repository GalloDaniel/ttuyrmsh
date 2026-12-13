//! The emoji picker under a selected message: every emoji, searchable.

use std::sync::OnceLock;

use ttuyrmsh_core::chatsvc::Message;
use ttuyrmsh_core::reactions::{emoji_for, key_for, same_emoji, QUICK};
use unicode_width::UnicodeWidthStr;

pub struct Entry {
    pub emoji: &'static str,
    pub name: &'static str,
    /// name and shortcodes, lowercase, for the search
    words: String,
}

/// The picker of one message: what was typed and which emoji is picked.
pub struct Picker {
    /// key (see `bubbles::key`) of the message
    pub msg: String,
    pub query: String,
    pub sel: usize,
}

impl Picker {
    pub fn new(msg: String) -> Self {
        Picker { msg, query: String::new(), sel: 0 }
    }

    /// Emoji whose name or shortcode has every typed word.
    pub fn matches(&self) -> Vec<&'static Entry> {
        let words: Vec<String> = self.query.to_lowercase().split_whitespace().map(str::to_string).collect();
        catalog().iter().filter(|e| words.iter().all(|w| e.words.contains(w.as_str()))).collect()
    }
}

/// Teams' quick six first, then every emoji in Unicode's order. Left out:
/// what terminals draw at other widths (flags, keycaps, joined sequences,
/// symbols that are text unless followed by U+FE0F) and emoji newer than
/// Unicode 15, which fonts (Windows' too) still draw as a box.
pub fn catalog() -> &'static [Entry] {
    static CATALOG: OnceLock<Vec<Entry>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let entry = |e: &'static emojis::Emoji| Entry {
            emoji: e.as_str(),
            name: e.name(),
            words: std::iter::once(e.name()).chain(e.shortcodes()).collect::<Vec<_>>().join(" ").to_lowercase(),
        };
        let quick: Vec<&'static emojis::Emoji> = QUICK.iter().filter_map(|(_, e)| emojis::get(e)).collect();
        let fits = |e: &&'static emojis::Emoji| {
            let s = e.as_str();
            e.group() != emojis::Group::Flags
                && !s.contains('\u{200d}')
                && !s.contains('\u{20e3}')
                && !s.contains('\u{fe0f}')
                && e.unicode_version() <= emojis::UnicodeVersion::new(15, 0)
                && UnicodeWidthStr::width(s) == 2
        };
        quick
            .iter()
            .copied()
            .chain(emojis::iter().filter(fits).filter(|e| !quick.iter().any(|q| q.as_str() == e.as_str())))
            .map(entry)
            .collect()
    })
}

/// The key to react to `m` with this emoji: the key of a reaction it
/// already has with the same emoji (so both count together), else Teams'.
pub fn key_on(m: &Message, e: &Entry) -> String {
    m.reactions()
        .into_iter()
        .find(|r| same_emoji(&emoji_for(&r.key), e.emoji))
        .map(|r| r.key)
        .unwrap_or_else(|| key_for(e.emoji, e.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search() {
        assert!(catalog().len() > 1000);
        assert_eq!(catalog()[0].emoji, "👍");
        let mut p = Picker::new(String::new());
        p.query = "crab".into();
        assert_eq!(p.matches().iter().map(|e| e.emoji).collect::<Vec<_>>(), ["🦀"]);
        p.query = "face  heart".into();
        assert!(p.matches().len() > 2);
        assert!(catalog().iter().all(|e| UnicodeWidthStr::width(e.emoji) == 2));
        assert!(!catalog().iter().any(|e| ["☺️", "🫫"].contains(&e.emoji)));
    }
}
