//! Runs the real binary against temporary home directories.
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const SB: &str = env!("CARGO_BIN_EXE_sb");

fn sb(home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(SB);
    c.args(args).env("HOME", home).env("SB_HOME", home.join("sb")).env_remove("CLAUDE_CONFIG_DIR");
    c
}

fn hook(home: &Path, payload: &str) -> (Output, Duration) {
    let t = Instant::now();
    let mut c = sb(home, &["hook", "claude-code"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(payload.as_bytes()).unwrap();
    (c.wait_with_output().unwrap(), t.elapsed())
}

fn silent(o: &Output) {
    assert!(o.status.success() && o.stdout.is_empty() && o.stderr.is_empty(), "{o:?}");
}

struct Daemon {
    child: Child,
    port: u16,
    token: String,
}

impl Daemon {
    fn start(home: &Path) -> Self {
        let mut child = sb(home, &["daemon", "--port", "0"]).stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let (addr, token) = line.trim().rsplit_once("/#token=").expect(&line);
        Daemon { child, port: addr.rsplit(':').next().unwrap().parse().unwrap(), token: token.into() }
    }

    fn request(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
        self.request_with(method, path, headers, "")
    }

    /// An authorized call with a JSON body.
    fn send(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let auth = format!("Bearer {}", self.token);
        let (status, text) = self.request_with(method, path, &[("Authorization", &auth), ("Content-Type", "application/json")], &body.to_string());
        (status, serde_json::from_str(&text).unwrap_or_default())
    }

    fn request_with(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let host = format!("127.0.0.1:{}", self.port);
        let mut req = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
        if !headers.iter().any(|h| h.0 == "Host") {
            req += &format!("Host: {host}\r\n");
        }
        for (k, v) in headers {
            req += &format!("{k}: {v}\r\n");
        }
        s.write_all((req + "\r\n" + body).as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        (head.split(' ').nth(1).unwrap().parse().unwrap(), body.to_owned())
    }

    fn get(&self, path: &str) -> Value {
        let (status, body) = self.request("GET", path, &[("Authorization", &format!("Bearer {}", self.token))]);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    /// Events are handled just after the shim exits, so give them a moment.
    fn until(&self, path: &str, ok: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let v = self.get(path);
            if ok(&v) {
                return v;
            }
            assert!(Instant::now() < end, "{path}: {v:#}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn kill(mut self) {
        self.child.kill().unwrap(); // SIGKILL
        self.child.wait().unwrap();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn payload(session: &str, event: &str, extra: Value) -> String {
    let mut v = json!({"session_id": session, "hook_event_name": event, "cwd": "/", "prompt_id": "p1"});
    v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    v.to_string()
}

#[test]
fn hook_is_silent_without_a_daemon() {
    let home = TempDir::new().unwrap();
    for body in [payload("s", "Stop", json!({})), "not json".into(), String::new()] {
        silent(&hook(home.path(), &body).0);
    }
}

#[test]
fn hook_survives_a_stuck_daemon() {
    let home = TempDir::new().unwrap();
    fs::create_dir(home.path().join("sb")).unwrap();
    let _never_reads = UnixListener::bind(home.path().join("sb/sb.sock")).unwrap();
    let big = payload("s", "Stop", json!({"x": "y".repeat(4 << 20)}));
    let (out, took) = hook(home.path(), &big);
    silent(&out);
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn killing_the_daemon_loses_nothing_stored_and_disturbs_no_hook() {
    let home = TempDir::new().unwrap();
    let d = Daemon::start(home.path());
    silent(&hook(home.path(), &payload("s", "UserPromptSubmit", json!({"prompt": "first"}))).0);
    d.until("/api/v1/sessions", |v| v[0]["goal"] == "first");
    d.kill();
    silent(&hook(home.path(), &payload("s", "UserPromptSubmit", json!({"prompt": "while down"}))).0);

    let d = Daemon::start(home.path()); // the old socket file is still there
    silent(&hook(home.path(), &payload("s", "Stop", json!({"last_assistant_message": "done"}))).0);
    let inbox = d.until("/api/v1/inbox", |v| !v["items"].as_array().unwrap().is_empty());
    assert_eq!(inbox["items"][0]["kind"], "finished");
    assert_eq!(inbox["items"][0]["goal"], "first");
}

#[test]
fn bad_messages_do_not_stop_the_daemon() {
    let home = TempDir::new().unwrap();
    let d = Daemon::start(home.path());
    for body in ["not json", "{}", "[1,2]", r#"{"session_id": 5, "hook_event_name": []}"#] {
        silent(&hook(home.path(), body).0);
    }
    silent(&hook(home.path(), &payload("ok", "UserPromptSubmit", json!({"prompt": "still here"}))).0);
    d.until("/api/v1/sessions", |v| v[0]["goal"] == "still here");
}

#[test]
fn api_rejects_strangers() {
    let home = TempDir::new().unwrap();
    let d = Daemon::start(home.path());
    let auth = format!("Bearer {}", d.token);
    let evil = "http://evil.example";
    assert_eq!(d.request("GET", "/api/v1/inbox", &[]).0, 401);
    assert_eq!(d.request("GET", "/api/v1/overview", &[]).0, 401);
    assert_eq!(d.request("GET", "/api/v1/archive", &[]).0, 401);
    assert_eq!(d.request("DELETE", "/api/v1/archive/1", &[]).0, 401);
    for f in ["/", "/app.js", "/base.js", "/canvas.js", "/panel.js", "/pages.js", "/line.js", "/style.css"] {
        assert_eq!(d.request("GET", f, &[]).0, 200, "{f}");
    }
    assert_eq!(d.request("GET", "/api/v1/inbox", &[("Authorization", "Bearer wrong")]).0, 401);
    assert_eq!(d.request("GET", "/api/v1/inbox", &[("Authorization", &auth), ("Host", "evil.example")]).0, 403);
    assert_eq!(d.request("POST", "/api/v1/events/1/clear", &[("Authorization", &auth), ("Origin", evil)]).0, 403);
    assert_eq!(d.request("GET", "/", &[("Host", "evil.example")]).0, 403);
    let (status, page) = d.request("GET", "/", &[]);
    assert!(status == 200 && !page.contains(&d.token), "the page must not carry the token");
}

#[test]
fn archives_by_hand_and_automatically() {
    let home = TempDir::new().unwrap();
    let d = Daemon::start(home.path());
    let transcript = home.path().join("t.jsonl");
    let write = |answer: &str| {
        let rows = [
            json!({"type": "user", "message": {"content": "Tidy the loader"}}),
            json!({"type": "assistant", "message": {"id": "m", "content": [{"type": "text", "text": answer}]}}),
        ];
        fs::write(&transcript, rows.map(|r| r.to_string()).join("\n")).unwrap();
    };
    let turn = |s: &str| {
        let path = json!({"transcript_path": transcript, "prompt": "Tidy the loader", "last_assistant_message": "x"});
        silent(&hook(home.path(), &payload(s, "UserPromptSubmit", path.clone())).0);
        silent(&hook(home.path(), &payload(s, "Stop", path)).0);
    };
    write("First answer");
    turn("s");
    d.until("/api/v1/inbox", |v| !v["items"].as_array().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(1200)); // past the point where an automatic save would run
    assert_eq!(d.get("/api/v1/archive"), json!([]), "off by default");

    let (status, v) = d.send("POST", "/api/v1/archive", json!({"session_id": "s"}));
    assert_eq!(status, 200, "{v}");
    let one = format!("/api/v1/archive/{}", v["id"]);
    assert_eq!(d.get(&one)["body"][1]["text"], "First answer");
    assert_eq!(d.send("POST", "/api/v1/archive", json!({"session_id": "unknown"})).0, 409);
    assert_eq!(d.send("POST", "/api/v1/archive", json!({"title": "Steps", "text": "1. build"})).0, 200);
    assert_eq!(d.send("POST", "/api/v1/archive", json!({"title": "Empty", "text": " "})).0, 400);

    assert_eq!(d.send("POST", "/api/v1/settings", json!({"archive_all": true})).0, 200);
    write("Second answer");
    turn("s");
    d.until(&one, |v| v["body"][1]["text"] == "Second answer");
    assert_eq!(d.get("/api/v1/archive").as_array().unwrap().len(), 2);
    assert_eq!(d.get("/api/v1/archive?q=second%20answer")[0]["title"], "Tidy the loader");
    assert_eq!(d.send("DELETE", &one, json!({})).0, 200);
    assert_eq!(d.get("/api/v1/archive").as_array().unwrap().len(), 1);
}

#[test]
fn sessions_can_be_named_grouped_and_focused() {
    let home = TempDir::new().unwrap();
    let d = Daemon::start(home.path());
    for s in ["a", "b"] {
        silent(&hook(home.path(), &payload(s, "UserPromptSubmit", json!({"prompt": "x"}))).0);
    }
    let node = |i: usize| d.get("/api/v1/overview")[i].clone();
    d.until("/api/v1/overview", |v| v[1].is_object());
    assert_eq!(d.get("/api/v1/inbox")["names"]["projects"][0]["name"], "Project 1");
    let post = |path: &str, body: Value| d.send("POST", &format!("/api/v1/{path}"), body);

    let (status, moved) = post("moves", json!({"key": "session:a", "to": "session:b"}));
    assert_eq!((status, &moved["into"]), (200, &json!("group:1")));
    assert_eq!((&node(0)["group"], &node(1)["group"]), (&json!(1), &json!(1)));
    for (key, name) in [("project:1", " Shop "), ("group:1", "Checkout"), ("session:a", "Fix tax")] {
        assert_eq!(post("names", json!({"key": key, "name": name})).0, 200);
    }
    let names = d.get("/api/v1/inbox")["names"].clone();
    assert_eq!((&names["projects"][0]["name"], &names["groups"][0]["name"]), (&json!("Shop"), &json!("Checkout")));
    assert!([node(0), node(1)].iter().any(|n| n["name"] == "Fix tax"));
    assert_eq!(post("settings", json!({"focus": "group:1"})).0, 200);
    assert_eq!(d.get("/api/v1/inbox")["focus"], "group:1");

    assert_eq!(post("moves/undo", moved["undo"].clone()).0, 200);
    assert_eq!((&node(0)["group"], &d.get("/api/v1/inbox")["focus"]), (&json!(null), &json!(null)), "an empty group cannot stay focused");
    let (status, made) = post("groups", json!({"project": "project:1", "sessions": ["a"], "name": "Taxes"}));
    assert_eq!((status, &node(0)["group"].is_null()), (200, &node(1)["group"].is_number()));
    assert_eq!(post("moves/undo", made["undo"].clone()).0, 200);
    assert_eq!(post("groups", json!({"project": "project:1", "sessions": []})).0, 409);
    assert_eq!(post("positions", json!({"at": [[1, 5, 6.5]]})), (200, json!({"before": []})));
    assert_eq!(d.get("/api/v1/inbox")["names"]["projects"][0]["at"], json!([5.0, 6.5]));
    assert_eq!(post("positions", json!({"clear": true, "at": []})).1["before"], json!([[1, 5.0, 6.5]]));
    assert_eq!(d.get("/api/v1/inbox")["focus_hides"], false, "off until chosen");
    assert_eq!(post("settings", json!({"focus_hides": true})).0, 200);
    assert_eq!(d.get("/api/v1/inbox")["focus_hides"], true);
    assert_eq!(post("names", json!({"key": "project:9", "name": "x"})).0, 404);
    assert_eq!(post("names", json!({"key": "nonsense", "name": "x"})).0, 400);
    assert_eq!(post("settings", json!({"focus": "/a/path"})).0, 400);
    assert_eq!(post("moves", json!({"key": "session:a", "to": "group:9"})).0, 409);
}

#[test]
fn data_files_are_private() {
    let home = TempDir::new().unwrap();
    let d = Daemon::start(home.path());
    silent(&hook(home.path(), &payload("s", "UserPromptSubmit", json!({"prompt": "x"}))).0);
    d.until("/api/v1/sessions", |v| v[0].is_object());
    let dir = home.path().join("sb");
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    for f in fs::read_dir(dir).unwrap() {
        let f = f.unwrap();
        assert_eq!(f.metadata().unwrap().permissions().mode() & 0o077, 0, "{:?}", f.path());
    }
}

#[test]
fn uninstall_restores_the_exact_file() {
    let home = TempDir::new().unwrap();
    let settings = home.path().join(".claude/settings.json");
    fs::create_dir(home.path().join(".claude")).unwrap();
    let run = |args: &[&str]| assert!(sb(home.path(), args).stdout(Stdio::null()).status().unwrap().success());

    // Odd formatting that a JSON round trip would lose.
    let original = "{ \"theme\":\"dark\",\n\n\t\"n\": 1.50 }";
    fs::write(&settings, original).unwrap();
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o640)).unwrap();
    run(&["install", "--yes"]);
    assert!(fs::read_to_string(&settings).unwrap().contains("PermissionRequest"));
    let copy = home.path().join("sb/claude-settings.before-install.json");
    assert_eq!(fs::read_to_string(&copy).unwrap(), original, "a plain copy is kept while installed");
    assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
    run(&["install", "--yes"]); // a second install changes nothing
    run(&["uninstall", "--yes"]);
    assert_eq!(fs::read_to_string(&settings).unwrap(), original);
    assert!(!copy.exists(), "the copy is removed once it has been restored");
    assert_eq!(fs::metadata(&settings).unwrap().permissions().mode() & 0o777, 0o640);

    // No file before means no file after.
    fs::remove_file(&settings).unwrap();
    run(&["install", "--yes"]);
    run(&["uninstall", "--yes"]);
    assert!(!settings.exists());

    // A lost copy must not delete the settings: only our entries go.
    fs::write(&settings, original).unwrap();
    run(&["install", "--yes"]);
    fs::remove_file(&copy).unwrap();
    run(&["uninstall", "--yes"]);
    assert_eq!(serde_json::from_str::<Value>(&fs::read_to_string(&settings).unwrap()).unwrap(), json!({"theme": "dark", "n": 1.5}));
    fs::remove_file(&settings).unwrap();

    // Edited after install: keep the edit, remove only our entries.
    run(&["install", "--yes"]);
    let mut v: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    v["model"] = json!("opus");
    fs::write(&settings, v.to_string()).unwrap();
    run(&["uninstall", "--yes"]);
    assert_eq!(serde_json::from_str::<Value>(&fs::read_to_string(&settings).unwrap()).unwrap(), json!({"model": "opus"}));
}

#[test]
fn install_asks_first() {
    let home = TempDir::new().unwrap();
    fs::create_dir(home.path().join(".claude")).unwrap();
    let out = sb(home.path(), &["install"]).stdin(Stdio::null()).output().unwrap();
    assert!(!out.status.success());
    assert!(!home.path().join(".claude/settings.json").exists());
}

/// Prints the shim's overhead. The 20 ms limit is only meaningful in a release build:
/// `cargo test --release --test e2e overhead -- --ignored --nocapture`
#[test]
#[ignore]
fn overhead() {
    let home = TempDir::new().unwrap();
    let _d = Daemon::start(home.path());
    let body = payload("s", "PostToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "ls"}, "tool_response": {"stdout": "x".repeat(20_000)}}));
    let mut ms: Vec<f64> = (0..400).map(|_| hook(home.path(), &body).1.as_secs_f64() * 1000.0).collect();
    ms.sort_by(f64::total_cmp);
    println!("shim overhead, 400 runs: p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms", ms[200], ms[380], ms[399]);
    assert!(ms[380] < 20.0);
}
