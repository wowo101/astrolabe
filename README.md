# Astrolabe

A Miller-column file manager for Linux, in the spirit of the macOS Finder's column view. It shows
several levels of the folder tree side by side, previews the selected file next to them, and
draws a disk-usage map below. A command line replaces the terminal pane, and every file action
runs as a recorded command you can undo. Astrolabe is written in Rust with GTK4 and libadwaita,
and is meant to replace GNOME Files for daily use.

## Features

- **Columns over the whole machine.** The leftmost column is always `/`, so wherever you go you
  see the chain of folders that leads there. Move with the arrow keys or `h` `j` `k` `l`, or the
  mouse. Columns keep the width you give them, and every column sorts by name, type, dates or
  size.
- **A preview column.** Images (pinch to zoom), every page of a PDF (scroll, page, zoom),
  rendered Markdown, pretty-printed JSON and syntax-highlighted text, under a header with the
  file's type, dates and link target.
- **A disk-usage map** below the columns, synced with them. It zooms one folder level at a time,
  counts real disk usage, stays on the framed folder's filesystem and says what it left out.
- **A command line instead of a terminal pane.** Commands run in the folder you're in, with that
  folder's history and environment (and its `mise` toolchain, if mise is installed). `cd` moves the columns. `grep`, `find`,
  `fd` and `locate` send their hits to a results list and mark them in the columns.
- **Search as you type.** `s <words>` (or Ctrl+F) finds names and contents below the current
  folder, from GNOME's LocalSearch index and a live `fd` walk.
- **Undoable file actions.** Copy, cut and paste (interoperable with other file managers), drag
  and drop, rename, trash and restore, new folders and documents from templates, compress and
  extract, permissions. Each runs as a shell command shown in the log; Ctrl+Z undoes it, and
  overwriting always asks first. Actions on folders you can't write ask for a password through
  polkit.
- **Desktop integration.** A rail of favourites and removable or network devices; Open With,
  your Nautilus scripts, Open in Terminal, Quick Look through GNOME Sushi. Astrolabe can be the
  default folder handler and answer other apps' "Show in folder".

[`FEATURES.md`](./FEATURES.md) describes all of it in detail.

## Requirements

Astrolabe is developed and tested on Arch Linux (CachyOS) under Wayland.

To build, you need Rust (the toolchain is pinned in `rust-toolchain.toml`; rustup installs it)
and these libraries with their development files: GTK ≥ 4.12, libadwaita ≥ 1.5, GtkSourceView 5
and poppler-glib. On Arch:

```sh
sudo pacman -S gtk4 libadwaita gtksourceview5 poppler-glib
```

Optional at runtime:

| Package (Arch) | For |
|---|---|
| `glycin` | image previews (GTK ≥ 4.20 decodes images through it) |
| `localsearch`, `tinysparql` | the indexed part of search (names and contents) |
| `fd` | the live part of search (falls back to `find`) |
| `bubblewrap` | generating missing thumbnails, sandboxed |
| `sushi` | Quick Look (Space) |
| `polkit` and an authentication agent | actions on folders you can't write |
| `libarchive` (`bsdtar`) | Compress and Extract |
| `gvfs-mtp`, `gvfs-smb` | phones and SMB shares in the device rail |
| `papirus-icon-theme` | specific icons per file type |
| `mise` | per-folder toolchains and environment for console commands |

## Install

**Prebuilt:** each release on the [Releases](https://github.com/wowo101/astrolabe/releases) page
has an `x86_64` tarball, built on Arch so it links against a rolling Arch system's libraries.
Extract it and run `./install.sh`.

**From source:**

```sh
git clone https://github.com/wowo101/astrolabe && cd astrolabe
dist/install.sh          # release build → ~/.local/bin, plus a launcher entry and icons
dist/set-default.sh      # optional: make Astrolabe the folder handler and "Show in folder" target
```

`dist/unset-default.sh` hands both roles back to the previous file manager, and
`dist/uninstall.sh` removes everything. Set `PREFIX` to install elsewhere
(`env PREFIX=/usr/local sudo dist/install.sh`). With [mise](https://mise.jdx.dev), the same
scripts run as `mise run install`, `set-default`, `unset-default` and `uninstall`.
[`dist/README.md`](./dist/README.md) explains what each script changes.

Astrolabe runs as a single instance. After reinstalling, quit it (Ctrl+Q) so the next launch
starts the new build.

## Usage

`astrolabe [DIR | FILE | URI]` opens a window at a folder, or at a file's folder with the file
selected (default: the current directory). With Astrolabe running, the launch opens a new window
in it. `--no-thumbnails` shows file-type icons instead of thumbnails.

The essential keys:

| Keys | Action |
|---|---|
| ↑ ↓ ← → or `k` `j` `h` `l` | move within and between columns |
| Enter, double-click | open with the default app |
| Space | Quick Look |
| `/` | find in the column |
| Ctrl+C / Ctrl+X / Ctrl+V | copy / cut / paste |
| F2, or a slow click on a selected file | rename |
| Delete | move to the Trash |
| Ctrl+Z / Ctrl+Shift+Z | undo / redo |
| Alt+← / Alt+→ / Alt+↑ | back / forward / parent folder |
| Ctrl+L / Ctrl+F | type a location / search, in the command line |
| Ctrl+H | show hidden files |
| `ö` `ä` | previous / next page of a previewed PDF |
| Ctrl+N / Ctrl+W / Ctrl+Q | new window / close window / quit |

The full list is in [`FEATURES.md`](./FEATURES.md#keyboard).

## Documentation

- [`FEATURES.md`](./FEATURES.md) – how everything behaves, area by area.
- [`DESIGN.md`](./DESIGN.md) – the principles behind the design and the architecture they shape.
- [`LOG.md`](./LOG.md) – the dated reasoning behind each change, newest first.
- [`CONTRIBUTING.md`](./CONTRIBUTING.md) – building, testing, the code's layout and releases.
- [`BACKLOG.md`](./BACKLOG.md) – known gaps and open follow-ups.

## Credits

Astrolabe's column navigation was first worked out by studying [euclio/fm](https://github.com/euclio/fm),
a Rust, GTK4 and relm4 file manager with Miller columns. It is built on
[gtk4-rs](https://gtk-rs.org), [relm4](https://relm4.org), [libadwaita](https://gnome.pages.gitlab.gnome.org/libadwaita/)
and [poppler](https://poppler.freedesktop.org). The app icon's provenance is in
[`dist/dev.wopperer.Astrolabe.png.LICENSE`](./dist/dev.wopperer.Astrolabe.png.LICENSE).

## Licence

Astrolabe is licensed under the [Mozilla Public License 2.0](./LICENSE): you may use, change and
build on it, in open or closed projects, as long as changes to Astrolabe's own files stay open
under the same licence. Release binaries link the GPL-licensed Poppler library for PDF previews,
so they are distributed as a whole under the GPL, version 3. [`NOTICE`](./NOTICE) has the details
and the third-party notices.
