//! `sb daemon`: takes events from the socket, stores them, and serves the UI.
use crate::event::SCHEMA_VERSION;
use crate::adapter::Source;
use crate::ingest::Ingest;
use crate::paths::{self, Paths};
use crate::risk::{Rules, Rulesets};
use crate::snapshot::{Call, Look, Named, Reads, Tracker};
use crate::store::Store;
use crate::{api, archive, attention, changes, trash, views};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use futures_util::stream::{self, StreamExt};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, UnixListener, UnixStream};
use tokio::sync::broadcast;

const MAX_MESSAGE: u64 = 64 << 20;
/// Only the end of a long transcript is needed: older calls were linked at earlier turns.
const TRANSCRIPT_TAIL: u64 = 8 << 20;
/// A watched transcript that has not grown for this long is left alone until its session's next hook.
const FOLLOW_FOR: i64 = 3_600_000;
/// The shim gives up after 250 ms, so a message that takes longer than this will never be complete.
const READ_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(target_os = "macos")]
type ModeT = u16;
#[cfg(not(target_os = "macos"))]
type ModeT = u32;

pub struct App {
    store: Mutex<Store>,
    ingest: Mutex<Ingest>,
    /// Transcripts being watched, by path.
    following: Mutex<HashMap<String, Follow>>,
    /// To the thread that looks for changed files.
    looks: mpsc::Sender<Job>,
    pub updates: broadcast::Sender<Value>,
    pub token: String,
    pub port: u16,
    /// Where the user's own rule file would be.
    pub rules_file: PathBuf,
    pub home: PathBuf,
}

/// How much of a transcript has been read.
struct Follow {
    harness: String,
    from: Source,
    read_to: u64,
    grew: i64,
}

/// Work for the thread that looks for changed files. One thread does all of it in order, because what a call changed
/// depends on what came before.
enum Job {
    Start(Call, Named),
    End { session: String, call: String, after: Named, ts: i64, raw: i64 },
    Other(Look),
}

/// A message on the socket. Out-of-tree event sources use the same format.
#[derive(Deserialize)]
struct Message {
    v: u32,
    #[serde(rename = "type")]
    kind: String,
    harness: String,
    ts: i64,
    payload: Value,
}

/// Reads a message, and the files that its tool call names. The agent waits until the connection closes, so these are
/// the files just before or just after the call.
async fn receive(conn: &mut UnixStream, home: &std::path::Path, reads: &Reads) -> Result<Option<(Message, Named)>> {
    let mut buf = vec![];
    // One that never finishes must not hold up the others.
    tokio::time::timeout(READ_TIMEOUT, conn.take(MAX_MESSAGE).read_to_end(&mut buf)).await??;
    if buf.is_empty() {
        return Ok(None); // someone only asked whether the daemon is running
    }
    let m: Message = serde_json::from_slice(&buf).context("bad message")?;
    if m.v != SCHEMA_VERSION || m.kind != "hook" {
        bail!("unsupported message: version {}, type {}", m.v, m.kind);
    }
    let named = reads.named(&crate::ingest::named_files(&m.harness, &m.payload, home), m.ts);
    Ok(Some((m, named)))
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl App {
    pub fn store(&self) -> MutexGuard<'_, Store> {
        // A panic while holding the lock cannot leave a transaction half done: SQLite rolls it back.
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn ingest(&self) -> MutexGuard<'_, Ingest> {
        self.ingest.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes the rules for every agent's next action, and for what is waiting now. Nothing is saved if it fails.
    /// Returns what they were, for undoing it.
    pub fn change_rules(&self, change: impl FnOnce(&mut Rulesets) -> Result<()>) -> Result<Rulesets> {
        let mut ingest = self.ingest(); // always locked before the store
        let store = self.store();
        let before = rulesets(&store)?;
        let mut sets = before.clone();
        change(&mut sets)?;
        let old = std::mem::replace(&mut ingest.rules, Rules::load(&self.rules_file, sets.changes(), &self.home)?);
        let done = store.atomic(|| {
            store.set("rules", &serde_json::to_string(&sets)?)?;
            ingest.recheck(&store)
        });
        match done {
            Ok(critical) => {
                let shown = views::inbox(&store, now())?.items;
                self.announce(&store, critical.into_iter().filter(|id| shown.iter().any(|i| i.event["id"] == *id)))?;
                let _ = self.updates.send(json!({"type": "change", "session_id": null}));
                Ok(before)
            }
            Err(e) => {
                ingest.rules = old;
                Err(e)
            }
        }
    }

    /// Tells open pages about new critical requests.
    fn announce(&self, store: &Store, critical: impl IntoIterator<Item = i64>) -> Result<()> {
        for id in critical {
            if let Some(e) = store.event(id)? {
                let _ = self.updates.send(json!({"type": "critical", "event_id": id, "session_id": e.session_id, "summary": e.summary, "why": e.risk.rules.first().map(|r| &r.why)}));
            }
        }
        Ok(())
    }

    fn message(self: &Arc<Self>, m: Message, named: Named) -> Result<()> {
        let mut ingest = self.ingest();
        let mut store = self.store();
        let out = ingest.payload(&mut store, &m.harness, m.ts, m.payload)?;
        self.look(out.looks, named);
        if let (Some(session), true) = (&out.session_id, out.user_acted) {
            attention::acted(&store, session, m.ts)?;
        }
        self.announce(&store, out.critical)?;
        let _ = self.updates.send(json!({"type": "change", "session_id": out.session_id}));
        if let Some(from) = out.follow {
            let mut all = self.following.lock().unwrap_or_else(|e| e.into_inner());
            all.entry(from.path.clone()).or_insert_with(|| Follow { harness: m.harness.clone(), from, read_to: 0, grew: now() });
        }
        for from in out.transcripts {
            let (app, harness) = (self.clone(), m.harness.clone());
            tokio::spawn(async move {
                // The harness writes the transcript slightly after the hook runs.
                tokio::time::sleep(Duration::from_millis(800)).await;
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(e) = app.transcript(&harness, &from) {
                        eprintln!("sb: transcript {}: {e:#}", from.path);
                    }
                })
                .await;
            });
        }
        Ok(())
    }

    /// Passes looks on to their thread. `named` holds the files of the call they are about.
    fn look(&self, looks: Vec<Look>, mut named: Named) {
        for look in looks {
            let _ = self.looks.send(match look {
                Look::Start(call) => Job::Start(call, std::mem::take(&mut named)),
                Look::End { session, call, ts, raw } => Job::End { after: std::mem::take(&mut named), session, call, ts, raw },
                other => Job::Other(other),
            });
        }
    }

    /// Does one job, and records what it finds.
    fn changed(&self, tracker: &mut Tracker, job: Job) -> Result<()> {
        let (session, calls, ts, raw, reported) = match job {
            Job::Start(call, named) => {
                tracker.start(call, named);
                return Ok(());
            }
            Job::End { session, call, after, ts, raw } => (session, vec![(call, after)], ts, raw, true),
            Job::Other(Look::Stopped { session, agent, ts, raw }) => {
                let calls = tracker.open(&session, &agent).into_iter().map(|c| (c, Named::default())).collect();
                (session, calls, ts, raw, false)
            }
            Job::Other(Look::Drop { session, call }) => {
                tracker.cancel(&session, &call);
                return Ok(());
            }
            Job::Other(Look::Turn { root, ts }) => {
                tracker.turn(&root, ts);
                return Ok(());
            }
            Job::Other(_) => return Ok(()),
        };
        for (call, after) in calls {
            let Some((start, found, more)) = tracker.end(&session, &call, after, ts, reported) else { continue };
            if changes::record(&self.store(), start, ts, raw, found, more)? {
                let _ = self.updates.send(json!({"type": "change", "session_id": session}));
            }
        }
        Ok(())
    }

    fn transcript(&self, harness: &str, from: &Source) -> Result<()> {
        self.read_transcript(harness, from, 0)?;
        if from.agent_id.is_none() && self.store().setting("archive_all")?.as_deref() == Some("1") {
            self.archive(&from.session_id, true)?;
        }
        let _ = self.updates.send(json!({"type": "change", "session_id": from.session_id}));
        Ok(())
    }

    /// Reads a transcript from a position, and returns where its last whole line ended.
    fn read_transcript(&self, harness: &str, from: &Source, start: u64) -> Result<u64> {
        if !from.path.ends_with(".jsonl") {
            bail!("not a transcript");
        }
        let mut f = std::fs::File::open(&from.path)?;
        let start = start.max(f.metadata()?.len().saturating_sub(TRANSCRIPT_TAIL));
        f.seek(SeekFrom::Start(start))?;
        let mut buf = vec![];
        f.read_to_end(&mut buf)?;
        let whole = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let mut ingest = self.ingest();
        let out = ingest.transcript(&self.store(), harness, from, &String::from_utf8_lossy(&buf))?;
        self.look(out.looks, Named::default());
        Ok(start + whole as u64)
    }

    /// Reads what was added to the watched transcripts.
    fn follow(&self) {
        let due: Vec<(String, Source, u64)> = {
            let mut all = self.following.lock().unwrap_or_else(|e| e.into_inner());
            all.retain(|_, f| now() - f.grew < FOLLOW_FOR);
            all.values().map(|f| (f.harness.clone(), f.from.clone(), f.read_to)).collect()
        };
        for (harness, from, read_to) in due {
            if std::fs::metadata(&from.path).map_or(0, |m| m.len()) <= read_to {
                continue;
            }
            match self.read_transcript(&harness, &from, read_to) {
                Ok(end) => {
                    if end == read_to {
                        continue; // only part of a line so far
                    }
                    if let Some(f) = self.following.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&from.path) {
                        (f.read_to, f.grew) = (end, now());
                    }
                    let _ = self.updates.send(json!({"type": "change", "session_id": from.session_id}));
                }
                Err(e) => eprintln!("sb: transcript {}: {e:#}", from.path),
            }
        }
    }

    /// Saves a conversation to the archive. None if there is no transcript to save.
    pub fn archive(&self, session: &str, auto: bool) -> Result<Option<i64>> {
        let last = self.store().events("id = (SELECT MAX(id) FROM events WHERE session_id = ? AND agent_id IS NULL)", &[&session])?.pop();
        let Some(last) = last else { return Ok(None) };
        let Some(raw) = self.store().raw(last.raw_ref)? else { return Ok(None) };
        let all = crate::adapter::all();
        let harness = all.iter().find(|h| h.id() == last.harness).context("unknown harness")?;
        let raw: Value = serde_json::from_str(&raw)?;
        let path = harness.transcript_path(&raw);
        // Read without holding the store, since a long conversation is a large file.
        let text = path.and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        let messages = harness.conversation(&String::from_utf8_lossy(&text));
        let store = self.store();
        if messages.is_empty() {
            return if auto { Ok(None) } else { archive::put_back(&store, session) };
        }
        let cwd = views::start_dir(&store, session)?;
        let from = archive::Source { session, project: last.project.as_deref(), harness: Some(&last.harness), cwd, transcript: path };
        archive::save(&store, &from, &messages, auto, now())
    }

    /// Announces a break when one starts and something is waiting for it.
    fn tick(&self) -> Result<()> {
        let (store, now) = (self.store(), now());
        let a = attention::load(&store, now)?;
        if !a.on_break {
            return Ok(());
        }
        let waiting = views::inbox(&store, now)?.items.iter().filter(|i| i.kind != "finished").count();
        if attention::announce_break(&store, waiting, now)? {
            let _ = self.updates.send(json!({"type": "break", "waiting": waiting}));
        }
        Ok(())
    }
}

pub fn rulesets(store: &Store) -> Result<Rulesets> {
    Rulesets::read(store.setting("rules")?.as_deref())
}

pub fn run(paths: &Paths, port: u16) -> Result<()> {
    paths.create()?;
    // Everything the daemon creates, including SQLite's side files, is private to the user.
    unsafe extern "C" {
        fn umask(mask: ModeT) -> ModeT;
    }
    unsafe { umask(0o077) };
    let home = paths::home().context("HOME is not set")?;
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(serve(paths, port, home))
}

async fn serve(paths: &Paths, port: u16, home: PathBuf) -> Result<()> {
    let sock = paths.socket();
    if UnixStream::connect(&sock).await.is_ok() {
        bail!("already running. Open the page with: sb open");
    }
    let web = TcpListener::bind(("127.0.0.1", port)).await.with_context(|| format!("port {port}"))?;
    let port = web.local_addr()?.port();
    let store = Store::open(&paths.db(), paths.secret("host_id")?)?;
    let rules = Rules::load(&paths.rules(), rulesets(&store)?.changes(), &home)?;
    let (looks, jobs) = mpsc::channel();
    let app = Arc::new(App {
        store: Mutex::new(store),
        ingest: Mutex::new(Ingest::new(rules, home.clone())),
        following: Mutex::default(),
        looks,
        updates: broadcast::channel(256).0,
        token: paths.secret("token")?,
        port,
        rules_file: paths.rules(),
        home,
    });
    let _ = std::fs::remove_file(&sock); // left behind by a crash
    let events = UnixListener::bind(&sock)?;
    paths::write_private(&paths.port(), port.to_string().as_bytes())?;
    paths::write_private(&paths.pid(), std::process::id().to_string().as_bytes())?;
    println!("Switchboard is running. Open the page with: sb open"); // without the token, since this is logged

    let mut tracker = Tracker::default();
    let seen = tracker.reads.clone();
    let looker = app.clone();
    std::thread::spawn(move || {
        for job in jobs {
            if let Err(e) = looker.changed(&mut tracker, job) {
                eprintln!("sb: could not record what a call changed: {e:#}");
            }
        }
    });
    let ticker = app.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(5));
        loop {
            every.tick().await;
            let app = ticker.clone();
            let _ = tokio::task::spawn_blocking(move || app.follow()).await;
            if let Err(e) = ticker.tick() {
                eprintln!("sb: {e:#}");
            }
        }
    });
    let cleaner = app.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(3600));
        loop {
            every.tick().await;
            let app = cleaner.clone();
            let done = tokio::task::spawn_blocking(move || {
                let moved = trash::put_inactive(&app.store(), now())?;
                if moved > 0 {
                    let _ = app.updates.send(json!({"type": "change", "session_id": null}));
                }
                trash::purge(&app.store(), now())
            });
            if let Ok(Err(e)) = done.await {
                eprintln!("sb: could not tidy the trash: {e:#}");
            }
        }
    });
    let receiver = app.clone();
    tokio::spawn(async move {
        // Messages arrive at the same time but are handled in order. Otherwise a call could end before it started.
        let connections = stream::unfold(events, async |events| {
            loop {
                match events.accept().await {
                    Ok((conn, _)) => return Some((conn, events)),
                    Err(e) => {
                        eprintln!("sb: socket: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });
        let read = async |mut conn: UnixStream| receive(&mut conn, &receiver.home, &seen).await;
        let mut messages = std::pin::pin!(connections.map(read).buffered(64));
        while let Some(message) = messages.next().await {
            let app = receiver.clone();
            let done = tokio::task::spawn_blocking(move || match message? {
                Some((m, named)) => app.message(m, named),
                None => Ok(()),
            });
            if let Ok(Err(e)) = done.await {
                eprintln!("sb: dropped an event: {e:#}");
            }
        }
    });

    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    // Open UI streams never end on their own, so stop without waiting for them.
    tokio::select! {
        r = axum::serve(web, api::router(app)) => r?,
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_file(paths.pid());
    Ok(())
}
