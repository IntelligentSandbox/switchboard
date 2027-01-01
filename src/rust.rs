//! What deserves a second look in a Rust change: facts read from the syntax tree before and after it.
//! Comparing the two versions of each function is sem-core's work, not this module's.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Node, Parser, Tree};

/// One flag. `line` is in the new version, or in the old one if `gone`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flag {
    pub flag: String,
    /// The function, or the dependency.
    pub name: String,
    pub line: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

#[derive(Debug, Default, Clone)]
struct Function {
    line: usize,
    public: bool,
    signature: String,
    test: bool,
    ignored: bool,
    /// Lines of `unsafe`, and of `unwrap` or `expect` outside tests.
    unsafes: Vec<usize>,
    unwraps: Vec<usize>,
}

/// Functions by their full path in the file. What is outside every function is under "".
type Facts = BTreeMap<String, Function>;

pub fn parse(text: &str) -> Option<Tree> {
    let mut p = Parser::new();
    p.set_language(&tree_sitter_rust::LANGUAGE.into()).ok()?;
    p.parse(text, None)
}

pub fn broken(text: &str) -> bool {
    parse(text).is_none_or(|t| t.root_node().has_error())
}

/// `renamed` holds pairs of old and new names, so that a renamed function is not taken for a removed one.
pub fn flags(path: &str, before: Option<&str>, after: Option<&str>, renamed: &[(String, String)]) -> Vec<Flag> {
    let all_tests = path.split('/').any(|p| p == "tests" || p == "benches") || path.ends_with("tests.rs");
    let facts = |text: Option<&str>| {
        let mut out = Facts::new();
        if let Some((text, tree)) = text.and_then(|t| Some((t, parse(t)?))) {
            walk(tree.root_node(), text, "", "", all_tests, &mut out);
        }
        out
    };
    let (old, new) = (facts(before), facts(after));
    let mut out = vec![];
    let none = Function::default();
    let last = |p: &str| p.rsplit("::").next().unwrap_or(p).to_owned();
    // The old version of a function: the one in the same place, or the one it was renamed from.
    let mut kept: BTreeSet<&String> = old.keys().filter(|k| new.contains_key(*k)).collect();
    let mut from: BTreeMap<&String, &String> = kept.iter().map(|k| (*k, *k)).collect();
    for path in new.keys().filter(|k| !old.contains_key(*k)) {
        let was = |o: &String| renamed.iter().any(|(a, b)| *a == last(o) && *b == last(path));
        if let Some(o) = old.keys().find(|o| !kept.contains(o) && was(o)) {
            kept.insert(o);
            from.insert(path, o);
        }
    }
    for (path, f) in &new {
        let prev = from.get(path).and_then(|o| old.get(*o));
        let o = prev.unwrap_or(&none);
        let mut flag = |name: &str, line| out.push(Flag { flag: name.into(), name: last(path), line, gone: false });
        if prev.is_some() && o.public && (o.signature != f.signature || !f.public) {
            flag("signature", f.line);
        }
        if f.test && f.ignored && prev.is_some() && !o.ignored {
            flag("test_ignored", f.line);
        }
        // The last ones are the likeliest to be new. Only the function matters here, so the exact line can be off.
        if f.unsafes.len() > o.unsafes.len() {
            flag("unsafe", *f.unsafes.last().unwrap_or(&f.line));
        }
        if f.unwraps.len() > o.unwraps.len() {
            flag("unwrap", *f.unwraps.last().unwrap_or(&f.line));
        }
    }
    for (path, f) in old.iter().filter(|(k, _)| !kept.contains(k) && !k.is_empty()) {
        let name = if f.test { "test_removed" } else { "public_removed" };
        if f.test || (f.public && after.is_some()) {
            out.push(Flag { flag: name.into(), name: last(path), line: f.line, gone: true });
        }
    }
    out
}

/// `path` names the enclosing items, and `inside` the function they are in, if any.
fn walk(node: Node, text: &str, path: &str, inside: &str, testing: bool, out: &mut Facts) {
    let of = |n: Node| n.utf8_text(text.as_bytes()).unwrap_or_default().to_owned();
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = |n: Node| n.start_position().row + 1;
    let mut attributes: Vec<String> = vec![];
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let (mut path, mut inside, mut testing) = (path.to_owned(), inside.to_owned(), testing);
        let mut enter = |name: String| path = if path.is_empty() { name } else { format!("{path}::{name}") };
        match child.kind() {
            "attribute_item" => {
                attributes.push(of(child));
                continue;
            }
            "line_comment" | "block_comment" => continue,
            "mod_item" => {
                enter(child.child_by_field_name("name").map(of).unwrap_or_default());
                testing |= attributes.iter().any(|a| a.contains("cfg") && a.contains("test") && !a.contains("not("));
            }
            "trait_item" => enter(child.child_by_field_name("name").map(of).unwrap_or_default()),
            "impl_item" => {
                let part = |f| child.child_by_field_name(f).map(|n| flat(&of(n)));
                let kind = part("type").unwrap_or_default();
                enter(part("trait").map_or(kind.clone(), |t| format!("{t} for {kind}")));
            }
            "function_item" | "function_signature_item" => {
                enter(child.child_by_field_name("name").map(of).unwrap_or_default());
                let named = |a: &String, want: &str| {
                    let word = a.trim_start_matches("#[").split(['(', ']', '=']).next().unwrap_or_default().trim().to_owned();
                    word == want || word.ends_with(&format!("::{want}"))
                };
                let end = child.child_by_field_name("body").map_or(child.end_byte(), |b| b.start_byte());
                let test = attributes.iter().any(|a| named(a, "test"));
                testing |= test;
                let mut c = child.walk();
                let public = child.children(&mut c).any(|n| n.kind() == "visibility_modifier" && of(n) == "pub");
                let signature = tight(text.get(child.start_byte()..end).unwrap_or_default());
                out.insert(path.clone(), Function { line: line(child), public, signature, test, ignored: attributes.iter().any(|a| named(a, "ignore")), ..Default::default() });
                inside = path.clone();
            }
            "unsafe" => out.entry(inside.clone()).or_default().unsafes.push(line(child)),
            "identifier" | "field_identifier" if !testing && matches!(of(child).as_str(), "unwrap" | "expect") => {
                // `x.unwrap()` is a call in code, but only loose words inside a macro such as `println!`.
                let call = node.kind() == "field_expression" && node.parent().is_some_and(|p| p.kind() == "call_expression");
                let in_macro = node.kind() == "token_tree"
                    && child.prev_sibling().is_some_and(|p| of(p) == ".")
                    && child.next_sibling().is_some_and(|n| n.kind() == "token_tree");
                if call || in_macro {
                    out.entry(inside.clone()).or_default().unwraps.push(line(child));
                }
            }
            _ => {}
        }
        attributes.clear();
        walk(child, text, &path, &inside, testing, out);
    }
}

/// A signature without its layout, so that breaking it over several lines does not change it.
fn tight(s: &str) -> String {
    let mut out = String::new();
    for word in s.split_whitespace() {
        let name = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if name(out.chars().last()) && name(word.chars().next()) {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.replace(",)", ")").replace(",>", ">")
}

/// Dependencies that a Cargo.toml has now and did not have before.
pub fn dependencies(before: Option<&str>, after: Option<&str>) -> Vec<Flag> {
    let read = |t: Option<&str>| t.and_then(|t| t.parse::<toml::Table>().ok());
    // While the file is being edited it may not be valid, and then nothing can be said.
    let Some(new) = read(after) else { return vec![] };
    let Some(old) = before.map_or(Some(toml::Table::new()), |b| read(Some(b))) else { return vec![] };
    let names = |t: &toml::Table| {
        let mut out = BTreeSet::new();
        let mut tables = vec![t];
        tables.extend(t.get("workspace").and_then(|w| w.as_table()));
        tables.extend(t.get("target").and_then(|t| t.as_table()).into_iter().flat_map(|t| t.values()).filter_map(|v| v.as_table()));
        for t in tables {
            for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
                out.extend(t.get(kind).and_then(|d| d.as_table()).into_iter().flat_map(|d| d.keys().cloned()));
            }
        }
        out
    };
    let had = names(&old);
    let line = |name: &str| after.unwrap_or_default().lines().position(|l| l.trim_start().trim_start_matches('"').starts_with(name) || l.contains(&format!(".{name}]"))).map_or(1, |i| i + 1);
    names(&new).into_iter().filter(|n| !had.contains(n)).map(|n| Flag { flag: "dependency".into(), line: line(&n), name: n, gone: false }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, a: &str, b: &str, renamed: &[(&str, &str)]) -> Vec<String> {
        let renamed: Vec<_> = renamed.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        flags(path, Some(a), Some(b), &renamed).iter().map(|f| format!("{} {} {}", f.flag, f.name, f.line)).collect()
    }

    #[test]
    fn signatures_count_only_if_public() {
        let a = "pub fn a(x: u8) {}\nfn b(x: u8) {}\npub(crate) fn c() {}\nimpl S {\n    pub fn d(&self) { old() }\n}";
        let b = "pub fn a(x: u16) {}\nfn b(x: u16) {}\npub(crate) fn c(y: u8) {}\nimpl S {\n    pub fn d(\n        &self) { new() }\n}";
        assert_eq!(found("src/a.rs", a, b, &[]), ["signature a 1"]);
        assert_eq!(found("src/a.rs", a, "fn b(x: u8) {}\npub fn z(x: u8) {}", &[("a", "z")]), ["signature z 2", "public_removed d 5"]);
        assert_eq!(found("src/a.rs", "pub fn a() {}", "pub(crate) fn a() {}", &[]), ["signature a 1"]);
    }

    #[test]
    fn the_same_name_in_two_places_is_two_functions() {
        let a = "impl A { pub fn new() {} }\nimpl B { pub fn new() {} }";
        let b = "impl A { pub fn new() {} }\nimpl B { pub fn new(x: u8) {} }";
        assert_eq!(found("src/a.rs", a, b, &[]), ["signature new 2"]);
    }

    #[test]
    fn unsafe_and_unwrap_are_read_from_code_and_not_from_text() {
        let a = "fn a() {\n}\n";
        let b = "fn a() {\n    // unsafe unwrap()\n    let s = \"x.unwrap() unsafe\";\n    y.unwrap_or(1);\n}\n";
        assert_eq!(found("src/a.rs", a, b, &[]), [] as [&str; 0]);
        let b = "fn a() {\n    unsafe { f() };\n    x.expect(\"no\");\n}\nunsafe impl Send for S {}";
        assert_eq!(found("src/a.rs", a, b, &[]), ["unsafe  5", "unsafe a 2", "unwrap a 3"]);
        assert_eq!(found("src/a.rs", a, "fn a() { println!(\"{}\", x.unwrap()); }", &[]), ["unwrap a 1"]);
        // One that was there before is not news.
        assert_eq!(found("src/a.rs", "fn a() { x.unwrap(); }", "fn a() { y(); z.unwrap(); }", &[]), [] as [&str; 0]);
    }

    #[test]
    fn tests_may_unwrap_but_not_disappear() {
        let a = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() {}\n    #[tokio::test]\n    async fn two() {}\n    #[test]\n    fn three() {}\n}";
        let b = "#[cfg(test)]\nmod tests {\n    #[test]\n    #[ignore = \"slow\"]\n    fn one() { x.unwrap(); }\n    #[test]\n    fn third() {}\n}";
        assert_eq!(found("src/a.rs", a, b, &[("three", "third")]), ["test_ignored one 5", "test_removed two 6"]);
        assert_eq!(found("tests/e2e.rs", "", "fn help() { x.unwrap(); }", &[]), [] as [&str; 0]);
        assert_eq!(flags("src/a.rs", Some(a), None, &[]).len(), 3);
    }

    #[test]
    fn new_dependencies_in_any_table() {
        let a = "[dependencies]\nserde = \"1\"\n";
        let b = "[dependencies]\nserde = \"2\"\nrand = \"0.9\"\n[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n[dev-dependencies]\nserde = \"2\"\n";
        let names: Vec<_> = dependencies(Some(a), Some(b)).into_iter().map(|f| (f.name, f.line)).collect();
        assert_eq!(names, [("libc".into(), 5), ("rand".into(), 3)]);
        assert!(dependencies(Some(a), Some("[dependencies")).is_empty());
        assert!(dependencies(Some("[dependencies"), Some(b)).is_empty());
    }
}
