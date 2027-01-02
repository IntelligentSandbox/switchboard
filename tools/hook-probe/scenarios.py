"""Q3 ask per mode; Q4 subagent links; Q5 text before a call; Q7 MCP caller; approval edge cases."""
import sys
from approvals import ASK, pr, shows
from probe import *

ASK_OUT = {"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "ask",
                                  "permissionDecisionReason": "switchboard-probe-reason"}}

def tui_case(c, args, prompt, body, **kw):
    t = c.tui(*args, **kw)
    try:
        t.start(); t.prompt(prompt); return body(t)
    except TimeoutError as e:
        return {"error": str(e)[-1800:]}
    finally:
        (c.dir / "screen.txt").write_text(t.text()); t.close()

def q3(mode, ask=True):
    c = Case(f"q3_{mode}_{'ask' if ask else 'control'}", {"PreToolUse": {"output": ASK_OUT}} if ask else {})
    f = c.work / "made.txt"; f.unlink(missing_ok=True)
    def body(t):
        t.wait(lambda s: shows(s) or c.events("Stop"), 45, "neither prompt nor stop"); t.pump(1.5)
        return {"prompted": shows(t.text()), "file_created": f.exists(), "reason_shown": "switchboard-probe-reason" in t.text(),
                "mode_seen": sorted({r["payload"].get("permission_mode") for r in c.events("PreToolUse")}),
                "events": [r["event"] for r in c.events()][2:]}
    return tui_case(c, ["--permission-mode", mode], ASK, body)

def edge(name, behavior, key=None):
    c = Case(name, {"PermissionRequest": behavior}); f = c.work / "made.txt"; f.unlink(missing_ok=True)
    def body(t):
        t.wait(lambda s: shows(s) and c.events("PermissionRequest"), 45); t.pump(1)
        if key: t.send(key)
        t.pump(9)
        return {"file_created": f.exists(), "still_open": shows(t.text()),
                "events": [(r["event"], r["phase"]) for r in c.events(phase=None)][-7:]}
    return tui_case(c, ["--permission-mode", "manual"], ASK, body)

def parallel():
    """Several calls in one response: can a PermissionRequest be matched to its PreToolUse?"""
    c = Case("parallel", {"PermissionRequest": {"sleep": 4, "output": pr("allow")}})
    def body(t):
        t.wait(lambda _: c.events("Stop"), 55, "no stop")
        return [(r["event"], r["pid"], round(r["t"] % 1000, 2), r["phase"], r.get("payload", {}).get("tool_input", {}).get("command"),
                 (r.get("payload", {}).get("tool_use_id") or "")[-6:]) for r in c.events(phase=None)
                if r["event"] in ("PreToolUse", "PermissionRequest", "PostToolUse") and (r["phase"] == "start" or r["event"] == "PermissionRequest")]
    return tui_case(c, ["--permission-mode", "manual"], "In a single response, make three parallel Bash tool calls: "
                    "touch a.txt, touch b.txt, and touch a.txt again (identical to the first). Then say finished.", body)

def subagent():
    c = Case("subagent")
    out = c.headless("Use the Agent tool to launch one general-purpose subagent in the foreground. Its task: run the bash command "
                     "`touch sub.txt` and report done. Then run `touch main.txt` yourself.", "--allowedTools", "Bash(touch *)", "Agent",
                     tools="Bash,Agent", timeout=100)
    keys = ("agent_id", "agent_type", "prompt_id", "tool_use_id", "tool_name", "turn_id")
    return {"out": out[:200], "rows": [{"e": r["event"], **{k: str(r["payload"][k])[-12:] for k in keys if k in r["payload"]}}
                                      for r in c.events()]}

def subagents2():
    """Two subagents at once: does anything tie each agent_id to the Agent call that spawned it?"""
    c = Case("subagents2")
    c.headless("In a single response make two parallel Agent tool calls (general-purpose, foreground). Agent one runs `touch one.txt`, "
               "agent two runs `touch two.txt`. Then say finished.", "--allowedTools", "Bash(touch *)", "Agent", tools="Bash,Agent", timeout=100)
    out = []
    for r in c.events():
        p = r["payload"]
        if r["event"] in ("SubagentStart", "SubagentStop") or p.get("tool_name") == "Agent":
            resp = p.get("tool_response")
            out.append({"e": r["event"], "agent_id": p.get("agent_id"), "tool_use_id": p.get("tool_use_id"),
                        "resp": {k: v for k, v in resp.items() if "id" in k.lower() or k == "status"} if isinstance(resp, dict) else None,
                        "desc": (p.get("tool_input") or {}).get("description")})
    return out

def pretext(headless):
    c = Case(f"pretext_{'p' if headless else 'tui'}")
    q = "First write one sentence explaining that you create the file to test hooks. Then, in the same response, run: touch t.txt"
    if headless:
        c.headless(q, "--allowedTools", "Bash(touch *)", timeout=60)
    else:
        def body(t):
            t.wait(lambda _: c.events("Stop"), 45); t.pump(1)
        tui_case(c, ["--allowedTools", "Bash(touch *)"], q, body)
    return [(r["event"], round(r["t"] % 1000, 2), r["payload"].get("delta"), str(r["payload"].get("turn_id"))[-6:],
             str(r["payload"].get("prompt_id"))[-6:]) for r in c.events() if r["event"] in ("MessageDisplay", "PreToolUse", "Stop")]

def mcp():
    c = Case("mcp", mcp=True)
    def body(t):
        t.wait(lambda _: c.events("Stop"), 40, "no first stop"); t.pump(1)
        t.prompt("/clear"); t.pump(4)
        t.prompt("Call the whoami tool from the probe MCP server.")
        t.wait(lambda _: len(c.events("Stop")) >= 2, 40, "no second stop")
        rows = [json.loads(l) for l in (c.dir / "mcp.jsonl").read_text().splitlines()]
        return {"spawns": [(r["pid"], r["spawn_env"]) for r in rows if "spawn_env" in r],
                "calls": [r["msg"]["params"] for r in rows if r.get("msg", {}).get("method") == "tools/call"],
                "hook_sessions": [(r["event"], r["payload"]["session_id"], r["payload"].get("source"),
                                   r["payload"].get("tool_use_id")) for r in c.events() if r["event"] in ("SessionStart", "PreToolUse")]}
    return tui_case(c, ["--allowedTools", "mcp__probe__whoami"], "Call the whoami tool from the probe MCP server.", body)

CASES = {**{f"q3_{m}": (lambda m=m: q3(m)) for m in ("manual", "auto", "acceptEdits", "dontAsk", "bypassPermissions")},
         "q3_auto_control": lambda: q3("auto", False), "q3_bypass_control": lambda: q3("bypassPermissions", False),
         "term_no_option": lambda: edge("term_no_option", {"sleep": 6, "output": pr("allow")}, "4"),
         "hook_crash": lambda: edge("hook_crash", {"sleep": 1, "exit": 1}),
         "parallel": parallel, "subagent": subagent, "subagents2": subagents2, "pretext_p": lambda: pretext(True),
         "pretext_tui": lambda: pretext(False), "mcp": mcp}
if __name__ == "__main__":
    for n in sys.argv[1:]:
        try: print(n, json.dumps(CASES[n](), indent=None), flush=True)
        except Exception as e: print(n, "FAILED", repr(e)[:1500], flush=True)
