//! One module per harness. An adapter turns raw hook payloads into normalized items and knows
//! nothing about storage, risk or the UI, so it can be tested by replaying recorded payloads.
pub mod claude;

use crate::event::Draft;
use serde::Serialize;
use serde_json::Value;

/// What a harness supports. The UI hides what is missing.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Capabilities {
    pub approve: bool,
    pub inject_context: bool,
    pub subagents: bool,
    pub compaction_summary: bool,
}

#[derive(Debug, Clone)]
pub enum Item {
    Event(Draft),
    /// Like `Event`, but dropped if the tool call already has an end.
    /// Harnesses report denied calls only in an end-of-batch message.
    CloseCall(Draft),
    /// Assistant text shown to the user, possibly in pieces.
    Text { session_id: String, agent_id: Option<String>, turn_id: Option<String>, message_id: String, delta: String },
    /// The transcript may now hold the exact link between text and tool calls.
    ReadTranscript { session_id: String, path: String },
}

/// Facts that only the transcript records.
#[derive(Debug, Default, PartialEq)]
pub struct Transcript {
    /// (tool call id, assistant text just before it)
    pub stated: Vec<(String, String)>,
    pub context_used: Option<i64>,
}

/// One message of a conversation, for the archive.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Message {
    /// user | agent | tool | summary | note
    pub role: &'static str,
    pub text: String,
    /// ISO 8601, as the harness wrote it.
    pub at: Option<String>,
}

pub trait Harness: Send + Sync {
    fn id(&self) -> &'static str;
    fn capabilities(&self) -> Capabilities;
    fn normalize(&self, payload: &Value) -> Vec<Item>;
    fn read_transcript(&self, text: &str) -> Transcript;
    /// Where the harness keeps the conversation this payload belongs to.
    fn transcript_path<'a>(&self, payload: &'a Value) -> Option<&'a str>;
    /// The whole conversation, without tool output or hidden reasoning.
    fn conversation(&self, text: &str) -> Vec<Message>;
    /// The command that continues a session, run in the folder it was started in.
    fn resume(&self, session: &str) -> String;
}

pub fn all() -> Vec<Box<dyn Harness>> {
    vec![Box::new(claude::Claude)]
}
