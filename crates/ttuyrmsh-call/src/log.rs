//! A call's log, safe to pass on: times, event names, the shape of what
//! Teams sends and a few known values (codes, flags). Never names, ids,
//! links, addresses or tokens.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use serde_json::Value;

/// Values worth reading, and safe: what an answer, an end or a state says.
const SAFE: [&str; 17] = [
    "code", "subCode", "phrase", "reason", "status", "fromMixer", "newOffer", "escalationOccurring", "isTwoPartyToMultiPartyEscalation",
    "callKeepAliveInterval", "controllerName", "isMuted", "isServerMuted", "sequenceNumber", "type", "state", "requestId",
];

/// Where a call writes what happened; without a file, nowhere.
#[derive(Clone, Default)]
pub struct Log(Option<Arc<(Mutex<File>, Instant)>>);

impl Log {
    pub fn to_file(path: &Path) -> Result<Log> {
        let file = File::create(path).with_context(|| format!("call log: {}", path.display()))?;
        let log = Log(Some(Arc::new((Mutex::new(file), Instant::now()))));
        log.line(&format!("ttuyrmsh {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH));
        Ok(log)
    }

    pub fn line(&self, text: &str) {
        if let Some(l) = &self.0 {
            if let Ok(mut f) = l.0.lock() {
                let _ = writeln!(f, "{:>8} ms  {text}", l.1.elapsed().as_millis());
            }
        }
    }

    /// `what`, with the body's shape.
    pub fn body(&self, what: &str, body: &Value) {
        if self.0.is_some() {
            self.line(&format!("{what} {}", shape(body, 0)));
        }
    }

    /// `what`, with an SDP's lines in short.
    pub fn sdp(&self, what: &str, sdp: &str) {
        if self.0.is_some() {
            self.line(&format!("{what}: {}", sdp_lines(sdp)));
        }
    }
}

/// A field's name, unless it is data (people's ids are keys in a roster).
fn is_name(key: &str) -> bool {
    key.len() <= 40 && key.starts_with(|c: char| c.is_ascii_alphabetic()) && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && key.chars().filter(char::is_ascii_digit).count() < 4
}

fn plain(text: &str) -> bool {
    text.len() <= 80 && text.chars().all(|c| c.is_ascii_alphanumeric() || " _-.,".contains(c)) && text.chars().filter(char::is_ascii_digit).count() < 6
}

fn shape(v: &Value, depth: usize) -> String {
    if depth > 7 {
        return "…".into();
    }
    match v {
        Value::Object(m) => {
            let mut parts: Vec<String> = Vec::new();
            let mut data = 0;
            for (k, v) in m {
                if !is_name(k) {
                    data += 1;
                    if data == 1 {
                        parts.push(format!("*: {}", shape(v, depth + 1)));
                    }
                    continue;
                }
                parts.push(match v {
                    Value::Number(_) | Value::Bool(_) if SAFE.contains(&k.as_str()) => format!("{k}={v}"),
                    Value::String(s) if SAFE.contains(&k.as_str()) && plain(s) => format!("{k}={s:?}"),
                    Value::Object(_) | Value::Array(_) => format!("{k}: {}", shape(v, depth + 1)),
                    Value::Null => format!("{k}: null"),
                    _ => k.clone(),
                });
            }
            let more = if data > 1 { format!(" (* ×{data})") } else { String::new() };
            format!("{{{}}}{more}", parts.join(", "))
        }
        Value::Array(a) => match a.first() {
            Some(first) => format!("[{}; {}]", shape(first, depth + 1), a.len()),
            None => "[]".into(),
        },
        Value::Null => "null".into(),
        _ => "·".into(),
    }
}

/// Each media line: kind, port 0 or not, direction, codecs. No addresses.
fn sdp_lines(sdp: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in sdp.lines().map(str::trim_end) {
        if let Some(m) = line.strip_prefix("m=") {
            let mut p = m.split(' ');
            let (kind, port) = (p.next().unwrap_or(""), p.next().unwrap_or(""));
            out.push(format!("{kind}{}", if port == "0" { " off" } else { "" }));
        } else if let Some(last) = out.last_mut() {
            match line.strip_prefix("a=") {
                Some(d @ ("sendrecv" | "sendonly" | "recvonly" | "inactive")) => last.push_str(&format!(" {d}")),
                Some(a) => {
                    if let Some((_, codec)) = a.strip_prefix("rtpmap:").and_then(|r| r.split_once(' ')) {
                        last.push_str(&format!(" {codec}"));
                    } else if a.starts_with("candidate:") {
                        last.push_str(" +candidate");
                    }
                }
                None => {}
            }
        }
    }
    out.join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_body_loses_people_and_links() {
        let s = shape(
            &json!({
                "participants": {
                    "8:orgid:1b2c": { "displayName": "Ana Lima", "endpoints": { "0a1b2c3d4e5f": { "state": { "isMuted": true } } } },
                    "8:orgid:9f8e": { "displayName": "Bia" },
                },
                "callEnd": { "code": 0, "phrase": "CallEndReasonLocalUserInitiated", "reason": "see 8:orgid:1b2c" },
                "links": { "leave": "https://x.example/secret" },
                "state": "ana@example.com",
            }),
            0,
        );
        for gone in ["Ana", "Bia", "orgid", "0a1b", "secret", "example"] {
            assert!(!s.contains(gone), "{gone} in {s}");
        }
        assert!(s.contains("isMuted=true") && s.contains("(* ×2)") && s.contains("code=0") && s.contains("CallEndReasonLocalUserInitiated"), "{s}");
    }

    #[test]
    fn an_sdp_keeps_lines_and_codecs_only() {
        let s = sdp_lines("v=0\r\no=- 1 2 IN IP4 10.0.0.7\r\nm=audio 9 X 111\r\nc=IN IP4 10.0.0.7\r\na=rtpmap:111 opus/48000/2\r\na=sendrecv\r\na=candidate:1 1 udp 1 10.0.0.7 5 typ host\r\nm=video 0 X 102\r\na=inactive\r\n");
        assert_eq!(s, "audio opus/48000/2 sendrecv +candidate | video off inactive");
    }
}
