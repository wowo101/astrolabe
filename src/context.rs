// SPDX-License-Identifier: MPL-2.0
//! Per-directory **contexts** (the `console` feature). A context is the state a
//! location carries: its **env overrides** (its command history lives with the
//! console). Navigating between directories is navigating between contexts.
//!
//! Env **inherits down the tree** — a command in `/a/b` sees `/a`'s overrides,
//! and `/a/b`'s own overrides win. A line that only sets or unsets env
//! (`export A=1 B=2`, bare `A=1`, `unset A B`) is folded into the directory's
//! context instead of being run, because each command is its own `sh -c` (no
//! persistent shell — that's a future backend behind this same seam). Values are
//! read with sh quoting: `$NAME`/`${NAME}` expand against the effective env at
//! set-time (so `export PATH=$PATH:/x` works) except inside single quotes or after
//! a backslash. A line with anything else — an operator (`&&`, `;`, `|`, …), a
//! command substitution, a following command — runs in `sh` unchanged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A directory's env overrides: `Some(v)` sets `KEY=v`, `None` masks it (unset),
/// even shadowing an inherited or process value.
type Overrides = HashMap<String, Option<String>>;

#[derive(Default)]
pub struct Contexts {
    env: HashMap<PathBuf, Overrides>,
}

/// An env mutation recognised in a typed line.
#[derive(Debug, PartialEq)]
pub enum EnvOp {
    /// Set a variable; the value is expanded when the op is applied.
    Set(String, Value),
    Unset(String),
}

/// An assignment's value as typed, split by quoting so expansion can honour it.
#[derive(Debug, PartialEq, Default)]
pub struct Value(Vec<Seg>);

#[derive(Debug, PartialEq)]
enum Seg {
    /// Unquoted or double-quoted text: `$NAME` expands.
    Expand(String),
    /// Single-quoted or backslash-escaped text: taken literally.
    Literal(String),
}

impl Value {
    /// The value with `$NAME`/`${NAME}` expanded via `lookup` (unset → empty).
    pub fn expand(&self, lookup: impl Fn(&str) -> Option<String>) -> String {
        self.0
            .iter()
            .map(|seg| match seg {
                Seg::Expand(s) => expand(s, &lookup),
                Seg::Literal(s) => s.clone(),
            })
            .collect()
    }
}

impl Contexts {
    pub fn new() -> Self {
        Self::default()
    }

    /// If `cmd` only sets/unsets env, fold it into `dir`'s context and return
    /// `true` (the caller doesn't run it); otherwise `false`. Assignments apply in
    /// order, so `export A=1 B=$A` sees the new `A`.
    pub fn fold(&mut self, dir: &Path, cmd: &str) -> bool {
        let Some(ops) = parse_env_ops(cmd) else {
            return false;
        };
        for op in ops {
            let (key, value) = match op {
                EnvOp::Set(k, v) => {
                    let value = v.expand(|var| self.effective(dir, var));
                    (k, Some(value))
                }
                EnvOp::Unset(k) => (k, None),
            };
            self.env.entry(dir.to_path_buf()).or_default().insert(key, value);
        }
        true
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

/// Recognise a line that only mutates env: `export NAME=VALUE …` (a bare `NAME`
/// is accepted and changes nothing — every override is already exported),
/// `unset NAME …`, or one or more bare `NAME=VALUE` words with nothing after them
/// (`NAME=v cmd` is a per-command prefix, so it runs). `None` for anything else,
/// including any unquoted operator, redirection, command substitution, comment,
/// option flag or unterminated quote — those run in `sh` as typed.
pub fn parse_env_ops(cmd: &str) -> Option<Vec<EnvOp>> {
    let words = split_words(cmd)?;
    let (first, rest) = words.split_first()?;
    match plain(first).as_deref() {
        Some("export") if !rest.is_empty() => {
            let mut ops = Vec::new();
            for w in rest {
                match assignment(w) {
                    Some(op) => ops.push(op),
                    None if plain(w).is_some_and(|n| is_ident(&n)) => {}
                    None => return None,
                }
            }
            Some(ops)
        }
        Some("unset") if !rest.is_empty() => {
            let names = rest.iter().skip_while(|w| plain(w).as_deref() == Some("-v"));
            names
                .map(|w| plain(w).filter(|n| is_ident(n)).map(EnvOp::Unset))
                .collect()
        }
        _ => words.iter().map(assignment).collect(),
    }
}

/// A word as sh would read it: segments by quoting, each flagged `bare` when it
/// was neither quoted nor escaped (only bare text can hold an assignment's `NAME=`).
#[derive(Debug, Default)]
struct Word {
    segs: Vec<(Seg, bool)>,
}

impl Word {
    fn push(&mut self, c: char, literal: bool, bare: bool) {
        match self.segs.last_mut() {
            Some((Seg::Literal(s), b)) if literal && *b == bare => s.push(c),
            Some((Seg::Expand(s), b)) if !literal && *b == bare => s.push(c),
            _ => {
                let s = c.to_string();
                self.segs.push((if literal { Seg::Literal(s) } else { Seg::Expand(s) }, bare));
            }
        }
    }
}

/// Split `cmd` into sh words, or `None` if it holds anything this fold doesn't
/// model: unquoted `; & | < > ( )`, a newline, a backtick or `$(` anywhere
/// outside single quotes, a `#` starting a word, or an unterminated quote.
fn split_words(cmd: &str) -> Option<Vec<Word>> {
    let mut words = Vec::new();
    let mut word: Option<Word> = None;
    let mut chars = cmd.trim().chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => {
                if let Some(w) = word.take() {
                    words.push(w);
                }
            }
            ';' | '&' | '|' | '<' | '>' | '(' | ')' | '\n' | '`' => return None,
            '#' if word.is_none() => return None,
            '\'' => {
                let w = word.get_or_insert_with(Word::default);
                w.segs.push((Seg::Literal(String::new()), false));
                loop {
                    match chars.next()? {
                        '\'' => break,
                        n => w.push(n, true, false),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_with(Word::default);
                w.segs.push((Seg::Expand(String::new()), false));
                loop {
                    match chars.next()? {
                        '"' => break,
                        '`' => return None,
                        '$' if chars.peek() == Some(&'(') => return None,
                        '\\' => match chars.peek() {
                            Some(&n) if matches!(n, '$' | '`' | '"' | '\\') => {
                                chars.next();
                                w.push(n, true, false);
                            }
                            _ => w.push('\\', false, false),
                        },
                        n => w.push(n, false, false),
                    }
                }
            }
            '\\' => {
                let n = chars.next()?;
                word.get_or_insert_with(Word::default).push(n, true, false);
            }
            '$' if chars.peek() == Some(&'(') => return None,
            _ => word.get_or_insert_with(Word::default).push(c, false, true),
        }
    }
    if let Some(w) = word {
        words.push(w);
    }
    Some(words)
}

/// The word's text if it is entirely bare (unquoted, unescaped) — a command name,
/// option or variable name.
fn plain(word: &Word) -> Option<String> {
    match word.segs.as_slice() {
        [(Seg::Expand(s), true)] => Some(s.clone()),
        _ => None,
    }
}

/// `NAME=value` with `NAME=` in bare text → a `Set`; `None` if not an assignment.
/// A bare `~` opening the value is the home directory, as in sh.
fn assignment(word: &Word) -> Option<EnvOp> {
    let ((Seg::Expand(head), true), tail) = word.segs.split_first()? else {
        return None;
    };
    let (name, value_head) = head.split_once('=')?;
    if !is_ident(name) {
        return None;
    }
    let mut segs = Vec::new();
    if !value_head.is_empty() {
        let home = std::env::var("HOME").ok();
        match (value_head.strip_prefix('~'), home) {
            (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', ':']) => {
                segs.push(Seg::Literal(home));
                if !rest.is_empty() {
                    segs.push(Seg::Expand(rest.to_string()));
                }
            }
            _ => segs.push(Seg::Expand(value_head.to_string())),
        }
    }
    segs.extend(tail.iter().map(|(seg, _)| match seg {
        Seg::Expand(s) => Seg::Expand(s.clone()),
        Seg::Literal(s) => Seg::Literal(s.clone()),
    }));
    Some(EnvOp::Set(name.to_string(), Value(segs)))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The ops of `cmd` with values expanded against an empty env (`$X` → "").
    fn ops(cmd: &str) -> Option<Vec<(String, Option<String>)>> {
        parse_env_ops(cmd).map(|ops| {
            ops.into_iter()
                .map(|op| match op {
                    EnvOp::Set(k, v) => (k, Some(v.expand(|n| (n == "X").then(|| "x".into())))),
                    EnvOp::Unset(k) => (k, None),
                })
                .collect()
        })
    }

    fn set(k: &str, v: &str) -> (String, Option<String>) {
        (k.into(), Some(v.into()))
    }

    #[test]
    fn parses_export_unset_and_bare() {
        assert_eq!(ops("export FOO=bar"), Some(vec![set("FOO", "bar")]));
        assert_eq!(ops("  export X=\"a b\" "), Some(vec![set("X", "a b")]));
        assert_eq!(ops("unset FOO"), Some(vec![("FOO".into(), None)]));
        assert_eq!(ops("FOO=bar"), Some(vec![set("FOO", "bar")]));
        assert_eq!(ops("FOO="), Some(vec![set("FOO", "")]));
    }

    #[test]
    fn several_assignments_and_names() {
        assert_eq!(ops("export A=1 B=2"), Some(vec![set("A", "1"), set("B", "2")]));
        assert_eq!(ops("A=1 B=2"), Some(vec![set("A", "1"), set("B", "2")]));
        assert_eq!(
            ops("unset A B"),
            Some(vec![("A".into(), None), ("B".into(), None)])
        );
        assert_eq!(ops("unset -v A"), Some(vec![("A".into(), None)]));
        // `export NAME` (no value) changes nothing but is still env-only.
        assert_eq!(ops("export A B=1"), Some(vec![set("B", "1")]));
    }

    #[test]
    fn quoting_controls_expansion() {
        assert_eq!(ops("export A='$X'"), Some(vec![set("A", "$X")]));
        assert_eq!(ops("export A=\"$X\""), Some(vec![set("A", "x")]));
        assert_eq!(ops("export A=\\$X"), Some(vec![set("A", "$X")]));
        assert_eq!(ops("export A=$X'$X'\"$X\""), Some(vec![set("A", "x$Xx")]));
        assert_eq!(ops("export A=\"a\\\"b\""), Some(vec![set("A", "a\"b")]));
        let home = std::env::var("HOME").unwrap();
        assert_eq!(ops("P=~/bin"), Some(vec![set("P", &format!("{home}/bin"))]));
        assert_eq!(ops("P='~'/bin"), Some(vec![set("P", "~/bin")]));
    }

    #[test]
    fn operators_are_not_folded() {
        assert_eq!(ops("export A=1 && make"), None);
        assert_eq!(ops("A=1; make"), None);
        assert_eq!(ops("export A=$(date)"), None);
        assert_eq!(ops("export A=`date`"), None);
        assert_eq!(ops("export A=\"$(date)\""), None);
        assert_eq!(ops("export A=1 > f"), None);
        assert_eq!(ops("export A='unterminated"), None);
        // …but operators inside quotes are just text.
        assert_eq!(ops("export A='x && y'"), Some(vec![set("A", "x && y")]));
    }

    #[test]
    fn leaves_real_commands_alone() {
        // A per-command env prefix runs, not a persistent set.
        assert_eq!(ops("FOO=bar make"), None);
        assert_eq!(ops("ls -la"), None);
        assert_eq!(ops("export"), None);
        assert_eq!(ops("export -p"), None);
        assert_eq!(ops("unset -f fn"), None);
        assert_eq!(ops("1BAD=x"), None); // invalid identifier
        assert_eq!(ops("\"A\"=1"), None); // a quoted name isn't an assignment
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
    fn fold_applies_in_order_and_inherits() {
        let mut c = Contexts::new();
        assert!(c.fold(Path::new("/a"), "export K=parent"));
        assert!(c.fold(Path::new("/a/b"), "export K=child J=$K"));
        assert!(!c.fold(Path::new("/a/b"), "export L=1 && make"));
        let ov = c.overrides_for(Path::new("/a/b"));
        // parent first, child last (child wins when applied in order).
        assert_eq!(ov.first(), Some(&("K", Some("parent"))));
        assert_eq!(c.effective(Path::new("/a/b"), "K"), Some("child".into()));
        assert_eq!(c.effective(Path::new("/a/b"), "J"), Some("child".into()));
        assert_eq!(c.effective(Path::new("/a"), "K"), Some("parent".into()));
        assert_eq!(c.effective(Path::new("/a/b"), "L"), None);
        assert!(c.fold(Path::new("/a/b"), "unset K"));
        assert_eq!(c.effective(Path::new("/a/b"), "K"), None);
    }
}
