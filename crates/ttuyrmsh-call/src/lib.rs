//! Audio calls on Teams: signaling (rusty-teams' map), Teams' SDP dialect
//! and libwebrtc. The media stack only loads while a call runs.

mod error;
pub mod log;
pub mod media;
pub mod sdp;
pub mod signal;

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use ttuyrmsh_teams::trouter::{self, Connection};

pub use log::Log;
pub use media::{Counts, Source};
pub use signal::Meeting;
use signal::{CallbackLinks, Conversation, Participant, Relay, Renegotiation, Signaling, Target};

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
    /// the microphone, as it is now
    Muted(bool),
    Ended(String),
}

/// What whoever shows the call asks of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    ToggleMute,
    HangUp,
}

/// The asks of a call while it runs.
pub type Commands = tokio::sync::mpsc::UnboundedReceiver<Command>;

/// Teams forgets a call leg nobody renews: how often, when it does not say.
const KEEP_ALIVE_SECONDS: u64 = 2700;
/// A broken connection gets this long to come back.
const BROKEN_FOR: Duration = Duration::from_secs(20);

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
    commands: Commands,
    log: Log,
    tell: impl Fn(Update),
) -> Result<()> {
    place(http, me, None, source, false, length, commands, log, tell).await
}

/// Joins a meeting's call, audio only. `muted`: we only listen.
#[allow(clippy::too_many_arguments)]
pub async fn join_meeting(
    http: reqwest::Client,
    me: Me,
    meeting: &Meeting,
    source: Source,
    muted: bool,
    length: Duration,
    commands: Commands,
    log: Log,
    tell: impl Fn(Update),
) -> Result<()> {
    place(http, me, Some(meeting), source, muted, length, commands, log, tell).await
}

/// A call to the test bot, or into `meeting`.
#[allow(clippy::too_many_arguments)]
async fn place(
    http: reqwest::Client,
    me: Me,
    meeting: Option<&Meeting>,
    source: Source,
    muted: bool,
    length: Duration,
    mut commands: Commands,
    log: Log,
    tell: impl Fn(Update),
) -> Result<()> {
    let epid = trouter::new_endpoint_id();
    tell(Update::Step("connecting".into()));
    let mut push = Connection::open(&http, &me.skype_token, &me.ic3_token, &epid).await.context("call: the push socket")?;
    let relay = Relay::fetch(&http, &me.ic3_token).await?;
    let mut media = media::Media::new(&relay, source)?;
    // before the offer: not a word goes out of a muted microphone
    media.mute(muted);
    let offer_sdp = media.offer().await?.signaled.sdp.clone();

    let from = Participant { mri: me.mri.clone(), display_name: me.display_name.clone(), endpoint_id: epid.clone(), participant_id: uuid() };
    let callbacks = CallbackLinks::new(&push.surl, &uuid());
    let signaling = Signaling::new(http.clone(), me.ic3_token.clone(), log.clone());
    let media_leg_id = uuid();
    log.sdp("our offer", &offer_sdp);
    let target = meeting.map_or(Target::Echo, Target::Meeting);
    let body = signal::epconv_body(&from, &callbacks, &target, &offer_sdp, &media_leg_id);
    let conversation = match meeting {
        None => {
            tell(Update::Step("calling the test bot".into()));
            signaling.create(&body).await?
        }
        Some(m) => {
            tell(Update::Step("joining the meeting".into()));
            let subscribed = signaling.create(&signal::subscribe_body(&from, &callbacks, m)).await?;
            signaling.join(subscribed, &body).await?
        }
    };

    let polling = tokio::spawn(keep_polling(signaling.clone(), conversation.links.get("subscribe").cloned()));
    let on_answer = if meeting.is_some() { OnAnswer::SayMuted(muted) } else { OnAnswer::AddBot(me.echo_thread.as_deref()) };
    let outcome = run(&mut push, &signaling, &conversation, &from, &callbacks, &mut media, on_answer, length, &mut commands, &log, &media_leg_id, &tell).await;
    polling.abort();
    // whatever happened, we leave the call
    if let Ok(url) = conversation.link("leave") {
        let _ = signaling.post("hanging up", url, Some(&signal::leave_body(&from))).await;
    }
    drop(media);
    let why = match &outcome {
        Ok(why) => why.clone(),
        Err(e) => format!("{e:#}"),
    };
    // an error's text may carry what Teams answered: the log has its code above
    log.line(if outcome.is_ok() { "ended" } else { "ended by an error" });
    tell(Update::Ended(why));
    outcome.map(|_| ())
}

/// Keeps the conversation's long poll open while the call runs.
async fn keep_polling(signaling: Signaling, first: Option<String>) {
    let Some(mut url) = first else { return };
    loop {
        match signaling.poll(&url).await {
            Ok(Some(next)) => url = next,
            Ok(None) => tokio::time::sleep(Duration::from_millis(500)).await,
            Err(_) => tokio::time::sleep(Duration::from_secs(3)).await,
        }
    }
}

/// What we do once Teams answers.
#[derive(Clone, Copy)]
enum OnAnswer<'a> {
    /// the test call: bring the bot in (our chat with it)
    AddBot(Option<&'a str>),
    /// a meeting: show the others our microphone's state
    SayMuted(bool),
}

#[allow(clippy::too_many_arguments)]
async fn run(
    push: &mut Connection,
    signaling: &Signaling,
    conversation: &Conversation,
    from: &Participant,
    callbacks: &CallbackLinks,
    media: &mut media::Media,
    on_answer: OnAnswer<'_>,
    length: Duration,
    commands: &mut Commands,
    log: &Log,
    media_leg_id: &str,
    tell: &impl Fn(Update),
) -> Result<String> {
    let started = Instant::now();
    let mut connected_at: Option<Instant> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (failed_tx, mut failed) = tokio::sync::mpsc::channel::<String>(1);
    let answer_by = Duration::from_secs(40);
    let mut muted = matches!(on_answer, OnAnswer::SayMuted(true));
    // endpoint state messages are numbered; the first two went with the join
    let mut said = 2;
    let say_muted = |muted: bool, said: &mut u32| {
        *said += 1;
        // only what the others see: the microphone itself is already as asked
        if let Ok(url) = conversation.link("updateEndpointState").map(str::to_string) {
            let (signaling, body) = (signaling.clone(), signal::muted_body(from, muted, *said));
            tokio::spawn(async move {
                let _ = signaling.post("saying the microphone's state", &url, Some(&body)).await;
            });
        }
    };
    let mut keep_alive: Option<(String, Duration, Instant)> = None;
    let mut broken: Option<Instant> = None;
    let mut ticks: u64 = 0;
    loop {
        if connected_at.is_some_and(|t| t.elapsed() > length) {
            return Ok("done".into());
        }
        if connected_at.is_none() && started.elapsed() > answer_by {
            bail!("call: Teams did not answer");
        }
        tokio::select! {
            Some(command) = commands.recv() => match command {
                Command::HangUp => return Ok("hung up".into()),
                Command::ToggleMute => {
                    muted = !muted;
                    media.mute(muted);
                    log.line(if muted { "microphone off" } else { "microphone on" });
                    tell(Update::Muted(muted));
                    if connected_at.is_some() {
                        say_muted(muted, &mut said);
                    }
                }
            },
            Some(why) = failed.recv() => bail!(why),
            _ = tick.tick() => {
                if connected_at.is_some() {
                    let counts = media.counts().await;
                    tell(Update::Counts(counts));
                    if ticks % 5 == 0 {
                        log.line(&format!(
                            "{} sent {} received {} level {:.2} energy {:.2}",
                            media.connected(), counts.packets_sent, counts.packets_received, counts.level_in, counts.energy_in
                        ));
                    }
                    ticks += 1;
                    media.settle();
                    broken = if media.failed() { broken.or(Some(Instant::now())) } else { None };
                    if broken.is_some_and(|t| t.elapsed() > BROKEN_FOR) {
                        bail!("call: the connection was lost");
                    }
                    if let Some((url, every, last)) = &mut keep_alive {
                        if last.elapsed() > *every {
                            *last = Instant::now();
                            let (signaling, url) = (signaling.clone(), url.clone());
                            tokio::spawn(async move {
                                let _ = signaling.post("keeping the call", &url, Some(&serde_json::json!({ "callParticipantUpdate": {} }))).await;
                            });
                        }
                    }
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
                log.body(&format!("<- {scope}/{event}"), &body);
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
                        log.sdp("Teams' answer", sdp);
                        media.answered(sdp).await?;
                        let accepted = &body["callAcceptance"];
                        if accepted["controllerName"] == "lobby" {
                            tell(Update::Step("in the lobby: someone must let you in".into()));
                        }
                        // renewed at nine tenths of its life
                        let life = accepted["callKeepAliveInterval"].as_u64().unwrap_or(KEEP_ALIVE_SECONDS).max(60);
                        keep_alive = accepted["links"]["callLeg"].as_str().map(|url| (url.to_string(), Duration::from_secs(life * 9 / 10), Instant::now()));
                        // the answers wait for callbacks we must keep answering
                        let (signaling, done) = (signaling.clone(), failed_tx.clone());
                        match on_answer {
                            OnAnswer::AddBot(thread) => {
                                tell(Update::Step("Teams answered; asking for the test bot".into()));
                                let (url, body) = (conversation.link("addParticipantAndModality")?.to_string(), signal::echo_bot_body(from, thread, callbacks));
                                tokio::spawn(async move {
                                    if let Err(e) = signaling.post("adding the test bot", &url, Some(&body)).await {
                                        let _ = done.send(format!("{e:#}")).await;
                                    }
                                });
                            }
                            OnAnswer::SayMuted(_) => {
                                tell(Update::Step("in the meeting".into()));
                                tell(Update::Muted(muted));
                                say_muted(muted, &mut said);
                            }
                        }
                        connected_at = Some(Instant::now());
                    }
                    ("call", "mediaRenegotiation") => {
                        push.reply(&req, 200, "").await?;
                        let Some(offer) = Renegotiation::from_body(&body) else { continue };
                        log.sdp(if offer.new_peer { "Teams' offer (new connection)" } else { "Teams' offer" }, &offer.sdp);
                        let (what, link, body) = match media.answer(&offer.sdp, offer.new_peer).await {
                            Ok(sdp) => {
                                log.sdp("our answer", &sdp);
                                ("answering Teams' offer", "mediaAnswer", signal::media_answer_body(from, callbacks, &sdp, media_leg_id))
                            }
                            Err(e) => {
                                log.line("could not answer Teams' offer");
                                tell(Update::Step(format!("could not answer Teams' new offer: {e:#}")));
                                ("refusing Teams' offer", "rejection", signal::media_failure_body(from, &callbacks.call_id))
                            }
                        };
                        if let Some(url) = offer.links.get(link).cloned() {
                            let signaling = signaling.clone();
                            tokio::spawn(async move {
                                let _ = signaling.post(what, &url, Some(&body)).await;
                            });
                        }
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
