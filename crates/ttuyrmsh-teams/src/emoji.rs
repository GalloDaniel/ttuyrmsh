//! Teams' own emoji: its pictures and the catalog its picker shows (groups,
//! names and search words in the user's language). Both are public files of
//! its CDN; what is used is kept in the cache folder, each picture once,
//! for messages, reactions and the picker alike. All of them are 3.4 MB.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::{Client, StatusCode};
use serde_json::Value;

const CDN: &str = "https://statics.teams.cdn.office.net/evergreen-assets/personal-expressions";
/// The catalog's version: a hash of its content, so it never changes.
const CATALOG: &str = "a098bcb732fd7dd80ce11c12ad15767f";

/// The picture of an emoji id at `size` (20, 30, 40, 50 or 100 px). A skin
/// tone (`yes-tone4`) is a picture beside the plain one (`_s5`).
pub fn picture_url(id: &str, size: u32) -> Option<String> {
    let plain = (1..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    // the contact card's comes in the message itself
    if !plain || id == "idcard" {
        return None;
    }
    let (base, tone) = match id.rsplit_once("-tone") {
        Some((b, t)) => (b, format!("_s{}", t.parse::<u32>().ok().filter(|t| (1..=5).contains(t))? + 1)),
        None => (id, String::new()),
    };
    Some(format!("{CDN}/v2/assets/emoticons/{base}/default/{size}_f{tone}.png"))
}

fn folder() -> Result<PathBuf> {
    Ok(crate::session::cache_dir()?.join("emoji"))
}

/// An emoji's picture (PNG, 50 px), from the disk or fetched once; `None`
/// when Teams has none, or when it is not here and `http` is not given.
pub async fn picture(http: Option<&Client>, id: &str) -> Result<Option<Vec<u8>>> {
    static AT_ONCE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(12);
    let Some(url) = picture_url(id, 50) else { return Ok(None) };
    let file = folder()?.join(format!("{id}.png"));
    // an empty file: asked before, Teams has none
    if let Ok(bytes) = std::fs::read(&file) {
        return Ok((!bytes.is_empty()).then_some(bytes));
    }
    let Some(http) = http else { return Ok(None) };
    let _turn = AT_ONCE.acquire().await?;
    let bytes = match fetch(http, &url, PATIENCE).await {
        Ok(bytes) => bytes,
        // a connection that went dead would hold the next one too: a new one
        Err(_) => fetch(&Client::new(), &url, PATIENCE).await?,
    };
    if !bytes.is_empty() && !bytes.starts_with(b"\x89PNG") {
        bail!("emoji picture: not a PNG");
    }
    keep(&file, &bytes)?;
    Ok((!bytes.is_empty()).then_some(bytes))
}

/// A picture is ~2 KB: later than this, the connection is stuck.
const PATIENCE: Duration = Duration::from_secs(5);

/// The file's bytes; empty when there is none.
async fn fetch(http: &Client, url: &str, patience: Duration) -> Result<Vec<u8>> {
    let resp = http.get(url).timeout(patience).send().await.context("emoji picture")?;
    match resp.status() {
        StatusCode::NOT_FOUND => Ok(Vec::new()),
        s if s.is_success() => Ok(resp.bytes().await?.to_vec()),
        s => bail!("emoji picture: HTTP {s}"),
    }
}

/// Written whole or not at all: another window may be reading it.
fn keep(file: &PathBuf, bytes: &[u8]) -> Result<()> {
    let part = file.with_extension(format!("part{}", crate::chatsvc::new_client_message_id()));
    crate::session::write_private(&part, bytes)?;
    std::fs::rename(&part, file)?;
    Ok(())
}

// ---- the catalog ---------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Emoji {
    pub id: String,
    pub glyph: String,
    /// "Smiling face", in the catalog's language
    pub name: String,
    /// what is typed between colons: "smile"
    pub code: String,
    /// has skin tones
    pub tones: bool,
    /// the code, the name's words and the search words, folded, by spaces
    words: String,
}

#[derive(Default)]
pub struct Catalog {
    /// (title, its emoji), in Teams' order
    pub groups: Vec<(String, Vec<Emoji>)>,
}

impl Catalog {
    /// The catalog in `lang` ("pt-br"), from the disk or fetched once.
    pub async fn load(http: Option<&Client>, lang: &str) -> Result<Catalog> {
        if lang.is_empty() || !lang.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
            bail!("emoji catalog: no such language");
        }
        let file = folder()?.join(format!("catalog-{lang}.json"));
        if let Some(c) = std::fs::read(&file).ok().and_then(|b| Catalog::parse(&b).ok()) {
            return Ok(c);
        }
        let http = http.context("emoji catalog: offline")?;
        let resp = http.get(format!("{CDN}/v1/metadata/{CATALOG}/{lang}.json")).send().await?.error_for_status()?;
        let bytes = resp.bytes().await?;
        let c = Catalog::parse(&bytes)?;
        keep(&file, &bytes)?;
        Ok(c)
    }

    /// Without the network: the names we carry, in English, as one group.
    pub fn bundled() -> Catalog {
        let all = crate::reactions::EMOTICONS
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let (id, name) = (*f.first()?, *f.get(5)?);
                Some(Emoji::new(id, f.get(1)?, name, code_of(id), f.get(4) == Some(&"1"), &[]))
            })
            .collect();
        Catalog { groups: vec![("Emoji".into(), all)] }
    }

    fn parse(bytes: &[u8]) -> Result<Catalog> {
        let v: Value = serde_json::from_slice(bytes).context("emoji catalog: bad JSON")?;
        let mut seen = std::collections::HashSet::new();
        let groups: Vec<(String, Vec<Emoji>)> = v["categories"]
            .as_array()
            .context("emoji catalog: no groups")?
            .iter()
            .map(|g| {
                let list = g["emoticons"].as_array().into_iter().flatten().filter_map(|e| {
                    let id = e["id"].as_str().filter(|id| picture_url(id, 50).is_some())?;
                    if !seen.insert(id.to_string()) {
                        return None;
                    }
                    let strings = |k: &str| e[k].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
                    // "(smile)"; the others are ":)" and the like
                    let code = strings("shortcuts").into_iter().find_map(|s| s.strip_prefix('(')?.strip_suffix(')').filter(|c| is_code(c)));
                    Some(Emoji::new(id, e["unicode"].as_str()?, e["description"].as_str().unwrap_or(id), code.unwrap_or_else(|| code_of(id)), e["diverse"] == true, &strings("keywords")))
                });
                (g["title"].as_str().unwrap_or("").to_string(), list.collect())
            })
            .collect();
        if groups.iter().all(|g| g.1.is_empty()) {
            bail!("emoji catalog: empty");
        }
        Ok(Catalog { groups })
    }

    /// What `typed` finds, the best first: the code, then the name, then
    /// the search words; accents and case do not count.
    pub fn find(&self, typed: &str, most: usize) -> Vec<&Emoji> {
        let q = fold(typed.trim());
        if q.is_empty() {
            return Vec::new();
        }
        let terms: Vec<&str> = q.split_whitespace().collect();
        let mut hits: Vec<(u8, &Emoji)> = self
            .groups
            .iter()
            .flat_map(|g| &g.1)
            .filter_map(|e| {
                let name = fold(&e.name);
                let rank = if e.code == q || name == q {
                    0
                } else if e.code.starts_with(&q) || code_of(&e.id) == q {
                    1
                } else if terms.iter().all(|t| name.split_whitespace().any(|w| w.starts_with(t))) {
                    2
                } else if terms.iter().all(|t| e.words.split(' ').any(|w| w.starts_with(t))) {
                    3
                } else if q.len() > 2 && e.code.contains(&q) {
                    4
                } else {
                    return None;
                };
                Some((rank, e))
            })
            .collect();
        hits.sort_by_key(|h| h.0); // stable: Teams' order within a rank
        hits.into_iter().take(most).map(|h| h.1).collect()
    }
}

impl Emoji {
    fn new(id: &str, glyph: &str, name: &str, code: &str, tones: bool, search: &[&str]) -> Emoji {
        let mut words: Vec<String> = Vec::new();
        // some have a short code of their own beside the id: 👍 is "yes" too
        for w in [code, code_of(id)].into_iter().chain(name.split_whitespace()).chain(search.iter().flat_map(|s| s.split_whitespace())) {
            let w = fold(w);
            if !w.is_empty() && !words.contains(&w) {
                words.push(w);
            }
        }
        Emoji { id: id.into(), glyph: glyph.into(), name: name.into(), code: code.to_lowercase(), tones, words: words.join(" ") }
    }
}

/// `1f440_eyes` -> `eyes`; `smile` stays.
fn code_of(id: &str) -> &str {
    match id.rsplit_once('_') {
        Some((first, last)) if crate::reactions::code_points(first).is_some() => last,
        _ => id,
    }
}

fn is_code(c: &str) -> bool {
    c.len() > 1 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') && code_of(c) == c
}

/// Lower case, without the accents of the languages we speak.
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures() {
        assert!(picture_url("1f440_eyes", 50).unwrap().ends_with("/v2/assets/emoticons/1f440_eyes/default/50_f.png"));
        assert!(picture_url("yes-tone4", 20).unwrap().ends_with("/yes/default/20_f_s5.png"));
        for bad in ["", "../x", "a/b", "party;0-abc", "yes-tone9", "idcard"] {
            assert_eq!(picture_url(bad, 50), None, "{bad}");
        }
    }

    #[test]
    fn catalog_and_search() {
        let c = Catalog::parse(
            r#"{"categories":[{"title":"Smilies","emoticons":[
                {"id":"smileeyes","unicode":"😊","description":"Olhos sorridentes","shortcuts":["(smileeyes)"],"keywords":["feliz"]},
                {"id":"smile","unicode":"🙂","description":"Sorriso","shortcuts":[":)","(smile)"],"keywords":["feliz","alegre"]},
                {"id":"1f603_grinning","unicode":"😃","description":"Rosto","shortcuts":["(1f603_grinning)"],"keywords":["Sorrisão"]},
                {"id":"../x","unicode":"x"}]},
              {"title":"Gestos","emoticons":[{"id":"yes","unicode":"👍","description":"Joinha","shortcuts":["(y)","(thumbsup)"],"diverse":true},{"id":"smile","unicode":"🙂"}]}]}"#
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(c.groups.iter().map(|g| (g.0.as_str(), g.1.len())).collect::<Vec<_>>(), [("Smilies", 3), ("Gestos", 1)]);
        let find = |q: &str| c.find(q, 9).into_iter().map(|e| e.code.as_str()).collect::<Vec<_>>();
        assert_eq!(find("smile"), ["smile", "smileeyes"]);
        assert_eq!(find("SORRI"), ["smileeyes", "smile", "grinning"]);
        assert_eq!(find("sorrisao"), ["grinning"]);
        assert_eq!(find("feliz"), ["smileeyes", "smile"]);
        assert_eq!(find("olhos feliz"), ["smileeyes"]);
        assert_eq!((find("yes"), find("thumb")), (vec!["thumbsup", "smileeyes"], vec!["thumbsup"]));
        assert!(find(" ").is_empty());
        assert!(c.groups[1].1[0].tones);
        assert!(Catalog::parse(b"{}").is_err());
    }

    #[tokio::test]
    async fn a_stuck_server_is_given_up() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x.png", l.local_addr().unwrap());
        // connects (the backlog takes it), never answers
        let t = std::time::Instant::now();
        assert!(fetch(&Client::new(), &url, Duration::from_millis(200)).await.is_err());
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn offline_there_are_names_too() {
        let c = Catalog::bundled();
        assert!(c.groups[0].1.len() > 1500);
        assert_eq!(c.find("rocket", 1)[0].glyph, "🚀");
    }
}
