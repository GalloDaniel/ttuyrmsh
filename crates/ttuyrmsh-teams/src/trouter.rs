//! Push from Teams (Trouter): a WebSocket the chat service sends events to
//! as they happen (new messages, edits, reads, typing), so the client
//! needs no fast polling.
//!
//! 1. `go.trouter.teams.microsoft.com/v4/a?epid=…` gives the socket address,
//!    its signed connect parameters and the endpoint's public path (`surl`).
//! 2. A socket.io v1 handshake (`…/socket.io/1/`) gives a session id.
//! 3. The WebSocket opens; after the server's `1::` the client
//!    authenticates (`user.authenticate`, with an ic3 token) and the server
//!    answers `trouter.connected`.
//! 4. The registrar learns that this endpoint takes Teams' chat events
//!    (`TeamsCDLWebWorker`, ttl one day).
//!
//! Then events come as `3:::{id, method, url, headers, body}` requests,
//! each answered with `3:::{id, status: 200}`. Bodies are JSON
//! (`resourceType` "NewMessage", "MessageUpdate", "ConversationUpdate"…).

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message as Ws;

/// The resource the authentication token is asked for.
pub const IC3_RESOURCE: &str = "https://ic3.teams.office.com";
const ALLOCATE: &str = "https://go.trouter.teams.microsoft.com/v4/a";
const REGISTRAR: &str = "https://teams.microsoft.com/registrar/prod/V2/registrations";
/// What the client says it is (Teams' web worker).
const CLIENT_INFO: &str = r#"{"cv":"2024.23.01.2","ua":"TeamsCDL","hr":"","v":"49/24062722442"}"#;
/// A ping when nothing came for this long.
const PING_EVERY: Duration = Duration::from_secs(30);
/// No frame at all for this long: the connection is gone.
const DEAD_AFTER: Duration = Duration::from_secs(90);

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub struct Connection {
    ws: Socket,
    /// the endpoint's public path, where services push to (presence…)
    pub surl: String,
    /// socket.io message counter for what we send
    seq: u64,
    last_frame: Instant,
    last_sent: Instant,
}

/// A new endpoint id (a random UUID v4), to keep for the installation.
pub fn new_endpoint_id() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// A TCP connection to `host`, IPv4 first, a few seconds per address. A
/// network whose IPv6 route swallows packets (common) would otherwise hold
/// each IPv6 attempt for the kernel's TCP timeout, over two minutes,
/// before trying IPv4; reqwest's own connector falls back by itself, the
/// WebSocket's did not.
async fn tcp(host: &str, port: u16) -> Result<tokio::net::TcpStream> {
    let mut addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
    addrs.sort_by_key(|a| a.is_ipv6());
    let mut last = anyhow!("{host}: no address");
    for a in addrs {
        match tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(a)).await {
            Ok(Ok(s)) => return Ok(s),
            Ok(Err(e)) => last = e.into(),
            Err(_) => last = anyhow!("{a}: timed out"),
        }
    }
    Err(last)
}

impl Connection {
    /// Connects, authenticates and registers endpoint `epid`.
    pub async fn open(http: &Client, skype_token: &str, ic3_token: &str, epid: &str) -> Result<Self> {
        let alloc: Value = http
            .get(ALLOCATE)
            .query(&[("epid", epid)])
            .header("X-Skypetoken", skype_token)
            .send()
            .await?
            .error_for_status()
            .context("push: allocating an endpoint")?
            .json()
            .await?;
        let base = alloc["socketio"].as_str().ok_or_else(|| anyhow!("push: no socket address"))?.to_string();
        if !host_is_trouter(&base) {
            bail!("push: unexpected socket address");
        }
        let params = alloc["connectparams"].as_object().ok_or_else(|| anyhow!("push: no connect parameters"))?;
        let mut q: Vec<(String, String)> = params
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
            .collect();
        let now = chrono::Utc::now().timestamp_millis();
        q.extend([
            ("v".into(), "v4".into()),
            ("tc".into(), CLIENT_INFO.into()),
            ("con_num".into(), format!("{now}_1")),
            ("epid".into(), epid.into()),
            ("auth".into(), "true".into()),
            ("timeout".into(), "40".into()),
        ]);
        let hs = http
            .get(format!("{base}socket.io/1/"))
            .query(&q)
            .header("X-Skypetoken", skype_token)
            .send()
            .await?
            .error_for_status()
            .context("push: handshake")?
            .text()
            .await?;
        let sid = hs.split(':').next().filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("push: no session"))?;
        let qs = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(&q).finish();
        let url = format!("{}socket.io/1/websocket/{sid}?{qs}", base.replacen("https://", "wss://", 1));
        let host = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string)).ok_or_else(|| anyhow!("push: bad socket address"))?;
        let tcp = tcp(&host, 443).await.context("push: reaching the socket")?;
        let (ws, _) = tokio_tungstenite::client_async_tls(url, tcp).await.context("push: opening the socket")?;
        let surl = alloc["surl"].as_str().ok_or_else(|| anyhow!("push: no endpoint path"))?.to_string();
        let mut c = Self { ws, surl, seq: 0, last_frame: Instant::now(), last_sent: Instant::now() };

        // 1:: then authenticate, until trouter.connected
        let auth = json!({
            "name": "user.authenticate",
            "args": [{
                "headers": {
                    "X-Ms-Test-User": "False",
                    "Authorization": format!("Bearer {ic3_token}"),
                    "X-MS-Migration": "True",
                },
                "connectparams": alloc["connectparams"],
            }],
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let frame = tokio::time::timeout_at(deadline.into(), c.ws.next())
                .await
                .map_err(|_| anyhow!("push: no answer to the login"))?
                .ok_or_else(|| anyhow!("push: closed during the login"))??;
            let Ws::Text(t) = frame else { continue };
            if t.starts_with("1::") {
                c.event(&auth).await?;
            } else if t.starts_with("2::") {
                c.send("2::".into()).await?;
            } else if t.starts_with("5:") && event_name(&t).as_deref() == Some("trouter.connected") {
                break;
            } else if t.starts_with("0::") {
                bail!("push: the server closed the login");
            }
        }

        // the registrar: Teams' chat events to this endpoint
        let surl = c.surl.clone();
        let registrar = alloc["registrarUrl"].as_str().filter(|u| u.starts_with("https://teams.microsoft.com/")).unwrap_or(REGISTRAR);
        let body = json!({
            "clientDescription": {
                "appId": "TeamsCDLWebWorker",
                "aesKey": "",
                "languageId": "en-US",
                "platform": "edge",
                "templateKey": "TeamsCDLWebWorker_2.1",
                "platformUIVersion": "49/24062722442",
            },
            "registrationId": epid,
            "nodeId": "",
            "transports": { "TROUTER": [{ "context": "", "path": surl, "ttl": 86400 }] },
        });
        http.post(registrar)
            .header("X-Skypetoken", skype_token)
            .json(&body)
            .send()
            .await?
            .error_for_status()
            .context("push: registering")?;
        Ok(c)
    }

    /// The next event's body; answers the server and pings meanwhile.
    pub async fn next(&mut self) -> Result<Value> {
        loop {
            if self.last_frame.elapsed() > DEAD_AFTER {
                bail!("push: silent for too long");
            }
            if self.last_sent.elapsed() > PING_EVERY {
                self.event(&json!({ "name": "ping" })).await?;
            }
            let frame = match tokio::time::timeout(Duration::from_secs(10), self.ws.next()).await {
                Err(_) => continue,
                Ok(None) => bail!("push: closed"),
                Ok(Some(f)) => f?,
            };
            self.last_frame = Instant::now();
            let t = match frame {
                Ws::Text(t) => t.to_string(),
                Ws::Ping(p) => {
                    self.ws.send(Ws::Pong(p)).await?;
                    continue;
                }
                Ws::Close(_) => bail!("push: closed"),
                _ => continue,
            };
            if t.starts_with("2::") {
                self.send("2::".into()).await?;
            } else if t.starts_with("0::") {
                bail!("push: closed by the server");
            } else if t.starts_with("3:") {
                let Some(req) = payload(&t).and_then(|p| serde_json::from_str::<Value>(p).ok()) else { continue };
                let ack = json!({
                    "id": req["id"],
                    "status": 200,
                    "headers": { "MS-CV": req["headers"]["MS-CV"], "trouter-request": "{\"id\":\"\",\"src\":\"\"}", "trouter-timeout": "0" },
                    "body": "",
                });
                self.send(format!("3:::{ack}")).await?;
                if let Some(body) = req["body"].as_str().and_then(|b| serde_json::from_str::<Value>(b).ok()) {
                    return Ok(body);
                }
            }
        }
    }

    async fn event(&mut self, ev: &Value) -> Result<()> {
        self.seq += 1;
        let frame = format!("5:{}+::{ev}", self.seq);
        self.send(frame).await
    }

    async fn send(&mut self, frame: String) -> Result<()> {
        self.last_sent = Instant::now();
        self.ws.send(Ws::Text(frame.into())).await?;
        Ok(())
    }
}

/// What a kept-up push connection reports.
pub enum Push {
    /// connected (again): what came while connecting is worth a sync. The
    /// endpoint's public path (`surl`), for presence subscriptions, which
    /// a new connection needs again
    Up(String),
    /// lost or could not connect, and why; it retries on its own
    Down(String),
    /// an event's body
    Event(Value),
}

/// Keeps a push connection up while `tx` has a receiver: reconnects with
/// a backoff (5 s doubling to 5 min). `tokens` gives a fresh (skype token,
/// ic3 token) for each attempt.
pub async fn keep_up<F, Fut>(http: Client, epid: String, mut tokens: F, tx: tokio::sync::mpsc::UnboundedSender<Push>)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(String, String)>>,
{
    let mut backoff = Duration::from_secs(5);
    loop {
        let conn = match tokens().await {
            Ok((skype, ic3)) => Connection::open(&http, &skype, &ic3, &epid).await,
            Err(e) => Err(e),
        };
        let why = match conn {
            Ok(mut c) => {
                backoff = Duration::from_secs(5);
                if tx.send(Push::Up(c.surl.clone())).is_err() {
                    return;
                }
                loop {
                    match c.next().await {
                        Ok(body) => {
                            if tx.send(Push::Event(body)).is_err() {
                                return;
                            }
                        }
                        Err(e) => break e,
                    }
                }
            }
            Err(e) => {
                backoff = (backoff * 2).min(Duration::from_secs(300));
                e
            }
        };
        if tx.send(Push::Down(format!("{why:#}"))).is_err() {
            return;
        }
        tokio::time::sleep(backoff).await;
    }
}

/// This installation's endpoint id, kept in the cache folder under `name`:
/// made once (a new one each run would leave registrations behind). Each
/// process connected at the same time needs its own, so the TUI and
/// `watch` use different names.
pub fn endpoint_id(name: &str) -> String {
    let path = crate::session::cache_dir().ok().map(|d| d.join(name));
    if let Some(id) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).map(|s| s.trim().to_string()).filter(|s| s.len() == 36) {
        return id;
    }
    let id = new_endpoint_id();
    if let Some(p) = path {
        let _ = std::fs::write(p, &id);
    }
    id
}

/// Typing in a chat, from a pushed event: (conversation, who, still typing).
pub fn typing(body: &Value) -> Option<(String, String, bool)> {
    let r = &body["resource"];
    let still = match r["messagetype"].as_str()? {
        "Control/Typing" => true,
        "Control/ClearTyping" => false,
        _ => return None,
    };
    let conv = r["conversationLink"].as_str()?.rsplit('/').next()?.to_string();
    let who = r["from"].as_str()?.rsplit('/').next()?.to_string();
    Some((conv, who, still))
}

/// The JSON after "N:id:endpoint:" in a socket.io v1 frame.
fn payload(frame: &str) -> Option<&str> {
    let mut it = frame.splitn(4, ':');
    it.next()?;
    it.next()?;
    it.next()?;
    it.next()
}

fn event_name(frame: &str) -> Option<String> {
    let v: Value = serde_json::from_str(payload(frame)?).ok()?;
    v["name"].as_str().map(str::to_string)
}

fn host_is_trouter(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|r| r.split(['/', ':']).next())
        .is_some_and(|h| h.ends_with(".trouter.teams.microsoft.com"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_typing() {
        assert_eq!(payload(r#"5:3::{"name":"x"}"#), Some(r#"{"name":"x"}"#));
        assert_eq!(payload(r#"3:::{"id":1}"#), Some(r#"{"id":1}"#));
        assert_eq!(event_name(r#"5:1::{"name":"trouter.connected","args":[]}"#).as_deref(), Some("trouter.connected"));
        assert!(host_is_trouter("https://pub-ent-brso-01-t.trouter.teams.microsoft.com:443/"));
        assert!(!host_is_trouter("https://trouter.teams.microsoft.com.evil.io/"));
        let body = json!({ "resourceType": "NewMessage", "resource": {
            "messagetype": "Control/Typing",
            "conversationLink": "https://br.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19:a_b@unq.gbl.spaces",
            "from": "https://br.ng.msg.teams.microsoft.com/v1/users/ME/contacts/8:orgid:b",
        }});
        assert_eq!(typing(&body), Some(("19:a_b@unq.gbl.spaces".into(), "8:orgid:b".into(), true)));
        let id = new_endpoint_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
    }
}
