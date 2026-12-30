//! How the user has arranged and named sessions: each is in a project, and optionally in a group inside it.
//! Until it is moved, a session belongs to the project of its folder.
use crate::store::Store;
use anyhow::{Result, bail};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize)]
pub struct Place {
    pub project: Option<i64>,
    pub group: Option<i64>,
}

/// Anything that can be named, focused or moved. Written as "project:1", "group:2" or "session:abc".
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Project(i64),
    Group(i64),
    Session(String),
}

impl Key {
    pub fn parse(s: &str) -> Option<Key> {
        let (kind, id) = s.split_once(':')?;
        match kind {
            "project" => id.parse().ok().map(Key::Project),
            "group" => id.parse().ok().map(Key::Group),
            "session" => Some(Key::Session(id.to_owned())),
            _ => None,
        }
    }

    pub fn holds(&self, session: &str, place: Place) -> bool {
        match self {
            Key::Project(p) => place.project == Some(*p),
            Key::Group(g) => place.group == Some(*g),
            Key::Session(s) => s == session,
        }
    }
}

pub struct Layout {
    folders: HashMap<String, i64>,
    groups: HashMap<i64, i64>,
    /// Sessions the user has moved.
    moved: HashMap<String, Place>,
    trashed: HashSet<String>,
}

impl Layout {
    pub fn load(store: &Store) -> Result<Self> {
        let mut q = store.db.prepare_cached("SELECT path, id FROM projects WHERE path IS NOT NULL")?;
        let folders = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let mut q = store.db.prepare_cached("SELECT id, project FROM session_groups")?;
        let groups = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let mut q = store.db.prepare_cached("SELECT session_id, project, group_id FROM sessions WHERE project IS NOT NULL OR group_id IS NOT NULL")?;
        let moved = q.query_map([], |r| Ok((r.get(0)?, Place { project: r.get(1)?, group: r.get(2)? })))?.collect::<rusqlite::Result<_>>()?;
        let mut q = store.db.prepare_cached("SELECT session_id FROM sessions WHERE trash_id IS NOT NULL")?;
        let trashed = q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(Layout { folders, groups, moved, trashed })
    }

    /// `folder` is the project path the events were recorded with.
    pub fn place(&self, session: &str, folder: Option<&str>) -> Place {
        let own = self.moved.get(session).copied().unwrap_or_default();
        match own.group {
            Some(g) => Place { project: self.groups.get(&g).copied(), group: Some(g) },
            None => Place { project: own.project.or_else(|| self.folders.get(folder?).copied()), group: None },
        }
    }

    pub fn trashed(&self, session: &str) -> bool {
        self.trashed.contains(session)
    }

    /// Where a session is now, going by the folder it was last seen in.
    pub fn of(&self, store: &Store, session: &str) -> Result<Place> {
        let mut q = store.db.prepare_cached("SELECT project FROM events WHERE session_id = ? ORDER BY ts DESC, id DESC LIMIT 1")?;
        let folder: Option<String> = q.query_row([session], |r| r.get(0)).optional()?.flatten();
        Ok(self.place(session, folder.as_deref()))
    }
}

/// Every session with events, the deleted ones included.
pub fn all_sessions(store: &Store) -> Result<Vec<String>> {
    let mut q = store.db.prepare_cached("SELECT DISTINCT session_id FROM events")?;
    Ok(q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// The sessions in a project or group, or the session itself. Not those in the trash.
pub fn members(store: &Store, key: &Key) -> Result<Vec<String>> {
    let layout = Layout::load(store)?;
    let mut out = vec![];
    for s in all_sessions(store)? {
        if !layout.trashed(&s) && key.holds(&s, layout.of(store, &s)?) {
            out.push(s);
        }
    }
    Ok(out)
}

/// How many sessions something has, and how many of them were started in each folder.
type Inside = (usize, BTreeMap<String, usize>);

fn started_in(store: &Store) -> Result<HashMap<String, Inside>> {
    let layout = Layout::load(store)?;
    let mut out: HashMap<String, Inside> = HashMap::new();
    for s in all_sessions(store)?.iter().filter(|s| !layout.trashed(s)) {
        let (at, dir) = (layout.of(store, s)?, crate::views::start_dir(store, s)?);
        for key in [at.project.map(|p| format!("project:{p}")), at.group.map(|g| format!("group:{g}"))].into_iter().flatten() {
            let (n, dirs) = out.entry(key).or_default();
            *n += 1;
            if let Some(d) = &dir {
                *dirs.entry(d.clone()).or_default() += 1;
            }
        }
    }
    Ok(out)
}

/// Projects and groups with the user's names for them, or a number.
pub fn names(store: &Store) -> Result<Value> {
    let mut q = store.db.prepare_cached("SELECT id, COALESCE(name, 'Project ' || id), name IS NOT NULL, x, y, description, kept, color FROM projects ORDER BY id")?;
    let inside = started_in(store)?;
    let more = |key: String, description: Option<String>| {
        let (sessions, dirs) = inside.get(&key).cloned().unwrap_or_default();
        let folders: Vec<Value> = dirs.into_iter().map(|(path, n)| json!({"path": path, "sessions": n})).collect();
        json!({"key": key, "description": description, "sessions": sessions, "folders": folders})
    };
    let with = |mut v: Value, rest: Value| {
        v.as_object_mut().expect("an object").extend(rest.as_object().cloned().unwrap_or_default());
        v
    };
    let projects = q.query_map([], |r| {
        let at = r.get::<_, Option<f64>>(3)?.zip(r.get::<_, Option<f64>>(4)?);
        let key = format!("project:{}", r.get::<_, i64>(0)?);
        Ok(with(json!({"at": at, "color": r.get::<_, Option<String>>(7)?, "kept": r.get::<_, bool>(6)?, "name": r.get::<_, String>(1)?, "renamed": r.get::<_, bool>(2)?}), more(key, r.get(5)?)))
    })?;
    let mut q = store.db.prepare_cached("SELECT id, project, COALESCE(name, 'Group ' || id), name IS NOT NULL, description, color FROM session_groups ORDER BY id")?;
    let groups = q.query_map([], |r| {
        let key = format!("group:{}", r.get::<_, i64>(0)?);
        Ok(with(json!({"project": r.get::<_, i64>(1)?, "color": r.get::<_, Option<String>>(5)?, "name": r.get::<_, String>(2)?, "renamed": r.get::<_, bool>(3)?}), more(key, r.get(4)?)))
    })?;
    Ok(json!({"projects": projects.collect::<rusqlite::Result<Vec<_>>>()?, "groups": groups.collect::<rusqlite::Result<Vec<_>>>()?}))
}

/// An empty name goes back to the default. False if there is no such thing.
pub fn rename(store: &Store, key: &Key, name: &str) -> Result<bool> {
    let name: String = crate::redact::text(name.trim()).chars().take(60).collect();
    let name = Some(name).filter(|n| !n.is_empty());
    let changed = match key {
        Key::Project(id) => store.exec("UPDATE projects SET name = ? WHERE id = ?", &[&name, id])?,
        Key::Group(id) => store.exec("UPDATE session_groups SET name = ? WHERE id = ?", &[&name, id])?,
        Key::Session(s) if known(store, s)? => {
            store.set_session(s, "name", name)?;
            1
        }
        Key::Session(_) => 0,
    };
    Ok(changed > 0)
}

/// A project's or group's description. Empty removes it. False if there is no such thing.
pub fn describe(store: &Store, key: &Key, text: &str) -> Result<bool> {
    let text: String = crate::redact::text(text.trim()).chars().take(300).collect();
    let text = Some(text).filter(|t| !t.is_empty());
    Ok(match key {
        Key::Project(id) => store.exec("UPDATE projects SET description = ? WHERE id = ?", &[&text, id])?,
        Key::Group(id) => store.exec("UPDATE session_groups SET description = ? WHERE id = ?", &[&text, id])?,
        Key::Session(_) => 0,
    } > 0)
}

/// The tints to choose from. Red, orange and yellow are left out, because they mean that something needs the user.
const COLORS: [&str; 6] = ["blue", "teal", "green", "purple", "pink", "gray"];

/// Tints a project, group or session. Empty removes the tint. False if there is no such thing or colour.
pub fn color(store: &Store, key: &Key, color: &str) -> Result<bool> {
    let color = Some(color).filter(|c| !c.is_empty());
    if color.is_some_and(|c| !COLORS.contains(&c)) {
        return Ok(false);
    }
    Ok(match key {
        Key::Project(id) => store.exec("UPDATE projects SET color = ? WHERE id = ?", &[&color, id])?,
        Key::Group(id) => store.exec("UPDATE session_groups SET color = ? WHERE id = ?", &[&color, id])?,
        Key::Session(s) if known(store, s)? => {
            store.set_session(s, "color", color)?;
            1
        }
        Key::Session(_) => 0,
    } > 0)
}

pub fn known(store: &Store, session: &str) -> Result<bool> {
    Ok(store.db.prepare_cached("SELECT 1 FROM events WHERE session_id = ? LIMIT 1")?.exists([session])?)
}

/// What a move replaced, so it can be put back.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Undo {
    /// (session, its own project, its group)
    sessions: Vec<(String, Option<i64>, Option<i64>)>,
    /// (group, project)
    groups: Vec<(i64, i64)>,
}

#[derive(Debug, Serialize)]
pub struct Moved {
    /// The project or group that things are now in.
    pub into: String,
    pub undo: Undo,
}

/// Moves a session or a group. `to` is a key, "new" for a new project, or "apart" to break up a group.
/// Dropping a session on another makes a group of the two, or joins the group it is in.
pub fn shift(store: &Store, key: &Key, to: &str) -> Result<Moved> {
    store.atomic(|| {
        let layout = Layout::load(store)?;
        let project = |id: &i64| -> Result<i64> {
            if !store.db.prepare_cached("SELECT 1 FROM projects WHERE id = ?")?.exists([id])? {
                bail!("that project no longer exists");
            }
            Ok(*id)
        };
        let mut undo = Undo::default();
        let mut put = |session: &str, to: Place| -> Result<()> {
            let old = layout.moved.get(session).copied().unwrap_or_default();
            undo.sessions.push((session.to_owned(), old.project, old.group));
            set(store, session, to)
        };
        let into = match (key, to, Key::parse(to)) {
            (Key::Session(s), _, _) if !known(store, s)? => bail!("that session no longer exists"),
            (Key::Session(s), _, Some(Key::Session(other))) if *s != other && known(store, &other)? => {
                let there = layout.of(store, &other)?;
                let group = match there.group {
                    Some(g) => g,
                    None => {
                        let project = match there.project {
                            Some(p) => p,
                            None => new_project(store)?,
                        };
                        let g = new_group(store, project)?;
                        put(&other, Place { project: None, group: Some(g) })?;
                        g
                    }
                };
                put(s, Place { project: None, group: Some(group) })?;
                format!("group:{group}")
            }
            (Key::Session(s), _, Some(Key::Group(g))) if layout.groups.contains_key(&g) => {
                put(s, Place { project: None, group: Some(g) })?;
                format!("group:{g}")
            }
            (Key::Session(s), _, Some(Key::Project(p))) => {
                put(s, Place { project: Some(project(&p)?), group: None })?;
                format!("project:{p}")
            }
            (Key::Session(s), "new", _) => {
                let p = new_project(store)?;
                put(s, Place { project: Some(p), group: None })?;
                format!("project:{p}")
            }
            (Key::Group(g), "apart", _) if layout.groups.contains_key(g) => {
                let p = layout.groups[g];
                for (s, _) in layout.moved.iter().filter(|(_, at)| at.group == Some(*g)) {
                    put(s, Place { project: Some(p), group: None })?;
                }
                format!("project:{p}")
            }
            (Key::Group(g), _, target) if layout.groups.contains_key(g) => {
                let p = match target {
                    Some(Key::Project(p)) => project(&p)?,
                    None if to == "new" => new_project(store)?,
                    _ => bail!("a group can only be moved into a project"),
                };
                undo.groups.push((*g, layout.groups[g]));
                store.exec("UPDATE session_groups SET project = ? WHERE id = ?", &[&p, g])?;
                format!("project:{p}")
            }
            _ => bail!("that cannot be moved there"),
        };
        settle_focus(store)?;
        Ok(Moved { into, undo })
    })
}

/// Makes a group of these sessions, wherever they were before.
pub fn gather(store: &Store, project: &Key, sessions: &[String], name: &str) -> Result<Moved> {
    store.atomic(|| {
        let Key::Project(p) = project else { bail!("a group has to be in a project") };
        if !store.db.prepare_cached("SELECT 1 FROM projects WHERE id = ?")?.exists([p])? {
            bail!("that project no longer exists");
        }
        if sessions.is_empty() {
            bail!("no sessions were chosen");
        }
        let layout = Layout::load(store)?;
        let group = new_group(store, *p)?;
        let mut undo = Undo::default();
        for s in sessions {
            if !known(store, s)? {
                bail!("one of the sessions no longer exists");
            }
            let old = layout.moved.get(s).copied().unwrap_or_default();
            undo.sessions.push((s.clone(), old.project, old.group));
            set(store, s, Place { project: None, group: Some(group) })?;
        }
        rename(store, &Key::Group(group), name)?;
        settle_focus(store)?;
        Ok(Moved { into: format!("group:{group}"), undo })
    })
}

/// (project, x, y)
pub type Position = (i64, f64, f64);

/// Puts projects somewhere on the map. `clear` first sends all of them back to the automatic arrangement.
/// Returns every position from before, so it can be undone.
pub fn position(store: &Store, clear: bool, at: &[Position]) -> Result<Vec<Position>> {
    store.atomic(|| {
        let mut q = store.db.prepare_cached("SELECT id, x, y FROM projects WHERE x IS NOT NULL AND y IS NOT NULL ORDER BY id")?;
        let before = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        if clear {
            store.exec("UPDATE projects SET x = NULL, y = NULL", &[])?;
        }
        for (id, x, y) in at {
            store.exec("UPDATE projects SET x = ?, y = ? WHERE id = ?", &[x, y, id])?;
        }
        Ok(before)
    })
}

pub fn restore(store: &Store, undo: &Undo) -> Result<()> {
    store.atomic(|| {
        for (session, project, group) in &undo.sessions {
            set(store, session, Place { project: *project, group: *group })?;
        }
        for (group, project) in &undo.groups {
            store.exec("UPDATE session_groups SET project = ? WHERE id = ?", &[project, group])?;
        }
        settle_focus(store)
    })
}

fn set(store: &Store, session: &str, to: Place) -> Result<()> {
    store.set_session(session, "project", to.project)?;
    store.set_session(session, "group_id", to.group)
}

fn new_group(store: &Store, project: i64) -> Result<i64> {
    tidy(store, Some(project))?;
    store.exec("INSERT INTO session_groups (project) VALUES (?)", &[&project])?;
    Ok(store.db.last_insert_rowid())
}

fn new_project(store: &Store) -> Result<i64> {
    tidy(store, None)?;
    store.exec("INSERT INTO projects (path) VALUES (NULL)", &[])?;
    Ok(store.db.last_insert_rowid())
}

/// Makes a project that stays even while it is empty. Returns its key.
pub fn make_project(store: &Store, name: &str) -> Result<String> {
    store.atomic(|| {
        let id = new_project(store)?;
        store.exec("UPDATE projects SET kept = 1 WHERE id = ?", &[&id])?;
        rename(store, &Key::Project(id), name)?;
        Ok(format!("project:{id}"))
    })
}

/// Forgets empty groups and empty projects without a folder, unless the user made them or they are in the trash. This waits until something new is made,
/// so that undoing a move can still bring them back. `keep` is a project about to be used.
pub fn tidy(store: &Store, keep: Option<i64>) -> Result<()> {
    store.exec("DELETE FROM session_groups WHERE id NOT IN (SELECT group_id FROM sessions WHERE group_id IS NOT NULL)", &[])?;
    store.exec(
        "DELETE FROM projects WHERE path IS NULL AND NOT kept AND id IS NOT ?
         AND 'project:' || id NOT IN (SELECT key FROM trash) AND id NOT IN (SELECT project FROM session_groups)
         AND id NOT IN (SELECT project FROM sessions WHERE project IS NOT NULL)",
        &[&keep],
    )?;
    Ok(())
}

/// Everything being focused on, as keys. Stored one per line.
pub fn focus(store: &Store) -> Result<Vec<String>> {
    Ok(store.setting("focus")?.unwrap_or_default().lines().map(str::to_owned).collect())
}

/// Focusing on something that has become empty would hide everything, so that leaves the focus.
pub fn settle_focus(store: &Store) -> Result<()> {
    let before = focus(store)?;
    let mut left = vec![];
    for f in &before {
        if let Some(key) = Key::parse(f) && !members(store, &key)?.is_empty() {
            left.push(f.as_str());
        }
    }
    if left.len() < before.len() {
        store.set("focus", &left.join("\n"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::tests::waiting;

    /// Sessions a and b in folder /one (project 1), c in /two (project 2).
    fn three() -> Store {
        let mut s = Store::memory();
        for (i, (id, dir)) in [("a", "/one"), ("b", "/one"), ("c", "/two")].iter().enumerate() {
            waiting(&mut s, id, dir, "make", 1000 * (i as i64 + 1));
        }
        s
    }
    fn at(s: &Store, id: &str) -> (Option<i64>, Option<i64>) {
        let p = Layout::load(s).unwrap().of(s, id).unwrap();
        (p.project, p.group)
    }
    fn go(s: &Store, key: &str, to: &str) -> Moved {
        shift(s, &Key::parse(key).unwrap(), to).unwrap()
    }

    #[test]
    fn sessions_group_and_groups_move_between_projects() {
        let s = three();
        assert_eq!((at(&s, "a"), at(&s, "c")), ((Some(1), None), (Some(2), None)), "the folder decides until it is moved");
        assert_eq!(go(&s, "session:c", "session:a").into, "group:1");
        assert_eq!((at(&s, "a"), at(&s, "c")), ((Some(1), Some(1)), (Some(1), Some(1))), "both are in the target's project");
        go(&s, "session:b", "session:c");
        assert_eq!(at(&s, "b"), (Some(1), Some(1)), "joins the group that is already there");

        go(&s, "group:1", "project:2");
        assert_eq!(["a", "b", "c"].map(|x| at(&s, x)), [(Some(2), Some(1)); 3], "members follow their group");
        go(&s, "group:1", "apart");
        assert_eq!(["a", "b", "c"].map(|x| at(&s, x)), [(Some(2), None); 3], "and stay in its project when it is broken up");
        assert_eq!(go(&s, "session:a", "new").into, "project:3");
        go(&s, "session:a", "project:1");
        assert_eq!(at(&s, "a"), (Some(1), None));
    }

    #[test]
    fn every_move_can_be_undone() {
        let s = three();
        let before = |s: &Store| ["a", "b", "c"].map(|x| at(s, x));
        go(&s, "session:b", "session:a");
        let start = before(&s);
        for (key, to) in [("session:c", "session:a"), ("session:a", "project:2"), ("group:1", "new"), ("group:1", "project:2"), ("group:1", "apart"), ("session:c", "new")] {
            let m = go(&s, key, to);
            assert_ne!(before(&s), start, "{key} to {to} did something");
            restore(&s, &m.undo).unwrap();
            assert_eq!(before(&s), start, "{key} to {to}");
        }
    }

    #[test]
    fn groups_can_be_made_from_a_list() {
        let s = three();
        go(&s, "session:b", "session:a");
        let before = ["a", "b", "c"].map(|x| at(&s, x));
        let list = |ids: &[&str]| ids.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let m = gather(&s, &Key::Project(2), &list(&["a", "c"]), " Checkout ").unwrap();
        assert_eq!(m.into, "group:2");
        assert_eq!(["a", "b", "c"].map(|x| at(&s, x)), [(Some(2), Some(2)), (Some(1), Some(1)), (Some(2), Some(2))]);
        assert_eq!(names(&s).unwrap()["groups"][1]["name"], "Checkout");
        restore(&s, &m.undo).unwrap();
        assert_eq!(["a", "b", "c"].map(|x| at(&s, x)), before);

        for (project, ids) in [(Key::Project(9), &["a"][..]), (Key::Group(1), &["a"]), (Key::Project(1), &[]), (Key::Project(1), &["c", "gone"])] {
            assert!(gather(&s, &project, &list(ids), "").is_err());
        }
        assert_eq!(["a", "b", "c"].map(|x| at(&s, x)), before, "a failed attempt changes nothing");
    }

    #[test]
    fn projects_can_be_placed_and_tidied() {
        let s = three();
        assert_eq!(names(&s).unwrap()["projects"][0]["at"], json!(null));
        assert!(position(&s, false, &[(1, 10.0, 20.5), (2, -30.0, 0.0), (9, 1.0, 1.0)]).unwrap().is_empty());
        assert_eq!(names(&s).unwrap()["projects"][0]["at"], json!([10.0, 20.5]));
        assert_eq!(position(&s, false, &[(1, 0.0, 0.0)]).unwrap(), [(1, 10.0, 20.5), (2, -30.0, 0.0)]);
        let before = position(&s, true, &[]).unwrap();
        assert_eq!(names(&s).unwrap()["projects"][1]["at"], json!(null));
        position(&s, true, &before).unwrap();
        assert_eq!(position(&s, true, &[]).unwrap(), before, "tidying can be undone");
    }

    #[test]
    fn impossible_moves_change_nothing() {
        let s = three();
        go(&s, "session:b", "session:a");
        for (key, to) in [("session:a", "session:a"), ("session:a", "session:gone"), ("session:gone", "new"), ("session:a", "group:9"), ("session:a", "project:9"),
                          ("group:9", "new"), ("group:1", "session:c"), ("group:1", "group:1"), ("project:1", "project:2"), ("session:a", "nonsense")] {
            assert!(shift(&s, &Key::parse(key).unwrap(), to).is_err(), "{key} to {to}");
        }
        assert_eq!(at(&s, "a"), (Some(1), Some(1)));
        assert_eq!(names(&s).unwrap()["projects"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn empty_ones_are_forgotten_and_never_stay_focused() {
        let s = three();
        go(&s, "session:b", "session:a");
        s.set("focus", "group:1\nsession:c").unwrap();
        go(&s, "session:b", "project:1");
        assert_eq!(focus(&s).unwrap(), ["group:1", "session:c"], "one session is still in the group");
        go(&s, "session:a", "new");
        assert_eq!(focus(&s).unwrap(), ["session:c"], "only the empty one leaves the focus");
        go(&s, "session:a", "session:c");
        tidy(&s, None).unwrap();
        let n = names(&s).unwrap();
        assert_eq!(n["groups"].as_array().unwrap().len(), 1);
        assert_eq!(n["projects"].as_array().unwrap().len(), 2, "the made project is gone, the folders stay");
    }

    #[test]
    fn a_made_project_stays_while_empty() {
        let s = three();
        assert_eq!(make_project(&s, " Research ").unwrap(), "project:3");
        go(&s, "session:a", "project:3");
        go(&s, "session:a", "new");
        tidy(&s, None).unwrap();
        let p = names(&s).unwrap()["projects"][2].clone();
        assert_eq!((&p["name"], &p["kept"], &p["sessions"]), (&json!("Research"), &json!(true), &json!(0)));
        assert_eq!(names(&s).unwrap()["projects"][0]["kept"], false);
    }

    #[test]
    fn colors() {
        let s = three();
        let go = |k: &str, c: &str| color(&s, &Key::parse(k).unwrap(), c).unwrap();
        assert!(go("project:1", "teal") && go("session:a", "pink"));
        let session = |s: &Store| crate::views::user_state(s, "a").unwrap().color;
        assert_eq!((&names(&s).unwrap()["projects"][0]["color"], session(&s).as_deref()), (&json!("teal"), Some("pink")));
        assert!(!go("project:1", "red") && !go("project:9", "teal") && !go("group:9", "teal") && !go("session:x", "teal"));
        assert!(go("project:1", "") && go("session:a", ""));
        assert_eq!((&names(&s).unwrap()["projects"][0]["color"], session(&s)), (&json!(null), None));
    }

    #[test]
    fn folders_come_from_the_sessions_inside() {
        let s = three();
        let get = |s: &Store| names(s).unwrap()["projects"][0].clone();
        assert_eq!((&get(&s)["sessions"], &get(&s)["folders"]), (&json!(2), &json!([{"path": "/one", "sessions": 2}])));
        go(&s, "session:c", "project:1");
        assert_eq!(get(&s)["folders"], json!([{"path": "/one", "sessions": 2}, {"path": "/two", "sessions": 1}]));
        assert_eq!(names(&s).unwrap()["projects"][1]["folders"], json!([]));

        assert!(describe(&s, &Key::Project(1), " Checkout and taxes ").unwrap());
        assert_eq!(get(&s)["description"], "Checkout and taxes");
        describe(&s, &Key::Project(1), " ").unwrap();
        assert_eq!(get(&s)["description"], json!(null));
        assert!(!describe(&s, &Key::Project(9), "x").unwrap() && !describe(&s, &Key::Session("a".into()), "x").unwrap());
    }

    #[test]
    fn names_fall_back_to_a_default() {
        let s = three();
        go(&s, "session:b", "session:a");
        let name = |s: &Store, key: &str, n: &str| rename(s, &Key::parse(key).unwrap(), n).unwrap();
        assert!(name(&s, "project:2", " Shop ") && name(&s, "group:1", "Checkout") && name(&s, "session:a", "Fix tax"));
        assert!(!name(&s, "project:9", "x") && !name(&s, "group:9", "x") && !name(&s, "session:gone", "x"));
        let n = names(&s).unwrap();
        assert_eq!((&n["projects"][0]["name"], &n["projects"][1]["name"], &n["groups"][0]["name"]), (&json!("Project 1"), &json!("Shop"), &json!("Checkout")));
        name(&s, "project:2", "");
        assert_eq!(names(&s).unwrap()["projects"][1]["name"], "Project 2");
    }
}
