# Codex hooks: M2 findings

What Switchboard can rely on, tested against the **Codex CLI 0.180.0** on macOS (2027-01-01). Most of it ran the real Codex against a scripted stand-in for the model; one short session used OpenAI's own (see Not tested).

**Verdict: the hooks are enough to show what Codex does and when it needs me, but not how things went.** For that, Switchboard also reads the transcript.

## What only the transcript says

| Fact | In the hooks | In the transcript |
|---|---|---|
| A command failed | `PostToolUse` as usual, with no exit code | `CommandExecution` with `status` and `exit_code` |
| The model failed, such as at a usage limit | Nothing, not even `Stop` | `task_complete` with an `error` |
| A call was denied, refused, or its patch did not apply | No `PostToolUse` | An item with `declined` or `failed` |
| A background command ended after the turn | Nothing | An item, whenever that happens |
| Which call started a subagent | Only in older tools | `SubAgentActivity` |
| Context use and its size | Nothing | `token_count` |

The transcript (`rollout-*.jsonl`) has no documented format. An item's `id` is the hooks' `tool_use_id`.

## Setting up

- Hooks go in `~/.codex/hooks.json` (or `$CODEX_HOME`). `command` is one line run by a login shell, which takes about 24 ms here; the shim adds 2 to 3 ms.
- Codex runs new or changed hooks only after I trust them in its "Hooks need review" screen. `sb install` explains this and does not go around it.
- `SessionEnd` hooks get 3 seconds at most.

## Differences that matter

- **`PermissionRequest` has no call id,** and its input has extra fields (`description`, `sandbox_permissions`). It is matched to its call by tool and input without those.
- **Its own prompt is hidden while a `PermissionRequest` hook waits** ("Running hook"). `allow` and `deny` with a message do work, and it accepts a timeout of a day. But waiting would take the terminal prompt away, so Switchboard returns at once and Codex is answered in the terminal. Checked with `tools/hook-probe/codex_answers.py`.
- **Saying no in the terminal** sends `Interrupt`, with no reason.
- **One `apply_patch` can change several files,** and can delete or move them.
- **There are two question tools.** `request_user_input` waits, and exists only in Plan mode. `request_user_input_async` does not wait: the turn ends with the question open, and my next prompt is the answer.
- **A subagent's events** carry the main session's `session_id` and its own `agent_id`. In older tools its instructions arrive as a `UserPromptSubmit`, which is not mine.
- **Compaction summaries are not available.** `PostCompact` has only `trigger`, and with OpenAI's models the transcript's copy is empty.
- **`SessionEnd` can arrive for a session that never began,** for example after `/new`.
- There is no hook for loaded instruction files or web searches.

## Not tested

- Approvals, questions, subagents and a real usage limit with OpenAI's own models. That one session covered a failing command, an edit and `/compact`.
- Daily use, so the success tests in `SPEC.md` are unproven for Codex.
- Finding what a call changed (M3) with the real Codex.
- The desktop app, the IDE extension, cloud tasks, and Linux.

## Recording again

After a Codex update, record the fixtures again and run the tests. It needs Python with `pyte`, uses its own settings folder, and does not contact OpenAI:

    PROBE_ROOT=$(mktemp -d) python tools/hook-probe/codex.py tests/fixtures/codex/<version>

Each file in `tests/fixtures/codex/0.180.0/` holds the hook payloads, then the rows of the transcripts. Paths and usernames are replaced.
