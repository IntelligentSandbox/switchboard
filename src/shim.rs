//! `sb hook`: forwards one hook payload to the daemon and gets out of the way.
//! It never prints and always exits 0, so a missing or stuck daemon cannot affect the agent.
use crate::event::SCHEMA_VERSION;
use crate::paths::Paths;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Longest the agent waits if the daemon accepts the connection but stops reading.
const WRITE_TIMEOUT: Duration = Duration::from_millis(250);
/// Longest the agent waits for the daemon to read the files. It normally takes less than a millisecond.
const READ_TIMEOUT: Duration = Duration::from_millis(50);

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
    // The payload is already JSON, so it is copied in without parsing. The daemon validates it.
    let mut msg = format!(r#"{{"v":{SCHEMA_VERSION},"type":"hook","harness":"{harness}","ts":{ts},"payload":"#).into_bytes();
    msg.extend_from_slice(&payload);
    msg.push(b'}');
    if s.write_all(&msg).is_err() {
        return;
    }
    // The daemon closes the connection once it has read the files that this call is about to change, or has changed.
    let _ = s.shutdown(Shutdown::Write);
    let _ = s.set_read_timeout(Some(READ_TIMEOUT));
    let _ = s.read(&mut [0]);
}
