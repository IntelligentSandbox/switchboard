//! Claude Code hooks. Behaviour verified in docs/claude-code.md.
use super::{Answer, Capabilities, Harness, Item, Message, Source, Tool, Transcript, cap, first_line, fnv, is_memory, str_of};
use crate::event::{Actor, Category, Draft, Kind, ToolAction};
use serde_json::{Map, Value, json};

/// Every hook `sb install` registers.
pub const HOOKS: &[&str] = &[
    "SessionStart", "UserPromptSubmit", "PreToolUse", "PermissionRequest", "PermissionDenied", "PostToolUse", "PostToolUseFailure",
    "PostToolBatch", "MessageDisplay", "SubagentStart", "SubagentStop", "Stop", "StopFailure", "Interrupt", "InstructionsLoaded",
    "PostCompact", "Elicitation", "ElicitationResult", "SessionEnd",
];

pub struct Claude;

/// Forms have no call id. A server shows one at a time.
fn form(p: &Value) -> String {
    format!("form-{}-{}", p["session_id"].as_str().unwrap_or_default(), p["mcp_server_name"].as_str().unwrap_or_default())
}

impl Harness for Claude {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn name(&self) -> &'static str {
        "Claude Code"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { approve: true, inject_context: true, subagents: true, compaction_summary: true }
    }

    fn asks<'a>(&self, p: &'a Value) -> Option<&'a str> {
        let hook = p["hook_event_name"].as_str()?;
        (hook == "PermissionRequest" || hook == "Elicitation" || hook == "PreToolUse" && p["tool_name"] == "AskUserQuestion").then(|| p["session_id"].as_str())?
    }

    fn answer(&self, p: &Value, a: &Answer) -> Result<Value, String> {
        let input = &p["tool_input"];
        let message = a.message.as_deref().map(str::trim).filter(|m| !m.is_empty());
        let decision = if !a.allow {
            // The agent sees this where the command's output would be, so it has to say who is speaking.
            let what = match p["tool_name"].as_str() {
                Some("AskUserQuestion") => "The user chose not to answer",
                Some("ExitPlanMode") => "The user did not approve the plan",
                _ => "The user denied this",
            };
            let message = message.map_or_else(|| format!("{what}. Stop and wait for them to say how to go on."), |m| format!("{what} and said: {m}"));
            json!({"behavior": "deny", "message": message})
        } else if p["tool_name"] == "AskUserQuestion" {
            let mut answers = Map::new();
            for q in input["questions"].as_array().into_iter().flatten().filter_map(|q| q["question"].as_str()) {
                let given = match &a.answers.get(q) {
                    Some(Value::String(s)) => s.trim().to_owned(),
                    Some(Value::Array(all)) => all.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
                    _ => String::new(),
                };
                if given.is_empty() {
                    return Err(format!("there is no answer to: {q}"));
                }
                answers.insert(q.to_owned(), json!(given));
            }
            let mut input = input.clone();
            input["answers"] = json!(answers);
            json!({"behavior": "allow", "updatedInput": input})
        } else if p["tool_name"] == "ExitPlanMode" {
            json!({"behavior": "allow", "updatedInput": input})
        } else {
            json!({"behavior": "allow"})
        };
        Ok(json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}}))
    }

    fn normalize(&self, p: &Value) -> Vec<Item> {
        let Some(session_id) = str_of(p, "session_id") else { return vec![] };
        let hook = p["hook_event_name"].as_str().unwrap_or_default();
        let tool = p["tool_name"].as_str().unwrap_or_default();
        let agent_id = str_of(p, "agent_id");
        let agent = if agent_id.is_some() { Actor::Subagent } else { Actor::Agent };
        let draft = |kind, actor, category, summary: String, detail: Value| Draft {
            kind,
            actor,
            category,
            summary,
            session_id: session_id.clone(),
            agent_id: agent_id.clone(),
            turn_id: str_of(p, "prompt_id"),
            tool_call_id: str_of(p, "tool_use_id"),
            cwd: str_of(p, "cwd"),
            detail,
            action: None,
        };
        let one = |kind, actor, category, summary: String, detail| vec![Item::Event(draft(kind, actor, category, summary, detail))];
        let transcript = |key: &str| str_of(p, key).map(|path| Item::ReadTranscript(Source { session_id: session_id.clone(), agent_id: agent_id.clone(), path }));
        let other = Category::Other;

        match hook {
            "SessionStart" => {
                let source = p["source"].as_str().unwrap_or("startup");
                one(Kind::SessionStart, Actor::System, other, format!("Session started ({source})"), json!({"source": source, "model": p["model"]}))
            }
            "UserPromptSubmit" => {
                let text = p["prompt"].as_str().unwrap_or_default();
                // Claude Code delivers background-task results as prompts nobody typed.
                let actor = if text.trim_start().starts_with("<task-notification") { Actor::System } else { Actor::User };
                one(Kind::Prompt, actor, Category::User, first_line(text), json!({"text": text}))
            }
            "PreToolUse" if tool == "AskUserQuestion" => {
                let qs = &p["tool_input"]["questions"];
                let summary = qs[0]["question"].as_str().unwrap_or("Question").to_owned();
                one(Kind::QuestionAsked, agent, Category::User, first_line(&summary), json!({"questions": qs}))
            }
            "PreToolUse" => {
                let t = Tool::claude(p);
                let mut d = draft(Kind::ToolStart, agent, t.category, t.summary, t.detail);
                d.action = Some(t.action);
                vec![Item::Event(d)]
            }
            // The question itself was already recorded by PreToolUse.
            "PermissionRequest" if tool == "AskUserQuestion" => vec![],
            "PermissionRequest" => {
                let t = Tool::claude(p);
                let mut d = draft(Kind::ApprovalRequested, agent, t.category, t.summary, t.detail);
                d.action = Some(t.action);
                vec![Item::Event(d)]
            }
            // The form is shown once this hook ends, so it can only be filled in there.
            "Elicitation" => {
                let text = p["message"].as_str().unwrap_or("A form");
                let detail = json!({"questions": [{"question": text, "header": p["mcp_server_name"]}], "in_terminal": true});
                vec![Item::Event(Draft { tool_call_id: Some(form(p)), ..draft(Kind::QuestionAsked, agent, Category::User, first_line(text), detail) })]
            }
            "ElicitationResult" => {
                let action = p["action"].as_str().unwrap_or("accept");
                let summary = if action == "accept" { "Filled in the form" } else { "Turned the form down" };
                vec![Item::Event(Draft { tool_call_id: Some(form(p)), ..draft(Kind::QuestionAnswered, Actor::User, Category::User, summary.into(), json!({"action": action})) })]
            }
            "PostToolUse" if tool == "AskUserQuestion" => {
                let answers = &p["tool_response"]["answers"];
                let text = answers.as_object().map(|o| o.values().map(plain).collect::<Vec<_>>().join("; ")).unwrap_or_default();
                one(Kind::QuestionAnswered, Actor::User, Category::User, first_line(&text), json!({"answers": answers}))
            }
            "PostToolUse" => {
                let t = Tool::claude(p);
                let mut detail = t.detail;
                let r = &p["tool_response"];
                detail["output"] = json!(cap(&output(r)));
                detail["duration_ms"] = p["duration_ms"].clone();
                if let Some(id) = r["agentId"].as_str() {
                    detail["spawned_agent_id"] = json!(id);
                }
                if let Some(id) = r["task"]["id"].as_str() {
                    detail["task_id"] = json!(id);
                }
                vec![Item::Event(Draft { action: Some(t.action), ..draft(Kind::ToolEnd, agent, t.category, t.summary, detail) })]
            }
            "PostToolUseFailure" | "PermissionDenied" => {
                let t = Tool::claude(p);
                let mut detail = t.detail;
                let denied = hook == "PermissionDenied";
                detail["error"] = json!(cap(p[if denied { "reason" } else { "error" }].as_str().unwrap_or_default()));
                detail["outcome"] = json!(if denied { "denied" } else { "failed" });
                detail["duration_ms"] = p["duration_ms"].clone();
                vec![Item::Event(Draft { action: Some(t.action), ..draft(Kind::ToolError, agent, t.category, t.summary, detail) })]
            }
            // A denied call has no PostToolUse; its only trace is here.
            "PostToolBatch" => p["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["tool_name"] != "AskUserQuestion")
                .map(|c| {
                    let t = Tool::claude(c);
                    let mut detail = t.detail;
                    detail["error"] = json!(cap(&output(&c["tool_response"])));
                    detail["outcome"] = json!("denied");
                    let mut d = draft(Kind::ToolError, agent, t.category, t.summary, detail);
                    d.tool_call_id = str_of(c, "tool_use_id");
                    Item::CloseCall(d)
                })
                .collect(),
            "MessageDisplay" => str_of(p, "message_id")
                .map(|message_id| Item::Text {
                    session_id: session_id.clone(),
                    agent_id: agent_id.clone(),
                    turn_id: str_of(p, "prompt_id"),
                    message_id,
                    delta: p["delta"].as_str().unwrap_or_default().to_owned(),
                })
                .into_iter()
                .collect(),
            "SubagentStart" => {
                let kind = p["agent_type"].as_str().unwrap_or("subagent");
                one(Kind::SubagentStart, Actor::Subagent, Category::Delegate, format!("Subagent started: {kind}"), json!({"agent_type": kind}))
            }
            // An empty agent_type is one of Claude Code's internal agents.
            "SubagentStop" if p["agent_type"].as_str().is_none_or(str::is_empty) => vec![],
            "SubagentStop" => {
                let kind = p["agent_type"].as_str().unwrap_or_default();
                let detail = json!({"agent_type": kind, "message": cap(p["last_assistant_message"].as_str().unwrap_or_default())});
                let mut v = one(Kind::SubagentStop, Actor::Subagent, Category::Delegate, format!("Subagent finished: {kind}"), detail);
                v.extend(transcript("agent_transcript_path"));
                v
            }
            "Stop" => {
                let msg = p["last_assistant_message"].as_str().unwrap_or_default();
                let detail = json!({"message": cap(msg), "outcome": "finished", "context_window": p["context_window"]["context_window_size"]});
                let mut v = one(Kind::TurnEnd, agent, other, first_line(msg), detail);
                v.extend(transcript("transcript_path"));
                v
            }
            "StopFailure" => {
                let err = p["last_assistant_message"].as_str().or(p["error"].as_str()).unwrap_or("Unknown error");
                let detail = json!({"message": cap(err), "error": p["error"], "error_details": p["error_details"], "outcome": "failed"});
                one(Kind::TurnEnd, Actor::System, other, first_line(err), detail)
            }
            "Interrupt" => {
                let (source, reason) = (p["source"].as_str().unwrap_or("user"), p["reason"].as_str().unwrap_or("stop"));
                let actor = if source == "user" { Actor::User } else { Actor::System };
                let summary = if reason == "permission_denied" { "Denied, and stopped the turn" } else { "Interrupted" };
                let mut v = one(Kind::Interrupted, actor, Category::User, summary.into(), json!({"source": source, "reason": reason}));
                v.extend(transcript("transcript_path"));
                v
            }
            "InstructionsLoaded" => {
                let path = p["file_path"].as_str().unwrap_or_default();
                let detail = json!({"path": path, "reason": p["load_reason"], "scope": p["memory_type"]});
                one(Kind::InstructionsLoaded, Actor::System, Category::Memory, format!("Loaded {path}"), detail)
            }
            "PostCompact" => {
                let s = p["compact_summary"].as_str().unwrap_or_default().trim();
                let s = s.strip_prefix("<summary>").unwrap_or(s).strip_suffix("</summary>").unwrap_or(s).trim();
                let trigger = p["trigger"].as_str().unwrap_or("auto");
                let detail = json!({"summary": s, "trigger": trigger});
                one(Kind::ContextCompacted, Actor::System, other, format!("Context compacted ({trigger})"), detail)
            }
            "SessionEnd" => {
                let mut v = one(Kind::SessionEnd, Actor::System, other, "Session ended".into(), json!({"reason": p["reason"]}));
                v.extend(transcript("transcript_path"));
                v
            }
            _ => vec![],
        }
    }

    fn resume(&self, session: &str) -> String {
        format!("claude --resume {session}")
    }

    fn read_transcript(&self, text: &str, _main: bool) -> Transcript {
        let mut out = Transcript::default();
        // Blocks of one message are separate lines sharing `message.id`.
        let (mut message, mut said) = (String::new(), String::new());
        for row in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            if row["type"] != "assistant" {
                continue;
            }
            let m = &row["message"];
            let id = m["id"].as_str().unwrap_or_default();
            if id != message {
                message = id.to_owned();
                said.clear();
            }
            for b in m["content"].as_array().into_iter().flatten() {
                match b["type"].as_str() {
                    Some("text") => said.push_str(b["text"].as_str().unwrap_or_default()),
                    Some("tool_use") if !said.trim().is_empty() => {
                        out.stated.extend(b["id"].as_str().map(|id| (id.to_owned(), said.trim().to_owned())));
                    }
                    _ => {}
                }
            }
            let u = &m["usage"];
            let parts = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens"];
            let used: i64 = parts.iter().filter_map(|k| u[k].as_i64()).sum();
            if used > 0 && row["isSidechain"] != true {
                out.context_used = Some(used);
            }
        }
        out
    }

    fn transcript_path<'a>(&self, p: &'a Value) -> Option<&'a str> {
        p["transcript_path"].as_str().filter(|s| s.ends_with(".jsonl"))
    }

    fn conversation(&self, text: &str) -> Vec<Message> {
        let mut out: Vec<Message> = vec![];
        let mut questions: Vec<String> = vec![]; // ids of question calls, whose results are the user's words
        for row in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            if row["isSidechain"] == true || row["isMeta"] == true {
                continue;
            }
            let at = str_of(&row, "timestamp");
            let mut add = |role, text: &str| {
                if !text.trim().is_empty() {
                    out.push(Message { role, text: text.trim().to_owned(), at: at.clone() });
                }
            };
            let content = &row["message"]["content"];
            let blocks = || content.as_array().into_iter().flatten();
            match row["type"].as_str() {
                Some("user") if row["isCompactSummary"] == true => add("summary", &plain_text(content)),
                Some("user") => {
                    add("user", &typed(&plain_text(content)));
                    for b in blocks().filter(|b| b["type"] == "tool_result") {
                        if questions.iter().any(|q| b["tool_use_id"] == q.as_str()) {
                            add("user", &plain_text(&b["content"]));
                        }
                    }
                }
                Some("assistant") => {
                    for b in blocks() {
                        match b["type"].as_str() {
                            Some("text") => add("agent", b["text"].as_str().unwrap_or_default()),
                            Some("tool_use") if b["name"] == "AskUserQuestion" => {
                                questions.extend(str_of(b, "id"));
                                for q in b["input"]["questions"].as_array().into_iter().flatten() {
                                    add("agent", q["question"].as_str().unwrap_or_default());
                                }
                            }
                            Some("tool_use") => add("tool", &Tool::claude(&json!({"tool_name": b["name"], "tool_input": b["input"]})).summary),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// The text of a message, whether it is stored as a string or as blocks.
fn plain_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        _ => content.as_array().into_iter().flatten().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
    }
}

/// What the user typed. Claude Code stores slash commands, command output and its own notes as user messages too.
fn typed(s: &str) -> String {
    let inside = |tag: &str| s.split_once(&format!("<{tag}>")).and_then(|(_, r)| r.split_once(&format!("</{tag}>"))).map(|(t, _)| t.trim());
    if let Some(name) = inside("command-name") {
        return format!("{name} {}", inside("command-args").unwrap_or_default());
    }
    if ["<local-command-", "<task-notification"].iter().any(|t| s.trim_start().starts_with(t)) {
        return String::new();
    }
    let mut out = s.to_owned();
    while let Some(a) = out.find("<system-reminder>") {
        let end = out[a..].find("</system-reminder>").map_or(out.len(), |b| a + b + "</system-reminder>".len());
        out.replace_range(a..end, "");
    }
    out
}

impl Tool {
    fn claude(p: &Value) -> Tool {
        let name = p["tool_name"].as_str().unwrap_or("tool");
        let i = &p["tool_input"];
        let s = |k: &str| i[k].as_str().map(str::to_owned);
        let path = s("file_path").or_else(|| s("notebook_path")).or_else(|| s("path"));
        let mut action = ToolAction { scratch: str_of(p, "scratchpad_dir"), ..Default::default() };
        let mut detail = Map::new();
        detail.insert("tool".into(), json!(name));
        detail.insert("input_hash".into(), json!(fnv(&format!("{name}{i}"))));
        if let Some(d) = s("description") {
            detail.insert("description".into(), json!(d));
        }

        let (category, summary) = match name {
            "Bash" | "PowerShell" | "Monitor" => {
                let cmd = s("command").unwrap_or_default();
                detail.insert("command".into(), json!(cmd));
                action.command = Some(cmd.clone());
                (Category::Execute, first_line(&cmd))
            }
            "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" => {
                let what = path.clone().or_else(|| s("pattern")).unwrap_or_default();
                action.reads.extend(path.clone());
                (Category::Read, format!("{name} {what}"))
            }
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                let path = path.clone().unwrap_or_default();
                let edits = i["edits"].as_array().cloned().unwrap_or_else(|| vec![i.clone()]);
                let join = |keys: [&str; 3]| {
                    edits.iter().filter_map(|e| keys.iter().find_map(|k| e[*k].as_str())).collect::<Vec<_>>().join("\n")
                };
                let (old, new) = (join(["old_string", "old_source", ""]), join(["new_string", "content", "new_source"]));
                detail.insert("old".into(), json!(cap(&old)));
                detail.insert("new".into(), json!(cap(&new)));
                action.writes.push(path.clone());
                action.change = Some((old, new));
                (if is_memory(&path) { Category::Memory } else { Category::Edit }, format!("{name} {path}"))
            }
            "WebFetch" | "WebSearch" => (Category::Network, format!("{name} {}", s("url").or_else(|| s("query")).unwrap_or_default())),
            "Agent" | "Task" => (Category::Delegate, format!("Agent: {}", s("description").unwrap_or_default())),
            "TodoWrite" => {
                detail.insert("plan".into(), i["todos"].clone());
                (Category::Other, "Updated its task list".into())
            }
            "ExitPlanMode" => {
                detail.insert("plan_text".into(), i["plan"].clone());
                (Category::Other, "Presented a plan".into())
            }
            "TaskCreate" | "TaskUpdate" => {
                detail.insert("task".into(), i.clone());
                (Category::Other, format!("{name} {}", s("subject").or_else(|| s("status")).unwrap_or_default()))
            }
            _ => {
                detail.insert("input".into(), json!(cap(&i.to_string())));
                (Category::Other, name.to_owned())
            }
        };
        if let Some(p) = path {
            detail.insert("path".into(), json!(p));
        }
        Tool { category, summary, detail: Value::Object(detail), action }
    }
}

fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// Readable output of a tool: stdout and stderr when present, otherwise the raw value.
fn output(r: &Value) -> String {
    let part = |k: &str| r[k].as_str().filter(|s| !s.is_empty());
    match (part("stdout"), part("stderr")) {
        (None, None) if r.get("stdout").is_some() => String::new(),
        (None, None) => r.as_str().map_or_else(|| serde_json::to_string_pretty(r).unwrap_or_default(), str::to_owned),
        (a, b) => [a, b].into_iter().flatten().collect::<Vec<_>>().join("\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_keeps_words_and_drops_plumbing() {
        let user = |content: Value| json!({"type": "user", "timestamp": "2026-01-02T03:04:05Z", "message": {"content": content}});
        let agent = |content: Value| json!({"type": "assistant", "message": {"content": content}});
        let mut meta = user(json!("injected"));
        meta["isMeta"] = json!(true);
        let mut side = agent(json!([{"type": "text", "text": "subagent"}]));
        side["isSidechain"] = json!(true);
        let mut summary = user(json!("What happened so far"));
        summary["isCompactSummary"] = json!(true);
        let rows = [
            user(json!("Fix it<system-reminder>hidden</system-reminder>")),
            meta,
            side,
            agent(json!([{"type": "thinking", "thinking": "private"}, {"type": "text", "text": "Looking."}])),
            agent(json!([{"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/a.rs"}}])),
            user(json!([{"type": "tool_result", "tool_use_id": "t1", "content": "file contents"}])),
            agent(json!([{"type": "tool_use", "id": "q1", "name": "AskUserQuestion", "input": {"questions": [{"question": "Which one?"}]}}])),
            user(json!([{"type": "tool_result", "tool_use_id": "q1", "content": "The first"}])),
            summary,
            user(json!("<command-name>/model</command-name><command-args>opus</command-args>")),
            user(json!("<local-command-stdout>ok</local-command-stdout>")),
            user(json!([{"type": "text", "text": "Thanks"}])),
        ];
        let text = rows.iter().map(|r| r.to_string()).collect::<Vec<_>>().join("\n") + "\nnot json";
        let got = Claude.conversation(&text);
        let short: Vec<(&str, &str)> = got.iter().map(|m| (m.role, m.text.as_str())).collect();
        assert_eq!(
            short,
            [
                ("user", "Fix it"), ("agent", "Looking."), ("tool", "Read /a.rs"), ("agent", "Which one?"), ("user", "The first"),
                ("summary", "What happened so far"), ("user", "/model opus"), ("user", "Thanks"),
            ]
        );
        assert_eq!(got[0].at.as_deref(), Some("2026-01-02T03:04:05Z"));
    }

    #[test]
    fn answers_fit_their_request() {
        let yes = Answer { allow: true, ..Default::default() };
        let decision = |p: &Value, a: &Answer| Claude.answer(p, a).map(|v| v["hookSpecificOutput"]["decision"].clone());
        let bash = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
        assert_eq!(decision(&bash, &yes), Ok(json!({"behavior": "allow"})));
        let no = Answer { message: Some(" Use make ".into()), ..Default::default() };
        assert_eq!(decision(&bash, &no), Ok(json!({"behavior": "deny", "message": "The user denied this and said: Use make"})));

        let input = json!({"questions": [{"question": "Which?"}, {"question": "How many?", "multiSelect": true}]});
        let ask = json!({"tool_name": "AskUserQuestion", "tool_input": input});
        assert!(decision(&ask, &yes).is_err(), "a question is never answered with nothing");
        let given = json!({"Which?": "my own", "How many?": ["One", "Two"]});
        let d = decision(&ask, &Answer { answers: given.as_object().unwrap().clone(), ..yes.clone() }).unwrap();
        assert_eq!(d["updatedInput"]["answers"], json!({"Which?": "my own", "How many?": "One, Two"}));
        assert_eq!(d["updatedInput"]["questions"], input["questions"]);

        let plan = json!({"tool_name": "ExitPlanMode", "tool_input": {"plan": "1. Do it"}});
        assert_eq!(decision(&plan, &yes), Ok(json!({"behavior": "allow", "updatedInput": {"plan": "1. Do it"}})));
    }
}
