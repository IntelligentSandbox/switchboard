//! The daemon's HTTP API and the static UI files. Loopback only.
use crate::daemon::{App, now};
use crate::layout::{self, Key};
use crate::{adapter, archive, attention, views};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{self, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::broadcast::error::RecvError;

/// Built into the binary. Debug builds read from disk, so the UI can be edited without rebuilding.
macro_rules! ui {
    ($name:literal) => {
        if cfg!(debug_assertions) {
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/", $name)).unwrap_or_default()
        } else {
            include_str!(concat!("ui/", $name)).to_owned()
        }
    };
}

const JS: &str = "text/javascript; charset=utf-8";

type Ctx = State<Arc<App>>;

pub struct Fail(StatusCode, String);

impl<E: Into<anyhow::Error>> From<E> for Fail {
    fn from(e: E) -> Self {
        Fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{:#}", e.into()))
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

type Reply = Result<Json<Value>, Fail>;

fn found(v: Option<impl serde::Serialize>) -> Reply {
    v.map_or(Err(Fail(StatusCode::NOT_FOUND, "not found".into())), |v| Ok(Json(serde_json::to_value(v)?)))
}

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .route("/inbox", get(inbox))
        .route("/overview", get(async |State(a): Ctx, Query(o): Query<Overview>| found(Some(views::overview(&a.store(), now(), o.all)?))))
        .route("/sessions", get(async |State(a): Ctx| found(Some(views::sessions(&a.store())?))))
        .route("/sessions/{id}/card", get(async |State(a): Ctx, Path(id): Path<String>| found(views::card(&a.store(), &id, now())?)))
        .route("/sessions/{id}/state", get(async |State(a): Ctx, Path(id): Path<String>| found(views::state(&a.store(), &id)?)))
        .route("/sessions/{id}/timeline", get(timeline))
        .route("/sessions/{id}/open", post(open))
        .route("/sessions/{id}/note", post(note))
        .route("/events/{id}", get(async |State(a): Ctx, Path(id): Path<i64>| found(views::event(&a.store(), id)?)))
        .route("/events/{id}/clear", post(clear))
        .route("/settings", post(settings))
        .route("/stats", get(async |State(a): Ctx, Query(s): Query<Stats>| found(Some(views::stats(&a.store(), now(), s.today)?))))
        .route("/names", post(rename))
        .route("/groups", post(gather))
        .route("/moves", post(shift))
        .route("/positions", post(position))
        .route("/moves/undo", post(restore))
        .route("/archive", get(async |State(a): Ctx, Query(s): Query<Search>| found(Some(archive::list(&a.store(), &s.q)?))).post(archive_add))
        .route("/archive/{id}", get(async |State(a): Ctx, Path(id): Path<i64>| found(archive::get(&a.store(), id)?)).post(archive_rename).delete(archive_delete))
        .route("/stream", get(stream))
        .layer(middleware::from_fn_with_state(app.clone(), needs_token));
    Router::new()
        .route("/", get(|| async { file("text/html; charset=utf-8", ui!("index.html")) }))
        .route("/app.js", get(|| async { file(JS, ui!("app.js")) }))
        .route("/base.js", get(|| async { file(JS, ui!("base.js")) }))
        .route("/canvas.js", get(|| async { file(JS, ui!("canvas.js")) }))
        .route("/panel.js", get(|| async { file(JS, ui!("panel.js")) }))
        .route("/pages.js", get(|| async { file(JS, ui!("pages.js")) }))
        .route("/drag.js", get(|| async { file(JS, ui!("drag.js")) }))
        .route("/line.js", get(|| async { file(JS, ui!("line.js")) }))
        .route("/style.css", get(|| async { file("text/css; charset=utf-8", ui!("style.css")) }))
        .nest("/api/v1", api)
        .layer(middleware::from_fn_with_state(app.clone(), local_only))
        .with_state(app)
}

fn file(kind: &'static str, body: String) -> Response {
    let csp = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
    let headers = [(header::CONTENT_TYPE, kind), (header::CONTENT_SECURITY_POLICY, csp), (header::CACHE_CONTROL, "no-store")];
    (headers, body).into_response()
}

/// Rejects other sites: a wrong Host means DNS rebinding, a wrong Origin means another page is calling.
async fn local_only(State(app): Ctx, headers: HeaderMap, req: Request, next: Next) -> Response {
    let hosts = [format!("127.0.0.1:{}", app.port), format!("localhost:{}", app.port)];
    let get = |h| headers.get(h).and_then(|v| v.to_str().ok());
    let host_ok = get(header::HOST).is_some_and(|h| hosts.iter().any(|x| x == h));
    let origin_ok = !headers.contains_key(header::ORIGIN) || get(header::ORIGIN).is_some_and(|o| hosts.iter().any(|x| o == format!("http://{x}")));
    if host_ok && origin_ok { next.run(req).await } else { Fail(StatusCode::FORBIDDEN, "wrong host or origin".into()).into_response() }
}

async fn needs_token(State(app): Ctx, headers: HeaderMap, req: Request, next: Next) -> Response {
    let given = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    let same = given.len() == app.token.len() && given.bytes().zip(app.token.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
    if same { next.run(req).await } else { Fail(StatusCode::UNAUTHORIZED, "missing or wrong token".into()).into_response() }
}

#[derive(Deserialize)]
struct Overview {
    #[serde(default)]
    all: bool,
}

async fn inbox(State(a): Ctx) -> Reply {
    let (store, now) = (a.store(), now());
    let mut v = serde_json::to_value(views::inbox(&store, now)?)?;
    v["attention"] = serde_json::to_value(attention::load(&store, now)?)?;
    v["names"] = layout::names(&store)?;
    for flag in ["archive_all", "focus_hides"] {
        v[flag] = json!(store.setting(flag)?.as_deref() == Some("1"));
    }
    v["harnesses"] = adapter::all().iter().map(|h| (h.id().to_owned(), json!(h.capabilities()))).collect::<serde_json::Map<_, _>>().into();
    Ok(Json(v))
}

async fn timeline(State(a): Ctx, Path(id): Path<String>, Query(f): Query<views::Filter>) -> Reply {
    found(Some(views::timeline(&a.store(), &id, &f)?))
}

fn changed(a: &App, session: Option<&str>) -> Reply {
    let _ = a.updates.send(json!({"type": "change", "session_id": session}));
    Ok(Json(json!({"ok": true})))
}

async fn open(State(a): Ctx, Path(id): Path<String>) -> Reply {
    {
        let store = a.store();
        let row = views::sessions(&store)?.into_iter().find(|s| s.session_id == id);
        let Some(row) = row else { return Err(Fail(StatusCode::NOT_FOUND, "not found".into())) };
        attention::opened(&store, &id, row.folder.as_deref(), now())?;
    }
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Note {
    text: String,
}

async fn note(State(a): Ctx, Path(id): Path<String>, Json(n): Json<Note>) -> Reply {
    let text: String = crate::redact::text(n.text.trim()).chars().take(500).collect();
    a.store().set_session(&id, "note", Some(text).filter(|t| !t.is_empty()))?;
    changed(&a, Some(&id))
}

/// Takes an item out of the inbox: work reviewed, or a request that is no longer real.
async fn clear(State(a): Ctx, Path(id): Path<i64>) -> Reply {
    let session = {
        let store = a.store();
        let Some(e) = store.event(id)? else { return Err(Fail(StatusCode::NOT_FOUND, "not found".into())) };
        store.exec("INSERT OR IGNORE INTO cleared VALUES (?, ?)", &[&id, &now()])?;
        attention::acted(&store, &e.session_id, now())?;
        e.session_id
    };
    changed(&a, Some(&session))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    notify_critical: Option<bool>,
    notify_breaks: Option<bool>,
    break_minutes: Option<u16>,
    review_limit: Option<u16>,
    /// Save every conversation to the archive after each turn.
    archive_all: Option<bool>,
    /// Take everything outside the focus off the map, instead of fading it.
    focus_hides: Option<bool>,
    /// "project:1", "group:2" or "session:abc", or "" for no focus.
    focus: Option<String>,
}

async fn settings(State(a): Ctx, Json(s): Json<Settings>) -> Reply {
    if s.focus.as_ref().is_some_and(|f| !f.is_empty() && Key::parse(f).is_none()) {
        return Err(Fail(StatusCode::BAD_REQUEST, "unknown focus".into()));
    }
    let flag = |b: bool| if b { "1".to_owned() } else { "0".to_owned() };
    let values = [
        ("notify_critical", s.notify_critical.map(flag)),
        ("notify_breaks", s.notify_breaks.map(flag)),
        ("archive_all", s.archive_all.map(flag)),
        ("focus_hides", s.focus_hides.map(flag)),
        ("break_minutes", s.break_minutes.map(|n| n.clamp(1, 480).to_string())),
        ("review_limit", s.review_limit.map(|n| n.clamp(1, 100).to_string())),
        ("focus", s.focus),
    ];
    for (k, v) in values {
        if let Some(v) = v {
            a.store().set(k, &v)?;
        }
    }
    changed(&a, None)
}

#[derive(Deserialize)]
struct Stats {
    today: i64,
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    q: String,
}

#[derive(Deserialize)]
struct Name {
    key: String,
    /// Empty goes back to the default.
    name: String,
}

#[derive(Deserialize)]
struct Move {
    key: String,
    to: String,
}

/// Tells open pages, or says there was nothing to change.
fn changed_if(a: &App, ok: bool) -> Reply {
    if ok { changed(a, None) } else { Err(Fail(StatusCode::NOT_FOUND, "not found".into())) }
}

fn key(s: &str) -> Result<Key, Fail> {
    Key::parse(s).ok_or_else(|| Fail(StatusCode::BAD_REQUEST, format!("not a project, group or session: {s}")))
}

async fn rename(State(a): Ctx, Json(n): Json<Name>) -> Reply {
    let ok = layout::rename(&a.store(), &key(&n.key)?, &n.name)?;
    changed_if(&a, ok)
}

#[derive(Deserialize)]
struct NewGroup {
    /// The key of the project it goes in.
    project: String,
    sessions: Vec<String>,
    #[serde(default)]
    name: String,
}

async fn gather(State(a): Ctx, Json(g): Json<NewGroup>) -> Reply {
    let moved = layout::gather(&a.store(), &key(&g.project)?, &g.sessions, &g.name).map_err(|e| Fail(StatusCode::CONFLICT, format!("Could not make the group: {e}.")))?;
    let _ = changed(&a, None);
    found(Some(moved))
}

async fn shift(State(a): Ctx, Json(m): Json<Move>) -> Reply {
    let moved = layout::shift(&a.store(), &key(&m.key)?, &m.to).map_err(|e| Fail(StatusCode::CONFLICT, format!("Could not move it: {e}.")))?;
    let _ = changed(&a, None);
    found(Some(moved))
}

#[derive(Deserialize)]
struct Positions {
    #[serde(default)]
    clear: bool,
    at: Vec<layout::Position>,
}

async fn position(State(a): Ctx, Json(p): Json<Positions>) -> Reply {
    let before = layout::position(&a.store(), p.clear, &p.at)?;
    let _ = changed(&a, None);
    Ok(Json(json!({"before": before})))
}

async fn restore(State(a): Ctx, Json(u): Json<layout::Undo>) -> Reply {
    layout::restore(&a.store(), &u).map_err(|_| Fail(StatusCode::CONFLICT, "Could not undo: the group or project is gone.".into()))?;
    changed(&a, None)
}

/// Either a conversation, by session, or something the user wrote or pasted.
#[derive(Deserialize)]
#[serde(untagged)]
enum NewEntry {
    Session { session_id: String },
    Note { title: String, text: String },
}

async fn archive_add(State(a): Ctx, Json(n): Json<NewEntry>) -> Reply {
    let id = match n {
        NewEntry::Session { session_id } => {
            let app = a.clone();
            tokio::task::spawn_blocking(move || app.archive(&session_id, false)).await??.ok_or_else(|| {
                Fail(StatusCode::CONFLICT, "Could not save: the agent has no transcript for this conversation yet, or has already deleted it.".into())
            })?
        }
        NewEntry::Note { text, .. } if text.trim().is_empty() => return Err(Fail(StatusCode::BAD_REQUEST, "Nothing to save: the text is empty.".into())),
        NewEntry::Note { title, text } => archive::add_note(&a.store(), &title, &text, now())?,
    };
    let _ = changed(&a, None);
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
struct Title {
    title: String,
}

async fn archive_rename(State(a): Ctx, Path(id): Path<i64>, Json(t): Json<Title>) -> Reply {
    let ok = archive::rename(&a.store(), id, &t.title)?;
    changed_if(&a, ok)
}

async fn archive_delete(State(a): Ctx, Path(id): Path<i64>) -> Reply {
    let ok = archive::delete(&a.store(), id)?;
    changed_if(&a, ok)
}

async fn stream(State(a): Ctx) -> impl IntoResponse {
    let events = futures_util::stream::unfold(a.updates.subscribe(), |mut rx| async move {
        let v = match rx.recv().await {
            Ok(v) => v,
            Err(RecvError::Lagged(_)) => json!({"type": "change"}), // the UI refetches everything it shows
            Err(RecvError::Closed) => return None,
        };
        Some((Ok::<_, std::convert::Infallible>(sse::Event::default().data(v.to_string())), rx))
    });
    Sse::new(events).keep_alive(sse::KeepAlive::default())
}
