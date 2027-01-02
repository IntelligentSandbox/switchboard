//! tmux: a control mode client (`tmux -C`) passes on what the pane prints, unchanged.
use super::{Out, Size, TerminalControl, program};
use anyhow::{Result, bail};
use std::fmt::Write;
use std::process::Command;

/// Lines from before I connected that I can scroll back to.
const HISTORY: u32 = 2000;

pub struct Tmux {
    socket: String,
    pane: String,
    /// The session that the pane is in, and its window there.
    session: String,
    window: String,
    /// The window may take the page's size: nobody else looks at it, and it has no other pane.
    fits: bool,
    size: Option<Size>,
    /// Lines of the reply that is being read.
    reply: Option<Vec<Vec<u8>>>,
    /// The pane as it was when I connected has been sent. What it prints before that is part of it.
    ready: bool,
    /// From the first reply: cursor and modes.
    state: Vec<u32>,
}

const STATE: &str = "sb-state";
const SIZE: &str = "sb-size";

impl Tmux {
    pub fn find(socket: &str, server: &str, pane: &str) -> Result<Self> {
        let ask = |args: &[&str]| -> Result<String> {
            let out = Command::new(program("tmux")).args(["-u", "-S", socket]).args(args).output()?;
            if !out.status.success() {
                bail!("The terminal was closed.");
            }
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        };
        let about = ask(&["display-message", "-p", "-t", pane, "#{pid} #{session_id} #{window_id} #{window_panes}"])?;
        let [pid, session, window, panes] = about.split(' ').collect::<Vec<_>>()[..] else { bail!("The terminal was closed.") };
        if pid != server {
            bail!("The terminal was closed."); // tmux was restarted, so this is another pane with the same id
        }
        let others = ask(&["list-clients", "-t", session, "-F", "#{client_control_mode}"])?;
        Ok(Self::new(socket, pane, session, window, panes == "1" && !others.lines().any(|l| l == "0")))
    }

    fn new(socket: &str, pane: &str, session: &str, window: &str, fits: bool) -> Self {
        let own = str::to_owned;
        Tmux { socket: own(socket), pane: own(pane), session: own(session), window: own(window), fits, size: None, reply: None, ready: false, state: vec![] }
    }

    fn ask_size(&self) -> Vec<u8> {
        format!("display-message -p -t {} '{SIZE} #{{pane_width}} #{{pane_height}}'\n", self.pane).into_bytes()
    }

    fn answered(&mut self, lines: Vec<Vec<u8>>, failed: bool) -> Vec<Out> {
        let first = lines.first().map(|l| String::from_utf8_lossy(l).into_owned()).unwrap_or_default();
        let numbers = |s: &str| s.split(' ').skip(1).map(|n| n.parse().unwrap_or(0)).collect::<Vec<u32>>();
        if first.starts_with(STATE) {
            self.state = numbers(&first);
        } else if first.starts_with(SIZE) {
            if let [cols, rows] = numbers(&first)[..] {
                let size = Size { cols: cols as u16, rows: rows as u16 };
                if self.size.replace(size) != Some(size) {
                    return vec![Out::Size(size)];
                }
            }
        } else if failed {
            return if first.contains("can't find") { vec![Out::Closed("The terminal was closed.")] } else { vec![] };
        } else if !self.ready && !self.state.is_empty() {
            self.ready = true;
            return vec![Out::Screen(self.screen(&lines))];
        }
        vec![]
    }

    /// Everything the pane showed when I connected, as if it had just been printed.
    fn screen(&self, lines: &[Vec<u8>]) -> Vec<u8> {
        let on = |i: usize| self.state.get(i).is_some_and(|n| *n > 0);
        let mut out = b"\x1bc".to_vec();
        if on(2) {
            out.extend(b"\x1b[?1049h\x1b[H");
        }
        out.extend(lines.join(&b"\r\n"[..]));
        let (x, y) = (self.state.first().unwrap_or(&0) + 1, self.state.get(1).unwrap_or(&0) + 1);
        out.extend(format!("\x1b[0m\x1b[{y};{x}H").into_bytes());
        if !on(3) {
            out.extend(b"\x1b[?25l");
        }
        for (i, mode) in [(4, 1), (5, 2004), (6, 1000), (7, 1002), (8, 1003), (9, 1006), (10, 1004)] {
            if on(i) {
                out.extend(format!("\x1b[?{mode}h").into_bytes());
            }
        }
        out
    }
}

/// tmux writes control characters and backslashes as three octal digits.
fn plain(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        match &text[i..] {
            [b'\\', a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', ..] => {
                out.push((a - b'0') << 6 | (b - b'0') << 3 | (c - b'0'));
                i += 4;
            }
            [b, ..] => {
                out.push(*b);
                i += 1;
            }
            [] => break,
        }
    }
    out
}

impl TerminalControl for Tmux {
    fn command(&self, _: Size) -> Command {
        let mut c = Command::new(program("tmux"));
        c.args(["-u", "-S", &self.socket, "-C", "attach-session", "-t", &self.session]).env_remove("TMUX");
        if !self.fits {
            c.args(["-f", "ignore-size"]);
        }
        c
    }

    fn start(&mut self, size: Size) -> Vec<u8> {
        let mut out = self.resize(size);
        let pane = &self.pane;
        out.extend(self.ask_size());
        let flags = ["cursor_x", "cursor_y", "alternate_on", "cursor_flag", "keypad_cursor_flag", "bracket_paste_flag", "mouse_standard_flag", "mouse_button_flag", "mouse_all_flag", "mouse_sgr_flag", "focus_flag"];
        let flags = flags.map(|f| format!("#{{{f}}}")).join(" ");
        out.extend(format!("display-message -p -t {pane} '{STATE} {flags}'\ncapture-pane -p -e -S -{HISTORY} -t {pane}\n").into_bytes());
        out
    }

    fn output(&mut self, line: &[u8]) -> Vec<Out> {
        if line.starts_with(b"%end ") || line.starts_with(b"%error ") {
            let Some(lines) = self.reply.take() else { return vec![] };
            return self.answered(lines, line.starts_with(b"%error "));
        }
        if let Some(reply) = &mut self.reply {
            reply.push(line.to_vec());
            return vec![];
        }
        let mut words = line.splitn(3, |b| *b == b' ');
        match (words.next().unwrap_or_default(), words.next().unwrap_or_default()) {
            (b"%begin", _) => self.reply = Some(vec![]),
            (b"%output", pane) if pane == self.pane.as_bytes() && self.ready => return vec![Out::Screen(plain(words.next().unwrap_or_default()))],
            // Asking for the size also shows whether the pane is still there.
            (b"%layout-change" | b"%window-close" | b"%unlinked-window-close" | b"%window-pane-changed", _) => return vec![Out::Ask(self.ask_size())],
            (b"%exit", _) => return vec![Out::Closed("The terminal was closed.")],
            _ => {}
        }
        vec![]
    }

    fn input(&self, keys: &[u8]) -> Vec<u8> {
        let mut out = String::new();
        // As numbers, so that nothing typed is read as a command. In parts, since tmux limits the length of a command.
        for part in keys.chunks(256) {
            let _ = write!(out, "send-keys -H -t {}", self.pane);
            for b in part {
                let _ = write!(out, " {b:02x}");
            }
            out.push('\n');
        }
        out.into_bytes()
    }

    fn resize(&mut self, size: Size) -> Vec<u8> {
        if self.fits { format!("refresh-client -C {}:{}x{}\n", self.window, size.cols, size.rows).into_bytes() } else { vec![] }
    }

    // The page has the lines and scrolls by itself.
    fn scroll(&self, _: i32) -> Vec<u8> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_with_the_screen_and_then_follows() {
        let mut t = Tmux::new("/s", "%5", "$1", "@2", true);
        let said = String::from_utf8(t.start(Size { cols: 90, rows: 20 })).unwrap();
        assert!(said.starts_with("refresh-client -C @2:90x20\n"), "{said}");
        let mut feed = |text: &str| text.split('\n').flat_map(|l| t.output(l.as_bytes())).collect::<Vec<_>>();
        assert!(feed("%begin 1 1 0\n%end 1 1 0\n%output %5 early").is_empty(), "what came before is in the capture");
        assert_eq!(feed("%begin 1 2 1\nsb-size 90 20\n%end 1 2 1"), [Out::Size(Size { cols: 90, rows: 20 })]);
        assert!(feed("%begin 1 3 1\nsb-state 2 1 0 1 0 1 0 0 0 0 0\n%end 1 3 1").is_empty());
        // A captured line may look like a message of tmux's.
        assert_eq!(feed("%begin 1 4 1\none\n%output %5 x\n%end 1 4 1"), [Out::Screen(b"\x1bcone\r\n%output %5 x\x1b[0m\x1b[2;3H\x1b[?2004h".to_vec())]);
        assert_eq!(feed(r"%output %5 a\033[1m\134 é"), [Out::Screen("a\x1b[1m\\ é".as_bytes().to_vec())]);
        assert!(feed("%output %6 another pane").is_empty());
        assert_eq!(feed("%layout-change @2 x y z").len(), 1);
        assert!(feed("%begin 1 5 1\nsb-size 90 20\n%end 1 5 1").is_empty(), "the same size again");
        assert_eq!(feed("%begin 1 6 1\ncan't find pane: %5\n%error 1 6 1"), [Out::Closed("The terminal was closed.")]);
    }

    #[test]
    fn keys_are_sent_as_numbers() {
        let t = Tmux::new("/s", "%5", "$1", "@2", false);
        assert_eq!(t.input(b"a\n;\x1b"), b"send-keys -H -t %5 61 0a 3b 1b\n");
        assert_eq!(t.input(&[b'x'; 300]).iter().filter(|b| **b == b'\n').count(), 2);
    }
}
