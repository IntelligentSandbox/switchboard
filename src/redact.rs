//! Removes known secret patterns before anything reaches the disk.
use regex::{Captures, Regex};
use serde_json::Value;
use std::sync::LazyLock;

/// (label, pattern). If a pattern has a `keep` group, that part survives.
static PATTERNS: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    [
        ("private-key", r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)"),
        ("anthropic-key", r"sk-ant-[A-Za-z0-9_-]{10,}"),
        ("api-key", r"\bsk-(?:proj-)?[A-Za-z0-9_-]{20,}"),
        ("github-token", r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})"),
        ("gitlab-token", r"\bglpat-[A-Za-z0-9_-]{16,}"),
        ("slack-token", r"\bxox[abeoprs]-[A-Za-z0-9-]{10,}"),
        ("aws-key-id", r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b"),
        ("google-key", r"\bAIza[A-Za-z0-9_-]{35}"),
        ("stripe-key", r"\b[rs]k_(?:live|test)_[A-Za-z0-9]{16,}"),
        ("jwt", r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}"),
        ("url-password", r"(?P<keep>\b[a-z][a-z0-9+.-]*://[^\s:/@]+:)[^\s/@]+@"),
        ("auth-header", r"(?i)(?P<keep>\b(?:bearer|basic)\s+)[A-Za-z0-9._~+/=-]{16,}"),
        // NAME=value and "name": "value", where the name says it is a secret.
        (
            "secret",
            r#"(?i)(?P<keep>\b[A-Z0-9_-]*(?:password|passwd|secret|token|api_?key|access_?key|private_?key)["']?\s*[=:]\s*["']?)[^\s"'$<>{}\[\](),;]{8,}"#,
        ),
    ]
    .into_iter()
    .map(|(l, p)| (l, Regex::new(p).expect("built-in pattern")))
    .collect()
});

pub fn text(s: &str) -> String {
    let mut out = s.to_owned();
    for (label, re) in PATTERNS.iter() {
        if re.is_match(&out) {
            out = re
                .replace_all(&out, |c: &Captures| {
                    let whole = c.get(0).expect("group 0");
                    if *label == "secret" && out[whole.end()..].starts_with('(') {
                        return whole.as_str().to_owned(); // code: `token = next_token()`
                    }
                    let keep = c.name("keep").map_or("", |m| m.as_str());
                    let at = if *label == "url-password" { "@" } else { "" };
                    format!("{keep}[redacted:{label}]{at}")
                })
                .into_owned();
        }
    }
    out
}

fn secret_key(k: &str) -> bool {
    let k = k.to_ascii_lowercase().replace('-', "_");
    ["password", "passwd", "secret", "api_key", "apikey", "access_token", "auth_token", "private_key", "authorization"]
        .iter()
        .any(|s| k.ends_with(s))
}

/// Redacts every string in a JSON value, and whole values whose key names a secret.
pub fn json(v: &mut Value) {
    match v {
        Value::String(s) => *s = text(s),
        Value::Array(a) => a.iter_mut().for_each(json),
        Value::Object(o) => {
            for (k, v) in o.iter_mut() {
                match v {
                    Value::String(s) if secret_key(k) && !s.is_empty() => *s = "[redacted:secret]".into(),
                    _ => json(v),
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_known_secrets() {
        // Built from pieces so that secret scanners do not flag this file.
        let cases = [
            format!("export KEY={}{}", "sk-ant-", "api03-abcdefghijklmnop"),
            format!("git clone https://x:{}@github.com/a/b", "hunter2hunter2"),
            format!("curl -H 'Authorization: Bearer {}'", "abcdefghijklmnopqrstuv"),
            format!("{}{}", "ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"),
            format!("DB_PASSWORD={}", "correcthorse"),
            format!("-----BEGIN RSA {} KEY-----\nabc\n-----END RSA {} KEY-----", "PRIVATE", "PRIVATE"),
        ];
        let leaks = ["abcdefghijklmnop", "hunter2", "correcthorse", "\nabc\n"];
        for c in &cases {
            let r = text(c);
            assert!(r.contains("[redacted:"), "{r}");
            assert!(leaks.iter().all(|l| !r.contains(l)), "{r}");
        }
    }

    #[test]
    fn keeps_ordinary_text() {
        for s in ["let token = next_token();", "PASSWORD=$DB_PASS ./run", "max_tokens: 2000", "https://a.b/c?d=e", "tokenizer"] {
            assert_eq!(text(s), s);
        }
    }

    #[test]
    fn redacts_by_key_name_but_not_ids() {
        let mut v = serde_json::json!({"env": {"client_secret": "short"}, "tool_use_id": "toolu_01ABCDEFGHIJKLMNOPQRSTUV"});
        json(&mut v);
        assert_eq!(v["env"]["client_secret"], "[redacted:secret]");
        assert_eq!(v["tool_use_id"], "toolu_01ABCDEFGHIJKLMNOPQRSTUV");
    }
}
