# Switchboard

Tells you which of your coding agents needs you, and gets you back up to speed when you switch to it.

It records what Claude Code reports through its hooks and shows it in a local web page. This version is read-only: you still answer your agents in the terminal.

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

- **Map:** a frame per project, a card per session, and its subagents wired underneath. Colour, icon and label show who is working and who is stuck.
- **Next up:** the one thing to deal with now, above the map. Critical approvals come first, then the current project (the last one you opened), then the rest by waiting time.
- **Session panel:** click a card to see what it needs and what changed since you last looked. "Last looked" moves when you leave the session.
  - **Timeline:** every prompt, stated reason and action, down to the raw payload. Show it as a list, or as a line along time where subagents branch off and orange marks time spent waiting for you.
  - **State:** what the agent is probably working from, including compaction summaries and instructions they may have dropped.
- **Archive:** saved conversations and your own notes, searchable. Copy one as Markdown to give another agent the context.
- **Is it helping?** How often you switch projects, and how long you take to act.
- **Settings:** notifications, breaks, and saving every conversation automatically (off by default).

Hover over anything unfamiliar for an explanation. Projects are called "Project 1", "Project 2" and so on until you rename them with the pencil in the sidebar.

Keys: `Enter` open, `n` next item, `d` dismiss or mark reviewed, `t` timeline, `Esc` back, `0` fit the map. Drag or scroll to move, and hold `Cmd` or `Ctrl` while scrolling to zoom.

**Interruptions:** notifications for critical approvals start off. Turn them on in Settings; they need a Switchboard tab open. Everything else waits for a break: when you finish an item, or every 25 minutes.

## Good to know

- **If the daemon is stopped,** your agents carry on as normal, but what happens meanwhile is not recorded.
- **Risk flags are advice.** They see the command, not what a script does when it runs. To change them, copy `rules/default.toml` to `~/.switchboard/rules.toml` and restart the daemon.
- **Terminal answers are inferred.** No hook reports them, so an approved command shows as waiting until it finishes. Use "Dismiss" if a request is no longer on screen.
- **File changes** come from the agent's edit tools. Changes made by shell commands are not listed yet.
- **The Archive** saves words and a list of actions, not tool output. It reads the agent's own transcript, so save a conversation before the agent deletes it. Deleting an entry does not erase the session's timeline.
- **Your data** stays in `~/.switchboard`, readable only by you. Known secret formats are removed before saving, which cannot catch every secret. Nothing is deleted automatically.
- Works with Claude Code on macOS. Linux is untested.

## Development

Debug builds read the UI from `src/ui/` on each request, so you can edit it and reload.

    make test       # linter and all tests
    cargo test --release --test e2e overhead -- --ignored --nocapture    # hook overhead, limit 20 ms at p95

`src/adapter/` holds one module per agent, tested by replaying the recordings in `tests/fixtures/`. `docs/hooks.md` lists what Claude Code's hooks do and do not guarantee. `SPEC.md` has the design and the progress so far.
