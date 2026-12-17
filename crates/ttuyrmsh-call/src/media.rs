//! The audio side of a call: libwebrtc's peer connection, one audio line,
//! the microphone (or a test tone) out and the call's sound in.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use libwebrtc::audio_frame::AudioFrame;
use libwebrtc::audio_source::native::NativeAudioSource;
use libwebrtc::audio_source::AudioSourceOptions;
use libwebrtc::audio_track::RtcAudioTrack;
use libwebrtc::media_stream_track::MediaStreamTrack;
use libwebrtc::peer_connection::{AnswerOptions, OfferOptions, PeerConnection, PeerConnectionState};
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::peer_connection_factory::{IceServer, PeerConnectionFactory, RtcConfiguration};
use libwebrtc::rtp_transceiver::{RtpTransceiverDirection, RtpTransceiverInit};
use libwebrtc::session_description::{SdpType, SessionDescription};
use libwebrtc::stats::RtcStats;

use crate::sdp::{self, OfferPlan, SignaledOffer};
use crate::signal::Relay;

/// What we send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// the computer's microphone, and the call's sound on its speakers
    Device,
    /// a soft tone, and nothing played: for tests that must stay quiet
    Tone,
}

/// The offer we made, as Teams needs it and as libwebrtc made it.
pub struct Offer {
    pub signaled: SignaledOffer,
    pub browser: String,
}

pub struct Media {
    factory: PeerConnectionFactory,
    config: RtcConfiguration,
    peer: PeerConnection,
    /// the one `peer` replaces, until it connects
    old: Option<PeerConnection>,
    track: RtcAudioTrack,
    source: Source,
    tone: Option<Arc<AtomicBool>>,
    offer: Option<Offer>,
}

/// A moment's counts, from libwebrtc's stats.
#[derive(Debug, Default, Clone, Copy)]
pub struct Counts {
    pub packets_sent: u64,
    pub packets_received: u64,
    pub bytes_received: u64,
    /// 0..1, the last moment's loudness of what came in
    pub level_in: f64,
    /// seconds of sound that came in, weighted by loudness
    pub energy_in: f64,
}

impl Media {
    pub fn new(relay: &Relay, source: Source) -> Result<Media> {
        let factory = PeerConnectionFactory::default();
        let mut config = RtcConfiguration::default();
        config.ice_servers = vec![IceServer { urls: relay.urls(), username: relay.username.clone(), password: relay.password.clone() }];
        let peer = factory.create_peer_connection(config.clone()).map_err(|e| anyhow!("call: audio: {e}"))?;
        let (track, tone) = match source {
            Source::Device => {
                if !factory.acquire_platform_adm() {
                    return Err(anyhow!("call: no audio device"));
                }
                (factory.create_device_audio_track_with_options("microphone", true, true), None)
            }
            Source::Tone => {
                let options = AudioSourceOptions { echo_cancellation: false, noise_suppression: false, auto_gain_control: false };
                let native = NativeAudioSource::new(options, 48_000, 1, 0);
                let running = Arc::new(AtomicBool::new(true));
                tokio::spawn(tone(native.clone(), running.clone()));
                (factory.create_audio_track("microphone", native), Some(running))
            }
        };
        factory.set_adm_playout_enabled(source == Source::Device);
        Ok(Media { factory, config, peer, old: None, track, source, tone, offer: None })
    }

    /// The offer for a new call: one audio line, in Teams' dialect.
    pub async fn offer(&mut self) -> Result<&Offer> {
        let init = RtpTransceiverInit { direction: RtpTransceiverDirection::SendRecv, stream_ids: vec!["microphone".into()], send_encodings: Vec::new() };
        self.peer.add_transceiver(MediaStreamTrack::Audio(self.track.clone()), init).map_err(|e| anyhow!("call: audio: {e}"))?;
        let offer = self
            .peer
            .create_offer(OfferOptions { offer_to_receive_audio: true, ..OfferOptions::default() })
            .await
            .map_err(|e| anyhow!("call: audio offer: {e}"))?;
        let browser = sdp::with_teams_red_payload(&offer.to_string());
        let desc = SessionDescription::parse(&browser, SdpType::Offer).map_err(|e| anyhow!("call: audio offer: {e:?}"))?;
        self.peer.set_local_description(desc).await.map_err(|e| anyhow!("call: audio offer: {e}"))?;
        let mut numbers = rand::random::<u32>;
        let signaled = sdp::to_teams_offer(&browser, &OfferPlan::default(), &mut numbers).map_err(|e| anyhow!("call: {e}"))?;
        Ok(self.offer.insert(Offer { signaled, browser }))
    }

    /// Applies Teams' answer to our offer.
    pub async fn answered(&self, teams_sdp: &str) -> Result<()> {
        let offer = self.offer.as_ref().ok_or_else(|| anyhow!("call: an answer before the offer"))?;
        let answer = sdp::to_browser_answer(teams_sdp, &offer.signaled, &offer.browser).map_err(|e| anyhow!("call: {e}"))?;
        let desc = SessionDescription::parse(&answer, SdpType::Answer).map_err(|e| anyhow!("call: answer: {e:?}"))?;
        self.peer.set_remote_description(desc).await.map_err(|e| anyhow!("call: answer: {e}"))
    }

    /// Answers an offer Teams makes during the call: our SDP, in its
    /// dialect. We take its audio and refuse its video.
    pub async fn answer(&mut self, teams_offer: &str, new_peer: bool) -> Result<String> {
        let remote = sdp::from_teams_offer(teams_offer).map_err(|e| anyhow!("call: {e}"))?;
        let fail = |what: &str, e: String| anyhow!("call: {what}: {e}");
        let desc = SessionDescription::parse(&remote.browser_sdp, SdpType::Offer).map_err(|e| fail("Teams' offer", format!("{e:?}")))?;
        let peer = if new_peer { self.factory.create_peer_connection(self.config.clone()).map_err(|e| fail("audio", e.to_string()))? } else { self.peer.clone() };
        let answer = async {
            peer.set_remote_description(desc).await.map_err(|e| fail("Teams' offer", e.to_string()))?;
            for t in peer.transceivers() {
                if matches!(t.receiver().track(), Some(MediaStreamTrack::Video(_))) {
                    let _ = t.stop();
                }
            }
            if new_peer {
                peer.add_track(MediaStreamTrack::Audio(self.track.clone()), &["microphone"]).map_err(|e| fail("audio", e.to_string()))?;
            }
            let answer = peer.create_answer(AnswerOptions::default()).await.map_err(|e| fail("our answer", e.to_string()))?.to_string();
            let desc = SessionDescription::parse(&answer, SdpType::Answer).map_err(|e| fail("our answer", format!("{e:?}")))?;
            peer.set_local_description(desc).await.map_err(|e| fail("our answer", e.to_string()))?;
            let mut numbers = rand::random::<u32>;
            Ok(sdp::to_teams_answer(&answer, &remote, &mut numbers).map_err(|e| anyhow!("call: {e}"))?.sdp)
        }
        .await;
        if new_peer {
            match &answer {
                // the old one plays until the new one connects
                Ok(_) => {
                    let replaced = std::mem::replace(&mut self.peer, peer);
                    if self.old.is_none() {
                        self.old = Some(replaced);
                    } else {
                        replaced.close();
                    }
                }
                Err(_) => peer.close(),
            }
        }
        answer
    }

    /// Closes the connection the current one replaced, once it can.
    pub fn settle(&mut self) {
        if self.peer.connection_state() == PeerConnectionState::Connected {
            if let Some(old) = self.old.take() {
                old.close();
            }
        }
    }

    /// The connection broke, and libwebrtc gave up on it.
    pub fn failed(&self) -> bool {
        self.peer.connection_state() == PeerConnectionState::Failed
    }

    /// The microphone off: what goes out is silence.
    pub fn mute(&self, muted: bool) {
        self.track.set_enabled(!muted);
    }

    pub async fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for s in self.peer.get_stats().await.unwrap_or_default() {
            match s {
                RtcStats::InboundRtp(i) if i.stream.kind == "audio" => {
                    c.packets_received += i.received.packets_received;
                    c.bytes_received += i.inbound.bytes_received;
                    c.level_in = c.level_in.max(i.inbound.audio_level);
                    c.energy_in += i.inbound.total_audio_energy;
                }
                RtcStats::OutboundRtp(o) if o.stream.kind == "audio" => c.packets_sent += o.sent.packets_sent,
                _ => {}
            }
        }
        c
    }

    pub fn connected(&self) -> String {
        format!("{:?}", self.peer.connection_state())
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        if let Some(t) = &self.tone {
            t.store(false, Ordering::Relaxed);
        }
        self.peer.close();
        if let Some(old) = &self.old {
            old.close();
        }
        if self.source == Source::Device {
            self.factory.release_platform_adm();
        }
    }
}

/// A soft 440 Hz tone, beeping on and off, in 10 ms frames.
async fn tone(source: NativeAudioSource, running: Arc<AtomicBool>) {
    let (rate, per) = (48_000u32, 480usize);
    let mut n: u64 = 0;
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(10));
    while running.load(Ordering::Relaxed) {
        tick.tick().await;
        let on = (n / rate as u64) % 2 == 0;
        let data: Vec<i16> = (0..per)
            .map(|i| {
                let t = (n + i as u64) as f64 / rate as f64;
                if on { ((t * 440.0 * std::f64::consts::TAU).sin() * 4000.0) as i16 } else { 0 }
            })
            .collect();
        n += per as u64;
        let frame = AudioFrame { data: data.into(), sample_rate: rate, num_channels: 1, samples_per_channel: per as u32 };
        let _ = source.capture_frame(&frame).await;
    }
}

