"""The probe driver: runs real Claude Code sessions, headless or through a pseudo-terminal."""
import fcntl, json, os, pty, select, signal, struct, subprocess, sys, termios, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = Path(os.environ["PROBE_ROOT"])  # throwaway directory
EVENTS = """SessionStart UserPromptSubmit PreToolUse PermissionRequest PermissionDenied PostToolUse
PostToolUseFailure PostToolBatch Notification MessageDisplay SubagentStart SubagentStop Stop StopFailure
Interrupt InstructionsLoaded PreCompact PostCompact SessionEnd""".split()


class Case:
    def __init__(self, name, behavior=None, timeouts=None, mcp=False):
        self.dir = ROOT / name
        self.work = self.dir / "work"
        self.work.mkdir(parents=True, exist_ok=True)
        for f in ("events.jsonl", "mcp.jsonl"):
            (self.dir / f).unlink(missing_ok=True)
        self.behave(behavior or {})
        hooks = {}
        for e in EVENTS:
            h = {"type": "command", "command": sys.executable, "args": [str(HERE / "hook.py")]}
            if e in (timeouts or {}):
                h["timeout"] = timeouts[e]
            if e == "PreToolUse":
                h["onFailure"] = "block"  # the safety guard must fail closed
            hooks[e] = [{"hooks": [h]}]
        (self.dir / "settings.json").write_text(json.dumps({"hooks": hooks}, indent=1))
        servers = {"probe": {"command": sys.executable, "args": [str(HERE / "mcp_probe.py")],
                             "env": {"PROBE_DIR": str(self.dir)}}} if mcp else {}
        (self.dir / "mcp.json").write_text(json.dumps({"mcpServers": servers}))
        # Drop the parent session's CLAUDE* variables so the child behaves like a fresh terminal.
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "ANTHROPIC"))}
        self.env.update(PROBE_DIR=str(self.dir), TERM="xterm-256color")

    def behave(self, b):
        (self.dir / "behavior.json").write_text(json.dumps(b))

    def argv(self, *extra, model="haiku", tools="Bash"):
        a = ["claude", "--settings", str(self.dir / "settings.json"), "--setting-sources", "project",
             "--strict-mcp-config", "--mcp-config", str(self.dir / "mcp.json"), "--model", model]
        if tools is not None:
            a += ["--tools", tools]
        return a + list(extra)

    def headless(self, prompt, *extra, timeout=180, **kw):
        r = subprocess.run(self.argv("-p", prompt, *extra, **kw), cwd=self.work, env=self.env,
                           stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
        return r.stdout.strip() or r.stderr.strip()

    def events(self, event=None, phase="start"):
        p = self.dir / "events.jsonl"
        rows = [json.loads(l) for l in p.read_text().splitlines()] if p.exists() else []
        return [r for r in rows if (event is None or r["event"] == event) and (phase is None or r["phase"] == phase)]

    def tui(self, *extra, **kw):
        return Tui(self, self.argv(*extra, **kw))


class Tui:
    def __init__(self, case, argv, rows=50, cols=140):
        import pyte
        self.case = case
        self.screen = pyte.Screen(cols, rows)
        self.stream = pyte.ByteStream(self.screen)
        self.t0 = time.time()
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(case.work)
            os.execvpe(argv[0], argv, case.env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def pump(self, secs):
        end = time.time() + secs
        while time.time() < end:
            if select.select([self.fd], [], [], 0.05)[0]:
                try:
                    self.stream.feed(os.read(self.fd, 65536))
                except OSError:
                    return

    def text(self):
        return "\n".join(l.rstrip() for l in self.screen.display if l.strip())

    def wait(self, cond, timeout, what=""):
        end = time.time() + timeout
        while time.time() < end:
            self.pump(0.1)
            if cond(self.text()):
                return time.time()
        raise TimeoutError(f"{what}\n--- screen ---\n{self.text()}")

    def send(self, s):
        os.write(self.fd, s.encode())

    def start(self):
        """Accept startup dialogs, return once the input box is ready."""
        end = time.time() + 60
        while time.time() < end:
            self.pump(0.5)
            t = self.text()
            if "Trust this folder?" in t:  # defaults to "No, exit"; this is our own throwaway directory
                self.send("\x1b[B"); self.pump(0.4)
                if "❯ Yes, I trust" in self.text():
                    self.send("\r"); self.pump(1.5)
            elif "Bypass Permissions mode" in t and "accept" in t.lower():
                self.send("\x1b[B"); self.pump(0.3); self.send("\r"); self.pump(1.5)
            elif "❯" in t:
                self.pump(1.5)
                return self
        raise TimeoutError("start\n" + self.text())

    def prompt(self, s):
        self.send(s); self.pump(0.6); self.send("\r")

    def close(self):
        # Only ever signals the child this object forked.
        try:
            os.kill(self.pid, signal.SIGTERM)
            for _ in range(50):
                if os.waitpid(self.pid, os.WNOHANG)[0]:
                    return
                self.pump(0.1)
            os.kill(self.pid, signal.SIGKILL); os.waitpid(self.pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
