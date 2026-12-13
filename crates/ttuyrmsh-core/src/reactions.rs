//! Reaction keys <-> emoji.
//!
//! Teams stores reactions under keys of several shapes:
//! - classic names: `like`, `heart`, `laugh`, `surprised`, `sad`, `angry`
//! - Teams emoji names, maybe with a skin tone: `praying`, `yes-tone4`
//! - code points + name: `1f440_eyes`, `2705_whiteheavycheckmark`
//! - organization custom emoji: `<name>;<id>`

/// The quick-reaction set every Teams client understands.
pub const QUICK: [(&str, &str); 6] = [
    ("like", "👍"),
    ("heart", "❤️"),
    ("laugh", "😆"),
    ("surprised", "😮"),
    ("sad", "😢"),
    ("angry", "😠"),
];

/// Best effort emoji for a reaction key; unknown keys come back as `:key:`.
pub fn emoji_for(key: &str) -> String {
    // the organization's own emoji ("name;id"): the name, kept short
    if let Some((name, _)) = key.split_once(';') {
        let short: String = name.chars().take(12).collect();
        let cut = if short.len() < name.len() { "…" } else { "" };
        return format!(":{short}{cut}:");
    }
    if let Some((hex, _)) = key.split_once('_') {
        if !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            let s: Option<String> = hex
                .split('-')
                .map(|h| u32::from_str_radix(h, 16).ok().and_then(char::from_u32))
                .collect();
            if let Some(s) = s {
                return s;
            }
        }
    }
    let (base, tone) = match key.rsplit_once("-tone") {
        Some((b, t)) => (b, t.parse::<u32>().ok()),
        None => (key, None),
    };
    let e = match base {
        "like" | "yes" => "👍",
        "heart" => "❤️",
        "laugh" => "😆",
        "surprised" => "😮",
        "sad" => "😢",
        "angry" => "😠",
        "praying" | "pray" => "🙏",
        "think" => "🤔",
        "salute" => "🫡",
        "clappinghands" | "clap" => "👏",
        "handsinair" => "🙌",
        "peoplehugging" => "🫂",
        "handshake" => "🤝",
        "wizard" => "🧙",
        "meltingface" => "🫠",
        "peekingeye" => "🫣",
        "party" => "🥳",
        "fire" => "🔥",
        "eyes" => "👀",
        "rofl" => "🤣",
        "smile" => "🙂",
        "wink" => "😉",
        "cool" => "😎",
        "cry" => "😭",
        "muscle" => "💪",
        "ok" => "👌",
        "facepalm" => "🤦",
        "shrug" => "🤷",
        "rocket" => "🚀",
        "100" => "💯",
        "checkmark" | "check" => "✅",
        "swear" => "🤬",
        "smirk" => "😏",
        "upsidedownface" => "🙃",
        "loudlycrying" => "😭",
        "sweatgrinning" => "😅",
        "hearteyes" => "😍",
        "angryface" => "😠",
        _ => return format!(":{key}:"),
    };
    let mut s = e.to_string();
    // Teams tone1..tone5 -> Fitzpatrick modifiers U+1F3FB..U+1F3FF
    if let Some(t @ 1..=5) = tone {
        if let Some(c) = char::from_u32(0x1F3FA + t) {
            s.push(c);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(emoji_for("like"), "👍");
        assert_eq!(emoji_for("yes-tone4"), "👍🏾");
        assert_eq!(emoji_for("1f440_eyes"), "👀");
        assert_eq!(emoji_for("2705_whiteheavycheckmark"), "✅");
        assert_eq!(emoji_for("partyparrot;0-wus-d1-0123"), ":partyparrot:");
        assert_eq!(emoji_for("somethingnew"), ":somethingnew:");
    }
}
