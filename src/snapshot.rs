//! What each tool call changed on disk, found by looking before and after it.
//!
//! Edit tools name their files, so those are read directly. A shell command can change anything, so there the
//! question is what `git status` says differently afterwards. That can take a while and no hook waits for it, so the
//! time a file was modified tells whether that was before, during or after the call.
use crate::risk;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Larger files are noted but not kept.
pub const MAX_FILE: u64 = 5 << 20;
/// One call can touch thousands of files, such as a code generator.
pub const MAX_FILES: usize = 100;
/// The contents of changed files that are held in memory, per look.
const MAX_HELD: u64 = 64 << 20;
const MAX_DIRTY: usize = 5_000;
/// How long a read is of use, in milliseconds. Looks are behind by less than this.
const READ_KEPT: i64 = 30_000;
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// A call that may change files. `files` are the ones it names.
#[derive(Debug, Clone)]
pub struct Call {
    pub id: String,
    pub session: String,
    pub agent: Option<String>,
    pub ts: i64,
    /// Its `tool_start`.
    pub event: i64,
    pub root: PathBuf,
    pub files: Vec<PathBuf>,
    pub command: bool,
    pub scratch: Option<PathBuf>,
}

/// What the daemon should look at, and when.
#[derive(Debug, Clone)]
pub enum Look {
    /// The agent is about to begin.
    Turn { root: PathBuf, ts: i64 },
    Start(Call),
    End { session: String, call: String, ts: i64, raw: i64 },
    /// It was denied, so it changed nothing.
    Drop { session: String, call: String },
    /// Its agent stopped. Calls still open never reported an end. None means every agent of the session.
    Stopped { session: String, agent: Option<Option<String>>, ts: i64, raw: i64 },
}

/// (modified in nanoseconds, size)
type Stamp = (i128, u64);

#[derive(Debug, PartialEq)]
pub enum Content {
    Bytes(Vec<u8>),
    /// Not kept, and why. The stamp still tells two versions apart.
    Withheld(&'static str, Stamp),
}

/// A file at one moment. Without a body it did not exist, or was not a regular file.
#[derive(Debug, Clone, Default)]
struct Seen {
    stamp: Option<Stamp>,
    body: Option<Arc<Content>>,
}

/// The files of a worktree that differ from its last commit.
#[derive(Debug, Clone, Default)]
struct Tree {
    head: String,
    dirty: BTreeMap<String, Seen>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    Worktree,
    /// The agent's scratch directory, or a temporary one.
    Scratch,
    Elsewhere,
}

#[derive(Debug)]
pub struct Change {
    pub path: PathBuf,
    /// Relative to the worktree, if it is in there.
    pub name: String,
    pub place: Place,
    pub before: Option<Arc<Content>>,
    pub after: Option<Arc<Content>>,
    /// Why this call may not be what changed it.
    pub unsure: Option<&'static str>,
}

struct Pending {
    call: Call,
    /// Each named file, and whether it was read before the call could have changed it.
    named: Vec<(PathBuf, Seen, bool)>,
    tree: Option<Tree>,
    /// Another command ran in the same worktree at the same time.
    shared: bool,
}

/// The files a call names, as they were when its hook was handled.
#[derive(Default)]
pub struct Named(Vec<(PathBuf, Seen, bool)>);

/// What was read lately of files that calls name. The agent waits for these reads, so when a file is changed again right
/// after a command, this still has what the command left.
#[derive(Clone, Default)]
pub struct Reads(Arc<Mutex<Vec<(i64, PathBuf, Seen)>>>);

#[derive(Default)]
pub struct Tracker {
    pub reads: Reads,
    latest: HashMap<PathBuf, Tree>,
    pending: HashMap<(String, String), Pending>,
    /// Worktrees where looking takes too long.
    off: HashSet<PathBuf>,
    /// Scratch files that were already recorded.
    saved: HashMap<PathBuf, Stamp>,
}

const TOGETHER: &str = "another command was running in this folder at the same time";
const UNREAD: &str = "the file had already changed when it was first read";
const NO_END: &str = "the agent never said how this call ended";

impl Reads {
    fn all(&self) -> MutexGuard<'_, Vec<(i64, PathBuf, Seen)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Reads the files a call names, when it starts or ends.
    pub fn named(&self, files: &[PathBuf], ts: i64) -> Named {
        let read = files.iter().map(|p| risk::resolve(p)).map(|p| (read(&p), p));
        let named: Vec<_> = read.map(|(seen, p)| {
            let sure = !recent(&p, ts);
            (p, seen, sure)
        }).collect();
        let mut all = self.all();
        all.retain(|r| r.0 > ts - READ_KEPT);
        all.extend(named.iter().filter(|n| n.2).map(|(p, seen, _)| (ts, p.clone(), seen.clone())));
        Named(named)
    }

    /// A file as it was at `ts`, if it was read after that and had not been changed in between.
    fn at(&self, path: &Path, ts: i64) -> Option<Seen> {
        let before = |s: &Seen| s.stamp.is_none_or(|s| s.0 / 1_000_000 < i128::from(ts));
        self.all().iter().filter(|r| r.0 >= ts && r.1 == path).min_by_key(|r| r.0).filter(|r| before(&r.2)).map(|r| r.2.clone())
    }
}

impl Tracker {
    /// Looks at a worktree before its agent does anything, so that there is something to compare its first command with.
    pub fn turn(&mut self, root: &Path, ts: i64) {
        if self.usable(root)
            && let Some(t) = self.look(root, ts, None)
        {
            self.latest.insert(root.to_owned(), t);
        }
    }

    pub fn start(&mut self, call: Call, named: Named) {
        let mut shared = false;
        let mut tree = None;
        if call.command && self.usable(&call.root) {
            for other in self.pending.values_mut().filter(|p| p.call.command && p.call.root == call.root) {
                (other.shared, shared) = (true, true);
            }
            tree = self.look(&call.root, call.ts, None);
            if let Some(t) = &tree {
                self.latest.insert(call.root.clone(), t.clone());
            }
        }
        self.pending.insert((call.session.clone(), call.id.clone()), Pending { call, named: named.0, tree, shared });
    }

    pub fn cancel(&mut self, session: &str, call: &str) {
        self.pending.remove(&(session.to_owned(), call.to_owned()));
    }

    /// The calls of an agent, or of a whole session, that are still open.
    pub fn open(&self, session: &str, agent: &Option<Option<String>>) -> Vec<String> {
        let mine = |p: &&Pending| p.call.session == session && agent.as_ref().is_none_or(|a| *a == p.call.agent);
        self.pending.values().filter(mine).map(|p| p.call.id.clone()).collect()
    }

    /// Returns the call's `tool_start` and what the call changed, and how many more files than that.
    /// `after` holds the files it names, and `ts` is when it ended.
    pub fn end(&mut self, session: &str, call: &str, after: Named, ts: i64, reported: bool) -> Option<(i64, Vec<Change>, usize)> {
        let p = self.pending.remove(&(session.to_owned(), call.to_owned()))?;
        // Not every end comes with a hook.
        let after = if after.0.is_empty() { self.reads.named(&p.call.files, ts).0 } else { after.0 };
        let root = &p.call.root;
        let mut out: Vec<Change> = vec![];
        let change = |path: PathBuf, before: Option<Arc<Content>>, after: &Seen, unsure: Option<&'static str>| {
            let temp = [std::env::temp_dir(), "/tmp".into(), "/var/folders".into()].iter().any(|t| path.starts_with(risk::resolve(t)));
            let place = match path.strip_prefix(root) {
                Ok(_) => Place::Worktree,
                _ if temp || p.call.scratch.as_ref().is_some_and(|s| path.starts_with(s)) => Place::Scratch,
                _ => Place::Elsewhere,
            };
            let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
            Change { name, place, before, after: after.body.clone(), unsure: unsure.or((!reported).then_some(NO_END)), path }
        };

        // Files it names. For a command, the worktree's own are left to git, which knows what to ignore.
        for (path, seen, sure) in &p.named {
            if p.tree.is_some() && path.starts_with(root) {
                continue;
            }
            let (before, unsure) = match sure {
                true => (seen.body.clone(), None),
                false => (self.known(root, path), Some(UNREAD)),
            };
            let Some(now) = after.iter().find(|a| a.0 == *path).map(|a| &a.1) else { continue };
            if before != now.body {
                self.saved.extend(now.stamp.map(|s| (path.clone(), s)));
                out.push(change(path.clone(), before, now, unsure));
            }
        }
        let mut more = 0;
        if let Some(mut before) = p.tree
            && let Some(now) = self.look(root, ts + 1, Some(&before))
        {
            // What git no longer lists may have been read by name. Git has to agree that it matters.
            for (path, seen, sure) in &p.named {
                let Ok(rel) = path.strip_prefix(root) else { continue };
                let rel = rel.to_string_lossy().into_owned();
                if *sure && seen.body.is_some() && !before.dirty.contains_key(&rel) && !now.dirty.contains_key(&rel) && !path.exists() && !ignored(root, &rel) {
                    before.dirty.insert(rel, seen.clone());
                }
            }
            let named_by_edit: HashSet<&PathBuf> = self.pending.values().filter(|o| !o.call.command).flat_map(|o| o.named.iter().map(|n| &n.0)).collect();
            let all: BTreeSet<&String> = before.dirty.keys().chain(now.dirty.keys()).collect();
            let mut found = vec![];
            for rel in all {
                let (a, b) = (before.dirty.get(rel), now.dirty.get(rel));
                if a.zip(b).is_some_and(|(a, b)| a.stamp == b.stamp && a.stamp.is_some()) {
                    continue;
                }
                let path = root.join(rel);
                // Its own end will report it.
                if named_by_edit.contains(&path) {
                    continue;
                }
                if found.len() == MAX_FILES {
                    more += 1;
                    continue;
                }
                let was = a.map_or_else(|| committed(root, &before.head, rel), |a| a.body.clone());
                let is = match b {
                    Some(b) => b.clone(),
                    None if recent(&path, ts + 1) => continue, // changed again since
                    None => read(&path),
                };
                if was != is.body {
                    found.push((rel.clone(), is.clone()));
                    out.push(change(path, was, &is, p.shared.then_some(TOGETHER)));
                }
            }
            // So that no other command that is still running reports the same change again.
            for other in self.pending.values_mut().filter(|o| o.call.root == *root) {
                if let Some(t) = &mut other.tree {
                    t.dirty.extend(found.iter().cloned());
                }
            }
            self.latest.insert(root.clone(), now);
        } else if !p.call.command {
            let others = self.pending.values_mut().filter(|o| o.call.root == *root).filter_map(|o| o.tree.as_mut());
            for t in others.chain(self.latest.get_mut(root)) {
                for (path, seen, _) in &after {
                    if let Ok(rel) = path.strip_prefix(root) {
                        t.dirty.insert(rel.to_string_lossy().into_owned(), seen.clone());
                    }
                }
            }
        }
        if let Some(scratch) = p.call.scratch.as_ref().filter(|_| p.call.command) {
            for path in written_since(scratch, p.call.ts).into_iter().filter(|p| !recent(p, ts + 1)) {
                let now = read(&path);
                if now.stamp.is_some() && self.saved.insert(path.clone(), now.stamp.unwrap_or_default()) != now.stamp && !out.iter().any(|c| c.path == path) {
                    out.push(change(path, None, &now, None));
                }
            }
        }
        Some((p.call.event, out, more))
    }

    fn usable(&self, root: &Path) -> bool {
        root.join(".git").exists() && !self.off.contains(root)
    }

    /// What is known about a file without having read it in time.
    fn known(&self, root: &Path, path: &Path) -> Option<Arc<Content>> {
        let rel = path.strip_prefix(root).ok()?.to_string_lossy().into_owned();
        match self.latest.get(root) {
            Some(t) => t.dirty.get(&rel).map_or_else(|| committed(root, &t.head, &rel), |s| s.body.clone()),
            None => committed(root, "HEAD", &rel),
        }
    }

    /// What differs from the last commit at `ts`. For files modified after that, it is what a call read in between, or
    /// else what it was before, in `prev` or in the last look.
    fn look(&mut self, root: &Path, ts: i64, prev: Option<&Tree>) -> Option<Tree> {
        let out = git(root, &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--no-renames", "--ignore-submodules=all"]);
        let listed = out.as_deref().map(parse_status).filter(|t| t.1.len() <= MAX_DIRTY);
        let Some((head, paths)) = listed else {
            eprintln!("sb: looking for changes in {} takes too long, so what commands change there is not recorded", root.display());
            self.off.insert(root.to_owned());
            return None;
        };
        let prev = prev.or_else(|| self.latest.get(root));
        let mut held = 0;
        let mut dirty = BTreeMap::new();
        for rel in paths {
            let path = root.join(&rel);
            let old = prev.and_then(|t| t.dirty.get(&rel));
            if recent(&path, ts) {
                dirty.extend(self.reads.at(&path, ts).or_else(|| old.cloned()).map(|o| (rel, o)));
                continue;
            }
            let stamp = stamp(&path);
            let seen = match old {
                Some(o) if o.stamp == stamp => o.clone(),
                _ if held + stamp.map_or(0, |s| s.1) > MAX_HELD => Seen { stamp, body: stamp.map(|s| Arc::new(Content::Withheld("there were too many changed files", s))) },
                _ => read(&path),
            };
            held += stamp.map_or(0, |s| s.1);
            dirty.insert(rel, seen);
        }
        for (rel, old) in prev.iter().flat_map(|t| &t.dirty) {
            let path = root.join(rel);
            if !dirty.contains_key(rel) && recent(&path, ts) {
                dirty.insert(rel.clone(), self.reads.at(&path, ts).unwrap_or_else(|| old.clone()));
            }
        }
        Some(Tree { head, dirty })
    }
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::symlink_metadata(path).ok().filter(|m| m.is_file())?;
    Some((i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()), m.len()))
}

/// Only regular files: reading a pipe would wait, and a link can lead anywhere.
fn read(path: &Path) -> Seen {
    let Some(s) = stamp(path) else { return Seen::default() };
    let withheld = |why| Some(Arc::new(Content::Withheld(why, s)));
    let body = if risk::is_credentials(path) {
        withheld("it can hold credentials")
    } else if s.1 > MAX_FILE {
        withheld("it is larger than 5 MB")
    } else {
        std::fs::read(path).map_or_else(|_| withheld("it could not be read"), |b| Some(Arc::new(Content::Bytes(b))))
    };
    Seen { stamp: Some(s), body }
}

/// Whether a file was modified, or removed, at or after a time in milliseconds.
fn recent(path: &Path, ts: i64) -> bool {
    let at = |p: &Path| std::fs::symlink_metadata(p).ok().map(|m| m.mtime() * 1000 + m.mtime_nsec() / 1_000_000);
    // Removing a file modifies the folder it was in.
    path.ancestors().find_map(at).is_some_and(|t| t >= ts)
}

/// The commit, and each path that differs from it.
fn parse_status(out: &[u8]) -> (String, Vec<String>) {
    let mut head = String::new();
    let mut paths = vec![];
    for entry in out.split(|b| *b == 0) {
        let entry = String::from_utf8_lossy(entry);
        // The path comes last, and can hold spaces.
        let field = |n: usize| entry.splitn(n + 1, ' ').nth(n).unwrap_or_default().to_owned();
        match entry.split(' ').next() {
            Some("#") if entry.starts_with("# branch.oid ") => head = field(2),
            Some("1") if !field(2).starts_with('S') => paths.push(field(8)),
            Some("u") => paths.push(field(10)),
            Some("?") => paths.push(field(1)),
            _ => {}
        }
    }
    paths.retain(|p| !p.is_empty() && !p.ends_with('/')); // a folder is another repository
    (head, paths)
}

fn committed(root: &Path, commit: &str, rel: &str) -> Option<Arc<Content>> {
    if risk::is_credentials(Path::new(rel)) {
        return tracked(root, &root.join(rel)).then(|| Arc::new(Content::Withheld("it can hold credentials", (0, 0))));
    }
    let bytes = git(root, &["cat-file", "blob", &format!("{commit}:{rel}")])?;
    let size = bytes.len() as u64;
    Some(Arc::new(if size > MAX_FILE { Content::Withheld("it is larger than 5 MB", (0, size)) } else { Content::Bytes(bytes) }))
}

fn tracked(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|rel| git(root, &["ls-files", "-z", "--", &format!(":(literal){}", rel.to_string_lossy())]).is_some_and(|o| !o.is_empty()))
}

fn ignored(root: &Path, rel: &str) -> bool {
    git(root, &["check-ignore", "-q", "--", rel]).is_some()
}

/// Runs git without changing anything in the repository. None if it fails or takes too long.
fn git(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut c = Command::new("git");
    // `fsmonitor` can name a program to run, and the repository's own settings are not to be trusted that far.
    c.arg("-C").arg(root).args(["--no-optional-locks", "-c", "core.fsmonitor=false"]).args(args);
    for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY"] {
        c.env_remove(v);
    }
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut pipe = child.stdout.take()?;
    let (done, waiting) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = vec![];
        let _ = done.send(pipe.read_to_end(&mut out).map(|_| out));
    });
    match waiting.recv_timeout(GIT_TIMEOUT) {
        Ok(out) => child.wait().ok().filter(|s| s.success()).and(out.ok()),
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// Every file of a worktree by name, without ignored ones. None if it is not one, or if git takes too long.
pub fn listing(root: &Path) -> Option<BTreeSet<String>> {
    if !root.join(".git").exists() {
        return None;
    }
    let names = |args: &[&str]| -> Option<BTreeSet<String>> {
        let out = git(root, &[&["ls-files", "-z"], args].concat())?;
        Some(out.split(|b| *b == 0).filter(|n| !n.is_empty()).map(|n| String::from_utf8_lossy(n).into_owned()).collect())
    };
    let gone = names(&["--deleted"])?;
    let mut all = names(&["--cached", "--others", "--exclude-standard"])?;
    all.retain(|n| !gone.contains(n));
    Some(all)
}

/// Files in a scratch directory that were written since then. Build output and packages are skipped.
fn written_since(dir: &Path, ts: i64) -> Vec<PathBuf> {
    const SKIP: [&str; 4] = ["target", "node_modules", "__pycache__", "venv"];
    let mut out = vec![];
    let mut dirs = vec![dir.to_owned()];
    let mut looked = 0;
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            looked += 1;
            if looked > 5_000 || out.len() == MAX_FILES {
                return out;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                dirs.push(e.path());
            } else if kind.is_file() && recent(&e.path(), ts) {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::fs;

    pub struct Repo {
        pub dir: tempfile::TempDir,
        pub root: PathBuf,
        pub t: Tracker,
        n: i64,
    }

    fn now() -> i64 {
        crate::daemon::now()
    }

    impl Repo {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap().join("w");
            fs::create_dir(&root).unwrap();
            let r = Repo { dir, root, t: Tracker::default(), n: 0 };
            fs::write(r.root.join("a.txt"), "one\n").unwrap();
            fs::write(r.root.join("b.txt"), "one\n").unwrap();
            fs::write(r.root.join(".gitignore"), "ignored/\n*.log\n").unwrap();
            r.git("init -q");
            r.git("add -A");
            r.git("commit -qm start");
            r
        }
        pub fn git(&self, args: &str) {
            let id = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            assert!(Command::new("git").arg("-C").arg(&self.root).args(id).args(args.split(' ')).status().unwrap().success());
        }
        pub fn write(&self, name: &str, text: &str) {
            fs::create_dir_all(self.root.join(name).parent().unwrap()).unwrap();
            fs::write(self.root.join(name), text).unwrap();
        }
        /// Files get a time of modification clearly before or after a call, as they would in real use. On Linux that
        /// time can be several milliseconds behind the clock.
        fn wait(&self) {
            std::thread::sleep(Duration::from_millis(12));
        }
        pub fn call(&mut self, id: &str, files: &[&str], command: bool) -> Call {
            self.n += 1;
            let files = files.iter().map(|f| self.root.join(f)).collect();
            Call { id: id.into(), session: "s".into(), agent: None, ts: now(), event: self.n, root: self.root.clone(), files, command, scratch: None }
        }
        pub fn start(&mut self, id: &str, files: &[&str], command: bool) {
            self.wait();
            let c = self.call(id, files, command);
            let named = self.t.reads.named(&c.files, c.ts);
            self.t.start(c, named);
            self.wait();
        }
        pub fn finish(&mut self, id: &str) -> (i64, Vec<Change>, usize) {
            let files: Vec<PathBuf> = self.t.pending[&("s".to_owned(), id.to_owned())].call.files.clone();
            let ts = now();
            let after = self.t.reads.named(&files, ts);
            self.t.end("s", id, after, ts, true).unwrap()
        }
        fn end(&mut self, id: &str) -> Vec<String> {
            shown(&self.finish(id).1)
        }
    }

    fn shown(all: &[Change]) -> Vec<String> {
        let text = |c: &Option<Arc<Content>>| match c.as_deref() {
            None => "-".to_owned(),
            Some(Content::Bytes(b)) => String::from_utf8_lossy(b).trim().replace('\n', "|"),
            Some(Content::Withheld(why, _)) => format!("({why})"),
        };
        all.iter().map(|c| format!("{}: {} > {}{}", c.name, text(&c.before), text(&c.after), if c.unsure.is_some() { " ?" } else { "" })).collect()
    }

    #[test]
    fn an_edit_is_what_differs_in_the_files_it_names() {
        let mut r = Repo::new();
        r.write("a.txt", "mine\n"); // not committed
        r.start("1", &["a.txt", "n.txt"], false);
        r.write("a.txt", "theirs\n");
        r.write("n.txt", "x\n");
        r.write("b.txt", "not named\n");
        assert_eq!(r.end("1"), ["a.txt: mine > theirs", "n.txt: - > x"]);
        assert!(r.t.end("s", "1", Named::default(), now(), true).is_none());
    }

    #[test]
    fn a_listing_has_what_is_there_and_not_ignored() {
        let r = Repo::new();
        r.write("src/new file.rs", "x");
        r.write("ignored/x", "x");
        fs::remove_file(r.root.join("b.txt")).unwrap();
        let names: Vec<String> = listing(&r.root).unwrap().into_iter().collect();
        assert_eq!(names, [".gitignore", "a.txt", "src/new file.rs"]);
        assert!(listing(&r.root.join("src")).is_none());
    }

    #[test]
    fn a_command_is_what_git_says_differently_afterwards() {
        let mut r = Repo::new();
        r.write("a.txt", "mine\n");
        r.write("old.txt", "untracked\n");
        r.start("1", &[], true);
        r.write("a.txt", "theirs\n");
        r.write("d/new file.txt", "x\n");
        r.write("ignored/x", "x\n");
        r.write("x.log", "x\n");
        fs::remove_file(r.root.join("b.txt")).unwrap();
        fs::remove_file(r.root.join("old.txt")).unwrap();
        assert_eq!(r.end("1"), ["a.txt: mine > theirs", "b.txt: one > -", "d/new file.txt: - > x", "old.txt: untracked > -"]);
        // Committing changes no file, and neither does looking.
        r.start("2", &[], true);
        r.git("add -A");
        r.git("commit -qm next");
        assert_eq!(r.end("2"), [] as [&str; 0]);
        r.start("3", &[], true);
        r.write("a.txt", "again\n");
        r.git("checkout -q a.txt");
        assert_eq!(r.end("3"), [] as [&str; 0]);
    }

    #[test]
    fn a_command_that_was_faster_than_the_first_look_still_counts() {
        let mut r = Repo::new();
        r.write("loose.txt", "x\n");
        r.wait();
        let root = r.root.clone();
        r.t.turn(&root, now());
        r.wait();
        let c = r.call("1", &[], true);
        r.wait();
        r.write("a.txt", "fast\n");
        fs::remove_file(r.root.join("loose.txt")).unwrap();
        let named = r.t.reads.named(&c.files, c.ts);
        r.t.start(c, named);
        assert_eq!(r.end("1"), ["a.txt: one > fast", "loose.txt: x > -"]);
        // An edit tool as well, but then it is less sure.
        r.wait();
        let c = r.call("2", &["a.txt"], false);
        r.wait();
        r.write("a.txt", "faster\n");
        let named = r.t.reads.named(&c.files, c.ts);
        r.t.start(c, named);
        assert_eq!(r.end("2"), ["a.txt: fast > faster ?"]);
    }

    #[test]
    fn what_comes_after_a_call_is_not_its_own() {
        let mut r = Repo::new();
        r.start("1", &[], true);
        r.write("a.txt", "its own\n");
        fs::create_dir(r.root.join("d")).unwrap();
        r.wait();
        let ts = now();
        r.wait();
        // The next call has already begun when the daemon gets to look.
        r.write("b.txt", "later\n");
        r.write("d/new.txt", "later\n");
        let found = r.t.end("s", "1", Named::default(), ts, true).unwrap().1;
        assert_eq!(shown(&found), ["a.txt: one > its own"]);
        r.start("2", &[], true);
        r.write("b.txt", "second\n");
        assert_eq!(r.end("2"), ["b.txt: later > second"]);
    }

    /// Agents can send several calls at once, and the daemon gets to look at the first when the next has already begun.
    #[test]
    fn a_command_keeps_what_the_next_edit_changes_again() {
        let mut r = Repo::new();
        r.start("sed", &[], true);
        r.write("a.txt", "sed\n");
        r.write("new.txt", "sed\n");
        r.wait();
        let ended = now();
        r.wait();
        let c = r.call("edit", &["a.txt", "new.txt"], false);
        let named = r.t.reads.named(&c.files, c.ts);
        r.wait();
        r.write("a.txt", "edit\n");
        r.write("new.txt", "edit\n");
        let found = r.t.end("s", "sed", Named::default(), ended, true).unwrap().1;
        assert_eq!(shown(&found), ["a.txt: one > sed", "new.txt: - > sed"]);
        r.t.start(c, named);
        assert_eq!(r.end("edit"), ["a.txt: sed > edit", "new.txt: sed > edit"]);
    }

    #[test]
    fn what_runs_together_is_told_apart_or_marked() {
        let mut r = Repo::new();
        // An edit during a command belongs to the edit alone, whichever ends first.
        r.start("test", &[], true);
        r.start("edit", &["a.txt"], false);
        r.write("a.txt", "edit\n");
        assert_eq!(r.end("edit"), ["a.txt: one > edit"]);
        r.start("edit2", &["b.txt"], false);
        r.write("b.txt", "edit\n");
        assert_eq!(r.end("test"), [] as [&str; 0]);
        assert_eq!(r.end("edit2"), ["b.txt: one > edit"]);
        // Two commands cannot be told apart, and the change shows once.
        r.start("x", &[], true);
        r.start("y", &[], true);
        r.write("a.txt", "either\n");
        assert_eq!(r.end("y"), ["a.txt: edit > either ?"]);
        assert_eq!(r.end("x"), [] as [&str; 0]);
    }

    #[test]
    fn credentials_and_large_files_are_not_kept() {
        let mut r = Repo::new();
        r.start("1", &[], true);
        r.write(".env", "KEY=1\n");
        r.write("big.bin", &"x".repeat(MAX_FILE as usize + 1));
        assert_eq!(r.end("1"), [".env: - > (it can hold credentials)", "big.bin: - > (it is larger than 5 MB)"]);
    }

    #[test]
    fn scratch_files_are_found_once() {
        let mut r = Repo::new();
        let scratch = r.dir.path().canonicalize().unwrap().join("scratch");
        fs::create_dir_all(scratch.join("node_modules")).unwrap();
        fs::write(scratch.join("before.txt"), "x").unwrap();
        r.wait();
        for (id, want) in [("1", vec!["plot.svg"]), ("2", vec![])] {
            let c = Call { scratch: Some(scratch.clone()), ..r.call(id, &[], true) };
            let named = r.t.reads.named(&c.files, c.ts);
            r.t.start(c, named);
            r.wait();
            if id == "1" {
                fs::write(scratch.join("plot.svg"), "x").unwrap();
                fs::write(scratch.join("node_modules/y.js"), "x").unwrap();
            }
            let found = r.finish(id).1;
            assert!(found.iter().all(|c| c.place == Place::Scratch));
            assert_eq!(found.iter().map(|c| c.path.file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(), want);
        }
    }
}
