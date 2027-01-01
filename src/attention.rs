//! When something may interrupt. Critical approvals always do; the rest wait for a break.
use crate::store::Store;
use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Attention {
    /// Start of the current stretch of work.
    pub working_since: i64,
    /// The user finished the item they were on.
    pub finished_item: bool,
    pub break_minutes: i64,
    pub on_break: bool,
    pub notify_critical: bool,
    pub notify_breaks: bool,
}

fn number(store: &Store, key: &str) -> Result<Option<i64>> {
    Ok(store.setting(key)?.and_then(|v| v.parse().ok()))
}

pub fn load(store: &Store, now: i64) -> Result<Attention> {
    let working_since = match number(store, "working_since")? {
        Some(t) => t,
        None => {
            store.set("working_since", &now.to_string())?;
            now
        }
    };
    let break_minutes = number(store, "break_minutes")?.unwrap_or(25);
    let finished_item = number(store, "finished_item")? == Some(1);
    Ok(Attention {
        working_since,
        finished_item,
        break_minutes,
        on_break: finished_item || now - working_since >= break_minutes * 60_000,
        notify_critical: number(store, "notify_critical")? == Some(1),
        notify_breaks: number(store, "notify_breaks")? == Some(1),
    })
}

/// Nothing may interrupt, except critical approvals if their notifications are on.
pub fn muted(store: &Store) -> Result<bool> {
    Ok(number(store, "muted")? == Some(1))
}

/// The user opened a session. Ends a break and makes its project the current one.
pub fn opened(store: &Store, session: &str, project: Option<&str>, now: i64) -> Result<()> {
    if load(store, now)?.on_break {
        store.set("working_since", &now.to_string())?;
        store.set("finished_item", "0")?;
        store.set("break_announced", "0")?;
    }
    store.set("current_session", session)?;
    store.exec("INSERT INTO opens (session_id, project, ts) VALUES (?, ?, ?)", &[&session, &project, &now])?;
    Ok(())
}

/// The user answered, prompted or cleared something in a session.
pub fn acted(store: &Store, session: &str, now: i64) -> Result<()> {
    if store.setting("current_session")?.as_deref() == Some(session) {
        store.set("finished_item", "1")?;
    }
    store.exec(
        "UPDATE opens SET acted_ts = ?2 WHERE acted_ts IS NULL AND ts > ?2 - 3600000
         AND id = (SELECT MAX(id) FROM opens WHERE session_id = ?1)",
        &[&session, &now],
    )?;
    Ok(())
}

/// True once per break, when it begins and something is waiting for it. While muted it waits until that ends.
pub fn announce_break(store: &Store, waiting: usize, now: i64) -> Result<bool> {
    let due = waiting > 0 && !muted(store)? && load(store, now)?.on_break && number(store, "break_announced")? != Some(1);
    if due {
        store.set("break_announced", "1")?;
    }
    Ok(due)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MIN: i64 = 60_000;

    #[test]
    fn breaks_come_from_the_timer_or_a_finished_item() {
        let s = Store::memory();
        assert!(!load(&s, 0).unwrap().on_break);
        assert!(!announce_break(&s, 2, 24 * MIN).unwrap());
        assert!(!announce_break(&s, 0, 26 * MIN).unwrap(), "nothing is waiting");
        assert!(announce_break(&s, 2, 26 * MIN).unwrap());
        assert!(!announce_break(&s, 3, 27 * MIN).unwrap(), "only once per break");

        opened(&s, "a", Some("/p"), 30 * MIN).unwrap();
        assert!(!load(&s, 31 * MIN).unwrap().on_break, "opening an item starts a new stretch");
        acted(&s, "b", 32 * MIN).unwrap();
        assert!(!load(&s, 32 * MIN).unwrap().on_break, "another session does not count");
        acted(&s, "a", 33 * MIN).unwrap();
        assert!(announce_break(&s, 1, 33 * MIN).unwrap());
    }

    #[test]
    fn a_break_is_not_announced_while_muted() {
        let s = Store::memory();
        load(&s, 0).unwrap();
        s.set("muted", "1").unwrap();
        assert!(!announce_break(&s, 2, 26 * MIN).unwrap());
        s.set("muted", "0").unwrap();
        assert!(announce_break(&s, 2, 27 * MIN).unwrap());
    }

    #[test]
    fn notifications_start_off() {
        let a = load(&Store::memory(), 0).unwrap();
        assert!(!a.notify_critical && !a.notify_breaks);
    }
}
