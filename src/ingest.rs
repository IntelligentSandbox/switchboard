//! Raw payload -> redact -> store -> normalize -> link and score -> event log.
use crate::adapter::{self, Harness, Item};
use crate::event::{Actor, Category, Draft, Event, Kind, Level, Risk, ToolAction};
use crate::risk::{self, Action, Place, Rules};
use crate::store::{Extra, Store};
use crate::redact;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Ingest {
    adapters: Vec<Box<dyn Harness>>,
    pub rules: Rules,
    home: PathBuf,
    /// cwd -> (worktree root, project)
    places: HashMap<String, (PathBuf, PathBuf)>,
}

/// What the daemon should do after an ingest.
#[derive(Default, Debug)]
pub struct Outcome {
    pub session_id: Option<String>,
    /// New approval requests at critical risk.
    pub critical: Vec<i64>,
    /// (harness, session, path) of transcripts worth reading soon.
    pub transcripts: Vec<(String, String, String)>,
    /// The user did something in this session: a prompt, an answer or an interrupt.
    pub user_acted: bool,
    /// Requests that this payload closed.
    pub resolved: Vec<i64>,
}

impl Ingest {
    pub fn new(rules: Rules, home: PathBuf) -> Self {
        Ingest { adapters: adapter::all(), rules, home, places: HashMap::new() }
    }

    fn adapter(&self, harness: &str) -> Result<&dyn Harness> {
        self.adapters.iter().find(|a| a.id() == harness).map(|a| a.as_ref()).with_context(|| format!("unknown harness {harness}"))
    }

    pub fn payload(&mut self, store: &mut Store, harness: &str, ts: i64, mut payload: Value) -> Result<Outcome> {
        redact::json(&mut payload);
        let items = self.adapter(harness)?.normalize(&payload);
        let tx = store.db.unchecked_transaction()?;
        let raw = store.add_raw(ts, harness, &payload.to_string())?;
        let mut out = Outcome { session_id: payload["session_id"].as_str().map(str::to_owned), ..Default::default() };
        for item in items {
            match item {
                Item::Event(d) => self.event(store, harness, ts, raw, d, &mut out)?,
                Item::CloseCall(d) => {
                    let call = d.tool_call_id.clone();
                    let state = store.events("tool_call_id = ?1 AND kind IN ('tool_start', 'tool_end', 'tool_error')", &[&call])?;
                    if matches!(state.as_slice(), [only] if only.kind == Kind::ToolStart) {
                        self.event(store, harness, ts, raw, d, &mut out)?;
                    }
                }
                Item::Text { session_id, agent_id, turn_id, message_id, delta } => {
                    store.exec(
                        "INSERT INTO texts VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                         ON CONFLICT(session_id, message_id) DO UPDATE SET body = body || ?6",
                        &[&session_id, &message_id, &agent_id, &turn_id, &ts, &delta, &raw],
                    )?;
                }
                Item::ReadTranscript { session_id, path } => out.transcripts.push((harness.to_owned(), session_id, path)),
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Records the exact text-to-call links from a transcript.
    pub fn transcript(&self, store: &Store, harness: &str, session: &str, text: &str) -> Result<()> {
        let t = self.adapter(harness)?.read_transcript(text);
        let tx = store.db.unchecked_transaction()?;
        for (call, said) in t.stated {
            store.exec("INSERT INTO stated VALUES (?1, ?2) ON CONFLICT(tool_call_id) DO UPDATE SET body = ?2", &[&call, &redact::text(&said)])?;
        }
        if let Some(n) = t.context_used {
            store.set_session(session, "context_used", n)?;
        }
        Ok(tx.commit()?)
    }

    fn judge(&self, category: Category, a: &ToolAction, cwd: Option<&str>, root: &Path) -> (Category, Risk) {
        let cwd = risk::resolve(Path::new(cwd.unwrap_or("/")));
        let scratch = a.scratch.as_deref().map(|s| risk::resolve(Path::new(s)));
        let action = Action {
            command: a.command.as_deref(),
            reads: a.reads.iter().map(String::as_str).collect(),
            writes: a.writes.iter().map(String::as_str).collect(),
            change: a.change.as_ref().map(|(o, n)| (o.as_str(), n.as_str())),
        };
        self.rules.score(category, &action, &Place { cwd: &cwd, root, scratch: scratch.as_deref(), home: &self.home })
    }

    /// Scores what is still waiting for the user again, after the rules changed. Anything already decided keeps the
    /// level it had at the time. Returns the requests that have become critical.
    pub fn recheck(&mut self, store: &Store) -> Result<Vec<i64>> {
        let mut critical = vec![];
        for request in store.open_requests(None)?.into_iter().filter(|r| r.kind == Kind::ApprovalRequested) {
            let mut same = store.events("tool_call_id = ? AND kind = 'tool_start'", &[&request.tool_call_id])?;
            same.push(request);
            for e in same {
                let Some(raw) = store.raw(e.raw_ref)? else { continue };
                let items = self.adapter(&e.harness)?.normalize(&serde_json::from_str(&raw)?);
                let draft = items.into_iter().find_map(|i| match i {
                    Item::Event(d) if d.kind == e.kind => Some(d),
                    _ => None,
                });
                let Some(Draft { action: Some(a), cwd, category, .. }) = draft else { continue };
                let root = match cwd.as_deref() {
                    Some(c) => self.place(c).0,
                    None => self.home.clone(),
                };
                let (_, risk) = self.judge(category, &a, cwd.as_deref(), &root);
                if risk == e.risk {
                    continue;
                }
                store.exec("INSERT INTO rechecked VALUES (?1, ?2) ON CONFLICT(event_id) DO UPDATE SET risk = ?2", &[&e.id, &serde_json::to_string(&risk)?])?;
                if e.kind == Kind::ApprovalRequested && risk.level == Level::Critical && e.risk.level != Level::Critical {
                    critical.push(e.id);
                }
            }
        }
        Ok(critical)
    }

    fn event(&mut self, store: &Store, harness: &str, ts: i64, raw: i64, mut d: Draft, out: &mut Outcome) -> Result<()> {
        let session = d.session_id.clone();
        let (root, project) = match &d.cwd {
            Some(c) => self.place(c),
            None => (self.home.clone(), self.home.clone()),
        };
        let mut risk = Risk::quiet();
        if let Some(a) = d.action.take() {
            (d.category, risk) = self.judge(d.category, &a, d.cwd.as_deref(), &root);
        }

        let mut ref_id = None;
        match d.kind {
            Kind::ApprovalRequested => {
                // PermissionRequest has no call id. Accept a match only if there is exactly one.
                let hash = d.detail_str("input_hash");
                let open: Vec<Event> = store.events(
                    "session_id = ?1 AND agent_id IS ?2 AND kind = 'tool_start' AND json_extract(detail, '$.input_hash') = ?3
                     AND NOT EXISTS (SELECT 1 FROM events r WHERE r.ref_id = e.id)
                     AND NOT EXISTS (SELECT 1 FROM events r WHERE r.kind = 'approval_requested' AND r.tool_call_id = e.tool_call_id)",
                    &[&session, &d.agent_id, &hash],
                )?;
                match open.as_slice() {
                    [call] => d.tool_call_id = call.tool_call_id.clone(),
                    many => d.detail["unmatched"] = json!(many.len()),
                }
            }
            Kind::ToolEnd | Kind::ToolError => {
                if let Some(start) = store.events("tool_call_id = ?1 AND kind = 'tool_start'", &[&d.tool_call_id])?.pop() {
                    (ref_id, d.category, risk) = (Some(start.id), start.category, start.risk);
                }
                let denied = d.detail_str("outcome").as_deref() == Some("denied");
                let hash = d.detail_str("input_hash");
                for r in store.open_requests(Some(&session))? {
                    let same_call = r.tool_call_id.is_some() && r.tool_call_id == d.tool_call_id;
                    let same_input = r.tool_call_id.is_none() && r.agent_id == d.agent_id && r.detail_str("input_hash") == hash.as_deref();
                    if r.kind == Kind::ApprovalRequested && (same_call || same_input) {
                        self.resolve(store, ts, raw, &r, if denied { "denied" } else { "allowed" }, out)?;
                    }
                }
            }
            Kind::QuestionAnswered => {
                let asked = store.events("tool_call_id = ?1 AND kind = 'question_asked'", &[&d.tool_call_id])?.pop();
                ref_id = asked.map(|e| e.id);
                out.resolved.extend(ref_id);
            }
            // The agent has moved on, so nothing it asked before can still be waiting.
            Kind::Prompt | Kind::TurnEnd | Kind::Interrupted | Kind::SubagentStop | Kind::SessionEnd => {
                let denied = d.detail_str("reason").as_deref() == Some("permission_denied");
                let whole_session = matches!(d.kind, Kind::Interrupted | Kind::SessionEnd);
                for r in store.open_requests(Some(&session))? {
                    if whole_session || r.agent_id == d.agent_id {
                        self.resolve(store, ts, raw, &r, if denied { "denied" } else { "closed" }, out)?;
                    }
                }
            }
            _ => {}
        }
        out.user_acted |= d.actor == Actor::User;

        let parent = match &d.agent_id {
            Some(a) => self.parent_agent(store, &session, a)?,
            None => None,
        };
        let critical = d.kind == Kind::ApprovalRequested && risk.level == Level::Critical;
        let x = Extra {
            ts,
            harness: harness.to_owned(),
            raw_ref: raw,
            ref_id,
            parent_agent_id: parent,
            project: Some(project.to_string_lossy().into_owned()),
            risk,
        };
        let id = store.add_event(&d, &x)?;
        // Working in a deleted session again brings it back.
        if d.kind == Kind::Prompt && d.actor == Actor::User {
            crate::trash::take_out(store, &session, ts)?;
        } else if d.kind != Kind::SessionEnd {
            crate::trash::wake(store, &session, ts)?;
        }
        if critical {
            out.critical.push(id);
        }
        Ok(())
    }

    fn resolve(&self, store: &Store, ts: i64, raw: i64, r: &Event, decision: &str, out: &mut Outcome) -> Result<()> {
        let question = r.kind == Kind::QuestionAsked;
        let summary = match decision {
            "allowed" => format!("Allowed: {}", r.summary),
            "denied" => format!("Denied: {}", r.summary),
            _ => format!("Closed without an answer: {}", r.summary),
        };
        let d = Draft {
            kind: if question { Kind::QuestionAnswered } else { Kind::ApprovalResolved },
            actor: if decision == "closed" { Actor::System } else { Actor::User },
            category: Category::User,
            summary,
            session_id: r.session_id.clone(),
            agent_id: r.agent_id.clone(),
            turn_id: r.turn_id.clone(),
            tool_call_id: r.tool_call_id.clone(),
            cwd: r.cwd.clone(),
            // No hook reports the answer itself, so it is read from what happened next.
            detail: json!({"decision": decision, "inferred": true}),
            action: None,
        };
        let x = Extra {
            ts,
            harness: r.harness.clone(),
            raw_ref: raw,
            ref_id: Some(r.id),
            parent_agent_id: r.parent_agent_id.clone(),
            project: r.project.clone(),
            risk: r.risk.clone(),
        };
        store.add_event(&d, &x)?;
        out.resolved.push(r.id);
        out.user_acted |= decision != "closed";
        Ok(())
    }

    /// The subagent that spawned this one. None means the main agent, or not known yet.
    fn parent_agent(&self, store: &Store, session: &str, agent: &str) -> Result<Option<String>> {
        let spawn = store.events(
            "session_id = ?1 AND kind = 'tool_end' AND category = 'delegate' AND json_extract(detail, '$.spawned_agent_id') = ?2",
            &[&session, &agent],
        )?;
        Ok(spawn.into_iter().next().and_then(|e| e.agent_id))
    }

    fn place(&mut self, cwd: &str) -> (PathBuf, PathBuf) {
        if let Some(p) = self.places.get(cwd) {
            return p.clone();
        }
        let root = risk::worktree_root(Path::new(cwd));
        let project = main_repo(&root).unwrap_or_else(|| root.clone());
        self.places.insert(cwd.to_owned(), (root.clone(), project.clone()));
        (root, project)
    }
}

/// For a linked git worktree, the repository it belongs to, so all its worktrees count as one project.
fn main_repo(root: &Path) -> Option<PathBuf> {
    let link = std::fs::read_to_string(root.join(".git")).ok()?;
    let gitdir = PathBuf::from(link.strip_prefix("gitdir:")?.trim());
    let common = gitdir.ancestors().find(|p| p.file_name().is_some_and(|n| n == ".git"))?;
    common.parent().map(Path::to_owned)
}

impl Draft {
    fn detail_str(&self, key: &str) -> Option<String> {
        self.detail.get(key).and_then(Value::as_str).map(str::to_owned)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn replay_into(store: &mut Store, name: &str, start: i64) -> Vec<Outcome> {
        let path = format!("{}/tests/fixtures/claude-code/2.1.358/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
        let mut ingest = Ingest::new(Rules::parse(risk::DEFAULT_RULES).unwrap(), "/home/user".into());
        let text = std::fs::read_to_string(path).unwrap();
        text.lines()
            .map(|l| {
                let v: Value = serde_json::from_str(l).unwrap();
                ingest.payload(store, "claude-code", start + v["ms"].as_i64().unwrap(), v["payload"].clone()).unwrap()
            })
            .collect()
    }

    pub fn replay(name: &str) -> (Store, Vec<Event>, Vec<Outcome>) {
        let mut store = Store::memory();
        let out = replay_into(&mut store, name, 1_000_000);
        let events = store.events("1", &[]).unwrap();
        (store, events, out)
    }

    fn of(events: &[Event], kind: Kind) -> Vec<&Event> {
        events.iter().filter(|e| e.kind == kind).collect()
    }

    fn decisions(events: &[Event]) -> Vec<&str> {
        of(events, Kind::ApprovalResolved).iter().map(|e| e.detail_str("decision").unwrap()).collect()
    }

    #[test]
    fn every_fixture_replays() {
        let dir = format!("{}/tests/fixtures/claude-code/2.1.358", env!("CARGO_MANIFEST_DIR"));
        for f in std::fs::read_dir(dir).unwrap() {
            let name = f.unwrap().path().file_stem().unwrap().to_string_lossy().into_owned();
            if name != "mcp_server_received" {
                let (_, events, _) = replay(&name);
                assert!(!of(&events, Kind::Prompt).is_empty(), "{name}");
            }
        }
    }

    #[test]
    fn approvals_are_linked_and_resolved() {
        for (name, want) in [
            ("approval_hook_allows", vec!["allowed"]),
            ("approval_terminal_yes", vec!["allowed"]),
            ("approval_hook_denies", vec!["denied"]),
            ("approval_terminal_no", vec!["denied"]),
            ("approval_identical_calls", vec!["allowed"; 3]),
            ("approval_two_subagents", vec!["allowed"; 2]),
        ] {
            let (store, events, _) = replay(name);
            assert_eq!(decisions(&events), want, "{name}");
            assert!(of(&events, Kind::ApprovalRequested).iter().all(|e| e.tool_call_id.is_some()), "{name}: every request has a call id");
            assert!(store.open_requests(None).unwrap().is_empty(), "{name}");
        }
    }

    #[test]
    fn two_subagents_with_one_command_get_their_own_calls() {
        let (_, events, _) = replay("approval_two_subagents");
        let req = of(&events, Kind::ApprovalRequested);
        assert_eq!(req.len(), 2);
        for r in req {
            let start = events.iter().find(|e| e.kind == Kind::ToolStart && e.tool_call_id == r.tool_call_id).unwrap();
            assert_eq!(start.agent_id, r.agent_id);
        }
    }

    #[test]
    fn unanswered_approval_stays_open() {
        for name in ["approval_hook_timeout", "approval_hook_crash"] {
            let (store, events, _) = replay(name);
            // The recording ends with the prompt still on screen, or with the session closing.
            let ended = !of(&events, Kind::SessionEnd).is_empty();
            assert_eq!(store.open_requests(None).unwrap().len(), if ended { 0 } else { 1 }, "{name}");
            assert!(!decisions(&events).contains(&"allowed"), "{name}");
        }
    }

    #[test]
    fn questions_and_compaction() {
        let (_, events, _) = replay("question_asked");
        let (q, a) = (of(&events, Kind::QuestionAsked), of(&events, Kind::QuestionAnswered));
        assert_eq!((q.len(), a.len()), (1, 1));
        assert_eq!((a[0].ref_id, a[0].summary.as_str(), a[0].actor), (Some(q[0].id), "Red", Actor::User));
        assert!(of(&events, Kind::ApprovalRequested).is_empty(), "a question is not an approval");

        for name in ["compact_manual", "compact_auto"] {
            let (_, events, _) = replay(name);
            let c = of(&events, Kind::ContextCompacted);
            assert_eq!(c.len(), 1);
            assert!(c[0].detail_str("summary").unwrap().starts_with("1. Primary Request"));
            assert!(!c[0].detail_str("summary").unwrap().contains("</summary>"));
        }
    }

    #[test]
    fn events_cannot_be_changed() {
        let (store, _, _) = replay("question_asked");
        assert!(store.exec("UPDATE events SET summary = 'x'", &[]).is_err());
    }

    #[test]
    fn transcript_links_text_to_calls() {
        let line = |id: &str, block: Value| json!({"type": "assistant", "message": {"id": id, "content": [block], "usage": {"input_tokens": 5, "output_tokens": 2}}}).to_string();
        let t = [
            line("m1", json!({"type": "text", "text": "Because A."})),
            line("m1", json!({"type": "tool_use", "id": "t1"})),
            line("m2", json!({"type": "tool_use", "id": "t2"})),
        ]
        .join("\n");
        let got = adapter::claude::Claude.read_transcript(&t);
        assert_eq!(got.stated, [("t1".to_owned(), "Because A.".to_owned())]);
        assert_eq!(got.context_used, Some(7));
    }

    #[test]
    fn secrets_never_reach_the_database() {
        let mut store = Store::memory();
        let mut ingest = Ingest::new(Rules::parse(risk::DEFAULT_RULES).unwrap(), "/home/user".into());
        let secret = format!("{}{}", "sk-ant-", "api03-SECRETSECRETSECRET");
        let p = json!({"session_id": "s", "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_use_id": "t", "cwd": "/",
                       "tool_input": {"command": format!("API_KEY={secret} ./run")}});
        ingest.payload(&mut store, "claude-code", 1, p).unwrap();
        let all: String = store.db.query_row("SELECT (SELECT group_concat(body) FROM raw) || (SELECT group_concat(detail || summary) FROM events)", [], |r| r.get(0)).unwrap();
        assert!(!all.contains("SECRETSECRET"), "{all}");
    }
}
