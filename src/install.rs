//! `sb install` and `sb uninstall`: edits each harness's own settings, after showing the change.
use crate::adapter::{claude, codex};
use crate::paths::{self, Paths};
use crate::shim;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{IsTerminal, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// What uninstall needs to know. The old settings themselves are a separate plain copy, so they
/// can also be restored by hand.
#[derive(Serialize, Deserialize)]
struct Record {
    settings: PathBuf,
    /// False if there was no settings file before install.
    existed: bool,
    installed: String,
}

/// A harness whose hooks live in a JSON file.
struct Target {
    id: &'static str,
    name: &'static str,
    hooks: &'static [&'static str],
    /// The folder with its settings: a variable that names it, and where it is otherwise.
    dir: (&'static str, &'static str),
    file: &'static str,
    record: &'static str,
    /// The old settings, byte for byte. Kept in the data directory because /tmp is emptied on restart.
    copy: &'static str,
    next: &'static str,
}

const TARGETS: [Target; 2] = [
    Target {
        id: "claude-code",
        name: "Claude Code",
        hooks: claude::HOOKS,
        dir: ("CLAUDE_CONFIG_DIR", ".claude"),
        file: "settings.json",
        record: "install-record.json",
        copy: "claude-settings.before-install.json",
        next: "",
    },
    Target {
        id: "codex",
        name: "Codex",
        hooks: codex::HOOKS,
        dir: ("CODEX_HOME", ".codex"),
        file: "hooks.json",
        record: "install-record.codex.json",
        copy: "codex-hooks.before-install.json",
        next: "Codex asks about new hooks the next time you start it. Until you trust them there, they do not run.",
    },
];

impl Target {
    fn settings(&self) -> Result<PathBuf> {
        let dir = match std::env::var_os(self.dir.0).filter(|v| !v.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => paths::home().context("HOME is not set")?.join(self.dir.1),
        };
        let path = dir.join(self.file);
        // Write through a symlink, as dotfile managers use, rather than replacing it.
        Ok(path.canonicalize().unwrap_or(path))
    }

    fn entry(&self, hook: &str, exe: &str) -> Value {
        // `timeout` is a safety net; the shim normally takes a few milliseconds. The hook of a request waits for my
        // answer, while the terminal's own prompt stays usable. If the time runs out, only that prompt is left.
        let secs = if hook == "PermissionRequest" { shim::ANSWER_TIMEOUT.as_secs() } else { 5 };
        match self.id {
            // Codex only takes a command line, and allows at most 3 seconds when a session ends.
            "codex" => json!({"type": "command", "command": format!("'{}' hook codex", exe.replace('\'', r"'\''")), "timeout": 3}),
            id => json!({"type": "command", "command": exe, "args": ["hook", id], "timeout": secs}),
        }
    }

    fn is_ours(&self, hook: &Value) -> bool {
        let command = hook["command"].as_str().unwrap_or_default();
        let args = hook["args"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>());
        hook["type"] == "command"
            && match self.id {
                "codex" => command.ends_with("/sb' hook codex"),
                id => args.as_deref() == Some(&["hook", id]) && command.ends_with("/sb"),
            }
    }

    fn installed(&self, settings: &str) -> bool {
        serde_json::from_str::<Value>(settings).is_ok_and(|v| {
            let groups = v["hooks"].as_object().into_iter().flat_map(|h| h.values()).filter_map(Value::as_array).flatten();
            groups.filter_map(|g| g["hooks"].as_array()).flatten().any(|h| self.is_ours(h))
        })
    }

    /// The settings as they would be without our hooks: the copy, or if they were edited since, what is left of them.
    fn before_install(&self, p: &Paths, current: &str) -> Result<Option<String>> {
        let record: Option<Record> = read(&p.0.join(self.record))?.and_then(|s| serde_json::from_str(&s).ok());
        match record {
            Some(r) if r.installed == current => {
                let copy = read(&p.0.join(self.copy))?;
                if r.existed == copy.is_some() { Ok(copy) } else { Ok(Some(self.without_hooks(current)?)) }
            }
            _ => Ok(Some(self.without_hooks(current)?)),
        }
    }

    fn with_hooks(&self, original: Option<&str>, exe: &str) -> Result<String> {
        let file = self.file;
        let mut v: Value = match original {
            Some(s) if !s.trim().is_empty() => serde_json::from_str(s).with_context(|| format!("{file} is not valid JSON; nothing was changed"))?,
            _ => json!({}),
        };
        let hooks = v.as_object_mut().with_context(|| format!("{file} is not an object"))?.entry("hooks").or_insert_with(|| json!({}));
        let hooks = hooks.as_object_mut().with_context(|| format!("\"hooks\" in {file} is not an object"))?;
        for h in self.hooks {
            let groups = hooks.entry(*h).or_insert_with(|| json!([]));
            let groups = groups.as_array_mut().with_context(|| format!("hooks.{h} is not a list"))?;
            groups.push(json!({"hooks": [self.entry(h, exe)]}));
        }
        Ok(serde_json::to_string_pretty(&v)? + "\n")
    }

    /// Removes only our entries, for when the file changed after install.
    fn without_hooks(&self, current: &str) -> Result<String> {
        let mut v: Value = serde_json::from_str(current).with_context(|| format!("{} is not valid JSON; nothing was changed", self.file))?;
        let mut empty = false;
        if let Some(hooks) = v["hooks"].as_object_mut() {
            for groups in hooks.values_mut().filter_map(Value::as_array_mut) {
                groups.retain_mut(|g| {
                    let Some(list) = g["hooks"].as_array_mut() else { return true };
                    let before = list.len();
                    list.retain(|h| !self.is_ours(h));
                    before == list.len() || !list.is_empty()
                });
            }
            hooks.retain(|_, g| g.as_array().is_none_or(|a| !a.is_empty()));
            empty = hooks.is_empty();
        }
        if empty {
            v.as_object_mut().map(|o| o.shift_remove("hooks"));
        }
        Ok(serde_json::to_string_pretty(&v)? + "\n")
    }
}

fn same(a: &str, b: &str) -> bool {
    let read = |s| serde_json::from_str::<Value>(s).ok();
    read(a).is_some() && read(a) == read(b)
}

fn show_diff(path: &Path, old: &str, new: &str) {
    println!("Changes to {}:\n", path.display());
    print!("{}", similar::TextDiff::from_lines(old, new).unified_diff().context_radius(2));
    println!();
}

fn confirm(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        bail!("not a terminal, so nothing was changed. Run it in a terminal, or pass --yes");
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(matches!(s.trim(), "y" | "Y" | "yes"))
}

fn write_settings(path: &Path, text: &str) -> Result<()> {
    let mode = fs::metadata(path).map_or(0o600, |m| m.permissions().mode() & 0o777);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    paths::write_atomic(path, text.as_bytes(), mode)
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| path.display().to_string()),
    }
}

/// Does the same for every harness. One that fails does not stop the others.
fn each(targets: Vec<&Target>, work: impl Fn(&Target) -> Result<()>) -> Result<()> {
    let mut failed = None;
    for t in targets {
        if let Err(e) = work(t) {
            eprintln!("{}: {e:#}\n", t.name);
            failed = Some(t.name);
        }
    }
    failed.map_or(Ok(()), |name| bail!("{name} was not changed"))
}

pub fn install(p: &Paths, yes: bool) -> Result<()> {
    let found: Vec<&Target> = TARGETS.iter().filter(|t| t.settings().is_ok_and(|s| s.parent().is_some_and(Path::exists))).collect();
    if found.is_empty() {
        bail!("no agent was found: neither ~/.claude (Claude Code) nor ~/.codex (Codex) exists");
    }
    let exe = std::env::current_exe()?.canonicalize()?;
    let exe = exe.to_str().context("the path of sb is not valid UTF-8")?;
    each(found, |t| install_one(t, p, exe, yes))
}

fn install_one(t: &Target, p: &Paths, exe: &str, yes: bool) -> Result<()> {
    let path = t.settings()?;
    let now = read(&path)?;
    let current = now.as_deref().unwrap_or("");
    let original = if t.installed(current) { t.before_install(p, current)? } else { now.clone() };
    let new = t.with_hooks(original.as_deref(), exe)?;
    if same(current, &new) {
        println!("{}: already installed.\n", t.name);
        return Ok(());
    }
    println!("{} {}.", if t.installed(current) { "The hooks have changed since you installed them for" } else { "Found" }, t.name);
    show_diff(&path, current, &new);
    if exe.contains("/target/") {
        println!("Note: this uses the build at {exe}. If you delete it, the hooks stop working. `cargo install --path .` gives a permanent copy.\n");
    }
    if !confirm("Write these changes?", yes)? {
        println!("Nothing was changed for {}.\n", t.name);
        return Ok(());
    }
    p.create()?;
    // Written first, so there is never an installed state without a way back.
    let copy = p.0.join(t.copy);
    match &original {
        Some(text) => paths::write_private(&copy, text.as_bytes())?,
        None => drop(fs::remove_file(&copy)), // a leftover copy must not be mistaken for this install's
    }
    let record = Record { settings: path.clone(), existed: original.is_some(), installed: new.clone() };
    paths::write_private(&p.0.join(t.record), &serde_json::to_vec(&record)?)?;
    if read(&copy)? != original {
        bail!("could not save a copy of your settings, so nothing was changed");
    }
    if read(&path)? != now {
        bail!("{} changed while waiting for your answer; nothing was changed", path.display());
    }
    write_settings(&path, &new)?;
    if original.is_some() {
        println!("Your old settings are saved in {}. `sb uninstall` puts them back.", copy.display());
    }
    println!("Installed. New {} sessions report to Switchboard while `sb daemon` is running.", t.name);
    if !t.next.is_empty() {
        println!("{}", t.next);
    }
    println!();
    Ok(())
}

pub fn uninstall(p: &Paths, yes: bool) -> Result<()> {
    let there = |t: &&Target| p.0.join(t.record).exists() || t.settings().is_ok_and(|s| read(&s).ok().flatten().is_some_and(|text| t.installed(&text)));
    let found: Vec<&Target> = TARGETS.iter().filter(there).collect();
    if found.is_empty() {
        println!("Nothing to do: the hooks are not installed.");
        return Ok(());
    }
    each(found, |t| uninstall_one(t, p, yes))?;
    println!("Your recorded data is still in {}.", p.0.display());
    Ok(())
}

fn uninstall_one(t: &Target, p: &Paths, yes: bool) -> Result<()> {
    let (record_path, copy_path) = (p.0.join(t.record), p.0.join(t.copy));
    let record: Option<Record> = read(&record_path)?.and_then(|s| serde_json::from_str(&s).ok());
    let copy = read(&copy_path)?;
    let path = record.as_ref().map_or_else(|| t.settings(), |b| Ok(b.settings.clone()))?;
    let Some(current) = read(&path)? else {
        println!("{}: nothing to do, {} does not exist.\n", t.name, path.display());
        return Ok(());
    };
    // Restore the copy only if it is there and nothing else has edited the settings since.
    let exact = record.as_ref().is_some_and(|r| r.installed == current && r.existed == copy.is_some());
    let new = if exact {
        copy.clone()
    } else {
        println!("{} changed since install, so only Switchboard's entries are removed and your later edits stay.\n", path.display());
        Some(t.without_hooks(&current)?)
    };
    show_diff(&path, &current, new.as_deref().unwrap_or(""));
    if !confirm("Write these changes?", yes)? {
        println!("Nothing was changed for {}.\n", t.name);
        return Ok(());
    }
    match &new {
        Some(text) => write_settings(&path, text)?,
        None => fs::remove_file(&path)?,
    }
    if read(&path)? != new {
        bail!("{} was not restored; your old settings are still in {}", path.display(), copy_path.display());
    }
    let _ = fs::remove_file(record_path);
    if exact {
        let _ = fs::remove_file(copy_path);
    } else if copy.is_some() {
        println!("The settings from before install are still in {}, in case you want them.", copy_path.display());
    }
    println!("Uninstalled from {}.\n", t.name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str = "{\n    \"theme\": \"dark\",\n    \"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"say done\"}]}]},\n    \"z\": 1, \"a\": 2\n}";

    #[test]
    fn install_keeps_everything_and_removal_takes_only_ours() {
        for t in &TARGETS {
            let new = t.with_hooks(Some(MINE), "/it's here/sb").unwrap();
            let (v, before): (Value, Value) = (serde_json::from_str(&new).unwrap(), serde_json::from_str(MINE).unwrap());
            assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
            assert_eq!(v["hooks"].as_object().unwrap().len(), t.hooks.len());
            assert!(t.installed(&new) && !t.installed(MINE));
            assert_eq!(serde_json::from_str::<Value>(&t.without_hooks(&new).unwrap()).unwrap(), before);
            assert!(!new.contains("onFailure"), "a daemon failure must never deny a call");
        }
    }

    #[test]
    fn codex_gets_one_quoted_command_line() {
        assert_eq!(TARGETS[1].entry("Stop", "/it's here/sb")["command"], r"'/it'\''s here/sb' hook codex");
    }

    #[test]
    fn bad_json_is_refused() {
        assert!(TARGETS[0].with_hooks(Some("{ // comment\n}"), "/x/sb").is_err());
    }
}
