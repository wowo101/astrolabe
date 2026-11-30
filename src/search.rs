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
//! matching text for the first [`SNIPPET_LIMIT`].

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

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
        argv: walk_argv(q),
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
pub fn snippets_job(q: &Query, hits: &[ResultRow]) -> Option<Job> {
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

/// The walk: `fd` for the longest word (the rarest, so the fewest lines to
/// filter), or `find` without it. The other words are checked in [`parse`].
fn walk_argv(q: &Query) -> Vec<OsString> {
    let word = q
        .words
        .iter()
        .max_by_key(|w| w.chars().count())
        .expect("a query has a word")
        .clone();
    let scope: OsString = q.scope.clone().into();
    if let Some(fd) = glib::find_program_in_path("fd") {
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

/// A source's output as result rows: index rows decoded from their URIs, walk
/// lines as paths; names checked against every word, hidden paths dropped unless
/// shown. Rows naming a file that no longer exists are dropped (the index can lag
/// a deletion). Touches the disk – run it off the main thread.
pub fn parse(source: Source, stdout: &str, q: &Query) -> Vec<ResultRow> {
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
        if !seen.insert(path.clone()) || std::fs::symlink_metadata(&path).is_err() {
            continue;
        }
        rows.push(ResultRow {
            path,
            line: None,
            text,
        });
    }
    if source.by_name() {
        rank_names(&mut rows, q);
    }
    rows
}

/// Best names first: an exact name, then one starting with the first word, then
/// shallower paths, then alphabetical.
fn rank_names(rows: &mut [ResultRow], q: &Query) {
    let first = &q.words[0];
    let whole = q.words.join(" ");
    rows.sort_by_cached_key(|r| {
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
}

impl Merged {
    pub fn add(&mut self, source: Source, rows: Vec<ResultRow>) -> Vec<Splice> {
        if source == Source::IndexSnippets {
            return self.fill_snippets(rows);
        }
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
            if let Some(i) = self.contents.iter().position(|c| c.path == row.path) {
                // A content hit whose name matches too moves up to the names,
                // keeping its snippet.
                let moved = self.contents.remove(i);
                splices.push(Splice {
                    pos: (self.names.len() + i) as u32,
                    remove: 1,
                    add: Vec::new(),
                });
                add.push(ResultRow {
                    text: moved.text,
                    ..row
                });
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

    pub fn names(&self) -> usize {
        self.names.len()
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

    fn row(p: &str) -> ResultRow {
        ResultRow {
            path: PathBuf::from(p),
            line: None,
            text: String::new(),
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
        let argv = walk_argv(&q("a longest b", "/s"));
        let n = argv.len();
        assert_eq!(argv[n - 2], "longest");
        assert_eq!(argv[n - 1], "/s");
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
        assert_eq!(rows[0].path, dir.join("Sub Dir/report.txt"));
        assert_eq!(rows[0].text, "the report says");

        let walk = format!(
            "{d}/Sub Dir/\n{d}/Sub Dir/report.txt\n{d}/Sub Dir/.hid/report.md\n",
            d = dir.display()
        );
        let rows = parse(Source::Walk, &walk, &q);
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
        let mut rows = vec![
            row("/a/b/my-notes"),
            row("/a/notes-old"),
            row("/a/b/c/notes.md"),
            row("/a/b/notesy"),
        ];
        rank_names(&mut rows, &q);
        let order: Vec<_> = rows.iter().map(|r| r.path.to_str().unwrap()).collect();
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
            m.add(Source::IndexContents, vec![hit("/c1"), hit("/n1")]),
            vec![Splice {
                pos: 0,
                remove: 0,
                add: vec![hit("/c1"), hit("/n1")]
            }]
        );
        // /n1's name matches too: it leaves the contents and joins the names.
        assert_eq!(
            m.add(Source::IndexNames, vec![row("/n1"), row("/n2")]),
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
            m.add(Source::Walk, vec![row("/n2"), row("/n3")]),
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
        m.add(Source::IndexNames, vec![row("/n1")]);
        m.add(Source::IndexContents, vec![row("/c1"), row("/c2")]);
        let snip = |p: &str, t: &str| ResultRow {
            text: t.into(),
            ..row(p)
        };
        assert_eq!(
            m.add(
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
