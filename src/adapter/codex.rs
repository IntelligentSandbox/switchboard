//! Codex hooks and transcripts. Behaviour verified in docs/codex.md.
//!
//! The hooks do not say how a command went, and none fires when the model fails. The transcript has both,
//! so it is watched too. Its format is not a promise: without it, only those two things are lost.
use super::{Capabilities, Harness, How, Item, Late, LateFact, Message, Source, Tool, Transcript, cap, first_line, fnv, is_memory, str_of};
use crate::event::{Actor, Category, Draft, Kind, ToolAction};
use serde_json::{Map, Value, json};

/// Every hook `sb install` registers.
pub const HOOKS: &[&str] = &[
    "SessionStart", "UserPromptSubmit", "PreToolUse", "PermissionRequest", "PostToolUse", "SubagentStart", "SubagentStop", "PostCompact", "Stop",
    "Interrupt", "SessionEnd",
];

pub struct Codex;

impl Harness for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn name(&self) -> &'static str {
        "Codex"
    }

    fn asks<'a>(&self, p: &'a Value) -> Option<&'a str> {
        (p["hook_event_name"] == "PermissionRequest").then(|| p["session_id"].as_str())?
    }

    // Codex hides its own prompt while a hook waits.
    fn capabilities(&self) -> Capabilities {
        Capabilities { approve: false, inject_context: true, subagents: true, compaction_summary: false }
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
            turn_id: str_of(p, "turn_id"),
            tool_call_id: str_of(p, "tool_use_id"),
            cwd: str_of(p, "cwd"),
            detail,
            action: None,
        };
        let event = |kind, actor, category, summary: String, detail| Some(Item::Event(draft(kind, actor, category, summary, detail)));
        let call = |kind| {
            let t = Tool::codex(p);
            let mut d = draft(kind, agent, t.category, t.summary, t.detail);
            d.action = Some(t.action);
            Some(Item::Event(d))
        };
        let source = |key: &str| str_of(p, key).map(|path| Source { session_id: session_id.clone(), agent_id: agent_id.clone(), path });
        let other = Category::Other;

        let found = match hook {
            "SessionStart" => {
                let source = p["source"].as_str().unwrap_or("startup");
                event(Kind::SessionStart, Actor::System, other, format!("Session started ({source})"), json!({"source": source, "model": p["model"]}))
            }
            // In a subagent, this is its instructions from the agent that started it.
            "UserPromptSubmit" if agent_id.is_some() => None,
            "UserPromptSubmit" => {
                let text = p["prompt"].as_str().unwrap_or_default();
                event(Kind::Prompt, Actor::User, Category::User, first_line(text), json!({"text": text}))
            }
            "PreToolUse" if is_question(tool) => {
                let qs = questions(&p["tool_input"]);
                let summary = first_line(qs[0]["question"].as_str().unwrap_or("Question"));
                event(Kind::QuestionAsked, agent, Category::User, summary, json!({"questions": qs, "stays_open": tool.ends_with("_async")}))
            }
            "PreToolUse" => call(Kind::ToolStart),
            "PermissionRequest" => call(Kind::ApprovalRequested),
            // It was only put on screen. My next prompt is the answer.
            "PostToolUse" if is_question(tool) && tool.ends_with("_async") => None,
            "PostToolUse" if is_question(tool) => {
                let r = parsed(&p["tool_response"]);
                let given = |q: &Value| r["answers"][q["id"].as_str()?]["answers"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "));
                let qs = questions(&p["tool_input"]);
                let answers: Vec<(String, String)> =
                    qs.as_array().into_iter().flatten().filter_map(|q| Some((q["question"].as_str()?.to_owned(), given(q)?))).collect();
                let text = answers.iter().map(|a| a.1.as_str()).collect::<Vec<_>>().join("; ");
                let map: Map<String, Value> = answers.iter().map(|(q, a)| (q.clone(), json!(a))).collect();
                event(Kind::QuestionAnswered, Actor::User, Category::User, first_line(&text), json!({"answers": map}))
            }
            "PostToolUse" => {
                let r = parsed(&p["tool_response"]);
                // Newer versions name the subagent only in the transcript, which then reports the end of this call.
                if is_spawn(tool) && !r["agent_id"].is_string() {
                    None
                } else {
                    let t = Tool::codex(p);
                    let mut detail = t.detail;
                    detail["output"] = json!(cap(&output(&p["tool_response"])));
                    if is_spawn(tool) {
                        detail["spawned_agent_id"] = r["agent_id"].clone();
                    }
                    Some(Item::Event(Draft { action: Some(t.action), ..draft(Kind::ToolEnd, agent, t.category, t.summary, detail) }))
                }
            }
            "SubagentStart" => {
                let kind = p["agent_type"].as_str().unwrap_or("subagent");
                event(Kind::SubagentStart, Actor::Subagent, Category::Delegate, format!("Subagent started: {kind}"), json!({"agent_type": kind}))
            }
            "SubagentStop" => {
                let kind = p["agent_type"].as_str().unwrap_or("subagent");
                let detail = json!({"agent_type": kind, "message": cap(p["last_assistant_message"].as_str().unwrap_or_default())});
                event(Kind::SubagentStop, Actor::Subagent, Category::Delegate, format!("Subagent finished: {kind}"), detail)
            }
            "PostCompact" => {
                let trigger = p["trigger"].as_str().unwrap_or("auto");
                event(Kind::ContextCompacted, Actor::System, other, format!("Context compacted ({trigger})"), json!({"trigger": trigger}))
            }
            "Stop" => {
                let msg = p["last_assistant_message"].as_str().unwrap_or_default();
                event(Kind::TurnEnd, agent, other, first_line(msg), json!({"message": cap(msg), "outcome": "finished"}))
            }
            "Interrupt" => event(Kind::Interrupted, Actor::User, Category::User, "Interrupted".into(), json!({"source": "user", "reason": "stop"})),
            "SessionEnd" => event(Kind::SessionEnd, Actor::System, other, "Session ended".into(), json!({"reason": p["reason"]})),
            _ => None,
        };
        // For a finished subagent, `transcript_path` is the one of the agent that started it.
        let transcript = match hook {
            "SubagentStop" => source("agent_transcript_path").map(Item::ReadTranscript),
            "Stop" | "Interrupt" | "SessionEnd" => source("transcript_path").map(Item::ReadTranscript),
            _ => None,
        };
        let follow = source(if hook == "SubagentStop" { "agent_transcript_path" } else { "transcript_path" }).map(Item::FollowTranscript);
        found.into_iter().chain(transcript).chain(follow).collect()
    }

    fn read_transcript(&self, text: &str, main: bool) -> Transcript {
        let mut out = Transcript::default();
        let mut said = String::new(); // since the model's last response
        for row in rows(text) {
            let p = &row["payload"];
            let item = &p["item"];
            match (p["type"].as_str().unwrap_or_default(), item["type"].as_str().unwrap_or_default()) {
                ("token_count", _) => {
                    said.clear();
                    if main && p["info"].is_object() {
                        out.context_used = p["info"]["last_token_usage"]["total_tokens"].as_i64();
                        out.context_window = p["info"]["model_context_window"].as_i64();
                    }
                }
                ("item_completed", "UserMessage") => said.clear(),
                ("item_completed", "AgentMessage") => said = words(item),
                ("item_completed", _) => {
                    let Some(id) = str_of(item, "id") else { continue };
                    if !said.trim().is_empty() {
                        out.stated.push((id.clone(), said.trim().to_owned()));
                    }
                    let Some((how, output)) = result(item) else { continue };
                    let what = LateFact::Call { id, how, output: cap(&output), spawned: str_of(item, "agent_thread_id") };
                    out.late.push(Late { what, ts: p["completed_at_ms"].as_i64().unwrap_or_default(), row: row.clone() });
                }
                ("task_complete", _) if p["error"].is_object() => {
                    let Some(turn_id) = str_of(p, "turn_id") else { continue };
                    let message = p["error"]["message"].as_str().unwrap_or("The model failed").to_owned();
                    let ts = p["completed_at"].as_i64().unwrap_or_default() * 1000;
                    out.late.push(Late { what: LateFact::TurnFailed { turn_id, message }, ts, row: row.clone() });
                }
                _ => {}
            }
        }
        out
    }

    fn transcript_path<'a>(&self, p: &'a Value) -> Option<&'a str> {
        p["transcript_path"].as_str().filter(|s| s.ends_with(".jsonl"))
    }

    fn conversation(&self, text: &str) -> Vec<Message> {
        let mut out: Vec<Message> = vec![];
        let mut asked: Vec<String> = vec![]; // ids of question calls, whose results are the user's words
        for row in rows(text) {
            let at = str_of(&row, "timestamp");
            let mut add = |role, text: &str| {
                if !text.trim().is_empty() {
                    out.push(Message { role, text: text.trim().to_owned(), at: at.clone() });
                }
            };
            let p = &row["payload"];
            let item = &p["item"];
            if row["type"] == "compacted" {
                // OpenAI's own models return it encrypted, and then there is nothing to read.
                let m = p["message"].as_str().unwrap_or_default();
                add("summary", m.split_once("own analysis:\n").map_or(m, |x| x.1));
                continue;
            }
            match (p["type"].as_str().unwrap_or_default(), item["type"].as_str().unwrap_or_default()) {
                ("item_completed", "UserMessage") => add("user", &words(item)),
                ("item_completed", "AgentMessage") => add("agent", &words(item)),
                ("item_completed", "CommandExecution") => add("tool", &first_line(item["command"].as_array().and_then(|c| c.last()?.as_str()).unwrap_or_default())),
                ("item_completed", "FileChange") => {
                    let paths: Vec<&str> = item["changes"].as_object().into_iter().flatten().map(|c| c.0.as_str()).collect();
                    add("tool", &format!("Edit {}", paths.join(", ")));
                }
                ("item_completed", "McpToolCall") => add("tool", &format!("{} {}", item["server"].as_str().unwrap_or_default(), item["tool"].as_str().unwrap_or_default())),
                ("item_completed", "SubAgentActivity") if item["kind"] == "started" => add("tool", &format!("Agent: {}", item["agent_path"].as_str().unwrap_or_default())),
                // The other kind of question is also stored as one of the agent's messages.
                ("function_call", _) if p["name"] == "request_user_input" => {
                    asked.extend(str_of(p, "call_id"));
                    for q in questions(&parsed(&p["arguments"])).as_array().into_iter().flatten() {
                        add("agent", q["question"].as_str().unwrap_or_default());
                    }
                }
                ("function_call_output", _) if asked.iter().any(|id| p["call_id"] == id.as_str()) => {
                    for a in parsed(&p["output"])["answers"].as_object().into_iter().flatten() {
                        let all: Vec<&str> = a.1["answers"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                        add("user", &all.join(", "));
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn resume(&self, session: &str) -> String {
        format!("codex resume {session}")
    }
}

fn rows(text: &str) -> impl Iterator<Item = Value> {
    text.lines().filter_map(|l| serde_json::from_str(l).ok())
}

/// The text of a message in the transcript.
fn words(item: &Value) -> String {
    item["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

/// How a call ended, and what it printed. None for items that are not calls, or say nothing new.
fn result(item: &Value) -> Option<(How, String)> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let mut how = match item["status"].as_str() {
        Some("completed") => How::Done,
        Some("declined") => How::Denied,
        Some("failed") => How::Failed,
        _ => How::Done,
    };
    Some(match item["type"].as_str()? {
        "CommandExecution" => {
            let code = item["exit_code"].as_i64();
            if how == How::Failed && code.is_none() {
                how = How::Refused; // it never started
            }
            let printed = text(&item["aggregated_output"]);
            (how, if let (How::Failed, Some(n)) = (how, code) { format!("Exit code {n}\n{printed}") } else { printed })
        }
        "FileChange" => (how, [text(&item["stdout"]), text(&item["stderr"])].concat()),
        "McpToolCall" => {
            if how == How::Failed && item["duration"] == json!({"secs": 0, "nanos": 0}) {
                how = How::Refused;
            }
            (how, if item["error"].is_object() { text(&item["error"]["message"]) } else { output(&item["result"]) })
        }
        "SubAgentActivity" if item["kind"] == "started" => (How::Done, String::new()),
        _ => return None,
    })
}

/// Some tools return JSON as a string.
fn parsed(v: &Value) -> Value {
    v.as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| v.clone())
}

/// What a tool returned, as readable text.
fn output(r: &Value) -> String {
    match (r.as_str(), r["content"].as_array()) {
        (Some(s), _) => s.to_owned(),
        (_, Some(parts)) => parts.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ if r.is_null() => String::new(),
        _ => r.to_string(),
    }
}

// Codex puts a tool's namespace straight in front of its name, as in `collaborationspawn_agent`.
fn is_spawn(tool: &str) -> bool {
    !tool.starts_with("mcp__") && tool.ends_with("spawn_agent")
}
fn is_question(tool: &str) -> bool {
    !tool.starts_with("mcp__") && (tool.ends_with("request_user_input") || tool.ends_with("request_user_input_async"))
}

/// The questions of either tool, each with `question` and `options: [{label, description?}]`.
fn questions(input: &Value) -> Value {
    let option = |o: &Value| if o.is_string() { json!({"label": o}) } else { o.clone() };
    let one = |q: &Value| {
        let text = q["question"].as_str().or(q["title"].as_str()).unwrap_or_default();
        json!({"id": q["id"], "header": q["header"], "question": text, "options": q["options"].as_array().into_iter().flatten().map(option).collect::<Vec<_>>()})
    };
    input["questions"].as_array().into_iter().flatten().map(one).collect()
}

/// One file in an `apply_patch` call.
struct Change {
    verb: &'static str,
    path: String,
    moved_to: Option<String>,
}

/// Reads a patch: the files it touches, and the lines before and after.
fn read_patch(patch: &str, cwd: &str) -> (Vec<Change>, String, String) {
    let absolute = |p: &str| std::path::Path::new(cwd).join(p.trim()).to_string_lossy().into_owned();
    let (mut files, mut old, mut new): (Vec<Change>, String, String) = Default::default();
    for line in patch.lines() {
        let file = [("*** Add File: ", "Write"), ("*** Update File: ", "Edit"), ("*** Delete File: ", "Delete")];
        if let Some((path, verb)) = file.iter().find_map(|(start, verb)| Some((line.strip_prefix(start)?, *verb))) {
            files.push(Change { verb, path: absolute(path), moved_to: None });
        } else if let Some(to) = line.strip_prefix("*** Move to: ") {
            if let Some(f) = files.last_mut() {
                f.moved_to = Some(absolute(to));
            }
        } else if !line.starts_with("***") && !line.starts_with("@@") {
            let rest = line.get(1..).unwrap_or_default();
            if !line.starts_with('+') {
                old += &format!("{rest}\n");
            }
            if !line.starts_with('-') {
                new += &format!("{rest}\n");
            }
        }
    }
    (files, old, new)
}

impl Tool {
    fn codex(p: &Value) -> Tool {
        let name = p["tool_name"].as_str().unwrap_or("tool");
        let i = &p["tool_input"];
        let s = |k: &str| i[k].as_str().map(str::to_owned);
        let mut action = ToolAction::default();
        let mut detail = Map::new();
        detail.insert("tool".into(), json!(name));
        // A request for approval repeats the call's input with these added.
        let mut input = i.clone();
        if let Some(o) = input.as_object_mut() {
            o.retain(|k, _| !matches!(k.as_str(), "description" | "sandbox_permissions"));
        }
        detail.insert("input_hash".into(), json!(fnv(&format!("{name}{input}"))));
        if let Some(d) = s("description") {
            detail.insert("description".into(), json!(d));
        }

        let (category, summary) = match name {
            "Bash" => {
                let cmd = s("command").unwrap_or_default();
                detail.insert("command".into(), json!(cmd));
                action.command = Some(cmd.clone());
                (Category::Execute, first_line(&cmd))
            }
            "apply_patch" => {
                let (files, old, new) = read_patch(&s("command").unwrap_or_default(), p["cwd"].as_str().unwrap_or("/"));
                let mut paths: Vec<String> = vec![];
                for f in &files {
                    let gone = f.verb == "Delete" || f.moved_to.is_some();
                    (if gone { &mut action.deletes } else { &mut action.writes }).push(f.path.clone());
                    action.writes.extend(f.moved_to.clone());
                    paths.push(f.moved_to.clone().unwrap_or_else(|| f.path.clone()));
                }
                paths.dedup();
                let category = if !paths.is_empty() && paths.iter().all(|p| is_memory(p)) { Category::Memory } else { Category::Edit };
                let verb = files.first().map_or("Edit", |f| f.verb);
                let verb = if files.iter().all(|f| f.verb == verb) { verb } else { "Edit" };
                let more = if paths.len() > 1 { format!(" and {} more", paths.len() - 1) } else { String::new() };
                let summary = format!("{verb} {}{more}", paths.first().map_or("files", String::as_str));
                detail.insert("verb".into(), json!(verb));
                detail.insert("old".into(), json!(cap(&old)));
                detail.insert("new".into(), json!(cap(&new)));
                detail.insert("path".into(), json!(paths.first()));
                if paths.len() > 1 {
                    detail.insert("paths".into(), json!(paths));
                }
                action.change = Some((old, new));
                (category, summary)
            }
            "view_image" => {
                let path = s("path").unwrap_or_default();
                detail.insert("path".into(), json!(path));
                action.reads.push(path.clone());
                (Category::Read, format!("Read {path}"))
            }
            "update_plan" => {
                let steps = i["plan"].as_array().into_iter().flatten();
                detail.insert("plan".into(), steps.map(|t| json!({"content": t["step"], "status": t["status"]})).collect());
                (Category::Other, "Updated its task list".into())
            }
            _ if is_spawn(name) => {
                let task = s("task_name").or_else(|| s("message").map(|m| first_line(&m))).unwrap_or_default();
                detail.insert("description".into(), json!(task));
                detail.insert("input".into(), json!(cap(&i.to_string())));
                (Category::Delegate, format!("Agent: {task}"))
            }
            _ => {
                detail.insert("input".into(), json!(cap(&i.to_string())));
                let category = if !name.starts_with("mcp__") && name.ends_with("_agent") { Category::Delegate } else { Category::Other };
                let name = if name.ends_with("wait_agent") && category == Category::Delegate { "Waited for its subagents" } else { name };
                (category, name.to_owned())
            }
        };
        Tool { category, summary, detail: Value::Object(detail), action }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(name: &str) -> Vec<(&'static str, String)> {
        let path = format!("{}/tests/fixtures/codex/0.180.0/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
        let all: Vec<Value> = rows(&std::fs::read_to_string(path).unwrap()).filter(|v| v["row"].is_object() && v["agent"].is_null()).collect();
        let text = all.iter().map(|v| v["row"].to_string()).collect::<Vec<_>>().join("\n") + "\nnot json";
        Codex.conversation(&text).into_iter().map(|m| (m.role, m.text)).collect()
    }

    #[test]
    fn conversation_keeps_words_and_one_line_per_action() {
        let same = |name, want: &[(&str, &str)]| {
            let got = conversation(name);
            assert_eq!(got.iter().map(|(r, t)| (*r, t.as_str())).collect::<Vec<_>>(), want, "{name}");
        };
        same("commands", &[
            ("user", "Run the checks"), ("agent", "I will look first."), ("tool", "echo hi"), ("tool", "exit 3"),
            ("agent", "Trying again."), ("tool", "no_such_command"), ("agent", "All done."),
        ]);
        same("question", &[("user", "Ask me"), ("agent", "Which colour?"), ("user", "Red"), ("agent", "Red it is.")]);
        same("compact_manual", &[
            ("user", "Write a parser"), ("agent", "Done."), ("summary", "The user wants a parser. It is half done."), ("user", "Carry on"), ("agent", "Carried on."),
        ]);
    }
}
