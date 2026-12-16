//! AI help through Claude Code in non-interactive mode (`claude -p`): the
//! user's own login, no API key, a process only while it answers. Plain
//! asks (a summary, a rewrite) run with no tools and keep no session; the
//! talkback keeps one Claude Code conversation per chat, resumed each turn,
//! as able as a new session you would start in the chat's folder: your
//! shell's `claude` (its functions and wrappers too), that folder's
//! settings, CLAUDE.md, skills and MCP servers, plus `ttuyrmsh mcp` to read
//! the chat; what would ask for permission goes to Claude Code's auto mode.
//! Both front-ends use it.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::cache::{Cache, Frame};

/// The command: `TTUYRMSH_CLAUDE` when set, else `claude` on the PATH.
fn claude() -> String {
    std::env::var("TTUYRMSH_CLAUDE").ok().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| "claude".into())
}

/// `claude` with `args`, as a new terminal would run it: through your
/// login shell (`$SHELL -l -i`), so a `claude` function or alias there
/// (choosing an account, a model) applies; `TTUYRMSH_CLAUDE` runs as it
/// is. Without what the session ttuyrmsh may have been started from passes
/// down (a Claude Code one, or a wrapper's): its config folder (another
/// account's), its session marks, its git rules and GitHub token; what your
/// shell's own files set comes back from them.
fn command(args: Vec<String>) -> std::process::Command {
    let shell = std::env::var("SHELL").ok().filter(|s| Path::new(s).is_file());
    let mut cmd = match shell {
        Some(sh) if std::env::var_os("TTUYRMSH_CLAUDE").is_none() => {
            let mut c = std::process::Command::new(sh);
            c.args(["-l", "-i", "-c", "claude \"$@\"", "claude"]).args(args);
            c
        }
        _ => {
            let mut c = std::process::Command::new(claude());
            c.args(args);
            c
        }
    };
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if k.starts_with("CLAUDE") || k.starts_with("GIT_CONFIG_") || k == "GIT_CONFIG_COUNT" || k == "GH_TOKEN" {
            cmd.env_remove(&*k);
        }
    }
    cmd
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
        // with the folder's and your own MCP servers, as a new session
        v.extend(["--mcp-config".into(), mcp.display().to_string()]);
        v.extend(["--permission-mode".into(), "auto".into()]);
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
        let mut cmd = command(args);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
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
    // the shell may say something first: the answer is the last line
    let line = stdout.split(|&b| b == b'\n').rev().find(|l| l.trim_ascii_start().starts_with(b"{")).unwrap_or(stdout);
    let v: Value = match serde_json::from_slice(line) {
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

/// The meta keys of a chat's talkback: its Claude Code session, and the
/// folder it runs in.
pub fn session_key(conv: &str) -> String {
    format!("talkback_session:{conv}")
}

pub fn dir_key(conv: &str) -> String {
    format!("talkback_dir:{conv}")
}

/// A random UUID (v4 layout), for a new Claude Code session.
pub fn new_uuid() -> String {
    use std::hash::{BuildHasher, Hasher};
    let s = std::collections::hash_map::RandomState::new();
    let mut a = s.build_hasher();
    a.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let mut b = s.build_hasher();
    b.write_u64(a.finish());
    let h = format!("{:016x}{:016x}", a.finish(), b.finish());
    format!("{}-{}-4{}-a{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// "~/x" as your home's x.
pub fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(p),
    }
}

/// The config that gives Claude Code `exe mcp` (the TUI's program), in
/// `dir` as `file`.
pub fn mcp_config(dir: &Path, exe: &Path, file: &str) -> Result<PathBuf> {
    let path = dir.join(file);
    let v = serde_json::json!({ "mcpServers": { "ttuyrmsh": { "command": exe, "args": ["mcp"] } } });
    std::fs::write(&path, serde_json::to_vec_pretty(&v)?)?;
    Ok(path)
}

/// What a talkback line asks for: its own commands, or a question.
#[derive(Debug, PartialEq)]
pub enum Talk {
    /// `/dir <folder>`: this chat's talkback runs there
    Dir(PathBuf),
    /// `/dir all <folder>`: every chat's without a folder of its own
    DirAll(PathBuf),
    /// `/new`: the next line starts a new Claude conversation
    New,
    /// `/summary [span]`
    Summary(Span),
    /// anything else, for Claude
    Say,
}

impl Talk {
    /// The line's command; a wrong one is an error saying how it goes.
    pub fn parse(text: &str) -> Result<Talk> {
        let text = text.trim();
        if let Some(path) = text.strip_prefix("/dir") {
            let path = path.trim();
            let (all, path) = match path.strip_prefix("all ") {
                Some(p) => (true, p.trim()),
                None => (false, path),
            };
            let dir = expand_home(path);
            if path.is_empty() || !dir.is_dir() {
                bail!("/dir: no folder {path} (/dir <folder> for this chat, /dir all <folder> for every chat)");
            }
            return Ok(if all { Talk::DirAll(dir) } else { Talk::Dir(dir) });
        }
        if let Some(span) = text.strip_prefix("/summary") {
            return Span::parse(span).map(Talk::Summary).ok_or_else(|| anyhow!("/summary, /summary 50 (messages), /summary 6h or /summary 3d"));
        }
        Ok(if text == "/new" { Talk::New } else { Talk::Say })
    }
}

/// A frame's instructions: who it helps, with which chat.
pub fn talk_system(name: &str, title: &str, conv: &str) -> String {
    format!(
        "You are {name}'s private assistant inside ttuyrmsh, a client for Microsoft Teams. This conversation is about some messages of the Teams chat \"{title}\" (chat id {conv}): {name} framed them, and they come with the first question, and again whenever {name} changes the frame. Read more of the chat with the ttuyrmsh tools (read_chat, search_messages) only when those are not enough. Nothing you write is sent to Teams: only {name} sends. When you propose a reply for the chat, write it once between <reply> and </reply>, in Markdown, ready to send as {name}."
    )
}

/// The question as Claude gets it: the framed messages first when Claude
/// has not seen this span yet.
pub fn frame_prompt(frame: &Frame, transcript: &str, text: &str) -> String {
    if frame.sent == frame.span() {
        return text.to_string();
    }
    let what = if frame.sent.is_empty() { "The messages this is about" } else { "The frame changed; the messages this is about now" };
    format!("{what} (\"[time] Name: text\"):\n\n{transcript}\n{text}")
}

/// One turn in frame `id` (your line already in it): its Claude Code
/// session, resumed (or started), in the chat's folder (else the default
/// one, else `dir`), told about the framed messages (`transcript`) when it
/// has not seen them; its answer and the reply it proposes kept in the
/// frame.
pub async fn talk_frame(cache: &Cache, id: i64, text: &str, transcript: &str, system: String, mcp: PathBuf, dir: Option<PathBuf>) -> Result<()> {
    let frame = cache.frame(id)?.ok_or_else(|| anyhow!("that conversation with Claude was closed"))?;
    let folder = |k: &str| cache.meta(k).ok().flatten().map(PathBuf::from).filter(|d| d.is_dir());
    let dir = folder(&dir_key(&frame.conv)).or_else(|| folder(&dir_key("*"))).or(dir);
    let resume = !frame.session.is_empty();
    let mut sent = frame.clone();
    let mut ask_ = Ask { session: Some((if resume { frame.session.clone() } else { new_uuid() }, resume)), dir, system: Some(system), mcp: Some(mcp) };
    let answer = match ask(&frame_prompt(&frame, transcript, text), &ask_).await {
        // the session is gone (another account, another folder): a new one,
        // told about the messages again
        Err(e) if resume && e.to_string().contains("No conversation found") => {
            sent.sent.clear();
            ask_.session = Some((new_uuid(), false));
            ask(&frame_prompt(&sent, transcript, text), &ask_).await?
        }
        r => r?,
    };
    let session = answer.session.clone().or_else(|| ask_.session.map(|s| s.0)).unwrap_or_default();
    cache.set_frame_session(id, &session, &frame.span())?;
    let (said, reply) = split_reply(&answer.text);
    if !said.is_empty() {
        cache.add_frame_line(&frame, "claude", &said)?;
    }
    if let Some(r) = reply {
        cache.add_frame_line(&frame, "draft", &r)?;
    }
    Ok(())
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

    /// A frame's turns through a stand-in for Claude Code: the session it
    /// keeps, the folder it runs in, the messages sent only when new,
    /// Claude's line and the reply it proposes.
    #[cfg(unix)]
    #[test]
    fn talks_in_a_frame() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ttuyrmsh-talk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("claude");
        // it answers with its folder, arguments and how many lines it got
        std::fs::write(&fake, "#!/bin/sh\nn=$(wc -l)\nprintf '{\"result\":\"in %s: %s (%s)\\\\n<reply>Oi, Ana!</reply>\",\"session_id\":\"s-9\"}' \"$(pwd)\" \"$1 $4 $5\" $n\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("TTUYRMSH_CLAUDE", &fake);
        let cache = Cache::in_memory().unwrap();
        cache.set_meta(&dir_key("*"), &dir.display().to_string()).unwrap();
        let f = cache.open_frame("19:a", 10).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let said = |text| rt.block_on(talk_frame(&cache, f.id, text, "[10:00] Ana: a\n[10:01] Ana: b\n", talk_system("Mia", "Ana", "19:a"), dir.join("m.json"), None)).unwrap();
        said("what does Ana want?");
        said("and then?");
        cache.set_frame_span(f.id, 5, 10).unwrap();
        said("now?");
        std::env::remove_var("TTUYRMSH_CLAUDE");
        let lines = cache.privates("19:a").unwrap();
        assert!(lines.iter().all(|p| p.frame == Some(f.id)));
        let roles: Vec<&str> = lines.iter().map(|p| p.role.as_str()).collect();
        assert_eq!(roles, ["claude", "draft", "claude", "draft", "claude", "draft"]);
        // a new session told about the messages; resumed, told only when they change
        assert!(lines[0].text.starts_with(&format!("in {}: -p --session-id", dir.display())), "{}", lines[0].text);
        assert!(lines[0].text.ends_with("(5)") && lines[2].text.ends_with("-p --resume s-9 (0)") && lines[4].text.ends_with("(5)"), "{lines:?}");
        assert_eq!(lines[1].text, "Oi, Ana!");
        let f = cache.frame(f.id).unwrap().unwrap();
        assert_eq!((f.session.as_str(), f.sent.as_str()), ("s-9", "5-10"));
        let _ = std::fs::remove_dir_all(&dir);
    }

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
        assert_eq!(Talk::parse("/new").unwrap(), Talk::New);
        assert_eq!(Talk::parse(" /summary 6h").unwrap(), Talk::Summary(Span::Hours(6)));
        assert!(Talk::parse("/summary x").is_err() && Talk::parse("/dir /no/such/folder").is_err());
        assert_eq!(Talk::parse("/dir /").unwrap(), Talk::Dir("/".into()));
        assert_eq!(Talk::parse("/dir all /").unwrap(), Talk::DirAll("/".into()));
        // what a shell says before the answer is left out
        assert_eq!(parse(b"zsh: no job control\n{\"result\":\"ok\"}\n", b"", true).unwrap().text, "ok");
        assert_eq!(Talk::parse("what does Ana want?").unwrap(), Talk::Say);
        let u = new_uuid();
        assert_eq!((u.len(), &u[14..15], &u[19..20]), (36, "4", "a"));
        assert_eq!(transcript([("10:00".to_string(), "Ana".to_string(), "oi\ntudo bem?".to_string())].into_iter()), "[10:00] Ana: oi tudo bem?\n");
    }
}
