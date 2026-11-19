//! Action plumbing for the command surface (the `console` feature): the
//! reversible-action model (undo/redo), the overwrite guard, the `pkexec`
//! elevation wrap, and the small pure helpers that build the shell commands GUI
//! actions run (trash / copy / move / rename / compress) and parse a few inputs
//! (`cd`, search). Kept out of `app.rs` because they're self-contained and pure —
//! the module is gated on `console`, so the per-item `#[cfg]`s aren't repeated.

use std::path::{Path, PathBuf};

use relm4::gtk::{gio, glib, prelude::*};

/// Whether the held clipboard set will be copied or moved on paste.
#[derive(Clone, Copy, PartialEq)]
pub enum ClipMode {
    Copy,
    Move,
}

/// A reversible action as a pair of commands — the `forward` it performs and the
/// `inverse` that reverses it — plus the directories they write to (the same in
/// both directions, since reversing touches the same places), so either direction
/// elevates via `pkexec` when needed. Undo runs the inverse, redo re-runs the
/// forward; an entry moves between the undo and redo stacks rather than being
/// rebuilt. Committed to a stack only once its command *succeeds*, so a failed or
/// polkit-cancelled run changes neither stack.
#[derive(Debug, Clone)]
pub(crate) struct Reversible {
    pub forward: String,
    pub inverse: String,
    pub write_dirs: Vec<PathBuf>,
    /// The overwrite check for **redoing** (the paths `forward` creates), so a redo
    /// re-decides against the *current* filesystem instead of replaying blindly.
    pub redo_check: OverwriteCheck,
    /// The overwrite check for **undoing** (the paths `inverse` creates) — the
    /// symmetric guard, so an undo (an `mv` back) can't silently clobber either.
    pub undo_check: OverwriteCheck,
}

/// Whether running a command direction could overwrite, and if so which paths to
/// re-check first. `Skip` = it can't clobber (trash / `rmdir` / restore / trashing
/// a copy); `Targets` = the paths this direction *creates*, checked for existence
/// so we ask Replace/Cancel before clobbering anything that appeared since. Symmetric
/// across forward (the dialog at issue time), redo, and undo — the one promise
/// "the app never silently overwrites on copy/move" holds in every direction.
#[derive(Debug, Clone)]
pub(crate) enum OverwriteCheck {
    Skip,
    Targets(Vec<PathBuf>),
}

impl OverwriteCheck {
    /// The subset of the target paths that already exist (an empty result ⇒ run
    /// without prompting).
    pub(crate) fn conflicts(&self) -> Vec<PathBuf> {
        match self {
            OverwriteCheck::Skip => Vec::new(),
            OverwriteCheck::Targets(paths) => {
                paths.iter().filter(|p| p.exists()).cloned().collect()
            }
        }
    }
}

/// What a finished command means for the undo/redo stacks (carried through
/// execution and applied on completion, so the move between stacks is gated on the
/// command actually succeeding).
#[derive(Debug, Clone)]
pub(crate) enum UndoCommit {
    /// A fresh forward action: on success it becomes undoable and starts a new
    /// branch (the redo stack is cleared); on failure, nothing changes.
    Action(Reversible),
    /// An undo just ran: on success the entry becomes redoable; on failure it goes
    /// back onto the undo stack (the world didn't change, so it's still undoable).
    Undo(Reversible),
    /// A redo just ran: success → undoable again; failure → back onto the redo stack.
    Redo(Reversible),
}

/// Single-quote `s` for safe inclusion in a `sh -c` command line, escaping any
/// embedded single quote (`'` → `'\''`). Used to build action commands (trash,
/// etc.) from arbitrary paths.
pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Shell-quote each path and join with spaces — the argument list for an action
/// command (trash / paste / drop).
pub(crate) fn quote_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| shell_quote(&p.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The distinct parent directories of `paths`. Removing, renaming, or trashing an
/// entry modifies its *parent*, so the parent's writability is what an elevation
/// check must look at (not the entry's own).
pub(crate) fn parent_dirs(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = paths
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Whether the current user can create/remove entries in `dir` — GIO
/// `access::can-write`, the same attribute the column padlock surfaces. An absent
/// attribute is treated as writable, so a filesystem that doesn't report it never
/// triggers a gratuitous prompt.
fn dir_user_writable(dir: &Path) -> bool {
    match gio::File::for_path(dir).query_info(
        "access::can-write",
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    ) {
        Ok(info) => !info.has_attribute("access::can-write") || info.boolean("access::can-write"),
        Err(_) => true,
    }
}

/// Wrap an action command in `pkexec` when any directory it writes to isn't
/// user-writable — the padlock-state → elevation tie (P8). So a GUI action on a
/// root-owned location raises a polkit prompt and runs elevated instead of just
/// failing with EACCES.
///
/// `pkexec` (not `sudo`) because the app is a Wayland GUI with no controlling TTY:
/// a polkit agent prompts graphically, whereas `sudo` would block reading a
/// password from a stdin that isn't there. The wrap is the single uniform form
/// `pkexec sh -c '<cmd>'`, which also covers the subshell that `compress` builds;
/// the inner command keeps its `--` and per-path quoting, and the whole command is
/// one shell-quoted argument, so the path-safety invariant survives the wrap.
/// Returns `cmd` unchanged when every write target is already writable.
pub(crate) fn elevate_if_needed(cmd: String, write_dirs: &[PathBuf]) -> String {
    if write_dirs.iter().any(|d| !dir_user_writable(d)) {
        format!("pkexec sh -c {}", shell_quote(&cmd))
    } else {
        cmd
    }
}

/// Where an item at `src` lands when moved/copied *into* `dir` (`dir/<basename>`).
fn dest_path(dir: &Path, src: &Path) -> PathBuf {
    match src.file_name() {
        Some(name) => dir.join(name),
        None => dir.to_path_buf(),
    }
}

/// The paths a copy/move of `srcs` *into* `dir` creates (one per source) — the
/// overwrite-check targets for that direction.
pub(crate) fn dest_targets(srcs: &[PathBuf], dir: &Path) -> Vec<PathBuf> {
    srcs.iter().map(|s| dest_path(dir, s)).collect()
}

/// Inverse of moving `srcs` into `dest`: move each back to where it came from
/// (`dest/<basename>` → original full path). `&&`-chained so a botched step stops
/// the rest rather than cascading.
pub(crate) fn undo_move_into(srcs: &[PathBuf], dest: &Path) -> String {
    srcs.iter()
        .map(|src| {
            format!(
                "mv -- {} {}",
                shell_quote(&dest_path(dest, src).to_string_lossy()),
                shell_quote(&src.to_string_lossy())
            )
        })
        .collect::<Vec<_>>()
        .join(" && ")
}

/// Inverse of copying `srcs` into `dest`: trash the freshly-created copies
/// (`dest/<basename>`). (Like all our deletes this is itself reversible; it can't
/// resurrect a file the copy happened to overwrite — a known limit of
/// command-based undo without snapshots.)
pub(crate) fn undo_copy_into(srcs: &[PathBuf], dest: &Path) -> String {
    let copies: Vec<PathBuf> = srcs.iter().map(|s| dest_path(dest, s)).collect();
    format!("gio trash -- {}", quote_paths(&copies))
}

/// Of the items that would land in `dest` (one per `src`, at `dest/<basename>`),
/// those whose target path already exists — i.e. a copy/move there would overwrite.
pub(crate) fn overwrite_conflicts(srcs: &[PathBuf], dest: &Path) -> Vec<PathBuf> {
    srcs.iter()
        .map(|s| dest_path(dest, s))
        .filter(|p| p.exists())
        .collect()
}

/// Body text for the overwrite confirmation: names the colliding items (a few,
/// then elided) and warns the replace can't be undone.
pub(crate) fn overwrite_body(conflicts: &[PathBuf]) -> String {
    let names: Vec<String> = conflicts
        .iter()
        .take(5)
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    let mut list = names.join(", ");
    if conflicts.len() > names.len() {
        list.push_str(", …");
    }
    let head = if conflicts.len() == 1 {
        format!("“{list}” already exists here.")
    } else {
        format!("{} items already exist here: {list}.", conflicts.len())
    };
    format!("{head} Replacing overwrites them — this can’t be undone.")
}

/// Inverse of trashing `targets`: restore each from the trash to where it came
/// from. `gio trash --restore` only takes a `trash:///` URI, not an original path,
/// so we look the URI up at restore time — `gio trash --list` is tab-separated
/// `uri<TAB>original-path`, so a POSIX `read` loop matches each target's original
/// path exactly (robust to spaces/metacharacters) and restores its URI. One pipeline
/// per target, `;`-joined.
pub(crate) fn undo_trash(targets: &[PathBuf]) -> String {
    targets
        .iter()
        .map(|p| {
            // IFS is a literal tab; `$rest` is the (possibly tab-containing) path.
            format!(
                "gio trash --list | while IFS='\t' read -r u rest; do \
                 [ \"$rest\" = {} ] && gio trash --restore \"$u\"; done",
                shell_quote(&p.to_string_lossy())
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Byte cap on a search subprocess's stream. A search is unbounded (`grep . /`,
/// `find /`), and we buffer stdout into one `String` before the row cap applies —
/// so without a cap a match-everything search could OOM at ingestion, before the
/// model's `MAX_ROWS` ever bites. Stop after this many bytes and close the pipe
/// (the producer gets `EPIPE` and exits); the truncation shows in the results title.
pub(crate) const MAX_SEARCH_BYTES: usize = 8 * 1024 * 1024; // 8 MiB

/// Read a subprocess stream to the end (or `max_bytes`, whichever comes first) as
/// a lossy-UTF-8 string. Returns `(text, truncated)`; on truncation the stream is
/// closed so the producer gets `EPIPE` and stops rather than blocking on a full pipe.
/// The bytes are decoded once at the end, so a character split across two reads
/// stays whole; a truncated read is cut back to a character boundary.
pub(crate) async fn read_stream_capped(
    stream: Option<gio::InputStream>,
    max_bytes: usize,
) -> (String, bool) {
    let mut buf: Vec<u8> = Vec::new();
    let mut truncated = false;
    if let Some(stream) = stream {
        loop {
            match stream.read_bytes_future(8192, glib::Priority::DEFAULT).await {
                Ok(bytes) if !bytes.is_empty() => {
                    buf.extend_from_slice(&bytes);
                    if buf.len() >= max_bytes {
                        truncated = true;
                        break;
                    }
                }
                _ => break,
            }
        }
        // Close the pipe so a still-running producer gets EPIPE (rather than
        // blocking once the pipe buffer fills) — this is what bounds the search.
        let _ = stream.close(gio::Cancellable::NONE);
    }
    let mut carry = Utf8Carry::default();
    let mut out = carry.push(&buf);
    if !truncated {
        out.push_str(&carry.finish()); // a genuinely incomplete tail → U+FFFD
    }
    (out, truncated)
}

/// Incremental UTF-8 decoding for a byte stream read in chunks: a character split
/// across two chunks is held back and completed by the next, instead of each half
/// becoming U+FFFD. Invalid bytes still decode to U+FFFD.
#[derive(Default)]
pub(crate) struct Utf8Carry {
    pending: Vec<u8>,
}

impl Utf8Carry {
    /// Decode `bytes` (after any held-back partial character), holding back an
    /// incomplete character at the end.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let (valid, after) = rest.split_at(e.valid_up_to());
                    out.push_str(std::str::from_utf8(valid).expect("validated prefix"));
                    match e.error_len() {
                        // Invalid bytes: replace and carry on.
                        Some(n) => {
                            out.push('\u{fffd}');
                            rest = &after[n..];
                        }
                        // An incomplete character at the end: keep it for later.
                        None => {
                            rest = after;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        out
    }

    /// End of stream: a held-back partial character is invalid → U+FFFD.
    pub(crate) fn finish(&mut self) -> String {
        let out = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        out
    }
}

/// If `cmd` is a recognised search, return the shell command to run for it
/// (grep/rg/ag/find/fd as typed; `locate`/`plocate` as typed — an *index-backed*
/// filename search over the whole machine, answered from the plocate DB rather than
/// a live walk; `glob PAT` → `find . -name PAT`). Its output is routed to the results
/// pane rather than the transcript.
pub(crate) fn search_command(cmd: &str) -> Option<String> {
    let trimmed = cmd.trim();
    let tool = trimmed.split_whitespace().next().unwrap_or("");
    match tool {
        "grep" | "rg" | "ag" | "find" | "fd" | "fdfind" | "locate" | "plocate" | "mlocate" => {
            Some(trimmed.to_string())
        }
        "glob" => {
            let pat = trimmed[tool.len()..].trim();
            (!pat.is_empty()).then(|| format!("find . -name {}", shell_quote(pat)))
        }
        _ => None,
    }
}

/// A free path in `dir` for a new item named `stem`+`ext` — `stem.ext`, then
/// `stem 2.ext`, `stem 3.ext`, … skipping anything that already exists.
pub(crate) fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut name = format!("{stem}{ext}");
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("{stem} {n}{ext}");
        n += 1;
    }
    dir.join(name)
}

/// Whether `mise` is on PATH (commands run through `mise exec` for per-directory
/// declared env when it is).
pub(crate) fn mise_on_path() -> bool {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| dir.join("mise").is_file()))
        .unwrap_or(false)
}

/// Recognise a plain `cd` — bare, or with exactly one literal word (unquoted with
/// optional backslash escapes, or wholly '…'/"…" quoted) — and resolve its target
/// against `cwd`, so the console can navigate the browser instead of running a
/// subprocess. Returns `None` for anything else, which then runs in `sh` as typed:
/// a compound line (`cd build && make`), several words, expansions (`$HOME`,
/// globs, `~user`), `cd -` and options.
pub(crate) fn parse_cd(cmd: &str, cwd: &Path) -> Option<PathBuf> {
    let cmd = cmd.trim();
    let rest = cmd.strip_prefix("cd")?;
    if rest.is_empty() {
        return Some(glib::home_dir());
    }
    if !rest.starts_with([' ', '\t']) {
        return None; // `cdrom`, `cd;…`
    }
    let arg = cd_word(rest.trim())?;
    if arg.starts_with('-') || (arg.starts_with('~') && arg != "~" && !arg.starts_with("~/")) {
        return None;
    }
    let arg = arg.as_str();
    let target = if arg == "~" {
        glib::home_dir()
    } else if let Some(rest) = arg.strip_prefix("~/") {
        glib::home_dir().join(rest)
    } else if arg.starts_with('/') {
        PathBuf::from(arg)
    } else {
        cwd.join(arg)
    };
    // canonicalize resolves `..`/symlinks; fall back to the raw join if the path
    // doesn't exist (the browser will just show an empty column).
    Some(target.canonicalize().unwrap_or(target))
}

/// `word` as one literal shell word, or `None` if it is several words or holds
/// anything the shell would expand or treat as syntax. A leading bare `~` is kept
/// for the caller to resolve.
fn cd_word(word: &str) -> Option<String> {
    for q in ['\'', '"'] {
        if let Some(inner) = word.strip_prefix(q) {
            let inner = inner.strip_suffix(q)?;
            let special: &[char] = if q == '"' { &['"', '$', '`', '\\'] } else { &['\''] };
            return (!inner.contains(special)).then(|| inner.to_string());
        }
    }
    let mut out = String::new();
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            ' ' | '\t' | '\n' | '\'' | '"' | '$' | '`' | ';' | '&' | '|' | '<' | '>' | '('
            | ')' | '*' | '?' | '[' | ']' | '{' | '}' | '#' | '!' => return None,
            _ => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn only_cd_is_recognised() {
        assert!(parse_cd("ls -la", Path::new("/tmp")).is_none());
        assert!(parse_cd("grep cd foo", Path::new("/tmp")).is_none());
        assert!(parse_cd("cd", Path::new("/tmp")).is_some());
        assert!(parse_cd("cd ..", Path::new("/tmp")).is_some());
    }

    #[test]
    fn cd_with_more_than_one_word_runs_in_sh() {
        assert_eq!(parse_cd("cd build && make", Path::new("/tmp")), None);
    }

    #[test]
    fn stream_read_keeps_a_char_split_across_reads() {
        // `read_stream_capped` reads 8192 bytes at a time; put a 2-byte `é` across
        // the first boundary.
        let mut data = vec![b'a'; 8191];
        data.extend_from_slice("é".as_bytes());
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
        let (text, truncated) = glib::MainContext::new()
            .block_on(read_stream_capped(Some(stream.upcast()), 1 << 20));
        assert!(!truncated);
        let tail: String = text.chars().rev().take(2).collect();
        assert!(text.ends_with('é') && !text.contains('\u{fffd}'), "tail: {tail:?}");
        assert_eq!(text.len(), 8193);
    }

    #[test]
    fn stream_read_cap_cuts_at_a_char_boundary() {
        let data = "é".repeat(10_000).into_bytes(); // 20 000 bytes
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
        let (text, truncated) =
            glib::MainContext::new().block_on(read_stream_capped(Some(stream.upcast()), 8193));
        assert!(truncated);
        assert!(!text.contains('\u{fffd}'));
        assert!(text.chars().all(|c| c == 'é'));
    }

    #[test]
    fn utf8_carry_joins_split_chars() {
        let bytes = "aé€😀b".as_bytes();
        // Every split point, including mid-char ones, decodes to the same text.
        for cut in 0..=bytes.len() {
            let mut carry = Utf8Carry::default();
            let mut out = carry.push(&bytes[..cut]);
            out.push_str(&carry.push(&bytes[cut..]));
            out.push_str(&carry.finish());
            assert_eq!(out, "aé€😀b", "cut at {cut}");
        }
        // Invalid bytes still become U+FFFD, and a dangling lead byte at the end
        // is flushed by `finish`.
        let mut carry = Utf8Carry::default();
        assert_eq!(carry.push(b"a\xffb\xe2\x82"), "a\u{fffd}b");
        assert_eq!(carry.finish(), "\u{fffd}");
    }

    #[test]
    fn cd_takes_one_plain_word() {
        let cwd = Path::new("/tmp");
        assert_eq!(parse_cd("cd a; ls", cwd), None);
        assert_eq!(parse_cd("cd a b", cwd), None);
        assert_eq!(parse_cd("cd $HOME", cwd), None);
        assert_eq!(parse_cd("cd -", cwd), None);
        assert_eq!(parse_cd("cd ~other", cwd), None);
        assert_eq!(parse_cd("cd \"a\"b", cwd), None);
        assert_eq!(parse_cd("cd\tnope-dir", cwd), Some(PathBuf::from("/tmp/nope-dir")));
        assert_eq!(parse_cd("cd 'my dir'", cwd), Some(PathBuf::from("/tmp/my dir")));
        assert_eq!(parse_cd("cd \"my dir\"", cwd), Some(PathBuf::from("/tmp/my dir")));
        assert_eq!(parse_cd("cd my\\ dir", cwd), Some(PathBuf::from("/tmp/my dir")));
        assert_eq!(parse_cd("cd ~", cwd), Some(glib::home_dir()));
        assert_eq!(parse_cd("cdrom", cwd), None);
    }

    #[test]
    fn cd_resolves_relative_against_cwd() {
        assert_eq!(
            parse_cd("cd does-not-exist", Path::new("/tmp")),
            Some(PathBuf::from("/tmp/does-not-exist"))
        );
    }

    #[test]
    fn search_recognises_tools_and_index_and_glob() {
        // Live-search tools and the index-backed locate pass through verbatim.
        assert_eq!(search_command("rg foo").as_deref(), Some("rg foo"));
        assert_eq!(search_command("locate report.pdf").as_deref(), Some("locate report.pdf"));
        assert_eq!(search_command("plocate -i notes").as_deref(), Some("plocate -i notes"));
        // `glob PAT` is sugar for a name-find; an empty pattern isn't a search.
        assert_eq!(search_command("glob *.rs").as_deref(), Some("find . -name '*.rs'"));
        assert!(search_command("glob").is_none());
        // Ordinary commands aren't searches.
        assert!(search_command("ls -la").is_none());
    }

    #[test]
    fn undo_move_reverses_each_item_to_its_origin() {
        let srcs = [PathBuf::from("/a/x.txt"), PathBuf::from("/b/y.txt")];
        let dest = Path::new("/dest");
        assert_eq!(
            undo_move_into(&srcs, dest),
            "mv -- '/dest/x.txt' '/a/x.txt' && mv -- '/dest/y.txt' '/b/y.txt'"
        );
    }

    #[test]
    fn undo_copy_trashes_the_made_copies() {
        let srcs = [PathBuf::from("/a/x.txt")];
        assert_eq!(
            undo_copy_into(&srcs, Path::new("/dest")),
            "gio trash -- '/dest/x.txt'"
        );
    }

    #[test]
    fn undo_trash_matches_original_path_and_quotes_safely() {
        let cmd = undo_trash(&[PathBuf::from("/home/me/a b.txt")]);
        assert!(cmd.contains("gio trash --list"));
        assert!(cmd.contains("[ \"$rest\" = '/home/me/a b.txt' ]"));
        assert!(cmd.contains("gio trash --restore \"$u\""));
    }

    #[test]
    fn overwrite_conflicts_flags_only_existing_targets() {
        let dir = std::env::temp_dir().join(format!("se_conflict_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("here.txt"), b"x").unwrap();
        let srcs = [
            PathBuf::from("/elsewhere/here.txt"),
            PathBuf::from("/elsewhere/new.txt"),
        ];
        let conflicts = overwrite_conflicts(&srcs, &dir);
        assert_eq!(conflicts, vec![dir.join("here.txt")]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn overwrite_body_singular_and_plural() {
        let one = overwrite_body(&[PathBuf::from("/a/x.txt")]);
        assert!(one.contains("“x.txt” already exists"));
        assert!(one.contains("can’t be undone"));
        let many = overwrite_body(&[PathBuf::from("/a/x"), PathBuf::from("/a/y")]);
        assert!(many.contains("2 items already exist"));
    }
}
