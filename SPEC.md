# Switchboard (working name)

Protects my attention while several coding agents work on different things. It decides what deserves an interruption, and gets me back up to speed quickly when I switch.

## Problem

Running agents on different tasks makes me the bottleneck. Every switch costs me: I have to rebuild what the task was, what the agent did, and what it needs. Agents also interrupt at random, so I switch more often than the work requires.

**Success tests:**
1. Returning to a session after an hour, I can say within 15 seconds what it is for, what changed, and what it needs from me.
2. I switch between projects less often than before, not just faster.

**Feature test:** every feature must reduce the number of switches or the cost of one. Otherwise it waits.

## Status

Updated 2027-01-01. Tested on macOS with Claude Code 2.1.358 and Codex CLI 0.180.0.

| Milestone | Status |
|---|---|
| M0: spike | Done. Findings in `docs/hooks.md`; remote approval is viable |
| M1: read-only, Claude Code | Done. Both success tests held in real use |
| M2: read-only, Codex | **Built, with limited testing** (see below). Findings in `docs/codex.md` |
| M3: semantic changes | **Built, waiting for my review.** Tested with real Claude Code, not with real Codex |
| M4 to M7 | Not started |

M1 in detail:

- [x] Shim, daemon, append-only event log, redaction, `sb install` and `sb uninstall`
- [x] Risk rules, with every flag showing the rule that fired
- [x] Map, next-up queue, re-entry card, timeline, reconstructed state, interruption rules
- [x] Three concurrent sessions display correctly, and survive the daemon being killed
- [x] Shim overhead under 20 ms p95 (measured: 3.7 ms)
- [x] Both success tests hold after real use

Added during M1, beyond the original plan: names and groups for sessions, the Archive, the line view of the timeline, and a Makefile.

M2 in detail:

- [x] An adapter for Codex's hooks, `sb install` for every agent it finds, and each session shows its agent's logo, or its name if there is none
- [x] **The event model had to change in one place.** Codex's hooks do not say whether a command failed, and none fires when the model fails (for example at a usage limit). Only its transcript does, so the daemon reads new lines of active transcripts every 5 seconds. Events still never change: if a call that looked fine had failed, a `tool_error` is added after its `tool_end`
- [x] An edit can now cover several files, because one Codex patch can

**What M2's testing does not cover.** I have only a free Codex account, so:

- Nearly all of it was tested with the real Codex CLI but a scripted stand-in for the model. That covers approvals, questions, subagents, compaction, interruptions, MCP and model errors.
- OpenAI's own models were used in one short session: a failing command, an edit and `/compact`. Approvals, questions, subagents and a real usage limit have not been seen with them.
- It has not had daily use, so the success tests are unproven for Codex.
- Not tested: Codex's desktop app and IDE extension, its cloud tasks, and Linux.
- The transcript's format is not documented, so a Codex update can change it. Then failures stop showing until the adapter is fixed; everything else comes from the hooks.

M3 in detail:

- [x] From a changed function to the calls and prompts behind it, and back, for edit tools and shell commands
- [x] Rust flags, on the re-entry card, in the timeline and in the Changes view
- [x] Files saved outside the project are kept for 30 days, with a preview for pictures
- [x] The shim now waits up to 50 ms for the daemon to read the files that a call names, so that "before" and "after" are exact. Measured overhead: 3.6 ms p95

**What M3 does not see:**

- A command that changes a file and commits it in one go (`sed … && git commit`): git reports no difference afterwards.
- What a background command changes after its call has ended, and files changed by MCP tools.
- Who made a change while a command was running. My own edits in that time count as the command's. If two commands ran at once, the change is marked as unsure.
- Two commands within a fraction of a second that change the same file: both changes count for the second.
- Moves between files. A moved function shows as deleted and added, and a moved test as "Test removed".
- Folders without git, where only edit tools are followed, and worktrees where `git status` takes over 5 seconds or lists over 5,000 files. The latter are noted in the daemon's log.

Not built yet from the sections below: labels, and filters by function. Not tested: Linux, real task lists in the State view.

## Not building

- A terminal multiplexer. herdr, tmux or a plain terminal owns the PTY. Switchboard talks to them through adapters and must stay useful with none installed.
- An agent, orchestrator or auto-approver.
- A sandbox. Risk flags are advisory (see Risk).
- Hosted service, accounts or a mobile app.

## Architecture

    harness hook -> `sb hook` shim -> local daemon -> SQLite + blob store -> local web UI
                                          |
                                          +-> terminal adapters (optional): herdr, tmux
                                          +-> `sb mcp`: lets agents fetch handoffs

One Rust binary, `sb`, with subcommands: `daemon`, `hook`, `install`, `uninstall`, `url`, and `mcp` from M6.

- **Shim:** reads hook JSON on stdin and forwards it over a Unix socket. If the daemon is down it exits 0 with no output, so the harness behaves as if Switchboard were not installed.
- **Daemon:** normalizes events, scores risk, computes diffs, holds pending approvals.
- **UI:** served by the daemon on loopback only, with a per-install token and Origin checks, because it can approve commands.
  It stays a plain web client of the daemon's API, so a desktop shell can wrap it later unchanged.
- **Harness adapters:** one module per harness (Claude Code, Codex). Raw payloads are always stored next to the normalized event so adapters can be fixed and replayed. Each adapter declares what it supports (approve, inject context, subagents), and the UI hides what is missing.
- **Terminal adapters:** see Extension points. Nothing in the core may depend on one.

### Extension points

Three separate interfaces, so a tool can implement any subset:

| Interface | Direction | Purpose | Implementations |
|---|---|---|---|
| `EventSource` | in | produces normalized events | Claude Code, Codex, any multiplexer |
| `TerminalControl` | out | `list_panes`, `focus`, `send_text` | herdr, tmux, my own multiplexer later |
| Daemon API | out | subscribe to events, status and risk | web UI, desktop shell, a multiplexer sidebar |

- In-tree adapters are Rust traits. Out-of-tree tools use the same versioned JSON messages over the daemon's Unix socket.
- A future multiplexer of mine is a separate program that uses these interfaces: it reports pane and process events as an `EventSource`, accepts commands through `TerminalControl`, and shows Switchboard status by subscribing to the daemon API. It gets no private access.
- Key sessions by harness session ID, never by pane ID. A pane is an optional attribute, since sessions can move or have no pane.
- Building both herdr and tmux adapters is the test that `TerminalControl` is general. Add no other abstraction for the multiplexer until it exists.

### Chat through the multiplexer

Planned for M4. In the session panel, the **Now** tab gets a chat below the re-entry card, so I can talk to that session, and answer whatever it asks, without finding its terminal. Messages go through the multiplexer. Answers go through the harness's hooks, so they also work without one.

- **Layout:** the latest exchange and a text box. Earlier messages open in place, and tool calls stay in the timeline. The card above still fits without scrolling.
- **Sending:** the daemon passes my message to the session's pane with `send_text`, as if I had typed it there. A message with several lines arrives as one prompt.
- **Receiving:** both sides of the chat come from the event log, never from reading the terminal screen. So it also shows what I typed in the terminal, and works the same for every multiplexer.
- **Delivery:** a message shows as "sending" until the harness reports it as a prompt. If that does not happen, say so and keep the text. Never resend automatically, because it could arrive twice.
- **Replying counts as reviewing:** a message, or an answer to a request (an approval, question, plan or form), marks the session reviewed as of the moment I sent it, as if I had pressed **Mark reviewed**. Its finished work leaves the queue, and whatever the agent does next is new. This happens once the reply has arrived. One that fails, or an answer that came after I had already answered in the terminal, changes nothing.
- **Finding the pane:** the shim reports the pane it runs in, if there is one. Check that the pane still runs that session before each send. If unsure, do not send.
- **No multiplexer, or the session has ended:** the chat stays readable. Instead of the text box, it says why I cannot send. Requests can still be answered while the session runs.

**Answering requests.** When the session waits for me, the request appears in the chat, and its controls take the place of the text box:

| The agent wants | What I can do in the chat |
|---|---|
| Approval for an action | Allow, or deny with an optional reason that the agent sees. Critical actions need a second confirmation |
| Answers to its questions | Pick one or several options, or write my own answer. Several questions are sent together |
| Approval of a plan | Read the whole plan, then approve it, or send it back with what to change |
| A form from an MCP server | Fill it in, decline or cancel |
| Nothing: it finished, or stopped on an error | Write the next message, such as "continue". This one needs the multiplexer |

- An answer is the return value of the waiting hook, tied to that one request. It is never typed into the terminal, where it could land on a different prompt.
- The terminal prompt stays usable, and the first answer wins. If I answered there, the chat says so and removes the controls.
- The text box is off while a request is open, because typed text could accept it. The daemon checks again just before sending a message. "No, do this instead" is a denial with a reason.
- If several requests are open, for example from subagents, show them one at a time, oldest first but critical ones before the rest, each with who asked.
- Whatever a hook cannot answer says so and offers to jump to the pane. Never guess with keystrokes.
- The rules under Approvals apply to all of these.

This changes the shim: for requests, it waits for my answer instead of returning at once, and its hook needs a longer timeout than today's 5 seconds. If the daemon is down or the time runs out, it returns nothing and the terminal prompt stays open.

To answer before building it. M0 already showed that allowing and denying a command works this way:
1. Can a `PermissionRequest` hook answer `AskUserQuestion` and `ExitPlanMode` while the terminal prompt stays usable? The docs say it can return the answers; also try my own text, several options, and sending a plan back.
2. Does an MCP form (`Elicitation` hook) appear in the terminal while the hook waits? If not, waiting would block the terminal, so leave forms to the terminal.
3. Do approvals for file edits and MCP tools behave like those for commands? M0 did not test them.
4. What can Codex answer through its hooks? The UI hides what it cannot.
5. With each multiplexer, can the shim tell which pane it runs in?
6. Is a message sent while the agent is working queued, or does it interrupt?
7. Can a permission prompt open between the last check and the send, and take the text as its answer? If that cannot be ruled out, only allow sending when the agent has finished its turn.

### Event model

Append-only, except that a session's events are erased after 30 days in the Trash (see there). Everything in the UI is derived from it.

    Event { id, host_id, harness, session_id, agent_id?, parent_agent_id?, turn_id?,
            tool_call_id?, ts, kind, actor, category, summary, risk, detail,
            cwd?, project?, ref_id?, raw_ref }

    detail: JSON the views need, such as the command, path or question
    project: the main repository, shared by its worktrees. Where I moved the session is stored separately
    ref_id: the event this one completes, such as the request an answer belongs to

    actor: user | agent | subagent | system
    category: user | read | edit | execute | network | vcs | delegate | memory | other

    kind: session_start | prompt | tool_start | tool_end | tool_error
        | approval_requested | approval_resolved | question_asked | question_answered
        | interrupted | handoff_created | handoff_delivered
        | subagent_start | subagent_stop
        | context_compacted | check_result
        | instructions_loaded | memory_changed | artifact_saved
        | code_changed | turn_end | session_end

Include `host_id` from day one, even though v1 is single-machine.

## Views

Graphical first: a view shows shapes, states and counts, and text waits one click away. Anything unfamiliar explains itself on hover.

Messages are shown as formatted Markdown, or as written if I choose that in Settings. The formatter builds elements itself and never HTML, because messages are untrusted. Only web and mail links can be clicked.

1. **Map (home).** A frame per project, groups inside it, a card per session, and its subagents wired underneath, each with its status. Cards keep their place when their state changes.
2. **Next up.** One item at a time above the map, with a count of the rest. A box at the top left of the map shows the size of the queue and opens all of it in a panel on the left, which replaces the bar while it is open. The box stays in the same place, as the corner of the panel, so the same click closes it. Items are approvals, questions, failures and finished work to review. Critical items come first, then the rest of the current project, then other projects by wait time.
3. **Session.** Opens beside the map on the re-entry card. The timeline has two layouts over the same data and filters:
   - *List*, grouped by turn: my prompt -> stated intent -> actions -> code changes. Runs of reads and searches collapse into one row ("read 14 files").
   - *Line*, along time: me above, the agent in the middle, subagents branching off below, and time spent waiting for me marked.

   From M4, a chat below the card lets me message the session and answer its requests (see Chat through the multiplexer).
4. **Current state.** What the agent is likely working from now (see Agent state).
5. **Archive** and **Trash**, each on its own page (see below).
6. **Changes.** A tab of the session: the functions and types that changed, with the line diff one click away, and the calls and prompts behind each. It shows the net result, since my last review or for the whole session, so what was changed and then changed back is left out.
7. **Is it helping?** and **Settings**, each on its own page. Days before recording started show as unknown, never as zero.

**Arranging.** Sessions sit in projects, optionally inside a group, or in "Unsorted" if they have no project. There are only these two levels.

- **A folder belongs to one project at most, and a project can have several folders.** Here a folder means the repository a session is started in, or the folder itself outside one. A new session joins the project that its folder belongs to.
- For a folder that no project has, a setting decides: the session goes to Unsorted (default), or gets a new project. The setting never moves sessions that are already there.
- Moving a session into a project gives its folder to that project, unless another project still has sessions from it. When the last session from a folder leaves a project, the folder leaves too.
- Unsorted has its own section below Projects in the sidebar. On the map its sessions are cards without a frame. Sessions can be dragged in and out. It holds no groups, so grouping two unsorted sessions makes a project.
- A project is shown as "Project N" until I name it, with its folder's name beside it, or a count if there are several. Hovering over a session shows where it was started, and a project's panel lists every folder inside it. Moving a session never changes the event log; its place is stored separately.
- A project I made or named stays when it is empty, until I delete it.
- Edit mode, or holding Alt/Option, lets me drag: a session onto another to group them, or a session or group into a project. On empty space, a session leaves its project and stays where I dropped it, and a group gets a new project. Or I tick sessions under "New group" in a project. Every move can be undone. Otherwise dragging only moves the map.
- Sessions and groups can be dragged in the sidebar too, with the same results and without edit mode.
- Projects and unsorted sessions are arranged automatically, in rows with the projects first, until I drag one. From then on they stay where I put them, snap to their neighbours' edges and never overlap. "Tidy up" goes back to the automatic arrangement.
- Each session's panel says whether it stays on the map:
  - *Default:* until it is closed or inactive for a day. One that needs me always shows.
  - *Pin:* always. Its card has a small pin. Deleting it by hand still works.
  - *Hide:* not until I prompt it, it finishes or it asks for something. What it already waits for stays in the queue, and it still goes to the Trash after 14 days.

  "Show all" on the map lists all of them. The session I have open is always drawn, and selected. If it would not be there otherwise, its card is dashed and goes when I close it.
- Clicking empty space on the map closes the open panels.
- Panels open, close and change width in one short movement together with the map, unless the system asks for reduced motion.
- Projects and groups can have a description, shown on hover.
- Projects, groups and sessions can each have a tint from a small palette. It only colours backgrounds, so status keeps its borders, icons and labels, and it has no red, orange or yellow, which mean that something needs me.
- Projects, groups and sessions can each be renamed, focused and deleted, from the panel that opens on click. The sidebar lists all three as a tree that folds at every level, and offers the same.
- Switches are counted between my projects, so two folders in one project are not a switch. Unsorted sessions are counted by folder.

### Re-entry card

Every session opens on this card, not on the timeline. It must fit without scrolling:

- **Goal:** my original prompt for the task, in my words
- **My note:** optional one-liner I left when switching away ("check the retry logic next")
- **Since you last reviewed:** functions changed, decisions, failures
- **Needs from you:** the one question or decision, with its risk

The card is the entry point, not the limit. Depth is always one step away:

    card -> timeline -> single event (full command, output, diff) -> raw payload

- Every line on the card links to the exact timeline events behind it, with surrounding context.
- One key toggles card and timeline. The timeline opens at "since you last reviewed", with earlier history above it.
- Going back returns to the same card and scroll position, so digging in never loses my place.

"Last reviewed" is when I last marked the session reviewed or, from M4, replied in its chat, with a message or an answer. Opening it, or dismissing a request, does not count. The agent's last message is cut short on the card and opens in place. Everything comes from the event log and quotes the agent where relevant; no LLM summary in v1.

### Interruptions

| When | What |
|---|---|
| Immediately | critical-risk approvals |
| At my next break | other approvals, questions, failures |
| Never notified, waits in the inbox | finished work, progress |

- Notifications are off until I turn them on, separately for critical approvals and for breaks.
- A break is when I finish the current item, or a timer I set (default 25 minutes). Focusing on one or more projects, groups or sessions holds everything else except critical items. A group and its own project are never both in focus: the one I chose last replaces the other. The map fades what is held, or hides it if I choose that in Settings.
- **Mute all** in the sidebar holds everything, as if I focused on nothing. Critical approvals stay in the queue, and notify me only if that switch is on; otherwise not even the tab's title changes. A break that starts while muted is announced after I unmute. Unmuting brings back my focus, and focusing on something unmutes.
- A soft limit on sessions waiting for my review (default 3). Past it, the inbox suggests clearing reviews before starting more agents. It never blocks.
- Record switches between projects and time from opening a card to acting, locally only, to check the success tests.

### Labels and filters

- **Categories** are assigned automatically by the adapter, one per event. Shell commands are classified by the same parser the risk rules use; unknown commands are `execute`.
- **Labels** are mine: free text, several per event or session, stored in a separate table so the event log stays append-only.
- Filter by category, actor, risk, label, agent, file or function, and time. Filters combine and live in the URL, so a view can be bookmarked.
- User interactions (prompts, approvals, answers, interrupts) are never collapsed. A "my interactions" filter shows only these, as an outline of the session.
- Built-in presets: Needs me, My interactions, Changes only, Risky.

## Intent

Intent is what the agent *said*, never inferred hidden reasoning. Sources, in order: the user prompt, the current plan or task item, the assistant text just before the call, the tool call's own description field. Label it "stated" and link to the source text. If there is none, show "no stated intent".

## Agent state and compaction

On `PostCompact`, Claude Code passes `compact_summary`, the summary that replaces the conversation. Store every one as `context_compacted`.

The Current state view shows, in order:
1. the latest compaction summary, or the first prompt if there has been none
2. instruction files loaded, including those reloaded after compaction
3. what has happened since: prompts, actions, files changed
4. current plan or task item, and the approximate context used if the harness reports it

Also:
- Mark compactions on the timeline and diff consecutive summaries.
- Flag likely losses: constraints from my prompts that have no match in the summary. This is a text heuristic, so label it "possibly dropped".
- A summary can seed a handoff.
- Title the view "Reconstructed state". It is not the exact context window: system prompts, tool definitions and retained messages may be missing. Harnesses that do not expose a summary show items 2 to 4 only.

## Risk

Deterministic rules in a TOML file. No LLM scoring in v1. Every flag shows the rule that fired.

I can change them on a Rules page: set a rule's level, turn it off, or add simple ones of my own (a command, or files). These changes are stored apart from the file and applied on top, so the built-in rules can still improve with updates.

The changes belong to a named **ruleset**. One is in use at a time, for all sessions, and editing the rules edits that one. A new ruleset starts as a copy of the current one. Built-in rules can be deleted from a ruleset, one by one or all at once, and reloading brings them back as they were without touching my own. All of this can be undone.

Agents never hold the rules; the daemon scores each action as it arrives. So a change applies to every running session's next action. Requests still waiting for me are scored again, and one that becomes critical notifies me. Everything else keeps the level it had, because events never change.

| Level | Examples |
|---|---|
| Critical | recursive delete outside the worktree, force push, `curl \| sh`, reading credential files, production deploy or database commands |
| High | writes outside the worktree, dependency or lockfile changes, CI config, deleted tests, new `unsafe` |
| Normal | edits inside the worktree, builds, tests |
| Quiet | reads, searches |

Unparseable shell is High, not Normal. The rules see the command, not what a script does once it runs, so the UI must never say "safe", only "no rule matched".

## Code changes

- Use `sem-core` for entity extraction and diffing. Do not write an AST differ or draw raw ASTs.
- Languages: Rust first; line diff for everything else.
- *Stretch, distant future:* a live diagram of the system, drawn by an LLM, that shows it before and after a session's changes. It adds to the entity diff and does not replace it. Label it as a model's reading of the code, not a fact.
- Rust flags: public signature changed, `unsafe` added, `unwrap`/`expect` added outside tests, test removed or ignored, dependency added.
- Attribution: compare affected files before and after each mutating tool call. An edit tool names its files, so they are read directly; for a shell command, `git status` says what moved. This works the same for every agent.
- If commands overlap in one worktree, or something else changed a file in between, say so instead of guessing. Recommend one worktree per agent.
- If an edit leaves a file that does not parse, show its lines only, until it parses again.

## Memory and artifacts

- **Memory** means instruction and memory files: which were loaded, and a diff when an agent edits one.
- **Artifacts:** save files written to the harness scratch directory or a temp directory, linked to the tool call that made them. New files in the worktree are kept too, and show as changes.
- Both versions of every changed file are stored by content hash. Respect `.gitignore`, with a size cap (5 MB), at most 100 files per call, and retention (30 days). Files that can hold credentials are listed, but their contents are not kept.
- Redact known secret patterns before writing anything to disk, raw payloads included. Data files are mode 0600.

## Archive

A place to keep sessions and context, because harnesses delete old transcripts.

- **What I can add:** what was said in any session, with one button, or a note of my own (pasted text, decisions, context from elsewhere).
- **Save all sessions** is a setting, off by default. When on, each session is saved from then on and updated after every turn.
- **What is saved:** my words, the agent's words, compaction summaries and one line per action. Not tool output or hidden reasoning. Secrets are redacted first.
- The adapter reads the harness's transcript, because the event log misses anything said while the daemon was down.
- One entry per session. Saving again updates it and keeps a title I changed.
- The archive button in a session's panel saves it or takes it out. Taking it out can be undone for 30 days, because it may be the only copy left.
- "Remove from Archive" on an entry's page erases its contents for good. It is not called "Delete", which is for sessions. Automatic saving does not bring either back. The event log is separate and stays.
- An entry links to its session: "Open this session", whether or not the map shows it, or "Restore this session to canvas" while it is in the Trash. Restoring does not leave the page, and does not need the harness's own session, since the map is drawn from the event log.
- If the session itself was deleted, the entry cannot be updated. Once the session is erased from the Trash, the entry is only something to read.
- An entry says whether the harness still has the session, and if so offers the command to resume it.
- Search titles and text, copy or download as Markdown. From M6, an entry can seed a handoff.

## Trash

Deleting a project, group or session hides its sessions. It never touches the harness's own session or a copy in the Archive.

- A trash button appears on hover on the map and in each panel. It asks first, unless I turn that off in Settings. Either way it can be undone.
- One deletion is one entry, and restoring puts everything back where it was. What was recent then shows on the map again for a day.
- A session without activity for 14 days goes to the Trash by itself, whatever state it is in, as an entry of its own, unless it is pinned. Any new activity except closing it brings it back. Restoring or unpinning it starts the 14 days again.
- After 30 days in the Trash the events, raw payloads, names and notes are erased and overwritten, in the database and its write-ahead log.
- Prompting a deleted session brings it back, and its critical approvals always show. A new session in a deleted project's folder starts normally.

## Context handoff

Save what one agent learned and give it to another, across harnesses.

**Approach:** a structured handoff, not a transcript copy. Transcripts are harness-specific, large, and carry dead ends. A handoff is short, editable Markdown:

- goal, and constraints I gave
- decisions made, and approaches that failed
- files and functions changed, key files read
- open items
- repo, branch, commit SHA, and links to the source events

Files, functions, commit and my prompts come straight from the event log. Decisions, failed approaches and open items come from the source agent, which submits a draft through `sb mcp` when I ask it to, or from me. Mark those as agent-written.

**Delivery.** Only the idle-session case needs a terminal adapter:

| Target | Method |
|---|---|
| New session | `SessionStart` hook adds the handoff |
| Running session | added by hook when I send my next prompt, or the agent fetches it through `sb mcp` |
| Idle session, no typing | terminal adapter sends a prompt (herdr, tmux) |
| Anything else | copy to clipboard |

**Rules:**
- I preview and edit every handoff, and choose its recipient. Agents cannot push to each other in v1, and `sb mcp` serves only handoffs addressed to the calling session.
- Treat the contents as untrusted: one agent may have read a malicious page. Deliver it as quoted reference material and never let it change permissions.
- Redact secrets. Warn if the target's commit differs from the handoff's.
- Default budget 2,000 tokens. Claude Code caps hook-added context at 10,000 characters, so enforce that too. Longer material is a file the agent can read.

## Multiple machines

Hooks run where the agent runs, so every machine that runs agents needs `sb` installed. A multiplexer carries terminals between machines; Switchboard carries events. Neither replaces the other.

    laptop:  sb daemon (hub) + web UI  <--SSH--  workstation: sb daemon + herdr/tmux
                                       <--SSH--  VPS:         sb daemon + herdr/tmux

- One daemon is the hub; the others forward events to it. All traffic goes over SSH. Nothing listens on a public port.
- Replies and approvals route back to the daemon on the agent's host, which talks to that host's own multiplexer. The hub never drives a remote multiplexer directly.
- If a host disconnects, show its last state as stale and disable actions on it. Its agents keep running and fall back to their own prompts.
- Until this milestone, view a remote machine by forwarding its UI port over SSH, one tab per machine.

## Approvals

- The harness's permission rules stay in force. Switchboard only relays my decision.
- Show the exact command, working directory, stated intent and matched rules.
- Questions, plans and forms are answered the same way (see Chat through the multiplexer).
- A decision applies to one tool call ID. No bulk approval, no "always allow" in v1.
- On timeout, daemon crash or disconnect, fall back to the harness's own prompt. Never default to allow.
- Critical actions need a second confirmation.

## Milestones

Stop after each one and use it for real work before continuing.

**M0: spike (throwaway code).** Answer these against the installed Claude Code version and record the results in `docs/hooks.md`, with captured payloads as test fixtures:
1. While a `PermissionRequest` hook waits, can I still answer in the terminal? Which answer wins?
2. What happens on hook timeout?
3. In auto-approve and bypass modes, does `PreToolUse` returning `ask` still prompt?
4. Which fields link a tool call to its subagent and turn?
5. Is assistant text before a tool call available from hooks, or only from the transcript?
6. Does the agent reliably use context added by `SessionStart` and `UserPromptSubmit` hooks?
7. How can `sb mcp` tell which session is calling it?
8. Does `PostCompact` fire for both manual and automatic compaction, and does `compact_summary` match what the transcript records?

If (1) or (2) is unsafe or awkward, make v1 read-only and use "jump to terminal" instead of remote approval.

**M1: read-only, one machine, Claude Code.** Shim, daemon, event log, inbox, session timeline, risk rules, current state view with compaction summaries, re-entry card, interruption rules.
*Done when:* after a week of real use both success tests hold, three concurrent sessions display correctly, killing the daemon never disturbs an agent, and shim overhead is under 20 ms p95.

**M2: second harness.** Codex, read-only. It comes early because other people will use this: it proves the event model is not Claude-shaped.
*Done when:* it needed only a new adapter. If the event model had to change, fix the model now.

**M3: semantic changes.** `sem-core`, Rust flags, artifact capture.
*Done when:* I can go from a changed function to the tool call and prompt behind it, and back.

**First public release here,** as an installable package. See Adoption.

**M4: respond.** Answer approvals, questions, plans and forms from the inbox or the session's chat; message a session from its panel, and jump to its pane, through the herdr and tmux adapters (see Chat through the multiplexer).
*Done when:* tests cover timeout, double answer, stale approval, daemon crash and a chat message sent as a permission prompt opens, and none of them results in an allow. Every kind of request in the table can be answered from the chat, or clearly points to the terminal. A chat message reaches the right session once, or I am told that it did not.

**M5: multiple machines.** Hub and forwarding as described above. Hosts spool events while offline and resume by sequence number.
*Done when:* agents on two machines appear in one inbox, I can answer either, and dropping the network loses no events and approves nothing.

**M6: context handoff.** Create, edit, deliver, including across machines.
*Done when:* a Claude Code session's handoff starts a Codex session that continues the task without re-reading everything, with no multiplexer installed.

**M7: desktop app.** Tauri shell around the same UI, for tray status and native notifications. Tauri over Electron: the backend is already Rust and the download is smaller. Trade-off: it uses each OS's own webview, so test the UI on each.

- **Menu bar item:** the number of sessions in focus that need me, or of all sessions when there is no focus. Opening it lists them by project, and clicking one opens that session.
- **Sounds for notifications:** off by default. Settings has two separate switches:
  - *Critical approvals:* play at once from any session, whatever is in focus.
  - *Sessions in focus:* play for their approvals, questions and failures, but wait for a break like other notifications. Without a focus, or while muted, this plays nothing.

  Nothing else makes a sound. Several at once make one sound, and the system's mute and Do Not Disturb are respected.

## Adoption

- Useful within 2 minutes: `sb install` detects harnesses, shows the exact config changes, and asks before writing.
- `sb uninstall` restores the original config exactly, from a copy saved at install.
- Until the first public release, install from source with the Makefile: `make install start`.
- **Installable package (first public release):**
  - One command, `curl -fsSL <release URL>/install.sh | sh`, with no Rust needed. It picks the prebuilt binary for the system, checks its SHA-256, puts `sb` in `~/.local/bin`, then runs `sb install`. Never needs `sudo`.
  - New subcommands `sb service install` and `sb service uninstall` start the daemon at login and restart it after a crash: a launchd agent in `~/Library/LaunchAgents` on macOS, a systemd user unit on Linux. Like `sb install`, they show the file and ask first.
  - `sb uninstall` also removes the service. Updating is the same command again.
  - macOS binaries are signed and notarized. CI builds and publishes them from a git tag.
  - *Done when:* on a clean machine, one command gives a running daemon that survives a reboot, and uninstalling leaves nothing behind except `~/.switchboard`.
- macOS and Linux first. Open source (Apache-2.0 or MIT). No account, no telemetry, everything local.
- Document the adapter interface and ship recorded payload fixtures, so contributors can add a harness without having it installed.
- Version the event schema and the local API from the first release.

## Later

**Tests and formal verification.** Show evidence beside each changed function.
- One `check_result` event for everything (tests, Clippy, Miri, Kani, Verus): tool, command, status, scope, code version (content hash) and who ran it.
- Mark a result stale as soon as the code it covered changes.
- Keep three things distinct: the agent *claimed* it passed, Switchboard *observed* the run, Switchboard *re-ran* it.
- For proofs, show the property in plain language, its assumptions and any bounds, not just a green tick. A proof is only as good as its specification.
- Flag changes to the test, specification or assumption made in the same session as the code it checks.
- Start with observed test runs, then Kani. Reserve the event kind now; build nothing else yet.

**Others:** my own multiplexer, Agent Trace export, conflict warnings when two agents touch the same function, stated-versus-actual drift detection, more languages, a reusable handoff library.

## Instructions for Claude Code

- M0 and M1 are done, and M2 and M3 are built. Do not start the public release or M4 until I have reviewed M3.
- Keep the Status section current.
- Before each milestone, compare at least two approaches briefly and pick the simplest correct one.
- Test adapters by replaying recorded payloads.
- Keep docs lean. Ask before adding a service, a queue or a second database.

## References

- Claude Code hooks: https://code.claude.com/docs/en/hooks
- Codex hooks: https://learn.chatgpt.com/docs/hooks
- herdr socket API: https://herdr.dev/docs/socket-api/
- herdr machines: https://herdr.dev/docs/connecting-machines/
- sem / sem-core: https://github.com/ataraxy-labs/sem
- Agent Trace: https://github.com/cursor/agent-trace