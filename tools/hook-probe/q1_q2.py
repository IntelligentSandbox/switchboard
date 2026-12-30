"""Q1: can the terminal answer while a PermissionRequest hook waits, and who wins?  Q2: hook timeout."""
import sys
from probe import *

def pr(behavior, **kw):
    d = {"behavior": behavior, **({"message": "denied by hook"} if behavior == "deny" else {})}
    return {"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": d}}

ASK = "Run exactly this bash command: touch made.txt   Then reply with one word: finished."
shows = lambda t: "Do you want" in t or "requires approval" in t

def run(name, hook, key, sleep=15, timeout=None):
    c = Case(name, {"PermissionRequest": {"sleep": sleep, **({"output": pr(hook)} if hook else {})}},
             {"PermissionRequest": timeout} if timeout else None)
    f = c.work / "made.txt"; f.unlink(missing_ok=True)
    t = c.tui("--permission-mode", "manual"); out = {"case": name}
    try:
        t.start(); t.prompt(ASK)
        t.wait(lambda _: c.events("PermissionRequest"), 60, "no PermissionRequest")
        t0 = c.events("PermissionRequest")[0]["t"]
        rel = lambda x: round(x - t0, 1)
        try: out["prompt_visible_at"] = rel(t.wait(shows, 8))
        except TimeoutError: out["prompt_visible_at"] = None
        (c.dir / "screen_waiting.txt").write_text(t.text())
        if key:
            t.pump(1); out["key_sent_at"] = rel(time.time()); t.send(key)
        end = time.time() + sleep + 8
        while time.time() < end:
            t.pump(0.1)
            if f.exists() and "file_at" not in out: out["file_at"] = rel(time.time())
            if not shows(t.text()) and "prompt_gone_at" not in out: out["prompt_gone_at"] = rel(time.time())
        ends = c.events("PermissionRequest", "end")
        out["hook_finished_at"] = rel(ends[0]["t"]) if ends else "never (killed)"
        out["file_created"] = f.exists()
        out["prompt_still_open"] = shows(t.text())
        out["events_after"] = [(r["event"], rel(r["t"])) for r in c.events() if r["t"] > t0]
        (c.dir / "screen_end.txt").write_text(t.text())
    finally:
        t.close()
    print(json.dumps(out), flush=True)

CASES = {
 "q1_hook_allows": ("allow", None), "q1_hook_denies": ("deny", None),
 "q1_term_yes_hook_deny": ("deny", "\r"), "q1_term_no_hook_allow": ("allow", "\x1b"),
 "q2_timeout": ("allow", None, 40, 4), "q2_no_output": (None, None, 3),
}
for n in (sys.argv[1:] or CASES) if __name__ == "__main__" else []:
    try: run(n, *CASES[n])
    except Exception as e: print(n, "FAILED", repr(e)[:3000], flush=True)
