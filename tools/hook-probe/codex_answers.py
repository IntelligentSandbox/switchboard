"""Can a waiting Codex hook answer a request, and does the terminal stay usable meanwhile?

    PROBE_ROOT=$(mktemp -d) python codex_answers.py [allow|deny|late|key]
"""
import json, sys, threading, time
from codex import *

WAITER = RECORDER + """
if p["hook_event_name"] == "PermissionRequest":
    path, end = os.environ["PROBE_DIR"] + "/answer.json", time.time() + 30
    while not os.path.exists(path) and time.time() < end:
        time.sleep(0.05)
    if os.path.exists(path):
        print(open(path).read())
    with open(os.environ["PROBE_DIR"] + "/hook_done", "w") as f:
        f.write(str(time.time()))
"""


def go(name):
    c = Case(name, [[js("x1", ask("touch made.txt"))], [say("Done.")]])
    (c.dir / "recorder.py").write_text(WAITER)
    hooks = json.loads((c.dir / "codex-home/hooks.json").read_text())
    hooks["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"] = 86400
    (c.dir / "codex-home/hooks.json").write_text(json.dumps(hooks))
    t, out = c.tui(), {"case": name}
    try:
        t.prompt("Go"); c.until(t, "PermissionRequest")
        t0 = c.events()[-1]["t"]
        prompt = lambda s: "to confirm" in s or "to submit" in s
        try: out["prompt_after_hook_ms"] = round((t.wait(prompt, 3) - t0) * 1000)
        except TimeoutError: out["prompt_while_waiting"] = False
        t.pump(1.5)
        out["screen"] = [l.strip()[:120] for l in t.text().splitlines()][-10:]
        if name == "key":
            t.send("y"); t.pump(2); out["file_after_key"] = (c.work / "made.txt").exists()
        d = {"behavior": "allow"} if name in ("allow", "key") else {"behavior": "deny", "message": "Not now: call it other.txt"}
        if name != "late":
            (c.dir / "answer.json").write_text(json.dumps({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": d}}))
        t.pump(4)
        out["file"] = (c.work / "made.txt").exists()
        out["told_model"] = [json.dumps(i)[:400] for i in c.requests[-1]["input"][-2:]] if len(c.requests) > 1 else None
        out["hooks"] = [e["payload"]["hook_event_name"] for e in c.events()]
        out["end"] = [l.strip()[:120] for l in t.text().splitlines()][-8:]
    finally:
        t.close()
    print(json.dumps(out, indent=1), flush=True)


if __name__ == "__main__":
    go(sys.argv[1])
