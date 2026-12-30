//! `sb install` and `sb uninstall`: edits the harness's own settings, after showing the change.
use crate::adapter::claude;
use crate::paths::{self, Paths};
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

fn record_path(p: &Paths) -> PathBuf {
    p.0.join("install-record.json")
}

/// The old settings, byte for byte. Kept in the data directory because /tmp is emptied on restart.
fn copy_path(p: &Paths) -> PathBuf {
    p.0.join("claude-settings.before-install.json")
}

fn settings_path() -> Result<PathBuf> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = match dir {
        Some(d) => d,
        None => paths::home().context("HOME is not set")?.join(".claude"),
    };
    let path = dir.join("settings.json");
    // Write through a symlink, as dotfile managers use, rather than replacing it.
    Ok(path.canonicalize().unwrap_or(path))
}

fn is_ours(hook: &Value) -> bool {
    let args = hook["args"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>());
    hook["type"] == "command" && args.as_deref() == Some(&["hook", "claude-code"]) && hook["command"].as_str().is_some_and(|c| c.ends_with("/sb"))
}

fn with_hooks(original: Option<&str>, exe: &str) -> Result<String> {
    let mut v: Value = match original {
        Some(s) if !s.trim().is_empty() => serde_json::from_str(s).context("settings.json is not valid JSON; nothing was changed")?,
        _ => json!({}),
    };
    let hooks = v.as_object_mut().context("settings.json is not an object")?.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().context("\"hooks\" in settings.json is not an object")?;
    for h in claude::HOOKS {
        let groups = hooks.entry(*h).or_insert_with(|| json!([]));
        let groups = groups.as_array_mut().with_context(|| format!("hooks.{h} is not a list"))?;
        // `timeout` is a safety net; the shim normally takes a few milliseconds.
        groups.push(json!({"hooks": [{"type": "command", "command": exe, "args": ["hook", "claude-code"], "timeout": 5}]}));
    }
    Ok(serde_json::to_string_pretty(&v)? + "\n")
}

/// Removes only our entries, for when the file changed after install.
fn without_hooks(current: &str) -> Result<String> {
    let mut v: Value = serde_json::from_str(current).context("settings.json is not valid JSON; nothing was changed")?;
    let mut empty = false;
    if let Some(hooks) = v["hooks"].as_object_mut() {
        for groups in hooks.values_mut().filter_map(Value::as_array_mut) {
            groups.retain_mut(|g| {
                let Some(list) = g["hooks"].as_array_mut() else { return true };
                let before = list.len();
                list.retain(|h| !is_ours(h));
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

pub fn install(p: &Paths, yes: bool) -> Result<()> {
    let path = settings_path()?;
    if !path.parent().is_some_and(Path::exists) {
        bail!("Claude Code was not found ({} does not exist)", path.parent().unwrap_or(&path).display());
    }
    let exe = std::env::current_exe()?.canonicalize()?;
    let exe = exe.to_str().context("the path of sb is not valid UTF-8")?;
    let original = read(&path)?;
    let current = original.as_deref().unwrap_or("");
    if serde_json::from_str::<Value>(current).is_ok_and(|v| {
        v["hooks"].as_object().is_some_and(|h| h.values().filter_map(Value::as_array).flatten().filter_map(|g| g["hooks"].as_array()).flatten().any(is_ours))
    }) {
        println!("Already installed. Run `sb uninstall` first to reinstall.");
        return Ok(());
    }
    let new = with_hooks(original.as_deref(), exe)?;
    println!("Found Claude Code.");
    show_diff(&path, current, &new);
    if exe.contains("/target/") {
        println!("Note: this uses the build at {exe}. If you delete it, the hooks stop working. `cargo install --path .` gives a permanent copy.\n");
    }
    if !confirm("Write these changes?", yes)? {
        println!("Nothing was changed.");
        return Ok(());
    }
    p.create()?;
    // Written first, so there is never an installed state without a way back.
    let copy = copy_path(p);
    match &original {
        Some(text) => paths::write_private(&copy, text.as_bytes())?,
        None => drop(fs::remove_file(&copy)), // a leftover copy must not be mistaken for this install's
    }
    paths::write_private(&record_path(p), &serde_json::to_vec(&Record { settings: path.clone(), existed: original.is_some(), installed: new.clone() })?)?;
    if read(&copy)? != original {
        bail!("could not save a copy of your settings, so nothing was changed");
    }
    if read(&path)? != original {
        bail!("{} changed while waiting for your answer; nothing was changed", path.display());
    }
    write_settings(&path, &new)?;
    if original.is_some() {
        println!("Your old settings are saved in {}. `sb uninstall` puts them back.", copy.display());
    }
    println!("Installed. New Claude Code sessions report to Switchboard while `sb daemon` is running.");
    Ok(())
}

pub fn uninstall(p: &Paths, yes: bool) -> Result<()> {
    let record: Option<Record> = read(&record_path(p))?.and_then(|s| serde_json::from_str(&s).ok());
    let copy = read(&copy_path(p))?;
    let path = record.as_ref().map_or_else(settings_path, |b| Ok(b.settings.clone()))?;
    let Some(current) = read(&path)? else {
        println!("Nothing to do: {} does not exist.", path.display());
        return Ok(());
    };
    // Restore the copy only if it is there and nothing else has edited the settings since.
    let exact = record.as_ref().is_some_and(|r| r.installed == current && r.existed == copy.is_some());
    let new = if exact {
        copy.clone()
    } else {
        println!("{} changed since install, so only Switchboard's entries are removed and your later edits stay.\n", path.display());
        Some(without_hooks(&current)?)
    };
    show_diff(&path, &current, new.as_deref().unwrap_or(""));
    if !confirm("Write these changes?", yes)? {
        println!("Nothing was changed.");
        return Ok(());
    }
    match &new {
        Some(text) => write_settings(&path, text)?,
        None => fs::remove_file(&path)?,
    }
    if read(&path)? != new {
        bail!("{} was not restored; your old settings are still in {}", path.display(), copy_path(p).display());
    }
    let _ = fs::remove_file(record_path(p));
    if exact {
        let _ = fs::remove_file(copy_path(p));
    } else if copy.is_some() {
        println!("The settings from before install are still in {}, in case you want them.", copy_path(p).display());
    }
    println!("Uninstalled. Your recorded data is still in {}.", p.0.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str = "{\n    \"theme\": \"dark\",\n    \"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"say done\"}]}]},\n    \"z\": 1, \"a\": 2\n}";

    #[test]
    fn install_keeps_everything_and_removal_takes_only_ours() {
        let new = with_hooks(Some(MINE), "/x/sb").unwrap();
        let (v, before): (Value, Value) = (serde_json::from_str(&new).unwrap(), serde_json::from_str(MINE).unwrap());
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(v["hooks"].as_object().unwrap().len(), claude::HOOKS.len());
        assert_eq!(serde_json::from_str::<Value>(&without_hooks(&new).unwrap()).unwrap(), before);
        assert!(!new.contains("onFailure"), "a daemon failure must never deny a call");
    }

    #[test]
    fn bad_json_is_refused() {
        assert!(with_hooks(Some("{ // comment\n}"), "/x/sb").is_err());
    }
}
