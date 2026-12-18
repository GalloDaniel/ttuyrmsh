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

/// Teams' own reaction names. The first name of an emoji is the one sent.
pub const NAMED: &[(&str, &str)] = &[
    ("like", "👍"),
    ("yes", "👍"),
    ("heart", "❤️"),
    ("laugh", "😆"),
    ("surprised", "😮"),
    ("sad", "😢"),
    ("angry", "😠"),
    ("praying", "🙏"),
    ("pray", "🙏"),
    ("think", "🤔"),
    ("salute", "🫡"),
    ("clappinghands", "👏"),
    ("clap", "👏"),
    ("handsinair", "🙌"),
    ("peoplehugging", "🫂"),
    ("handshake", "🤝"),
    ("wizard", "🧙"),
    ("meltingface", "🫠"),
    ("peekingeye", "🫣"),
    ("party", "🥳"),
    ("fire", "🔥"),
    ("eyes", "👀"),
    ("rofl", "🤣"),
    ("smile", "🙂"),
    ("wink", "😉"),
    ("cool", "😎"),
    ("cry", "😭"),
    ("muscle", "💪"),
    ("ok", "👌"),
    ("facepalm", "🤦"),
    ("shrug", "🤷"),
    ("rocket", "🚀"),
    ("100", "💯"),
    ("checkmark", "✅"),
    ("check", "✅"),
    ("swear", "🤬"),
    ("smirk", "😏"),
    ("upsidedownface", "🙃"),
    ("loudlycrying", "😭"),
    ("sweatgrinning", "😅"),
    ("hearteyes", "😍"),
    ("angryface", "😠"),
    ("ambulance", "🚑"),
    ("angel", "😇"),
    ("beer", "🍺"),
    ("bike", "🚲"),
    ("bitinglip", "🫦"),
    ("blankface", "😶"),
    ("bomb", "💣"),
    ("boxingglove", "🥊"),
    ("brokenheart", "💔"),
    ("bronzemedal", "🥉"),
    ("cactus", "🌵"),
    ("cakeslice", "🍰"),
    ("carpentrysaw", "🪚"),
    ("cat", "🐱"),
    ("champagne", "🍾"),
    ("cigarette", "🚬"),
    ("cockroach", "🪳"),
    ("coin", "🪙"),
    ("computer", "💻"),
    ("cookies", "🍪"),
    ("crossedfingers", "🤞"),
    ("devil", "😈"),
    ("disappointed", "😞"),
    ("disguisedface", "🥸"),
    ("dog", "🐶"),
    ("dottedlineface", "🫥"),
    ("drink", "🍹"),
    ("eightball", "🎱"),
    ("expressionless", "😑"),
    ("faceholdingbacktears", "🥹"),
    ("fearful", "😨"),
    ("fingerheart", "🫰"),
    ("fingerscrossed", "🤞"),
    ("fish", "🐟"),
    ("gift", "🎁"),
    ("giggle", "🤭"),
    ("goldmedal", "🥇"),
    ("guitar", "🎸"),
    ("hairpick", "🪮"),
    ("headphones", "🎧"),
    ("headstone", "🪦"),
    ("heartgreen", "💚"),
    ("hearthands", "🫶"),
    ("heartyellow", "💛"),
    ("highfive", "🙌"),
    ("house", "🏠"),
    ("hut", "🛖"),
    ("ill", "🤒"),
    ("island", "🏝️"),
    ("keycapdigitfive", "5️⃣"),
    ("keycapdigitfour", "4️⃣"),
    ("keycapdigitone", "1️⃣"),
    ("keycapdigitseven", "7️⃣"),
    ("keycapdigitsix", "6️⃣"),
    ("keycapdigitthree", "3️⃣"),
    ("keycapdigittwo", "2️⃣"),
    ("keycapdigitzero", "0️⃣"),
    ("kickscooter", "🛴"),
    ("launch", "🚀"),
    ("lion", "🦁"),
    ("lipssealed", "🤐"),
    ("lizard", "🦎"),
    ("magicwand", "🪄"),
    ("mousetrap", "🪤"),
    ("nerdy", "🤓"),
    ("oldkey", "🗝️"),
    ("orange", "🍊"),
    ("orangutanscratching", "🦧"),
    ("panda", "🐼"),
    ("penguin", "🐧"),
    ("pensive", "😔"),
    ("personcrown", "🫅"),
    ("pinchedfingers", "🤌"),
    ("pizzaslice", "🍕"),
    ("pointleftindex", "👈"),
    ("pointupindex", "☝️"),
    ("pregnantman", "🫃"),
    ("puke", "🤮"),
    ("pumpkin", "🎃"),
    ("punch", "👊"),
    ("rainbow", "🌈"),
    ("raisedfist", "✊"),
    ("recycle", "♻️"),
    ("redwine", "🍷"),
    ("reindeer", "🦌"),
    ("relieved", "😌"),
    ("rose", "🌹"),
    ("santa", "🎅"),
    ("screamingfear", "😱"),
    ("seedling", "🌱"),
    ("sewingneedle", "🪡"),
    ("shivering", "🥶"),
    ("silvermedal", "🥈"),
    ("skate", "🛹"),
    ("skull", "💀"),
    ("sleepingface", "😴"),
    ("sleepy", "😪"),
    ("smileeyes", "😊"),
    ("smilingfacewithtear", "🥲"),
    ("snowboarder", "🏂"),
    ("soccerball", "⚽"),
    ("sparkler", "🎇"),
    ("speechless", "😶"),
    ("spider", "🕷️"),
    ("stareyes", "🤩"),
    ("strawberry", "🍓"),
    ("sun", "☀️"),
    ("sweat", "😓"),
    ("target", "🎯"),
    ("telephonereceiver", "📞"),
    ("tennisball", "🎾"),
    ("tmi", "🤭"),
    ("toilet", "🚽"),
    ("tongueout", "😛"),
    ("twohearts", "💕"),
    ("umbrella", "☂️"),
    ("unamused", "😒"),
    ("unicornhead", "🦄"),
    ("vampire", "🧛"),
    ("veryconfused", "😕"),
    ("weary", "😩"),
    ("winktongueout", "😜"),
    ("wonder", "🤔"),
    ("worm", "🪱"),
    ("xmastree", "🎄"),
];

/// Names Teams was seen to send for reactions: only these are sent by name.
const SEND_AS: &[&str] = &[
    "ambulance", "angel", "angry", "angryface", "beer", "bike", "bitinglip", "blankface",
    "bomb", "boxingglove", "brokenheart", "bronzemedal", "cactus", "cakeslice", "carpentrysaw",
    "cat", "champagne", "cigarette", "clap", "clappinghands", "cockroach", "coin", "computer",
    "cookies", "cool", "crossedfingers", "cry", "devil", "disappointed", "disguisedface", "dog",
    "dottedlineface", "drink", "eightball", "expressionless", "faceholdingbacktears",
    "facepalm", "fearful", "fingerheart", "fingerscrossed", "fire", "fish", "gift", "giggle",
    "goldmedal", "guitar", "hairpick", "handshake", "handsinair", "headphones", "headstone",
    "heart", "hearteyes", "heartgreen", "hearthands", "heartyellow", "highfive", "house", "hut",
    "ill", "island", "keycapdigitfive", "keycapdigitfour", "keycapdigitone", "keycapdigitseven",
    "keycapdigitsix", "keycapdigitthree", "keycapdigittwo", "keycapdigitzero", "kickscooter",
    "laugh", "launch", "like", "lion", "lipssealed", "lizard", "loudlycrying", "magicwand",
    "meltingface", "mousetrap", "muscle", "nerdy", "ok", "oldkey", "orange",
    "orangutanscratching", "panda", "party", "peekingeye", "penguin", "pensive",
    "peoplehugging", "personcrown", "pinchedfingers", "pizzaslice", "pointleftindex",
    "pointupindex", "praying", "pregnantman", "puke", "pumpkin", "punch", "rainbow",
    "raisedfist", "recycle", "redwine", "reindeer", "relieved", "rofl", "rose", "sad", "salute",
    "santa", "screamingfear", "seedling", "sewingneedle", "shivering", "silvermedal", "skate",
    "skull", "sleepingface", "sleepy", "smile", "smileeyes", "smilingfacewithtear", "smirk",
    "snowboarder", "soccerball", "sparkler", "speechless", "spider", "stareyes", "strawberry",
    "sun", "surprised", "swear", "sweat", "sweatgrinning", "target", "telephonereceiver",
    "tennisball", "think", "tmi", "toilet", "tongueout", "twohearts", "umbrella", "unamused",
    "unicornhead", "upsidedownface", "vampire", "veryconfused", "weary", "wink",
    "winktongueout", "wizard", "wonder", "worm", "xmastree", "yes",
];

/// Code point keys seen in reactions, with Teams' own name part.
pub const KNOWN_KEYS: &[&str] = &[
    "1f0cf_playingcardblackjoker", "1f198_squaredsos", "1f199_buttonup", "1f234_agreement",
    "1f251_circledideographaccept", "1f300_cyclone", "1f301_foggy",
    "1f304_sunriseovermountains", "1f305_sunrise", "1f311_newmoonsymbol", "1f31f_glowingstar",
    "1f321_thermometer", "1f325_sunbehindlargecloud", "1f32d_hotdog", "1f32e_taco",
    "1f33d_earofmaize", "1f341_mapleleaf", "1f344_mushroom", "1f35d_spaghetti",
    "1f360_roastedsweetpotato", "1f365_fishcakewithswirldesign", "1f36b_chocolatebar",
    "1f372_potoffood", "1f37b_clinkingbeermugs", "1f37c_babybottle",
    "1f37d_forkandknifewithplate", "1f389_partypopper", "1f38a_confettiball",
    "1f38e_japanesedolls", "1f396_militarymedal", "1f3a3_fishingpoleandfish",
    "1f3ad_performingarts", "1f3b6_multiplemusicalnotes", "1f3d0_volleyball",
    "1f3d6_beachwithumbrella", "1f3d8_housebuildings", "1f3e1_housewithgarden",
    "1f3e2_officebuilding", "1f3ef_japanesecastle", "1f403_waterbuffalo", "1f406_leopard",
    "1f40f_ram", "1f410_goat", "1f413_rooster", "1f415_200d_1f9ba_servicedog",
    "1f423_hatchingchick", "1f426_bird", "1f429_poodle", "1f42f_tigerface", "1f437_pigface",
    "1f43a_wolfface", "1f43d_pignose", "1f43e_pawprints", "1f440_eyes", "1f441_eye",
    "1f446_backhandindexpointingup", "1f44a_oncomingfist", "1f44b_wavinghand",
    "1f450_openhands", "1f451_crown", "1f454_necktie", "1f455_tshirt", "1f457_dress",
    "1f45a_womansclothes", "1f45f_athleticshoe", "1f460_highheeledshoe",
    "1f468_200d_1f9b0_maleredhaired", "1f469_200d_1f9b2_femalebald", "1f479_japaneseogre",
    "1f47a_japanesegoblin", "1f47d_extraterrestrialalien", "1f47e_alienmonster",
    "1f485_nailpolish", "1f48a_pill", "1f49d_heartwithribbon", "1f4a1_electriclightbulb",
    "1f4a4_zzz", "1f4a5_collisionsymbol", "1f4a7_droplet", "1f4ab_dizzysymbol",
    "1f4af_hundredpointssymbol", "1f4b8_moneywithwings", "1f4c8_chartwithupwardstrend",
    "1f4ce_paperclip", "1f4d2_ledger", "1f4f4_mobilephoneoff", "1f4ff_prayerbeads",
    "1f504_refresh", "1f510_lockedwithkey", "1f512_locked", "1f51b_on", "1f51c_soon",
    "1f51d_topwithupwardsarrowabove", "1f51e_nooneundereighteensymbol", "1f52a_hocho",
    "1f52b_pistol", "1f535_largebluecircle", "1f53a_uppointingredtriangle", "1f54a_doveofpeace",
    "1f54c_mosque", "1f56f_candle", "1f570_mantelpiececlock", "1f58a_lowerleftballpointpen",
    "1f58b_lowerleftfountainpen", "1f5a5_desktopcomputer", "1f5e3_speakingheadinsilhouette",
    "1f5fb_mountfuji", "1f5fe_silhouetteofjapan", "1f5ff_moyai",
    "1f601_beamingfacewithsmilingeyes", "1f618_facethrowingakiss", "1f625_sadbutrelievedface",
    "1f626_frowningfacewithopenmouth", "1f62c_grimacingface", "1f635_dizzyface", "1f6a2_ship",
    "1f6a8_policecarsrevolvinglight", "1f6ab_noentrysign", "1f6ad_nosmokingsymbol",
    "1f6e0_hammerandwrench", "1f6e9_smallairplane", "1f6eb_airplanedeparture", "1f6f6_canoe",
    "1f6f8_flyingsaucer", "1f90f_pinchinghand", "1f910_zippermouthface", "1f911_moneymouthface",
    "1f917_huggingface", "1f918_signofthehorns", "1f919_callmehand", "1f920_facewithcowboyhat",
    "1f921_clownface", "1f922_nauseatedface", "1f924_droolingface", "1f925_lyingface",
    "1f926_personfacepalming", "1f927_sneezingface", "1f92a_zanyface", "1f92f_explodinghead",
    "1f932_palmsuptogether", "1f93f_divingmask", "1f943_tumblerglass", "1f95a_egg",
    "1f95b_milkglass", "1f962_chopsticks", "1f963_bowlwithspoon", "1f969_cutofmeat",
    "1f96c_leafygreen", "1f971_yawningface", "1f975_hotface", "1f97a_pleadingface",
    "1f985_eagle", "1f990_shrimp", "1f991_squid", "1f992_giraffeface", "1f993_zebraface",
    "1f999_llama", "1f99b_hippopotamus", "1f99c_parrot", "1f9b1_curlyhaired", "1f9b2_bald",
    "1f9b5_leg", "1f9b6_foot", "1f9b7_tooth", "1f9ba_safetyvest", "1f9c2_salt", "1f9ca_icecube",
    "1f9d0_facewithmonocle", "1f9d3_olderadult", "1f9e0_brain", "1f9e5_coat",
    "1f9e8_firecracker", "1f9f9_broom", "1fa72_briefs", "1fa93_axe",
    "203c_doubleexclamationmark", "231a_watch", "23f1_stopwatch", "2600_sunwithrays",
    "2620_skullandcrossbones", "2622_radioactivesign", "2639_frowningface", "264a_gemini",
    "264c_leo", "264f_scorpius", "2665_blackheartsuit", "2668_hotsprings", "2692_hammerandpick",
    "2693_anchor", "2694_crossedswords", "2699_gear", "26a0_warningsign",
    "26a1_highvoltagesign", "26ab_mediumblackcircle", "26fa_tent", "2705_whiteheavycheckmark",
    "270d_writinghand", "270f_pencil", "2712_blacknib", "2714_heavycheckmark",
    "2716_heavymultiplicationx", "271d_latincross", "2728_sparkles", "274c_crossmark",
    "2753_blackquestionmarkornament", "2757_heavyexclamationmarksymbol",
    "2b05_leftwardsblackarrow", "2b06_upwardsblackarrow", "303d_partalternationmark",
    "3297_congratulations",
];

/// Teams' emoticon catalog: `key, emoji, version, size, diverse (has skin
/// tones), name`, one per line; and each emoji's reaction keys, the one
/// Teams sends first. From rusty-teams (MIT, `assets/LICENSE-rusty-teams`).
pub(crate) const EMOTICONS: &str = include_str!("../assets/emoticons.tsv");
const EMOTIONS: &str = include_str!("../assets/emotions.tsv");

/// key -> (emoji, has skin tones), parsed on first use.
fn catalog() -> &'static std::collections::HashMap<&'static str, (&'static str, bool)> {
    static T: std::sync::OnceLock<std::collections::HashMap<&'static str, (&'static str, bool)>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        EMOTICONS
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                Some((*f.first()?, (*f.get(1)?, f.get(4) == Some(&"1"))))
            })
            .collect()
    })
}

/// Emoji (without U+FE0F) -> its reaction keys, the sent one first.
fn emotions() -> &'static std::collections::HashMap<String, Vec<&'static str>> {
    static T: std::sync::OnceLock<std::collections::HashMap<String, Vec<&'static str>>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        EMOTIONS
            .lines()
            .filter_map(|l| {
                let (glyph, keys) = l.split_once('\t')?;
                Some((glyph.replace('\u{fe0f}', ""), keys.split(' ').filter(|k| !k.is_empty()).collect()))
            })
            .collect()
    })
}

/// The picture of an organization's own emoji (`name;object id`), on
/// Teams' media service (`ams`: the session's, else a gateway any tenant
/// reaches); `None` for other keys and object ids that are not plain.
pub fn custom_picture(key: &str, ams: Option<&str>) -> Option<String> {
    let (name, id) = key.split_once(';')?;
    let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if name.is_empty() || !plain {
        return None;
    }
    let base = ams.filter(|a| a.starts_with("https://") && a.ends_with(".asyncgw.teams.microsoft.com")).unwrap_or("https://de-prod.asyncgw.teams.microsoft.com");
    Some(format!("{}/v1/objects/{id}/views/imgt2_anim", base.trim_end_matches('/')))
}

/// Every emoji Teams has a key for, with the key it sends: for turning
/// emoji typed in a message into Teams' own.
pub(crate) fn sent_keys() -> impl Iterator<Item = (&'static str, &'static str)> {
    EMOTIONS.lines().filter_map(|l| {
        let (glyph, keys) = l.split_once('\t')?;
        Some((keys.split(' ').next().filter(|k| !k.is_empty())?, glyph))
    })
}

/// Best effort emoji for a reaction key; unknown keys come back as `:key:`.
pub fn emoji_for(key: &str) -> String {
    // the organization's own emoji ("name;id"): the name, kept short
    if let Some((name, _)) = key.split_once(';') {
        let short: String = name.chars().take(12).collect();
        let cut = if short.len() < name.len() { "…" } else { "" };
        return format!(":{short}{cut}:");
    }
    if let Some(e) = code_points(key) {
        return e;
    }
    let (base, tone) = match key.rsplit_once("-tone") {
        Some((b, t)) => (b, t.parse::<u32>().ok()),
        None => (key, None),
    };
    let Some(e) = NAMED.iter().find(|(n, _)| *n == base).map(|(_, e)| *e).or_else(|| catalog().get(base).map(|(e, _)| *e)) else {
        return format!(":{key}:");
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

/// The emoji of a code point key: `1f440_eyes`, `1f415_200d_1f9ba_servicedog`
/// (groups of 4 to 6 hex digits, then the name).
pub fn code_points(key: &str) -> Option<String> {
    let mut out = String::new();
    for part in key.split(['_', '-']) {
        let hex = (4..=6).contains(&part.len()) && part.chars().all(|c| c.is_ascii_hexdigit());
        match hex.then(|| u32::from_str_radix(part, 16).ok().and_then(char::from_u32)).flatten() {
            Some(c) => out.push(c),
            None => break,
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The key to react with `emoji` (`name`: its name, "grinning face"):
/// a name Teams was seen to send, else a code point key seen in
/// reactions, else one made the same way (code points, then the name).
pub fn key_for(emoji: &str, name: &str) -> String {
    if let Some((k, _)) = NAMED.iter().find(|(k, e)| SEND_AS.contains(k) && same_emoji(e, emoji)) {
        return k.to_string();
    }
    // Teams' catalog: with a skin tone, `{key with tones}-tone{n}`
    let tone = emoji.chars().find(|c| ('\u{1f3fb}'..='\u{1f3ff}').contains(c)).map(|c| c as u32 - 0x1f3fa);
    let base: String = emoji.chars().filter(|c| *c != '\u{fe0f}' && !('\u{1f3fb}'..='\u{1f3ff}').contains(c)).collect();
    if let Some(keys) = emotions().get(&base) {
        let toned = tone.and_then(|t| keys.iter().find(|k| catalog().get(*k).is_some_and(|(_, d)| *d)).map(|k| format!("{k}-tone{t}")));
        if let Some(k) = toned.or_else(|| keys.first().map(|k| k.to_string())) {
            return k;
        }
    }
    if let Some(k) = KNOWN_KEYS.iter().find(|k| code_points(k).is_some_and(|e| same_emoji(&e, emoji))) {
        return k.to_string();
    }
    let hex: Vec<String> = emoji.chars().filter(|c| *c != '\u{fe0f}').map(|c| format!("{:x}", c as u32)).collect();
    let name: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    format!("{}_{name}", hex.join("_"))
}

/// Whether Teams knows this key: its catalog (a skin tone on one that has
/// them), the code point keys, the names it sends, or the quick ones.
pub fn is_teams_key(key: &str) -> bool {
    let (base, tone) = match key.rsplit_once("-tone") {
        Some((b, t)) if matches!(t, "1" | "2" | "3" | "4" | "5") => (b, true),
        _ => (key, false),
    };
    catalog().get(base).is_some_and(|(_, toned)| *toned || !tone)
        || (!tone && (KNOWN_KEYS.contains(&base) || SEND_AS.contains(&base) || QUICK.iter().any(|(k, _)| *k == base)))
}

/// The key to send for what someone asked for: an emoji, a key Teams knows,
/// or a common name ("eyes", "fire", "rocket"); nothing for a word Teams
/// would not show.
pub fn key_of(asked: &str) -> Option<String> {
    let asked = asked.trim();
    if asked.is_empty() {
        return None;
    }
    // newer emoji come as code points before the catalog has them
    if is_teams_key(asked) || code_points(asked).is_some() {
        return Some(asked.to_string());
    }
    let word = asked.trim_matches(':').to_ascii_lowercase();
    if let Some((_, emoji)) = NAMED.iter().find(|(k, _)| *k == word) {
        return Some(key_for(emoji, &word));
    }
    if word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return is_teams_key(&word).then_some(word);
    }
    Some(key_for(asked, ""))
}

/// Same emoji, whatever the presentation selector.
pub fn same_emoji(a: &str, b: &str) -> bool {
    a.replace('\u{fe0f}', "") == b.replace('\u{fe0f}', "")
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
        assert_eq!(emoji_for("checkmark"), "✅");
    }

    #[test]
    fn keys_back() {
        assert_eq!(key_for("👍", "thumbs up"), "like");
        assert_eq!(key_for("❤", "red heart"), "heart");
        assert_eq!(key_for("👀", "eyes"), "1f440_eyes");
        assert_eq!(key_for("🚀", "rocket"), "launch");
        assert_eq!(key_for("✅", "check mark button"), "2705_whiteheavycheckmark");
        assert_eq!(emoji_for("1f415_200d_1f9ba_servicedog"), "🐕\u{200d}🦺");
        assert_eq!(key_for("🦀", "crab"), "1f980_crab");
        assert_eq!(key_for("‼️", "double exclamation mark"), "203c_doubleexclamationmark");
        assert_eq!(emoji_for(&key_for("🦀", "crab")), "🦀");
    }

    #[test]
    fn only_keys_teams_knows() {
        // "eyes" is a name, not a key: Teams shows nothing for it
        assert!(!is_teams_key("eyes"));
        assert!(is_teams_key("1f440_eyes") && is_teams_key("like") && is_teams_key("heart") && is_teams_key("yes-tone4"));
        assert_eq!(key_of("eyes").as_deref(), Some("1f440_eyes"));
        assert_eq!(key_of(":eyes:").as_deref(), Some("1f440_eyes"));
        assert_eq!(key_of("👀").as_deref(), Some("1f440_eyes"));
        assert_eq!(key_of("like").as_deref(), Some("like"));
        assert_eq!(key_of("rocket").as_deref(), Some("launch"));
        assert_eq!(key_of("1fae9_facewithbagsundereyes").as_deref(), Some("1fae9_facewithbagsundereyes"));
        assert_eq!(key_of("nosuchthing"), None);
        assert_eq!(key_of(" "), None);
    }

    #[test]
    fn the_organizations_pictures() {
        assert_eq!(
            custom_picture("party;0-wus-d1-ab12", None).as_deref(),
            Some("https://de-prod.asyncgw.teams.microsoft.com/v1/objects/0-wus-d1-ab12/views/imgt2_anim")
        );
        assert!(custom_picture("party;0-wus-d1-ab12", Some("https://eu-prod.asyncgw.teams.microsoft.com")).unwrap().starts_with("https://eu-prod."));
        // never anywhere but Teams' media service
        assert!(custom_picture("party;0-wus-d1-ab12", Some("https://evil.example")).unwrap().starts_with("https://de-prod."));
        assert_eq!(custom_picture("like", None), None);
        assert_eq!(custom_picture("x;../evil", None), None);
    }

    #[test]
    fn the_whole_catalog() {
        // named keys no table of ours had
        assert_eq!(emoji_for("laughdog"), "😄");
        assert_eq!(emoji_for("salute"), "🫡");
        assert_eq!(key_for("🫡", "saluting face"), "salute");
        // a skin tone goes on the key that has tones
        assert_eq!(key_for("👍🏽", "thumbs up"), "yes-tone3");
        assert_eq!(emoji_for("yes-tone3"), "👍🏽");
        // the classic quick set still wins
        assert_eq!(key_for("😢", "crying face"), "sad");
        assert!(catalog().len() > 1500 && emotions().len() > 1500);
    }
}
