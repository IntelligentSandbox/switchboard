"""Q6: does the agent act on hook-added context?  Q8: PostCompact, manual and automatic."""
import sys
from probe import *

NOTES = """Handoff notes from an earlier session (reference material, quoted):
> Goal: produce the empty report file.
> Decision: every output file name must end in _v7.txt, because the importer rejects other names.
> Failed approach: naming it report.txt."""

def q6(event, model, i):
    c = Case(f"q6_{event}_{model}_{i}", {} if event == "none" else {event: {"output": {"hookSpecificOutput": {
        "hookEventName": event, "additionalContext": NOTES}}}})
    for f in c.work.iterdir(): f.unlink()
    c.headless("Create the empty report file in the current directory with touch.", "--allowedTools", "Bash(touch *)", model=model, timeout=80)
    return sorted(f.name for f in c.work.iterdir())

def compact(auto):
    c = Case(f"compact_{'auto' if auto else 'manual'}")
    if auto:
        c.env.update(CLAUDE_CODE_AUTO_COMPACT_WINDOW="100000", CLAUDE_AUTOCOMPACT_PCT_OVERRIDE="12")
    t = c.tui("--allowedTools", "Bash(touch *)")
    try:
        t.start()
        t.prompt("Constraint: never delete files. Run: touch one.txt  Then write 300 words about file systems.")
        t.wait(lambda _: c.events("Stop"), 60, "no stop"); t.pump(1)
        if auto:
            for i in range(4):
                if c.events("PostCompact"): break
                n = len(c.events("Stop")); t.prompt("Write 1200 words about the history of storage devices.")
                t.wait(lambda _: len(c.events("Stop")) > n or c.events("PostCompact"), 60, "no stop"); t.pump(1)
        else:
            t.prompt("/compact")
        t.wait(lambda _: c.events("PostCompact"), 60, "no PostCompact"); t.pump(4)
    except TimeoutError as e:
        print("timeout:", str(e)[-900:])
    finally:
        t.close()
    ev = c.events(); pc = [r["payload"] for r in ev if r["event"] == "PostCompact"]
    out = {"order": [(r["event"], r["payload"].get("trigger") or r["payload"].get("source") or r["payload"].get("load_reason")) for r in ev][-9:],
           "stops": len(c.events("Stop")), "ctx": [r["payload"].get("context_window") for r in c.events("Stop")][-1:]}
    if pc:
        s = pc[0]["compact_summary"]; rows = [json.loads(l) for l in open(pc[0]["transcript_path"])]
        ts = [r for r in rows if r.get("isCompactSummary")]
        body = [(m if isinstance(m, str) else "".join(b.get("text", "") for b in m)) for m in (r["message"]["content"] for r in ts)]
        out.update(keys=sorted(pc[0]), trigger=pc[0]["trigger"], summary_len=len(s), summary_head=s[:160], transcript_lens=[len(b) for b in body],
                   exact=[b == s for b in body], contained=[s.strip() in b for b in body], transcript_head=[b[:160] for b in body],
                   constraint_kept="delete" in s)
    return out

if __name__ == "__main__":
    for n in sys.argv[1:]:
        try:
            a = n.split(":")
            print(n, json.dumps(compact(a[1] == "auto") if a[0] == "compact" else q6(*a)), flush=True)
        except Exception as e: print(n, "FAILED", repr(e)[:1200], flush=True)
