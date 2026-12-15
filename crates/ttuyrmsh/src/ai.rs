//! AI help through Claude Code in non-interactive mode (`claude -p`): the
//! user's own login, no API key, a process only while it answers. Plain
//! asks (a summary, a rewrite) run with no tools and keep no session; the
//! talkback keeps one Claude Code conversation per chat, resumed each turn,
//! reading the chat through `ttuyrmsh mcp` with read-only tools.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// The command: `TTUYRMSH_CLAUDE` when set, else `claude` on the PATH.
fn claude() -> String {
    std::env::var("TTUYRMSH_CLAUDE").ok().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| "claude".into())
}

/// What the talkback may use without asking (`claude -p` cannot ask):
/// reading the chat and the project, nothing that writes or sends.
pub const READ_ONLY_TOOLS: &[&str] = &[
    "mcp__ttuyrmsh__read_chat",
    "mcp__ttuyrmsh__search_messages",
    "mcp__ttuyrmsh__list_chats",
    "mcp__ttuyrmsh__agenda",
    "mcp__ttuyrmsh__whoami",
    "mcp__ttuyrmsh__download_file",
    "Read",
    "Grep",
    "Glob",
];

/// Never, whatever the project allows: only the user sends.
pub const NEVER: &[&str] = &["mcp__ttuyrmsh__send_message", "mcp__ttuyrmsh__react", "mcp__ttuyrmsh__save_draft"];

/// One answer: its text, and the Claude Code session it belongs to.
#[derive(Debug)]
pub struct Answer {
    pub text: String,
    pub session: Option<String>,
}

/// How to run one ask.
#[derive(Default)]
pub struct Ask {
    /// a talkback turn: resume this session (or start it with this id)
    pub session: Option<(String, bool)>,
    /// the folder it runs in (the chat's project)
    pub dir: Option<PathBuf>,
    /// instructions on top of Claude Code's own
    pub system: Option<String>,
    /// the MCP config file that gives it `ttuyrmsh mcp`
    pub mcp: Option<PathBuf>,
}

fn args(a: &Ask) -> Vec<String> {
    let mut v: Vec<String> = vec!["-p".into(), "--output-format".into(), "json".into()];
    match &a.session {
        Some((id, true)) => v.extend(["--resume".into(), id.clone()]),
        Some((id, false)) => v.extend(["--session-id".into(), id.clone()]),
        None => v.extend(["--no-session-persistence".into(), "--tools".into(), String::new()]),
    }
    if let Some(mcp) = &a.mcp {
        v.extend(["--mcp-config".into(), mcp.display().to_string(), "--strict-mcp-config".into()]);
        v.push("--allowedTools".into());
        v.push(READ_ONLY_TOOLS.join(","));
        v.push("--disallowedTools".into());
        v.push(NEVER.join(","));
    }
    if let Some(s) = &a.system {
        v.extend(["--append-system-prompt".into(), s.clone()]);
    }
    v
}

/// Runs `claude -p` with `prompt` on stdin; its answer.
pub async fn ask(prompt: &str, a: &Ask) -> Result<Answer> {
    let (args, dir, prompt) = (args(a), a.dir.clone(), prompt.to_string());
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut cmd = std::process::Command::new(claude());
        cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        let mut child = cmd.spawn().with_context(|| format!("running {} (Claude Code; TTUYRMSH_CLAUDE names another command)", claude()))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(prompt.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        parse(&out.stdout, &out.stderr, out.status.success())
    })
    .await?
}

fn parse(stdout: &[u8], stderr: &[u8], ok: bool) -> Result<Answer> {
    let v: Value = match serde_json::from_slice(stdout) {
        Ok(v) => v,
        Err(_) if !ok => bail!("Claude Code: {}", String::from_utf8_lossy(stderr).lines().last().unwrap_or("failed")),
        Err(e) => return Err(anyhow!("Claude Code's answer: {e}")),
    };
    let text = v["result"].as_str().unwrap_or("").trim().to_string();
    if v["is_error"].as_bool() == Some(true) || (!ok && text.is_empty()) {
        bail!("Claude Code: {}", if text.is_empty() { v["subtype"].as_str().unwrap_or("error") } else { &text });
    }
    Ok(Answer { text, session: v["session_id"].as_str().map(str::to_string) })
}

/// A reply Claude proposes, between `<reply>` and `</reply>`: the rest of
/// the answer and the reply.
pub fn split_reply(text: &str) -> (String, Option<String>) {
    let (Some(a), Some(b)) = (text.find("<reply>"), text.find("</reply>")) else {
        return (text.trim().to_string(), None);
    };
    if b < a {
        return (text.trim().to_string(), None);
    }
    let reply = text[a + "<reply>".len()..b].trim().to_string();
    let rest = format!("{}{}", &text[..a], &text[b + "</reply>".len()..]).trim().to_string();
    (rest, Some(reply).filter(|r| !r.is_empty()))
}

/// The config that gives Claude Code this program's MCP server.
pub fn mcp_config(dir: &Path) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let path = dir.join("talkback-mcp.json");
    let v = serde_json::json!({ "mcpServers": { "ttuyrmsh": { "command": exe, "args": ["mcp"] } } });
    std::fs::write(&path, serde_json::to_vec_pretty(&v)?)?;
    Ok(path)
}

/// The rewrites the message box offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rewrite {
    Clearer,
    Shorter,
    Formal,
    Casual,
    English,
    Portuguese,
}

impl Rewrite {
    pub const ALL: [Rewrite; 6] = [Rewrite::Clearer, Rewrite::Shorter, Rewrite::Formal, Rewrite::Casual, Rewrite::English, Rewrite::Portuguese];

    pub fn label(self) -> &'static str {
        match self {
            Rewrite::Clearer => "Rewrite, clearer",
            Rewrite::Shorter => "Shorten",
            Rewrite::Formal => "More formal",
            Rewrite::Casual => "More casual",
            Rewrite::English => "Translate to English",
            Rewrite::Portuguese => "Translate to Portuguese",
        }
    }

    pub fn prompt(self, draft: &str) -> String {
        let how = match self {
            Rewrite::Clearer => "Rewrite it to be clearer, same language, same meaning",
            Rewrite::Shorter => "Make it shorter, same language, same meaning",
            Rewrite::Formal => "Make the tone more formal, same language",
            Rewrite::Casual => "Make the tone more casual and friendly, same language",
            Rewrite::English => "Translate it to English",
            Rewrite::Portuguese => "Translate it to Brazilian Portuguese",
        };
        format!("This is a chat message about to be sent in Microsoft Teams, in Markdown. {how}. Keep its Markdown, links and @mentions as they are. Answer with the new message only: no preface, no quotes, no explanation.\n\n{draft}")
    }
}

/// What a summary covers: the last N messages, or the last hours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Messages(usize),
    Hours(u32),
}

/// Messages summarized when nothing says how many.
pub const SUMMARY_MESSAGES: usize = 80;
/// At most, whatever the span says.
pub const SUMMARY_MAX: usize = 400;

impl Span {
    /// "" (the default), "50", "50m" (messages), "6h", "3d".
    pub fn parse(s: &str) -> Option<Span> {
        let s = s.trim();
        if s.is_empty() {
            return Some(Span::Messages(SUMMARY_MESSAGES));
        }
        let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
        let n: u32 = n.parse().ok().filter(|n| *n > 0)?;
        match unit.trim() {
            "" | "m" | "msgs" | "messages" => Some(Span::Messages((n as usize).min(SUMMARY_MAX))),
            "h" => Some(Span::Hours(n)),
            "d" => Some(Span::Hours(n.saturating_mul(24))),
            _ => None,
        }
    }

    /// Picks from `msgs` (oldest first; times as RFC 3339) what it covers.
    pub fn pick<'a, M>(self, msgs: &'a [M], time: impl Fn(&M) -> Option<&str>, now: chrono::DateTime<chrono::Utc>) -> &'a [M] {
        let from = match self {
            Span::Messages(n) => msgs.len().saturating_sub(n),
            Span::Hours(h) => {
                let since = now - chrono::Duration::hours(h as i64);
                msgs.iter()
                    .position(|m| time(m).and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).is_some_and(|t| t >= since))
                    .unwrap_or(msgs.len())
            }
        };
        let from = from.max(msgs.len().saturating_sub(SUMMARY_MAX));
        &msgs[from..]
    }

    pub fn label(self, n: usize) -> String {
        match self {
            Span::Messages(_) => format!("the last {n} messages"),
            Span::Hours(h) if h % 24 == 0 => format!("the last {} day{} ({n} messages)", h / 24, if h == 24 { "" } else { "s" }),
            Span::Hours(h) => format!("the last {h} hour{} ({n} messages)", if h == 1 { "" } else { "s" }),
        }
    }
}

/// "[time] Name: text" lines, one per message.
pub fn transcript<'a>(lines: impl Iterator<Item = (String, String, String)> + 'a) -> String {
    lines.map(|(when, who, text)| format!("[{when}] {who}: {}\n", text.replace('\n', " "))).collect()
}

/// A summary's prompt, over a transcript ("[time] Name: text" lines).
pub fn summary_prompt(title: &str, transcript: &str) -> String {
    format!(
        "Summarize this Microsoft Teams chat (\"{title}\") for me, in the language most of it is in: what was discussed, what was decided, what is still open and anything asked of me. Short bullet points, Markdown, no preface.\n\n{transcript}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_and_answers() {
        let plain = args(&Ask::default());
        assert_eq!(plain, ["-p", "--output-format", "json", "--no-session-persistence", "--tools", ""]);
        let turn = args(&Ask { session: Some(("u-1".into(), true)), mcp: Some("/c/m.json".into()), ..Ask::default() });
        assert!(turn.windows(2).any(|w| w == ["--resume", "u-1"]));
        let allowed = &turn[turn.iter().position(|a| a == "--allowedTools").unwrap() + 1];
        assert!(allowed.contains("mcp__ttuyrmsh__read_chat") && !allowed.contains("send_message"));
        assert!(turn[turn.iter().position(|a| a == "--disallowedTools").unwrap() + 1].contains("mcp__ttuyrmsh__send_message"));

        let a = parse(br#"{"type":"result","is_error":false,"result":" done ","session_id":"s1"}"#, b"", true).unwrap();
        assert_eq!((a.text.as_str(), a.session.as_deref()), ("done", Some("s1")));
        assert!(parse(br#"{"is_error":true,"result":"no credit"}"#, b"", true).is_err());
        assert!(parse(b"", b"not logged in", false).unwrap_err().to_string().contains("not logged in"));

        assert_eq!(split_reply("Looks fine.\n<reply>Sim, pode subir!</reply>\nCheck X."), ("Looks fine.\n\nCheck X.".into(), Some("Sim, pode subir!".into())));
        assert_eq!(split_reply("no reply here"), ("no reply here".into(), None));

        assert_eq!(Span::parse(""), Some(Span::Messages(SUMMARY_MESSAGES)));
        assert_eq!((Span::parse("50"), Span::parse("6h"), Span::parse("3d"), Span::parse("x")), (Some(Span::Messages(50)), Some(Span::Hours(6)), Some(Span::Hours(72)), None));
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-14T12:00:00Z").unwrap().to_utc();
        let msgs = ["2026-12-12T09:00:00Z", "2026-12-14T08:00:00Z", "2026-12-14T11:30:00Z"];
        assert_eq!(Span::Hours(6).pick(&msgs, |m| Some(*m), now), &msgs[1..]);
        assert_eq!(Span::Messages(1).pick(&msgs, |m| Some(*m), now), &msgs[2..]);
        assert_eq!(Span::Hours(48).label(3), "the last 2 days (3 messages)");
        assert_eq!(transcript([("10:00".to_string(), "Ana".to_string(), "oi\ntudo bem?".to_string())].into_iter()), "[10:00] Ana: oi tudo bem?\n");
    }
}
