# Switchboard (working name)

Protects my attention while several coding agents work on different things. It decides what deserves an interruption, and gets me back up to speed quickly when I switch.

This document holds the goals, the decisions and their reasons, and what is planned. `README.md` describes how the built product behaves, and `docs/` the database and what each agent's hooks guarantee.

## Problem

Running agents on different tasks makes me the bottleneck. Every switch costs me: I have to rebuild what the task was, what the agent did, and what it needs. Agents also interrupt at random, so I switch more often than the work requires.

**Success tests:**
1. Returning to a session after an hour, I can say within 15 seconds what it is for, what changed, and what it needs from me.
2. I switch between projects less often than before, not just faster.

**Feature test:** every feature must reduce the number of switches or the cost of one. Otherwise it waits.

## Status

Updated 2027-01-01. Tested on macOS with Claude Code 2.1.358 and Codex CLI 0.180.0. Linux is untested.

| Milestone | Status |
|---|---|
| M0: spike | Done. Remote approval is viable (`docs/hooks.md`) |
| M1: read-only, Claude Code | Done. Both success tests held in real use |
| M2: read-only, Codex | Built. Tested mostly against a scripted stand-in for the model, and not in daily use (`docs/codex.md`) |
| M3: semantic changes | Done. Not tested with real Codex |
| First public release | Not started |
| M4: respond | Not started |
| M5: multiple machines | Not started |
| M6: context handoff | Not started |
| M7: desktop app | Not started |

Described below but not built: labels, and filters by function. Not tested: real task lists in the reconstructed state.

## Working on this

- Do not start the public release or M4 until I ask. After each milestone, stop, so that I can use it for real work first.
- Before each milestone, compare at least two approaches briefly and pick the simplest correct one.
- Ask before adding a service, a queue or a second database.
- Test adapters by replaying recorded payloads (`tests/fixtures/`).
- Keep the UI simple and graphical. A control stays in the same place when it is used.
- Keep docs lean. Update the Status section, and the README with its screenshots, when something changes.

## Not building

- A terminal multiplexer. herdr, tmux or a plain terminal owns the PTY. Switchboard talks to them through adapters and must stay useful with none installed.
- An agent, orchestrator or auto-approver of its own. Much later, an outside agent may orchestrate through Switchboard (see Orchestration).
- A sandbox. Risk flags are advisory.
- Hosted service, accounts or a mobile app.

## Architecture

    harness hook -> `sb hook` shim -> local daemon -> SQLite -> local web UI
                                          |
                                          +-> terminal adapters (M4, optional): herdr, tmux
                                          +-> `sb mcp` (M6): lets agents fetch handoffs

One Rust binary, `sb`, holds all of it.

- **Shim:** forwards hook JSON over a Unix socket. It must never disturb an agent: if the daemon is down, it exits 0 with no output. It may add at most 20 ms at p95.
- **Daemon:** normalizes events, scores risk and finds what changed.
- **UI:** a plain web client of the daemon's API, so that a desktop shell can wrap it unchanged. Served on loopback only, with a per-install token and Origin checks, because it will be able to approve commands.
- **Untrusted text:** whatever comes from an agent is shown as text, never as HTML.
- **Harness adapters:** one module per harness. Raw payloads are stored next to the normalized event, so adapters can be fixed and replayed. Each adapter declares what it supports, and the UI hides what is missing.
- **Secrets:** known patterns are redacted before anything is written to disk, raw payloads included. Data files are mode 0600.

### Extension points

Three separate interfaces, so a tool can implement any subset:

| Interface | Direction | Purpose | Implementations |
|---|---|---|---|
| `EventSource` | in | produces normalized events | Claude Code, Codex, any multiplexer |
| `TerminalControl` (M4) | out | `list_panes`, `focus`, `send_text` | herdr, tmux, my own multiplexer later |
| Daemon API | out | events, status and risk | web UI, desktop shell, a multiplexer sidebar |

- In-tree adapters are Rust traits. Out-of-tree tools use the same versioned JSON messages over the daemon's Unix socket.
- Key sessions by harness session ID, never by pane ID. Sessions can move between panes or have none.
- Nothing in the core may depend on a terminal adapter. Building both herdr and tmux is the test that `TerminalControl` is general.
- A future multiplexer of mine is a separate program that uses these interfaces and gets no private access. Add no other abstraction for it until it exists.

### Event model

The event log is append-only, and everything in the UI is derived from it. Only erasing a session from the Trash removes events. What I decide, such as names, places and reviews, is stored separately. `src/event.rs` defines the events and `docs/database.md` the tables.

- A later discovery is a new event that refers to the earlier one. For example, Codex's hooks do not say that a command failed, so a `tool_error` follows its `tool_end` once the transcript shows it.
- Every event has a `host_id`, for M5.

## What is built

### Map and projects

- **The map is home:** a frame per project, optional groups inside it, a card per session, and its subagents underneath. There are only these two levels, projects and groups. A view shows shapes, states and counts first, and text waits one click away.
- **Cards keep their place** when their state changes, and what I place by hand stays there. Every move can be undone.
- **A folder belongs to one project at most, and a project can have several folders.** A folder is the repository a session is started in, or the folder itself outside one. New sessions join their folder's project, or else go to Unsorted, unless a setting gives each new folder a project.
- Switches are counted between my projects, not between folders.
- Red, orange and yellow mean that something needs me, so they are not offered as colors for projects.
- **A session stays on the map** until it is closed or inactive for a day, unless it needs me. I can pin it there, or hide it until something new happens. The one I have open is always drawn.

### Re-entry card

Every session opens on this card, not on the timeline. It must fit without scrolling:

- **Goal:** my original prompt, in my words
- **My note:** an optional one-liner I left when switching away
- **Since you last reviewed:** functions changed, failures, my own actions
- **Needs from you:** the one question or decision, with its risk

Depth is always one step away: card -> timeline -> single event -> raw payload. Everything comes from the event log and quotes the agent where relevant. There is no LLM summary.

"Last reviewed" is when I last marked the session reviewed. From M4, replying to it counts too. Opening it, or dismissing a request, does not.

### Interruptions

| When | What |
|---|---|
| Immediately | critical-risk approvals |
| At my next break | other approvals, questions, failures |
| Never notified, waits in the queue | finished work, progress |

- Notifications are off until I turn them on, separately for critical approvals and for breaks.
- A break is when I finish the current item, or a timer (default 25 minutes).
- Focus holds everything else back, and **Mute all** holds everything. Critical approvals always stay in the queue, whether the session is held back, hidden or deleted.
- The queue puts critical items first, then the rest of the current project, then other projects by waiting time.
- Switches between projects, and the time from opening a session to acting, are recorded locally to check the success tests.
- Past a soft limit of sessions waiting for review (default 3), suggest clearing some first. Never block.

### Timeline, labels and filters

- My prompts, approvals, answers and interrupts are never collapsed. Runs of reads and searches are.
- **Intent** is what the agent *said*, never inferred reasoning. Label it "stated" and link to its source. If there is none, say so.
- Categories are assigned by the adapter. **Labels** (not built) are mine: free text, several per event or session.
- Filters combine and live in the URL, so a view can be bookmarked.

### Reconstructed state

What the agent is likely working from: the latest compaction summary, instruction files, what happened since, and its plan. The title says "Reconstructed" because it is not the exact context window. Constraints of mine that are missing from a summary are flagged "possibly dropped", because that is only a text heuristic.

### Risk

Deterministic rules, and no LLM scoring. Every flag shows the rule that fired.

| Level | Examples |
|---|---|
| Critical | recursive delete outside the worktree, force push, `curl \| sh`, reading credential files, production deploy or database commands |
| High | writes outside the worktree, dependency or lockfile changes, CI config, deleted tests, new `unsafe` |
| Normal | edits inside the worktree, builds, tests |
| Quiet | reads, searches |

- Shell that cannot be parsed is High, not Normal.
- The rules see the command, not what a script does once it runs. So the UI must never say "safe", only "no rule matched".
- My changes to the rules are stored apart and applied on top, so the built-in rules can still improve with updates.
- Changed rules apply to the next action and to requests still waiting for me. What already happened keeps its level.

### Changes

- From a changed function I can get to the calls and prompts behind it, and back. The view shows the net result, so what was changed and then changed back is left out.
- Two layouts of the same changes: a list of files, and the project's folders. The folders also show what did not change, faintly, from `git ls-files`. Above 20,000 files, or without git, they show only the changed files.
- `sem-core` finds and compares functions. Do not write an AST differ or draw raw ASTs. Rust has functions and flags; other languages have a line diff.
- **Attribution:** the daemon compares files before and after each call, in the same way for every agent. An edit tool names its files; for a shell command, `git status` says what moved. The shim waits up to 50 ms for this, so that "before" and "after" are exact.
- When it is unclear which call changed a file, say so instead of guessing. Recommend one worktree per agent.
- Versions of changed files, and files saved outside the project, are kept for 30 days, up to 5 MB each. `.gitignore` is respected, and the contents of files that can hold credentials are not kept.

**Not seen:**
- a command that changes a file and commits it in one go (`sed … && git commit`)
- what a background command changes after its call ended, and files changed by MCP tools
- that a change was mine, if I made it while a command was running
- which of two commands within a fraction of a second changed a file: the second gets both changes
- moves between files: a moved function shows as deleted and added, and a moved test as "Test removed"
- shell commands in folders without git, or where `git status` takes over 5 seconds or lists over 5,000 files

### Archive and Trash

- **The Archive** keeps sessions and notes, because harnesses delete old transcripts. It reads the harness's transcript, since the event log misses what was said while the daemon was down. It holds words and one line per action, not tool output or hidden reasoning.
- **The Trash** holds sessions I deleted, and unpinned ones without activity for 14 days. After 30 days their data is erased and overwritten. Deleting never touches the harness's own session or the copy in the Archive.

## First public release

- One command, `curl -fsSL <release URL>/install.sh | sh`, with no Rust needed. It picks the prebuilt binary, checks its SHA-256, puts `sb` in `~/.local/bin`, then runs `sb install`. Never needs `sudo`. Updating is the same command again.
- `sb service install` and `sb service uninstall` start the daemon at login and restart it after a crash: launchd on macOS, a systemd user unit on Linux. Like `sb install`, they show the file and ask first. `sb uninstall` also removes the service.
- macOS binaries are signed and notarized. CI builds and publishes them from a git tag.
- macOS and Linux first. Open source (Apache-2.0 or MIT). No account, no telemetry, everything local.
- Useful within 2 minutes. `sb install` shows the exact change to each agent's settings and asks first, and `sb uninstall` restores them exactly.
- From this release on, version the event schema and the local API. Document the adapter interface and ship recorded payloads, so contributors can add a harness without having it installed.

*Done when:* on a clean machine, one command gives a running daemon that survives a reboot, and uninstalling leaves nothing behind except `~/.switchboard`.

## M4: respond

In the session panel, the **Now** tab gets a chat below the re-entry card, so I can talk to that session, and answer whatever it asks, without finding its terminal. Messages go through the multiplexer. Answers go through the harness's hooks, so they also work without one.

**Rules for approvals:**
- The harness's permission rules stay in force. Switchboard only relays my decision.
- Show the exact command, working directory, stated intent and matched rules.
- A decision applies to one tool call ID. No bulk approval, no "always allow".
- On timeout, daemon crash or disconnect, fall back to the harness's own prompt. Never default to allow.
- Critical actions need a second confirmation.

**Messages:**
- **Layout:** the latest exchange and a text box. Earlier messages open in place, and tool calls stay in the timeline. The card above still fits without scrolling.
- **Sending:** the daemon passes my message to the session's pane with `send_text`, as if I had typed it there. A message with several lines arrives as one prompt.
- **Receiving:** both sides of the chat come from the event log, never from reading the terminal screen. So it also shows what I typed in the terminal, and works the same for every multiplexer.
- **Delivery:** a message shows as "sending" until the harness reports it as a prompt. If that does not happen, say so and keep the text. Never resend automatically, because it could arrive twice.
- **Replying counts as reviewing:** a message, or an answer to a request, marks the session reviewed as of the moment I sent it, once it has arrived. One that fails, or that came after I had already answered in the terminal, changes nothing.
- **Finding the pane:** the shim reports the pane it runs in, if there is one. Check that the pane still runs that session before each send. If unsure, do not send.
- **No multiplexer, or the session has ended:** the chat stays readable. Instead of the text box, it says why I cannot send. Requests can still be answered while the session runs.

**Answers.** When the session waits for me, the request appears in the chat, and its controls take the place of the text box:

| The agent wants | What I can do in the chat |
|---|---|
| Approval for an action | Allow, or deny with an optional reason that the agent sees |
| Answers to its questions | Pick one or several options, or write my own answer. Several questions are sent together |
| Approval of a plan | Read the whole plan, then approve it, or send it back with what to change |
| A form from an MCP server | Fill it in, decline or cancel |
| Nothing: it finished, or stopped on an error | Write the next message, such as "continue". This one needs the multiplexer |

- An answer is the return value of the waiting hook, tied to that one request. It is never typed into the terminal, where it could land on a different prompt.
- The terminal prompt stays usable, and the first answer wins. If I answered there, the chat says so and removes the controls.
- The text box is off while a request is open, because typed text could accept it. The daemon checks again just before sending a message. "No, do this instead" is a denial with a reason.
- If several requests are open, for example from subagents, show them one at a time, critical ones first, then the oldest, each with who asked.
- Whatever a hook cannot answer says so and offers to jump to the pane. Never guess with keystrokes.

This changes the shim: for requests, it waits for my answer instead of returning at once, and its hook needs a longer timeout than today's 5 seconds. If the daemon is down or the time runs out, it returns nothing and the terminal prompt stays open.

### Chaos mode

Replaces the map with every chat at once, laid out like a terminal multiplexer. For when I want to work with many agents side by side. Built last in M4, from the same chat as in the session panel.

- **Switching:** click the Switchboard logo at the top of the sidebar. It turns into a Lorenz attractor with the logo's colors inverted, and clicking that brings back the map and the normal logo. Hovering over either one shows the other, as a preview of what a click does. It stays in the same place, also when the sidebar is collapsed, and has a tooltip and works from the keyboard.
- **Tabs:** one per project, and one for Unsorted. Each shows its most urgent status and how many sessions wait for me.
- **Panes:** in a tab, one pane per session that is on the map, tiled, with a group's sessions next to each other. Each has the name, the status, the conversation and a text box. One pane can fill the tab and go back.
- **Look:** dense, monospaced and made for the keyboard: keys to change tab and pane, and to enlarge one.
- **Not a terminal:** panes show the chat from the event log, never a terminal screen. So it works with every multiplexer, and Switchboard still does not own a PTY.
- **Same rules:** approvals and messages work exactly as in the session panel. Each message goes to one session, never to several. Keys act only on the pane that has focus, and an approval needs a deliberate press, so that one that appears while I type is never accepted.
- **Attention:** the map stays the default, and the mode is remembered until I switch back. Focus and **Mute all** still hold sessions back. Changing tabs counts as switching projects. Seeing a pane does not count as reviewing it, but replying does.

### To answer before building M4

M0 already showed that allowing and denying a command works this way:
1. Can a `PermissionRequest` hook answer `AskUserQuestion` and `ExitPlanMode` while the terminal prompt stays usable? The docs say it can return the answers; also try my own text, several options, and sending a plan back.
2. Does an MCP form (`Elicitation` hook) appear in the terminal while the hook waits? If not, waiting would block the terminal, so leave forms to the terminal.
3. Do approvals for file edits and MCP tools behave like those for commands?
4. What can Codex answer through its hooks? The UI hides what it cannot.
5. With each multiplexer, can the shim tell which pane it runs in?
6. Is a message sent while the agent is working queued, or does it interrupt?
7. Can a permission prompt open between the last check and the send, and take the text as its answer? If that cannot be ruled out, only allow sending when the agent has finished its turn.

*Done when:* tests cover timeout, double answer, stale approval, daemon crash and a chat message sent as a permission prompt opens, and none of them results in an allow. Every kind of request in the table can be answered from the chat, or clearly points to the terminal. A chat message reaches the right session once, or I am told that it did not. In Chaos mode, I can reach and answer every session on the map without leaving it.

## M5: multiple machines

Hooks run where the agent runs, so every machine that runs agents needs `sb`. A multiplexer carries terminals between machines; Switchboard carries events.

    laptop:  sb daemon (hub) + web UI  <--SSH--  workstation: sb daemon + herdr/tmux
                                       <--SSH--  VPS:         sb daemon + herdr/tmux

- One daemon is the hub; the others forward events to it. All traffic goes over SSH. Nothing listens on a public port.
- Replies and approvals route back to the daemon on the agent's host, which talks to that host's own multiplexer. The hub never drives a remote multiplexer directly.
- Hosts spool events while offline and resume by sequence number. Meanwhile, show their last state as stale and disable actions on it. Their agents keep running and fall back to their own prompts.
- Until then, view a remote machine by forwarding its UI port over SSH, one tab per machine.

*Done when:* agents on two machines appear in one inbox, I can answer either, and dropping the network loses no events and approves nothing.

## M6: context handoff

Save what one agent learned and give it to another, across harnesses and machines.

**Approach:** a structured handoff, not a transcript copy. Transcripts are harness-specific, large, and carry dead ends. A handoff is short, editable Markdown:

- goal, and constraints I gave
- decisions made, and approaches that failed
- files and functions changed, key files read
- open items
- repo, branch, commit SHA, and links to the source events

Files, functions, commit and my prompts come straight from the event log. Decisions, failed approaches and open items come from the source agent, which submits a draft through `sb mcp` when I ask it to, or from me. Mark those as agent-written. A compaction summary or an Archive entry can also seed one.

**Delivery.** Only the idle-session case needs a terminal adapter:

| Target | Method |
|---|---|
| New session | `SessionStart` hook adds the handoff |
| Running session | added by hook when I send my next prompt, or the agent fetches it through `sb mcp` |
| Idle session, no typing | terminal adapter sends a prompt (herdr, tmux) |
| Anything else | copy to clipboard |

**Rules:**
- I preview and edit every handoff, and choose its recipient. Agents cannot push to each other, and `sb mcp` serves only handoffs addressed to the calling session.
- Treat the contents as untrusted: one agent may have read a malicious page. Deliver it as quoted reference material and never let it change permissions.
- Redact secrets. Warn if the target's commit differs from the handoff's.
- Default budget 2,000 tokens. Claude Code caps hook-added context at 10,000 characters, so enforce that too. Longer material is a file the agent can read.

*Done when:* a Claude Code session's handoff starts a Codex session that continues the task without re-reading everything, with no multiplexer installed.

## M7: desktop app

Tauri shell around the same UI, for tray status and native notifications. Tauri over Electron: the backend is already Rust and the download is smaller. Trade-off: it uses each OS's own webview, so test the UI on each.

- **Menu bar item:** the number of sessions in focus that need me, or of all sessions when there is no focus. Opening it lists them by project, and clicking one opens that session.
- **Sounds for notifications:** off by default. Settings has two separate switches:
  - *Critical approvals:* play at once from any session, whatever is in focus.
  - *Sessions in focus:* play for their approvals, questions and failures, but wait for a break like other notifications. Without a focus, or while muted, this plays nothing.

  Nothing else makes a sound. Several at once make one sound, and the system's mute and Do Not Disturb are respected.

## Later

### Orchestration (far future)

I tell one agent what I want. It manages projects and other agents through Switchboard, and I watch it happen on the map.

- **MCP server and API:** let any harness see what I see and act on it, such as making and arranging projects, starting agents, and giving them work. This grows out of `sb mcp` and the daemon API.
- **Chat:** perhaps a button at the bottom right of the map, like the queue's at the top left, that opens a panel where I talk to the orchestrator.
- **Personal assistants,** such as Muse or Instinct, could connect the same way.

Switchboard stays the place where this is shown and controlled. The agent that does the thinking is always an outside one.

Starting points, to settle when this is planned:
- What an orchestrator does is recorded and shown as its doing, not mine. Today a prompt it sends would look like my own.
- It is off until I allow it, for each agent. The rules for approvals still hold, so it cannot approve anything for me.
- Open: how Switchboard starts an agent without owning a terminal, and how an assistant in the cloud connects when nothing listens on a public port.

Build nothing for it yet. Until then, keep the daemon API and `sb mcp` free of anything that only one client or harness could use.

### Tests and formal verification

Show evidence beside each changed function.
- One `check_result` event for everything (tests, Clippy, Miri, Kani, Verus): tool, command, status, scope, code version (content hash) and who ran it.
- Mark a result stale as soon as the code it covered changes.
- Keep three things distinct: the agent *claimed* it passed, Switchboard *observed* the run, Switchboard *re-ran* it.
- For proofs, show the property in plain language, its assumptions and any bounds, not just a green tick. A proof is only as good as its specification.
- Flag changes to the test, specification or assumption made in the same session as the code it checks.
- Start with observed test runs, then Kani.

### Others

- A live diagram of the system, drawn by an LLM, before and after a session's changes. It adds to the diff and does not replace it, and is labeled as a model's reading of the code.
- My own multiplexer, Agent Trace export, conflict warnings when two agents touch the same function, stated-versus-actual drift detection, more languages, a reusable handoff library.

## References

- Claude Code hooks: https://code.claude.com/docs/en/hooks
- Codex hooks: https://learn.chatgpt.com/docs/hooks
- herdr socket API: https://herdr.dev/docs/socket-api/
- herdr machines: https://herdr.dev/docs/connecting-machines/
- sem / sem-core: https://github.com/ataraxy-labs/sem
- Agent Trace: https://github.com/cursor/agent-trace
