# Astrolabe

Astrolabe is a [Miller-column](https://en.wikipedia.org/wiki/Miller_columns) file manager for Linux.

It shows
several levels of the folder tree side by side, previews the selected file next to them, and
draws a disk-usage map below. Above the columns sits a command line that runs commands in the
folder you're looking at. Every file action runs as a shell command you can see and undo.
Astrolabe is written in Rust with GTK4 and libadwaita, and can stand in for GNOME Files day to
day.

It's named after the [astronomical instrument](https://en.wikipedia.org/wiki/Astrolabe) that serves as a star chart and physical model of the visible sky, inclinometer and calculation device capable of working out several kinds of problems in astronomy. I've picked the name because Astrolabe is meant to be an orientation device for your filesystem with multiple deeply integrated functions to navigate and understand it better.

## Features

- **Columns over the whole machine.** The leftmost column is always `/`, so wherever you go you
  see the chain of folders that leads there. Move with the arrow keys or `h` `j` `k` `l`, or the
  mouse. Columns keep the width you give them, and every column sorts by name, type, dates or
  size. Tabs across the top of the window each keep a location and its history.
- **A preview column.** Images (pinch to zoom), videos and audio (a frame or cover; click to play, videos muted),
  every page of a PDF (scroll, page, zoom), rendered Markdown, pretty-printed JSON and
  syntax-highlighted text, under a header with the file's type, dates and link target.
- **A disk-usage treemap** below the columns, showing the current folder's contents as areas sized
  by the space they take. It follows the columns, zooms one folder level at a time and states what it didn't count.
- **A built-in command line.** Commands run in the folder you're in, with that folder's own
  history and environment variables (and its `mise` toolchain, if mise is installed); their output
  goes to a log above the columns. `cd` moves the columns. `grep`, `find`, `fd` and `locate` send
  their hits to a results list and mark them in the columns.
- **Search as you type.** `s <words>` (or Ctrl+F) finds file names and contents below the current
  folder, using GNOME's LocalSearch index and a live scan of the folder.
- **Undoable file actions.** Copy, cut and paste (interoperable with other file managers), drag
  and drop, rename, trash and restore, new folders and documents from templates, compress and
  extract, permissions. Each runs as a shell command recorded in the log; Ctrl+Z undoes it, and
  overwriting always asks first. Actions on folders you can't write ask for a password through
  polkit.
- **Desktop integration.** A rail of favourites and removable or network devices; Open With,
  your Nautilus scripts, Open in Terminal, Quick Look through GNOME Sushi. Astrolabe can be the
  default folder handler and answer other apps' "Show in folder".

[`FEATURES.md`](./FEATURES.md) describes all of this in detail.

## Requirements

Astrolabe is developed and tested on Arch Linux (CachyOS) under Wayland. It needs GTK ≥ 4.12,
libadwaita ≥ 1.5, GtkSourceView 5 and poppler-glib, to run and to build:

```sh
sudo pacman -S gtk4 libadwaita gtksourceview5 poppler-glib
```

Building also needs [rustup](https://rustup.rs) (it installs the Rust version pinned in
`rust-toolchain.toml`) and a C toolchain with pkg-config (`sudo pacman -S rustup base-devel`).

Optional:

| Package (Arch) | For |
|---|---|
| `glycin` | image previews (GTK ≥ 4.20 decodes images through it) |
| `localsearch`, `tinysparql` | the indexed part of search (names and contents) |
| `fd` | the live part of search (falls back to `find`) |
| `bubblewrap` | generating missing thumbnails, sandboxed |
| `ffmpegthumbnailer` | video and cover-art thumbnails, and the preview's still |
| `gst-plugins-good`, `gst-libav` | playing video and audio in the preview |
| `sushi` | Quick Look (Space) |
| `polkit` and an authentication agent | actions on folders you can't write |
| `libarchive` (`bsdtar`) | Compress and Extract |
| `gvfs-mtp`, `gvfs-smb` | phones and SMB shares in the device rail |
| `git` | branch and changes in the path bar |
| `ttf-jetbrains-mono-nerd` or `ttf-nerd-fonts-symbols` | the path bar's symbols |
| `xdg-terminal-exec`, or `$TERMINAL` set | Open in Terminal (else the first known terminal found) |
| `papirus-icon-theme` | specific icons per file type |
| `mise` | per-folder toolchains and environment for console commands |

## Install

**Prebuilt:** each release on the [Releases](https://github.com/wowo101/astrolabe/releases) page
has an `x86_64` tarball. It is built on current Arch Linux and links against that system's library
versions, so it suits Arch and its derivatives; elsewhere, build from source. Extract it and run
`./install.sh`.

**From source:**

```sh
git clone https://github.com/wowo101/astrolabe && cd astrolabe
dist/install.sh          # release build → ~/.local/bin, plus a launcher entry and icons
dist/set-default.sh      # optional: make Astrolabe the folder handler and "Show in folder" target
```

`dist/unset-default.sh` hands both roles back to the previous file manager, and
`dist/uninstall.sh` removes the installed files (your favourites stay in
`~/.config/astrolabe`). For a system-wide install, build as yourself, then install as root:

```sh
cargo build --release --features console,syntax,treemap,pdf
sudo env PREFIX=/usr/local dist/install.sh
```

With [mise](https://mise.jdx.dev), the scripts also run as `mise run install`, `set-default`,
`unset-default` and `uninstall`. [`dist/README.md`](./dist/README.md) explains what each script
changes.

Astrolabe runs as a single instance. After reinstalling, quit it (Ctrl+Q) so the next launch
starts the new build.

## Usage

`astrolabe [DIR | FILE | URI]` opens a window at a folder, or at a file's folder with the file
selected (default: the current directory). With Astrolabe running, the launch opens a new window
in it. `--no-thumbnails` shows file-type icons instead of thumbnails and video or audio stills.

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
| `ö` `ä` | previous / next page of a previewed PDF (keys of a German keyboard; on other layouts, use the ‹ › buttons on the page) |
| Ctrl+T / Ctrl+W | new tab / close tab |
| Ctrl+Tab / Ctrl+Shift+Tab | next / previous tab |
| Ctrl+N / Ctrl+Q | new window / quit |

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
