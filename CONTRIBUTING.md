# Contributing

How to build, test and release Astrolabe, and how the code and its documents are laid out.

Contributions are accepted under the project's licence, the [MPL-2.0](./LICENSE). A new source file
starts with the line `// SPDX-License-Identifier: MPL-2.0` (or the comment form of its language).

## Building and running

The Rust toolchain is pinned in `rust-toolchain.toml`; rustup picks it up. The libraries are
listed in the README's [Requirements](./README.md#requirements).

Four Cargo features make up the full app; the release build enables all of them:

| Feature | Adds | Needs |
|---|---|---|
| `console` | the command line, log, results pane, favourites rail, file actions | – |
| `syntax` | syntax highlighting in previews and the command line | GtkSourceView 5 |
| `treemap` | the disk-usage map | – |
| `pdf` | the PDF preview | poppler-glib |

```sh
cargo run --features console,syntax,treemap,pdf      # the full app, from the current folder
cargo run                                            # the bare navigator, no optional features
```

With mise, `mise run run-map` runs the full app and `mise run install` installs a release build.
Debug builds run as independent processes; set `ASTROLABE_UNIQUE=1` to test single-instance
behaviour with one.

## Tests

```sh
cargo test --features console,syntax,treemap,pdf
```

These need no display. Four tests need GTK on a display and are ignored by default; they run on
GTK's Broadway backend, so nothing appears on your desktop. Start `gtk4-broadwayd :9`, then run
them one at a time (GTK initialises once per process):

```sh
env GDK_BACKEND=broadway BROADWAY_DISPLAY=:9 cargo test --features console,syntax,treemap,pdf -- --ignored sort_orders
```

The others are `clipboard_round_trip`, `typing_before_ghost` and `pdf_view_in_a_window`.

CI (`.github/workflows/ci.yml`) builds with all features and with none, runs clippy with warnings
denied and runs the tests on a private session bus. The trash tests need the gvfs daemon and skip
themselves where `gio trash` refuses the temporary folder (a tmpfs `/tmp`);
`ASTROLABE_REQUIRE_TRASH=1` turns the skip into a failure, as CI does. CI has no `fd`, so code that
picks a tool from `PATH` takes the tool as an argument in tests and covers each branch.

## How it's built

Astrolabe is a [relm4](https://relm4.org) application on GTK4 and libadwaita. GTK4 was chosen for
its native Wayland scrolling, which a column browser leans on more than anything else.

- **Navigation state** is one value: the list of directories open as columns plus the focused
  one (`NavState` in `app.rs`). The columns, path bar, map and preview follow it.
- **A column** is a `GtkListView` over a `GtkDirectoryList`, which loads asynchronously and follows
  changes through a file monitor. A per-column reconcile catches the changes the monitor coalesces
  away, such as an editor's write-then-rename. Rows enumerate only cheap attributes, so folders
  with thousands of files load and scroll smoothly.
- **File actions** are shell commands. A GUI gesture builds a command (`gio trash`, `mv -T`,
  `cp -r -T`, `bsdtar`, `chmod`) and runs it through the same path as a typed command, so it is
  logged and its inverse is recorded for undo (`actions.rs`; DESIGN.md P3 and P8).
- **Slow work runs off the main thread**: previews, thumbnails, disk usage, search and PDF pages
  each have their own workers, and drop their results once the selection moves on.

[`DESIGN.md`](./DESIGN.md) explains the principles behind these choices.

## Code layout

| File | Holds |
|---|---|
| `main.rs` | start-up |
| `launch.rs` | the single instance, its windows, start arguments, the `FileManager1` D-Bus service |
| `app.rs` | the root component: column stack, panes, menus, keys, action dispatch |
| `tabs.rs` | the tab list and the tab strip |
| `column.rs` | one Miller column: list, sorting, selection, rename, drag and drop |
| `preview.rs` | the preview column: images, text, Markdown, JSON, metadata |
| `media.rs` | the video and audio preview: still, play button, player |
| `pdf.rs` | the PDF preview: page layout, rendering worker, zoom |
| `thumbnails.rs` | row thumbnails and the media preview's still: cache lookup, sandboxed generation, texture cache |
| `treemap.rs` | the disk-usage map |
| `du.rs` | the one rule behind every size total |
| `console.rs` | the command line and per-folder log |
| `context.rs` | per-folder environment |
| `complete.rs`, `completion.rs` | completion logic and its UI |
| `powerline.rs` | the path bar with git and runtime status |
| `results.rs` | the results pane for search commands |
| `search.rs` | the indexed search (`s <words>`) |
| `actions.rs` | building action commands, undo and redo, the overwrite guard, `pkexec` |
| `clipboard.rs` | clipboard and drag-and-drop formats |
| `properties.rs` | the Properties dialog and its reversible `chmod` |
| `favourites.rs`, `devices.rs` | the rail: favourites, drives and network mounts |
| `theme.rs` | light and dark colours |
| `util.rs` | shared helpers |
| `styles.css` | the stylesheet |

`dist/` holds the install scripts, the launcher entry and the icons ([`dist/README.md`](./dist/README.md)).

## Documents

Each document has one job, and a change updates the ones it affects in the same commit:

- `README.md` – what Astrolabe is and how to install and use it.
- `FEATURES.md` – how every feature behaves now.
- `DESIGN.md` – the principles and the architecture they shape. A change that moves a principle
  updates it and says why in `LOG.md`.
- `LOG.md` – the dated reasoning behind each change, newest first: alternatives, measurements,
  which layer gave.
- `BACKLOG.md` – open work.

## Releases

A release is a version tag. Bump `version` in `Cargo.toml`, run `cargo build` to refresh
`Cargo.lock`, commit, then tag and push:

```sh
git tag -a vX.Y.Z -m "Astrolabe X.Y.Z"
git push && git push origin vX.Y.Z
```

The tag starts `.github/workflows/release.yml`. It builds with all features inside an Arch
container, so the binary links against the library versions of a rolling Arch system, packages
`astrolabe-X.Y.Z-x86_64-linux.tar.gz` with its `.sha256`, and publishes both as a GitHub release.
The tarball carries `LICENSE`, `NOTICE`, the GPL-3.0 text (the binary links GPL Poppler) and
`THIRD-PARTY-LICENSES.txt`, which `dist/third-party-licenses.py` writes from the compiled crates.
Pushing to `main` alone runs CI only.
