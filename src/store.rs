//! SQLite storage. `raw` and `events` are append-only; the other tables hold the user's own state
//! and facts copied from transcripts.
use crate::event::{Actor, Category, Draft, Event, Kind, Level, Risk};
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, ToSql, params};
use std::path::Path;

/// Each entry upgrades the database by one version. Never edit one that has shipped; add another.
const MIGRATIONS: [&str; 9] = [V1, V2, V3, V4, V5, V6, V7, V8, V9];

const V1: &str = "
CREATE TABLE raw (
  id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, harness TEXT NOT NULL, body TEXT NOT NULL
);
CREATE TABLE events (
  id INTEGER PRIMARY KEY, host_id TEXT NOT NULL, harness TEXT NOT NULL, session_id TEXT NOT NULL,
  agent_id TEXT, parent_agent_id TEXT, turn_id TEXT, tool_call_id TEXT,
  ts INTEGER NOT NULL, kind TEXT NOT NULL, actor TEXT NOT NULL, category TEXT NOT NULL, summary TEXT NOT NULL,
  risk_level TEXT NOT NULL, risk_rules TEXT NOT NULL, detail TEXT NOT NULL,
  cwd TEXT, project TEXT, raw_ref INTEGER NOT NULL REFERENCES raw(id), ref_id INTEGER REFERENCES events(id)
);
CREATE INDEX events_session ON events(session_id, ts, id);
CREATE INDEX events_kind ON events(kind, ts);
CREATE INDEX events_call ON events(tool_call_id) WHERE tool_call_id IS NOT NULL;
CREATE INDEX events_ref ON events(ref_id) WHERE ref_id IS NOT NULL;
CREATE TRIGGER events_no_update BEFORE UPDATE ON events BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TABLE texts (
  session_id TEXT NOT NULL, message_id TEXT NOT NULL, agent_id TEXT, turn_id TEXT,
  ts INTEGER NOT NULL, body TEXT NOT NULL, raw_ref INTEGER NOT NULL, PRIMARY KEY (session_id, message_id)
);
CREATE TABLE stated (tool_call_id TEXT PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE sessions (
  session_id TEXT PRIMARY KEY, last_looked INTEGER, note TEXT, context_used INTEGER
);
CREATE TABLE cleared (event_id INTEGER PRIMARY KEY, ts INTEGER NOT NULL);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE opens (id INTEGER PRIMARY KEY, session_id TEXT NOT NULL, project TEXT, ts INTEGER NOT NULL, acted_ts INTEGER);
";

const V2: &str = "
CREATE TABLE projects (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, name TEXT);
INSERT INTO projects (path) SELECT project FROM events WHERE project IS NOT NULL GROUP BY project ORDER BY MIN(id);
CREATE TABLE archive (
  id INTEGER PRIMARY KEY, session_id TEXT UNIQUE, project TEXT, title TEXT NOT NULL, body TEXT NOT NULL,
  saved INTEGER NOT NULL, updated INTEGER NOT NULL, deleted INTEGER NOT NULL DEFAULT 0
);
";

/// Projects no longer need a folder, and sessions can be named and grouped.
const V3: &str = "
CREATE TABLE projects3 (id INTEGER PRIMARY KEY, path TEXT UNIQUE, name TEXT);
INSERT INTO projects3 SELECT id, path, name FROM projects;
DROP TABLE projects;
ALTER TABLE projects3 RENAME TO projects;
CREATE TABLE session_groups (id INTEGER PRIMARY KEY, project INTEGER NOT NULL REFERENCES projects(id), name TEXT);
ALTER TABLE sessions ADD COLUMN name TEXT;
ALTER TABLE sessions ADD COLUMN project INTEGER REFERENCES projects(id);
ALTER TABLE sessions ADD COLUMN group_id INTEGER REFERENCES session_groups(id);
UPDATE settings SET value = COALESCE((SELECT 'project:' || id FROM projects WHERE path = value), '') WHERE key = 'focus';
DELETE FROM settings WHERE key = 'current_project';
";

/// Where the user put a project on the map. Empty means it is arranged automatically.
const V4: &str = "ALTER TABLE projects ADD COLUMN x REAL; ALTER TABLE projects ADD COLUMN y REAL;";

/// Descriptions, the trash, and what the archive needs to put a session back or say how to resume it.
/// `shown_until` keeps a session on the map however old it is. `removed` is when an archive entry was taken out
/// but can still come back. The index makes erasing raw payloads fast, since each one is checked against `events`.
const V5: &str = "
ALTER TABLE projects ADD COLUMN description TEXT;
ALTER TABLE session_groups ADD COLUMN description TEXT;
CREATE TABLE trash (id INTEGER PRIMARY KEY, key TEXT NOT NULL, ts INTEGER NOT NULL);
ALTER TABLE sessions ADD COLUMN trash_id INTEGER REFERENCES trash(id);
ALTER TABLE sessions ADD COLUMN shown_until INTEGER;
ALTER TABLE archive ADD COLUMN harness TEXT;
ALTER TABLE archive ADD COLUMN cwd TEXT;
ALTER TABLE archive ADD COLUMN transcript TEXT;
ALTER TABLE archive ADD COLUMN removed INTEGER;
CREATE INDEX events_raw ON events(raw_ref);
UPDATE archive SET
  harness = (SELECT harness FROM events e WHERE e.session_id = archive.session_id LIMIT 1),
  cwd = (SELECT cwd FROM events e WHERE e.session_id = archive.session_id AND cwd IS NOT NULL ORDER BY ts, id LIMIT 1),
  transcript = (SELECT json_extract(r.body, '$.transcript_path') FROM events e JOIN raw r ON r.id = e.raw_ref
                WHERE e.session_id = archive.session_id ORDER BY e.ts DESC, e.id DESC LIMIT 1);
";

/// `kept` marks a project the user made, which stays even when it is empty. In the trash, it says to mark it again.
/// `rechecked` holds the risk of a waiting request after the rules changed, since events themselves never change.
const V6: &str = "
ALTER TABLE projects ADD COLUMN kept INTEGER NOT NULL DEFAULT 0;
ALTER TABLE trash ADD COLUMN kept INTEGER NOT NULL DEFAULT 0;
CREATE TABLE rechecked (event_id INTEGER PRIMARY KEY, risk TEXT NOT NULL);
";

/// One of `layout::COLORS`, or NULL.
const V7: &str = "
ALTER TABLE projects ADD COLUMN color TEXT;
ALTER TABLE session_groups ADD COLUMN color TEXT;
ALTER TABLE sessions ADD COLUMN color TEXT;
";

/// When the user took a session off the map. It stays off until something new happens in it.
const V8: &str = "ALTER TABLE sessions ADD COLUMN hidden_at INTEGER;";

/// `auto` marks what went to the trash by itself. `touched` is when the user last restored or unhid a session,
/// which counts as activity.
const V9: &str = "
ALTER TABLE trash ADD COLUMN auto INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN touched INTEGER;
";

pub struct Store {
    pub db: Connection,
    pub host_id: String,
}

/// Everything about an event that is not in the draft.
pub struct Extra {
    pub ts: i64,
    pub harness: String,
    pub raw_ref: i64,
    pub ref_id: Option<i64>,
    pub parent_agent_id: Option<String>,
    pub project: Option<String>,
    pub risk: Risk,
}

impl Store {
    pub fn open(path: &Path, host_id: String) -> Result<Self> {
        Self::init(Connection::open(path)?, host_id)
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap(), "test-host".into()).unwrap()
    }

    fn init(db: Connection, host_id: String) -> Result<Self> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "secure_delete", "ON")?; // overwrite what is deleted, instead of only marking its space as free
        db.set_prepared_statement_cache_capacity(64);
        let version = db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))? as usize;
        if version > MIGRATIONS.len() {
            bail!("database version {version} is newer than this sb supports ({})", MIGRATIONS.len());
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            db.execute_batch(&format!("BEGIN; {sql} PRAGMA user_version = {}; COMMIT;", i + 1))?;
        }
        Ok(Store { db, host_id })
    }

    /// Moves the write-ahead log into the database and empties it, since it can still hold what was deleted.
    pub fn empty_log(&self) -> Result<()> {
        Ok(self.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?)
    }

    pub fn add_raw(&self, ts: i64, harness: &str, body: &str) -> Result<i64> {
        self.db.prepare_cached("INSERT INTO raw (ts, harness, body) VALUES (?, ?, ?)")?.execute(params![ts, harness, body])?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn raw(&self, id: i64) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT body FROM raw WHERE id = ?", [id], |r| r.get(0)).optional()?)
    }

    pub fn add_event(&self, d: &Draft, x: &Extra) -> Result<i64> {
        self.db
            .prepare_cached(
                "INSERT INTO events (host_id, harness, session_id, agent_id, parent_agent_id, turn_id, tool_call_id, ts, kind, actor,
                 category, summary, risk_level, risk_rules, detail, cwd, project, raw_ref, ref_id)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )?
            .execute(params![
                self.host_id, x.harness, d.session_id, d.agent_id, x.parent_agent_id, d.turn_id, d.tool_call_id, x.ts,
                d.kind.as_str(), d.actor.as_str(), d.category.as_str(), d.summary, x.risk.level.as_str(),
                serde_json::to_string(&x.risk.rules)?, d.detail.to_string(), d.cwd, x.project, x.raw_ref, x.ref_id,
            ])?;
        let id = self.db.last_insert_rowid();
        if let Some(p) = &x.project {
            self.exec("INSERT OR IGNORE INTO projects (path) VALUES (?)", &[p])?;
        }
        Ok(id)
    }

    /// Events matching a SQL condition, oldest first. `cond` is always a literal from this crate.
    pub fn events(&self, cond: &str, args: &[&dyn ToSql]) -> Result<Vec<Event>> {
        let mut q = self.db.prepare_cached(&format!("SELECT *, (SELECT risk FROM rechecked c WHERE c.event_id = e.id) AS rechecked FROM events e WHERE {cond} ORDER BY ts, id"))?;
        let rows = q.query_map(args, event_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn event(&self, id: i64) -> Result<Option<Event>> {
        Ok(self.events("id = ?", &[&id])?.pop())
    }

    pub fn session(&self, id: &str) -> Result<Vec<Event>> {
        self.events("session_id = ?", &[&id])
    }

    /// Requests and questions that nothing has answered yet.
    pub fn open_requests(&self, session: Option<&str>) -> Result<Vec<Event>> {
        const OPEN: &str = "kind IN ('approval_requested', 'question_asked') AND NOT EXISTS (SELECT 1 FROM events r WHERE r.ref_id = e.id)";
        match session {
            Some(s) => self.events(&format!("session_id = ? AND {OPEN}"), &[&s]),
            None => self.events(OPEN, &[]),
        }
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.db.prepare_cached("SELECT value FROM settings WHERE key = ?")?.query_row([key], |r| r.get(0)).optional()?)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        self.db
            .prepare_cached("INSERT INTO settings VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2")?
            .execute([key, value])?;
        Ok(())
    }

    /// Sets one column of the user's state for a session. `column` is always a literal from this crate.
    pub fn set_session(&self, session: &str, column: &str, value: impl ToSql) -> Result<()> {
        let sql = format!("INSERT INTO sessions (session_id, {column}) VALUES (?1, ?2) ON CONFLICT(session_id) DO UPDATE SET {column} = ?2");
        self.db.prepare_cached(&sql)?.execute(params![session, value])?;
        Ok(())
    }

    /// Runs `work` so that either all of its changes are kept or none are.
    pub fn atomic<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        let tx = self.db.unchecked_transaction()?; // rolls back when dropped
        let done = work()?;
        tx.commit()?;
        Ok(done)
    }

    pub fn exec(&self, sql: &str, args: &[&dyn ToSql]) -> Result<usize> {
        Ok(self.db.prepare_cached(sql)?.execute(args)?)
    }
}

fn event_row(r: &Row) -> rusqlite::Result<Event> {
    let text = |c: &str| r.get::<_, String>(c);
    let rechecked: Option<Risk> = r.get::<_, Option<String>>("rechecked")?.and_then(|s| serde_json::from_str(&s).ok());
    Ok(Event {
        id: r.get("id")?,
        host_id: text("host_id")?,
        harness: text("harness")?,
        session_id: text("session_id")?,
        agent_id: r.get("agent_id")?,
        parent_agent_id: r.get("parent_agent_id")?,
        turn_id: r.get("turn_id")?,
        tool_call_id: r.get("tool_call_id")?,
        ts: r.get("ts")?,
        kind: Kind::parse(&text("kind")?).unwrap_or(Kind::ToolStart),
        actor: Actor::parse(&text("actor")?).unwrap_or(Actor::System),
        category: Category::parse(&text("category")?).unwrap_or(Category::Other),
        summary: text("summary")?,
        risk: match rechecked {
            Some(risk) => risk,
            None => Risk {
                level: Level::parse(&text("risk_level")?).unwrap_or(Level::High),
                rules: serde_json::from_str(&text("risk_rules")?).unwrap_or_default(),
            },
        },
        detail: serde_json::from_str(&text("detail")?).unwrap_or_default(),
        cwd: r.get("cwd")?,
        project: r.get("project")?,
        raw_ref: r.get("raw_ref")?,
        ref_id: r.get("ref_id")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_keep_events_and_number_projects_in_order() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&format!("{V1} PRAGMA user_version = 1;")).unwrap();
        for p in ["/z", "/a", "/z"] {
            db.execute_batch(&format!(
                "INSERT INTO raw (ts, harness, body) VALUES (1, 'h', '{{}}');
                 INSERT INTO events (host_id, harness, session_id, ts, kind, actor, category, summary, risk_level, risk_rules, detail, project, raw_ref)
                 VALUES ('x', 'h', 's', 1, 'prompt', 'user', 'user', '', 'quiet', '[]', '{{}}', '{p}', 1);"
            ))
            .unwrap();
        }
        db.execute_batch("INSERT INTO settings VALUES ('focus', '/a')").unwrap();
        let s = Store::init(db, "x".into()).unwrap();
        assert_eq!(s.setting("focus").unwrap().as_deref(), Some("project:2"));
        let paths: Vec<String> = s.db.prepare("SELECT path FROM projects ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(paths, ["/z", "/a"]);
        assert_eq!(s.session("s").unwrap().len(), 3);
        let too_new = Connection::open_in_memory().unwrap();
        too_new.execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(Store::init(too_new, "x".into()).is_err());
    }
}
