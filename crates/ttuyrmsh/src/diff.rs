//! Word-level diff between two versions of a message, for the edit history.

/// One version in a message's history: when (as a label), and its
/// changes from the version before (the first is all `Same`).
pub type Entry = (String, Vec<(Kind, String)>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Same,
    Removed,
    Added,
}

/// Above this many token pairs the texts are shown as one removal and one
/// addition: a chat message never gets near it, and it bounds memory.
const MAX_CELLS: usize = 1_000_000;

/// Words and the spaces between them, each its own token, so the result
/// joins back into the exact texts.
fn tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut space = None;
    for (i, c) in s.char_indices() {
        let is_space = c.is_whitespace();
        if space.is_some_and(|sp| sp != is_space) {
            out.push(&s[start..i]);
            start = i;
        }
        space = Some(is_space);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// `old` -> `new` as runs of kept, removed and added text.
pub fn words(old: &str, new: &str) -> Vec<(Kind, String)> {
    let (a, b) = (tokens(old), tokens(new));
    // common start and end need no table
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);

    let mut out: Vec<(Kind, String)> = Vec::new();
    let mut push = |kind: Kind, t: &str| match out.last_mut() {
        Some((k, s)) if *k == kind => s.push_str(t),
        _ => out.push((kind, t.to_string())),
    };
    a[..pre].iter().for_each(|t| push(Kind::Same, t));
    if (am.len() + 1) * (bm.len() + 1) > MAX_CELLS {
        am.iter().for_each(|t| push(Kind::Removed, t));
        bm.iter().for_each(|t| push(Kind::Added, t));
    } else {
        // longest common subsequence, from the end
        let w = bm.len() + 1;
        let mut lcs = vec![0u32; (am.len() + 1) * w];
        for i in (0..am.len()).rev() {
            for j in (0..bm.len()).rev() {
                lcs[i * w + j] = if am[i] == bm[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < am.len() || j < bm.len() {
            if i < am.len() && j < bm.len() && am[i] == bm[j] {
                push(Kind::Same, am[i]);
                i += 1;
                j += 1;
            } else if i < am.len() && (j == bm.len() || lcs[(i + 1) * w + j] >= lcs[i * w + j + 1]) {
                // on a tie the removal goes first: "quick" struck, then "slow"
                push(Kind::Removed, am[i]);
                i += 1;
            } else {
                push(Kind::Added, bm[j]);
                j += 1;
            }
        }
    }
    a[a.len() - suf..].iter().for_each(|t| push(Kind::Same, t));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(d: &[(Kind, String)], keep: Kind) -> String {
        d.iter().filter(|(k, _)| *k == Kind::Same || *k == keep).map(|(_, s)| s.as_str()).collect()
    }

    #[test]
    fn word_changes() {
        let d = words("the quick brown fox", "the slow brown fox jumps");
        assert_eq!(
            d,
            [
                (Kind::Same, "the ".into()),
                (Kind::Removed, "quick".into()),
                (Kind::Added, "slow".into()),
                (Kind::Same, " brown fox".into()),
                (Kind::Added, " jumps".into()),
            ]
        );
    }

    #[test]
    fn joins_back_into_both_texts() {
        for (a, b) in [("", "oi"), ("oi", ""), ("a b c", "c b a"), ("linha 1\nlinha 2", "linha 1\n\nlinha 3"), ("same", "same")] {
            let d = words(a, b);
            assert_eq!(join(&d, Kind::Removed), a);
            assert_eq!(join(&d, Kind::Added), b);
        }
    }
}
