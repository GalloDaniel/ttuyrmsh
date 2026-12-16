//! Teams' text palette: the font and highlight colors its color pickers
//! send, and how an inline style maps onto them.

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

/// A property's value in an inline style.
pub fn css<'a>(style: &'a str, prop: &str) -> Option<&'a str> {
    style.split(';').find_map(|d| {
        let (k, v) = d.split_once(':')?;
        (k.trim().eq_ignore_ascii_case(prop)).then(|| v.trim())
    })
}

/// 1 + the palette entry closest to a CSS color (`#rrggbb`, `rgb(r,g,b)`).
pub fn nearest(color: &str, palette: &[(&str, &str)]) -> Option<u8> {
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
