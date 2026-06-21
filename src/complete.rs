//! Tab-completion logic for the console input (the `console` feature): the token
//! under the cursor, and candidates for it — **command names** in command
//! position, **paths** elsewhere. Pure (no GTK), so it's unit-testable; the
//! popup UI and buffer edits live in `console.rs`.
//!
//! Flag/sub-command completion is deliberately out of scope (it needs per-command
//! knowledge — a future `carapace`-if-present layer). Quoting/escaping in the
//! token is a follow-up; today we split on whitespace.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The token being completed: its start **byte** offset in the line, its text,
/// and whether it sits in command position (the first word of the line).
#[derive(Debug, PartialEq)]
pub struct Token {
    pub start: usize,
    pub text: String,
    pub command_position: bool,
}

/// The token under `cursor` (a byte offset): from the last whitespace before the
/// cursor up to it. Command position = only whitespace precedes the token.
pub fn token_at(line: &str, cursor: usize) -> Token {
    let cursor = cursor.min(line.len());
    let before = &line[..cursor];
    let start = before
        .rfind(char::is_whitespace)
        .map(|i| i + 1)
        .unwrap_or(0);
    Token {
        start,
        text: before[start..].to_string(),
        command_position: before[..start].trim().is_empty(),
    }
}

/// Candidate replacements for `token` — the full token text to substitute (dirs
/// keep a trailing `/`). Command names use `commands`; everything else lists the
/// filesystem relative to `cwd`.
pub fn candidates(token: &Token, cwd: &Path, commands: &[String]) -> Vec<String> {
    // A command with a slash (`./x`, `/usr/bin/x`) is a path, not a bare name.
    if token.command_position && !token.text.contains('/') {
        commands
            .iter()
            .filter(|c| c.starts_with(&token.text))
            .cloned()
            .collect()
    } else {
        path_candidates(&token.text, cwd)
    }
}

/// Filesystem candidates for a path token, e.g. `src/ma` → `["src/main.rs"]`.
/// Hidden entries are offered only when the prefix itself starts with `.`.
fn path_candidates(token: &str, cwd: &Path) -> Vec<String> {
    // Split into the directory part (kept verbatim, incl. trailing `/`) and the
    // basename prefix we match on.
    let (dir_typed, prefix) = match token.rfind('/') {
        Some(i) => (&token[..=i], &token[i + 1..]),
        None => ("", token),
    };
    let base = resolve_dir(dir_typed, cwd);
    let include_hidden = prefix.starts_with('.');

    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&base) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) {
                continue;
            }
            if name.starts_with('.') && !include_hidden {
                continue;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let slash = if is_dir { "/" } else { "" };
            out.push(format!("{dir_typed}{name}{slash}"));
        }
    }
    out.sort();
    out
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

/// The longest common prefix of `items` — what Tab fills in when several match.
pub fn common_prefix(items: &[String]) -> String {
    let mut iter = items.iter();
    let Some(first) = iter.next() else {
        return String::new();
    };
    let mut prefix = first.clone();
    for item in iter {
        while !item.starts_with(&prefix) {
            prefix.pop();
            if prefix.is_empty() {
                return prefix;
            }
        }
    }
    prefix
}

/// Executable names on `PATH` plus the app's intercepted built-ins (`cd`,
/// `export`, `unset`) — the command-position candidates. Scanned once by the
/// caller and cached.
pub fn path_commands() -> Vec<String> {
    let mut cmds = BTreeSet::new();
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if is_executable(&entry) {
                    cmds.insert(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
    }
    for builtin in ["cd", "export", "unset"] {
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

    #[test]
    fn token_under_cursor() {
        let t = token_at("cp file", 7);
        assert_eq!(t.text, "file");
        assert_eq!(t.start, 3);
        assert!(!t.command_position);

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
    }

    #[test]
    fn longest_common_prefix() {
        assert_eq!(
            common_prefix(&["main.rs".into(), "make".into()]),
            "ma".to_string()
        );
        assert_eq!(common_prefix(&["only".into()]), "only".to_string());
        assert_eq!(common_prefix(&["a".into(), "b".into()]), "".to_string());
        assert_eq!(common_prefix(&[]), "".to_string());
    }

    #[test]
    fn path_and_command_candidates() {
        let dir = std::env::temp_dir().join(format!("se_complete_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("alpha.txt"), b"").unwrap();
        std::fs::write(dir.join("apple.txt"), b"").unwrap();
        std::fs::write(dir.join(".hidden"), b"").unwrap();

        // Arg position → path completion, prefix "a".
        let tok = Token {
            start: 3,
            text: "a".into(),
            command_position: false,
        };
        let mut got = candidates(&tok, &dir, &[]);
        got.sort();
        assert_eq!(got, vec!["alpha.txt".to_string(), "apple.txt".to_string()]);

        // Empty prefix lists non-hidden, dirs get a trailing slash.
        let tok = Token { start: 0, text: String::new(), command_position: false };
        let got = candidates(&tok, &dir, &[]);
        assert!(got.contains(&"sub/".to_string()));
        assert!(!got.iter().any(|c| c.starts_with('.'))); // hidden excluded

        // Dot prefix reveals hidden.
        let tok = Token { start: 0, text: ".".into(), command_position: false };
        let got = candidates(&tok, &dir, &[]);
        assert!(got.contains(&".hidden".to_string()));

        // Command position → command names.
        let cmds = vec!["cat".to_string(), "cargo".to_string(), "ls".to_string()];
        let tok = Token { start: 0, text: "ca".into(), command_position: true };
        let mut got = candidates(&tok, &dir, &cmds);
        got.sort();
        assert_eq!(got, vec!["cargo".to_string(), "cat".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
