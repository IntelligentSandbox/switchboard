//! `sb daemon`: takes events from the socket, stores them, and serves the UI.
use crate::event::SCHEMA_VERSION;
use crate::ingest::Ingest;
use crate::paths::{self, Paths};
use crate::risk::Rules;
use crate::store::Store;
use crate::{api, archive, attention, views};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, UnixListener, UnixStream};
use tokio::sync::broadcast;

const MAX_MESSAGE: u64 = 64 << 20;
/// Only the end of a long transcript is needed: older calls were linked at earlier turns.
const TRANSCRIPT_TAIL: u64 = 8 << 20;

#[cfg(target_os = "macos")]
type ModeT = u16;
#[cfg(not(target_os = "macos"))]
type ModeT = u32;

pub struct App {
    store: Mutex<Store>,
    ingest: Mutex<Ingest>,
    pub updates: broadcast::Sender<Value>,
    pub token: String,
    pub port: u16,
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

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl App {
    pub fn store(&self) -> MutexGuard<'_, Store> {
        // A panic while holding the lock cannot leave a transaction half done: SQLite rolls it back.
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn message(self: &Arc<Self>, bytes: &[u8]) -> Result<()> {
        let m: Message = serde_json::from_slice(bytes).context("bad message")?;
        if m.v != SCHEMA_VERSION || m.kind != "hook" {
            bail!("unsupported message: version {}, type {}", m.v, m.kind);
        }
        let mut ingest = self.ingest.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = self.store();
        let out = ingest.payload(&mut store, &m.harness, m.ts, m.payload)?;
        if let (Some(session), true) = (&out.session_id, out.user_acted) {
            attention::acted(&store, session, m.ts)?;
        }
        for id in out.critical {
            if let Some(e) = store.event(id)? {
                let _ = self.updates.send(json!({"type": "critical", "event_id": id, "session_id": e.session_id, "summary": e.summary, "why": e.risk.rules.first().map(|r| &r.why)}));
            }
        }
        let _ = self.updates.send(json!({"type": "change", "session_id": out.session_id}));
        for (harness, session, path) in out.transcripts {
            let app = self.clone();
            tokio::spawn(async move {
                // The harness writes the transcript slightly after the hook runs.
                tokio::time::sleep(Duration::from_millis(800)).await;
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(e) = app.transcript(&harness, &session, &path) {
                        eprintln!("sb: transcript {path}: {e:#}");
                    }
                })
                .await;
            });
        }
        Ok(())
    }

    fn transcript(&self, harness: &str, session: &str, path: &str) -> Result<()> {
        if !path.ends_with(".jsonl") {
            bail!("not a transcript");
        }
        let mut f = std::fs::File::open(path)?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(TRANSCRIPT_TAIL)))?;
        let mut buf = vec![];
        f.read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        let ingest = self.ingest.lock().unwrap_or_else(|e| e.into_inner());
        ingest.transcript(&self.store(), harness, session, &text)?;
        drop(ingest);
        if self.store().setting("archive_all")?.as_deref() == Some("1") {
            self.archive(session, true)?;
        }
        let _ = self.updates.send(json!({"type": "change", "session_id": session}));
        Ok(())
    }

    /// Saves a conversation to the archive. None if there is no transcript to save.
    pub fn archive(&self, session: &str, auto: bool) -> Result<Option<i64>> {
        let last = self.store().events("id = (SELECT MAX(id) FROM events WHERE session_id = ?)", &[&session])?.pop();
        let Some(last) = last else { return Ok(None) };
        let Some(raw) = self.store().raw(last.raw_ref)? else { return Ok(None) };
        let all = crate::adapter::all();
        let harness = all.iter().find(|h| h.id() == last.harness).context("unknown harness")?;
        let raw: Value = serde_json::from_str(&raw)?;
        // Read without holding the store, since a long conversation is a large file.
        let Some(text) = harness.transcript_path(&raw).and_then(|p| std::fs::read(p).ok()) else { return Ok(None) };
        let messages = harness.conversation(&String::from_utf8_lossy(&text));
        if messages.is_empty() {
            return Ok(None);
        }
        archive::save(&self.store(), session, last.project.as_deref(), &messages, auto, now())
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

pub fn run(paths: &Paths, port: u16) -> Result<()> {
    paths.create()?;
    // Everything the daemon creates, including SQLite's side files, is private to the user.
    unsafe extern "C" {
        fn umask(mask: ModeT) -> ModeT;
    }
    unsafe { umask(0o077) };
    let rules = Rules::load(&paths.rules())?;
    let home = paths::home().context("HOME is not set")?;
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(serve(paths, port, rules, home))
}

async fn serve(paths: &Paths, port: u16, rules: Rules, home: std::path::PathBuf) -> Result<()> {
    let sock = paths.socket();
    if UnixStream::connect(&sock).await.is_ok() {
        bail!("already running: {}", paths.url().unwrap_or_default());
    }
    let web = TcpListener::bind(("127.0.0.1", port)).await.with_context(|| format!("port {port}"))?;
    let port = web.local_addr()?.port();
    let store = Store::open(&paths.db(), paths.secret("host_id")?)?;
    let app = Arc::new(App {
        store: Mutex::new(store),
        ingest: Mutex::new(Ingest::new(rules, home)),
        updates: broadcast::channel(256).0,
        token: paths.secret("token")?,
        port,
    });
    let _ = std::fs::remove_file(&sock); // left behind by a crash
    let events = UnixListener::bind(&sock)?;
    paths::write_private(&paths.port(), port.to_string().as_bytes())?;
    paths::write_private(&paths.pid(), std::process::id().to_string().as_bytes())?;
    println!("Switchboard is running. Open {}", paths.url()?);

    let ticker = app.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(5));
        loop {
            every.tick().await;
            if let Err(e) = ticker.tick() {
                eprintln!("sb: {e:#}");
            }
        }
    });
    let receiver = app.clone();
    tokio::spawn(async move {
        loop {
            match events.accept().await {
                Ok((conn, _)) => {
                    let app = receiver.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![];
                        let read = conn.take(MAX_MESSAGE).read_to_end(&mut buf).await;
                        if let Err(e) = read.map_err(Into::into).and_then(|_| app.message(&buf)) {
                            eprintln!("sb: dropped an event: {e:#}");
                        }
                    });
                }
                Err(e) => {
                    eprintln!("sb: socket: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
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
