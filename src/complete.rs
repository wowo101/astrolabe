// SPDX-License-Identifier: MPL-2.0
//! Tab-completion logic for the console input (the `console` feature): the token
//! under the cursor, and candidates for it — **command names** in command
//! position, **paths** elsewhere. No GTK, so it's unit-testable; the popup UI and
//! buffer edits live in `completion.rs`.
//!
//! Tokens are read the way `sh` reads words: unquoted space/tab/newline and the
//! operators `; | & ( ) < >` split them; `'…'`, `"…"` and backslash escapes keep a
//! word together. A candidate's replacement is quoted back in the style the user
//! started (bare words get backslash escapes; an open quote is continued, and closed
//! when the item is finished), so `my file.txt` or `$(x)` inserts as a literal name.
//!
//! Flag/sub-command completion is out of scope (it needs per-command knowledge — a
//! future `carapace`-if-present layer).

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

/// The token being completed.
#[derive(Debug, PartialEq)]
pub struct Token {
    /// Byte offset in the line where the token starts (as typed).
    pub start: usize,
    /// The token as typed, from `start` to the cursor (quotes and escapes kept).
    pub raw: String,
    /// The token's shell value: quotes removed, escapes resolved.
    pub text: String,
    /// The quote still open at the cursor and its byte offset within `raw`.
    pub open_quote: Option<(char, usize)>,
    /// The token is the command word of its simple command (first word of the
    /// line, or after `|`, `;`, `&`, `(`, ignoring leading `NAME=value`s).
    pub command_position: bool,
    /// The command word of the simple command this argument belongs to.
    pub command: Option<String>,
}

/// The token under `cursor` (a byte offset, clamped down to a char boundary).
pub fn token_at(line: &str, cursor: usize) -> Token {
    let mut cursor = cursor.min(line.len());
    while !line.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let before = &line[..cursor];

    // Current word state.
    let mut start = 0;
    let mut text = String::new();
    let mut in_word = false;
    let mut quote: Option<(char, usize)> = None;
    // Current simple command: its command word, once seen.
    let mut command: Option<String> = None;

    let mut chars = before.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if let Some((q, _)) = quote {
            if c == q {
                quote = None;
            } else if q == '"' && c == '\\' {
                match chars.peek() {
                    Some(&(_, n)) if matches!(n, '$' | '`' | '"' | '\\') => {
                        text.push(n);
                        chars.next();
                    }
                    Some(&(_, '\n')) => {
                        chars.next();
                    }
                    _ => text.push('\\'),
                }
            } else {
                text.push(c);
            }
            continue;
        }
        let separator = matches!(c, ' ' | '\t' | '\n');
        let operator = matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>');
        if separator || operator {
            if in_word {
                if command.is_none() && !is_assignment(&text) {
                    command = Some(std::mem::take(&mut text));
                }
                text.clear();
                in_word = false;
            }
            // A command separator starts a new simple command; a redirection
            // (`<`, `>`) belongs to the current one.
            if matches!(c, ';' | '|' | '&' | '(' | ')') {
                command = None;
            }
            continue;
        }
        if !in_word {
            in_word = true;
            start = i;
        }
        match c {
            '\'' | '"' => quote = Some((c, i - start)),
            '\\' => match chars.next() {
                Some((_, '\n')) | None => {}
                Some((_, n)) => text.push(n),
            },
            _ => text.push(c),
        }
    }
    if !in_word {
        start = cursor;
        text.clear();
    }
    let command_position = command.is_none();
    Token {
        start,
        raw: before[start..].to_string(),
        text,
        open_quote: quote,
        command_position,
        command,
    }
}

/// A `NAME=value` word — an assignment prefix, not the command word.
fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            let mut chars = name.chars();
            matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
                && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
        }
        None => false,
    }
}

/// One completion: the full token text to put in place of the typed token, plus
/// what to show and how it behaves when accepted.
#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    /// Replaces the typed token (`Token::raw`), already shell-quoted. A directory
    /// ends in `/` with any open quote left open, so completion can continue into it.
    pub replacement: String,
    /// The bare name (basename / command), with a trailing `/` for a directory.
    pub display: String,
    pub is_dir: bool,
}

/// Candidate completions for `token`. Command names use `commands`; everything
/// else lists the filesystem relative to `cwd` (through `dirs`, a listing cache).
/// `dirs_only` restricts path matches to directories (for commands like `cd`).
pub fn candidates(
    token: &Token,
    cwd: &Path,
    commands: &[String],
    dirs_only: bool,
    dirs: &mut DirCache,
) -> Vec<Completion> {
    // A command with a slash (`./x`, `/usr/bin/x`) is a path, not a bare name.
    if token.command_position && !token.text.contains('/') {
        commands
            .iter()
            .filter(|c| c.starts_with(&token.text))
            .map(|c| Completion {
                replacement: replacement(token, c, false),
                display: c.clone(),
                is_dir: false,
            })
            .collect()
    } else {
        path_candidates(token, cwd, dirs_only, dirs)
    }
}

/// Commands whose path arguments are directories — their completion should offer
/// only directories. (`cd`/`pushd` navigate; `rmdir` removes empty dirs.)
pub fn wants_directory(command: &str) -> bool {
    matches!(command, "cd" | "pushd" | "rmdir")
}

/// Filesystem candidates for a path token, e.g. `src/ma` → `src/main.rs`.
/// Hidden entries are offered only when the prefix itself starts with `.`.
fn path_candidates(token: &Token, cwd: &Path, dirs_only: bool, dirs: &mut DirCache) -> Vec<Completion> {
    // Split the token's value into the directory part and the basename prefix.
    let (dir_typed, prefix) = match token.text.rfind('/') {
        Some(i) => (&token.text[..=i], &token.text[i + 1..]),
        None => ("", token.text.as_str()),
    };
    let base = resolve_dir(dir_typed, cwd);
    let include_hidden = prefix.starts_with('.');
    dirs.listing(&base)
        .iter()
        .filter(|e| e.name.starts_with(prefix))
        .filter(|e| include_hidden || !e.name.starts_with('.'))
        .filter(|e| !dirs_only || e.is_dir)
        .map(|e| Completion {
            replacement: replacement(token, &e.name, e.is_dir),
            display: if e.is_dir { format!("{}/", e.name) } else { e.name.clone() },
            is_dir: e.is_dir,
        })
        .collect()
}

/// The token text that completes `token` to `name`: the typed directory part kept
/// as typed, then `name` quoted in the token's style — a bare word escaped with
/// backslashes, or an open quote continued (and closed unless `is_dir`, which keeps
/// it open and appends `/` so completion can continue inside).
fn replacement(token: &Token, name: &str, is_dir: bool) -> String {
    let raw = &token.raw;
    // Every `/` in the raw text (quoted, escaped or bare) is a `/` in the value,
    // so the last one in `raw` ends the typed directory part.
    let base_start = raw.rfind('/').map(|i| i + 1).unwrap_or(0);
    let mut out = raw[..base_start].to_string();
    match token.open_quote {
        Some((q, at)) => {
            // A quote opened inside the basename is re-opened before the name (the
            // name replaces everything typed after the directory part).
            if at >= base_start {
                out.push(q);
            }
            out.push_str(&quote_inside(name, q));
            if is_dir {
                out.push('/');
            } else {
                out.push(q);
            }
        }
        None => {
            out.push_str(&escape_bare(name));
            if is_dir {
                out.push('/');
            }
        }
    }
    out
}

/// `name` as a bare shell word: specials backslash-escaped. A name holding a
/// newline (which a backslash can't escape — it continues the line) is
/// single-quoted instead.
pub fn escape_bare(name: &str) -> String {
    if name.contains('\n') {
        return format!("'{}'", quote_inside(name, '\''));
    }
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(
            c,
            ' ' | '\t' | '\'' | '"' | '\\' | '$' | '`' | '&' | '|' | ';' | '<' | '>' | '(' | ')'
                | '*' | '?' | '[' | ']' | '{' | '}' | '!' | '#' | '~'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `name` as it must appear between `q` quotes.
fn quote_inside(name: &str, q: char) -> String {
    if q == '\'' {
        // Nothing escapes inside single quotes: close, emit an escaped quote, reopen.
        name.replace('\'', "'\\''")
    } else {
        let mut out = String::with_capacity(name.len());
        for c in name.chars() {
            if matches!(c, '"' | '\\' | '$' | '`') {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }
}

/// Resolve a typed directory part to a real path: `~` → home, absolute as-is,
/// else relative to `cwd`. Empty means `cwd` itself.
fn resolve_dir(dir_typed: &str, cwd: &Path) -> PathBuf {
    if dir_typed.is_empty() {
        return cwd.to_path_buf();
    }
    if let Some(rest) = dir_typed.strip_prefix('~') {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest.trim_start_matches('/'));
        }
    }
    if dir_typed.starts_with('/') {
        PathBuf::from(dir_typed)
    } else {
        cwd.join(dir_typed)
    }
}

/// One directory entry as completion sees it.
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    /// A directory, or a symlink to one.
    pub is_dir: bool,
}

/// Recently listed directories, re-read only when the directory's mtime changes —
/// so a keystroke costs one `stat`, not a `read_dir` + sort of the whole directory.
/// (A directory's mtime moves whenever an entry is added, removed or renamed.)
#[derive(Default)]
pub struct DirCache {
    map: HashMap<PathBuf, (Option<SystemTime>, Rc<Vec<DirEntry>>)>,
    order: VecDeque<PathBuf>,
}

/// How many directory listings `DirCache` keeps.
const DIR_CACHE_CAP: usize = 16;

impl DirCache {
    /// `dir`'s entries sorted by name (empty if unreadable).
    pub fn listing(&mut self, dir: &Path) -> Rc<Vec<DirEntry>> {
        let mtime = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
        if let Some((cached, list)) = self.map.get(dir) {
            if mtime.is_some() && *cached == mtime {
                return list.clone();
            }
        }
        let list = Rc::new(read_listing(dir));
        if self.map.insert(dir.to_path_buf(), (mtime, list.clone())).is_none() {
            self.order.push_back(dir.to_path_buf());
            if self.order.len() > DIR_CACHE_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
        list
    }
}

fn read_listing(dir: &Path) -> Vec<DirEntry> {
    let mut out: Vec<DirEntry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            let is_dir = match entry.file_type() {
                Ok(t) if t.is_symlink() => entry.path().is_dir(),
                Ok(t) => t.is_dir(),
                Err(_) => false,
            };
            DirEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The command-position candidates: executables in a set of directories plus the
/// app's intercepted built-ins (`cd`, `export`, `unset`). Rescanned only when the
/// directory list or one of the directories' mtimes changes (a tool installed or
/// removed), so it stays current without a per-keystroke scan.
#[derive(Default)]
pub struct CommandCache {
    signature: Vec<(PathBuf, Option<SystemTime>)>,
    commands: Rc<Vec<String>>,
}

impl CommandCache {
    pub fn commands(&mut self, dirs: &[PathBuf]) -> Rc<Vec<String>> {
        let signature: Vec<(PathBuf, Option<SystemTime>)> = dirs
            .iter()
            .map(|d| (d.clone(), std::fs::metadata(d).and_then(|m| m.modified()).ok()))
            .collect();
        if signature != self.signature || self.commands.is_empty() {
            self.commands = Rc::new(scan_commands(dirs));
            self.signature = signature;
        }
        self.commands.clone()
    }
}

/// The directories on the process `PATH`.
pub fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default()
}

fn scan_commands(dirs: &[PathBuf]) -> Vec<String> {
    let mut cmds = BTreeSet::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if is_executable(&entry) {
                cmds.insert(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    for builtin in ["cd", "export", "s", "search", "unset"] {
        cmds.insert(builtin.to_string());
    }
    cmds.into_iter().collect()
}

#[cfg(unix)]
fn is_executable(entry: &std::fs::DirEntry) -> bool {
    use std::os::unix::fs::PermissionsExt;
    entry
        .metadata()
        .map(|m| !m.is_dir() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().map(|t| !t.is_dir()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(line: &str) -> Token {
        token_at(line, line.len())
    }

    #[test]
    fn token_under_cursor() {
        let t = token_at("cp file", 7);
        assert_eq!(t.text, "file");
        assert_eq!(t.start, 3);
        assert!(!t.command_position);
        assert_eq!(t.command.as_deref(), Some("cp"));

        let t = token_at("cp", 2);
        assert_eq!(t.text, "cp");
        assert_eq!(t.start, 0);
        assert!(t.command_position);

        // Cursor mid-line completes only up to the cursor.
        let t = token_at("ls foo bar", 6);
        assert_eq!(t.text, "foo");

        // Leading whitespace: still command position.
        let t = token_at("   l", 4);
        assert!(t.command_position);
        assert_eq!(t.text, "l");

        // After a trailing space: an empty token at the cursor.
        let t = tok("ls ");
        assert_eq!((t.start, t.text.as_str()), (3, ""));
        assert!(!t.command_position);
    }

    #[test]
    fn nbsp_is_part_of_a_word_not_a_split_point() {
        // U+00A0 is two bytes; splitting after it used to slice mid-char and panic.
        // `sh` splits only on space/tab/newline, so it belongs to the word.
        let line = "cat a\u{a0}b";
        let t = token_at(line, line.len());
        assert_eq!(t.text, "a\u{a0}b");
        assert_eq!(t.start, 4);
        // A cursor inside a multi-byte char is clamped, not a panic.
        let _ = token_at(line, 6);
    }

    #[test]
    fn escaped_space_stays_in_the_token() {
        let line = "cat my\\ fi";
        assert_eq!(token_at(line, line.len()).text, "my fi");
    }

    #[test]
    fn quotes_keep_a_word_together() {
        let t = tok("cat \"my fi");
        assert_eq!(t.text, "my fi");
        assert_eq!(t.start, 4);
        assert_eq!(t.open_quote, Some(('"', 0)));
        let t = tok("cat 'it''s'x");
        assert_eq!(t.text, "itsx");
        assert_eq!(t.open_quote, None);
        // Inside double quotes a backslash escapes only $ ` " \.
        assert_eq!(tok("echo \"a\\$b\\x").text, "a$b\\x");
    }

    #[test]
    fn operators_start_a_new_command() {
        let t = tok("ls | gr");
        assert!(t.command_position);
        assert_eq!(t.text, "gr");
        let t = tok("make && cd sr");
        assert!(!t.command_position);
        assert_eq!(t.command.as_deref(), Some("cd"));
        // An assignment prefix isn't the command word.
        let t = tok("FOO=1 car");
        assert!(t.command_position);
        // A redirection target is an argument, not a new command.
        assert!(!tok("sort > ou").command_position);
    }

    #[test]
    fn replacements_are_shell_quoted() {
        let bare = tok("cat my");
        assert_eq!(replacement(&bare, "my file.txt", false), "my\\ file.txt");
        assert_eq!(replacement(&bare, "$(rm x)", false), "\\$\\(rm\\ x\\)");
        assert_eq!(replacement(&bare, "a\nb", false), "'a\nb'");
        // The typed dir part is kept verbatim (so `~/` stays expandable).
        let t = tok("cat ~/my");
        assert_eq!(replacement(&t, "my dir", true), "~/my\\ dir/");
        // An open double quote is continued and closed on a finished item.
        let t = tok("cat \"my");
        assert_eq!(replacement(&t, "my \"x\".txt", false), "\"my \\\"x\\\".txt\"");
        // …and left open for a directory, so completion continues inside it.
        assert_eq!(replacement(&t, "my dir", true), "\"my dir/");
        let t = tok("cat \"my dir/fi");
        assert_eq!(replacement(&t, "file", false), "\"my dir/file\"");
        // Single quotes: an embedded quote closes, escapes and reopens.
        let t = tok("cat 'it");
        assert_eq!(replacement(&t, "it's", false), "'it'\\''s'");
        // A quote opened mid-word is re-opened before the whole name.
        let t = tok("cat ab\"c");
        assert_eq!(replacement(&t, "abcd", false), "\"abcd\"");
        // The typed text is a prefix of its replacement when the styles agree,
        // so the UI can show just the remainder.
        let t = tok("cat my\\ f");
        assert!(replacement(&t, "my file", false).starts_with(&t.raw));
    }

    #[test]
    fn path_and_command_candidates() {
        let dir = std::env::temp_dir().join(format!("se_complete_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("alpha.txt"), b"").unwrap();
        std::fs::write(dir.join("apple.txt"), b"").unwrap();
        std::fs::write(dir.join("a b.txt"), b"").unwrap();
        std::fs::write(dir.join(".hidden"), b"").unwrap();
        let mut cache = DirCache::default();
        let reps = |got: Vec<Completion>| got.into_iter().map(|c| c.replacement).collect::<Vec<_>>();

        // Arg position → path completion, prefix "a"; a name with a space is escaped.
        let got = reps(candidates(&tok("ls a"), &dir, &[], false, &mut cache));
        assert_eq!(got, vec!["a\\ b.txt", "alpha.txt", "apple.txt"]);

        // Empty prefix lists non-hidden, dirs get a trailing slash.
        let got = candidates(&tok("ls "), &dir, &[], false, &mut cache);
        let sub = got.iter().find(|c| c.is_dir).unwrap();
        assert_eq!((sub.replacement.as_str(), sub.display.as_str()), ("sub/", "sub/"));
        assert!(!got.iter().any(|c| c.display.starts_with('.'))); // hidden excluded

        // Dot prefix reveals hidden.
        let got = reps(candidates(&tok("ls ."), &dir, &[], false, &mut cache));
        assert!(got.contains(&".hidden".to_string()));

        // dirs_only keeps only directories (for `cd` & co.).
        let got = reps(candidates(&tok("cd "), &dir, &[], true, &mut cache));
        assert_eq!(got, vec!["sub/"]);
        assert!(wants_directory("cd") && !wants_directory("grep"));

        // The listing is cached until the directory changes.
        std::fs::write(dir.join("avocado"), b"").unwrap();
        let got = reps(candidates(&tok("ls av"), &dir, &[], false, &mut cache));
        assert_eq!(got, vec!["avocado"]);

        // Command position → command names.
        let cmds = vec!["cargo".to_string(), "cat".to_string(), "ls".to_string()];
        let got = reps(candidates(&tok("ca"), &dir, &cmds, false, &mut cache));
        assert_eq!(got, vec!["cargo", "cat"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_cache_rescans_when_a_dir_changes() {
        let dir = std::env::temp_dir().join(format!("se_cmds_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cache = CommandCache::default();
        let dirs = vec![dir.clone()];
        assert!(!cache.commands(&dirs).contains(&"newtool".to_string()));
        let tool = dir.join("newtool");
        std::fs::write(&tool, b"#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(cache.commands(&dirs).contains(&"newtool".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
