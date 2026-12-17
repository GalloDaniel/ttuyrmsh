//! ttuyrmsh-cli: the `ttuyrmsh` binary. Commands for scripts (`send`,
//! `read`, `search`, `login`…); `mcp` runs ttuyrmsh-mcp's server and no
//! command at all ttuyrmsh-tui's terminal app.

use std::io::{self, BufRead, Write};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use ttuyrmsh_core::reqwest::Client;
use ttuyrmsh_core::chatsvc::{
    http_client, new_client_message_id, ChatClient, ConversationKind, NOTES_ID,
};
use ttuyrmsh_core::session::{self, Session};
use ttuyrmsh_core::profiles::{self, Names};
use ttuyrmsh_core::sync::{ChatSync, Event};
use ttuyrmsh_core::{auth, browser, html};

mod inventory;

use ttuyrmsh_tui::util::{self, desktop_notify, fit, kind_tag, short_time};

#[derive(Parser)]
#[command(name = "ttuyrmsh", version, about = "Minimal Microsoft Teams chat client (unofficial)")]
struct Cli {
    /// No desktop notifications in the TUI
    #[arg(long)]
    no_notify: bool,

    /// Leave the mouse to the terminal (native text selection); F2 toggles it in the TUI
    #[arg(long, global = true)]
    no_mouse: bool,

    /// Show memory use (RSS and its peak) in the TUI's status line
    #[arg(long)]
    stats: bool,

    /// Don't download chat history in the background (for local search)
    #[arg(long)]
    no_backfill: bool,

    /// Image previews in the conversation, from Teams' reduced images, in
    /// terminals that draw images (kitty, WezTerm, Ghostty, foot, Konsole,
    /// iTerm2…); a few MB more. `--previews=halfblocks` draws them with
    /// colored blocks anywhere (coarse)
    #[arg(long, num_args = 0..=1, default_missing_value = "auto", value_parser = ["auto", "halfblocks"])]
    previews: Option<String>,
    /// Without a command, ttuyrmsh opens the terminal UI
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Log in through your browser (or, with --device, with a code on any device)
    Login {
        /// Tenant id or domain; "organizations" works for most work accounts
        #[arg(long, default_value = "organizations")]
        tenant: String,
        /// Paste the redirect URL by hand instead of driving a local Chrome
        #[arg(long)]
        manual: bool,
        /// No browser here: open a page on any device (a phone will do) and
        /// type the code shown. For SSH and machines without a desktop
        #[arg(long, conflicts_with = "manual")]
        device: bool,
    },
    /// Forget the stored session
    Logout,
    /// Show who is logged in and where
    Whoami,
    /// List chats (1:1, group, meeting), most recent first
    Chats {
        /// Also show channels and system threads
        #[arg(long)]
        all: bool,
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: usize,
    },
    /// Print the latest messages of a chat (number from `chats`, `me`, or a conversation id)
    Read {
        chat: String,
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: u32,
    },
    /// Audio calls: Teams' test call (a bot records you and plays it back), or a meeting
    #[cfg(feature = "calls")]
    Call {
        /// Call the test bot
        #[arg(long, conflicts_with = "meeting")]
        test: bool,
        /// Join a meeting: its join link, or its chat (number from `chats`, or id). You only listen, unless --mic
        #[arg(long)]
        meeting: Option<String>,
        /// Join the meeting with the microphone on
        #[arg(long, requires = "meeting")]
        mic: bool,
        /// Send a soft tone instead of the microphone, and play nothing
        #[arg(long, conflicts_with = "mic")]
        tone: bool,
        /// Seconds to stay once the call connects [default: 50 (the bot plays you back from about 25 on), 4 hours in a meeting]
        #[arg(long)]
        seconds: Option<u64>,
        /// Write what happens to this file, without names, ids or links (safe to pass on)
        #[arg(long)]
        log: Option<std::path::PathBuf>,
    },
    /// Follow new messages live (Ctrl+C to stop)
    Watch {
        /// Seconds between checks while push is unavailable (with push, news shows at once)
        #[arg(long, default_value_t = 5)]
        interval: u64,
        /// Also replay messages from the last N minutes
        #[arg(long, default_value_t = 0)]
        since_minutes: u64,
        /// Desktop notifications (notify-send) for messages from others
        #[arg(long)]
        notify: bool,
    },
    /// Join a meeting chat's meeting, or open any chat in Teams web
    Open { chat: String },
    /// Download every chat's history into the cache, at the TUI's gentle pace (resumable; Ctrl+C to stop)
    Backfill,
    /// Count message types and fields in recent chats (no text, names or links: safe to share)
    Inventory {
        /// How many recent chats to look at
        #[arg(long, default_value_t = 30)]
        chats: usize,
        /// Messages per chat (the latest page)
        #[arg(short = 'n', long, default_value_t = 200)]
        limit: u32,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Count the people of your recent 1:1 chats by presence (no names)
    Presence,
    /// An MCP server over stdio, for Claude Code and other agents
    /// (`claude mcp add ttuyrmsh -- ttuyrmsh mcp`)
    Mcp,
    /// Your calendar from now on: what is next, with join links
    Agenda {
        /// How many days ahead
        #[arg(long, default_value_t = 1)]
        days: i64,
        /// Print the events as JSON (for agents: what is next and its link)
        #[arg(long)]
        json: bool,
    },
    /// Your saved messages, the latest saved first
    Saved {
        /// Only those with a due date (set in the TUI's Saved, with t), by
        /// date: overdue first
        #[arg(long)]
        due: bool,
        #[arg(long)]
        json: bool,
    },
    /// Find messages in the local cache (every word, accents ignored), or
    /// with --server in Teams' own search (what was never downloaded too)
    Search {
        #[arg(long, default_value_t = 30)]
        limit: u32,
        /// Ask Teams' search instead of the cache
        #[arg(long)]
        server: bool,
        #[arg(required = true, trailing_var_arg = true)]
        words: Vec<String>,
    },
    /// Send a text message to a chat (prints the new message's id)
    Send {
        chat: String,
        /// Attach a file; repeat for more. Images show in the message; other
        /// files go to your OneDrive, readable by the people in the chat (as Teams does)
        #[arg(long = "file", short = 'f')]
        files: Vec<std::path::PathBuf>,
        /// Leave it to Teams' scheduled send: "10:00", "amanhã 9h",
        /// "fri 14:00", "+2h" (prints the scheduled message's id)
        #[arg(long)]
        at: Option<String>,
        #[arg(trailing_var_arg = true)]
        text: Vec<String>,
    },
    /// Messages waiting in Teams' scheduled send, soonest first
    Scheduled {
        /// Cancel one (its id from this list or from `send --at`)
        #[arg(long)]
        cancel: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Replace the text of one of your messages (id from `send` or `read`)
    Edit {
        chat: String,
        message: String,
        #[arg(required = true, trailing_var_arg = true)]
        text: Vec<String>,
    },
    /// Delete one of your messages
    Delete { chat: String, message: String },
    /// Find people in your organization by name, or by e-mail address
    People {
        query: String,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let http = http_client();
    let Some(cmd) = cli.cmd else {
        return ttuyrmsh_tui::run(http, !cli.no_notify, !cli.no_mouse, cli.stats, !cli.no_backfill, cli.previews.as_deref()).await;
    };
    match cmd {
        Cmd::Login { tenant, manual, device } => {
            if device {
                login_device(&http, &tenant).await
            } else {
                login(&http, &tenant, manual).await
            }
        }
        Cmd::Logout => {
            Session::delete()?;
            println!("session removed");
            Ok(())
        }
        Cmd::Whoami => {
            let s = load(&http).await?;
            println!("{} ({})", s.display_name, s.me);
            println!("chat service: {}", s.chat_service);
            println!("region: {}", s.region.as_deref().unwrap_or("?"));
            Ok(())
        }
        Cmd::Chats { all, limit } => chats(&http, all, limit).await,
        Cmd::Read { chat, limit } => read(&http, &chat, limit).await,
        #[cfg(feature = "calls")]
        Cmd::Call { test: _, meeting: Some(m), mic, tone, seconds, log } => call_meeting(&http, &m, mic, tone, seconds.unwrap_or(4 * 3600), log).await,
        #[cfg(feature = "calls")]
        Cmd::Call { test, tone, seconds, log, .. } => call(&http, test, tone, seconds.unwrap_or(50), log).await,
        Cmd::Watch {
            interval,
            since_minutes,
            notify,
        } => watch(&http, interval, since_minutes, notify).await,
        Cmd::Open { chat } => open(&http, &chat).await,
        Cmd::Send { chat, files, at: Some(at), text } if files.is_empty() => schedule(&http, &chat, &text.join(" "), &at).await,
        Cmd::Send { at: Some(_), .. } => bail!("--at sends text only (no --file)"),
        Cmd::Send { chat, files, at: None, text } => send(&http, &chat, &text.join(" "), &files).await,
        Cmd::Scheduled { cancel, json } => scheduled(&http, cancel.as_deref(), json).await,
        Cmd::Edit { chat, message, text } => edit(&http, &chat, &message, &text.join(" ")).await,
        Cmd::Delete { chat, message } => delete(&http, &chat, &message).await,
        Cmd::People { query, json } => people(&http, &query, json).await,
        Cmd::Backfill => backfill(&http).await,
        Cmd::Presence => presence(&http).await,
        Cmd::Agenda { days, json } => agenda(&http, days, json).await,
        Cmd::Saved { due, json } => saved(&http, due, json).await,
        Cmd::Mcp => ttuyrmsh_mcp::run(http).await,
        Cmd::Search { limit, server, words } => search(&http, &words.join(" "), limit, server).await,
        Cmd::Inventory { chats, limit, json } => inventory::run(&http, chats, limit, json).await,
    }
}

fn open_cache() -> Option<std::sync::Arc<ttuyrmsh_core::cache::Cache>> {
    ttuyrmsh_core::cache::open_or_warn()
}

/// A chat client that writes what it fetches to the disk cache.
fn client_for(http: &Client, s: &Session) -> ChatClient {
    let client = ChatClient::new(http.clone(), s);
    match open_cache() {
        Some(c) => client.with_cache(c),
        None => client,
    }
}

/// `ttuyrmsh backfill`: the TUI's background backfill, in the foreground.
async fn backfill(http: &Client) -> Result<()> {
    use ttuyrmsh_core::backfill;
    let cache = open_cache().ok_or_else(|| anyhow!("no disk cache to fill"))?;
    let mut s = load(http).await?;
    // the chat list first: the backfill works from the cached one
    client_for(http, &s).conversations().await?;
    let mut backoff = Duration::from_secs(30);
    loop {
        s.ensure_fresh(http).await?;
        let client = ChatClient::new(http.clone(), &s).with_cache(cache.clone());
        match backfill::step(&client, &cache).await {
            Ok(p) => {
                eprint!("\rhistory {}% ({}/{} chats complete)", p.percent(), p.done, p.total);
                if p.complete() {
                    eprintln!();
                    return Ok(());
                }
                backoff = Duration::from_secs(30);
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            Err(e) if backfill::is_throttle(&e) => {
                eprintln!("\nthe service asks to slow down; waiting {}s", backoff.as_secs());
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(600));
            }
            Err(e) => return Err(e),
        }
    }
}

pub(crate) async fn load(http: &Client) -> Result<Session> {
    let mut s = Session::load()?;
    s.ensure_fresh(http).await?;
    Ok(s)
}


async fn login(http: &Client, tenant: &str, manual: bool) -> Result<()> {
    let pkce = auth::Pkce::new();
    let url = auth::authorize_url(tenant, &pkce);
    let redirect = if manual {
        println!("1. Log in on the browser page that is opening (or open this URL yourself):\n\n{url}\n");
        println!("2. You will land on a blank page that redirects away after 3 seconds.");
        println!("   Copy its full URL (it contains `code=`) before that and paste it here:");
        util::open_url(&url);
        print!("> ");
        io::stdout().flush()?;
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line)?;
        line
    } else {
        println!("Log in on the browser window that is opening; it closes by itself when done.");
        browser::capture_redirect(&url, Duration::from_secs(600)).await?
    };
    let code = auth::extract_code(&redirect)?;
    let tokens = auth::redeem_code(http, tenant, &code, &pkce.verifier).await?;
    let s = Session::from_oauth(http, tenant, tokens).await?;
    s.save()?;
    println!("\nLogged in as {} ({})", s.display_name, s.me);
    Ok(())
}

async fn login_device(http: &Client, tenant: &str) -> Result<()> {
    let code = auth::device_code_start(http, tenant).await?;
    println!("On any device (your phone will do), open\n\n    {}\n\nand enter the code\n\n    {}\n", code.verification_uri, code.user_code);
    println!("Waiting for you to finish there (the code lasts {} minutes)…", code.expires_in / 60);
    let tokens = auth::device_code_wait(http, tenant, &code).await?;
    let s = Session::from_oauth(http, tenant, tokens).await?;
    s.save()?;
    println!("\nLogged in as {} ({})", s.display_name, s.me);
    Ok(())
}

fn last_list_path() -> Result<std::path::PathBuf> {
    Ok(session::cache_dir()?.join("last_chats.json"))
}

/// "3" -> id of the 3rd chat in the last `ttuyrmsh chats` output; "me" -> your
/// Notes chat; anything else is taken as a conversation id.
fn resolve_chat(arg: &str) -> Result<String> {
    if matches!(arg, "me" | "notes") {
        return Ok(NOTES_ID.to_string());
    }
    if let Ok(n) = arg.parse::<usize>() {
        let data = std::fs::read(last_list_path()?)
            .context("no previous `ttuyrmsh chats` listing to take numbers from")?;
        let ids: Vec<String> = serde_json::from_slice(&data)?;
        return ids
            .get(n.wrapping_sub(1))
            .cloned()
            .ok_or_else(|| anyhow!("no chat #{n} in the last listing"));
    }
    Ok(arg.to_string())
}

async fn presence(http: &Client) -> Result<()> {
    let mut s = load(http).await?;
    let client = client_for(http, &s);
    let mut mris: Vec<String> = client
        .conversations()
        .await?
        .iter()
        .filter(|c| c.kind() == ConversationKind::OneOnOne)
        .filter_map(|c| c.other_member(&s.me))
        .collect();
    mris.sort();
    mris.dedup();
    let mut counts = std::collections::BTreeMap::new();
    for batch in mris.chunks(100) {
        let found = ttuyrmsh_core::teams::presence(http, &mut s, batch).await?;
        for p in found.values() {
            let what = if p.out_of_office { format!("{} (out of office)", p.availability) } else { p.availability.clone() };
            *counts.entry(what).or_insert(0) += 1;
        }
        *counts.entry("(no answer)".to_string()).or_insert(0) += batch.len() - found.len();
    }
    println!("{} people", mris.len());
    for (what, n) in counts {
        println!("{n:5}  {what}");
    }
    Ok(())
}

async fn chats(http: &Client, all: bool, limit: usize) -> Result<()> {
    let s = load(http).await?;
    let client = client_for(http, &s);
    let convs: Vec<_> = client
        .conversations()
        .await?
        .into_iter()
        .filter(|c| {
            all || !matches!(c.kind(), ConversationKind::System | ConversationKind::Channel)
        })
        .take(limit)
        .collect();

    let mut names = Names::load();
    let wanted = convs.iter().filter_map(|c| c.other_member(&s.me));
    if let Err(e) = names.resolve(http, &s, wanted).await {
        eprintln!("warning: could not fetch names: {e:#}");
    }

    let ids: Vec<&str> = convs.iter().map(|c| c.id.as_str()).collect();
    session::write_private(&last_list_path()?, &serde_json::to_vec(&ids)?)?;
    for (i, c) in convs.iter().enumerate() {
        let preview = c
            .last_message
            .as_ref()
            .filter(|m| m.is_chat())
            .map(|m| {
                let text = m.preview();
                let who = if m.sender_mri() == Some(s.me.as_str()) {
                    Some("you".to_string())
                } else if c.kind() != ConversationKind::OneOnOne {
                    m.imdisplayname
                        .as_deref()
                        .and_then(|n| n.split_whitespace().next())
                        .map(str::to_string)
                } else {
                    None
                };
                match who {
                    Some(w) => format!("{w}: {text}"),
                    None => text,
                }
            })
            .unwrap_or_default();
        println!(
            "{:>3}  {}  {:<11}  {}  {}",
            i + 1,
            kind_tag(c.kind()),
            short_time(c.last_activity()),
            fit(&c.title(&s.me, &names), 30),
            fit(&preview, 60).trim_end()
        );
    }
    Ok(())
}

async fn read(http: &Client, chat: &str, limit: u32) -> Result<()> {
    let s = load(http).await?;
    let id = resolve_chat(chat)?;
    let client = client_for(http, &s);
    let msgs = client.messages(&id, limit).await?;
    // quotes whose author is the "Display Name" placeholder: the names of their MRIs
    let mut names = Names::load();
    let quoted = msgs.iter().flat_map(|m| html::placeholder_quote_mris(m.content.as_deref().unwrap_or("")));
    let _ = names.resolve(http, &s, quoted.filter(|q| *q != s.me).collect::<Vec<_>>()).await;
    let name_of = |mri: &str| if mri == s.me { Some("me".to_string()) } else { names.get(mri).map(str::to_string) };
    for m in msgs {
        if !m.is_chat() {
            continue;
        }
        let who = if m.sender_mri() == Some(s.me.as_str()) {
            "me".to_string()
        } else {
            m.imdisplayname.clone().unwrap_or_else(|| "?".into())
        };
        let mut body = match m.card_html() {
            Some(card) => html::to_plain(&card),
            None => html::to_plain(&html::name_quote_authors(m.content.as_deref().unwrap_or(""), name_of)),
        };
        for f in m.files() {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(&format!("📎 {}", f.name));
        }
        println!("[{}] {}: {}", short_time(m.time()), who, body);
    }
    Ok(())
}

/// `people`: an address goes straight to its person, anything else to the
/// search of Teams' "new chat" box.
async fn people(http: &Client, query: &str, json: bool) -> Result<()> {
    let s = load(http).await?;
    let q = query.trim();
    let is_address = q.contains('@') && !q.contains(char::is_whitespace);
    let mut found = if is_address { profiles::fetch_by_email(http, &s, &[q.to_string()]).await? } else { Vec::new() };
    let via = if found.is_empty() {
        found = profiles::search(http, &s, q).await?;
        "search"
    } else {
        "address"
    };
    if json {
        let list: Vec<_> = found
            .iter()
            .map(|p| serde_json::json!({ "mri": p.mri, "name": p.display_name, "email": p.email, "title": p.job_title, "department": p.department, "via": via }))
            .collect();
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    if found.is_empty() {
        println!("nobody found");
    }
    for p in &found {
        let extra: Vec<&str> = [p.job_title.as_deref(), p.department.as_deref()].into_iter().flatten().filter(|x| !x.is_empty()).collect();
        println!(
            "{}  <{}>  {}{}",
            p.display_name.as_deref().unwrap_or("?"),
            p.email.as_deref().unwrap_or(""),
            p.mri,
            if extra.is_empty() { String::new() } else { format!("  ({})", extra.join(", ")) }
        );
    }
    Ok(())
}

async fn send(http: &Client, chat: &str, text: &str, files: &[std::path::PathBuf]) -> Result<()> {
    if text.trim().is_empty() && files.is_empty() {
        bail!("empty message");
    }
    let mut s = load(http).await?;
    let id = resolve_chat(chat)?;
    let mut body = if text.trim().is_empty() { String::new() } else { html::from_markdown(text) };
    let mut shared = Vec::new();
    let client = client_for(http, &s);
    let mut readers: Option<Vec<String>> = None;
    for f in files {
        let bytes = std::fs::read(f).with_context(|| format!("reading {}", f.display()))?;
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        if ttuyrmsh_core::upload::image_kind(&bytes).is_some() {
            body.push_str(&ttuyrmsh_core::upload::image(http, &s, &id, &name, bytes).await?);
        } else {
            // other files: your OneDrive, the people in the chat may read them
            if readers.is_none() {
                readers = Some(ttuyrmsh_core::share::readers(&client.thread_info(&id).await?.members, &s.me));
            }
            let token = s.token_for(http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?;
            eprintln!("uploading {name}…");
            shared.push(ttuyrmsh_core::share::file(http, &token, &name, bytes, readers.as_deref().unwrap_or_default()).await?);
        }
    }
    let props = if shared.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::json!({ "files": serde_json::Value::Array(shared).to_string() })
    };
    let sent = client.send_with_properties(&id, &body, &s.display_name, &new_client_message_id(), props).await?;
    match sent {
        Some(mid) => println!("sent (message {mid})"),
        None => println!("sent"),
    }
    Ok(())
}

/// `send --at`: the text to Teams' scheduled send.
async fn schedule(http: &Client, chat: &str, text: &str, at: &str) -> Result<()> {
    if text.trim().is_empty() {
        bail!("empty message");
    }
    let now = chrono::Local::now();
    let when = ttuyrmsh_core::due::parse_when(at, now.naive_local())
        .and_then(|t| t.and_local_timezone(chrono::Local).earliest())
        .ok_or_else(|| anyhow::anyhow!("\"{at}\" is not a time: 10:00, amanhã 9h, fri 14:00, 20/12 8:00, +2h"))?;
    let s = load(http).await?;
    let id = resolve_chat(chat)?;
    let client = client_for(http, &s);
    let draft = client.schedule(&id, &s.me, &s.display_name, &html::from_markdown(text), "[]", &new_client_message_id(), when.to_utc()).await?;
    println!("scheduled for {} (id {draft}; `ttuyrmsh scheduled --cancel {draft}` cancels it)", when.format("%a %d/%m %H:%M"));
    Ok(())
}

/// `ttuyrmsh scheduled [--cancel ID]`.
async fn scheduled(http: &Client, cancel: Option<&str>, json: bool) -> Result<()> {
    let s = load(http).await?;
    let client = client_for(http, &s);
    if let Some(id) = cancel {
        client.cancel_scheduled(id).await?;
        println!("cancelled: it will not be sent");
        return Ok(());
    }
    let list = client.scheduled().await?;
    if json {
        let out: Vec<serde_json::Value> = list.iter().map(|x| serde_json::json!({ "id": x.id, "chat": x.conv, "send_at": x.send_at.to_rfc3339(), "text": html::to_plain(&x.html) })).collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else if list.is_empty() {
        println!("nothing scheduled");
    } else {
        for x in &list {
            println!("{}  {}  {}", x.send_at.with_timezone(&chrono::Local).format("%a %d/%m %H:%M"), x.id, html::to_plain(&x.html).replace('\n', " "));
            println!("    {}", x.conv);
        }
    }
    Ok(())
}

async fn search(http: &Client, query: &str, limit: u32, server: bool) -> Result<()> {
    let cache = open_cache().ok_or_else(|| anyhow::anyhow!("the cache could not be opened"))?;
    let me = Session::load().map(|s| s.me).unwrap_or_default();
    let names = Names::load();
    let titles: std::collections::HashMap<String, String> = cache
        .conversations(5000)?
        .into_iter()
        .map(|c| (c.id.clone(), c.title(&me, &names)))
        .collect();
    let found = if server {
        let mut session = Session::load()?;
        session.ensure_fresh(http).await?;
        let mut found = Vec::new();
        while (found.len() as u32) < limit {
            let page = ttuyrmsh_core::search::messages(http, &mut session, query, None, found.len() as u32, (limit - found.len() as u32).min(25)).await?;
            let done = page.messages.is_empty() || (found.len() + page.messages.len()) as u64 >= page.total;
            found.extend(page.messages);
            if done {
                break;
            }
        }
        found
    } else {
        while cache.index_some(5000)? {}
        cache.search(query, limit)?
    };
    for (conv, m) in &found {
        let who = if m.sender_mri() == Some(me.as_str()) { "me".to_string() } else { m.imdisplayname.clone().unwrap_or_else(|| "?".into()) };
        let text: String = html::to_plain(m.content.as_deref().unwrap_or("")).split_whitespace().collect::<Vec<_>>().join(" ");
        let text: String = text.chars().take(160).collect();
        println!("[{}] {} · {}: {}", short_time(m.time()), titles.get(conv).map(String::as_str).unwrap_or("?"), who, text);
    }
    if found.is_empty() && server {
        println!("nothing found");
    } else if found.is_empty() {
        println!("nothing found (the cache has what the TUI and `backfill` downloaded; --server asks Teams)");
    }
    Ok(())
}

/// Your events from the start of today to `days` ahead (kept in the cache
/// for the TUI's agenda), as lines or JSON.
/// `ttuyrmsh saved [--due]`: Teams' saved messages, with our due dates.
async fn saved(http: &Client, only_due: bool, json: bool) -> Result<()> {
    use ttuyrmsh_core::due;
    let mut session = Session::load()?;
    session.ensure_fresh(http).await?;
    let client = client_for(http, &session);
    let names = Names::load();
    let dues: std::collections::HashMap<String, chrono::NaiveDate> = open_cache()
        .and_then(|c| c.own("due").ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, d)| Some((k, chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok()?)))
        .collect();
    let mut refs: Vec<(Option<chrono::NaiveDate>, ttuyrmsh_core::chatsvc::SavedRef)> =
        client.saved().await?.into_iter().map(|r| (dues.get(&due::key(&r.conversation, &r.message_id)).copied(), r)).collect();
    if only_due {
        refs.retain(|(d, _)| d.is_some());
        refs.sort_by_key(|(d, _)| *d);
    }
    let today = chrono::Local::now().date_naive();
    let mut out = Vec::new();
    for (d, r) in refs.iter().take(100) {
        let m = client.message(&r.conversation, &r.message_id).await.ok();
        let who = m.as_ref().and_then(|m| m.imdisplayname.clone().filter(|n| !n.is_empty()).or_else(|| m.sender_mri().and_then(|s| names.get(s)).map(str::to_string))).unwrap_or_default();
        let text = m.as_ref().map(|m| m.preview()).unwrap_or_default();
        let status = d.map(|d| due::status(d, today).1);
        if json {
            out.push(serde_json::json!({ "chat": r.conversation, "message_id": r.message_id, "from": who, "text": text, "due": d.map(|d| d.to_string()), "status": status }));
        } else {
            let lead = status.map(|s| format!("[{s}] ")).unwrap_or_default();
            println!("{lead}{who}: {}", text.replace('\n', " "));
            println!("    {} {}", r.conversation, r.message_id);
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else if refs.is_empty() {
        println!("{}", if only_due { "no saved message has a due date (set one in the TUI: Saved, t)" } else { "nothing saved" });
    }
    Ok(())
}

async fn agenda(http: &Client, days: i64, json: bool) -> Result<()> {
    use ttuyrmsh_core::calendar;
    let mut session = Session::load()?;
    session.ensure_fresh(http).await?;
    let token = session.token_for(http, ttuyrmsh_core::share::GRAPH_RESOURCE).await?;
    let today = chrono::Local::now().date_naive().and_hms_opt(0, 0, 0).unwrap().and_local_timezone(chrono::Local).unwrap().with_timezone(&chrono::Utc);
    let (from, to) = (today, today + chrono::Duration::days(days.max(1)));
    let found = calendar::events(http, &token, from, to).await?;
    if let Some(cache) = open_cache() {
        let rows: Vec<_> = found.iter().map(|(e, raw)| (e.id.clone(), e.start.timestamp_millis(), e.end.timestamp_millis(), raw.clone())).collect();
        let _ = cache.put_events(from.timestamp_millis(), to.timestamp_millis(), &rows);
    }
    let now = chrono::Utc::now();
    let events: Vec<&calendar::Event> = found.iter().map(|(e, _)| e).filter(|e| e.end > now && !e.cancelled).collect();
    if json {
        let out: Vec<serde_json::Value> = events
            .iter()
            .map(|e| {
                serde_json::json!({
                    "subject": e.subject, "start": e.start.to_rfc3339(), "end": e.end.to_rfc3339(), "all_day": e.all_day,
                    "response": e.response.as_str(), "show_as": e.show_as, "organizer": e.organizer, "location": e.location,
                    "join_url": e.join_url, "chat": e.chat, "id": e.id,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    let mut day = None;
    for e in &events {
        let start = e.start.with_timezone(&chrono::Local);
        // an all-day event under way shows today
        let on = e.day().max(chrono::Local::now().date_naive());
        if day != Some(on) {
            day = Some(on);
            println!("{}", on.format("%a %d/%m"));
        }
        let when = if e.all_day { "all day    ".to_string() } else { format!("{}–{}", start.format("%H:%M"), e.end.with_timezone(&chrono::Local).format("%H:%M")) };
        let now_mark = if e.start <= now { "▶" } else { " " };
        println!(" {now_mark}{when} {} {}{}", e.response.mark(), e.subject, if e.organizer.is_empty() || e.response == calendar::Response::Organizer { String::new() } else { format!(" · {}", e.organizer) });
        if let Some(u) = &e.join_url {
            println!("              {u}");
        }
    }
    if events.is_empty() {
        println!("nothing on your calendar");
    }
    Ok(())
}

async fn edit(http: &Client, chat: &str, message: &str, text: &str) -> Result<()> {
    if text.trim().is_empty() {
        bail!("empty message: use `delete` to remove it");
    }
    let s = load(http).await?;
    let id = resolve_chat(chat)?;
    client_for(http, &s).edit(&id, message, &html::from_markdown(text), &s.display_name, "[]").await?;
    println!("edited");
    Ok(())
}

async fn delete(http: &Client, chat: &str, message: &str) -> Result<()> {
    let s = load(http).await?;
    let id = resolve_chat(chat)?;
    client_for(http, &s).delete(&id, message).await?;
    println!("deleted");
    Ok(())
}

#[cfg(feature = "calls")]
async fn call(http: &Client, test: bool, tone: bool, seconds: u64, log: Option<std::path::PathBuf>) -> Result<()> {
    let log = call_log(log)?;
    use ttuyrmsh_call::Source;
    if !test {
        anyhow::bail!("say which: ttuyrmsh call --test, or ttuyrmsh call --meeting <link or chat>");
    }
    let mut s = load(http).await?;
    s.ensure_fresh(http).await?;
    let ic3_token = s.token_for(http, ttuyrmsh_core::trouter::IC3_RESOURCE).await?;
    // our chat with the test bot, if there is one (Teams makes it on the first test call)
    let chat = ChatClient::new(http.clone(), &s);
    let mut echo_thread = None;
    for id in ttuyrmsh_call::echo_thread_ids(&s.me) {
        if chat.thread_info(&id).await.is_ok() {
            echo_thread = Some(id);
            break;
        }
    }
    if echo_thread.is_none() {
        eprintln!("· making your chat with the test bot (once, as Teams does)");
        chat.create_echo_chat(&s.me).await?;
        for id in ttuyrmsh_call::echo_thread_ids(&s.me) {
            if chat.thread_info(&id).await.is_ok() {
                echo_thread = Some(id);
                break;
            }
        }
    }
    let me = ttuyrmsh_call::Me { mri: s.me.clone(), display_name: s.display_name.clone(), skype_token: s.skype_token.clone(), ic3_token, echo_thread };
    let source = if tone { Source::Tone } else { Source::Device };
    eprintln!("test call (Enter: microphone on/off · Ctrl+C hangs up)");
    ttuyrmsh_call::test_call(http.clone(), me, source, Duration::from_secs(seconds), call_keys(), log, call_news).await
}

#[cfg(feature = "calls")]
async fn call_meeting(http: &Client, which: &str, mic: bool, tone: bool, seconds: u64, log: Option<std::path::PathBuf>) -> Result<()> {
    let log = call_log(log)?;
    use ttuyrmsh_call::{Meeting, Source};
    let mut s = load(http).await?;
    s.ensure_fresh(http).await?;
    let url = if which.starts_with("https://") {
        which.to_string()
    } else {
        ChatClient::new(http.clone(), &s).meeting_join_url(&resolve_chat(which)?).await?.context("this chat has no meeting")?
    };
    let meeting = Meeting::from_join_url(&url).context("not a meeting link I can read")?;
    let ic3_token = s.token_for(http, ttuyrmsh_core::trouter::IC3_RESOURCE).await?;
    let me = ttuyrmsh_call::Me { mri: s.me.clone(), display_name: s.display_name.clone(), skype_token: s.skype_token.clone(), ic3_token, echo_thread: None };
    let source = if tone { Source::Tone } else { Source::Device };
    eprintln!("meeting, microphone {} (Enter: on/off · Ctrl+C leaves)", if mic { "ON" } else { "off" });
    ttuyrmsh_call::join_meeting(http.clone(), me, &meeting, source, !mic, Duration::from_secs(seconds), call_keys(), log, call_news).await
}

#[cfg(feature = "calls")]
fn call_log(path: Option<std::path::PathBuf>) -> Result<ttuyrmsh_call::Log> {
    path.map_or(Ok(ttuyrmsh_call::Log::default()), |p| ttuyrmsh_call::Log::to_file(&p))
}

/// The keys of a call: Enter turns the microphone on and off, Ctrl+C hangs up.
#[cfg(feature = "calls")]
fn call_keys() -> ttuyrmsh_call::Commands {
    use ttuyrmsh_call::Command;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let keys = tx.clone();
    // a thread of its own: a read waiting for Enter must not hold the exit
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            if line.is_err() || keys.send(Command::ToggleMute).is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = tx.send(Command::HangUp);
    });
    rx
}

#[cfg(feature = "calls")]
fn call_news(u: ttuyrmsh_call::Update) {
    use ttuyrmsh_call::Update;
    match u {
        Update::Step(s) => eprintln!("· {s}"),
        Update::Counts(c) => eprintln!(
            "  sent {} · received {} packets ({} KB) · level {:.2} · energy {:.3}",
            c.packets_sent,
            c.packets_received,
            c.bytes_received / 1024,
            c.level_in,
            c.energy_in
        ),
        Update::Muted(m) => eprintln!("· microphone {}", if m { "off" } else { "ON" }),
        Update::Ended(why) => eprintln!("call ended: {why}"),
    }
}

async fn watch(http: &Client, interval: u64, since_minutes: u64, notify: bool) -> Result<()> {
    use ttuyrmsh_core::trouter::{self, Push};
    let session = std::sync::Arc::new(tokio::sync::Mutex::new(load(http).await?));
    let me = session.lock().await.me.clone();
    let mut names = Names::load();
    let start = chrono::Utc::now().timestamp_millis() as u64 - since_minutes * 60_000;
    let mut sync = ChatSync::new(start);
    let base = Duration::from_secs(interval.max(1));
    let mut delay = base;
    eprintln!("watching for new messages (Ctrl+C to stop)");
    let cache = open_cache();

    // push wakes the loop as things happen; polling stays as a safety net
    let (ptx, mut prx) = tokio::sync::mpsc::unbounded_channel();
    let tokens = {
        let (session, http) = (session.clone(), http.clone());
        move || {
            let (session, http) = (session.clone(), http.clone());
            async move {
                let mut s = session.lock().await;
                s.ensure_fresh(&http).await?;
                let ic3 = s.token_for(&http, trouter::IC3_RESOURCE).await?;
                anyhow::Ok((s.skype_token.clone(), ic3))
            }
        }
    };
    // its own endpoint, so a TUI running at the same time keeps its push
    tokio::spawn(trouter::keep_up(http.clone(), trouter::endpoint_id("endpoint_id_watch"), tokens, ptx, None));
    let mut pushed: Option<bool> = None;
    let on_push = |p: Push, pushed: &mut Option<bool>| -> bool {
        match p {
            Push::Up(_) => {
                if *pushed != Some(true) {
                    eprintln!("push connected: new messages show as they arrive");
                }
                *pushed = Some(true);
                true
            }
            Push::Down(why) => {
                if *pushed != Some(false) {
                    eprintln!("push unavailable ({why}): checking every {}s", base.as_secs());
                }
                *pushed = Some(false);
                false
            }
            Push::Event(body) if trouter::incoming_call(&body).is_some() => {
                if let Some(c) = trouter::incoming_call(&body) {
                    let who = if c.name.is_empty() { c.from.clone() } else { c.name.clone() };
                    let kind = if c.video { "video call" } else { "call" };
                    println!("📞 {who} is calling you ({kind}): answer in Teams");
                    if notify {
                        ttuyrmsh_core::notify::desktop_notify(&format!("📞 {who} is calling you"), "", &format!("{kind} · answer in Teams"));
                    }
                }
                false
            }
            // typing is for the TUI
            Push::Event(body) => trouter::typing(&body).is_none() && ttuyrmsh_core::teams::presence_push(&body).is_none(),
        }
    };

    loop {
        let result = async {
            let client = {
                let mut s = session.lock().await;
                s.ensure_fresh(http).await?;
                ChatClient::new(http.clone(), &s)
            };
            let client = match &cache {
                Some(c) => client.with_cache(c.clone()),
                None => client,
            };
            sync.tick(&client).await
        }
        .await;
        match result {
            Ok(events) => {
                delay = base;
                // `watch` prints what arrives; changes to old messages and
                // reads elsewhere are for the TUI
                let events: Vec<_> = events
                    .into_iter()
                    .filter_map(|e| match e {
                        Event::NewMessage { conversation, message } if message.is_chat() => Some((conversation, message)),
                        _ => None,
                    })
                    .collect();
                let wanted: Vec<String> =
                    events.iter().filter_map(|(conversation, _)| conversation.other_member(&me)).collect();
                if !wanted.is_empty() {
                    let s = session.lock().await.clone();
                    let _ = names.resolve(http, &s, wanted).await;
                }
                for (conversation, message) in events {
                    let mine = message.sender_mri() == Some(me.as_str());
                    let title = conversation.title(&me, &names);
                    let who = if mine {
                        "me".to_string()
                    } else {
                        message.imdisplayname.clone().unwrap_or_else(|| "?".into())
                    };
                    let body = html::to_plain(message.content.as_deref().unwrap_or(""));
                    println!(
                        "[{}] {} | {}: {}",
                        short_time(message.time()),
                        title,
                        who,
                        body
                    );
                    if notify && !mine {
                        desktop_notify(&title, &who, &message.preview());
                    }
                }
            }
            Err(e) => {
                delay = (delay * 2).min(Duration::from_secs(120));
                eprintln!("warning: {e:#} (retrying in {}s)", delay.as_secs());
            }
        }
        // until the next check is due, or push says something happened
        let wait = if delay > base { delay } else if pushed == Some(true) { POLL_PUSHED.max(base) } else { base };
        let due = tokio::time::sleep(wait);
        tokio::pin!(due);
        loop {
            tokio::select! {
                _ = &mut due => break,
                Some(p) = prx.recv() => {
                    if on_push(p, &mut pushed) {
                        break;
                    }
                }
            }
        }
        // a burst of events makes one check
        while let Ok(p) = prx.try_recv() {
            on_push(p, &mut pushed);
        }
    }
}

/// `watch` with push connected: polling is only a safety net.
const POLL_PUSHED: Duration = Duration::from_secs(30);


async fn open(http: &Client, chat: &str) -> Result<()> {
    let s = load(http).await?;
    let id = resolve_chat(chat)?;
    let client = client_for(http, &s);
    let conv = client
        .conversations()
        .await?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| anyhow!("chat not found in your recent conversations"))?;
    let join = if conv.kind() == ConversationKind::Meeting {
        client.meeting_join_url(&conv.id).await?
    } else {
        None
    };
    let url = join.unwrap_or_else(|| conv.web_url());
    println!("{url}");
    if !browser::open_app(&url)? {
        util::open_url(&url);
    }
    Ok(())
}
