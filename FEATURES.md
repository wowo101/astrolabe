# Astrolabe – feature reference

This is the detailed reference to what Astrolabe does. [`README.md`](./README.md) is the overview
and install guide; [`DESIGN.md`](./DESIGN.md) holds the principles behind the behaviour (cited
here as P1–P8).

Some features depend on a build feature: `console` (the command surface, favourites rail, file
actions, search), `syntax` (highlighting), `treemap` (the disk-usage map) and `pdf` (PDF preview).
Release builds enable all four.

## Columns and navigation

- **Miller columns.** Each directory level is one list; selecting an entry truncates the columns to
  its right and appends the next column (for a directory) or the preview column (for a file or a
  multi-selection). Re-selecting the directory that is already the next column collapses to it
  without reloading it. Clicking a column's empty space deselects it and collapses the columns to
  its right.
- **One tree.** The leftmost column is always `/`. Every move – a favourite, the start directory, a
  `cd` – jumps to a point in the one tree and shows the chain from `/` down; nothing confines
  navigation under a per-session root. The visible columns are a function of the path of selected
  entries (P2).
- **Keyboard and mouse.** Arrows or `hjkl` move within and between columns; the selection scrolls
  into view. These keys act only while focus is in the columns, so they never intercept typing in
  the console.
- **Live directories.** Columns load asynchronously and update as files change on disk, including
  the create-then-rename “atomic writes” of editors and sync tools, which the file monitor alone
  can miss. Directories with thousands of entries load and scroll smoothly. The selection survives
  live refreshes.
- **Column width.** Columns open at a fixed width – about an eighth of the first monitor's width,
  clamped to 140–900 px – so a half-screen window shows about four. Opening or closing columns and
  resizing the window never rescale a column. Drag the thin handle on a column's right edge to
  resize it (1:1 with the pointer once past the drag threshold), or double-click it to fit the
  widest visible name, up to 900 px. The stack scrolls horizontally to keep the active edge visible.
- **Column header.** Each column shows what it holds – “3 folders · 9 files (2.1 MB)”: the files
  directly in the folder and their space on disk. Subfolders are sized by the map and Properties.
- **Hidden files** are hidden by default, revealed by the eye toggle (Ctrl+H) and automatically when
  you navigate into a dot-directory, and dimmed when shown.
- **Sorting.** A sort switch in the header bar names the current order on its face (“Size ↓”) and
  orders every column by Name (default), Type (extension), Date modified, Date created or Size,
  ascending or descending. A key starts in its natural direction: names A–Z, dates newest first,
  sizes largest first. Folders always come first, sorted among themselves by the same key; the name
  breaks ties. Date created falls back to the modification time where the filesystem keeps no birth
  time.
- **Symlinks** show in italics with the target in a tooltip (`→ target`). A broken link is dimmed
  and labelled. A link to a directory can be descended; the preview's header shows a link's target.
- **Padlock.** Items you can't write show a padlock: acting on them needs elevated rights.
- **Breadcrumb.** The path bar at the seam between console and columns has a clickable segment per
  directory, updated from clicks, keys and `cd`. Each segment's tooltip shows its full path, and a
  right-click copies it (“Copied” flashes). When the path doesn't fit, it collapses from the left to
  root + “…” + the tail.
- **Back and forward** walk the tab's history of visited locations, browser-style; a new visit
  drops the forward branch.
- **Find in folder.** `/` opens a find field for the focused column; ↓ or Ctrl+G jumps to the next
  match, Enter or Esc closes it.

## Tabs

- **A tab is a location.** Each tab keeps its folder, the file selected in it, its back/forward
  history (both with the console) and the columns' horizontal scroll. Switching tabs rebuilds the columns from the tab you
  switch to; columns it shares with the one you left stay put. A multi-selection isn't kept. A
  folder that has gone since opens at its nearest existing ancestor. Undo, the command log, the
  results pane, the map's open state, column widths, sorting and hidden files belong to the window
  and carry across tabs.
- **The strip** runs the full width of the window under the title bar, above the favourites rail.
  It shows only while there are two or more tabs. Tabs are square, share the width equally and
  narrow as more open; titles are the folder's name, ellipsised as needed, with the full path as a
  tooltip. Once the tabs can't narrow further (about 60 px each), the strip scrolls sideways and the
  window keeps its width. The active tab has the title bar's and rail's colour; the others sit on a
  darker shade of it, a deeper step in dark mode.
- **Opening.** Ctrl+T or the strip's + opens a tab at the current folder and switches to it.
  Middle-click a folder, or choose **Open in New Tab** in its context menu, to open it in a tab at
  the end of the strip without leaving the current one.
- **Switching and closing.** Click a tab, or step with Ctrl+Tab / Ctrl+Shift+Tab or Ctrl+PgDn /
  Ctrl+PgUp (wrapping round the ends). Close a tab with its × (shown on hover), a middle-click or
  Ctrl+W; closing the active tab activates its right neighbour, or its left one at the end. Ctrl+W
  on the last tab closes the window.
- **Reordering.** Drag a tab along the strip and drop it on another tab to take its place. Tabs
  stay in their window.

## Selection

- A column's selection can be a set (Ctrl- or Shift-click). A multi-selection doesn't navigate: it
  collapses the columns to its right and shows “N items · space on disk” in the preview column and
  the map's header, counted in the background (folders included) and refined as the count runs.
  The selection is what actions operate on (P6).
- Deleting the selected entry by any means – an action, a typed command, another app – deselects it
  and collapses the columns as if empty space were clicked.

## Preview

Selecting a file opens a **preview column** to the right of its column, as in Finder. It opens at one
and a half times a column's width, resizes with the same handle (double-click returns it to its
opening width) and keeps its width for the window. A **metadata header** (type, dates, link target)
sits above the content.

- **Images** fit the column and pinch-zoom (touchpad) in from the fit, centred on the pinch, with
  panning. Files over 64 MiB show an icon instead.
- **Videos and audio** show a still with a play button over it: a video's frame, or an audio
  file's embedded cover art. The still comes from the thumbnail cache (at least 512 px), or is
  made at 1024 px by the same sandboxed thumbnailer as row thumbnails and written back to the
  cache – a few hundred milliseconds the first time. A still is only made once the selection has
  rested on the file for 150 ms, and the thumbnailer is stopped if the selection moves on, so
  arrowing through a folder starts none. Selecting a video or audio file decodes nothing in
  Astrolabe itself. Without a still (no cover art, no `ffmpegthumbnailer` or `bubblewrap`, a failed
  thumbnailer, a network mount with nothing cached, `--no-thumbnails`) the file's icon shows under
  the play button.
  - **Video:** the button swaps in a player that starts muted, with GTK's controls for pause,
    seeking and sound.
  - **Audio:** the button starts playback with sound, and a control bar (pause, seek bar, time,
    volume) floats over the foot of the still. A file that can't be played shows “Can't play this
    file” there instead, with the reason in its tooltip.
  - Playlists don't get a play button: `.m3u`, `.m3u8` and XSPF show as text, `.pls`, `.asx` and
    `.wpl` as their icon.
  - Selecting anything else, or hiding the preview, stops playback and closes the file.
- **PDFs** (`pdf`) show every page in one scrolling column, each page filling the panel's height (or
  its width, if narrower). A page counter with ‹ › buttons floats over the page's foot; it names the
  page showing the most of itself (the first at the top of the scroll, the last at its end). `ö` and
  `ä` (German-keyboard keys) jump a page from the columns. A pinch zooms the pages
  from fit to 4× and keeps the spot under the fingers in place. Pages render near the view only, once
  the scroll rests, at one render pixel per screen pixel on the screen's pixel grid, and again at the
  new size after a pinch; far pages drop their renders. A spinner shows while a PDF opens, and a
  render the selection has moved past is dropped, so arrowing through PDFs never shows the wrong
  file. Files over 100 MiB, and encrypted or broken PDFs, show an icon.
- **Markdown** renders as styled text: headings, emphasis, code blocks, lists, quotes, links.
- **JSON** is pretty-printed (key order and number precision kept) and highlighted.
- **Text and code** show with syntax highlighting and line numbers (`syntax`), detected by name and
  content type, with a shebang fallback for scripts without an extension. Types that descend from
  plain text under another name – `.m3u` playlists, `.desktop` files – count as text. Text over
  256 KiB is cut.
- **Anything else** shows its icon.
- A grep hit opened from the results pane shows the file's text scrolled to the matched line, which
  is highlighted.

**Quick Look** (Space) shows the selected file in GNOME's floating previewer, Sushi; Space again on
the same file closes it. It needs `sushi` installed; without it Space does nothing.

## Favourites and devices

- A slim, icon-only **rail** down the left of the window holds folder shortcuts. Click one to jump
  there (its folder opens as the deepest column); right-click to remove it. Icons are dimmed at rest
  and brighten on hover; the favourite for the folder you're in is shown in full with an accent.
- It starts with Home and Trash. The rail's “+” favourites the current folder, and a folder's
  context menu offers **Add to Favourites**; both open an icon picker. Favourites persist in the XDG
  config directory and are shared by every window.
- Below the favourites, a **device section** lists removable drives, phones and network mounts from
  GIO's volume monitor, as GNOME Files does. A mounted device jumps to its root and lights up while
  you're inside it; right-click Ejects or Unmounts it, leaving its folders first so an open column
  doesn't keep it busy. An unmounted device is dimmed and mounts on click, asking for a password if
  needed. Phones need `gvfs-mtp`, SMB shares `gvfs-smb`.

## The command surface (`console`)

A chat-style command region sits above the browser in place of a terminal pane (P4, P5).

- **Command line.** A multi-line input with a `❯` prompt, pinned at the seam. Enter submits,
  Shift+Enter adds a line. With `syntax`, the input is highlighted as shell.
- **The current directory is the browser's.** Each command runs once in the folder the columns show
  (`sh -c` via `gio::Subprocess`), and output streams live into the log (stdout and stderr merged,
  ANSI escapes stripped, `\r` redraws handled). `cd` with one plain argument navigates the browser
  instead of running; `cd build && make` runs in `sh` as typed. Changes to files show through the
  columns' live updates.
- **Per-directory environment.** `export`, `unset` and bare `NAME=VALUE` lines set variables in the
  directory's context instead of running. Contexts inherit down the tree (deeper wins), values are
  `$var`-expanded when set, and they last for the session. When `mise` is on `PATH`, commands run
  through `mise exec`, so they pick up a directory's declared environment, with session variables
  on top.
- **Per-directory history.** Each directory keeps its own log; navigating swaps it. Navigating *is*
  switching contexts.
- **The log** is closed by default and opens only when a command prints something; it grows to fit,
  then scrolls (up to about 280 px). The `❯` prompt doubles as its toggle (▸ closed, ▲ open). Each
  command owns its output block, so output from a command still running stays under its own line
  after you navigate away, and concurrent commands don't mix. A block keeps the last 256 KiB and
  redraws at most every 80 ms. Each entry has a repeat button on hover.
- **Stop.** A running command shows a stop button that ends every process it started. Elevated
  (`pkexec`) commands have none.
- **Completion as you type.** Command names (from `PATH`, the directory's mise bin paths and the
  built-ins) in command position, paths elsewhere; `cd`, `pushd` and `rmdir` offer only directories.
  One match shows as ghost text (Tab accepts); several show in a dropdown, which Enter ignores until
  you've moved into it with ↓/↑. Completions are quoted in the style you started, so names with
  spaces or `$` stay one argument. The directory's past typed commands are suggested first.
- **Recall.** ↑ walks back through the directory's previous commands, ↓ forward to your draft.
- **Powerline.** The seam bar carries the breadcrumb on the left and, on the right, the runtimes
  detected for the directory (Rust, Node, Go, Python), git branch and dirty state (worktrees and
  submodules included), and a clock showing time since the last commit inside a repository. Probes
  run asynchronously after a short settle and never take git's index lock. The glyphs need a Nerd
  Font (JetBrainsMono Nerd Font); runtime versions need the tools on `PATH`.
- A busy spinner in the seam bar shows while any command runs.

## Search (`console`)

- **Indexed search.** `s <words>` (or `search`; Ctrl+F types `s ` for you) fills the results pane as
  you type. It searches the folder you're in and everything below it; **Search all of Home** in the
  results header widens it. Words match in any order, ignoring case. Names come first, then content
  hits, the first 20 with a snippet. Two sources answer at once: GNOME's LocalSearch index, via
  `tinysparql` (names and full-text contents), and a live `fd` walk (`find` without it) for names the
  index can't see, such as files inside git repositories. With `fd`, the walk honours `.gitignore`; hidden files
  count only while they're shown. Without LocalSearch the header says “names only”. Byte-identical
  copies fold into one row marked “(+N identical)”, with every location in its tooltip. Enter logs the
  search with its count; Esc clears it.
- **Search commands.** `grep`, `rg`, `ag`, `find`, `fd`, `locate`/`plocate` and `glob <pattern>`
  (`find . -name`) typed in the console run as usual but send their results to the results pane.
  Each file is listed once, at its first match; grep hits show `path:line  match`. The pane holds the
  first 5,000 files and reads at most 8 MiB of output, so a match-everything search can't exhaust
  memory. Errors go to the log. Note that plocate's default `PRUNE_BIND_MOUNTS` skips a btrfs
  `/home` subvolume; set `PRUNE_BIND_MOUNTS = "no"` in `/etc/updatedb.conf` to index it.
- **The results pane** sits between the console and the browser, resizable and closeable. Selecting
  a row – a click or the arrow keys – steers the browser to that file and opens its preview.
- **Results in the columns.** While the pane is open, directories show a badge counting the matches
  inside them, and matching files carry an accent wash, so hits can be followed spatially.

## File actions (`console`)

Every action that changes the filesystem runs as a recorded shell command through the same path
as a typed one – it streams into the log, is undoable, and honours the directory's context (P3, P8).
File actions live on their keys and in the context menu.

- **Undo and redo** (Ctrl+Z, Ctrl+Shift+Z, or the header buttons) run each action's inverse as a
  normal command: trash → restore exactly the entries that action trashed, move or rename → move
  back, copy → trash the copies, new folder → `rmdir`, compress → trash the archive, a permission
  change → the previous modes. Neither direction overwrites: if something has taken a path since,
  undo or redo refuses and names it. An entry is committed only when its command succeeds. Undo means
  “reverse my last action, wherever I am”, so the stacks aren't per directory.
- **Overwrite confirmation.** A copy or move onto existing names asks Replace or Cancel, naming the
  collisions. Replace moves the existing items to the trash first (a folder is swapped whole, never
  merged into), so undo brings them back.
- **Trash** (Delete, Ctrl+Backspace) runs `gio trash`, without confirmation. Deleting the folder
  you're in collapses the columns to the deepest folder that still exists.
- **Delete permanently** (Shift+Delete) asks first, can't be undone and never crosses into a mount
  inside a folder.
- **Copy, cut and paste** (Ctrl+C, Ctrl+X, Ctrl+V) hold the selection, then paste runs `cp -r` or
  `mv` into the current folder. Copy and cut also go on the system clipboard in the formats other file
  managers read, and paste takes files copied or cut in other apps. A cut greys out its rows until
  the paste, Esc, or another file action. Pasting a copy into its own folder makes “name (copy).ext”.
  A copy or move still running reserves its target names.
- **Progress.** After a second, a long copy or move shows a bar under its command – bytes copied of
  the total – and opens the log once. Stop cancels it.
- **Rename** (F2, the context menu, or a slow single click on a selected file) edits the name in
  place, with the stem preselected; Enter runs `mv -T`, Esc or clicking away cancels. A name with
  `/`, `.`/`..` or one already taken is refused. Case-only renames work on case-insensitive
  filesystems. The renamed file stays selected.
- **New folder** (Ctrl+Shift+N) creates a free “untitled folder” and drops into renaming it.
- **New Document ▸** lists your templates folder (`XDG_TEMPLATES_DIR`, usually `~/Templates`), with
  sub-folders as submenus. Choosing one copies it in and drops into renaming it.
- **Drag and drop.** Drag a row, or the multi-selection holding it, onto a folder row or a column's
  empty space. The same filesystem means move, another means copy; Ctrl copies, Shift moves. Other
  apps can receive drags (a browser uploads, a terminal pastes paths) and send files in. Hovering a
  folder during a drag opens it after about 0.9 s (spring-loading), so you can descend towards a deep
  target.
- **Open** (Enter, double-click) uses the default app. **Open With** in the context menu lists the
  default and the other apps for the file's type.
- **Context menu.** Laid out in GNOME Files' sections and order, each item showing its key. On a row:
  Extract, Open in New Tab (a folder), Open With, Scripts, Cut, Copy, Rename, Paste Into Folder, Compress, Move to Trash, Delete
  Permanently, Open in Terminal, Add to Favourites, Properties. On empty space: New Folder, New
  Document, Open in Terminal, Paste, Select All, Empty Trash (in the Trash), Properties of the folder.
- **Scripts ▸** runs your GNOME Files scripts (`~/.local/share/nautilus/scripts`) on the selection,
  with the variables Files sets (`NAUTILUS_SCRIPT_SELECTED_FILE_PATHS` and the rest). Output streams
  to the log, with a stop button. Scripts aren't undoable.
- **Open in Terminal** starts `$TERMINAL`, else `xdg-terminal-exec`, else the first known terminal on
  `PATH`, in the folder.
- **Compress** zips the selection into `archive.zip` with `bsdtar`, then drops into renaming it.
  **Extract Here** unpacks an archive (zip, tar.*, 7z, rar, iso, deb …) with `bsdtar` into a new
  folder named after it. Undo trashes the result.
- **Trash view.** In the Trash, the context menu offers Restore From Trash (to the original path,
  refused if something now occupies it) and Empty Trash (asks first); Delete removes items for good,
  with their `.trashinfo`. Rename, cut, paste and new folder are refused there. This covers the home
  trash; other drives keep their own `.Trash-<uid>` folders.
- **Properties** (Alt+Enter, the context menu, or another app's request): name, type, size (space on
  disk and content, counted in the background), location, link target, times, owner and group, and
  permissions as read/write/execute toggles for owner, group and others (mixed for a
  multi-selection). Apply runs a recorded, undoable `chmod` of only the items that change.
- **Elevation.** An action whose target folder you can't write is wrapped in `pkexec`, so it asks
  for your password through polkit; a permission change elevates when you don't own the file. This
  needs a polkit authentication agent in the session.
- Actions refuse file names that aren't valid UTF-8.

## Disk-usage map (`treemap`)

- A third pane below the browser shows a **treemap** of the current directory's children,
  squarified by size, so the hierarchy and the space it takes are visible together (P7). Its seam
  bar always names the subject – the framed directory, a selected file, or a multi-selection – with
  its size, and toggles the map (▸ collapsed, ▼ open).
- **Synced with the browser.** Click a child directory to zoom in, the frame to go up; the zoom
  between a level and its child animates (about 200 ms). Hovering a row highlights its cell and the
  other way round. Clicking a file cell selects its row; selected files are highlighted in the map.
- **Cells** carry name, size and, for a folder, its direct contents (“· 12 folders”) where they fit.
  Folders carry a “›”. Neighbouring cells get clearly different hues. A folder holding only empty
  items shows one equal cell per child; “Empty folder” means no entries at all.
- **Sizes are real.** They count allocated storage (so sparse files like `/proc/kcore` don't swamp
  the map), stay on the framed directory's filesystem (btrfs subvolumes of the same disk count;
  other mounts, pseudo-filesystems and snapshots don't), and count hard links once per cell. The
  header says what it leaves out and, at a mount point, the disk's used space – e.g.
  `/  ≥ 333 GB · not counted: snapshots, 1 other mount, 66 unreadable folders · 415 GB used on this
  disk`.
- **Computed in the background.** Uncached sizes are walked off the main thread all the way down;
  the map shows what's known at once with a “Computing…” badge and refines as subtrees finish (`~`
  marks a total still counting). Walks stop when you navigate away. Finished sizes are cached (LRU)
  and dropped when an action writes there or the folder's inode or mtime changes; a total older than
  five minutes is recounted in the background when its parent is framed.

## Thumbnails and icons

- Rows show **thumbnails**, read from the freedesktop cache (`~/.cache/thumbnails`). Missing ones are
  made by the installed thumbnailers, sandboxed in bubblewrap (read-only `/usr`, no network, CPU and
  file-size limits), and written back for other apps. Only visible rows ask; local files up to
  50 MiB, and video and audio of any size (their thumbnailer reads one frame or the cover, not the
  file); never generated on network or FUSE mounts. Generation needs `bubblewrap`.
  `--no-thumbnails` shows type icons instead.
- File-type icons come from a fuller icon theme (Papirus) when installed, so specific types get
  specific icons; folders and the interface stay on the base theme.

## Appearance

- libadwaita styling with the system accent colour. Light and dark follow the system preference
  live.
- Every divider is a 1 px rule; header-bar buttons are dimmed at rest and brighten on hover.

## System integration

- **Single instance, one window per launch.** A second launch opens a new window in the running
  instance and returns at once. Ctrl+N opens a window at the current folder, Ctrl+W closes a tab
  (the last one closes the window), Ctrl+Q quits. Each window has its own tabs, and each tab its own
  location; favourites are shared.
- **Default folder handler.** `set-default` (see the README) makes Astrolabe the `inode/directory`
  handler, recording the previous one, and installs a user D-Bus service for
  `org.freedesktop.FileManager1`, so other apps' **Show in folder** reaches Astrolabe and starts it
  if needed. Astrolabe answers `ShowFolders`, `ShowItems` and `ShowItemProperties` exactly while it
  is the default, following changes while it runs. `unset-default` hands both back. Both keep a
  symlinked `mimeapps.list` a symlink.
- **Launching.** `astrolabe [DIR|FILE]` opens a window at the directory (default: the current one) or
  at a file's folder with the file selected, given as a path or a `file://` URI. The target opens
  selected in its context, with `/` still the leftmost column.

## Keyboard

In the columns (GNOME Files' keys where they exist):

| Keys | Action |
|---|---|
| ↑ ↓ ← → or `k` `j` `h` `l` | move within / between columns |
| Enter, double-click | open with the default app |
| Space | Quick Look (Sushi) |
| `/` | find in the focused column (↓ or Ctrl+G next match, Enter or Esc close) |
| `ö` / `ä` | previous / next page of the previewed PDF |
| Ctrl+A | select all in the column |
| Ctrl+C / Ctrl+X / Ctrl+V | copy / cut / paste (Esc or another file action cancels a cut) |
| F2 | rename |
| Alt+Enter | properties |
| Delete, Ctrl+Backspace | move to Trash |
| Shift+Delete | delete permanently (asks first) |
| Ctrl+Shift+N | new folder |
| Ctrl+Z / Ctrl+Shift+Z | undo / redo |

Anywhere in the window:

| Keys | Action |
|---|---|
| Alt+← / Alt+→ | back / forward |
| Alt+↑ | parent folder |
| Alt+Home | home |
| Ctrl+L | location: the console with `cd ` ready and path completion (a line you're typing is kept) |
| Ctrl+F | search: the console with `s ` ready |
| Ctrl+H | show or hide hidden files |
| F5, Ctrl+R | reload every column from disk |
| Ctrl+T / Ctrl+W | new tab / close tab (the last closes the window) |
| Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+PgDn / Ctrl+PgUp | next / previous tab |
| Ctrl+N / Ctrl+Q | new window / quit |

Find uses `/` because `hjkl` already move.

## Command-line options

- `astrolabe [DIR|FILE]` – where to open (default `.`); a path or `file://` URI.
- `--no-thumbnails` – type icons instead of thumbnails, and no video or audio stills, for the whole
  process.
  A launch handed to a running instance can't change that instance's setting.
- `ASTROLABE_UNIQUE=1` – debug builds run as independent processes; this makes one behave as the
  single instance a release build is.

## Runtime dependencies

GTK 4 and libadwaita are always needed; a build with `pdf` links `poppler-glib`, and one with
`syntax` links `gtksourceview5`. The rest is optional; without it, the feature it serves is missing.

| Package (Arch) | Needed for |
|---|---|
| `glycin` | image previews and image thumbnails (GTK 4.20+ decodes images through it) |
| `sushi` | Quick Look (Space) |
| `libarchive` (`bsdtar`) | Compress and Extract |
| `polkit` (`pkexec`) and an authentication agent | acting on locations you can't write |
| `bubblewrap` | generating missing thumbnails |
| `ffmpegthumbnailer` | video and cover-art thumbnails, and the preview's still |
| `gst-plugins-good`, `gst-libav` | playing video and audio in the preview (GTK plays through GStreamer) |
| `localsearch`, `tinysparql` | indexed name and content search |
| `fd` | the live name walk in search (`find` is the fallback) |
| `gvfs-mtp`, `gvfs-smb` | phones and SMB shares in the device section |
| `git` | branch and changes in the path bar |
| `ttf-jetbrains-mono-nerd` or `ttf-nerd-fonts-symbols` | the path bar's glyphs |
| `xdg-terminal-exec`, or `$TERMINAL` set | Open in Terminal (else the first known terminal found) |
| `papirus-icon-theme` | specific file-type icons |
| `mise` | per-directory environments for console commands |
