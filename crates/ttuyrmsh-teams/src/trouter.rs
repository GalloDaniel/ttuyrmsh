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
//!    (`TeamsCDLWebWorker`, ttl one day), and, under its own id and path,
//!    that calls to us ring here (`SkypeSpacesWeb`, ttl one hour).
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
    /// to renew the calls registration (it lives an hour): registrar,
    /// skype token, endpoint id, and when it was last made
    ring: (String, String, String, Option<Instant>),
    http: Client,
    /// whether the user is at the keyboard, told to presence over the
    /// socket (`user.activity`) when it changes; `None`: not told
    pub activity: Option<tokio::sync::watch::Receiver<bool>>,
    told: Option<bool>,
}

/// No key or click for this long: away, as Teams.
pub const IDLE_AFTER: Duration = Duration::from_secs(5 * 60);

/// A request the service sent to this endpoint (`3:::{id, method, url,
/// headers, body}`), to answer with [`Connection::reply`].
#[derive(Debug, Clone)]
pub struct Request {
    pub id: Value,
    pub url: String,
    pub headers: Value,
    /// as sent: JSON text, or base64 gzip (see [`Request::text`])
    pub body: String,
}

impl Request {
    /// Where a call's callback points (`callAgent/<call>/<tag>/<scope>/<event>/`),
    /// for a URL a call handed out.
    pub fn callback_path(&self) -> Option<&str> {
        self.url.find("callAgent/").map(|at| &self.url[at..])
    }

    /// The body as text: gzip and base64 undone when the service packed it.
    pub fn text(&self) -> Result<String> {
        let packed = header(&self.headers, "X-Microsoft-Skype-Content-Encoding").or_else(|| header(&self.headers, "Content-Encoding"));
        if !packed.is_some_and(|e| e.eq_ignore_ascii_case("gzip")) {
            return Ok(self.body.clone());
        }
        use base64::Engine;
        use std::io::Read;
        let bytes = base64::engine::general_purpose::STANDARD.decode(self.body.trim()).context("push: callback body is not base64")?;
        let mut out = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).take(8 << 20).read_to_string(&mut out).context("push: callback body is not gzip")?;
        Ok(out)
    }
}

/// A header's value, whatever its case.
fn header(headers: &Value, name: &str) -> Option<String> {
    headers.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

/// How often the calls registration (ttl one hour) is made again.
const RING_RENEW: Duration = Duration::from_secs(40 * 60);

/// The registrar entry that makes calls to us ring here too (Teams web's
/// calling app, as rusty-teams does): incoming calls come as events whose
/// body is `{evt, gp|cp}`, see [`incoming_call`].
fn ring_registration(epid: &str, surl: &str) -> Value {
    json!({
        "clientDescription": {
            "appId": "SkypeSpacesWeb",
            "aesKey": "",
            "languageId": "en-US",
            "platform": "chrome",
            "templateKey": "SkypeSpacesWeb_2.6",
            "platformUIVersion": "49/24062722442",
            "productContext": "",
        },
        "registrationId": ring_id(epid),
        "nodeId": "",
        "transports": { "TROUTER": [{ "context": "", "path": format!("{surl}SkypeSpacesWeb"), "ttl": 3600 }] },
    })
}

/// The calls registration's own id, and (in [`ring_registration`]) its own
/// path under the endpoint's: sharing the chat registration's, it replaced
/// it, and chat events stopped (tried). Made from the endpoint id, so it
/// stays the same across runs.
fn ring_id(epid: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(format!("ring:{epid}").as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&h[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let x: String = b.iter().map(|v| format!("{v:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &x[..8], &x[8..12], &x[12..16], &x[16..20], &x[20..])
}

async fn register(http: &Client, registrar: &str, skype_token: &str, body: &Value) -> Result<()> {
    http.post(registrar).header("X-Skypetoken", skype_token).json(body).send().await?.error_for_status().context("push: registering")?;
    Ok(())
}

/// Someone calling us.
#[derive(Debug, Clone, PartialEq)]
pub struct IncomingCall {
    /// the caller's MRI and name
    pub from: String,
    pub name: String,
    /// a group (meeting-style) call
    pub group: bool,
    /// asks for video
    pub video: bool,
}

/// An incoming call, from a pushed event's body (`evt` 107: a Teams call,
/// 109: a group video call; the details base64 JSON in `gp`, or deflated
/// in `cp`).
pub fn incoming_call(body: &Value) -> Option<IncomingCall> {
    use base64::Engine;
    use std::io::Read;
    let evt = body["evt"].as_i64()?;
    if evt != 107 && evt != 109 {
        return None;
    }
    let b64 = |s: &str| base64::engine::general_purpose::STANDARD.decode(s.trim()).ok();
    let payload: Value = if let Some(gp) = body["gp"].as_str() {
        serde_json::from_slice(&b64(gp)?).ok()?
    } else {
        let bytes = b64(body["cp"].as_str()?)?;
        let inflate = |r: &mut dyn Read| {
            let mut out = String::new();
            r.take(8 << 20).read_to_string(&mut out).ok()?;
            serde_json::from_str::<Value>(&out).ok()
        };
        inflate(&mut flate2::read::ZlibDecoder::new(&bytes[..]))
            .or_else(|| inflate(&mut flate2::read::DeflateDecoder::new(&bytes[..])))
            .or_else(|| inflate(&mut flate2::read::GzDecoder::new(&bytes[..])))?
    };
    let n = &payload["callNotification"];
    let from = n["from"]["id"].as_str().filter(|s| !s.is_empty())?.to_string();
    let video = evt == 109 || n["callModalities"].as_array().is_some_and(|m| m.iter().any(|x| x == "Video"));
    Some(IncomingCall {
        from,
        name: n["from"]["displayName"].as_str().unwrap_or_default().to_string(),
        group: payload["conversationInvitation"]["isMultiParty"].as_bool().unwrap_or(false),
        video,
    })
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
        let mut c = Self { ws, surl, seq: 0, last_frame: Instant::now(), last_sent: Instant::now(), ring: Default::default(), http: http.clone(), activity: None, told: None };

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
        register(http, registrar, skype_token, &body).await?;
        // and calls: not worth failing the chat events for (refused once,
        // not renewed either)
        let rings = register(http, registrar, skype_token, &ring_registration(epid, &surl)).await.is_ok();
        c.ring = (registrar.to_string(), skype_token.to_string(), epid.to_string(), rings.then(Instant::now));
        Ok(c)
    }

    /// The next event's body; answers the server and pings meanwhile.
    pub async fn next(&mut self) -> Result<Value> {
        loop {
            let req = self.next_request().await?;
            self.reply(&req, 200, "").await?;
            if let Ok(body) = serde_json::from_str::<Value>(&req.body) {
                return Ok(body);
            }
        }
    }

    /// Answers a request from [`Connection::next_request`]: `body` is what
    /// the service waits for (a call's callbacks), often empty.
    pub async fn reply(&mut self, req: &Request, status: u16, body: &str) -> Result<()> {
        let mut headers = serde_json::Map::new();
        // the request's own, or the service retries it and gives up
        match header(&req.headers, "trouter-request") {
            Some(own) => headers.insert("trouter-request".into(), json!(own)),
            None => headers.insert("trouter-request".into(), json!("{\"id\":\"\",\"src\":\"\"}")),
        };
        headers.insert("trouter-timeout".into(), json!("0"));
        if let Some(cv) = header(&req.headers, "MS-CV") {
            headers.insert("MS-CV".into(), json!(format!("{cv}.0")));
        }
        if let Some(chain) = header(&req.headers, "X-Microsoft-Skype-Chain-ID") {
            headers.insert("X-Microsoft-Skype-Chain-ID".into(), json!(chain));
        }
        if !body.is_empty() {
            headers.insert("Content-Type".into(), json!("application/json"));
        }
        let frame = json!({ "id": req.id, "status": status, "headers": headers, "body": body });
        self.send(format!("3:::{frame}")).await
    }

    /// The next request the service sends to this endpoint, not answered
    /// yet ([`Connection::reply`]); answers the server and pings meanwhile.
    pub async fn next_request(&mut self) -> Result<Request> {
        loop {
            if self.last_frame.elapsed() > DEAD_AFTER {
                bail!("push: silent for too long");
            }
            if self.ring.3.is_some_and(|t| t.elapsed() > RING_RENEW) {
                self.ring.3 = Some(Instant::now());
                let (registrar, token, epid) = (self.ring.0.clone(), self.ring.1.clone(), self.ring.2.clone());
                // an old token: a new connection brings a fresh one
                register(&self.http.clone(), &registrar, &token, &ring_registration(&epid, &self.surl)).await.context("push: renewing the calls registration")?;
            }
            let active = self.activity.as_ref().map(|a| *a.borrow());
            if active.is_some() && active != self.told {
                let state = if active == Some(true) { "active" } else { "inactive" };
                self.event(&json!({ "name": "user.activity", "args": [{ "state": state, "cv": new_endpoint_id() }] })).await?;
                self.told = active;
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
                let body = match &req["body"] {
                    Value::String(b) => b.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                return Ok(Request {
                    id: req["id"].clone(),
                    url: req["url"].as_str().unwrap_or_default().to_string(),
                    headers: req["headers"].clone(),
                    body,
                });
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
pub async fn keep_up<F, Fut>(http: Client, epid: String, mut tokens: F, tx: tokio::sync::mpsc::UnboundedSender<Push>, activity: Option<tokio::sync::watch::Receiver<bool>>)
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
                c.activity = activity.clone();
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
    fn a_calls_callback() {
        use base64::Engine;
        use std::io::Write;
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(br#"{"callAcceptance":{}}"#).unwrap();
        let req = Request {
            id: json!(7),
            url: "https://pub-ent-x.trouter.teams.microsoft.com:3443/v4/f/abc/callAgent/c1/t1/call/acceptance/".into(),
            headers: json!({ "x-microsoft-skype-content-encoding": "gzip" }),
            body: base64::engine::general_purpose::STANDARD.encode(z.finish().unwrap()),
        };
        assert_eq!(req.callback_path(), Some("callAgent/c1/t1/call/acceptance/"));
        assert_eq!(req.text().unwrap(), r#"{"callAcceptance":{}}"#);
        let plain = Request { id: json!(8), url: "https://x/v4/f/abc/".into(), headers: json!({}), body: "{}".into() };
        assert_eq!((plain.callback_path(), plain.text().unwrap().as_str()), (None, "{}"));
    }

    #[test]
    fn a_call_rings() {
        use base64::Engine;
        use std::io::Write;
        let details = json!({
            "callNotification": { "from": { "id": "8:orgid:ana", "displayName": "Ana" }, "callModalities": ["Audio"], "links": { "attach": "https://x/attach" } },
            "conversationInvitation": { "isMultiParty": false },
        });
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let plain = json!({ "evt": 107, "gp": b64(details.to_string().as_bytes()) });
        assert_eq!(incoming_call(&plain), Some(IncomingCall { from: "8:orgid:ana".into(), name: "Ana".into(), group: false, video: false }));
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(details.to_string().as_bytes()).unwrap();
        let packed = json!({ "evt": 109, "cp": b64(&z.finish().unwrap()) });
        assert!(incoming_call(&packed).is_some_and(|c| c.video && c.name == "Ana"));
        // other events, chat ones included, are not calls
        assert_eq!(incoming_call(&json!({ "evt": 1, "gp": "" })), None);
        assert_eq!(incoming_call(&json!({ "resource": {} })), None);
        assert_eq!(ring_registration("ep", "https://s/")["clientDescription"]["appId"], "SkypeSpacesWeb");
        // not the chat registration's id (it would replace it), the same each run
        assert_ne!(ring_registration("ep", "https://s/")["registrationId"], "ep");
        assert_eq!(ring_id("ep"), ring_id("ep"));
        assert_eq!(ring_id("ep").len(), 36);
    }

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
