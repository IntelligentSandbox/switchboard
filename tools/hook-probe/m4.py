"""M4: what can a waiting hook answer, does the terminal stay usable meanwhile, and what comes first: hook or prompt?"""
import sys
from q3_to_q7 import tui_case
from probe import *

EVENTS.append("Elicitation")


def pr(**d):
    return {"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": d}}


def run(name, prompt, answer, shows, *args, event="PermissionRequest", key=None, tools=None, mcp=False, tool=None, env=None):
    """`answer` turns the payload into the hook's output. The hook waits for it, so this can look at the screen first."""
    c = Case(name, {event: {"wait_for": "answer.json", "sleep": 0, "only_tool": tool}}, mcp=mcp)
    (c.dir / "answer.json").unlink(missing_ok=True)
    c.env.update(env or {})
    out = {"case": name}

    def body(t):
        first = lambda: next((r for r in c.events(event) if tool in (None, r["payload"].get("tool_name"))), None)
        t.wait(lambda _: first(), 70, "no request")
        try:
            out["prompt_after_hook_ms"] = round((t.wait(shows, 5) - first()["t"]) * 1000)
        except TimeoutError:
            out["prompt_after_hook_ms"] = None
        t.pump(1)
        out["screen_while_waiting"] = [l.strip() for l in t.text().splitlines()][-14:]
        out["env"] = first().get("mux")
        if key:
            t.send(key); t.pump(2)
            out["screen_after_key"] = [l.strip() for l in t.text().splitlines()][-10:]
        if answer:
            (c.dir / "answer.json").write_text(json.dumps(answer(first()["payload"])))
        try:
            t.wait(lambda _: c.events("Stop"), 30, "no stop")
        except TimeoutError:
            out["no_stop"] = True
        t.pump(1)
        out["after"] = [(r["event"], r["payload"].get("tool_name"), str(r["payload"].get("tool_response") or r["payload"].get("last_assistant_message") or "")[:400])
                        for r in c.events() if r["t"] > first()["t"] and r["event"] not in ("MessageDisplay", "Notification")]
        out["files"] = {p.name: p.read_text() for p in c.work.glob("*.txt")}
        out["modes"] = [r["payload"].get("permission_mode") for r in c.events() if r["payload"].get("permission_mode")][-1:]
    err = tui_case(c, args or ("--permission-mode", "manual"), prompt, body, tools=tools)
    return {**out, **({"err": err} if err else {})}


def answers(p):
    given = {q["question"]: (", ".join(o["label"] for o in q["options"][:2]) if q.get("multiSelect") else "my own words: teal") for q in p["tool_input"]["questions"]}
    return pr(behavior="allow", updatedInput={**p["tool_input"], "answers": given})


QUESTIONS = ("Use the AskUserQuestion tool once, with exactly two questions. First: 'Which color?' with options Red and Blue, single choice. "
             "Second: 'Which sizes?' with options Small, Medium and Large, multiSelect true. Then repeat my exact answers in one line.")
PLAN = "Plan how to create a file hello.txt containing hi. Do not explore. Call ExitPlanMode with a two line plan right away. Once approved, carry it out with the Write tool."
WRITE = "Use the Write tool to create made.txt with the content hi. Then reply with one word: finished."
plan_args = ("--permission-mode", "plan")
plan_shown = lambda t: "Would you like to proceed" in t or "Ready to code" in t
asks = lambda t: "Do you want" in t
CASES = {
    "question": lambda: run("question", QUESTIONS, answers, lambda t: "Which color" in t and "Red" in t and "Blue" in t, tools="AskUserQuestion", tool="AskUserQuestion", env={"TMUX_PANE": "%9", "HERDR_PANE_ID": "w1:p9"}),
    "question_denied": lambda: run("question_denied", QUESTIONS, lambda p: pr(behavior="deny", message="I want to talk about this first: why colors?"), lambda t: "Red" in t and "Blue" in t, tools="AskUserQuestion", tool="AskUserQuestion"),
    "plan_yes": lambda: run("plan_yes", PLAN, lambda p: pr(behavior="allow", updatedInput=p["tool_input"]), plan_shown, *plan_args, tools="Write,ExitPlanMode,Read", tool="ExitPlanMode"),
    "plan_yes_edits": lambda: run("plan_yes_edits", PLAN, lambda p: pr(behavior="allow", updatedInput=p["tool_input"], updatedPermissions=[{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]), plan_shown, *plan_args, tools="Write,ExitPlanMode,Read", tool="ExitPlanMode"),
    "plan_no": lambda: run("plan_no", PLAN, lambda p: pr(behavior="deny", message="Name the file bye.txt instead."), plan_shown, *plan_args, tools="Write,ExitPlanMode,Read", tool="ExitPlanMode"),
    "write_yes": lambda: run("write_yes", WRITE, lambda p: pr(behavior="allow"), asks, tools="Write"),
    "write_no": lambda: run("write_no", WRITE, lambda p: pr(behavior="deny", message="Call it other.txt"), asks, tools="Write"),
    "mcp_yes": lambda: run("mcp_yes", "Call the whoami tool from the probe MCP server. Then say what it returned.", lambda p: pr(behavior="allow"), asks, tools=None, mcp=True),
    "form": lambda: run("form", "Call the form tool from the probe MCP server. Then say what it returned.", lambda p: {"hookSpecificOutput": {"hookEventName": "Elicitation", "action": "accept", "content": {"username": "alice"}}},
                        lambda t: "Username" in t, "--allowedTools", "mcp__probe__form", event="Elicitation", mcp=True),
}
if __name__ == "__main__":
    for n in sys.argv[1:] or CASES:
        try: print(json.dumps(CASES[n](), indent=1), flush=True)
        except Exception as e: print(n, "FAILED", repr(e)[:2500], flush=True)
