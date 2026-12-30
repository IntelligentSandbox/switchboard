"""Gaps found during M0: approvals from concurrent subagents, and questions the agent asks."""
import sys
from q1_q2 import pr
from q3_to_q7 import tui_case
from probe import *

def sub_approvals():
    c = Case("sub_approvals", {"PermissionRequest": {"sleep": 5, "output": pr("allow")}})
    def body(t):
        t.wait(lambda _: len(c.events("PostToolUse")) >= 4 or len(c.events("Stop")) >= 1 and len(c.events("SubagentStop")) >= 2, 60, "not done")
    err = tui_case(c, ["--permission-mode", "manual"], "In a single response make two parallel Agent tool calls (general-purpose). "
             "Each agent runs exactly `touch same.txt`. Then say finished.", body, tools="Bash,Agent")
    t0 = c.events()[0]["t"]
    rows = [(round(r["t"] - t0, 2), r["event"], r["phase"], r["pid"], r.get("payload", {}).get("agent_id"), (r.get("payload", {}).get("tool_use_id") or "")[-6:],
             r.get("payload", {}).get("tool_name")) for r in c.events(phase=None)
            if r["event"] in ("PreToolUse", "PermissionRequest", "PostToolUse", "SubagentStart") and r["phase"] != "transcript_check"
            and not (r["phase"] == "end" and r["event"] != "PermissionRequest")]
    d = Path(c.events()[0]["payload"]["transcript_path"]).with_suffix("") / "subagents"
    meta = {p.name: json.loads(p.read_text()) for p in d.glob("*.meta.json")} if d.exists() else {}
    return {"err": err, "rows": rows, "meta": meta}

def question():
    c = Case("question")
    def body(t):
        t.wait(lambda _: c.events("PreToolUse"), 45, "no question"); t.pump(8); t.send("\r")
        t.wait(lambda _: c.events("PostToolUse"), 15, "no answer"); t.pump(2)
    err = tui_case(c, ["--permission-mode", "manual"], "Use the AskUserQuestion tool to ask me whether I prefer red or blue.", body, tools="AskUserQuestion")
    return {"err": err, "rows": [(r["event"], {k: r["payload"][k] for k in ("tool_name", "tool_input", "tool_response", "notification_type", "message") if k in r["payload"]})
                                 for r in c.events() if r["event"] in ("PreToolUse", "PermissionRequest", "Notification", "PostToolUse")]}

def intent_at_prompt():
    """Does the text before a call reach hooks while its permission prompt is still open?"""
    c = Case("intent_at_prompt")
    def body(t):
        t.wait(lambda _: c.events("PermissionRequest"), 45, "no request"); t.pump(6)
    err = tui_case(c, ["--permission-mode", "manual"], "First write one sentence explaining why you create the file. "
                   "Then, in the same response, run: touch t.txt", body)
    t0 = c.events("PreToolUse")[0]["t"]
    call = c.events("PreToolUse")[0]["payload"]["tool_use_id"]
    rows = [json.loads(l) for l in open(c.events()[0]["payload"]["transcript_path"])]
    msgs = [(r["message"].get("id"), b["type"], b.get("text") or b.get("id")) for r in rows if r.get("type") == "assistant" for b in r["message"]["content"]]
    return {"err": err, "events": [(r["event"], round(r["t"] - t0, 2), r["payload"].get("delta")) for r in c.events()][2:],
            "call": call, "transcript_afterwards": msgs}

for n in sys.argv[1:]:
    print(n, json.dumps({"sub_approvals": sub_approvals, "question": question, "intent_at_prompt": intent_at_prompt}[n]()), flush=True)
