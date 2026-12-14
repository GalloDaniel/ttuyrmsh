//! Background backfill: every chat's history into the cache, for local
//! search. One request per `step`; the caller paces the steps (a pause
//! between them, yielding to the user, backing off on errors) so the
//! traffic looks like someone scrolling, never like a bulk download.
//!
//! Order: most recently active chats first, newest pages first. Resumable
//! for free: where each chat stands is its cache chain (`cache::Chain`),
//! and a chat is complete when its chain reached the start (no link).

use anyhow::Result;

use crate::cache::Cache;
use crate::chatsvc::ChatClient;

/// Messages per request: the service's largest page, for fewer requests.
pub const PAGE: u32 = 200;
/// Upper bound on the chats to complete (all of them, in practice).
const CHATS: u32 = 100_000;
/// cache meta: link to the next page of the chat list, "" once all came
const LIST_LINK: &str = "backfill_list_link";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// chats whose history is complete in the cache
    pub done: usize,
    pub total: usize,
}

impl Progress {
    pub fn percent(&self) -> u32 {
        (self.done * 100).checked_div(self.total).map_or(100, |p| p as u32)
    }

    pub fn complete(&self) -> bool {
        self.done >= self.total
    }
}

/// Where the backfill stands, without any request.
pub fn progress(cache: &Cache) -> Result<Progress> {
    Ok(plan(cache)?.0)
}

/// Progress, and the next chat to work on with its chain's link (`None`:
/// no chain yet, start from the latest page).
/// The next conversation to fetch and where its history stops so far.
type Next = Option<(String, Option<String>)>;

fn plan(cache: &Cache) -> Result<(Progress, Next)> {
    let mut progress = Progress { done: 0, total: 0 };
    let mut next = None;
    for c in cache.conversations(CHATS)?.into_iter().filter(|c| c.is_chat()) {
        progress.total += 1;
        match cache.chain(&c.id)? {
            Some(chain) if chain.link.is_none() => progress.done += 1,
            chain => {
                if next.is_none() {
                    next = Some((c.id, chain.and_then(|ch| ch.link)));
                }
            }
        }
    }
    Ok((progress, next))
}

/// One request for the next incomplete chat; the progress after it.
/// `client` must write to `cache` (`ChatClient::with_cache`).
pub async fn step(client: &ChatClient, cache: &Cache) -> Result<Progress> {
    // the whole chat list first (a few pages): the app only loads the
    // 200 most recent chats
    match cache.meta(LIST_LINK)? {
        Some(l) if l.is_empty() => {}
        link => {
            let (_, next) = client.conversations_page(link.as_deref()).await?;
            cache.set_meta(LIST_LINK, next.as_deref().unwrap_or(""))?;
            return progress(cache);
        }
    }
    let (now, next) = plan(cache)?;
    match next {
        None => return Ok(now),
        Some((conv, None)) => {
            client.latest_page_tracked(&conv, PAGE).await?;
        }
        Some((conv, Some(link))) => {
            client.older_page_tracked(&conv, &link).await?;
        }
    }
    progress(cache)
}

/// Whether an error is the service asking us to slow down or failing on
/// its side (HTTP 429 or 5xx): back off longer than for other errors.
pub fn is_throttle(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}");
    s.contains("HTTP 429") || ["HTTP 500", "HTTP 502", "HTTP 503", "HTTP 504"].iter().any(|c| s.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Chain;
    use serde_json::json;

    #[test]
    fn plan_picks_the_most_recent_incomplete_chat() {
        let c = Cache::in_memory().unwrap();
        c.put_conversations(&[
            json!({ "id": "19:old@thread.v2", "lastMessage": { "id": "100" } }),
            json!({ "id": "19:mid@thread.v2", "lastMessage": { "id": "200" } }),
            json!({ "id": "19:new@thread.v2", "lastMessage": { "id": "300" } }),
            // not a chat: never counted
            json!({ "id": "48:calllogs", "lastMessage": { "id": "400" } }),
        ])
        .unwrap();
        let (p, next) = plan(&c).unwrap();
        assert_eq!(p, Progress { done: 0, total: 3 });
        assert_eq!(next, Some(("19:new@thread.v2".into(), None)));

        c.set_chain("19:new@thread.v2", &Chain { floor: 1, link: None }).unwrap();
        c.set_chain("19:mid@thread.v2", &Chain { floor: 5, link: Some("https://x/older".into()) }).unwrap();
        let (p, next) = plan(&c).unwrap();
        assert_eq!(p, Progress { done: 1, total: 3 });
        assert_eq!(next, Some(("19:mid@thread.v2".into(), Some("https://x/older".into()))));
        assert_eq!(p.percent(), 33);
    }

    #[test]
    fn throttling_errors() {
        assert!(is_throttle(&anyhow::anyhow!("GET /x: HTTP 429 Too Many Requests: slow down")));
        assert!(is_throttle(&anyhow::anyhow!("GET /x: HTTP 503 Service Unavailable: ")));
        assert!(!is_throttle(&anyhow::anyhow!("GET /x: HTTP 404 Not Found: ")));
    }
}
