//! A chat's "Shared" tab, as Teams has it: the files and links its
//! messages carry, newest first, read from the local cache (so as far back
//! as the history was fetched). Both front-ends show it.

use std::collections::HashSet;

use crate::cache::Cache;
use crate::chatsvc::Message;
use crate::html;

/// The most items gathered, and messages read, for one chat.
pub const MAX_ITEMS: usize = 500;
pub const MAX_MESSAGES: usize = 20_000;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SharedItem {
    pub file: bool,
    pub name: String,
    pub url: String,
    pub who: String,
    /// when its message came (ISO 8601, as the service gives it)
    pub time: Option<String>,
    /// the message it came in
    pub msg: String,
}

/// Files and links of `msgs` (newest first), one per address.
pub fn shared_items(msgs: &[Message]) -> Vec<SharedItem> {
    let mut out: Vec<SharedItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for m in msgs {
        if !m.is_chat() || m.is_deleted() {
            continue;
        }
        let (Some(msg), who, time) = (m.id.clone(), m.imdisplayname.clone().unwrap_or_default(), m.time().map(str::to_string)) else { continue };
        let item = |file: bool, name: String, url: String| SharedItem { file, name, url, who: who.clone(), time: time.clone(), msg: msg.clone() };
        for f in m.files() {
            let url = f.url.clone().unwrap_or_default();
            if seen.insert(format!("f:{}", if url.is_empty() { &f.name } else { &url })) {
                out.push(item(true, f.name, url));
            }
        }
        for url in html::to_rich(m.content.as_deref().unwrap_or("")).links {
            if (url.starts_with("https://") || url.starts_with("http://")) && seen.insert(format!("l:{url}")) {
                out.push(item(false, url.clone(), url));
            }
        }
    }
    out
}

/// The chat's items from the cache, newest first, a page at a time.
pub fn read_shared(cache: &Cache, conv: &str) -> Vec<SharedItem> {
    let mut items = Vec::new();
    let mut before = None;
    let mut read = 0;
    while items.len() < MAX_ITEMS && read < MAX_MESSAGES {
        let Ok(mut page) = cache.messages_before(conv, before, 500) else { break };
        let Some(first) = page.first() else { break };
        before = Some(first.sort_key().0);
        read += page.len();
        page.reverse();
        let mut more = shared_items(&page);
        // one per address across pages too
        more.retain(|i| !items.iter().any(|o: &SharedItem| o.file == i.file && o.url == i.url && o.name == i.name));
        items.extend(more);
    }
    items.truncate(MAX_ITEMS);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn files_and_links_newest_first_once_each() {
        let mk = |id: &str, name: &str, content: &str, files: &str| -> Message {
            serde_json::from_value(json!({
                "id": id, "imdisplayname": name, "content": content, "messagetype": "RichText/Html",
                "originalarrivaltime": "2026-03-02T13:00:00.000Z",
                "properties": { "files": files },
            }))
            .unwrap()
        };
        let msgs = vec![
            mk("3", "Bia", r#"<p>de novo <a href="https://x.io/a">a</a></p>"#, ""),
            mk("2", "Ana", r#"<p>veja <a href="https://x.io/a">a</a> e <a href="mailto:c@x.io">c</a></p>"#,
                r#"[{"fileName":"plano.xlsx","objectUrl":"https://x.sharepoint.com/plano.xlsx"}]"#),
            mk("1", "Caio", "<p>nada aqui</p>", ""),
        ];
        let items = shared_items(&msgs);
        let got: Vec<(bool, &str, &str, &str)> = items.iter().map(|i| (i.file, i.name.as_str(), i.who.as_str(), i.msg.as_str())).collect();
        // the link once, from the newest message; mailto is not a link here
        assert_eq!(got, vec![(false, "https://x.io/a", "Bia", "3"), (true, "plano.xlsx", "Ana", "2")]);
    }
}
