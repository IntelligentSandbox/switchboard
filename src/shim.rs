//! `sb hook`: forwards one hook payload to the daemon and gets out of the way.
//! It always exits 0, and prints only an answer of mine to a request, so a missing or stuck daemon cannot affect the agent.
use crate::event::SCHEMA_VERSION;
use crate::paths::Paths;
use crate::terminal::Pane;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Longest the agent waits if the daemon accepts the connection but stops reading.
const WRITE_TIMEOUT: Duration = Duration::from_millis(250);
/// Longest the agent waits for the daemon to read the files. It normally takes less than a millisecond.
const READ_TIMEOUT: Duration = Duration::from_millis(50);
/// The harness stops the hook of a request at the same time, or when I answer in the terminal.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(24 * 3600);

/// Whether the daemon may hold this hook until I answer. Inside a text, the quotes would be escaped.
fn asks(payload: &[u8]) -> bool {
    const KEY: &[u8] = b"\"hook_event_name\"";
    payload.windows(KEY.len()).position(|w| w == KEY).is_some_and(|i| {
        let rest = String::from_utf8_lossy(&payload[i + KEY.len()..(i + KEY.len() + 40).min(payload.len())]).replace([' ', ':'], "");
        rest.starts_with("\"PermissionRequest\"")
    })
}

pub fn run(harness: &str) {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    // Read stdin even if the daemon is down, or the harness could see a broken pipe.
    let mut payload = Vec::new();
    let read = std::io::stdin().lock().read_to_end(&mut payload);
    if read.is_err() || payload.is_empty() || !harness.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return;
    }
    let Some(mut s) = Paths::find().and_then(|p| UnixStream::connect(p.socket()).ok()) else { return };
    let _ = s.set_write_timeout(Some(WRITE_TIMEOUT));
    let pane = Pane::here().and_then(|p| serde_json::to_string(&p).ok()).unwrap_or("null".into());
    // The payload is already JSON, so it is copied in without parsing. The daemon validates it.
    let mut msg = format!(r#"{{"v":{SCHEMA_VERSION},"type":"hook","harness":"{harness}","ts":{ts},"pane":{pane},"payload":"#).into_bytes();
    msg.extend_from_slice(&payload);
    // A zero byte ends the message. The connection stays open, so that the daemon notices if this process is stopped.
    msg.extend_from_slice(b"}\0");
    if s.write_all(&msg).is_err() {
        return;
    }
    // The daemon closes the connection once it has read the files that this call is about to change, or has changed.
    // For a request, it does so once I have answered here or in the terminal.
    let _ = s.set_read_timeout(Some(if asks(&payload) { ANSWER_TIMEOUT } else { READ_TIMEOUT }));
    let mut answer = Vec::new();
    // Without the line end, the daemon stopped halfway. Then there is no answer, and the terminal's prompt stays open.
    if s.read_to_end(&mut answer).is_ok() && answer.ends_with(b"\n") {
        let _ = std::io::stdout().write_all(&answer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_requests_wait() {
        assert!(asks(br#"{"a":1,"hook_event_name":"PermissionRequest","b":2}"#));
        assert!(asks(br#"{"hook_event_name" : "PermissionRequest"}"#));
        assert!(!asks(br#"{"hook_event_name":"PreToolUse","tool_input":{"command":"grep '\"hook_event_name\":\"PermissionRequest\"' x"}}"#));
        assert!(!asks(br#"{"hook_event_name":"Stop"}"#) && !asks(b""));
    }
}
