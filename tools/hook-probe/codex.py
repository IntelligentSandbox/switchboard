"""Records what Codex reports. Real Codex, but a scripted stand-in for the model, so it is free and repeatable.

Codex gets its own settings folder inside PROBE_ROOT. Yours (~/.codex) is not read or changed.

    python codex.py OUT_DIR [scenario ...]     # one fixture per scenario, all of them by default
"""
import json, os, re, shlex, subprocess, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(os.environ["PROBE_ROOT"])  # throwaway directory
EVENTS = """SessionStart UserPromptSubmit PreToolUse PermissionRequest PostToolUse SubagentStart SubagentStop
PreCompact PostCompact Stop Interrupt SessionEnd""".split()

RECORDER = """import json, os, sys, time
p = json.load(sys.stdin)
with open(os.environ["PROBE_DIR"] + "/events.jsonl", "a") as f:
    f.write(json.dumps({"t": time.time(), "payload": p}) + "\\n")
"""


def item(**kw):
    return {"type": "response.output_item.done", "item": kw}


def say(text, final=True):
    return item(type="message", role="assistant", id=f"msg_{time.time_ns()}", phase="final_answer" if final else "commentary",
                content=[{"type": "output_text", "text": text}])


def call(id, name, namespace=None, **args):
    extra = {"namespace": namespace} if namespace else {}
    return item(type="function_call", call_id=id, name=name, arguments=json.dumps(args), **extra)


def js(id, *code):
    """Current models call every tool from a small script."""
    return item(type="custom_tool_call", call_id=id, name="exec", input="\n".join(code))


def run(cmd, **args):
    return f"text(await tools.exec_command({json.dumps({'cmd': cmd, **args})}));"


def ask(cmd):
    """A command that needs my approval."""
    return run(cmd, sandbox_permissions="require_escalated", justification="Needs to run outside the sandbox")


def patch(*lines):
    text = "\n".join(["*** Begin Patch", *lines, "*** End Patch"])
    return f"try {{ text(JSON.stringify(await tools.apply_patch({json.dumps(text)}))) }} catch (e) {{ text(String(e)) }}"


class Case:
    """`script(body)` returns the items the model answers a request with. Or give a list of answers, used in order."""

    def __init__(self, name, script, config="", tables="", approval="on-request", model="gpt-6-luna", tokens=1000):
        self.dir, self.tokens = ROOT / name, tokens
        self.work, home = self.dir / "work", self.dir / "codex-home"
        self.work.mkdir(parents=True)
        home.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=self.work, check=True)
        self.script, self.requests = script, []
        answers = iter(script) if isinstance(script, list) else None
        lock = threading.Lock()
        case = self

        class Model(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                self.send_error(404)

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["content-length"])))
                with lock:
                    if "single-line task title" in json.dumps(body["input"][-1]):  # Codex names the session
                        out = [say("A title")]
                    else:
                        case.requests.append(body)
                        out = next(answers, [say("Done.")]) if answers else case.script(body)
                n = case.tokens(len(case.requests)) if callable(case.tokens) else case.tokens
                usage = {"input_tokens": n, "input_tokens_details": None, "output_tokens": 5, "output_tokens_details": None, "total_tokens": n + 5}
                rid = f"resp_{len(case.requests)}"
                events = [{"type": "response.created", "response": {"id": rid}}, *out, {"type": "response.completed", "response": {"id": rid, "usage": usage}}]
                self.send_response(200)
                self.send_header("content-type", "text/event-stream")
                self.end_headers()
                try:
                    for e in events:
                        self.wfile.write(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n".encode())
                except BrokenPipeError:
                    pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        (self.dir / "recorder.py").write_text(RECORDER)
        cmd = f"{shlex.quote(sys.executable)} {shlex.quote(str(self.dir / 'recorder.py'))}"
        (home / "hooks.json").write_text(json.dumps({"hooks": {e: [{"hooks": [{"type": "command", "command": cmd}]}] for e in EVENTS}}))
        (home / "config.toml").write_text(f"""
model = "{model}"
model_provider = "probe"
approval_policy = "{approval}"
sandbox_mode = "workspace-write"
check_for_update_on_startup = false
{config}
[analytics]
enabled = false
[model_providers.probe]
name = "probe"
base_url = "http://127.0.0.1:{self.server.server_port}/v1"
wire_api = "responses"
[projects.{json.dumps(str(self.work.resolve()))}]
trust_level = "trusted"
{tables}
""")
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "ANTHROPIC", "OPENAI", "CODEX"))}
        self.env.update(PROBE_DIR=str(self.dir), CODEX_HOME=str(home), TERM="xterm-256color")

    def headless(self, prompt, *extra, timeout=60):
        r = subprocess.run(["codex", "exec", "--dangerously-bypass-hook-trust", *extra, prompt], cwd=self.work, env=self.env,
                           stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
        return r.stdout + r.stderr

    def events(self):
        p = self.dir / "events.jsonl"
        return [json.loads(l) for l in p.read_text().splitlines()] if p.exists() else []

    def seen(self, hook, n=1):
        return sum(e["payload"]["hook_event_name"] == hook for e in self.events()) >= n

    def tui(self, trust=True):
        from probe import Tui
        t = Tui(self, ["codex", "--no-alt-screen", *(["--dangerously-bypass-hook-trust"] if trust else [])])
        t.wait(lambda s: "Ask Codex" in s or "Hooks need review" in s, 20, "start")
        t.pump(1)
        return t

    def until(self, t, hook, n=1):
        t.wait(lambda _: self.seen(hook, n), 15, f"{self.dir.name}: {hook} {n}")
        t.pump(0.7)

    def asked(self, t, n=1):
        self.until(t, "PermissionRequest", n)
        t.wait(lambda s: "to confirm" in s or "to submit" in s, 10, "prompt")
        t.pump(1.5)  # it ignores keys at first

    def export(self, out):
        """Payloads, then what the transcripts hold. Codex's own instructions are left out."""
        rows = self.events()
        lines = [{"ms": round((r["t"] - rows[0]["t"]) * 1000), "payload": r["payload"]} for r in rows]
        for f in sorted((self.dir / "codex-home/sessions").rglob("*.jsonl")):
            agent = None
            for r in map(json.loads, f.read_text().splitlines()):
                p = r["payload"]
                if r["type"] == "session_meta":
                    agent = p["id"] if p.get("parent_thread_id") else None
                p.pop("replacement_history", None)
                p.pop("rate_limits", None)
                if r["type"] in ("event_msg", "compacted") and p.get("type") != "thread_settings_applied" or "request_user_input" in p.get("name", "") \
                        or p.get("type") == "function_call_output":
                    lines.append({"agent": agent, "row": r})
        text = "\n".join(map(json.dumps, lines)) + "\n"
        for a, b in ((str(self.work.resolve()), "/work/project"), (str(self.dir.resolve() / "codex-home"), "/home/user/.codex"),
                     (str(self.dir.resolve()), "/work"), (str(Path.home()), "/home/user"), (Path.home().name, "user")):
            text = text.replace(a, b)
        (out / f"{self.dir.name}.jsonl").write_text(text)


def quit(t):
    t.prompt("/quit")
    t.pump(1.5)
    t.close()


def commands(name):
    c = Case(name, [[say("I will look first.", False), js("x1", run("echo hi"), run("exit 3"))], [say("Trying again.", False), js("x2", run("no_such_command"))],
                    [say("All done.")]])
    c.headless("Run the checks")
    return c


def patches(name):
    c = Case(name, [
        [say("Adding two files.", False), js("x1", patch("*** Add File: a.txt", "+hello", "*** Add File: b.txt", "+there"))],
        [js("x2", patch("*** Update File: a.txt", "@@", "-hello", "+bye", "*** Delete File: b.txt"))],
        [js("x3", patch("*** Update File: missing.txt", "@@", "-x", "+y"))],
        [js("x4", run("apply_patch <<'E'\n*** Begin Patch\n*** Update File: a.txt\n@@\n-bye\n+again\n*** End Patch\nE"))],
        [say("All done.")]])
    c.headless("Edit the files")
    return c


def approvals(name):
    c = Case(name, [[say("I need this.", False), js("x1", ask("touch yes.txt"))], [say("Done.")], [js("x2", ask("touch no.txt"))]])
    t = c.tui()
    t.prompt("First"); c.asked(t); t.send("y"); c.until(t, "Stop")
    t.prompt("Second"); c.asked(t, 2); t.send("\x1b"); c.until(t, "Interrupt")
    quit(t)
    return c


def approval_left_open(name):
    c = Case(name, [[js("x1", ask("touch later.txt"))]])
    t = c.tui()
    t.prompt("Go"); c.until(t, "PermissionRequest")
    c.export = (lambda export: lambda out: (export(out), t.close()))(c.export)  # recorded while it still waits
    return c


def approval_rejected(name):
    c = Case(name, [[js("x1", ask("touch no.txt"))], [say("Done without it.")]])
    c.headless("Go")  # without a terminal, Codex turns every request down
    return c


def interrupted(name):
    c = Case(name, [[js("x1", run("sleep 30"))]])
    t = c.tui()
    t.prompt("Wait"); c.until(t, "PreToolUse"); t.send("\x1b"); c.until(t, "Interrupt"); t.pump(4)
    quit(t)
    return c


def question(name):
    options = [{"label": "Red", "description": "Warm"}, {"label": "Blue", "description": "Cool"}]
    c = Case(name, [[call("q1", "request_user_input", "message_user", questions=[{"id": "c", "header": "Colour", "question": "Which colour?", "options": options}])],
                    [say("Red it is.")]])
    t = c.tui()
    t.prompt("/plan"); t.pump(1.5)  # it can only ask this way in Plan mode
    t.prompt("Ask me"); c.until(t, "PreToolUse"); t.wait(lambda x: "to submit" in x, 10, "question"); t.pump(1.5); t.send("\r"); c.until(t, "Stop")
    quit(t)
    return c


def question_async(name):
    c = Case(name, [[call("q1", "request_user_input_async", "functions", questions=[{"title": "Which colour?", "options": ["Red", "Blue"]}])],
                    [say("I will carry on meanwhile.")], [say("Red it is.")]])
    t = c.tui()
    t.prompt("Ask me"); c.until(t, "Stop"); t.pump(1)
    (c.dir / "screen.txt").write_text(t.text())
    quit(t)
    return c


def compact_manual(name):
    c = Case(name, [[say("Done.")], [say("The user wants a parser. It is half done.")], [say("Carried on.")]])
    t = c.tui()
    t.prompt("Write a parser"); c.until(t, "Stop"); t.prompt("/compact"); c.until(t, "PostCompact"); t.pump(1)
    t.prompt("Carry on"); c.until(t, "Stop", 2)
    quit(t)
    return c


def compact_auto(name):
    c = Case(name, [[js("x1", run("echo a"))], [say("The user wants a parser. It is half done.")], [say("Carried on.")]],
             config="model_auto_compact_token_limit = 5000", tokens=lambda n: 9000 if n == 1 else 100)
    c.headless("Write a parser")
    return c


def subagents(name):
    """The main agent starts one that starts another. The last one needs my approval."""
    wait = lambda id: [call(id, "wait_agent", "collaboration", timeout_ms=10000)]
    spawn = lambda id, task, text: [call(id, "spawn_agent", "collaboration", task_name=task, message=text, fork_turns="none")]

    def script(body):
        s = json.dumps(body["input"])
        n = min(s.count('_call_output"'), 2)
        if "DELEGATE" in s:
            return [spawn("s1", "outer", "OUTER job"), wait("w1"), [say("All done.")]][n]
        if "OUTER" in s:
            return [spawn("s2", "inner", "INNER job"), wait("w2"), [say("Outer finished.")]][n]
        return [[js("i1", ask("touch inner.txt"))], [say("Inner finished.")]][min(n, 1)]

    c = Case(name, script)
    t = c.tui()
    t.prompt("DELEGATE this"); c.asked(t); t.send("y"); c.until(t, "Stop")
    quit(t)
    return c


def background(name):
    c = Case(name, [[js("x1", run("echo start; sleep 3; exit 4", yield_time_ms=250))], [say("It runs in the background.")]])
    t = c.tui()
    t.prompt("Start it"); c.until(t, "Stop"); t.pump(4)
    quit(t)
    return c


def mcp(name):
    server = f"""[mcp_servers.probe]
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(Path(__file__).resolve().parent / "mcp_probe.py"))}]
env = {{ PROBE_DIR = {json.dumps(str(ROOT / name))} }}"""
    c = Case(name, [[js("x1", "text(await tools.mcp__probe__whoami({}))")], [say("Done.")]], tables=server)
    t = c.tui()
    t.prompt("Call it"); c.asked(t); t.send("\r"); c.until(t, "Stop")
    quit(t)
    return c


def model_error(name):
    failed = {"type": "response.failed", "response": {"id": "r", "error": {"code": "insufficient_quota", "message": "You exceeded your current quota"}}}
    c = Case(name, lambda _: [failed])
    t = c.tui()
    t.prompt("Go"); c.until(t, "UserPromptSubmit"); t.pump(2)
    c.export = (lambda export: lambda out: (export(out), t.close()))(c.export)  # no hook fires, so record it while open
    return c


def resumed(name):
    c = Case(name, [[say("One.")], [say("Two.")]])
    c.headless("Start")
    c.headless("Again", "resume", c.events()[0]["payload"]["session_id"])
    return c


SCENARIOS = [commands, patches, approvals, approval_left_open, approval_rejected, interrupted, question, question_async, compact_manual, compact_auto,
             subagents, background, mcp, model_error, resumed]

if __name__ == "__main__":
    out, only = Path(sys.argv[1]), sys.argv[2:]
    out.mkdir(parents=True, exist_ok=True)
    failed = []

    def record(f):
        try:
            f(f.__name__).export(out)
        except Exception as e:
            failed.append(f"{f.__name__}: {e}")

    todo = [f for f in SCENARIOS if not only or f.__name__ in only]
    for i in range(0, len(todo), 5):  # a few at a time
        threads = [threading.Thread(target=record, args=(f,)) for f in todo[i:i + 5]]
        [t.start() for t in threads]
        [t.join() for t in threads]
    sys.exit("\n".join(failed) or 0)
