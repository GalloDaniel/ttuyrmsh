//! Background backfill: every chat's history into the cache, for local
//! search. One request per `step`; the caller paces the steps (a pause
//! between them, yielding to the user, backing off on errors) so the
//! traffic looks like someone scrolling, never like a bulk download.
//!
//! Order: the latest page of every chat, the most recently active first, so
//! that on a new computer each has something soon (the chat list itself
//! comes in pages, read as they are needed); then each chat's older pages,
//! one chat after the other. Resumable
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
/// cache meta: "<pid> <ms>", who asked last and when. The apps share the
/// cache: two open at once take turns, not twice the pace.
const ASKED: &str = "backfill_asked";
/// after this long without a request, another process may go on
const TURN_MS: u64 = 15_000;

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
    let mut next: Next = None;
    for c in cache.conversations(CHATS)?.into_iter().filter(|c| c.is_chat()) {
        progress.total += 1;
        match cache.chain(&c.id)? {
            Some(chain) if chain.link.is_none() => progress.done += 1,
            // never read: before any chat's older pages
            None if next.as_ref().is_none_or(|(_, link)| link.is_some()) => next = Some((c.id, None)),
            Some(chain) if next.is_none() => next = Some((c.id, chain.link)),
            _ => {}
        }
    }
    Ok((progress, next))
}

/// Whether it is process `pid`'s turn to ask, given who asked last.
fn my_turn(asked: Option<&str>, pid: u32, now_ms: u64) -> bool {
    let last = asked.and_then(|a| a.split_once(' ')).and_then(|(p, t)| Some((p.parse::<u32>().ok()?, t.parse::<u64>().ok()?)));
    last.is_none_or(|(p, t)| p == pid || t + TURN_MS < now_ms)
}

/// One request for the next incomplete chat; the progress after it. None
/// while another process is at it.
/// `client` must write to `cache` (`ChatClient::with_cache`).
pub async fn step(client: &ChatClient, cache: &Cache) -> Result<Progress> {
    let (pid, now_ms) = (std::process::id(), chrono::Utc::now().timestamp_millis() as u64);
    if !my_turn(cache.meta(ASKED)?.as_deref(), pid, now_ms) {
        return progress(cache);
    }
    cache.set_meta(ASKED, &format!("{pid} {now_ms}"))?;
    let (now, next) = plan(cache)?;
    // then the rest of the chat list, a page at a time (the app only loads
    // the 200 most recent chats), once those known were each read
    if !matches!(next, Some((_, None))) {
        let link = cache.meta(LIST_LINK)?;
        if link.as_deref() != Some("") {
            let (_, older) = client.conversations_page(link.as_deref()).await?;
            cache.set_meta(LIST_LINK, older.as_deref().unwrap_or(""))?;
            let p = progress(cache)?;
            // not complete while there is list to read
            return Ok(if older.is_some() && p.complete() { Progress { total: p.total + 1, ..p } } else { p });
        }
    }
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
    fn one_process_at_a_time() {
        assert!(my_turn(None, 1, 100_000));
        assert!(my_turn(Some("1 99000"), 1, 100_000));
        assert!(!my_turn(Some("2 99000"), 1, 100_000));
        assert!(my_turn(Some("2 80000"), 1, 100_000), "it stopped");
    }

    #[test]
    fn plan_reads_every_chat_once_then_goes_deeper() {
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
        // the old one was never read: before the rest of the middle one
        assert_eq!(next, Some(("19:old@thread.v2".into(), None)));
        assert_eq!(p.percent(), 33);

        c.set_chain("19:old@thread.v2", &Chain { floor: 5, link: Some("https://x/old".into()) }).unwrap();
        assert_eq!(plan(&c).unwrap().1, Some(("19:mid@thread.v2".into(), Some("https://x/older".into()))));
    }

    #[test]
    fn throttling_errors() {
        assert!(is_throttle(&anyhow::anyhow!("GET /x: HTTP 429 Too Many Requests: slow down")));
        assert!(is_throttle(&anyhow::anyhow!("GET /x: HTTP 503 Service Unavailable: ")));
        assert!(!is_throttle(&anyhow::anyhow!("GET /x: HTTP 404 Not Found: ")));
    }
}
