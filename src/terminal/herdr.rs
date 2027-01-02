//! herdr: `herdr terminal session control` sends ready-made frames, one JSON object per line.
use super::{Out, Size, TerminalControl, program};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::process::Command;

pub struct Herdr {
    socket: String,
    id: String,
    size: Option<Size>,
}

impl Herdr {
    pub fn new(socket: &str, id: &str) -> Self {
        Herdr { socket: socket.into(), id: id.into(), size: None }
    }
}

fn line(v: Value) -> Vec<u8> {
    (v.to_string() + "\n").into_bytes()
}

impl TerminalControl for Herdr {
    fn command(&self, size: Size) -> Command {
        let mut c = Command::new(program("herdr"));
        // herdr has one writer per terminal. I opened this one last, so it takes over.
        c.args(["terminal", "session", "control", &self.id, "--takeover", "--cols", &size.cols.to_string(), "--rows", &size.rows.to_string()]);
        c.env("HERDR_SOCKET_PATH", &self.socket).env_remove("HERDR_SESSION").env_remove("HERDR_ENV");
        c
    }

    fn start(&mut self, _: Size) -> Vec<u8> {
        vec![]
    }

    fn output(&mut self, text: &[u8]) -> Vec<Out> {
        let Ok(v) = serde_json::from_slice::<Value>(text) else { return vec![] };
        match v["type"].as_str() {
            Some("terminal.frame") => {
                let side = |k: &str| v[k].as_u64().and_then(|n| u16::try_from(n).ok());
                let mut out = vec![];
                if let (Some(cols), Some(rows)) = (side("width"), side("height"))
                    && self.size != Some(Size { cols, rows })
                {
                    self.size = Some(Size { cols, rows });
                    out.push(Out::Size(Size { cols, rows }));
                }
                out.extend(v["bytes"].as_str().and_then(|b| STANDARD.decode(b).ok()).map(Out::Screen));
                out
            }
            Some("terminal.closed") => vec![Out::Closed(match v["reason"].as_str() {
                Some(r) if r.contains("taken") || r.contains("takeover") || r == "detached" => "This terminal was opened somewhere else.",
                _ => "The terminal was closed.",
            })],
            _ => vec![],
        }
    }

    fn input(&self, keys: &[u8]) -> Vec<u8> {
        line(json!({"type": "terminal.input", "bytes": STANDARD.encode(keys)}))
    }

    fn resize(&mut self, size: Size) -> Vec<u8> {
        line(json!({"type": "terminal.resize", "cols": size.cols, "rows": size.rows}))
    }

    fn scroll(&self, lines: i32) -> Vec<u8> {
        let direction = if lines < 0 { "up" } else { "down" };
        if lines == 0 { vec![] } else { line(json!({"type": "terminal.scroll", "direction": direction, "lines": lines.unsigned_abs()})) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_unpacked() {
        let mut h = Herdr::new("/s", "w1:p1");
        let frame = br#"{"bytes":"G1szMW1oaQ==","encoding":"ansi","full":true,"height":24,"seq":1,"type":"terminal.frame","width":80}"#;
        let screen = || Out::Screen(b"\x1b[31mhi".to_vec());
        assert_eq!(h.output(frame), [Out::Size(Size { cols: 80, rows: 24 }), screen()]);
        assert_eq!(h.output(frame), [screen()], "the size is sent once");
        assert!(matches!(h.output(br#"{"reason":"pane closed","type":"terminal.closed"}"#)[..], [Out::Closed("The terminal was closed.")]));
        assert!(h.output(b"an error in words").is_empty());
    }
}
