//! Call signaling: Teams' conversation service (through its flight proxy),
//! as Teams web speaks it. Mapped by rusty-teams (crates/calling/src/signaling.rs,
//! MIT): request bodies and headers follow its captures.
//!
//! A call is a conversation (`epconv`) with call legs. The service answers
//! by calling back URLs we invent under our push endpoint's public path
//! (`<surl>callAgent/<call id>/<tag>/<call|conversation>/<event>/`), which
//! arrive on the push socket ([`crate::callbacks`]).

use std::collections::BTreeMap;

use anyhow::{anyhow, bail, Context, Result};
use reqwest::Client;
use serde_json::{json, Map, Value};

use crate::log::Log;

/// Where conversations are made.
pub const EPCONV_URL: &str = "https://api-emea.flightproxy.teams.microsoft.com/api/v2/epconv";
/// Teams' test call: a bot that records you and plays it back.
pub const ECHO_BOT_MRI: &str = "28:cf28171e-fcfd-47e4-a1d6-79460b0b3ca0";
/// Calls' own hosts (`*.skype.com`) are reached through this proxy.
const FLIGHTPROXY_EP: &str = "https://api.flightproxy.teams.microsoft.com/api/v2/ep";
const CLIENT_HEADER: &str = "SkypeSpaces/1415/26091712213/os=windows; osVer=NT 10.0; deviceType=computer; browser=chrome; browserVer=155.0.0.0/TsCallingVersion=2026.36.01.5/Ovb=97a9cc3f0dd74681da27f28dfcebcf05da30ef6e";
const PLATFORM_NAME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36";
pub const SDP_CONTENT_TYPE: &str = "application/sdp-ngc-1.0";
const ENDPOINT_CAPABILITIES: u64 = 73463;
const CLIENT_ENDPOINT_CAPABILITIES: u64 = 47150826;
const CONVERSATION_LINKS: [&str; 11] = [
    "conversationEnd",
    "conversationUpdate",
    "localParticipantUpdate",
    "addParticipantSuccess",
    "addParticipantFailure",
    "addModalitySuccess",
    "addModalityFailure",
    "confirmUnmute",
    "receiveMessage",
    "contentSharingUpdate",
    "contentSharingEnd",
];
/// What we hear of a meeting before its media.
const SUBSCRIBE_LINKS: [&str; 6] =
    ["conversationEnd", "conversationUpdate", "localParticipantUpdate", "addParticipantSuccess", "addParticipantFailure", "receiveMessage"];
const CALL_LINKS: [&str; 5] = ["progress", "mediaAnswer", "acceptance", "redirection", "end"];

/// Us in a call.
#[derive(Debug, Clone)]
pub struct Participant {
    pub mri: String,
    pub display_name: String,
    /// the push endpoint's id
    pub endpoint_id: String,
    pub participant_id: String,
}

impl Participant {
    pub fn wire(&self) -> Value {
        json!({
            "id": self.mri,
            "displayName": self.display_name,
            "endpointId": self.endpoint_id,
            "participantId": self.participant_id,
            "languageId": "en-us",
        })
    }
}

/// The callback URLs of one call, under the push endpoint's public path.
#[derive(Debug, Clone)]
pub struct CallbackLinks {
    base: String,
    pub call_id: String,
}

impl CallbackLinks {
    pub fn new(surl: &str, call_id: &str) -> Self {
        CallbackLinks { base: format!("{}/", surl.trim_end_matches('/')), call_id: call_id.to_string() }
    }

    fn link(&self, scope: &str, event: &str) -> String {
        let tag: String = crate::random_hex(4);
        format!("{}callAgent/{}/{tag}/{scope}/{event}/", self.base, self.call_id)
    }

    pub fn conversation(&self, event: &str) -> String {
        self.link("conversation", event)
    }

    pub fn call(&self, event: &str) -> String {
        self.link("call", event)
    }
}

/// A conversation the service made: who controls it, and its links
/// (`addParticipantAndModality`, `leave`…).
#[derive(Debug, Clone)]
pub struct Conversation {
    pub controller: String,
    pub links: BTreeMap<String, String>,
}

impl Conversation {
    pub fn link(&self, name: &str) -> Result<&str> {
        self.links.get(name).map(String::as_str).ok_or_else(|| anyhow!("the call has no '{name}' link"))
    }
}

fn conversation_of(v: &Value) -> Result<Conversation> {
    let controller = v["conversationController"].as_str().ok_or_else(|| anyhow!("call: no conversation in the answer"))?.to_string();
    Ok(Conversation { controller, links: string_links(&v["links"]) })
}

fn string_links(v: &Value) -> BTreeMap<String, String> {
    v.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()
}

fn link_map(names: &[&str], make: impl Fn(&str) -> String) -> Map<String, Value> {
    names.iter().map(|n| (n.to_string(), Value::String(make(n)))).collect()
}

/// A meeting, as its join link names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meeting {
    pub thread: String,
    pub tenant: String,
    pub organizer: String,
}

impl Meeting {
    /// `https://<host>/l/meetup-join/<thread>/0?context={"Tid":…,"Oid":…}`
    pub fn from_join_url(url: &str) -> Option<Meeting> {
        let url = reqwest::Url::parse(url).ok()?;
        let thread = ttuyrmsh_teams::calendar::meeting_chat(url.as_str())?;
        let context = url.query_pairs().find(|(k, _)| k == "context")?.1.into_owned();
        let context: Value = serde_json::from_str(&context).ok()?;
        Some(Meeting { thread, tenant: context["Tid"].as_str()?.to_string(), organizer: context["Oid"].as_str()?.to_string() })
    }

    fn chat(&self) -> Value {
        json!({ "threadId": self.thread, "messageId": "0" })
    }

    fn info(&self) -> Value {
        json!({ "tenantId": self.tenant, "organizerId": self.organizer })
    }
}

/// What we call: Teams' test bot, people, or a meeting we join.
pub enum Target<'a> {
    Echo,
    /// a 1:1 (or group) call: (MRI, name) of each, and the chat's id
    People { callees: &'a [(String, String)], thread: &'a str },
    Meeting(&'a Meeting),
}

/// The body that starts a call (`POST epconv`).
pub fn epconv_body(from: &Participant, callbacks: &CallbackLinks, target: &Target, offer_sdp: &str, media_leg_id: &str) -> Value {
    let to: Vec<Value> = match target {
        Target::People { callees, .. } => callees.iter().map(|(id, name)| json!({ "id": id, "displayName": name })).collect(),
        Target::Echo | Target::Meeting(_) => Vec::new(),
    };
    let mut request = json!({
        "conversationType": null,
        "subject": null,
        "suppressDialout": to.is_empty(),
        "roster": { "type": "Delta", "rosterUpdate": callbacks.conversation("rosterUpdate") },
        "properties": {
            "allowConversationWithoutHost": true,
            "enableGroupCallEventMessages": true,
            "enableGroupCallUpgradeMessage": false,
            "enableGroupCallMeetupGeneration": false,
        },
        "links": link_map(&CONVERSATION_LINKS, |n| callbacks.conversation(n)),
    });
    if matches!(target, Target::Echo) {
        request["scenario"] = json!("UserInitiatedTestCall");
    }
    let group_chat = match target {
        Target::People { thread, .. } => json!({ "threadId": thread, "messageId": null }),
        Target::Meeting(m) => m.chat(),
        Target::Echo => Value::Null,
    };
    let meeting_info = match target {
        Target::Meeting(m) => m.info(),
        _ => Value::Null,
    };
    json!({
        "conversationRequest": request,
        "contentSharing": null,
        "participants": { "from": from.wire(), "to": to },
        "capabilities": null,
        "endpointCapabilities": ENDPOINT_CAPABILITIES,
        "clientEndpointCapabilities": CLIENT_ENDPOINT_CAPABILITIES,
        "endpointMetadata": { "holographicCapabilities": 3 },
        "groupContext": null,
        "groupChat": group_chat,
        "meetingInfo": meeting_info,
        "meetingData": null,
        "endpointState": {
            "endpointStateSequenceNumber": 2,
            "endpointProperties": { "additionalEndpointProperties": { "infoShownInReportMode": "FullInformation" } },
        },
        "callInvitation": {
            "callModalities": ["Audio"],
            "replaces": null,
            "transferor": null,
            "clientTransferContext": null,
            "customContext": null,
            "links": link_map(&CALL_LINKS, |n| callbacks.call(n)),
            "clientContentForMediaController": {
                "controlVideoStreaming": callbacks.call("controlVideoStreaming"),
                "csrcInfo": callbacks.call("csrcInfo"),
            },
            "pstnContent": { "emergencyCallCountry": "", "platformName": PLATFORM_NAME, "publicApiCall": false },
            "emergencyContent": null,
            "mediaContent": {
                "contentType": SDP_CONTENT_TYPE,
                "blob": offer_sdp,
                "clientLocation": "BR",
                "mediaLegId": media_leg_id,
                "mediaDescriptions": { "descriptions": [], "requestId": 1 },
            },
        },
    })
}

/// The body that opens a meeting's conversation before joining its call
/// (`POST epconv`; the join goes to the controller it answers).
pub fn subscribe_body(from: &Participant, callbacks: &CallbackLinks, meeting: &Meeting) -> Value {
    json!({
        "conversationRequest": {
            "roster": { "type": "Delta", "rosterUpdate": callbacks.conversation("rosterUpdate") },
            "properties": {
                "allowConversationWithoutHost": true,
                "enableGroupCallEventMessages": true,
                "enableGroupCallUpgradeMessage": false,
                "enableGroupCallMeetupGeneration": false,
            },
            "links": link_map(&SUBSCRIBE_LINKS, |n| callbacks.conversation(n)),
        },
        "participants": { "from": from.wire() },
        "groupChat": meeting.chat(),
        "meetingInfo": meeting.info(),
        "endpointState": {
            "endpointStateSequenceNumber": 2,
            "endpointProperties": { "additionalEndpointProperties": { "infoShownInReportMode": "FullInformation" } },
        },
    })
}

/// Tells the others whether our microphone is off.
pub fn muted_body(from: &Participant, muted: bool, sequence: u32) -> Value {
    json!({
        "from": from.wire(),
        "endpointState": {
            "endpointStateSequenceNumber": sequence,
            "endpointProperties": { "additionalEndpointProperties": { "infoShownInReportMode": "FullInformation" } },
            "state": { "isMuted": muted },
        },
    })
}

/// Our answer to an offer Teams made during the call.
pub fn media_answer_body(from: &Participant, callbacks: &CallbackLinks, answer_sdp: &str, media_leg_id: &str) -> Value {
    json!({
        "mediaAnswer": {
            "callModalities": ["Audio"],
            "sender": from.wire(),
            "links": { "mediaAcknowledgement": callbacks.call("mediaAcknowledgement") },
            "clientContentForMediaController": {
                "controlVideoStreaming": callbacks.call("controlVideoStreaming"),
                "csrcInfo": callbacks.call("csrcInfo"),
            },
            "mediaContent": {
                "contentType": SDP_CONTENT_TYPE,
                "blob": answer_sdp,
                "clientLocation": "BR",
                "mediaLegId": media_leg_id,
            },
        },
    })
}

/// We could not answer Teams' offer.
pub fn media_failure_body(from: &Participant, call_id: &str) -> Value {
    json!({
        "mediaNegotiationFailure": { "sender": from.wire(), "code": 488, "subCode": 3102, "phrase": "CallEndReasonMediaAnswerError" },
        "debugContent": { "callId": call_id, "endpointId": from.endpoint_id },
    })
}

/// An offer Teams makes during a call (`call/mediaRenegotiation`).
pub struct Renegotiation {
    pub sdp: String,
    /// answered on a new peer connection, which takes the old one's place
    pub new_peer: bool,
    pub links: BTreeMap<String, String>,
}

impl Renegotiation {
    pub fn from_body(body: &Value) -> Option<Renegotiation> {
        let holder = if body.get("mediaContent").is_some() { body } else { body.as_object()?.values().find(|v| v.get("mediaContent").is_some())? };
        let media = &holder["mediaContent"];
        let yes = |k: &str| media[k].as_bool().unwrap_or(false);
        let mut links = string_links(&body["links"]);
        links.extend(string_links(&holder["links"]));
        Some(Renegotiation {
            sdp: media["blob"].as_str()?.to_string(),
            new_peer: yes("newOffer") || yes("escalationOccurring") || yes("isTwoPartyToMultiPartyEscalation"),
            links,
        })
    }
}

/// Adds Teams' test bot to the conversation (after the mixer answered).
pub fn echo_bot_body(from: &Participant, thread: Option<&str>, callbacks: &CallbackLinks) -> Value {
    json!({
        "disableUnmute": false,
        "participants": {
            "from": from.wire(),
            "to": [{ "id": ECHO_BOT_MRI, "participantId": crate::uuid() }],
        },
        "participantInvitationData": {},
        "replacementDetails": null,
        "groupContext": null,
        "groupChat": thread.map(|t| json!({ "threadId": t, "messageId": null })),
        "links": {
            "addParticipantSuccess": callbacks.conversation("addParticipantSuccess"),
            "addParticipantFailure": callbacks.conversation("addParticipantFailure"),
        },
    })
}

/// Hanging up: we leave the conversation.
pub fn leave_body(from: &Participant) -> Value {
    json!({
        "participants": { "from": from.wire() },
        "conversationTransactionEnd": { "reason": "noError", "code": 0, "phrase": "ConversationEndNoModalityConnected" },
        "callTransactionEnd": { "code": 0, "subCode": 0, "phrase": "CallEndReasonLocalUserInitiated", "resultCategories": ["Success"] },
    })
}

/// Our answer to the service's acceptance callback: where to send what
/// comes later in the call.
pub fn acceptance_reply(callbacks: &CallbackLinks) -> Value {
    let names = ["mediaRenegotiation", "transfer", "replacement", "balanceUpdate", "retargetCompletion", "controlVideoStreaming", "updateMediaDescriptions"];
    json!({ "callAcceptanceAcknowledgement": { "links": link_map(&names, |n| callbacks.call(n)) } })
}

/// A call's own host (`*.skype.com`) goes through the flight proxy; Teams'
/// hosts as they are; anything else is refused (the token goes along).
pub fn routed(url: &str) -> Result<String> {
    let rest = url.strip_prefix("https://").ok_or_else(|| anyhow!("not https: {url}"))?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.split(':').next().unwrap_or(host);
    if host.ends_with(".skype.com") {
        return Ok(format!("{FLIGHTPROXY_EP}/{host}{path}"));
    }
    if host == "teams.microsoft.com" || host.ends_with(".teams.microsoft.com") {
        return Ok(url.to_string());
    }
    bail!("not a Teams host: {host}")
}

/// Sends call requests with the ic3 token.
#[derive(Clone)]
pub struct Signaling {
    pub http: Client,
    pub token: String,
    chain_id: String,
    log: Log,
}

impl Signaling {
    pub fn new(http: Client, ic3_token: String, log: Log) -> Self {
        Signaling { http, token: ic3_token, chain_id: crate::uuid(), log }
    }

    fn request(&self, method: reqwest::Method, url: &str) -> Result<reqwest::RequestBuilder> {
        Ok(self
            .http
            .request(method, routed(url)?)
            .bearer_auth(&self.token)
            .header("X-Microsoft-Skype-Chain-ID", &self.chain_id)
            .header("X-Microsoft-Skype-Message-ID", crate::uuid())
            .header("X-Microsoft-Skype-Client", CLIENT_HEADER)
            .header("MS-Teams-Region", "de")
            .header("MS-Teams-Partition", "de01")
            .header("MS-Teams-Ring", "general")
            .header("X-MS-Migration", "True"))
    }

    /// Waits on the conversation's long poll (Teams web keeps one open
    /// during a call); the link to wait on next.
    pub async fn poll(&self, url: &str) -> Result<Option<String>> {
        let resp = self.request(reqwest::Method::GET, url)?.header("X-UseBatching", "1").send().await?.error_for_status()?;
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        Ok(v["nextSubscribeUrl"].as_str().map(str::to_string))
    }

    pub async fn post(&self, what: &str, url: &str, body: Option<&Value>) -> Result<Value> {
        let started = std::time::Instant::now();
        let mut req = self.request(reqwest::Method::POST, url)?;
        req = match body {
            Some(b) => req.json(b),
            None => req.header("Content-Length", "0"),
        };
        let resp = req.send().await.with_context(|| format!("call: {what}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        self.log.body(&format!("-> {what}: HTTP {} in {} ms", status.as_u16(), started.elapsed().as_millis()), &serde_json::from_str(&text).unwrap_or(Value::Null));
        if !status.is_success() {
            let short: String = text.chars().take(300).collect();
            bail!("call: {what}: HTTP {status}: {short}");
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// Starts the conversation; the answer has its controller and links.
    pub async fn create(&self, body: &Value) -> Result<Conversation> {
        conversation_of(&self.post("starting the call", EPCONV_URL, Some(body)).await?)
    }

    /// Joins the call of a meeting we subscribed to. One already running
    /// answers from the conversation that owns it: its links win.
    pub async fn join(&self, subscribed: Conversation, body: &Value) -> Result<Conversation> {
        let v = self.post("joining the meeting", &subscribed.controller, Some(body)).await?;
        let Ok(joined) = conversation_of(&v) else { return Ok(subscribed) };
        let mut links = subscribed.links;
        links.extend(joined.links);
        Ok(Conversation { controller: joined.controller, links })
    }
}

/// Credentials for Teams' media relays (TURN), for one call.
#[derive(Debug, Clone)]
pub struct Relay {
    pub username: String,
    pub password: String,
}

/// The relay hosts' world gateway: DNS picks the nearest pool.
pub const RELAY_HOST: &str = "gateway-world.az.relay.teams.cloud.microsoft";

impl Relay {
    pub async fn fetch(http: &Client, ic3_token: &str) -> Result<Relay> {
        let v: Value = http
            .get("https://teams.microsoft.com/trap/tokens")
            .bearer_auth(ic3_token)
            .header("api-version", "2")
            .header("X-MS-Migration", "True")
            .header("Accept", "application/json, text/javascript")
            .send()
            .await?
            .error_for_status()
            .context("call: relay credentials")?
            .json()
            .await?;
        let t = &v["tokens"][0];
        Ok(Relay {
            username: t["username"].as_str().ok_or_else(|| anyhow!("call: no relay credentials"))?.to_string(),
            password: t["password"].as_str().unwrap_or_default().to_string(),
        })
    }

    pub fn urls(&self) -> Vec<String> {
        vec![
            format!("turn:{RELAY_HOST}:3478?transport=udp"),
            format!("turn:{RELAY_HOST}:443?transport=tcp"),
            format!("turns:{RELAY_HOST}:443"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Participant {
        Participant { mri: "8:orgid:me".into(), display_name: "Ana".into(), endpoint_id: "ep".into(), participant_id: "p".into() }
    }

    #[test]
    fn a_test_call_starts_with_nobody_dialled() {
        let cb = CallbackLinks::new("https://trouter.example/v4/f/abc/", "call1");
        let b = epconv_body(&me(), &cb, &Target::Echo, "v=0", "leg");
        assert_eq!(b["conversationRequest"]["scenario"], "UserInitiatedTestCall");
        assert_eq!(b["conversationRequest"]["suppressDialout"], true);
        assert_eq!(b["participants"]["to"].as_array().unwrap().len(), 0);
        let accept = b["callInvitation"]["links"]["acceptance"].as_str().unwrap();
        assert!(accept.starts_with("https://trouter.example/v4/f/abc/callAgent/call1/") && accept.ends_with("/call/acceptance/"));
        assert_eq!(b["callInvitation"]["mediaContent"]["blob"], "v=0");
        assert_eq!(echo_bot_body(&me(), Some("19:a_b@unq.gbl.spaces"), &cb)["participants"]["to"][0]["id"], ECHO_BOT_MRI);
    }

    #[test]
    fn a_meeting_joins_by_its_link() {
        let url = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%22Tid%22%3a%22t1%22%2c%22Oid%22%3a%22o1%22%7d";
        let m = Meeting::from_join_url(url).unwrap();
        assert_eq!(m, Meeting { thread: "19:meeting_x@thread.v2".into(), tenant: "t1".into(), organizer: "o1".into() });
        assert_eq!(Meeting::from_join_url("https://teams.microsoft.com/l/meetup-join/19%3ax%40thread.v2/0"), None);
        let cb = CallbackLinks::new("https://trouter.example/v4/f/abc/", "call1");
        let b = epconv_body(&me(), &cb, &Target::Meeting(&m), "v=0", "leg");
        assert_eq!(b["groupChat"], json!({ "threadId": "19:meeting_x@thread.v2", "messageId": "0" }));
        assert_eq!(b["meetingInfo"], json!({ "tenantId": "t1", "organizerId": "o1" }));
        assert!(b["participants"]["to"].as_array().unwrap().is_empty() && b["conversationRequest"].get("scenario").is_none());
        let s = subscribe_body(&me(), &cb, &m);
        assert!(s.get("callInvitation").is_none());
        assert_eq!(s["conversationRequest"]["links"].as_object().unwrap().len(), 6);
    }

    #[test]
    fn an_offer_during_the_call() {
        let r = Renegotiation::from_body(&json!({ "mediaNegotiation": {
            "links": { "mediaAnswer": "https://cc.skype.com/a", "rejection": "https://cc.skype.com/r" },
            "mediaContent": { "blob": "v=0", "newOffer": true },
        } }))
        .unwrap();
        assert_eq!((r.sdp.as_str(), r.new_peer, r.links["mediaAnswer"].as_str()), ("v=0", true, "https://cc.skype.com/a"));
        assert!(Renegotiation::from_body(&json!({ "x": {} })).is_none());
    }

    #[test]
    fn calls_hosts_go_through_the_proxy() {
        assert_eq!(routed("https://cc.skype.com/conv/x").unwrap(), "https://api.flightproxy.teams.microsoft.com/api/v2/ep/cc.skype.com/conv/x");
        assert_eq!(routed("https://api-emea.flightproxy.teams.microsoft.com/a").unwrap(), "https://api-emea.flightproxy.teams.microsoft.com/a");
        assert!(routed("https://evil.example/x").is_err());
        assert!(routed("http://cc.skype.com/x").is_err());
    }
}
