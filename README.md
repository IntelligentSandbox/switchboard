# Switchboard

Tells you which of your coding agents needs you, and gets you back up to speed when you switch to it.

It records what Claude Code reports through its hooks and shows it in a local web page. This version is read-only: you still answer your agents in the terminal.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/map-dark.png">
  <img src="docs/images/map.png" alt="The map: four projects with a card per session, and the most urgent request in a bar above them">
</picture>

## Quickstart

You need macOS, [Claude Code](https://code.claude.com) and [Rust](https://rustup.rs) 1.89 or newer.

    make install    # builds sb, shows the exact change to ~/.claude/settings.json, then asks
    make start      # runs the daemon in the background and prints the address to open

Start a new Claude Code session and it appears on the map. Sessions that were already open do not.

| Command | What it does |
|---|---|
| `make status` | Says whether the daemon is running and prints the address again |
| `make stop` | Stops the daemon |
| `make install restart` | Updates after you pull a new version |
| `make uninstall` | Restores your Claude Code settings and removes `sb`. Your data stays in `~/.switchboard` |

The daemon does not start by itself after a reboot yet, so run `make start` again.

<details><summary>Without make</summary>

    cargo install --path . --locked
    sb install
    sb daemon       # stays in the foreground; Ctrl-C stops it

`sb url` prints the address, and `sb uninstall` restores your settings.
</details>

**Your settings are backed up.** `sb install` saves a copy in `~/.switchboard/claude-settings.before-install.json`, and `sb uninstall` puts it back. If you edited the settings in between, uninstall removes only Switchboard's hooks and keeps the copy.

## What you see

- **Map:** a frame per project, optional groups inside it, a card per session, and its subagents wired underneath. Colour, icon and label show who is working and who is stuck.
- **Next up:** the one thing to deal with now, above the map. Critical approvals come first, then the current project (the last one you opened), then the rest by waiting time.
- **Session panel:** click a card to see what it needs and what changed since you last reviewed it, meaning since you last pressed **Mark reviewed**. Just looking does not count.
  - **Timeline:** every prompt, stated reason and action, down to the raw payload. Show it as a list, or as a line along time where subagents branch off and orange marks time spent waiting for you.
  - **State:** what the agent is probably working from, including compaction summaries and instructions they may have dropped.
- **Sidebar:** the same projects, groups and sessions as a list. The arrows fold each level.
- **Archive:** saved sessions and your own notes, searchable. Copy one as Markdown to give another agent the context.
- **Is it helping?** How often you switch projects, and how long you take to act.
- **Settings:** notifications, breaks, whether focus fades or hides everything else, and saving every session automatically (off by default).

Hover over anything unfamiliar for an explanation.

| A session: what it needs, and what changed | Its timeline, with subagents branching off |
|---|---|
| ![A session's panel showing a critical approval](docs/images/session.png) | ![A session's timeline drawn as a line](docs/images/timeline.png) |

**Arranging:** each folder starts as its own project. To change that, press **New group** in a project's panel (or `+` beside it in the sidebar) and tick the sessions. Or drag. In the sidebar you can drag at any time; on the map, press **Edit** first or hold `Option` (`Alt`).

| Drag | Onto | Result |
|---|---|---|
| a session | another session | the two become a group |
| a session | a group | it joins the group |
| a session or group | a project | it moves there |
| a session or group | empty space on the map | a new project |
| a project (map only) | anywhere on the map | it stays there, lined up with its neighbours; any it would cover move down |

**Tidy up**, beside the zoom buttons, puts moved projects back into neat rows. Every move can be undone. Click a project, group or session to rename it or to focus on it. Focus holds everything else back, except critical approvals.

Keys: `Enter` open, `n` next item, `d` dismiss or mark reviewed, `t` timeline, `Esc` back, `0` fit the map, `e` edit the map. Drag or scroll to move, and hold `Cmd` or `Ctrl` while scrolling to zoom.

**Interruptions:** notifications for critical approvals start off. Turn them on in Settings; they need a Switchboard tab open. Everything else waits for a break: when you finish an item, or every 25 minutes.

## Good to know

- **If the daemon is stopped,** your agents carry on as normal, but what happens meanwhile is not recorded.
- **Risk flags are advice.** They see the command, not what a script does when it runs. To change them, copy `rules/default.toml` to `~/.switchboard/rules.toml` and restart the daemon.
- **Terminal answers are inferred.** No hook reports them, so an approved command shows as waiting until it finishes. Use "Dismiss" if a request is no longer on screen.
- **File changes** come from the agent's edit tools. Changes made by shell commands are not listed yet.
- **The Archive** saves words and a list of actions, not tool output. It reads the agent's own transcript, so save a session before the agent deletes it. Deleting an entry does not erase the session's timeline.
- **Your data** stays in `~/.switchboard`, readable only by you. Known secret formats are removed before saving, which cannot catch every secret. Nothing is deleted automatically.
- Works with Claude Code on macOS. Linux is untested.

## Development

Debug builds read the UI from `src/ui/` on each request, so you can edit it and reload.

    make test       # linter and all tests
    cargo test --release --test e2e overhead -- --ignored --nocapture    # hook overhead, limit 20 ms at p95

`src/adapter/` holds one module per agent, tested by replaying the recordings in `tests/fixtures/`. `docs/hooks.md` lists what Claude Code's hooks do and do not guarantee. `SPEC.md` has the design and the progress so far.
