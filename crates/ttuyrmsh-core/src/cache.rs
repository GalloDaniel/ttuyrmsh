//! The disk cache: conversations and messages as the service sent them,
//! in SQLite, so memory only needs what is on screen.
//!
//! - `~/.local/share/ttuyrmsh/cache.db`, mode 0600: it holds work chats.
//! - Raw JSON, deflate-compressed: a field read later is a re-parse, not a
//!   new download. A few columns (ids, version, sender, type) for queries.
//! - Every version the sync sees is kept: when a message changes, the
//!   previous raw JSON moves to `message_versions` (edit history, deleted
//!   content).
//! - Small page cache, no mmap: the cache must not cost RAM.
//!
//! Writes never break the app: callers ignore errors (worst case, data is
//! fetched again).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, Context, Result};
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::chatsvc::{Conversation, Message};

pub struct Cache {
    conn: Mutex<Connection>,
}

/// How much of a conversation the cache holds without holes: every message
/// from `floor` to the newest one stored. Below it, `link` is the service's
/// link to the page before; `None` once the start of the conversation was
/// reached. Messages stored below `floor` sit past a hole: not shown until
/// paging from the service reaches them again.
#[derive(Debug, Clone, PartialEq)]
pub struct Chain {
    pub floor: u64,
    pub link: Option<String>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS conversations (
    id      TEXT PRIMARY KEY,
    last_ms INTEGER NOT NULL,
    raw     BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS messages (
    conv    TEXT NOT NULL,
    id      INTEGER NOT NULL,
    version INTEGER NOT NULL,
    sender  TEXT,
    type    TEXT,
    raw     BLOB NOT NULL
);
-- rowid tables: WITHOUT ROWID keeps the blobs in the key's b-tree, which
-- tripled the file size
CREATE UNIQUE INDEX IF NOT EXISTS messages_key ON messages (conv, id);
CREATE TABLE IF NOT EXISTS chains (
    conv  TEXT PRIMARY KEY,
    floor INTEGER NOT NULL,
    link  TEXT
);
CREATE TABLE IF NOT EXISTS message_versions (
    conv    TEXT NOT NULL,
    id      INTEGER NOT NULL,
    version INTEGER NOT NULL,
    raw     BLOB NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS message_versions_key ON message_versions (conv, id, version);
";

/// Bumped when the tables change. The cache is a copy: an older layout is
/// dropped and filled again.
const SCHEMA_VERSION: i32 = 2;

/// Where the cache lives: `$XDG_DATA_HOME/ttuyrmsh/cache.db`.
pub fn default_path() -> Result<PathBuf> {
    Ok(dirs::data_dir().ok_or_else(|| anyhow!("no data dir"))?.join("ttuyrmsh").join("cache.db"))
}

fn pack(v: &Value) -> Vec<u8> {
    let mut e = DeflateEncoder::new(Vec::new(), Compression::new(5));
    // writing to a Vec cannot fail
    let _ = serde_json::to_writer(&mut e, v);
    e.finish().unwrap_or_default()
}

fn unpack(b: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    DeflateDecoder::new(b).read_to_end(&mut out)?;
    Ok(out)
}

/// A time or id in ms, as SQLite stores integers (i64: ms fit for ages).
fn ms(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

impl Cache {
    /// Opens (or creates) the cache at the default place.
    pub fn open_default() -> Result<Self> {
        Self::open(&default_path()?)
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        // create the file 0600 first: SQLite gives its -wal and -shm files
        // the database's permissions
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(path).with_context(|| format!("cache {}", path.display()))?;
        }
        Self::setup(Connection::open(path)?)
    }

    /// A cache that lives in memory only (tests).
    pub fn in_memory() -> Result<Self> {
        Self::setup(Connection::open_in_memory()?)
    }

    fn setup(conn: Connection) -> Result<Self> {
        // WAL: an `ttuyrmsh mcp` process can read while the TUI writes.
        // 256 KiB of page cache and no mmap: RAM first.
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -256;
             PRAGMA mmap_size = 0;
             PRAGMA busy_timeout = 2000;",
        )?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version != SCHEMA_VERSION {
            conn.execute_batch(
                "DROP TABLE IF EXISTS meta; DROP TABLE IF EXISTS conversations;
                 DROP TABLE IF EXISTS chains; DROP TABLE IF EXISTS messages;
                 DROP TABLE IF EXISTS message_versions;",
            )?;
            conn.execute_batch(SCHEMA)?;
            conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}; VACUUM;"))?;
        }
        Ok(Self { conn: Mutex::new(conn) })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        // a panic while holding it leaves the data as SQLite left it: usable
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stores messages as the service sent them. A newer version replaces
    /// the stored one, which moves to `message_versions`; an older or equal
    /// one is ignored.
    pub fn put_messages(&self, raws: &[Value]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut get = tx.prepare_cached("SELECT version, raw FROM messages WHERE conv = ?1 AND id = ?2")?;
            let mut keep = tx.prepare_cached(
                "INSERT OR IGNORE INTO message_versions (conv, id, version, raw) VALUES (?1, ?2, ?3, ?4)",
            )?;
            let mut put = tx.prepare_cached(
                "INSERT INTO messages (conv, id, version, sender, type, raw) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (conv, id) DO UPDATE SET version = ?3, sender = ?4, type = ?5, raw = ?6",
            )?;
            for raw in raws {
                let (Some(conv), Some(id)) = (raw["conversationid"].as_str(), ms(&raw["id"])) else {
                    continue;
                };
                let version = ms(&raw["version"]).unwrap_or(id);
                let old: Option<(i64, Vec<u8>)> =
                    get.query_row(params![conv, id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                if let Some((old_version, old_raw)) = old {
                    if old_version >= version {
                        continue;
                    }
                    keep.execute(params![conv, id, old_version, old_raw])?;
                }
                let sender = raw["from"].as_str().and_then(|f| f.rsplit('/').next());
                put.execute(params![conv, id, version, sender, raw["messagetype"].as_str(), pack(raw)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Stores conversations as the service sent them (latest state wins).
    pub fn put_conversations(&self, raws: &[Value]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut put =
                tx.prepare_cached("INSERT OR REPLACE INTO conversations (id, last_ms, raw) VALUES (?1, ?2, ?3)")?;
            for raw in raws {
                let Some(id) = raw["id"].as_str() else { continue };
                let last = ms(&raw["lastMessage"]["id"]).unwrap_or(0);
                put.execute(params![id, last, pack(raw)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The `limit` most recently active stored conversations, newest first.
    pub fn conversations(&self, limit: u32) -> Result<Vec<Conversation>> {
        let conn = self.conn();
        let mut q = conn.prepare_cached("SELECT raw FROM conversations ORDER BY last_ms DESC LIMIT ?1")?;
        let rows = q.query_map([limit], |r| r.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for raw in rows {
            if let Ok(c) = serde_json::from_slice(&unpack(&raw?)?) {
                out.push(c);
            }
        }
        Ok(out)
    }

    /// Up to `limit` stored messages of `conv` older than `before` (all
    /// when `None`), the newest ones; returned oldest first.
    pub fn messages_before(&self, conv: &str, before: Option<u64>, limit: u32) -> Result<Vec<Message>> {
        let conn = self.conn();
        let mut q = conn.prepare_cached(
            "SELECT raw FROM messages WHERE conv = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3",
        )?;
        let before = before.map_or(i64::MAX, |b| b as i64);
        let rows = q.query_map(params![conv, before, limit], |r| r.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for raw in rows {
            if let Ok(m) = serde_json::from_slice(&unpack(&raw?)?) {
                out.push(m);
            }
        }
        out.reverse();
        Ok(out)
    }

    /// Earlier versions of a message, oldest first (not the current one).
    pub fn versions(&self, conv: &str, id: u64) -> Result<Vec<Message>> {
        let id = id as i64;
        let conn = self.conn();
        let mut q = conn.prepare_cached(
            "SELECT raw FROM message_versions WHERE conv = ?1 AND id = ?2 ORDER BY version",
        )?;
        let rows = q.query_map(params![conv, id], |r| r.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for raw in rows {
            if let Ok(m) = serde_json::from_slice(&unpack(&raw?)?) {
                out.push(m);
            }
        }
        Ok(out)
    }

    /// Id of the newest stored message of `conv`.
    pub fn newest_id(&self, conv: &str) -> Result<Option<u64>> {
        let id: Option<i64> =
            self.conn().query_row("SELECT max(id) FROM messages WHERE conv = ?1", [conv], |r| r.get(0))?;
        Ok(id.map(|i| i as u64))
    }

    pub fn chain(&self, conv: &str) -> Result<Option<Chain>> {
        Ok(self
            .conn()
            .query_row("SELECT floor, link FROM chains WHERE conv = ?1", [conv], |r| {
                Ok(Chain { floor: r.get::<_, i64>(0)? as u64, link: r.get(1)? })
            })
            .optional()?)
    }

    pub fn set_chain(&self, conv: &str, chain: &Chain) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO chains (conv, floor, link) VALUES (?1, ?2, ?3)",
            params![conv, chain.floor as i64, chain.link],
        )?;
        Ok(())
    }

    /// Forget that `conv` is complete down to some point (a hole may have
    /// opened above it); the next latest page starts a new chain.
    pub fn break_chain(&self, conv: &str) -> Result<()> {
        self.conn().execute("DELETE FROM chains WHERE conv = ?1", [conv])?;
        Ok(())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn()
            .execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", [key, value])?;
        Ok(())
    }

    /// (conversations, messages, earlier versions) stored.
    pub fn counts(&self) -> Result<(u64, u64, u64)> {
        let conn = self.conn();
        let n = |t: &str| -> Result<u64> {
            let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))?;
            Ok(n as u64)
        };
        Ok((n("conversations")?, n("messages")?, n("message_versions")?))
    }
}

/// Compressed size of one value, for measuring.
pub fn packed_len(v: &Value) -> usize {
    pack(v).len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn raw(conv: &str, id: u64, version: u64, text: &str) -> Value {
        json!({
            "conversationid": conv, "id": id.to_string(), "version": version.to_string(),
            "messagetype": "RichText/Html", "content": text,
            "from": "https://x/v1/users/ME/contacts/8:orgid:a",
            "properties": { "somethingNew": { "kept": true } },
        })
    }

    fn texts(v: &[Message]) -> Vec<String> {
        v.iter().map(|m| m.content.clone().unwrap_or_default()).collect()
    }

    #[test]
    fn shared_between_tasks() {
        fn f<T: Send + Sync>() {}
        f::<Cache>();
    }

    #[test]
    fn messages_page_backwards() {
        let c = Cache::in_memory().unwrap();
        let all: Vec<Value> = (1..=10).map(|i| raw("a", i, i, &format!("m{i}"))).collect();
        c.put_messages(&all).unwrap();
        c.put_messages(&[raw("b", 5, 5, "other chat")]).unwrap();
        assert_eq!(texts(&c.messages_before("a", None, 3).unwrap()), ["m8", "m9", "m10"]);
        assert_eq!(texts(&c.messages_before("a", Some(8), 3).unwrap()), ["m5", "m6", "m7"]);
        assert_eq!(texts(&c.messages_before("a", Some(2), 3).unwrap()), ["m1"]);
        assert_eq!(c.counts().unwrap(), (0, 11, 0));
    }

    #[test]
    fn newer_versions_replace_and_keep_the_old_one() {
        let c = Cache::in_memory().unwrap();
        c.put_messages(&[raw("a", 1, 1, "first")]).unwrap();
        c.put_messages(&[raw("a", 1, 5, "edited")]).unwrap();
        // an older copy arriving late changes nothing
        c.put_messages(&[raw("a", 1, 3, "stale")]).unwrap();
        c.put_messages(&[raw("a", 1, 5, "edited")]).unwrap();
        assert_eq!(texts(&c.messages_before("a", None, 10).unwrap()), ["edited"]);
        assert_eq!(texts(&c.versions("a", 1).unwrap()), ["first"]);
    }

    #[test]
    fn raw_json_survives() {
        let c = Cache::in_memory().unwrap();
        let r = raw("a", 1, 1, "x");
        c.put_messages(&[r.clone()]).unwrap();
        let m = &c.messages_before("a", None, 1).unwrap()[0];
        assert_eq!(m.properties["somethingNew"]["kept"], true);
        assert!(packed_len(&r) < r.to_string().len());
    }

    #[test]
    fn chains() {
        let c = Cache::in_memory().unwrap();
        assert_eq!(c.chain("a").unwrap(), None);
        assert_eq!(c.newest_id("a").unwrap(), None);
        c.put_messages(&[raw("a", 7, 7, "x"), raw("a", 9, 9, "y")]).unwrap();
        assert_eq!(c.newest_id("a").unwrap(), Some(9));
        let ch = Chain { floor: 7, link: Some("https://x/older".into()) };
        c.set_chain("a", &ch).unwrap();
        assert_eq!(c.chain("a").unwrap(), Some(ch));
        c.break_chain("a").unwrap();
        assert_eq!(c.chain("a").unwrap(), None);
    }

    #[test]
    fn conversations_and_meta() {
        let c = Cache::in_memory().unwrap();
        c.put_conversations(&[
            json!({ "id": "old", "lastMessage": { "id": "100" } }),
            json!({ "id": "new", "lastMessage": { "id": "200" } }),
        ])
        .unwrap();
        let ids: Vec<String> = c.conversations(10).unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["new", "old"]);
        assert_eq!(c.conversations(1).unwrap().len(), 1);
        assert_eq!(c.meta("cursor").unwrap(), None);
        c.set_meta("cursor", "42").unwrap();
        assert_eq!(c.meta("cursor").unwrap().as_deref(), Some("42"));
    }

    #[test]
    fn file_is_private() {
        let dir = std::env::temp_dir().join(format!("ttuyrmsh-cache-test-{}", std::process::id()));
        let path = dir.join("cache.db");
        let c = Cache::open(&path).unwrap();
        c.put_messages(&[raw("a", 1, 1, "x")]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        drop(c);
        let _ = std::fs::remove_dir_all(dir);
    }
}
