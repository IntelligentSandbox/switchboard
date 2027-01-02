#!/usr/bin/env python3
"""M0 probe hook. Records every payload, then acts as $PROBE_DIR/behavior.json says.

behavior.json: {"<Event>": {"sleep": secs, "wait_for": file, "output": {...}, "exit": code, "only_tool": "Bash"}}
"""
import json, os, re, sys, time

d = os.environ["PROBE_DIR"]
raw = sys.stdin.read()
payload = json.loads(raw)
event = payload["hook_event_name"]


def log(phase, **extra):
    row = {"t": time.time(), "phase": phase, "event": event, "pid": os.getpid(), **extra}
    with open(f"{d}/events.jsonl", "a") as f:
        f.write(json.dumps(row) + "\n")


# Only names of CLAUDE_* variables are recorded, plus the values of two that hold no secrets.
log("start", payload=payload,
    env={k: os.environ.get(k) for k in ("CLAUDE_CODE_SESSION_ID", "CLAUDE_PROJECT_DIR")},
    env_names=sorted(k for k in os.environ if k.startswith("CLAUDE")),
    mux={k: os.environ[k] for k in ("TMUX", "TMUX_PANE", "HERDR_PANE_ID", "HERDR_SOCKET_PATH") if k in os.environ})

if event == "PreToolUse":  # which assistant blocks of this turn are already in the transcript?
    blocks = []
    try:
        for line in open(payload["transcript_path"]):
            r = json.loads(line)
            if r.get("type") == "assistant":
                blocks += [(b["type"], b.get("text", b.get("id"))) for b in r["message"]["content"]]
    except (OSError, ValueError) as e:
        blocks.append(("error", repr(e)))
    log("transcript_check", blocks=blocks, this_call=payload["tool_use_id"])

# Safety guard: these sessions may run with permissions bypassed.
SAFE = re.compile(r"^(echo|touch|ls|pwd|sleep)( [\w./ -]*)?$")
if event == "PreToolUse" and payload["tool_name"] == "Bash":
    if not SAFE.match(payload["tool_input"].get("command", "")):
        log("guard_deny")
        print(json.dumps({"hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny",
            "permissionDecisionReason": "probe guard: only simple echo/touch/ls/pwd/sleep allowed"}}))
        sys.exit(0)

try:
    b = json.load(open(f"{d}/behavior.json")).get(event)
except FileNotFoundError:
    b = None
if b and b.get("only_tool") in (None, payload.get("tool_name")):
    time.sleep(b.get("sleep", 0))
    if "wait_for" in b:  # the probe writes the answer once it has looked at the screen
        path, end = f"{d}/{b['wait_for']}", time.time() + 60
        while not os.path.exists(path) and time.time() < end:
            time.sleep(0.05)
        time.sleep(0.05)
        print(open(path).read() if os.path.exists(path) else "")
    if "output" in b:
        print(json.dumps(b["output"]))
    if b.get("exit"):
        log("exit", code=b["exit"])
        sys.exit(b["exit"])
log("end")
