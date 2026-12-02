# astrolabe

A sleek & native-feeling **Miller-column file manager** (macOS Finder "column view") for
Linux/Wayland, with a **command surface** in place of a terminal pane — built to give a coherent
mental model of the machine, and to replace GNOME Files for day-to-day use.

> **Status:** Phases 0–6 implemented. A GTK4/Rust Miller-column navigator with: keyboard (arrows +
> `hjkl`) and mouse navigation; a rich file preview (image with pinch-zoom, PDF, rendered Markdown,
> pretty-printed JSON, broad-language syntax highlighting) below a metadata header; a
> chat-style **command surface** (the `console` feature) with live autocomplete, history recall, and
> a search→results pane whose hits also **badge the columns**; a live **indexed search**, `s <words>`
> in the console (names and contents, from GNOME's LocalSearch index plus a live `fd` walk); a co-visible **treemap** disk-usage
> view; symlink awareness; and recorded, undoable file actions. **Phase 7 — Files replacement** is in
> progress (see the roadmap). Open follow-ups are in [`BACKLOG.md`](./BACKLOG.md). This file is the
> *current state*; see [`DESIGN.md`](./DESIGN.md) for the design principles and [`LOG.md`](./LOG.md)
> for the reasoning.

## What it is

The point is **navigation, mental model, and recorded action**. Miller columns show several levels
of the hierarchy at once with one scannable list per level, which is exactly the "see where I am"
affordance missing from Linux GUIs today. File operations are GUI gestures that run as **recorded,
undoable commands** (`DESIGN.md` P3, P8), so the app can stand in for GNOME Files — default folder
handler, devices, clipboard and drag-and-drop with other apps — without becoming a different kind of
tool. Bulk and scripted work still belongs in the console or a real terminal.

## Constraints

- **Linux-only, Wayland** (CachyOS / Arch).
- **Native feel is the soul of the project** — especially smooth, native scrolling. Scrolling
  is the central interaction of a column navigator, so its feel is load-bearing, not cosmetic.
- **Rust** preferred.

## Architecture (current plan)

**Stack:** Rust · GTK4 (`gtk4-rs`) · `relm4` (component model) · `libadwaita` (styling).
Chosen for native Wayland scroll feel — GTK4 is the reference toolkit-side kinetic-scroll
implementation. Starting point: **fork / heavily borrow from [`euclio/fm`](https://github.com/euclio/fm)**
(MIT) — a Rust+GTK4+relm4 file manager that already implements Miller columns — rather than
porting Pantheon's Vala/GTK3.

**Columns (the core):**
- Miller columns = a **horizontal stack of `GtkListView`s**, one per directory level.
  (Note: `GtkColumnView` is a *table* widget — wrong tool here.)
- Each list is backed by **`GtkDirectoryList`** → async enumeration + live updates via its file
  monitor, backed by a per-column reconcile that catches the changes the built-in monitor coalesces
  away (notably sync tools' and editors' create-then-rename "atomic writes" — see `DESIGN.md`).
  `GtkListView` virtualizes rows; big directories (thousands of files) load
  and scroll smoothly because we enumerate only cheap attributes (`fast-content-type`, not
  `icon`/`content-type`, which sniff every file), coalesce the async load's per-burst work to
  avoid an O(n²), and suppress the cross-modal hover sync while scrolling (a still pointer with
  rows sliding under it isn't a hover).
- `GtkMultiSelection` per column. Selecting an entry **truncates columns to the right** and
  appends the next column (for a directory) or the **preview column** (for a file or a
  multi-selection).
- Container is a horizontally-scrolling `GtkScrolledWindow`. Columns open at a **fixed default
  width** — about a quarter of a half-screen window (≈ the first monitor's width / 8, clamped to
  `[140 px, 900 px]`), so a typical half-screen tile shows ~4 columns at a comfortable reading width.
  Width is **sticky**: opening/closing columns and resizing the window never rescale a column. The
  only thing that changes a column's width is the user — **drag** the thin handle on its right edge
  (which carries the inter-column separator; once the pointer passes the system drag threshold, the
  drag tracks it 1:1, referenced to the column's fixed left edge), or **double-click** it to fit the
  widest visible filename, up to 900 px (the list's natural width plus the handle; the hidden rename
  entry is left out of each row's width). The stack
  scrolls horizontally to keep the active edge visible rather than shrinking columns to fit.

**Favourites:** a narrow icon-only **rail to the left of the browser** (the `console`
feature), a **slim, full-height** strip down the left of the content area, holds folder
shortcuts — click one to **jump there**, right-click to remove. Icons are dimmed at rest
(it's chrome) and brighten on hover; the favourite **whose folder you're currently in** is
shown full-strength with an accent (exact match, not an ancestor). It starts with **Home** and
**Trash**, is grown by the rail's bottom **"+"** (favourite the current folder) or **"Add to
Favourites"** (a directory's right-click menu) — both open an **icon picker** beside the "+", drawn
from the app's own symbolic icon set — and **persists** across sessions (tab-separated lines under the XDG config
dir). Clicking a favourite reveals the **destination** (the deepest column, with its near-context
filling leftward); a favourite is just a saved jump target in the one tree. Below the favourites, a
**device section** lists removable drives, phones and network mounts from GIO's volume monitor (the
source GNOME Files uses): a mounted device jumps to its root (and lights up when you're there),
right-click **Ejects** or **Unmounts** it (leaving its folders first — an open column watches its
folder, which would keep the device busy); an unmounted one is dimmed and **mounts on click**, asking
for a password in a dialog if needed. Phones need `gvfs-mtp`, SMB shares `gvfs-smb`.

**State model:** navigation state is a **path = list of selected entries**; the visible
columns are a pure function of that path. Predictable, and fully keyboard-driveable
(hjkl/arrows) as well as mouse-driven. **The leftmost column is always the system root
`/`** — there is no per-session root that navigation is confined under; the whole machine
is one tree, and every move (including a favourite or the start directory) just jumps to a
point in it, shown as the chain from `/` down. The CLI start argument only chooses where the
browser opens, not a boundary.

**Preview:** selecting a file opens a **preview column** to the right of its column, as in macOS
Finder; a multi-selection opens it with a "N items · space on disk" summary (folders included,
counted in the background). It is the rightmost column
of the scrolling stack, opens at **one and a half times a column's width**, resizes with the same
handle as the columns (drag; double-click returns it to its opening width) and keeps that width for the
window. Selecting it scrolls it into view. Text shows via `GtkSourceView`, images via
`GdkTexture`/thumbnails. Images pinch-zoom in from their fit. A PDF shows **every page** in one
scrolling column, each page filling the panel's height (or width, if narrower), with a page counter
and ‹ › buttons floating over the page's foot; the counter names the page showing most of itself
(the first at the top of the scroll, the last at its end), `ö` `ä` (the keys after `P` on a German
layout) jump a page from the columns, and a pinch zooms the pages from fit to 4×, holding
the spot under the fingers. Pages render only near the view, one render pixel per screen pixel, aligned to the screen's pixel grid (see
`src/pdf.rs`). A **metadata header** (type, dates, link target) sits at the top
with the content below it.

**Out of scope (delegated):** scripted and bulk work beyond the GUI gestures — done in the
console or a terminal (yazi, shell).

### Key decisions
1. **GTK4 + Rust** for native Wayland scroll feel (the load-bearing requirement).
2. **Start from `euclio/fm`** (MIT) — Rust + Miller columns already solved; permissive license.
3. **A command surface in place of an embedded terminal** (`console`; Phase 5).
4. **`GtkDirectoryList`** for async, self-updating directory models.
5. Build columns from **`GtkListView`**, not `GtkColumnView`.
6. **GPUI is a "watch this," not a bet** — revisit if/when its Wayland kinetic-scroll fix
   ([zed#55857](https://github.com/zed-industries/zed/pull/55857)) merges and stabilizes.

## Running it

```sh
mise run run        # navigator only (needs gtk4 + libadwaita, both already present)
mise run check      # type-check
```

The first argument is where to open: a directory, or a file (its folder opens with the file
selected), as a path or `file://` URI; it defaults to `.`. `--no-thumbnails` shows file-type icons
instead of content thumbnails for the whole process; a launch handed to an already-running instance
can't change that instance's setting. Debug builds run as independent
processes (so a fresh `cargo run` never hands off to a stale instance); set `ASTROLABE_UNIQUE=1` to
test the single-instance behaviour of a release build. mise pins the Rust
toolchain (1.96.0) and the `usage` CLI the task runner needs; no system-wide rustup
default is required. (`mise exec -- cargo run` also works and skips the task runner.)

### Keyboard

In the columns (GNOME Files' keys where they exist):

| Keys | Action |
|---|---|
| ↑ ↓ ← → or `k` `j` `h` `l` | move within / between columns |
| Enter, double-click | open with the default app |
| Space | quick-look (Sushi) |
| `/` | find in the focused column (↓ or Ctrl+G next match, Enter/Esc close) |
| Ctrl+A | select all in the column |
| Ctrl+C / Ctrl+X / Ctrl+V | copy / cut / paste (Esc or another file action cancels a cut) |
| F2 | rename |
| Alt+Enter | properties |
| Delete, Ctrl+Backspace | move to Trash |
| Shift+Delete | delete permanently (asks first; can't be undone; never crosses into a mount inside a folder) |
| Ctrl+Shift+N | new folder |
| Ctrl+Z / Ctrl+Shift+Z | undo / redo |

Anywhere in the window: Alt+← / Alt+→ back / forward, Alt+↑ parent folder, Alt+Home home,
Ctrl+L location (focuses the console with `cd ` ready, with path completion; a line you're typing
is kept), Ctrl+F search (focuses the console with `s ` ready; a line you're typing is kept), Ctrl+H hidden files, F5 or Ctrl+R reload (re-reads every column from disk). Type-ahead uses `/` because `hjkl` already move.

### Standalone install (desktop app)

**Prebuilt:** each tagged release ships a binary tarball (built on Arch, so it matches a rolling
Arch/CachyOS system) on the [Releases](https://github.com/wowo101/astrolabe/releases) page —
download, extract, and run `./install.sh`.

Or build and install from source:

```sh
mise run install     # release build → ~/.local/bin + a .desktop entry & icon (see dist/)
mise run uninstall   # remove it (also undoes set-default)
mise run set-default    # make Astrolabe the folder handler + "Show in folder" provider
mise run unset-default  # hand both back to the previous file manager
```

`install.sh` writes no default (though on a system with *no explicit* folder default, GIO may pick
the newly installed entry by itself — install then says so). `set-default` runs `xdg-mime default` for
`inode/directory` (recording the previous handler under `$XDG_STATE_HOME/astrolabe`) and installs a
user D-Bus service file for `org.freedesktop.FileManager1`, so other apps' **Show in folder** reaches
Astrolabe — starting it if needed. Astrolabe answers `FileManager1` (`ShowFolders`, `ShowItems`,
`ShowItemProperties`) exactly while it is the `inode/directory` default, following changes while it
runs. `set-default` / `unset-default` write through a symlinked `mimeapps.list` (GNU Stow) and keep
the link; with no explicit default before, `unset-default` removes the line again.

This installs the release binary to `~/.local/bin/astrolabe` and a `.desktop` launcher with an
**absolute** `Exec` path (graphical launchers don't inherit your shell `PATH`). It ships with the
gold-astrolabe-on-a-blue-squircle app icon (`dist/dev.wopperer.Astrolabe.png`, a 512 px master that
`install.sh` fans out into the hicolor size set), plus a monochrome **symbolic mark** (a hand-drawn
line astrolabe, `currentColor`, with a size-adaptive small form) — replace the PNG / edit the SVGs to
change them; see [`dist/README.md`](./dist/README.md). Override the location with `PREFIX`
(e.g. `PREFIX=/usr/local sudo dist/install.sh`).

> **After changing the code, re-run `mise run install` to update the installed app.**
> `~/.local/bin/astrolabe` is a *copy* from a release build — `git commit`, `cargo build`, and
> `mise run run` never touch it, and your launcher (app menu, DMS, `.desktop`) runs that installed
> copy, not `target/`. So a rebuild-in-place won't reach the launcher until you reinstall. The
> installed app is a **single instance**: quit it (Ctrl+Q, or close every window) after
> reinstalling — a new launch otherwise just opens another window in the old running binary.

**Launching from a terminal.** With `~/.local/bin` on your `PATH` (from the install above),
`astrolabe [DIR|FILE]` opens a window at `DIR` (default: the current directory), or at `FILE`'s folder
with it selected; append `&` to detach it from the shell. With Astrolabe already running, the launch
opens **a new window** in that instance and returns at once. **Ctrl+N** opens a new window at the
current folder, **Ctrl+W** closes one, **Ctrl+Q** quits. Each window has its own location; favourites
are shared (every window follows the favourites file). The directory opens **selected in its
filesystem context** — the browser root stays `/`
and the target is navigated to (highlighted in its parent column), not shown as a standalone root.

**Runtime deps:** image previews need glycin's loaders (GTK ≥ 4.20 decodes images via glycin;
without them `Texture::from_file` fails and the preview shows a generic icon). On Arch they ship in
the **`glycin`** package (2.2.6 here; the separate `glycin-loaders` package no longer exists). Compress uses **`bsdtar`** (libarchive, normally already present).
Acting on **non-writable** locations elevates via **`pkexec`** (polkit, normally present), which needs
a polkit **authentication agent** running in the session to show its prompt. **Space** quick-look needs
**`sushi`** (GNOME's previewer — `sudo pacman -S sushi`); without it, Space is a no-op. Richer **file
icons** use **`papirus-icon-theme`** if installed (else the base theme's generic icons); optional.

### Cutting a release

Releases are **git tags** (`vX.Y.Z`); the version lives in `Cargo.toml`. To cut one:

```sh
# 1. bump `version` in Cargo.toml (and refresh Cargo.lock)
cargo build                                   # updates the astrolabe entry in Cargo.lock
git add Cargo.toml Cargo.lock && git commit -m "release: X.Y.Z"
# 2. tag it (annotated) and push the tag
git tag -a vX.Y.Z -m "Astrolabe X.Y.Z"
git push && git push origin vX.Y.Z
```

Pushing the **tag** is what cuts the release: `.github/workflows/release.yml` builds
`--features console,syntax,treemap,pdf` **inside an Arch container** (so the binary links against
the same library sonames as a rolling Arch/CachyOS system — an Ubuntu build mismatches, poppler
especially), packages a `astrolabe-X.Y.Z-x86_64-linux.tar.gz` + `.sha256`, and publishes them to the
[Releases](https://github.com/wowo101/astrolabe/releases) page with generated notes. Pushing to
`main` alone only runs CI (`ci.yml`: builds, clippy and the tests), not a release. CI runs the tests
on a private session bus, where the gvfs daemon starts on demand: the trash tests list `trash:///`,
which needs it. They skip themselves where `gio trash` refuses the temp dir (a tmpfs `/tmp`, common on
desktops); CI sets `ASTROLABE_REQUIRE_TRASH`, which turns that skip into a failure.
The runner has no `fd`, so a test of code that picks a tool from `PATH` passes the tool in
instead of looking it up, and covers each branch.

## Project layout

- `src/app.rs` — root component; coordinates the column stack, console, preview, and treemap. Owns
  `NavState` (the single source of truth: one directory per column + focused index); columns are
  kept in sync with it.
- `src/actions.rs` — action plumbing for the command surface (`console` feature): the
  reversible-action model (`Reversible`/`OverwriteCheck`/`UndoCommit`), the `pkexec` elevation wrap,
  and the pure helpers that build the shell commands GUI actions run (trash/copy/move/compress) and
  parse a few inputs (`cd`, search). Self-contained and tested.
- `src/search.rs` — the indexed search (`console` feature): the LocalSearch SPARQL and `fd`
  command lines for a query, parsing their output, and merging the sources into one list.
- `src/column.rs` — one Miller column: `GtkListView` over `GtkDirectoryList` (async + live
  file-monitor updates), dirs-first sort, hidden-files filter, selection persistence
  (`desired` + `SelectionCause`; a real pointer press asserts a *user* selection, so a lingering
  programmatic-select flag can't swallow it — the "click highlights but no preview" guard), and a
  **deferred** missed-event reconcile (re-check the on-disk count a beat later, so an *in-flight*
  monitor event isn't mistaken for a dropped one — otherwise a just-moved file double-adds or the
  column scrolls to top). Row highlights (selection / hover / drop /
  search) are **full-width bars** edge-to-edge between the column borders: the horizontal inset lives on
  each row's body, not on the list, so the highlight reaches the edges while the text stays inset.
- `src/preview.rs` — file preview (relm4 `Component`): image / PDF / syntax-highlighted text / icon /
  multi-selection summary, with a metadata header above the scrolling content. The
  app wraps it in the preview column (`preview_column` in `app.rs`) and owns its visibility.
- `src/pdf.rs` — the PDF page of the preview (`pdf` feature): one poppler worker thread per open
  document renders the pages within half a panel of the view once the scroll rests (150 ms),
  nearest first, at their shown width in device pixels (≤ 3,200 px), again after a pinch; pages
  more than two panels away drop their renders. A 456-page, 49 MB PDF opens and sizes its pages in
  0.1 s; a heavy page renders in 0.2–0.6 s.
- `src/thumbnails.rs` — row thumbnails: freedesktop cache lookup, sandboxed generation, worker
  queue and texture LRU.
- `src/properties.rs` — the properties dialog and its reversible `chmod`.
- `src/du.rs` — disk usage: the one counting rule behind every size total (mount-table filesystem
  boundary, what a total leaves out, the background walker).
- `src/clipboard.rs` — system-clipboard and drag-and-drop formats (gnome-copied-files, uri-list).
- `src/devices.rs` — the rail's removable drives and network mounts (GIO volume monitor).
- `src/launch.rs` — single instance, one window per launch, `org.freedesktop.FileManager1`.
- `src/theme.rs` — light/dark: follows the system scheme; the fixed colours' light and dark sets.
- `src/util.rs` — shared helpers (`format_size`, `file_of`, `DIR_ATTRS`, `set_row_icon`). Row icons
  derive from the cheap `fast-content-type` at bind time; **file** MIME icons resolve against a fuller
  icon theme (Papirus, if installed) so specific types get real icons where the base theme (Adwaita)
  ships only generic ones — folders and chrome stay on the base theme; degrades cleanly when no such
  theme is present.
- `src/main.rs` — boot.

Tests: `mise exec -- cargo test --features console,syntax,treemap,pdf` — pure
logic only (path chains, config parsing, formatting), no display server needed. Four ignored tests
need GTK on a display, kept off the desktop with Broadway (`gtk4-broadwayd :9` running): the clipboard
round trip, the console's ghost text, the sort orders and the PDF view in a window (layout against
GTK's allocation, renders near the view, eviction, paging, the zoom anchor). GTK initialises on one thread per process,
so run them one at a time: `env GDK_BACKEND=broadway BROADWAY_DISPLAY=:9 mise exec -- cargo test
--features console,syntax,treemap,pdf -- --ignored sort_orders` (likewise `clipboard_round_trip`,
`typing_before_ghost`, `pdf_view_in_a_window`).

## Roadmap

**Phase 0 — Spike / de-risk**
- [x] `gtk4-rs` + `relm4` window; columns are `GtkListView`s backed by `GtkDirectoryList`.
- [x] Assessed `euclio/fm` (sub-agents) for the column/nav patterns.
- [x] **Native kinetic scroll feel on Wayland confirmed good** (the thing that set GPUI
      aside) → the GTK4 bet is validated.
- [x] **Decided: build fresh, borrowing from `euclio/fm`** (not a fork).

**Phase 1 — Core column navigator (MVP)**
- [x] Horizontal column stack: select → truncate-right → append next column. Re-selecting the
      directory that's already the next column collapses *to* it (deselects in place + drops any
      deeper columns) without tearing down and reloading that column. Clicking a column's empty
      space deselects it and collapses the columns to its right.
- [x] Keyboard nav: arrows + vim `hjkl` (up/down within a column; left/right between columns),
      scoped to the columns so it never intercepts console typing. Selection scrolls into view.
- [x] Per-column header ("3 folders · 9 files (2.1 MB)": the files directly in the folder and their
      space on disk; subfolders are sized by the map and Properties); hidden dotfiles are **hidden by
      default** (revealed by the eye toggle, and automatically when you navigate into a
      dot-directory), and **dimmed** when shown. A **sort switch** in the view section of the action
      bar names the current order on its face (“Size ↓”: the key, ↑ ascending, ↓ descending) and orders every column by **Name** (default), **Type** (extension), **Date modified**, **Date
      created** or **Size**, each ascending or descending: a popover of key radios over a two-button
      direction row labelled for the key (A–Z / Z–A, Oldest / Newest first, Smallest / Largest
      first), the chosen half tinted with the accent. The popover keeps one size whichever key is
      chosen (each direction button is as wide as its longest label), and the direction row spans
      its full width. Choosing a key starts it in its natural direction (names A–Z, dates newest first, sizes
      largest first). Folders always come first, sorted among themselves by the same key; the name
      breaks ties. Date created reads the file's birth time and falls back to the modification time
      where the filesystem keeps none (`/proc`, some network mounts). Selection
      persists across live directory refreshes (re-applied on change, so a churning file or a
      click during load doesn't drop the highlight/preview).
- [x] **Symlinks** are marked: the name is **italic** with the target in a tooltip (`→ target`),
      and a **broken** link (target unreachable) is dimmed and labelled. A link to a directory is
      drillable (it resolves to the target); a link's target also shows in the preview metadata.
      (Following links *as graph columns* — `beyond trees` — remains a separate Phase-4 idea.)
- [x] **Multiselect**: a column's selection can be a *set* (`GtkMultiSelection`; Ctrl/Shift-click).
      Non-navigating (you can't descend into many things) — a multi-selection collapses the columns
      to its right and shows a "N items · space on disk" summary in the preview column and the map
      header, counted in the background (folders included) and refined as the count runs. The target for
      acting-on-selection and the prerequisite for recorded batch mutations. See `DESIGN.md` P6.
      (Keyboard range-extend — Shift-`j`/`k` — is a follow-up; the column nav keys are intercepted
      by the app controller, so it needs explicit wiring.)
- [x] File preview as the rightmost column *in* the scrolling stack (one and a half times a
      column's width — a preview wants more room to read): image (`GdkTexture`, size-capped — huge files fall back
      to the icon; **pinch-to-zoom** (centred on the pinch point) + pan), **PDF** (every page, each fitted to the panel, in one scrolling column with a page counter, ‹ ›
      and `ö` `ä`, pinch zoom to 4×; poppler opens the file's bytes, so any file name works, and renders
      **on the document's own worker thread**, only the pages near the view — a spinner shows while it
      opens, and a stale open is discarded if the selection moves on, so arrow-keying through PDFs never
      janks or shows the wrong page — `pdf` feature), **Markdown rendered as styled text** (`pulldown-cmark`
      → tags: headings, emphasis, code blocks, lists, quotes, links), **JSON pretty-printed +
      highlighted** (`serde_json`; minified blobs become readable), other text (UTF-8, capped), else a generic
      icon — with a metadata header on top. Width is robustly capped (scroller with hscroll Never +
      wrapping content). Code text is syntax-highlighted via GtkSourceView with a scheme
      matching the app's light or dark look + line numbers (`syntax` feature) — broad language coverage by name/content-type, with a
      **shebang fallback** so extensionless scripts still highlight.

**Phase 2 — Seam bar & split**
- [x] Resizable vertical splits (`gtk::Paned`) with a 1px divider matching the column
      separators; list padding (horizontal inset + top). **Every divider is one 1px rule in 12 %
      ink**, one per seam: under the title bar (its own line), below the log, the path bar, the
      command line, the results and the rail, between columns, and above and below the map's seam bar.
- [x] Breadcrumb path bar at the console/columns seam: clickable segments built from `NavState`,
      so it updates from clicks / `hjkl` / console `cd`; clicking a crumb navigates. (Below the
      columns without the console.) Each segment shows its **full path** as a tooltip and **copies
      that path on right-click** (any depth — the deepest is the current dir), confirmed by a
      transient "Copied" flash.

**Phase 3 — Polish & feel**
- [x] **Ownership / sudo awareness**: items the current user can't write show a **padlock** in the
      browser (via gio `access::can-write`) — a heads-up that operations will need elevated rights.
- [x] The map's corners are **square**; the window's own rounding, if any, comes from the
      compositor or libadwaita.
- [x] **`libadwaita` theming**: a proper `adw::Application` foundation (`adw::init` + the Adwaita
      base stylesheet, so the named colours `styles.css` already uses — `@view_bg_color`,
      `@accent_*` — resolve and the system **accent** flows in). The colour scheme **follows the
      system's light/dark preference**, live: `StyleManager` tracks the settings portal, the
      stylesheet uses named colours and `currentColor`, and the few fixed colours (highlighting
      schemes, powerline markup, Markdown quote and link tags) come in a light and a dark set
      (`src/theme.rs`).

(Structural preview — rendered Markdown — and image **pinch-to-zoom** shipped under Phase 1's
preview bullet. The **icon-theme** half of the once-dropped "thumbnails/icon-theme" item is now
**back** — file MIME icons resolve against a fuller theme (see `src/util.rs`) — and **thumbnails**
are back too (Phase 7), and the 1px dividers shipped (Phase 2); other once-listed polish — a dedicated
"excellent highlighting" pass, kinetic-speedup tuning — remains **dropped**; see `LOG.md`.)

**Phase 4 — "insightful" features**
- [x] **Search** shipped as the Phase-6 search→results view. The rest of "beyond trees" —
      following symlinks/tags/relations as graph columns, bookmarks — is **dropped** (see `LOG.md`).
- [x] Navigation history: **back/forward** buttons (in the actions bar — see Phase 6).
- [x] **Treemap** of disk usage (`treemap` feature, `mise run run-map`): a third, co-visible pane
      below the browser (resizable split, on by default) so you see the **hierarchy and the map at
      once** (the split opens at ~half on first allocation). Its **seam bar** is **always visible** and
      names the bottom pane's **current subject** — the framed **directory** (name + size), a selected
      **file** (name + size), or a **multi-selection** (N items + total) — the map's header when
      expanded and a status line when collapsed. It carries an **expand/collapse toggle**
      (▸ collapsed / ▼ open) — collapsing hides just the map below it (flat to the seam), so the toggle
      stays reachable; the seam keeps naming the current subject even when collapsed.
      A **zoomable single-level** map: the current directory (named in the seam) + its
      children, squarified and sized by cached recursive `du`; **synced to the browser**; click a
      child directory to **zoom in**, click the frame (or its header) to **go up**. **Cross-modal
      hover**: hovering a row in the browser highlights the matching map cell and vice-versa (the
      cell layer is cached as a render node, so hover repaints only the one cell — no lag on large
      directories). Each cell starts from a hue derived from its name; a cell that would match a
      larger neighbour's hue turns away from it, so touching cells differ by at least 40° wherever
      16 turns of the colour wheel allow (cells 2 px or less across keep their name's hue).
- [x] **Cell labels carry name, size, and (for a folder) its direct contents** — drawn right on the
      segment (size, then `· N files · M folders`, each shown only when non-zero) when the cell is tall
      enough, so a GB-sized folder of subdirectories reads "… · 12 folders" rather than "0 files". The
      counts are memoised per directory so repeated renders don't re-scan. (An earlier floating hover
      panel for this was removed — getting a flicker- and ghost-free tooltip-style overlay reliably
      wasn't worth it; the info lives on the cell instead.)
- [x] **Animated zoom** on single-level parent↔child moves: a **two-layer camera** (the child's
      children and the parent level share one camera mapping the child's cell ↔ the viewport) — the
      new level emerges from / collapses into the child's cell while the other level scales and
      fades. **GPU-composited**: each layer is rasterised once into a `gdk::Texture` (a custom
      `gtk::Widget` + `snapshot`), then per frame only a transform + opacity (text-free during the
      morph so it scales cleanly). Eased ~200ms; survives rapid navigation. (`DESIGN.md` P7.)
- [x] **The bottom pane is always the map** while it's expanded: it frames the current directory and
      highlights the selected file or files (lightened, with an accent ring; the other cells stay as
      they are). The file preview lives in the columns
      (see Preview above), so selecting a file never swaps the map away (`DESIGN.md` P7).
- [x] **A directory with no disk usage is shown truthfully, not just "Empty".** A folder that
      holds only **empty subfolders / zero-byte files** has no area to draw, but it isn't empty — so
      the map falls back from *area ∝ size* to **one equal-area cell per child** (pale wash + subtle
      45° hatch, the vector-editor "blank" mark), each still named and drillable. The literal
      **"Empty folder"** text is reserved for a directory with **no entries at all** (`DESIGN.md` P7).
- [x] **Directory cells carry a "›"** (top-right) — the browser's drill affordance, so you can tell
      a folder from a file in the map without glancing at the columns; files are unmarked.
- [x] **File interaction in the map**: clicking a file cell selects its row in the browser, opening
      the preview column and highlighting the cell (mirrors selecting it in a column).
- [x] **Multiselect↔map tie** (P6): a multi-selection (Ctrl/Shift in a column) shows the **map with
      the set highlighted**, its count·size in the seam and the preview column —
      the set made spatial.
      Selecting from the map (a file, or the set) **scrolls the row into view** in the browser.
      *This completes the map feature.*
- [x] **Off-thread, progressively-refining disk-usage sizing**: the framed directory is read on a worker
      thread, and a directory whose child sizes aren't cached shows what's already known immediately with a **"Computing…" badge over the (still-refining) map**,
      while a worker thread walks the remaining children **all the way down** — no time budget — so the
      figures are **accurate**, not truncated. As each child's subtree finishes it lands on the map and
      the header total climbs (reading `~…` while children are still pending), in ~100 ms batches; when the last one settles
      the total is **exact** and the badge clears. Every fully-walked subtree is **cached** (in an
      **LRU-bounded** map, so an unbounded walk of a huge tree — worst case `/` — can't cache every
      directory on the disk for the session; an evicted directory is just re-walked on revisit), so
      revisits and drilling in are instant and a directory reads the **same size** whether it's a cell or
      the framed subject (the old fair-share **time budget** made a big tree read too small, and
      differently at different zooms — home might show 29 GB as a cell but 159 GB framed; both were
      undercounts). An unbounded walk is **cancelled the instant you navigate away** (an atomic generation
      compare), so a huge subtree can't pin a worker after you've moved on. Sizes are **real (allocated)
      storage** —
      `blocks × 512`, not the apparent `st_size`, at every level — so a sparse or pseudo file
      (`/proc/kcore` *reports* ~128 TB but allocates nothing) doesn't swamp the map. The walk **stays on
      the framed directory's filesystem, judged by the mount table on real paths** (`src/du.rs`):
      btrfs subvolumes of the same disk (`/home`, `/var/cache`, nested ones) count; other mounts (other
      disks, shares, ZFS datasets, bind mounts, a mounted btrfs top level), the pseudo-filesystems and
      snapshots (`.snapshots`, `_btrbk_snap`, `timeshift-btrfs`, any read-only subvolume) don't. The
      header says what it leaves out and, at a mount point, the disk's used space: `/  ≥ 333 GB · not
      counted: snapshots, 1 other mount, 66 unreadable folders · 415 GB used on this disk` (`≥` because
      unreadable folders are missing). **Hard links count once within a cell** (a file linked into two
      cells is in both). A change to the mount table drops the size cache. Cached sizes are dropped for the
      directories an action or command wrote to, and checked against each directory's inode and mtime,
      so a revisit after a change re-walks what changed. A change deeper down, made outside Astrolabe
      (a script emptying the trash), leaves those alone, so a **total older than five minutes is
      recounted in the background** whenever its parent is framed: the old total shows at once,
      marked `~`, the zoom plays, and the cell updates when the recount lands.

**Phase 5 — Command surface** — see LOG for the design
- [x] Layout skeleton (`console` feature, `mise run run-console`): fixed-height command region on
      top, browser below; scrolling transcript (entries bottom-anchored, chat-style), the path
      **breadcrumb as the seam bar**, and a multi-line input with a `❯` prompt — now the **log
      expand/collapse toggle** (▸ closed, ▲ open) — (aligned with the
      transcript carets) pinned at the seam (Enter submits, Shift+Enter = newline).
- [x] **Per-directory env contexts** (`context.rs`): `export`/`unset`/bare `NAME=VALUE` lines (several
      assignments, `unset A B`, single quotes kept literal) fold into the directory's context instead
      of running (each command is its own `sh -c`); a line with any operator, substitution or
      redirection runs in `sh` as typed; env **inherits down**
      the tree (deeper wins), values are `$var`-expanded at set-time. Interactive `export` is
      session-local (like a terminal). Commands also run through **`mise exec`** so they pick up the
      directory's **declared** env (matching a real terminal there); session overrides layer on top
      via `env`. A seam for a future continuously-existing-shell backend.
- [x] **Per-directory history**: each directory keeps its own transcript; navigating swaps it (its
      widget, so already-rendered output is untouched), with a faint "No history in this directory
      yet." in unvisited dirs. Together with the env contexts, navigating *is* switching contexts.
- [x] Execution (app-owned cwd): each command runs once via
      `gio::Subprocess` (async on the main loop) in the navigator's current dir; **output streams
      live** into the transcript (stdout + merged stderr, read in chunks and ANSI-stripped) so
      long-running commands show progress as it happens (escape sequences and `\r` redraws are
      handled across chunk boundaries); **`cd` with one plain argument is intercepted → navigates the
      browser** (the columns *are* the cwd; `cd build && make` runs in `sh`); other FS changes reflect via the live monitor. (No ANSI
      *colour* yet — a refinement.)
- [x] History is a **closable layer** (header toggle), **closed by default**: the command line
      (path bar + input) stays, only the scrollback collapses. It **opens only when a command produces
      output** (not on typing), and **grows to fit then scrolls** (starts at the first output's height,
      caps at ~280px). Each command row carries a **repeat** button (revealed on hover) to re-run it.
      History is optional context, not the always-on surface (`DESIGN.md` P5).
- [x] The seam bar is a **powerline** (`powerline.rs`): clickable path breadcrumb (left) + a
      right group with **runtime** versions (detected per dir — rust/node/go/python), **git**
      (branch + dirty; worktrees and submodules included), and a **clock** showing time since the
      last commit when in a repo (else the wall clock). Nerd Font glyphs (JetBrainsMono Nerd Font) with
      an angled cap; slow probes (git status, `<tool> --version`) run async after a 150 ms settle, stale
      answers are dropped, and versions are probed in and cached per project directory. `git status`
      runs with `--no-optional-locks`, so it never takes the index lock from a concurrent commit. Probes
      re-run on a location change and after each command. Runtimes need
      the tool on `PATH`, so launch via `mise run` (mise-activated env). (The old slim/transient-
      prompt idea stays obsolete — the input is the prompt, history is the transcript.) The
      breadcrumb **collapses from the left with a "…"** when it doesn't fit (root + … + the tail,
      keeping the current dir), scrolling only as a fallback, so it never grows the window; **hovering
      a segment highlights that directory in the columns and map** (cross-modal hover).
- [x] Results into the browser — **match badges + matched-file highlight** on the columns.

**Phase 6 — Acting on objects**
- [x] **Actions bar** as the **leftmost group of the header bar** (on standard window chrome,
      continuous with the title bar — it governs everything below, starting with navigation). The
      title bar shares the favourites rail's ground, in light and dark.
      `back forward │ undo redo │ sort show-hidden`. File actions have no buttons: they live on their keys and in the context menu. Its icon
      buttons are one step smaller than default header buttons. Back/forward
      walk a per-session history of visited locations (a new visit truncates the forward branch,
      browser-style); buttons enable/disable with the history position. Buttons read as chrome —
      **dimmed at rest, brightening on hover** (matching the favourites rail). The bar ends with the
      view section (after a separator): a **sort** menu whose button shows the current key and direction (see Phase 1), in the UI font's
      own weight where Adwaita would make it bold, and the
      **show-hidden** eye toggle. The **log show/hide** lives on the console's
      **`❯` prompt** (an expand/collapse arrow, ▸ closed / ▲ open), and the **map show/hide** lives in
      the map's seam bar (▸ closed / ▼ open) — so the header carries no view toggles.
- [x] **Undo / redo** (actions bar, next to `< >`; **Ctrl+Z** / **Ctrl+Shift+Z** in the browser):
      each mutating action is a reversible pair of commands, so undo runs its **inverse as a normal
      command** (P8) — trash → restore **exactly the trash entries that action made** (an older
      same-named item in the trash is left alone; if the entry is gone, undo says so and stays put),
      move/rename → move back, copy → trash the copies, new-folder → `rmdir`, compress → trash the
      archive. **Neither direction overwrites silently:**
      a move/rename **re-checks** the current filesystem on both redo *and* undo (its inverse is an
      `mv` back), and when something has taken a path since, undo/redo **refuses** and names what's in
      the way (no Replace while reversing a mistake); the entry stays put. The copy/trash/mkdir
      inverses can't clobber, so they skip it. An undo whose trashed items have left the Trash skips
      those with a note, and is dropped if nothing is left to do, so it can't block older entries. A
      Replace whose transfer fails halfway still leaves an undo entry that restores the replaced items. The entry
      moves between an undo and a redo stack, committed **only when its command succeeds** (a failed
      or polkit-cancelled step changes neither stack); a fresh action clears the redo branch. Both
      stacks are **global, not per-directory** (undo means "reverse my last action, wherever I am" —
      a temporal axis, unlike the per-directory transcript), and undo/redo elevate via `pkexec` like
      any action.
- [x] **Overwrite confirmation**: a copy or move (paste **or** drag-drop) into a directory that
      already holds a same-named entry first raises a modal **Replace / Cancel** dialog
      (`adw::AlertDialog`) naming the collisions — so overwriting is never silent. **Replace moves the
      existing items to the trash first** (a folder is swapped whole, never merged into), so undo
      restores them; Cancel aborts (and a cancelled move keeps its held set). Each item lands on its
      exact target (`cp -r -T` / `mv -T`), so an existing folder at the target is never descended into.
- [x] **Trash** (the first core action; **Ctrl+Backspace** in the browser): moves the selection to the
      trash via a real `gio trash` command routed through the normal execution path — so it streams, is
      recorded in the directory's history, and honours its context (P3). No confirmation (trash is
      reversible).
      The browser reflects the removal automatically (columns are `GtkDirectoryList`-backed, with
      live file monitors), which is also the answer to action↔UI sync in general. Deleting the folder
      you're *inside* also collapses cleanly: after a successful command the navigation path is pruned
      to its deepest still-existing directory (the monitors reflect a folder's contents, but the path
      itself has no monitor — see `DESIGN.md` P8), so no stale columns linger and the `cwd` a console
      command runs in can't point at a folder that's gone.
      Deleting the **selected** entry, by any means (an action, a typed command, another app),
      deselects it: the column notices its selected path is gone from disk and collapses as if
      empty space was clicked, so its preview closes and the map comes back.
- [x] **Copy / Move** via **mark-then-paste**: Copy or Cut holds the selection, then Paste drops it into the current directory as a real `cp -r`/`mv` (P8). A move clears
      the held set once it succeeds; a copy keeps it (paste into several places). **Copy and Cut also
      go on the system clipboard** in the formats other file managers read (`x-special/gnome-copied-files`,
      Dolphin's cut marker, `text/uri-list`, plain paths), and **Paste takes files copied or cut in
      other apps** (a cut there means move). Paste is enabled whenever something is held or the
      clipboard offers files; Esc releases our claim on the clipboard; a successful cut-paste empties
      it, as in Files. **Pasting a copy
      into its own folder duplicates** it as "name (copy).ext"; an item is never copied into itself.
      Two items with the same name can't be dropped into one folder (refused), and a copy or move
      still running holds its target names, so a quick second paste picks "(copy 2)" or asks.
      Actions refuse names that aren't valid UTF-8 (the command form can't carry them yet). **Cut greys
      out the held rows** (icon and name; a selected one keeps its selection bar) until the paste,
      **Esc**, or a successful **other file action** from the app (rename, trash, new folder, a
      drop, undo, a permission change …) ends the cut. Typed commands and scripts leave it.
- [x] **Each command owns its output block**, placed under its own `❯` line: output from a
      command still running lands there even after you navigate elsewhere, and concurrent commands
      don't mix. A running command shows a **stop** button, which ends every process it started
      (commands run in their own process group); elevated (`pkexec`) commands have none, since their
      processes run as root. A block keeps the last 256 KiB (older
      output is dropped with a marker) and redraws at most every 80 ms, so `yes` or a huge `cat`
      can't stall the app; multibyte characters split across reads are kept whole.
- [x] **The log opens only on output** (not on the act of running): a command — typed or action —
      that prints nothing leaves the log as it was; one that prints (often an error) gently slides it
      in (350ms). So a silent success never pops the panel; the browser shows the result via monitors.
- [x] **Rename** via **inline edit** in the column: a **slow single click on an already-selected
      file**, or the context menu, flips the name to an entry (name stem pre-selected);
      Enter commits as `mv -T`, Esc / click-away cancels. A name with `/`, or `.`/`..`, is refused,
      and so is a name already taken in the folder (pick another, as in Files) — a rename never
      replaces anything. A case-only rename on a case-insensitive filesystem (vfat, exFAT) works. The row keeps a stable structure (a `GtkStack`
      swaps label↔entry) so the recycler isn't disturbed. The renamed file **stays selected and
      scrolls back into view** (the column's `desired` follows to the new name, so the monitor-driven
      re-apply re-selects it) rather than dropping the selection.
- [x] **Create folder**: a real `mkdir` of a free "untitled folder" name in the current directory,
      which drops straight into inline rename once its row appears (via the monitor) — so you create
      and name in one gesture.
- [x] **Drag & drop**: drag a row (or the whole multi-selection it's in) onto a directory row
      (highlighted) to move it in, or onto a column's empty space to move into that directory. Runs as
      `mv` or `cp -r` (P8). **Works with other apps both ways**: rows are offered as a file list (so
      dragging into Firefox uploads, into a terminal pastes paths), and drops accept only file lists
      (plain dragged text is never taken for files). Default: **same filesystem ⇒ move, across
      filesystems ⇒ copy**; Ctrl copies (the cursor shows "+"), Shift moves; a source that only
      allows copy is never moved from. Remote or virtual URIs (sftp, trash) are refused in the log.
      Sources already in the destination are skipped. **Spring-loaded folders:** hovering
      a folder during a drag makes it **blink** and, after ~0.9 s, **open as the next column** — so you
      can drag *into* it and keep descending toward a deep drop target without dropping first (Finder's
      spring-loading). The already-open child is skipped (re-opening it would collapse mid-drag).
- [x] **Open files**: double-click (or Enter) opens a file with its default handler
      (`AppInfo::launch_default_for_uri`). A *slow* single click on a selected file renames instead
      (it waits the system double-click time, so a double-click wins).
- [x] **Quick Look** (**Space**): pops the selected file in a **floating previewer window** — GNOME
      **Sushi** via its `org.gnome.NautilusPreviewer2.ShowFile` D-Bus method (called natively over the
      session bus). Space again on the same file dismisses it (Finder's space-to-preview). A leaf
      launch, like Open — not a filesystem action; needs `sushi` installed (else the call is a no-op).
- [x] **Context menu** (right-click): a native GTK menu laid out in **GNOME Files 51's sections and
      order**, each item showing its shortcut. On a row: **Extract** (an archive), **Open With
      ⟨default app⟩** and an **Open With ▸** submenu of the apps for its type (a single file),
      **Scripts ▸** (while the scripts folder holds any) │
      **Cut / Copy** │ **Rename… / Paste Into Folder** (a folder, while a set is held) **/ Compress /
      Move to Trash / Delete Permanently…** │ **Open in Terminal / Add to Favourites** (a folder) │
      **Properties**. At the Trash's top level the file actions become **Restore From Trash / Delete
      From Trash…** and Cut goes; inside a trashed folder there are none, and empty space offers no
      New Folder, New Document or Paste (the app refuses those there). A multi-selection containing
      the row drops the single-item entries. Open With lists apps by the file's name-based type,
      sniffing the file only when its name gives none. On empty space:
      **New Folder… / New Document ▸ / Open in Terminal** │ **Paste** (while a set is held) **/ Select
      All** │ **Empty Trash…** (in the Trash) │ **Properties** (of the column's folder). Each item runs
      the same action as its key. Right-click targets the row, or the multi-selection holding it,
      without navigating into it;
      a left click on that row afterwards opens it (preview or descend) instead of starting a rename.
      In a column whose rows fill its height, the only empty space is the list's 8 px bottom
      padding, at the end of its scroll; Paste and New Folder stay on their keys.
- [x] **New Document ▸** lists the files in your templates folder (`XDG_TEMPLATES_DIR`, normally
      `~/Templates`) by name without extension, sub-folders as submenus, as Files does; it's hidden
      while the folder holds no templates. Choosing one copies it into the column's folder under the
      template's name (made unique), as a recorded command that undo trashes, then drops into rename.
- [x] **Scripts ▸** runs your scripts on the selection, as GNOME Files does, from the same folder
      (`~/.local/share/nautilus/scripts`), so a script works in both. It lists the executable files
      there by full name, sub-folders as submenus, then **Open Scripts Folder**, which shows the
      folder in the columns. A script runs in the column's folder with the selected names as
      arguments and the variables Files sets (`NAUTILUS_SCRIPT_SELECTED_FILE_PATHS`,
      `NAUTILUS_SCRIPT_SELECTED_URIS`, `NAUTILUS_SCRIPT_CURRENT_URI`), in Astrolabe's own
      environment (no folder overrides or mise toolchain, as in Files). The log records it
      (`~/'.local/share/nautilus/scripts/…' 'name'`), streams its output and offers the stop
      button. It is not undoable. Not offered in the Trash.
- [x] **Open in Terminal**: launches your terminal (`$TERMINAL`, else `xdg-terminal-exec`, else the
      first known terminal on `PATH`) running your shell in the clicked folder (or the column's
      folder from empty space) — a leaf launch like Open, not a filesystem action.
- [x] **Compress**: zips the selection into `archive.zip` in its directory (via `bsdtar`, an
      always-present libarchive tool), then drops into rename on the new archive. Context menu.
- [x] **Trash view**: in the Trash folder (the Trash favourite) the context menu offers **Restore
      From Trash** (puts the selected trashed items back where they came from, read from their
      `.trashinfo`; undo trashes them again; refused if something now occupies the original path) and,
      on empty space, **Empty Trash…** (asks first). On trashed items the Delete key / context menu **delete
      permanently** (asking first), through `gio remove trash:///…` so the `.trashinfo` goes too. Inside
      the Trash, rename, cut, paste, new folder and trashing again are refused — they would orphan the
      items' records; opening a trashed folder to look inside is fine. Covers the home trash; items trashed on other drives live in those drives'
      own `.Trash-<uid>` folders.
- [x] **Extract Here** (context menu on an archive — zip, tar.*, 7z, rar, iso, deb …): unpacks with
      `bsdtar` into a new folder beside it named after the archive ("photos.tar.gz" → "photos/", or
      "photos 2/" if taken), then drops into rename on it. Undo trashes the folder.
- [~] **Quality-of-life**: **"share via"** — **dropped** (out of scope; Phase 6 is otherwise complete).
- [x] **Search → results view** (`results.rs`): a recognised search on the command line —
      `grep`/`rg`/`find`/`fd`, the **index-backed** `locate`/`plocate` (a filename search answered from
      the plocate DB rather than a live walk – but with plocate 1.1.25's default `PRUNE_BIND_MOUNTS`,
      `updatedb` skips a btrfs `@home` subvolume mounted at `/home`, so on such a machine the DB holds
      nothing under home until `/etc/updatedb.conf` sets `PRUNE_BIND_MOUNTS = "no"`, as it does here),
      or a `glob <pattern>` convenience
      (→ `find . -name`) — runs as usual but
      **routes its output to a results pane** instead of the transcript (the command is still echoed +
      recorded). The pane is a **virtualised `GtkListView`** between the console and the browser,
      **resizable** (a paned handle) and **closeable**; a file is listed **once, at its first match**
      (grep prints a line per match; the count is of files); grep hits show `path:line  match`, find/glob/locate
      show paths. The `GtkListView` virtualises the *widgets* (only on-screen rows are built); the
      *model* is capped at the first **5000** rows (with an `N of M results` note), the **parse** stops
      storing past that cap, and the **upstream stdout read is byte-capped** (8 MiB → the pipe is
      closed, the producer gets `EPIPE`, and the title flags the output as truncated) — so a
      match-everything search (`grep . /`) can't OOM at any stage of ingestion. stdout and stderr are
      read **at the same time**, so a search with lots of errors (`find /` as a user) can't stall on a
      full pipe. **stdout** becomes the list (empty on no matches), even when some paths errored;
      **stderr** (errors) goes to the transcript; a search that printed only errors leaves the pane
      closed. Concurrent searches each keep their own query and base directory. The command + a `N results` summary are recorded in the
      log (building history, without opening it), and a **busy spinner** shows in the seam bar while any
      command runs. **Selecting a row – a click or the arrow keys – steers the browser** to that file
      (a click on the selected row, or Enter, steers there again after you've browsed away) (directory + selection +
      preview) and, for a grep hit, **scrolls the preview to + highlights the matched line**.
- [x] **Indexed search** (`search.rs`): type **`s <words>`** in the console (long form `search`;
      **Ctrl+F** puts `s ` there) and the results pane right below the line fills **as you type**;
      **Enter** logs the search with its result count; **Esc** clears the line, closing the results
      of a search still being typed. A search's words get history suggestions, no path completion. A query covers the **folder you're in** and everything
      below it – fixed when the line becomes a search, so following a hit doesn't move it – and
      **"Search all of Home"** in the results header widens it. Words match in any order,
      ignoring case. Results land in the results pane: **names first**, then **content hits**, the
      first 20 with a snippet of the matching text. Two sources answer at once, each a killable
      subprocess, and a new keystroke (150 ms settle) stops the last query's: **LocalSearch**, GNOME's
      indexer, via `tinysparql query` (names by substring, ~70–300 ms over 70 000 files; contents
      ranked by full-text word prefix, ~0.1 s, then snippets for the top 20, ~0.5 s for "the"); and a **live
      `fd` walk** (`find` without it) for the names the index can't see – it skips hidden files and any
      folder holding a `.git`, so repositories come from the walk. The walk honours `.gitignore`, and
      hidden files count only while they're shown. Without LocalSearch the title says "names only".
      **Byte-identical copies** fold into one row: listed files of equal size are compared off the
      main thread (last block first, then the whole file; up to 256 MiB, against at most 8 others of
      that size; never on network or FUSE mounts; abandoned when the search is), and the higher-ranked row
      gets "(+N identical)" with every location in its tooltip. Same-named files that differ stay
      separate rows. The logged count includes the copies.
      A submitted search's stop button stops it and keeps what it found; a console `grep`/`find` that started
      before a newer search and finishes after it logs its count without replacing the list.
- [x] **Results routed into the browser**: while the results pane is open, the columns show **match
      badges** on directories (an accent pill counting the matching files *inside* a directory's subtree) and a
      **accent wash on matched files** (lighter than the selection bar) — so the hits are also navigable spatially, not just as a
      flat list. Computed from a shared index (matched paths + per-ancestor counts) built once per
      search; consulted per *visible* row, so there's no cross-folder concurrency problem. Lives with
      the results pane: cleared when it closes.
- [x] **Console autocompletion** — **live as you type** (`complete.rs` logic, `completion.rs` UI):
      suggestions for the token under the cursor — **command names** (PATH executables + built-ins) in
      command position, **paths** (relative to the directory, `~`/hidden-aware) elsewhere. **One match**
      shows as **ghost text** accepted with **Tab**; **several** show in a **dropdown** at the fragment.
      The dropdown isn't pre-selected — **Enter submits** the line until you've **↓/↑**'d into a choice
      (then Enter/Tab/click accepts it); **Tab** always takes the first; **Esc** dismisses. Directory-only
      commands (`cd`/`pushd`/`rmdir`) offer **only directories**. Completing a directory chains into its
      contents; suggestions clear when you navigate away. Tokens are read the way `sh` reads words
      (quotes, backslash escapes), and a completion is inserted **quoted in the style you started**
      (`my\ file`, or the open quote closed), so names with spaces or `$`/`;` stay one argument.
      Listings and the `PATH` (plus the directory's `mise bin-paths`) are cached and re-read when a
      directory's mtime changes. (Per-command **flags/sub-commands** are
      deferred to an optional `carapace`-if-present layer.)
- [x] **History autosuggestion** — the directory's past **typed** commands (not action-issued ones)
      flow through the **same** ghost/dropdown surface: a line you've run before that extends what
      you've typed is offered (most-recent-first), merged ahead of token completions.
- [x] **Command replay** — **↑** recalls the directory's previous commands (newest first), ready to
      submit; **↓** walks back toward newer and restores the draft past the newest. (↑/↓ drive the
      completion dropdown when it's open; recall takes over when it isn't.)
- [x] **Syntax highlighting** in the input: with `syntax`, the command line is a `GtkSourceView` with
      the shell language + the app's light or dark scheme (plain `TextView` fallback otherwise). Ghost text is
      forced to stay dim above the highlighting (top tag priority).
- [x] **Ownership / sudo elevation**: a mutating action (trash / paste-move / paste-copy / rename /
      new-folder / compress / drag-drop) whose **write target isn't user-writable** (the directory's
      `access::can-write` — the same signal the padlock shows) is wrapped in **`pkexec`** so it raises
      a polkit prompt and runs elevated instead of failing with `EACCES`. A **permission change**
      (chmod from Properties) elevates on **ownership** instead — chmod needs to own the file, whatever
      its folder allows. Both are checked at every run (forward, undo, redo). Still one execution path
      (P8): the action just builds a `pkexec sh -c '…'` command. (Needs `pkexec` + a polkit
      authentication agent in the session; without one, pkexec's error streams to the log.)

(Once-listed but **dropped**: a full-screen-TUI guard for the console. See `LOG.md`.)

**Phase 7 — Files replacement** (scope moved 2026-11-19; `DESIGN.md` North star, P3)
- [x] **Review fixes**: the 2026-11-19 code review's correctness and performance findings.
- [x] **System integration**: single instance with a window per launch, Ctrl+N/W/Q, open-on-file,
      `org.freedesktop.FileManager1` while default, `set-default` / `unset-default` (see Standalone
      install).
- [x] **Clipboard & drag-and-drop with other apps** (see Copy / Move and Drag & drop).
- [x] **Standard shortcuts** (see Keyboard above), including `/` find and a confirmed Shift+Delete.
- [x] **Trash view** with Restore and Empty Trash (Phase 6 list).
- [x] **Devices** in the rail (below the favourites; see Favourites).
- [x] **Extract archives** (Extract Here, above).
- [x] **Progress** for long copies and moves: after a second, a bar under the command in the log
      shows bytes copied of the total (targets' size against the sources', walked off the main
      thread, at most once a second and backing off on big trees); it opens the log once, and closing
      the log again sticks. Stop cancels.
- [x] **Properties** (context menu, **Alt+Enter**, or another app's `ShowItemProperties`): an
      `adw::Dialog` with name, type, size (space on disk and content, counted off the main thread by
      the map's rule, with what it leaves out, cancelled on close), location (click to go there), link target, times, owner
      and group, and **permissions** as owner/group/others × read/write/execute toggles (mixed bits
      show as inconsistent for a multi-selection; "Allow running as a program" for files). **Apply**
      runs a recorded, reversible `chmod` listing only the items that change; undo restores each
      item's own octal mode.
- [x] **Thumbnails** in the rows (on by default; start with `--no-thumbnails` for MIME icons). Read from the freedesktop cache (`~/.cache/thumbnails`, as GIO and
      Nautilus do); missing ones are made by the installed thumbnailers (`/usr/share/thumbnailers`:
      glycin, ffmpegthumbnailer, evince/papers, gsf-office) **sandboxed in bubblewrap** (read-only
      `/usr`, no network, CPU and file-size limits) and written back for other apps. Only bound rows
      ask, after a 60 ms settle; workers take the newest request first; local files ≤ 50 MiB, never
      generated on network/FUSE mounts. Load and scroll cost measured unchanged within noise (5,000
      JPEGs: load 207 → 214 ms, p95 frame tick 16.4 → 16.3 ms). Needs `bubblewrap` for generation.

## Key references
- [`euclio/fm`](https://github.com/euclio/fm) (MIT) — Rust/GTK4/relm4 Miller-columns FM — **primary reference / base**
- [`gtk4-rs`](https://github.com/gtk-rs/gtk4-rs), [`relm4`](https://relm4.org), [`libadwaita`](https://gnome.pages.gitlab.gnome.org/libadwaita/)
- [`GtkDirectoryList`](https://docs.gtk.org/gtk4/class.DirectoryList.html), [`GtkListView`](https://docs.gtk.org/gtk4/class.ListView.html)
- [Pantheon Files](https://github.com/elementary/files) — behavior reference (Vala/GTK3)
- [Miller columns](https://en.wikipedia.org/wiki/Miller_columns) — background + usability
- GPUI watch: [zed#55857](https://github.com/zed-industries/zed/pull/55857)
