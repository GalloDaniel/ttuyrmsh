//! Audio calls on Teams: signaling (rusty-teams' map), Teams' SDP dialect
//! and libwebrtc. The media stack only loads while a call runs.

mod error;
pub mod media;
pub mod sdp;
pub mod signal;

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use ttuyrmsh_teams::trouter::{self, Connection};

pub use media::{Counts, Source};
use signal::{CallbackLinks, Conversation, Participant, Relay, Signaling, Target};

pub(crate) fn random_hex(bytes: usize) -> String {
    (0..bytes).map(|_| format!("{:02x}", rand::random::<u8>())).collect()
}

pub(crate) fn uuid() -> String {
    let h = random_hex(16);
    format!("{}-{}-4{}-a{}-{}", &h[0..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// What a call tells whoever shows it.
#[derive(Debug, Clone)]
pub enum Update {
    /// a step of the setup, in words
    Step(String),
    /// once a second while connected
    Counts(Counts),
    Ended(String),
}

/// Who we are, and the tokens a call needs.
pub struct Me {
    /// "8:orgid:<guid>"
    pub mri: String,
    pub display_name: String,
    pub skype_token: String,
    pub ic3_token: String,
    /// our 1:1 chat with the test bot ([`echo_thread_ids`]): Teams names it
    /// when it adds the bot
    pub echo_thread: Option<String>,
}

/// The ids our 1:1 chat with Teams' test bot can have: made from the two
/// ids, either way round.
pub fn echo_thread_ids(me_mri: &str) -> [String; 2] {
    let me = me_mri.rsplit(':').next().unwrap_or(me_mri);
    let bot = signal::ECHO_BOT_MRI.trim_start_matches("28:");
    [format!("19:{me}_{bot}@unq.gbl.spaces"), format!("19:{bot}_{me}@unq.gbl.spaces")]
}

/// A call's callback, split: `callAgent/<call>/<tag>/<scope>/<event>/`.
fn callback_event(path: &str) -> Option<(&str, &str)> {
    let mut parts = path.trim_end_matches('/').split('/').skip(3);
    Some((parts.next()?, parts.next()?))
}

/// Teams' test call: the bot plays a greeting, records a few seconds of
/// us and plays them back. Hangs up after `length` or when `stop` fires.
pub async fn test_call(
    http: reqwest::Client,
    me: Me,
    source: Source,
    length: Duration,
    mut stop: tokio::sync::watch::Receiver<bool>,
    tell: impl Fn(Update),
) -> Result<()> {
    let epid = trouter::new_endpoint_id();
    tell(Update::Step("connecting".into()));
    let mut push = Connection::open(&http, &me.skype_token, &me.ic3_token, &epid).await.context("call: the push socket")?;
    let relay = Relay::fetch(&http, &me.ic3_token).await?;
    let mut media = media::Media::new(&relay, source)?;
    let offer_sdp = media.offer().await?.signaled.sdp.clone();

    let from = Participant { mri: me.mri.clone(), display_name: me.display_name.clone(), endpoint_id: epid.clone(), participant_id: uuid() };
    let callbacks = CallbackLinks::new(&push.surl, &uuid());
    let signaling = Signaling::new(http.clone(), me.ic3_token.clone());
    let body = signal::epconv_body(&from, &callbacks, &Target::Echo, &offer_sdp, &uuid());
    tell(Update::Step("calling the test bot".into()));
    let conversation = signaling.create(&body).await?;

    let echo = me.echo_thread.as_deref();
    let outcome = run(&mut push, &signaling, &conversation, &from, &callbacks, &media, echo, length, &mut stop, &tell).await;
    // whatever happened, we leave the call
    if let Ok(url) = conversation.link("leave") {
        let _ = signaling.post("hanging up", url, Some(&signal::leave_body(&from))).await;
    }
    drop(media);
    let why = match &outcome {
        Ok(why) => why.clone(),
        Err(e) => format!("{e:#}"),
    };
    tell(Update::Ended(why));
    outcome.map(|_| ())
}

#[allow(clippy::too_many_arguments)]
async fn run(
    push: &mut Connection,
    signaling: &Signaling,
    conversation: &Conversation,
    from: &Participant,
    callbacks: &CallbackLinks,
    media: &media::Media,
    echo_thread: Option<&str>,
    length: Duration,
    stop: &mut tokio::sync::watch::Receiver<bool>,
    tell: &impl Fn(Update),
) -> Result<String> {
    let started = Instant::now();
    let mut connected_at: Option<Instant> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (failed_tx, mut failed) = tokio::sync::mpsc::channel::<String>(1);
    let answer_by = Duration::from_secs(40);
    loop {
        if connected_at.is_some_and(|t| t.elapsed() > length) {
            return Ok("done".into());
        }
        if connected_at.is_none() && started.elapsed() > answer_by {
            bail!("call: Teams did not answer");
        }
        tokio::select! {
            _ = stop.changed() => return Ok("hung up".into()),
            Some(why) = failed.recv() => bail!(why),
            _ = tick.tick() => {
                if connected_at.is_some() {
                    tell(Update::Counts(media.counts().await));
                    tell(Update::Step(media.connected()));
                }
            }
            req = push.next_request() => {
                let req = req?;
                if let Some(path) = std::env::var_os("TTUYRMSH_CALL_TRACE") {
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                        let _ = writeln!(f, "{:>6} ms {} {}\n{}\n", started.elapsed().as_millis(), req.url, req.headers, req.text().unwrap_or_default());
                    }
                }
                let Some(path) = req.callback_path().map(str::to_string) else {
                    push.reply(&req, 200, "").await?;
                    continue;
                };
                if !path.contains(&callbacks.call_id) {
                    push.reply(&req, 404, "").await?;
                    continue;
                }
                let body: Value = serde_json::from_str(&req.text()?).unwrap_or(Value::Null);
                let (scope, event) = callback_event(&path).unwrap_or(("", ""));
                match (scope, event) {
                    ("call", "acceptance") if connected_at.is_some() => {
                        // said again (the media of the same call): nothing new
                        let reply = signal::acceptance_reply(callbacks).to_string();
                        push.reply(&req, 200, &reply).await?;
                    }
                    ("call", "acceptance") => {
                        let sdp = body["callAcceptance"]["mediaContent"]["blob"].as_str().ok_or_else(|| anyhow!("call: acceptance without media"))?;
                        let reply = signal::acceptance_reply(callbacks).to_string();
                        push.reply(&req, 200, &reply).await?;
                        media.answered(sdp).await?;
                        tell(Update::Step("Teams answered; asking for the test bot".into()));
                        // its answer waits for callbacks we must keep answering
                        let (signaling, url, body, done) = (signaling.clone(), conversation.link("addParticipantAndModality")?.to_string(), signal::echo_bot_body(from, echo_thread, callbacks), failed_tx.clone());
                        tokio::spawn(async move {
                            if let Err(e) = signaling.post("adding the test bot", &url, Some(&body)).await {
                                let _ = done.send(format!("{e:#}")).await;
                            }
                        });
                        connected_at = Some(Instant::now());
                    }
                    ("conversation", "conversationEnd") | ("call", "end") => {
                        push.reply(&req, 200, "").await?;
                        let why = body.pointer("/callEnd/phrase").or(body.pointer("/conversationEnd/reason")).and_then(Value::as_str).unwrap_or("ended by Teams");
                        return Ok(why.to_string());
                    }
                    ("conversation", "addParticipantFailure") => {
                        push.reply(&req, 200, "").await?;
                        bail!("call: the test bot did not join");
                    }
                    _ => {
                        push.reply(&req, 200, "").await?;
                        tell(Update::Step(format!("{scope}/{event}")));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_callback_splits() {
        assert_eq!(super::callback_event("callAgent/c1/ab12cd34/call/acceptance/"), Some(("call", "acceptance")));
        assert_eq!(super::callback_event("callAgent/c1"), None);
        assert_eq!(super::uuid().len(), 36);
    }
}
