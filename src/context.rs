//! Per-directory **contexts** (the `console` feature). A context is the state a
//! location carries: today its **env overrides** (and, later, its command
//! history). Navigating between directories is navigating between contexts.
//!
//! Env **inherits down the tree** — a command in `/a/b` sees `/a`'s overrides,
//! and `/a/b`'s own overrides win. Setting env (`export`, bare `NAME=VALUE`) or
//! `unset` is folded into the directory's context instead of being run, because
//! each command is its own `sh -c` (no persistent shell — that's a future
//! backend behind this same seam). Variable references in a value are expanded
//! against the effective env at set-time, so `export PATH=$PATH:/x` works.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A directory's env overrides: `Some(v)` sets `KEY=v`, `None` masks it (unset),
/// even shadowing an inherited or process value.
type Overrides = HashMap<String, Option<String>>;

#[derive(Default)]
pub struct Contexts {
    env: HashMap<PathBuf, Overrides>,
}

/// An env mutation recognised in a typed command (folded into a context).
#[derive(Debug, PartialEq)]
pub enum EnvOp {
    Set(String, String),
    Unset(String),
}

impl Contexts {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold an env op into `dir`'s context.
    pub fn apply(&mut self, dir: &Path, op: EnvOp) {
        let overrides = self.env.entry(dir.to_path_buf()).or_default();
        match op {
            EnvOp::Set(k, v) => overrides.insert(k, Some(v)),
            EnvOp::Unset(k) => overrides.insert(k, None),
        };
    }

    /// Overrides applying to a command in `dir`: each ancestor's, shallowest
    /// first, then `dir`'s — so a deeper context's value wins. Apply them in
    /// order onto a launcher that already inherits the process env.
    pub fn overrides_for<'a>(&'a self, dir: &Path) -> Vec<(&'a str, Option<&'a str>)> {
        let mut chain: Vec<&Path> = dir.ancestors().collect();
        chain.reverse(); // root → dir
        let mut out = Vec::new();
        for d in chain {
            if let Some(overrides) = self.env.get(d) {
                for (k, v) in overrides {
                    out.push((k.as_str(), v.as_deref()));
                }
            }
        }
        out
    }

    /// The effective value of `var` for a command in `dir` — the process env with
    /// the inherited + local overrides applied. Used to expand `$var` at set-time.
    pub fn effective(&self, dir: &Path, var: &str) -> Option<String> {
        let mut value = std::env::var(var).ok();
        for (k, v) in self.overrides_for(dir) {
            if k == var {
                value = v.map(str::to_owned);
            }
        }
        value
    }
}

/// Recognise an env mutation in a typed command — `export NAME=VALUE`,
/// `unset NAME`, or a bare `NAME=VALUE` (a *single* assignment; `NAME=v cmd` is a
/// per-command prefix, not a persistent set, so it's left to run). Surrounding
/// quotes on the value are stripped. Returns `None` for anything else.
pub fn parse_env_op(cmd: &str) -> Option<EnvOp> {
    let t = cmd.trim();
    if let Some(rest) = t.strip_prefix("export ") {
        let (name, value) = rest.trim().split_once('=')?;
        return is_ident(name).then(|| EnvOp::Set(name.to_string(), unquote(value)));
    }
    if let Some(rest) = t.strip_prefix("unset ") {
        let name = rest.trim();
        return is_ident(name).then(|| EnvOp::Unset(name.to_string()));
    }
    // Bare assignment only when it's the whole command (no trailing command).
    if !t.contains(char::is_whitespace) {
        if let Some((name, value)) = t.split_once('=') {
            return is_ident(name).then(|| EnvOp::Set(name.to_string(), unquote(value)));
        }
    }
    None
}

/// Expand `$NAME` and `${NAME}` in `value` via `lookup` (unset → empty), so a set
/// value can reference the effective env. Pure (lookup is injected) for testing.
pub fn expand(value: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        let braced = chars.peek() == Some(&'{');
        if braced {
            chars.next();
        }
        let mut name = String::new();
        while let Some(&n) = chars.peek() {
            let ok = if braced { n != '}' } else { n == '_' || n.is_ascii_alphanumeric() };
            if ok {
                name.push(n);
                chars.next();
            } else {
                break;
            }
        }
        if braced && chars.peek() == Some(&'}') {
            chars.next();
        }
        if name.is_empty() {
            out.push('$'); // a lone `$` is literal
        } else {
            out.push_str(&lookup(&name).unwrap_or_default());
        }
    }
    out
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && (bytes[0] == b'"' || bytes[0] == b'\'') && bytes[bytes.len() - 1] == bytes[0] {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_export_unset_and_bare() {
        assert_eq!(parse_env_op("export FOO=bar"), Some(EnvOp::Set("FOO".into(), "bar".into())));
        assert_eq!(parse_env_op("  export X=\"a b\" "), Some(EnvOp::Set("X".into(), "a b".into())));
        assert_eq!(parse_env_op("unset FOO"), Some(EnvOp::Unset("FOO".into())));
        assert_eq!(parse_env_op("FOO=bar"), Some(EnvOp::Set("FOO".into(), "bar".into())));
    }

    #[test]
    fn leaves_real_commands_alone() {
        // A per-command env prefix runs, not a persistent set.
        assert_eq!(parse_env_op("FOO=bar make"), None);
        assert_eq!(parse_env_op("ls -la"), None);
        assert_eq!(parse_env_op("export"), None);
        assert_eq!(parse_env_op("1BAD=x"), None); // invalid identifier
    }

    #[test]
    fn expands_variables() {
        let env = |n: &str| match n {
            "PATH" => Some("/usr/bin".to_string()),
            _ => None,
        };
        assert_eq!(expand("$PATH:/x", env), "/usr/bin:/x");
        assert_eq!(expand("${PATH}/bin", env), "/usr/bin/bin");
        assert_eq!(expand("no vars", env), "no vars");
        assert_eq!(expand("$MISSING/x", env), "/x");
    }

    #[test]
    fn deeper_context_wins_and_inherits() {
        let mut c = Contexts::new();
        c.apply(Path::new("/a"), EnvOp::Set("K".into(), "parent".into()));
        c.apply(Path::new("/a/b"), EnvOp::Set("K".into(), "child".into()));
        let ov = c.overrides_for(Path::new("/a/b"));
        // parent first, child last (child wins when applied in order).
        assert_eq!(ov.last(), Some(&("K", Some("child"))));
        assert_eq!(c.effective(Path::new("/a/b"), "K"), Some("child".into()));
        assert_eq!(c.effective(Path::new("/a"), "K"), Some("parent".into()));
    }
}
