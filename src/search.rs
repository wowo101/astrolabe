// SPDX-License-Identifier: MPL-2.0
//! Indexed search (the `console` feature): the console's `s <words>` (long form
//! `search <words>`), live as you type. A query looks for names and contents
//! below one folder (its *scope*) through two sources at once:
//!
//! - **LocalSearch**, GNOME's indexer (already running on a GNOME desktop),
//!   answers names and full-text contents from its index in ~20–150 ms. It sees
//!   only what it indexes: by default the home folder, minus hidden files and any
//!   folder holding a `.git`, `.hg`, `.nomedia` or `.trackerignore`.
//! - **A live `fd` walk** of the scope finds names the index can't see:
//!   repositories, hidden files while they're shown, anything outside home. It
//!   honours `.gitignore`. Without `fd`, `find` stands in.
//!
//! Each source runs as its own subprocess (`tinysparql query`, `fd`), so a query
//! the next keystroke supersedes is killed, never awaited. Their answers merge
//! into one list, names first and content hits after ([`Merged`]). Content hits
//! arrive ranked but bare; a follow-up query ([`snippets_job`]) fills in a line of
//! matching text for the first [`SNIPPET_LIMIT`]. Listed files of equal size are
//! compared byte for byte off the main thread ([`files_identical`]); identical
//! ones fold into one row that lists the copies ([`Merged::merge_copy`]).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use relm4::gtk::{gio, glib, prelude::*};

use crate::results::ResultRow;

/// Most names one source returns. A one-letter query matches much of the disk;
/// the list is for finding, and a longer query narrows it.
const NAME_LIMIT: usize = 1000;
/// Most content hits returned (ranked by the index's relevance).
const CONTENT_LIMIT: usize = 200;
/// Content hits that get a snippet. The index builds a snippet for every match
/// before it ranks and limits, so asking for them in the ranked query made a
/// common prefix (`the*`, ~12 s over 70 000 files) slow; ranked URLs alone take
/// ~0.1 s, and snippets for the top 20 by URL ~0.5 s.
pub const SNIPPET_LIMIT: usize = 20;
/// The D-Bus name of LocalSearch's SPARQL endpoint.
const LOCALSEARCH: &str = "org.freedesktop.LocalSearch3";
/// Marks our projected rows in `tinysparql query` output, which also prints a
/// `Results:` header and `None` for an empty answer.
const ROW_MARK: &str = "astrolabe:";

/// Where a batch of results came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    IndexNames,
    IndexContents,
    /// Snippets for content hits already listed (rows whose `text` is the line).
    IndexSnippets,
    Walk,
}

impl Source {
    pub fn is_index(self) -> bool {
        !matches!(self, Source::Walk)
    }

    /// Whether its rows are found by name (checked against every word).
    fn by_name(self) -> bool {
        matches!(self, Source::IndexNames | Source::Walk)
    }
}

/// One search: the text as typed, its words, the folder it covers, and whether
/// hidden files count (the show-hidden toggle).
#[derive(Clone, Debug)]
pub struct Query {
    pub text: String,
    words: Vec<String>,
    pub scope: PathBuf,
    pub hidden: bool,
}

impl Query {
    /// `None` when `text` holds no words. The scope is resolved through symlinks:
    /// the index stores real paths.
    pub fn new(text: &str, scope: PathBuf, hidden: bool) -> Option<Self> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let scope = scope.canonicalize().unwrap_or(scope);
        (!words.is_empty()).then(|| Query {
            text: text.trim().to_string(),
            words,
            scope,
            hidden,
        })
    }

    /// The same query over another folder (resolved like [`Query::new`]'s).
    pub fn with_scope(&self, scope: PathBuf) -> Self {
        Query {
            scope: scope.canonicalize().unwrap_or(scope),
            ..self.clone()
        }
    }

    /// Whether `other` asks the same thing: words, folder and hidden files.
    pub fn same_as(&self, other: &Query) -> bool {
        self.text == other.text && self.scope == other.scope && self.hidden == other.hidden
    }

    /// Whether a file name holds every word, in any order, ignoring case.
    fn name_matches(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.words.iter().all(|w| name.contains(w.as_str()))
    }

    /// Whether a path is hidden below the scope (a dot-component under it).
    fn hidden_below_scope(&self, path: &Path) -> bool {
        path.strip_prefix(&self.scope).is_ok_and(|rel| {
            rel.components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        })
    }
}

/// One subprocess to run for a query.
pub struct Job {
    pub source: Source,
    pub argv: Vec<OsString>,
}

/// The subprocesses that answer `q`: the index's names and contents when
/// `tinysparql` is installed, and always a walk of the scope.
pub fn jobs(q: &Query) -> Vec<Job> {
    let mut jobs = Vec::new();
    if let Some(tinysparql) = glib::find_program_in_path("tinysparql") {
        let sparql = |query: String| sparql_argv(&tinysparql, query);
        jobs.push(Job {
            source: Source::IndexNames,
            argv: sparql(names_sparql(q)),
        });
        if let Some(query) = contents_sparql(q) {
            jobs.push(Job {
                source: Source::IndexContents,
                argv: sparql(query),
            });
        }
    }
    jobs.push(Job {
        source: Source::Walk,
        argv: walk_argv(q, glib::find_program_in_path("fd")),
    });
    jobs
}

/// `tinysparql query` asking LocalSearch `query`.
fn sparql_argv(tinysparql: &Path, query: String) -> Vec<OsString> {
    vec![
        tinysparql.into(),
        "query".into(),
        "--dbus-service".into(),
        LOCALSEARCH.into(),
        "--query".into(),
        query.into(),
    ]
}

/// The follow-up asking for snippets of the first [`SNIPPET_LIMIT`] content
/// hits; `None` when there are none (or no full-text words).
pub fn snippets_job(q: &Query, hits: &[Hit]) -> Option<Job> {
    let hits: Vec<ResultRow> = hits
        .iter()
        .take(SNIPPET_LIMIT)
        .map(|h| h.row.clone())
        .collect();
    let hits = &hits;
    let tinysparql = glib::find_program_in_path("tinysparql")?;
    let query = snippets_sparql(q, hits)?;
    Some(Job {
        source: Source::IndexSnippets,
        argv: sparql_argv(&tinysparql, query),
    })
}

/// A SPARQL string literal holding `s`.
fn sparql_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The scope as the `file://` URI the index stores.
fn scope_uri(q: &Query) -> String {
    gio::File::for_path(&q.scope).uri().to_string()
}

/// Names under the scope holding every word. A substring scan of the file-system
/// graph (~150 ms over 70 000 files): the index's full-text match would be faster
/// but finds only word prefixes, and a name search should find `strolab` in
/// `astrolabe`. The `GRAPH` clause keeps the scan to one graph – without it the
/// same query takes 10–35 s.
fn names_sparql(q: &Query) -> String {
    let words: String = q
        .words
        .iter()
        .map(|w| format!(" && CONTAINS(LCASE(?name), {})", sparql_string(w)))
        .collect();
    format!(
        "SELECT DISTINCT ?row WHERE {{ GRAPH tracker:FileSystem {{ \
         ?f a nfo:FileDataObject ; nfo:fileName ?name ; nie:url ?url . \
         FILTER(tracker:uri-is-descendant({scope}, ?url){words}) }} \
         BIND(CONCAT(\"{ROW_MARK}\", ?url) AS ?row) }} LIMIT {NAME_LIMIT}",
        scope = sparql_string(&scope_uri(q)),
    )
}

/// The full-text expression for `q`: each word's letters and digits as a prefix
/// term (`astrolab*`), all required. `None` when no word has any.
fn fts_match(q: &Query) -> Option<String> {
    let terms: Vec<String> = q
        .words
        .iter()
        .flat_map(|w| w.split(|c: char| !c.is_alphanumeric()))
        .filter(|t| !t.is_empty())
        .map(|t| format!("{t}*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// Documents under the scope whose contents match, best first (URLs only; see
/// [`SNIPPET_LIMIT`]).
fn contents_sparql(q: &Query) -> Option<String> {
    let m = fts_match(q)?;
    Some(format!(
        "SELECT ?row WHERE {{ \
         GRAPH tracker:Documents {{ ?ie fts:match {m} ; nie:isStoredAs ?f }} \
         GRAPH tracker:FileSystem {{ ?f nie:url ?url . \
         FILTER(tracker:uri-is-descendant({scope}, ?url)) }} \
         BIND(CONCAT(\"{ROW_MARK}\", ?url) AS ?row) }} \
         ORDER BY DESC(fts:rank(?ie)) LIMIT {CONTENT_LIMIT}",
        m = sparql_string(&m),
        scope = sparql_string(&scope_uri(q)),
    ))
}

/// A one-line snippet around the match for each of the first [`SNIPPET_LIMIT`]
/// `hits`, picked out by URL.
fn snippets_sparql(q: &Query, hits: &[ResultRow]) -> Option<String> {
    let m = fts_match(q)?;
    let urls: Vec<String> = hits
        .iter()
        .take(SNIPPET_LIMIT)
        .map(|r| sparql_string(&gio::File::for_path(&r.path).uri()))
        .collect();
    if urls.is_empty() {
        return None;
    }
    Some(format!(
        "SELECT ?row WHERE {{ \
         GRAPH tracker:FileSystem {{ ?f nie:url ?url . FILTER(?url IN ({urls})) }} \
         GRAPH tracker:Documents {{ ?ie nie:isStoredAs ?f ; fts:match {m} }} \
         BIND(CONCAT(\"{ROW_MARK}\", ?url, \"\\t\", \
         REPLACE(fts:snippet(?ie, \"\", \"\", \"…\", 12), \"[\\\\t\\\\r\\\\n]+\", \" \")) AS ?row) }}",
        urls = urls.join(", "),
        m = sparql_string(&m),
    ))
}

/// The walk: `fd` (when `fd` is its path) for the longest word (the rarest, so
/// the fewest lines to filter), or `find` without it. The other words are
/// checked in [`parse`].
fn walk_argv(q: &Query, fd: Option<PathBuf>) -> Vec<OsString> {
    let word = q
        .words
        .iter()
        .max_by_key(|w| w.chars().count())
        .expect("a query has a word")
        .clone();
    let scope: OsString = q.scope.clone().into();
    if let Some(fd) = fd {
        let mut argv: Vec<OsString> = vec![
            fd.into(),
            "--fixed-strings".into(),
            "--ignore-case".into(),
            "--absolute-path".into(),
            "--color=never".into(),
            format!("--max-results={}", NAME_LIMIT * 4).into(),
        ];
        if q.hidden {
            argv.push("--hidden".into());
        }
        argv.extend(["--".into(), word.into(), scope]);
        argv
    } else {
        let mut argv: Vec<OsString> = vec!["find".into(), scope, "-mindepth".into(), "1".into()];
        if !q.hidden {
            argv.extend(["-name".into(), ".*".into(), "-prune".into(), "-o".into()]);
        }
        let glob = format!("*{}*", glob_escape(&word));
        argv.extend(["-iname".into(), glob.into(), "-print".into()]);
        argv
    }
}

/// `s` with the glob metacharacters `find -name` would expand escaped.
fn glob_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// One result from a source, with the file's size when it's a non-empty regular
/// file (the first test for an identical copy).
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub row: ResultRow,
    pub size: Option<u64>,
}

/// A source's output as result rows: index rows decoded from their URIs, walk
/// lines as paths; names checked against every word, hidden paths dropped unless
/// shown. Rows naming a file that no longer exists are dropped (the index can lag
/// a deletion). Touches the disk – run it off the main thread.
pub fn parse(source: Source, stdout: &str, q: &Query) -> Vec<Hit> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for line in stdout.lines() {
        let (path, text) = if source.is_index() {
            let Some(row) = line.trim_start().strip_prefix(ROW_MARK) else {
                continue;
            };
            let (uri, snippet) = row.split_once('\t').unwrap_or((row, ""));
            let Some(path) = gio::File::for_uri(uri).path() else {
                continue;
            };
            (path, snippet.trim().to_string())
        } else {
            let line = line.trim_end_matches('\n');
            if line.is_empty() {
                continue;
            }
            // fd marks a directory with a trailing `/`.
            let trimmed = line
                .strip_suffix('/')
                .filter(|p| !p.is_empty())
                .unwrap_or(line);
            (PathBuf::from(trimmed), String::new())
        };
        if source.by_name() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            if !q.name_matches(&name) {
                continue;
            }
        }
        if !q.hidden && q.hidden_below_scope(&path) {
            continue;
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let size = (meta.is_file() && meta.len() > 0).then_some(meta.len());
        rows.push(Hit {
            size,
            row: ResultRow {
                path,
                line: None,
                text,
                copies: Vec::new(),
            },
        });
    }
    if source.by_name() {
        rank_names(&mut rows, q);
    }
    rows
}

/// A newly listed file is compared with at most this many listed files of its
/// size.
const MAX_SAME_SIZE: usize = 8;

/// Files bigger than this aren't compared: two whole reads of a large file to
/// merge one row isn't worth the disk.
const COMPARE_LIMIT: u64 = 256 << 20;
/// Bytes compared per step.
const COMPARE_BLOCK: usize = 64 * 1024;

/// Whether `a` and `b` hold the same bytes. Files on network or FUSE mounts
/// aren't read (a whole-file read over the uplink, or a hung mount holding a
/// worker), nor files over [`COMPARE_LIMIT`]. The last block is compared first –
/// versions of one document usually differ there, so a mismatch costs a block –
/// then everything in step, stopping at the first difference or once `stop` is
/// set (the search was superseded). A file changed during the read (size or
/// modification time) doesn't count as identical.
pub fn files_identical(a: &Path, b: &Path, stop: &AtomicBool) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let stamp = |p: &Path| {
        let m = std::fs::metadata(p).ok()?;
        m.is_file().then(|| (m.len(), m.modified().ok()))
    };
    let (Some(sa), Some(sb)) = (stamp(a), stamp(b)) else {
        return false;
    };
    let len = sa.0;
    if len != sb.0
        || len > COMPARE_LIMIT
        || crate::thumbnails::on_remote_fs(a)
        || crate::thumbnails::on_remote_fs(b)
    {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let (mut ba, mut bb) = (vec![0u8; COMPARE_BLOCK], vec![0u8; COMPARE_BLOCK]);
    let mut same_block = |fa: &mut std::fs::File, fb: &mut std::fs::File, n: usize| {
        fa.read_exact(&mut ba[..n]).is_ok()
            && fb.read_exact(&mut bb[..n]).is_ok()
            && ba[..n] == bb[..n]
    };
    // The tail first.
    let tail = len.min(COMPARE_BLOCK as u64);
    let from = SeekFrom::Start(len - tail);
    if fa.seek(from).is_err()
        || fb.seek(from).is_err()
        || !same_block(&mut fa, &mut fb, tail as usize)
    {
        return false;
    }
    if fa.rewind().is_err() || fb.rewind().is_err() {
        return false;
    }
    let mut left = len;
    while left > 0 {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let n = left.min(COMPARE_BLOCK as u64) as usize;
        if !same_block(&mut fa, &mut fb, n) {
            return false;
        }
        left -= n as u64;
    }
    // Both ended where their size said, and neither changed meanwhile.
    let at_end = |f: &mut std::fs::File| matches!(f.read(&mut [0u8; 1]), Ok(0));
    at_end(&mut fa) && at_end(&mut fb) && stamp(a) == Some(sa) && stamp(b) == Some(sb)
}

/// Best names first: an exact name, then one starting with the first word, then
/// shallower paths, then alphabetical.
fn rank_names(rows: &mut [Hit], q: &Query) {
    let first = &q.words[0];
    let whole = q.words.join(" ");
    rows.sort_by_cached_key(|Hit { row: r, .. }| {
        let name = r
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let stem = name.split('.').next().unwrap_or("").to_string();
        (
            !(name == whole || stem == whole),
            !name.starts_with(first.as_str()),
            r.path.components().count(),
            r.path.clone(),
        )
    });
}

/// A change to the results list: at `pos`, remove `remove` rows, then insert
/// `add`.
#[derive(Debug, PartialEq)]
pub struct Splice {
    pub pos: u32,
    pub remove: u32,
    pub add: Vec<ResultRow>,
}

/// The merged answer to one query: names (each source's batch appended as it
/// arrives, so rows already on screen never move), then content hits whose file
/// isn't already a name hit. Edits come back as [`Splice`]s to apply to the list
/// in order.
#[derive(Default)]
pub struct Merged {
    names: Vec<ResultRow>,
    contents: Vec<ResultRow>,
    paths: HashSet<PathBuf>,
    /// Listed files by size: a newly listed file is compared with these.
    by_size: HashMap<u64, Vec<PathBuf>>,
}

/// What adding a batch changed: the list edits, and pairs of listed files of
/// equal size to compare (see [`Merged::merge_copy`]).
#[derive(Debug, Default, PartialEq)]
pub struct Added {
    pub splices: Vec<Splice>,
    pub compare: Vec<(PathBuf, PathBuf)>,
}

impl Merged {
    pub fn add(&mut self, source: Source, hits: Vec<Hit>) -> Added {
        if source == Source::IndexSnippets {
            let rows = hits.into_iter().map(|h| h.row).collect();
            return Added {
                splices: self.fill_snippets(rows),
                compare: Vec::new(),
            };
        }
        let sizes: HashMap<PathBuf, u64> = hits
            .iter()
            .filter_map(|h| Some((h.row.path.clone(), h.size?)))
            .collect();
        let rows: Vec<ResultRow> = hits.into_iter().map(|h| h.row).collect();
        let splices = self.add_rows(source, rows);
        // Each newly listed file is compared with the listed files of its size.
        let mut compare = Vec::new();
        for splice in &splices {
            for row in &splice.add {
                let Some(&size) = sizes.get(&row.path) else {
                    continue;
                };
                let same = self.by_size.entry(size).or_default();
                if same.contains(&row.path) {
                    continue; // a content hit moving up to the names
                }
                // A crowd of equal sizes (small generated files) would make
                // pairs by the square; comparing with the first few still
                // catches a copy of a typical document.
                compare.extend(
                    same.iter()
                        .take(MAX_SAME_SIZE)
                        .map(|p| (p.clone(), row.path.clone())),
                );
                same.push(row.path.clone());
            }
        }
        Added { splices, compare }
    }

    fn add_rows(&mut self, source: Source, rows: Vec<ResultRow>) -> Vec<Splice> {
        let room = crate::results::MAX_ROWS.saturating_sub(self.names.len() + self.contents.len());
        if source == Source::IndexContents {
            let pos = self.len() as u32;
            let add: Vec<ResultRow> = rows
                .into_iter()
                .filter(|r| self.paths.insert(r.path.clone()))
                .take(room)
                .collect();
            self.contents.extend(add.iter().cloned());
            return if add.is_empty() {
                Vec::new()
            } else {
                vec![Splice {
                    pos,
                    remove: 0,
                    add,
                }]
            };
        }
        let mut splices = Vec::new();
        let mut add = Vec::new();
        for row in rows {
            let holder = self
                .contents
                .iter()
                .position(|c| c.path == row.path || c.copies.contains(&row.path));
            if let Some(i) = holder {
                // A content hit whose name (or a copy's) matches too moves up to
                // the names whole: snippet, copies and all.
                let moved = self.contents.remove(i);
                splices.push(Splice {
                    pos: (self.names.len() + i) as u32,
                    remove: 1,
                    add: Vec::new(),
                });
                add.push(moved);
            } else if add.len() < room + splices.len() && self.paths.insert(row.path.clone()) {
                add.push(row);
            }
        }
        if !add.is_empty() {
            splices.push(Splice {
                pos: self.names.len() as u32,
                remove: 0,
                add: add.clone(),
            });
            self.names.extend(add);
        }
        splices
    }

    /// Give listed rows the snippets in `rows` (by path), each replaced in place.
    fn fill_snippets(&mut self, rows: Vec<ResultRow>) -> Vec<Splice> {
        let mut splices = Vec::new();
        for snippet in rows.into_iter().filter(|r| !r.text.is_empty()) {
            let at = self
                .names
                .iter_mut()
                .chain(self.contents.iter_mut())
                .enumerate()
                .find(|(_, r)| r.path == snippet.path && r.text.is_empty());
            if let Some((pos, row)) = at {
                row.text = snippet.text;
                splices.push(Splice {
                    pos: pos as u32,
                    remove: 1,
                    add: vec![row.clone()],
                });
            }
        }
        splices
    }

    /// `a` and `b` hold the same bytes: list them as one row, the one higher in
    /// the list, naming the other (and its copies) as copies. Nothing changes if
    /// either is no longer a row of its own (already merged).
    pub fn merge_copy(&mut self, a: &Path, b: &Path) -> Vec<Splice> {
        let pos = |m: &Merged, p: &Path| m.rows().position(|r| r.path == p);
        let (Some(pa), Some(pb)) = (pos(self, a), pos(self, b)) else {
            return Vec::new();
        };
        let (keep, gone) = if pa < pb { (a, pb) } else { (b, pa) };
        let removed = if gone < self.names.len() {
            self.names.remove(gone)
        } else {
            self.contents.remove(gone - self.names.len())
        };
        for same in self.by_size.values_mut() {
            same.retain(|p| p != &removed.path);
        }
        let at = pos(self, keep).expect("the kept row is listed");
        let row = if at < self.names.len() {
            &mut self.names[at]
        } else {
            let n = self.names.len();
            &mut self.contents[at - n]
        };
        row.copies.push(removed.path);
        row.copies.extend(removed.copies);
        row.copies.sort();
        if row.text.is_empty() {
            row.text = removed.text;
        }
        vec![
            Splice {
                pos: gone as u32,
                remove: 1,
                add: Vec::new(),
            },
            Splice {
                pos: at as u32,
                remove: 1,
                add: vec![row.clone()],
            },
        ]
    }

    pub fn names(&self) -> usize {
        self.names.len()
    }

    /// Every file found, copies included.
    pub fn files(&self) -> usize {
        self.rows().map(|r| 1 + r.copies.len()).sum()
    }

    pub fn contents(&self) -> usize {
        self.contents.len()
    }

    pub fn len(&self) -> usize {
        self.names.len() + self.contents.len()
    }

    /// Every row, in list order.
    pub fn rows(&self) -> impl Iterator<Item = &ResultRow> {
        self.names.iter().chain(&self.contents)
    }
}

/// The console verbs that search: `s` and its long form `search`.
pub fn is_verb(word: &str) -> bool {
    matches!(word, "s" | "search")
}

/// `s <words>` or `search <words>`: the words to search for, below the current
/// folder. `None` for anything else (`searchd x`, a bare `s`).
pub fn parse_verb(cmd: &str) -> Option<&str> {
    let cmd = cmd.trim_start();
    let (verb, rest) = cmd.split_once([' ', '\t'])?;
    let words = rest.trim();
    (is_verb(verb) && !words.is_empty()).then_some(words)
}

/// The scope as a short label: `~/Documents`, `~`, or the full path.
pub fn scope_label(scope: &Path) -> String {
    let home = glib::home_dir();
    match scope.strip_prefix(&home) {
        Ok(rel) if rel.as_os_str().is_empty() => "~".to_string(),
        Ok(rel) => format!("~/{}", rel.display()),
        Err(_) => scope.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str, scope: &str) -> Query {
        Query::new(text, PathBuf::from(scope), false).unwrap()
    }

    /// Rows as a source's hits of unknown size.
    fn bare(rows: Vec<ResultRow>) -> Vec<Hit> {
        rows.into_iter()
            .map(|row| Hit { row, size: None })
            .collect()
    }

    /// Add rows to `m`, returning the list edits.
    fn add(m: &mut Merged, source: Source, rows: Vec<ResultRow>) -> Vec<Splice> {
        m.add(source, bare(rows)).splices
    }

    fn row(p: &str) -> ResultRow {
        ResultRow {
            path: PathBuf::from(p),
            line: None,
            text: String::new(),
            copies: Vec::new(),
        }
    }

    #[test]
    fn query_needs_a_word() {
        assert!(Query::new("   ", PathBuf::from("/"), false).is_none());
        assert_eq!(q("  Foo  Bar ", "/").words, ["foo", "bar"]);
    }

    #[test]
    fn names_match_every_word_in_any_order() {
        let q = q("bar foo", "/");
        assert!(q.name_matches("Foo-Bar.txt"));
        assert!(!q.name_matches("foo.txt"));
    }

    #[test]
    fn sparql_literals_escape_quotes_and_backslashes() {
        assert_eq!(sparql_string(r#"a"b\c"#), r#""a\"b\\c""#);
        let names = names_sparql(&q(r#"x" } DROP"#, "/home/u"));
        assert!(names.contains(r#"CONTAINS(LCASE(?name), "x\"")"#));
        assert!(names.contains(r#""file:///home/u""#));
    }

    #[test]
    fn snippets_ask_for_the_first_hits_by_url() {
        let q = q("aleph", "/");
        let hits: Vec<_> = (0..SNIPPET_LIMIT + 5)
            .map(|i| row(&format!("/d/f \"{i}\"")))
            .collect();
        let sparql = snippets_sparql(&q, &hits).unwrap();
        assert_eq!(sparql.matches("\"file:///d/").count(), SNIPPET_LIMIT);
        assert!(sparql.contains("file:///d/f%20%22"), "URIs are encoded");
        assert!(snippets_sparql(&q, &[]).is_none());
    }

    #[test]
    fn full_text_terms_are_alphanumeric_prefixes() {
        assert_eq!(
            fts_match(&q("Astrolab x:y", "/")).as_deref(),
            Some("astrolab* x* y*")
        );
        assert_eq!(fts_match(&q("-- **", "/")), None);
        assert!(contents_sparql(&q("()", "/")).is_none());
    }

    #[test]
    fn walk_searches_the_longest_word() {
        let query = q("a longest b", "/s");
        let argv = walk_argv(&query, Some(PathBuf::from("/usr/bin/fd")));
        let n = argv.len();
        assert_eq!(argv[0], "/usr/bin/fd");
        assert_eq!(argv[n - 2], "longest");
        assert_eq!(argv[n - 1], "/s");

        let argv = walk_argv(&query, None);
        let n = argv.len();
        assert_eq!(argv[..2], ["find", "/s"]);
        assert_eq!(argv[n - 2], "*longest*");
        assert_eq!(argv[n - 1], "-print");
    }

    #[test]
    fn parse_reads_index_rows_and_walk_lines() {
        let dir = std::env::temp_dir().join(format!("astrolabe_search_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Sub Dir/.hid")).unwrap();
        std::fs::write(dir.join("Sub Dir/report.txt"), b"").unwrap();
        std::fs::write(dir.join("Sub Dir/.hid/report.md"), b"").unwrap();
        let q = Query::new("report", dir.clone(), false).unwrap();

        let uri = gio::File::for_path(dir.join("Sub Dir/report.txt")).uri();
        let gone = gio::File::for_path(dir.join("report-gone.txt")).uri();
        let out =
            format!("Results:\n  {ROW_MARK}{uri}\tthe report says\n  {ROW_MARK}{gone}\n  None\n");
        let rows = parse(Source::IndexSnippets, &out, &q);
        assert_eq!(rows.len(), 1, "the missing file is dropped");
        assert_eq!(rows[0].row.path, dir.join("Sub Dir/report.txt"));
        assert_eq!(rows[0].row.text, "the report says");
        assert_eq!(rows[0].size, None, "an empty file has no size to compare");

        let walk = format!(
            "{d}/Sub Dir/\n{d}/Sub Dir/report.txt\n{d}/Sub Dir/.hid/report.md\n",
            d = dir.display()
        );
        let rows: Vec<ResultRow> = parse(Source::Walk, &walk, &q)
            .into_iter()
            .map(|h| h.row)
            .collect();
        assert_eq!(
            rows,
            vec![row(&format!("{}/Sub Dir/report.txt", dir.display()))]
        );
        let shown = Query {
            hidden: true,
            ..q.clone()
        };
        assert_eq!(parse(Source::Walk, &walk, &shown).len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn names_rank_exact_then_prefix_then_shallow() {
        let q = q("notes", "/");
        let mut rows = bare(vec![
            row("/a/b/my-notes"),
            row("/a/notes-old"),
            row("/a/b/c/notes.md"),
            row("/a/b/notesy"),
        ]);
        rank_names(&mut rows, &q);
        let order: Vec<_> = rows.iter().map(|h| h.row.path.to_str().unwrap()).collect();
        assert_eq!(
            order,
            [
                "/a/b/c/notes.md",
                "/a/notes-old",
                "/a/b/notesy",
                "/a/b/my-notes"
            ]
        );
    }

    #[test]
    fn merge_keeps_names_above_contents_and_moves_doubles_up() {
        let mut m = Merged::default();
        let hit = |p: &str| ResultRow {
            text: "…".into(),
            ..row(p)
        };
        assert_eq!(
            add(&mut m, Source::IndexContents, vec![hit("/c1"), hit("/n1")]),
            vec![Splice {
                pos: 0,
                remove: 0,
                add: vec![hit("/c1"), hit("/n1")]
            }]
        );
        // /n1's name matches too: it leaves the contents and joins the names.
        assert_eq!(
            add(&mut m, Source::IndexNames, vec![row("/n1"), row("/n2")]),
            vec![
                Splice {
                    pos: 1,
                    remove: 1,
                    add: vec![]
                },
                Splice {
                    pos: 0,
                    remove: 0,
                    add: vec![hit("/n1"), row("/n2")]
                },
            ]
        );
        // The walk adds only what's new, below the names already listed.
        assert_eq!(
            add(&mut m, Source::Walk, vec![row("/n2"), row("/n3")]),
            vec![Splice {
                pos: 2,
                remove: 0,
                add: vec![row("/n3")]
            }]
        );
        let order: Vec<_> = m.rows().map(|r| r.path.to_str().unwrap()).collect();
        assert_eq!(order, ["/n1", "/n2", "/n3", "/c1"]);
        assert_eq!((m.names(), m.contents()), (3, 1));
        // The moved row kept its snippet.
        assert_eq!(m.rows().next().unwrap().text, "…");
    }

    #[test]
    fn snippets_fill_listed_rows_in_place() {
        let mut m = Merged::default();
        add(&mut m, Source::IndexNames, vec![row("/n1")]);
        add(&mut m, Source::IndexContents, vec![row("/c1"), row("/c2")]);
        let snip = |p: &str, t: &str| ResultRow {
            text: t.into(),
            ..row(p)
        };
        assert_eq!(
            add(
                &mut m,
                Source::IndexSnippets,
                vec![snip("/c2", "two"), snip("/gone", "x"), snip("/n1", "one")]
            ),
            vec![
                Splice {
                    pos: 2,
                    remove: 1,
                    add: vec![snip("/c2", "two")]
                },
                Splice {
                    pos: 0,
                    remove: 1,
                    add: vec![snip("/n1", "one")]
                },
            ]
        );
        let texts: Vec<_> = m.rows().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["one", "", "two"]);
    }

    #[test]
    fn same_sized_files_are_compared_and_identical_ones_merge() {
        let mut m = Merged::default();
        let sized = |p: &str, size| Hit {
            row: row(p),
            size: Some(size),
        };
        let added = m.add(
            Source::IndexNames,
            vec![sized("/a", 10), sized("/b", 20), sized("/c", 10)],
        );
        assert_eq!(added.compare, [(PathBuf::from("/a"), PathBuf::from("/c"))]);
        let added = m.add(
            Source::Walk,
            vec![
                sized("/d", 10),
                Hit {
                    row: row("/e"),
                    size: None,
                },
            ],
        );
        assert_eq!(
            added.compare,
            [
                (PathBuf::from("/a"), PathBuf::from("/d")),
                (PathBuf::from("/c"), PathBuf::from("/d"))
            ]
        );
        // /c and /d are identical: /d folds into /c, the row above it.
        assert_eq!(
            m.merge_copy(Path::new("/d"), Path::new("/c")),
            vec![
                Splice {
                    pos: 3,
                    remove: 1,
                    add: vec![]
                },
                Splice {
                    pos: 2,
                    remove: 1,
                    add: vec![ResultRow {
                        copies: vec!["/d".into()],
                        ..row("/c")
                    }]
                },
            ]
        );
        // /a matches /c too: /c and its copy fold into /a.
        m.merge_copy(Path::new("/a"), Path::new("/c"));
        let rows: Vec<_> = m
            .rows()
            .map(|r| (r.path.to_str().unwrap(), r.copies.len()))
            .collect();
        assert_eq!(rows, [("/a", 2), ("/b", 0), ("/e", 0)]);
        assert_eq!(m.files(), 5);
        // A pair whose row has already gone changes nothing.
        assert!(m.merge_copy(Path::new("/c"), Path::new("/d")).is_empty());
        // A later file of that size is compared with the remaining row only.
        let added = m.add(Source::Walk, vec![sized("/f", 10)]);
        assert_eq!(added.compare, [(PathBuf::from("/a"), PathBuf::from("/f"))]);
    }

    #[test]
    fn merged_content_rows_keep_their_copies_and_snippet_when_named() {
        let mut m = Merged::default();
        let hit = |p: &str| ResultRow {
            text: "…".into(),
            ..row(p)
        };
        add(&mut m, Source::IndexContents, vec![hit("/c1"), hit("/c2")]);
        m.merge_copy(Path::new("/c1"), Path::new("/c2"));
        // The name hits name both: the merged row moves up whole.
        add(&mut m, Source::IndexNames, vec![row("/c2"), row("/c1")]);
        let rows: Vec<_> = m
            .rows()
            .map(|r| (r.path.to_str().unwrap(), r.copies.len(), r.text.as_str()))
            .collect();
        assert_eq!(rows, [("/c1", 1, "…")]);
        assert_eq!((m.names(), m.contents(), m.files()), (1, 0, 2));
    }

    #[test]
    fn merge_keeps_a_snippet() {
        let mut m = Merged::default();
        add(&mut m, Source::IndexNames, vec![row("/n")]);
        add(
            &mut m,
            Source::IndexContents,
            vec![ResultRow {
                text: "said".into(),
                ..row("/c")
            }],
        );
        m.merge_copy(Path::new("/n"), Path::new("/c"));
        assert_eq!(m.rows().next().unwrap().text, "said");
    }

    #[test]
    fn identical_means_same_bytes() {
        let dir = std::env::temp_dir().join(format!("astrolabe_same_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut other = big.clone();
        *other.last_mut().unwrap() ^= 1;
        std::fs::write(dir.join("a"), &big).unwrap();
        std::fs::write(dir.join("b"), &big).unwrap();
        std::fs::write(dir.join("c"), &other).unwrap();
        let go = AtomicBool::new(false);
        let same = |x: &str, y: &str| files_identical(&dir.join(x), &dir.join(y), &go);
        assert!(same("a", "b"));
        assert!(!same("a", "c"), "differs in the last byte");
        assert!(!same("a", "missing"));
        // Differs only in the first byte: the tail matches, the full read doesn't.
        let mut head = big.clone();
        head[0] ^= 1;
        std::fs::write(dir.join("d"), &head).unwrap();
        assert!(!same("a", "d"));
        // A stopped comparison isn't a match.
        assert!(!files_identical(
            &dir.join("a"),
            &dir.join("b"),
            &AtomicBool::new(true)
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn verb_takes_words() {
        assert_eq!(parse_verb("search  foo bar "), Some("foo bar"));
        assert_eq!(parse_verb("s foo"), Some("foo"));
        assert_eq!(parse_verb("s\tfoo"), Some("foo"));
        assert_eq!(parse_verb("search"), None);
        assert_eq!(parse_verb("s "), None);
        assert_eq!(parse_verb("searchd x"), None);
        assert_eq!(parse_verb("ls foo"), None);
    }

    #[test]
    fn scope_labels_shorten_home() {
        let home = glib::home_dir();
        assert_eq!(scope_label(&home), "~");
        assert_eq!(scope_label(&home.join("Docs")), "~/Docs");
        assert_eq!(scope_label(Path::new("/etc")), "/etc");
    }
}
