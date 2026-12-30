"""Turn probe recordings into sanitized fixtures: one JSONL file per scenario, {"ms", "payload"} per line."""
import json, os, re, sys
from pathlib import Path

root, out = Path(os.environ["PROBE_ROOT"]), Path(sys.argv[1])
SCENARIOS = {
    "approval_hook_allows": "q1_hook_allows", "approval_hook_denies": "q1_hook_denies",
    "approval_terminal_yes": "q1_term_yes_hook_deny", "approval_terminal_no": "q1_term_no_hook_allow",
    "approval_hook_timeout": "q2_timeout", "approval_hook_crash": "hook_crash",
    "approval_identical_calls": "parallel", "approval_two_subagents": "sub_approvals",
    "ask_in_bypass_mode": "q3_bypassPermissions_ask", "subagents_foreground": "subagents2",
    "text_before_call_tui": "pretext_tui", "text_before_call_headless": "pretext_p",
    "question_asked": "question", "mcp_call_across_clear": "mcp",
    "compact_manual": "compact_manual", "compact_auto": "compact_auto",
}
enc = lambda p: re.sub(r"[^A-Za-z0-9]", "-", p)  # how Claude Code names project folders
home, user = str(Path.home()), Path.home().name

def clean(s, case):
    work = str(root / case / "work")
    for a, b in ((work, "/work/project"), (enc(work), "-work-project"), (str(root), "/work"), (enc(str(root)), "-work"),
                 (home, "/home/user"), (enc(home), "-home-user"), (user, "user")):
        s = s.replace(a, b)
    return re.sub(r"/(private/)?tmp/claude-\d+", "/tmp/claude", s)

out.mkdir(parents=True, exist_ok=True)
for name, case in SCENARIOS.items():
    rows = [json.loads(l) for l in (root / case / "events.jsonl").read_text().splitlines()]
    rows = [r for r in rows if r["phase"] == "start"]
    lines = [json.dumps({"ms": round((r["t"] - rows[0]["t"]) * 1000), "payload": r["payload"]}) for r in rows]
    (out / f"{name}.jsonl").write_text(clean("\n".join(lines) + "\n", case))
calls = [json.loads(l) for l in (root / "mcp/mcp.jsonl").read_text().splitlines()]
(out / "mcp_server_received.jsonl").write_text(clean("\n".join(json.dumps(r.get("msg") or {"spawn_env": r["spawn_env"]}) for r in calls) + "\n", "mcp"))
