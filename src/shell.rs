//! Turns a shell command line into the flat list of commands it would run.
//! It sees through pipes, `sudo`, `sh -c`, `$(...)`, `xargs` and `find -exec`.
//! It cannot see what a script does once it runs.
use brush_parser::ast::{self, Command, CommandPrefixOrSuffixItem as Item, CompoundCommand, IoFileRedirectKind, IoFileRedirectTarget, IoRedirect};
use brush_parser::word::{self, Parameter, ParameterExpr, TildeExpr, WordPiece};
use brush_parser::{Parser, ParserOptions};
use std::path::{Component, Path, PathBuf};

const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish"];
const MAX_DEPTH: usize = 8;

/// One argument. `known` is false if it contains an expansion we cannot evaluate.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub text: String,
    pub known: bool,
}

impl Arg {
    fn new(text: impl Into<String>) -> Self {
        Arg { text: text.into(), known: true }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Cmd {
    /// Program name without its directory. Empty for a bare redirect such as `> file`.
    pub program: String,
    pub args: Vec<Arg>,
    pub reads: Vec<Arg>,
    pub writes: Vec<Arg>,
    /// Programs whose output this command consumes, by pipe or substitution.
    pub feeds: Vec<String>,
    /// Wrappers removed from the front, such as `sudo`.
    pub wrappers: Vec<String>,
    /// Directory it runs in. None if an earlier `cd` could not be evaluated.
    pub cwd: Option<PathBuf>,
}

impl Cmd {
    pub fn text(&self) -> String {
        let mut s = self.program.clone();
        for a in &self.args {
            s.push(' ');
            s.push_str(&a.text);
        }
        for w in &self.writes {
            s.push_str(" > ");
            s.push_str(&w.text);
        }
        s
    }
    pub fn positional(&self) -> impl Iterator<Item = &Arg> {
        self.args.iter().filter(|a| !a.text.starts_with('-') || a.text == "-")
    }
    /// `-f` also matches inside a cluster such as `-rf`; `--force` also matches `--force=x`.
    pub fn has_flag(&self, flag: &str) -> bool {
        self.args.iter().take_while(|a| a.text != "--").any(|a| {
            a.text == flag
                || (flag.starts_with("--") && a.text.strip_prefix(flag).is_some_and(|r| r.starts_with('=')))
                || (flag.len() == 2 && !flag.starts_with("--") && a.text.starts_with('-') && !a.text.starts_with("--") && a.text[1..].contains(&flag[1..]))
        })
    }
}

#[derive(Debug)]
pub struct Unparseable(pub String);

pub fn parse(src: &str, cwd: &Path, home: &Path) -> Result<Vec<Cmd>, Unparseable> {
    let mut w = Walker { out: vec![], cwd: Some(cwd.to_owned()), home: home.to_owned(), depth: 0 };
    w.source(src)?;
    Ok(w.out)
}

struct Walker {
    out: Vec<Cmd>,
    cwd: Option<PathBuf>,
    home: PathBuf,
    depth: usize,
}

type Res = Result<(), Unparseable>;

impl Walker {
    fn source(&mut self, src: &str) -> Res {
        if self.depth >= MAX_DEPTH {
            return Err(Unparseable("nested too deeply".into()));
        }
        self.depth += 1;
        let program = Parser::new(std::io::Cursor::new(src), &ParserOptions::default())
            .parse_program()
            .map_err(|e| Unparseable(e.to_string()))?;
        for c in &program.complete_commands {
            self.list(c)?;
        }
        self.depth -= 1;
        Ok(())
    }

    /// Runs `f` in a subshell: a `cd` inside does not leak out. Returns the programs it ran.
    fn subshell(&mut self, f: impl FnOnce(&mut Self) -> Res) -> Result<Vec<String>, Unparseable> {
        let (cwd, start) = (self.cwd.clone(), self.out.len());
        f(self)?;
        self.cwd = cwd;
        Ok(self.out[start..].iter().map(|c| c.program.clone()).collect())
    }

    fn list(&mut self, l: &ast::CompoundList) -> Res {
        l.0.iter().try_for_each(|item| {
            self.pipeline(&item.0.first)?;
            item.0.additional.iter().try_for_each(|a| match a {
                ast::AndOr::And(p) | ast::AndOr::Or(p) => self.pipeline(p),
            })
        })
    }

    fn pipeline(&mut self, p: &ast::Pipeline) -> Res {
        if let [only] = p.seq.as_slice() {
            return self.command(only, &[]);
        }
        let mut upstream: Vec<String> = vec![];
        for c in &p.seq {
            let feeds = upstream.clone();
            upstream.extend(self.subshell(|w| w.command(c, &feeds))?);
        }
        Ok(())
    }

    fn command(&mut self, c: &Command, feeds: &[String]) -> Res {
        match c {
            Command::Simple(s) => self.simple(s, feeds),
            Command::Function(f) => {
                self.subshell(|w| w.compound(&f.body.0))?;
                self.redirects(f.body.1.as_ref())
            }
            Command::Compound(c, r) => {
                self.compound(c)?;
                self.redirects(r.as_ref())
            }
        }
    }

    fn compound(&mut self, c: &CompoundCommand) -> Res {
        match c {
            CompoundCommand::BraceGroup(b) => self.list(&b.list),
            CompoundCommand::Subshell(s) => self.subshell(|w| w.list(&s.list)).map(drop),
            CompoundCommand::ForClause(f) => {
                for w in f.values.iter().flatten() {
                    self.arg(&w.value)?;
                }
                self.list(&f.body.list)
            }
            CompoundCommand::ArithmeticForClause(f) => self.list(&f.body.list),
            CompoundCommand::CaseClause(c) => c.cases.iter().filter_map(|i| i.cmd.as_ref()).try_for_each(|l| self.list(l)),
            CompoundCommand::IfClause(i) => {
                self.list(&i.condition)?;
                self.list(&i.then)?;
                i.elses.iter().flatten().try_for_each(|e| {
                    e.condition.as_ref().map_or(Ok(()), |c| self.list(c))?;
                    self.list(&e.body)
                })
            }
            CompoundCommand::WhileClause(w) | CompoundCommand::UntilClause(w) => {
                self.list(&w.0)?;
                self.list(&w.1.list)
            }
            CompoundCommand::Coprocess(c) => self.command(&c.body, &[]),
            CompoundCommand::Arithmetic(_) | CompoundCommand::ExtendedTest(_) => Ok(()),
        }
    }

    /// Redirects on a compound command, recorded as a command with no program.
    fn redirects(&mut self, r: Option<&ast::RedirectList>) -> Res {
        let Some(r) = r else { return Ok(()) };
        let (mut reads, mut writes, mut feeds) = (vec![], vec![], vec![]);
        for r in &r.0 {
            self.redirect(r, &mut reads, &mut writes, &mut feeds, &mut None)?;
        }
        if !reads.is_empty() || !writes.is_empty() {
            self.out.push(Cmd { program: String::new(), args: vec![], reads, writes, feeds, wrappers: vec![], cwd: self.cwd.clone() });
        }
        Ok(())
    }

    fn redirect(&mut self, r: &IoRedirect, reads: &mut Vec<Arg>, writes: &mut Vec<Arg>, feeds: &mut Vec<String>, doc: &mut Option<String>) -> Res {
        match r {
            IoRedirect::File(_, kind, IoFileRedirectTarget::Filename(w)) => {
                let (a, f) = self.arg(&w.value)?;
                feeds.extend(f);
                match kind {
                    IoFileRedirectKind::Read => reads.push(a),
                    _ => writes.push(a),
                }
            }
            IoRedirect::File(_, _, IoFileRedirectTarget::ProcessSubstitution(_, s)) => feeds.extend(self.subshell(|w| w.list(&s.list))?),
            IoRedirect::File(..) => {}
            IoRedirect::OutputAndError(w, _) => writes.push(self.arg(&w.value)?.0),
            IoRedirect::HereString(_, w) => {
                let (a, f) = self.arg(&w.value)?;
                feeds.extend(f);
                *doc = Some(a.text);
            }
            IoRedirect::HereDocument(_, h) => {
                if h.requires_expansion {
                    let pieces = word::parse_heredoc(&h.doc.value, &ParserOptions::default()).map_err(|e| Unparseable(e.to_string()))?;
                    self.pieces(&pieces.into_iter().map(|p| p.piece).collect::<Vec<_>>(), &mut Arg::new(""), feeds)?;
                }
                *doc = Some(h.doc.value.clone());
            }
        }
        Ok(())
    }

    /// Evaluates one word as far as possible. Also returns the programs run by its substitutions.
    fn arg(&mut self, raw: &str) -> Result<(Arg, Vec<String>), Unparseable> {
        let opts = ParserOptions { tilde_expansion_at_word_start: true, ..Default::default() };
        let pieces = word::parse(raw, &opts).map_err(|e| Unparseable(e.to_string()))?;
        let (mut arg, mut feeds) = (Arg::new(""), vec![]);
        self.pieces(&pieces.into_iter().map(|p| p.piece).collect::<Vec<_>>(), &mut arg, &mut feeds)?;
        Ok((arg, feeds))
    }

    fn pieces(&mut self, pieces: &[WordPiece], arg: &mut Arg, feeds: &mut Vec<String>) -> Res {
        for p in pieces {
            match p {
                WordPiece::Text(s) | WordPiece::SingleQuotedText(s) | WordPiece::AnsiCQuotedText(s) => arg.text.push_str(s),
                WordPiece::EscapeSequence(s) => arg.text.push_str(s.strip_prefix('\\').unwrap_or(s)),
                WordPiece::DoubleQuotedSequence(v) | WordPiece::GettextDoubleQuotedSequence(v) => {
                    self.pieces(&v.iter().map(|p| p.piece.clone()).collect::<Vec<_>>(), arg, feeds)?;
                }
                WordPiece::TildeExpansion(TildeExpr::Home) => arg.text.push_str(&self.home.to_string_lossy()),
                WordPiece::ParameterExpansion(ParameterExpr::Parameter { parameter: Parameter::Named(n), indirect: false }) => {
                    let value = match n.as_str() {
                        "HOME" => Some(self.home.clone()),
                        "PWD" => self.cwd.clone(),
                        _ => None,
                    };
                    match value {
                        Some(v) => arg.text.push_str(&v.to_string_lossy()),
                        None => {
                            arg.text.push_str(&format!("${n}"));
                            arg.known = false;
                        }
                    }
                }
                WordPiece::CommandSubstitution(s) | WordPiece::BackquotedCommandSubstitution(s) => {
                    arg.text.push_str(&format!("$({s})"));
                    arg.known = false;
                    feeds.extend(self.subshell(|w| w.source(s))?);
                }
                WordPiece::ArithmeticExpression(_) | WordPiece::ParameterExpansion(_) | WordPiece::TildeExpansion(_) => {
                    arg.text.push_str("$?");
                    arg.known = false;
                }
            }
        }
        Ok(())
    }

    fn simple(&mut self, s: &ast::SimpleCommand, piped: &[String]) -> Res {
        let mut feeds = piped.to_vec();
        let (mut argv, mut reads, mut writes, mut doc) = (vec![], vec![], vec![], None);
        if let Some(w) = &s.word_or_name {
            let (a, f) = self.arg(&w.value)?;
            argv.push(a);
            feeds.extend(f);
        }
        let prefix = s.prefix.iter().flat_map(|p| p.0.iter().map(|i| (true, i)));
        let suffix = s.suffix.iter().flat_map(|p| p.0.iter().map(|i| (false, i)));
        for (is_prefix, item) in prefix.chain(suffix) {
            match item {
                Item::IoRedirect(r) => self.redirect(r, &mut reads, &mut writes, &mut feeds, &mut doc)?,
                Item::Word(w) | Item::AssignmentWord(_, w) => {
                    let (a, f) = self.arg(&w.value)?;
                    feeds.extend(f);
                    if !is_prefix {
                        argv.push(a);
                    }
                }
                Item::ProcessSubstitution(_, sub) => {
                    feeds.extend(self.subshell(|w| w.list(&sub.list))?);
                    argv.push(Arg { text: "<(...)".into(), known: false });
                }
            }
        }
        self.run(argv, reads, writes, feeds, vec![], doc)
    }

    /// Records one command after removing wrappers, and follows the commands it launches.
    fn run(&mut self, mut argv: Vec<Arg>, reads: Vec<Arg>, writes: Vec<Arg>, feeds: Vec<String>, mut wrappers: Vec<String>, doc: Option<String>) -> Res {
        loop {
            let name = argv.first().map(|a| basename(&a.text)).unwrap_or_default();
            let Some(skip) = wrapper_len(&name, &argv) else { break };
            if skip >= argv.len() {
                break; // `env` or `xargs` alone
            }
            argv.drain(..skip);
            if name == "xargs" {
                argv.push(Arg { text: "<stdin>".into(), known: false });
            }
            wrappers.push(name);
        }
        let program = argv.first().map(|a| basename(&a.text)).unwrap_or_default();
        let args: Vec<Arg> = argv.drain(argv.len().min(1)..).collect();
        let mut cmd = Cmd { program, args, reads, writes, feeds, wrappers, cwd: self.cwd.clone() };

        match cmd.program.as_str() {
            "cd" | "pushd" => {
                self.cwd = match cmd.positional().next() {
                    None => Some(self.home.clone()),
                    Some(a) if a.known && a.text != "-" => self.cwd.as_ref().map(|c| clean(&c.join(&a.text))),
                    Some(_) => None,
                }
            }
            "popd" => self.cwd = None,
            "git" => git_globals(&mut cmd),
            "eval" => {
                let src = cmd.args.iter().map(|a| a.text.as_str()).collect::<Vec<_>>().join(" ");
                self.nested(&src, &cmd)?;
            }
            p if SHELLS.contains(&p) => {
                let c = cmd.args.iter().position(|a| a.text.starts_with('-') && !a.text.starts_with("--") && a.text.contains('c'));
                let src = c.and_then(|i| cmd.args.get(i + 1)).map(|a| a.text.clone());
                if let Some(src) = src.or(doc) {
                    self.nested(&src, &cmd)?;
                }
            }
            "find" => self.find(&cmd)?,
            _ => {}
        }
        self.out.push(cmd);
        Ok(())
    }

    fn nested(&mut self, src: &str, parent: &Cmd) -> Res {
        // A script we only know as "$(...)" was already walked as a substitution.
        if src.starts_with("$(") {
            return Ok(());
        }
        let start = self.out.len();
        self.subshell(|w| w.source(src))?;
        for c in &mut self.out[start..] {
            c.wrappers.extend(parent.wrappers.iter().cloned());
        }
        Ok(())
    }

    /// `find DIR -delete` is `rm -rf DIR`; `find DIR -exec CMD {}` runs CMD on DIR.
    fn find(&mut self, cmd: &Cmd) -> Res {
        let end = cmd.args.iter().position(|a| a.text.starts_with(['-', '(', '!'])).unwrap_or(cmd.args.len());
        let mut roots = cmd.args[..end].to_vec();
        if roots.is_empty() {
            roots.push(Arg::new("."));
        }
        let push = |w: &mut Self, mut argv: Vec<Arg>| {
            if argv.iter().any(|a| a.text.contains("{}")) {
                argv.retain(|a| !a.text.contains("{}"));
                argv.extend(roots.clone());
            }
            w.run(argv, vec![], vec![], cmd.feeds.clone(), cmd.wrappers.clone(), None)
        };
        let mut i = end;
        while i < cmd.args.len() {
            match cmd.args[i].text.as_str() {
                "-delete" => push(self, vec![Arg::new("rm"), Arg::new("-rf"), Arg::new("{}")])?,
                "-exec" | "-execdir" | "-ok" | "-okdir" => {
                    let rest = &cmd.args[i + 1..];
                    let n = rest.iter().position(|a| a.text == ";" || a.text == "+").unwrap_or(rest.len());
                    push(self, rest[..n].to_vec())?;
                    i += n;
                }
                _ => {}
            }
            i += 1;
        }
        Ok(())
    }
}

fn basename(s: &str) -> String {
    s.rsplit('/').next().unwrap_or(s).to_owned()
}

/// If `name` only launches another command, how many words come before that command.
fn wrapper_len(name: &str, argv: &[Arg]) -> Option<usize> {
    let with_value: &[&str] = match name {
        "sudo" | "doas" => &["-u", "-g", "-h", "-p", "-C", "-D", "-R", "-T", "-U"],
        "env" => &["-u", "-C", "-S"],
        "timeout" | "gtimeout" => &["-s", "-k", "--signal", "--kill-after"],
        "nice" | "ionice" => &["-n", "-c", "-p"],
        "xargs" => &["-n", "-I", "-P", "-L", "-d", "-E", "-s", "-a", "-J", "-R"],
        "stdbuf" => &["-i", "-o", "-e"],
        "nohup" | "time" | "command" | "exec" | "builtin" | "caffeinate" | "setsid" => &[],
        _ => return None,
    };
    // `command -v foo` only looks foo up.
    if name == "command" && argv.get(1).is_some_and(|a| a.text == "-v" || a.text == "-V") {
        return None;
    }
    let mut i = 1;
    while let Some(a) = argv.get(i) {
        if a.text == "--" {
            i += 1;
            break;
        } else if with_value.contains(&a.text.as_str()) {
            i += 2;
        } else if a.text.starts_with('-') || (matches!(name, "env" | "sudo") && a.text.contains('=')) {
            i += 1;
        } else {
            break;
        }
    }
    if name.ends_with("timeout") {
        i += 1; // the duration
    }
    Some(i)
}

/// Removes `git -C dir -c k=v` so that the subcommand comes first.
fn git_globals(cmd: &mut Cmd) {
    while let Some(first) = cmd.args.first().map(|a| a.text.clone()) {
        match first.as_str() {
            "-C" if cmd.args.len() > 1 => {
                let dir = cmd.args[1].clone();
                cmd.cwd = if dir.known { cmd.cwd.as_ref().map(|c| clean(&c.join(&dir.text))) } else { None };
                cmd.args.drain(..2);
            }
            "-c" | "--git-dir" | "--work-tree" | "--namespace" if cmd.args.len() > 1 => drop(cmd.args.drain(..2)),
            f if f.starts_with('-') && f != "--version" && f != "--help" => drop(cmd.args.remove(0)),
            _ => break,
        }
    }
}

/// Resolves `.` and `..` without touching the filesystem.
pub fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &str) -> Vec<String> {
        parse(s, Path::new("/w"), Path::new("/home/u")).unwrap().iter().map(Cmd::text).collect()
    }

    #[test]
    fn sees_through_wrappers_and_nesting() {
        assert_eq!(run("sudo -u root env A=1 rm -rf /x"), ["rm -rf /x"]);
        assert_eq!(run("bash -lc 'cd /tmp && rm -rf y'"), ["cd /tmp", "rm -rf y", "bash -lc cd /tmp && rm -rf y"]);
        assert_eq!(run("timeout 5 make"), ["make"]);
        assert_eq!(run("find /a /b -name x -exec rm -f {} \\;")[0], "rm -f /a /b");
        assert_eq!(run("find . -delete")[0], "rm -rf .");
        assert_eq!(run("echo $(rm a)")[0], "rm a");
        assert_eq!(run("bash <<'EOF'\nrm -rf /z\nEOF")[0], "rm -rf /z");
        assert_eq!(run("if true; then rm q; fi"), ["true", "rm q"]);
        assert_eq!(run("git -C sub -c a=b push -f"), ["git push -f"]);
        assert_eq!(run("ls | xargs rm")[1], "rm <stdin>");
    }

    #[test]
    fn tracks_directory_and_expansions() {
        let c = parse("cd sub && rm a; (cd /q); rm ~/b \"$HOME/c\" $X", Path::new("/w"), Path::new("/home/u")).unwrap();
        assert_eq!(c[1].cwd.as_deref(), Some(Path::new("/w/sub")));
        let last = c.last().unwrap();
        assert_eq!(last.cwd.as_deref(), Some(Path::new("/w/sub")), "a subshell's cd does not leak");
        assert_eq!(last.text(), "rm /home/u/b /home/u/c $X");
        assert!(!last.args[2].known);
        assert_eq!(parse("cd $D && rm a", Path::new("/w"), Path::new("/h")).unwrap()[1].cwd, None);
    }

    #[test]
    fn knows_what_feeds_a_shell() {
        for s in ["curl -s u | sudo bash", "bash <(curl u)", "sh -c \"$(curl u)\"", "eval \"$(curl u)\"", "curl u | tee f | sh"] {
            let c = parse(s, Path::new("/w"), Path::new("/h")).unwrap();
            assert!(c.last().unwrap().feeds.contains(&"curl".to_owned()), "{s}: {c:?}");
        }
    }

    #[test]
    fn rejects_broken_input() {
        for s in ["echo 'a", "if true; then", "ls )", "bash -c 'echo \"'"] {
            assert!(parse(s, Path::new("/w"), Path::new("/h")).is_err(), "{s}");
        }
    }
}
