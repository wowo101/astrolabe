# Design – principles & the architecture they shape

The durable **principles** astrolabe is built on and the **architecture** they shape. The
other documents have different jobs: [`README.md`](./README.md) is the overview of what the
project is right now, [`FEATURES.md`](./FEATURES.md) the detailed reference for how it
behaves, and [`LOG.md`](./LOG.md) the dated reasoning behind each change.

These principles are not axioms – they're the current resting point of a loop (see the
process note in [`CLAUDE.md`](./CLAUDE.md): *experience → abstraction → experiment →
experience*). When experience pushes back on one, we change the principle, the design, or
our habits – whichever restores coherence. Record the change here, and the reasoning in
`LOG.md`.

---

## North star

astrolabe is **an explorer for the digital space that is your computer** that also serves as
the desktop's file manager. An explorer is for *comprehending and moving through a space*; it
stands in for GNOME Files day to day by treating every file operation as an *action in a
place*, recorded and reversible, instead of growing a separate file-ops machinery. Three
faculties, unified:

- **Navigation** – seeing where you are and moving through the hierarchy. The columns and the
  breadcrumb.
- **Insight** – understanding the *shape* of the space: sizes, counts, what's where. Each
  column's header counts its folders, files and size; the treemap (P7) is the spatial view.
- **Action** – doing things *in* a place (the cwd) and *on* a selection (targets), as
  recorded commands. The command surface.

These aren't three tools bolted together; they're three views of one space and one state
(P2). The test for any feature: does it make the machine's space more *comprehensible and
navigable*, or let you act in it the way the rest of the desktop expects of its file manager
(open, copy/paste and drag between apps, devices, trash, properties)? Bulk or scripted file-ops
belong in the console or a terminal (P3 scope).

---

## Principles

### P1 – Native feel is the soul
Smooth, native scrolling is the first requirement, not a polish item. Scrolling is the
central interaction of a column navigator; if it feels wrong, nothing else matters. This is
why the whole stack is GTK4 (reference toolkit-side kinetic scroll) rather than a webview or a
toolkit with a known Wayland scroll defect.

Thumbnails follow from P1: nothing about them may cost the scroll. They are worker-only, asked for
by visible rows only and after a short settle, answered newest-first and handed back in batches. A
measured trap: spawning a child with a cleared environment and a bare program name makes Rust fall
back to `fork` (binds stalled up to 86 ms); an absolute program path keeps it on `posix_spawn`.

### P2 – Location is a single source of truth
“Where am I” lives in one place (`NavState`: one directory per column + the focused
index). The visible columns are a **pure function** of that state. No widget is allowed to
*be* the truth about location; widgets are kept in sync with the state. This is what makes
navigation predictable and fully keyboard-driveable. Location is **per tab**: a window owns one
live `NavState` and one set of columns, and each background tab holds only a saved location (folder,
selected file, history, scroll). Because the columns are a function of the location, switching tabs
is a navigation: save the live location into the tab being left, rebuild from the one entered.
Everything else – undo, the log, view options – stays per window. What windows share lives in
files, which are the single source of truth for it – favourites are re-read before every change and
followed by a file watch, so two windows can't overwrite each other's edits.

### P3 – Navigation vs. mutation (the central cut)
**Navigation is movement *between* directories. Actions happen *in* a directory (the
working dir) and *on* a target (the selection).**

- **Navigation is ephemeral and already shown** – by the columns and the breadcrumb bar.
  So it is *not* recorded in the command history. Recording every move would bury real
  output under a scroll-blur of `cd`s, duplicating what the UI already shows.
- **Mutation is consequential** (it changes the filesystem), so it *is* recorded as a
  command – even when triggered from the GUI. The history then earns its keep: an audit log
  of what actually changed, and a teacher of the CLI form of each GUI action.
- The line we record on: **what mutates the filesystem, or what was explicitly typed.** Not
  pure view changes. (A typed `cd` is explicit intent and stays in the log; a clicked move
  does not. Same *operation*, different *modality* – the transcript logs the command
  modality; the columns log navigation.)

**Scope follows from this cut.** The navigator's job is to *see* and to host *recorded
actions* – every GUI gesture GNOME Files offers for day-to-day use (copy/move/trash/rename,
extract, permissions, devices, running a script from the Scripts menu), each still a command in
the log. Bulk work, and writing scripts, stay in the console or a terminal. The line sits here
deliberately (`LOG.md` has the reasoning); move it again only deliberately.

### P4 – One working directory, app-owned; each directory is a context
The columns *are* the working directory. `cd` is **intercepted and navigates the browser**
rather than spawning a shell. Because there is exactly one cwd and the app owns it, the
path display and the “shell” can never drift apart – the failure that sinks a fixed path bar
glued to a terminal prompt.

**A directory is a context.** Each directory carries its own **env** (overrides that inherit down
the tree; interactive `export`/`unset` fold into it, session-local like a terminal) and its own
**command history** (transcript). Navigating between directories *is* switching contexts. Commands
run **once per command** (no persistent shell *process*) but with the directory's context
applied – and, when mise is installed, each command also picks up the directory's *declared* env
(`mise exec`) so it matches a real terminal there. The env overrides live behind one seam
(`Contexts`, `src/context.rs`), so a continuously-existing-shell backend (real functions/aliases)
could take over without changing callers.

### P5 – The transcript logs the command modality
The history transcript is the record of *commands* (typed, or GUI mutations rendered as
commands) – not of navigation, and not raw shell scrollback. This is why it reads like a
chat: each entry is an intentional act and its result.

The transcript is a **closable layer**: the command line (path bar + input) is always
present – cheap, always useful – but the scrollback can be shed when you just want to act and
watch the files update below. History is optional context, not the always-on surface.

### P6 – Selection is the action target
What's selected is *what an action operates on*. Single-selection = preview + a thing to
descend into. **Multi-selection = a set to act on, and is terminal** – selecting several
files is for operating on them, not for descending (you can't descend into many things at
once). The model is a `GtkMultiSelection`: a plain click selects one (and descends),
Ctrl- or Shift-click builds a set. More than one item collapses the columns to the right, opens
the preview column with a count and size summary, names the set in the map's seam bar, and
highlights it on the map (P7). The principle points further than the build goes: extending a
range from the keyboard, and a map *scoped* to the set as a lens for “compare these”, are not
built.

### P7 – The treemap is another view of the same state
Disk usage as a treemap isn't a separate mode; it's a **spatial projection of the same
location + selection state** (P2). Size becomes area, so you *see* where the weight is – the
“insight” faculty made visual.

**Insight must be true.** A disk-usage view exists to answer “where's the weight”, so a *wrong*
size is worse than a slow one: an area that lies defeats the whole faculty. So sizes are walked
**all the way down** – no time budget that truncates a big tree into a too-small (and zoom-
dependent) figure. Responsiveness is preserved not by capping the walk but by **progressive
refinement**: show what's known immediately, mark it approximate (`~`, a “Computing…” badge), and
let the map climb to the exact total as each subtree lands – cancelling the instant you navigate
away. Accuracy is the invariant; latency is smoothed around it, not bought by sacrificing it.

**No size is not no contents.** The same honesty forbids the map from *claiming an emptiness it can't
verify*: a directory of only empty subfolders (or zero-byte files) has no area to draw, but it is not
empty – reporting it as “Empty” is exactly the kind of lie the faculty exists to avoid. When a level
carries no disk usage, the map falls back from *area ∝ size* to showing the **structure it can't
size**: one **equal-area cell per child**, drawn with a pale wash and 45° hatch (the vector-editor
“blank” convention) so equal areas read as *“nothing to weigh”*, not *“all the same size”*. The
literal **“Empty folder”** text is reserved for the one case where it's true – a directory with
no entries at all. Where the size view can't speak, the map still shows *what's there* rather than
asserting there's nothing.

**One rule for every total.** The map, a selection's summary, a column's header and Properties count
the same way (`src/du.rs`): space on disk, hard links once within a count, within one filesystem as
the mount table defines it, so btrfs subvolumes of one disk are one filesystem and a second view of
the same files (a bind mount, the btrfs top level, a snapshot) is not. A total that leaves something
out says so (other mounts, snapshots, unreadable folders), and at a mount point the disk's own used space
stands next to it, so the gap is visible. A single file, shown alone, keeps its length.

**A multi-selection (P6) appears as highlighted regions** – the treemap is where a *set* becomes
spatial: “these three, against everything else.” Hover crosses modes too: hovering a row
highlights its cell, and hovering a cell its row. Driving the selection *from* the map (rubber-band
a region to select those files) is a direction the principle allows, not a built feature.

**Co-visible, not modal.** The treemap is a *third pane* (below the browser), combinable freely
with the columns and the command surface – because the real value is seeing the **logical
hierarchy and the spatial map at once**: “ah, *this* is so big”, “oh, on this level everything's
small” land faster when the structure is in full view beside the areas. It is open by default.

**What's *in* the selection opens as the next column; the map stays put and points at it.** In a
Miller browser the column to the right of a selection *is* its contents: a directory's children, or
a file's preview (a multi-selection's summary). So the preview is a column, as in Finder. The map
answers a different question – where the selection sits among its siblings by size – and that
question matters most at the moment you select something, so the map never swaps away: while the
pane is expanded it frames the current directory and highlights the selected file or set, leaving
the other cells as they are, so the folder still reads as a whole. Clicking a file cell selects it
the same way a click in its column would.

**The seam bar names the selection, and is the one always-visible line.** The framed directory, a
selected file, or a multi-selection – the seam states its name and size/count. So a single line
serves two jobs: the **header** of the map when open, and a **status line** when collapsed (the map
slides to zero under it, *flat on the seam*: the seam *is* the collapsed state, not a remnant of
it). The detailed metadata (type, dates) stays in the preview's header; the seam carries
only the identity (name + size/count) that's worth keeping on screen at all times.

**Navigation: zoom-and-sync, single level.** A fixed map that only *highlights* the active item
fails – a big sibling crowds the highlighted small one to invisibility. A *nested* view of several
levels at once fails the other way: too many levels open, and it reads as clutter. So the map is the
**standard zoomable treemap**: one directory (named in the header) + its children; click a child dir
to zoom in (it becomes the framed dir), click the header to go up. The browser carries the deeper
hierarchy, so map and browser mirror each other one level at a time. Its known limit is dynamic
range: a dominant child fills its level and crowds its siblings to slivers. Drilling in copes;
log-area scaling is the other lever, and it is not built.

**The zoom is animated as a two-layer camera.** The reshaping must be *legible*, and it must be
*truthful about area* (the whole point of a treemap). So a single-level parent↔child move animates
the **child's children** (the persistent subject) and the **parent level** (the context) under one
shared camera that maps the child's cell ↔ the full viewport: the subject emerges from / collapses
into the child's cell while the context scales and fades around it, staying registered at that cell.
Because each layer's squarified layout is *constant* during the move (only an affine + opacity
change per frame), each is rasterised **once** to a GPU texture and re-composited per frame –
native-feel motion (P1) without re-laying-out or re-rasterising. Labels are dropped during the
morph (they'd distort under scale and aren't legible mid-flight); they return on the settled frame.
The same discipline holds for settled frames: the cell layer is cached as a render node and a
**hover repaints only the one hovered cell**, not all of them – *per-frame work scales with what
changed, not with the dataset*. (A full-cell cairo repaint per hover lags the pointer – and, by
saturating the main thread, the list highlight with it – on directories of thousands.)

### P8 – The action bar governs everything below it
Actions live as the **leftmost group of the header bar** – on standard window chrome, continuous
with the title bar, and above the command surface and the browser, because everything beneath is
*what they act on* – beginning with **navigation** (`< >` back/forward at the leftmost: position in
the bar mirrors scope of effect). They read as chrome, not content, because they *act on* the
content rather than being part of it. The bar holds what has no target in the content: navigation
and undo history, and the view options that shape every column (sort, show hidden). **File actions
have no buttons.** Their target is the selection (P6), and the gestures that act on it – keys, the
context menu at the pointer, drag and drop – already sit where the selection is; a row of buttons
far from it goes unused.

**Actions are commands (P3), not a parallel mutation path.** A GUI action builds a real shell
command (e.g. `gio trash …`) and routes it through the *same* execution as a typed command – so it
streams, lands in the directory's history (P5), and honours the directory's context (P4). One code
path, one record, no drift between “what the buttons do” and “what the console does”. Because these
commands interpolate filesystem paths into a shell line, path safety is a two-part invariant: every
interpolated path is `shell_quote`d (single-quoted, so metacharacters in a hostile filename can't
inject), **and** a `--` precedes the operands (so a path beginning with `-` is an operand, not a
mistaken option – quoting alone doesn't prevent option-confusion).

**One action path, three surfaces.** Keys, the right-click context menu and direct manipulation
(drag and drop) all send the same `AppMsg::Action*` messages. The context menu is laid out as
GNOME Files' (object actions on a row; create, Paste and Select All on empty space), since that's
the menu the app stands in for. Inline rename swaps the row's label for an entry in a `GtkStack`,
so the list recycler is undisturbed, and Enter runs `mv`. New folder runs `mkdir` and opens the new
row for renaming when the monitor delivers it; Compress zips the selection with `bsdtar` and does the
same with the archive.

**Elevation is the padlock made actionable, not a separate path.** The browser already *surfaces*
write permission as a padlock (`access::can-write`); the matching *action* is to elevate when that
permission is missing rather than fail. So a mutating action whose **write target** – the directory
it adds to, or removes/renames an entry in – isn't user-writable is wrapped in **`pkexec`** (a polkit
prompt). It's the same `access::can-write` the padlock reads, now consulted on the affected
*directory* (you need write on the *parent* to remove or rename; on the *destination* to add). An
**attribute change** (chmod) is the exception the padlock can't see: it needs *ownership* of the item,
whatever its folder allows, so it elevates when the user doesn't own a target. The rule is the same –
elevate on the right the command actually lacks – and it is re-checked at every run. The
choice of `pkexec` over `sudo` follows from the medium: a Wayland GUI has no controlling TTY, so a
polkit agent must prompt graphically – `sudo` would block on an absent stdin. This stays
**one path** (P8): the action only changes the *command it builds* (`pkexec sh -c '…'`, one uniform
form that also wraps the subshell `compress` uses), and that flows through the same execution,
streaming, recording, and reflecting via monitors like any other. The wrap preserves the path-safety
invariant – the inner command keeps its `--`/quoting and is itself a single shell-quoted argument –
and a cancelled prompt is just a non-zero exit (a move keeps its held set, since the clear is gated
on success).

**Undo/redo is the action as a *reversible pair of commands* – not a snapshot layer.** Because every
action *is* a command (above), it's recorded as a `{forward, inverse}` pair: undo runs the inverse
(trash → restore-from-trash, move/rename → move back, copy → trash the copies, new-folder → `rmdir`,
compress → trash the archive), redo re-runs the forward. Either direction streams, records, reflects
via monitors, and elevates exactly like any action – no parallel “undo engine”, and the transcript
shows the command (still teaching the CLI form). An entry *moves between* an undo and a redo stack
rather than being rebuilt, and the move is gated **on the command succeeding**, carried per-command
through its completion: a fresh action becomes undoable and clears the redo branch; an undo that
succeeds becomes redoable (and one that fails – e.g. a cancelled polkit prompt – goes *back* onto the
undo stack, since the world didn't change); symmetrically for redo. So the stacks stay truthful even
when a step errors, and rapid actions can't mis-associate. Two consequences fall out of “command, not
snapshot”: the inverse must be *recoverable from what we know* – for trash, `gio trash --restore`
takes only a `trash:///` URI, which doesn't exist until the trash happens, so the action snapshots the
URIs already in the trash for its paths before it runs, and undo resolves the one entry that is *new*
into a `gio trash --restore <uri>` command (an older same-named entry is never picked; a missing one
makes undo refuse, visibly) – and undo cannot resurrect data a forward `cp`/`mv` overwrote. (We close
that gap not with snapshots but by **never overwriting, in any direction, without the trash in
between**: each reversible action records, per direction, the paths it *creates* (an
`OverwriteCheck`), and the forward run, a redo, and an undo all re-check those against the *current*
filesystem. A forward copy/move asks **Replace / Cancel**, and **Replace trashes the existing item
first**, so the replaced original is one more thing undo restores; a rename never replaces at all (a
taken name is refused), and neither do undo and redo – they refuse and name what's in the way. So a
move – whose inverse is itself an `mv` *back* – is guarded undoing as well as redoing; trash/`rmdir`/restore and a copy's trash-the-copies inverse
can't clobber, so they skip the check. The promise is symmetric, which matters because the surprise
would land exactly when someone is already undoing a mistake.) A typed
command is **not** auto-undoable: the user is driving the shell directly and can type the inverse
themselves; undo is for the GUI actions, which otherwise hide their command form.

**Undo/redo are temporal and span directories; the transcript is per-directory and spatial.** They
look similar (both are histories of commands) but answer different questions, so they're scoped on
different axes. The transcript is “what ran *here*” – genuinely per-directory (P4: a directory is a
context), because a command like `npm build` is *about* its directory. Undo is “reverse *my last
action*, wherever I'm standing” – one stack per window, across every directory, because (a) Ctrl+Z
universally means the last thing *I did*, not the last thing that happened in this folder, and
(b) actions cross directories (a move/drag takes a file from A to B), so no single directory owns the
entry. Scoping undo per-directory would undo different things depending on where you navigated, and
would have nowhere to file a cross-directory move. Same surface (a command log), orthogonal axes
(space vs. time).

**The browser is monitor-backed, so mutations reflect themselves.** Because the columns sit on
`GtkDirectoryList` file monitors, a command (typed *or* action-issued) that changes the filesystem
updates the view on its own – no manual refresh, no action↔UI sync layer to keep correct. This is
why “go via real commands” is safe rather than a sync hazard: the view follows the filesystem, not
the command. (Trash is reversible, so it asks for no confirmation.)

**But the built-in monitor is necessary, not sufficient – so each column also owns a reconcile.**
`GtkDirectoryList`'s monitor is the fast path, but it does not deliver *every* change. Two gaps: it
can drop an event (a trashed folder can linger until re-navigation); and, more systematically, it
**loses files written by the create-then-rename “atomic write” pattern** – a temp file created and
renamed onto the final name within one monitor cycle coalesces, and the new name never enters the
model. That pattern is not exotic: it's how sync clients (Syncthing, `rsync`) and most editors
write, and those writes come from *outside* astrolabe. So “live updates for free” can't be assumed to
come *with* the widget – we own the invariant explicitly. The mechanism is a cheap **reconcile**:
compare the on-disk entry count (one `read_dir`, no per-entry `stat`) to the model's, and
re-enumerate only on a mismatch. It fires from two sources – (1) each column's **own
`gio::FileMonitor`**, on *any* change, catching external writes the built-in monitor coalesced away;
and (2) after an astrolabe action succeeds, on each visible column the action wrote to. Count-based,
so it's agnostic to *which* events fired or were dropped; a no-op (no flicker) when the built-in
monitor already updated, so that monitor stays the primary path and this just closes the gaps. **The
check is *deferred*, not immediate** – because a monitor event can arrive a beat *after* the change,
an immediate check mistakes that in-flight gap for a drop and re-enumerates needlessly, which
double-adds a just-moved file (the queued event then fires against the freshly-rebuilt model) and
resets the scroll to top. Waiting a short beat (250 ms) lets the event land, so only a *genuine* miss
survives to trigger a rebuild – and that rebuild preserves the vertical scroll (restored once the
async reload settles) so it doesn't jump to top either. The distinction that makes this correct: a
*dropped* (or coalesced) event is a permanent gap; an *in-flight* one closes itself. Reconcile is
for the former only.

*The monitor reflects a directory's **contents**; it does not reflect **`nav.path` itself**.* A
`GtkDirectoryList` monitors the folder a column shows, so removing an *entry* updates that column –
but `nav.path` (P2), the list of directories the columns descend through, has no monitor of its own.
So deleting a directory you're standing *inside* (trashing the folder whose contents fill the deepest
column) removes its row from the parent column yet would leave the deeper columns – and the console
`cwd`, which is `nav.path`'s deepest entry – pointing at a folder that no longer exists. The remedy
is symmetric with the contents reconcile: after a successful command, **prune `nav.path` to its
deepest still-existing prefix** (a handful of `exists()` checks, bounded by path depth), dropping the
dangling columns and collapsing to the surviving directory. It runs for typed commands too (an `rm`
of a directory you're in), and – being a *collapse*, not a navigation – leaves the horizontal scroll
where it was. A spawn failure (the shape a vanished `cwd` takes if one slips through) is surfaced:
it reveals the log like any other error, rather than appending into a closed panel.

The **selection** is a second thing the monitor doesn't carry. When a selected item leaves the
model, GTK's selection model empties without emitting `selection-changed`, so the app would keep
previewing a file that no longer exists. After each live model change, a column whose remembered
selection is gone from disk (ENOENT, the same test as the prune) clears it and reports a
deselection. The disk check is what separates a deletion from a load or re-enumerate in progress,
where the entry is only not listed yet. It covers deletions by any route, since it rides the
monitor and not the command. A multi-selection that shrinks is re-summarised after each command.

**The log reveals only what's worth seeing – output, not the act.** No command forces the transcript
open just by running (it would startle and, on a silent success, add nothing); the reveal is tied to
*output*. A successful trash/cp/mv – or any command that prints nothing – stays closed; a command
that prints (typically an error) gently slides the log in, and so does the progress bar of a long
copy or move, once. This holds for typed commands too: typing alone doesn't open the log. The
transcript itself **grows to fit its output and then scrolls** (it starts at the first line's
height, not a fixed block). (A *cut* greys out its held rows until paste or cancel, so the pending
move is visible where it will happen.)

**Recording is separate from revealing.** Every command is *recorded* in its directory's log as it
runs – including ones whose result shows elsewhere (a search records a `N results` summary line) or
nowhere visible (`cd`). What stays gated is the *reveal*: recording builds the per-directory history
without forcing the pane open. Recording nothing when results go to the results pane would leave the
log claiming “no history yet” right after a search; recording simply isn't revealing. A faint **busy
spinner** in the console's seam bar covers the gap a slow command opens between *record* and
*result* – feedback that something is running without committing to a pane that may have nothing to
show.

**A pane appears only when it has something to show.** The results pane opens on a *well-formed*
search that ran cleanly (even with zero hits → an empty list); a search that errored sends its
stderr to the log and leaves the results pane alone. So neither pane pops up emptily.

**Copy/move is mark-then-paste, not a dialog.** Holding a set (Copy/Cut) and dropping it where you
navigate keeps the *destination* in the same currency as everything else – the current directory
(P4) – instead of a modal folder picker. Paste targets the deepest dir (or, from a right-click menu,
the right-clicked column's dir); a move clears the held set **only once it succeeds**, a copy keeps
it. The held set has a **single source of truth** (`set_held`/`drop_held`), so the
derived “is something held” flag and the cut dimming can't drift. It is also published on the
system clipboard in the formats GNOME Files and Dolphin read, so a copy or cut crosses to other apps
and back; only local `file://` URIs are accepted, since actions are shell commands on paths. **A cut
is half of one gesture**: any other file action from the app (rename, trash, new folder, a drop,
undo) ends it once that action succeeds, so a cut left behind can't turn a later paste into a move
nobody meant. While a paste of the cut is still moving, nothing else ends it, so a failed move keeps
the set. Navigating and selecting keep it, since that is how you reach the destination; typed
commands and scripts keep it too. **Drag & drop is the direct-manipulation twin** – drop onto a
folder row or a column's empty space. It follows GNOME's convention: a drop within one filesystem
moves (`mv`) and one across filesystems copies (`cp -r`); **Ctrl** forces a copy and **Shift** a
move, GDK's native modifiers, so the cursor shows the result.
**A drag reaches a deep target by navigating, not by a special mode:** dwelling on a folder mid-drag
**springs it open** as the next column, which is literally a click *synthesised by dwell* – it drives
the same selection that a real click does, so there is **one** open-a-column path, not a parallel
drag-only one. A short blink announces the pending open (dwell is invisible; the affordance must
not be), and the already-open child is skipped so a spring can't collapse the very column you're
aiming into. **Neither overwrites silently:** if an item would land on a same-named entry, both
paste and drop first raise a modal Replace/Cancel dialog naming the collisions. Confirmation is kept
only where an act can't be undone: an overwrite (the alternative isn't a tidier UI but lost data –
a clobbered file never reached the trash), a permanent delete, and emptying the trash. That is the
deliberate exception to “trash is reversible, so no confirmation”: the rule holds where the act is
reversible, and these aren't.

**Open is double-click; rename is a slow single click.** Double-click (or Enter) opens a file with
its default handler – the OS owns “what opens this”. Renaming a selected file is a *delayed* single
click that a double-click cancels (the Finder model), so the two don't collide.

**Quick Look (Space) is a fuller look, delegated – not a second previewer we build.** The preview
column is the always-there *glance* at the selection. A glance at a document reaches all of it: a PDF
shows every page and pages with a scroll, a pinch, the ‹ › buttons or `ö` `ä`, because what is *in*
a document is rarely on its first page. Reading tools – text selection, search, an outline,
annotations – are the line the glance doesn't cross. **Space** is the deliberate “show me
properly” gesture, and rather than grow our own full previewer we defer to the platform's
(GNOME **Sushi**, via `org.gnome.NautilusPreviewer2`) as a floating window – the same delegation as
Open (“the OS owns viewing this”), just a look rather than an edit. It's a **leaf launch**: no
filesystem effect, no undo, not recorded. So there are two preview surfaces by intent – an embedded
glance we own (fast, always visible) and an on-demand floating look we borrow (fuller, the
platform's) – and we don't reimplement the latter.

**Selecting a video or audio file decodes nothing in our own process; playing it is a deliberate
click.** The glance is a still – a video's frame, an audio file's cover – from the bubblewrapped
thumbnailers that make row thumbnails. GStreamer, a large decoder surface, runs in-process only
after a click on Play. A video starts muted, since its picture is the glance and sound in a shared
space is a surprise; audio starts with sound, since sound is what the click asked for. Other
glances already decode in-process under size caps: GDK's loaders for PNG, JPEG and TIFF (checked
on GTK 4.24; other image formats go through glycin's sandbox) and poppler for PDFs. Media is held
to a stricter line because every arrow-key step through a folder would otherwise decode a file,
with sound.

**The input is an assisted command line.** It completes **live as you type** (one match → dim ghost
text accepted with Tab; several → a dropdown at the fragment), suggests this directory's **past typed
commands** through the same surface, and **highlights shell syntax** (GtkSourceView) – so the command
modality feels like a real shell, not a bare text box. **Acceptance follows intent, not proximity:** the
dropdown is *not* pre-selected, so **Enter submits the line** (the common case – you typed what you
meant) until you've explicitly arrowed into a choice; **Tab** is the deliberate “complete it” key (takes
the first if none is selected). Completion is also **command-aware** where it's cheap to be: a command
that takes a directory (`cd`/`pushd`/`rmdir`) offers only directories. Per-command *flag* completion
needs per-command knowledge and is not built (a `carapace`-if-present layer is the likely route).

**Search results are a second, transient view that drives navigation.** A recognised search
(`grep`/`rg`/`find`/`fd`/`glob`, plus the **index-backed** `locate`/`plocate`) is still just a command
on the one surface – echoed and recorded – but its *output* is a set of paths, so it routes to a
**results pane** (between the console and the browser) instead of the transcript.

**Search reuses the indexes the desktop already keeps; we build none of our own.** `s <words>` in the
console (long form `search`) asks **LocalSearch**, the indexer GNOME runs anyway,
for names and full-text contents, and runs a **live `fd` walk** beside it for what the index can't
see. Each covers the other's gap: LocalSearch skips hidden files and any
folder holding a `.git` – all of a developer's repositories – while the walk has no contents. So both
always run, killable, and merge into one list: names first (each source's batch appended as it lands,
so rows on screen never jump), content hits after. **Results appear where you type**: the search runs
live from the console line, and the pane sits right below it; a separate search field would split the
one surface (P4) and sit apart from its results. Typing is a navigation gesture, so the live search
isn't logged (P3); Enter logs it with its count, adopting the live search once the line has settled
(no re-run). A search covers the folder you're in, fixed when the line becomes a search – following a
hit moves *you*, not the search. A result list names each file once, at its first match, and
**byte-identical copies are one result**: a file kept in several folders is one thing found in
several places, so it gets one row that says where. Same name with different bytes stays separate –
yearly versions of a deck are different things.

`locate` stays a recognised verb, but its answers are only as good as `updatedb.conf`: with plocate
1.1.25's default `PRUNE_BIND_MOUNTS`, a btrfs `@home` subvolume mounted at `/home` is pruned as a bind
mount and home is missing from the database entirely. That is one reason the indexed search goes to
LocalSearch and a live walk rather than to the locate database.

The pane is not a Miller column; it's a flat, **virtualised** (`GtkListView`) list whose job is to be
a **launchpad**: selecting a hit – by click or arrow keys – steers the browser to that file; the
highlight has one meaning, *the result the browser shows*, as the selection in a column does
(directory + selection + preview). Virtualised so scrolling a large result set stays smooth;
but virtualisation bounds only the *widgets*, so the *model* is capped (first 5000 rows, with an
`N of M` note) – a search is unbounded and the parse/store would otherwise allocate per hit (scale
is a first-class case here too). The bound runs the whole depth of the pipeline: the upstream
**stdout read is byte-capped** (8 MiB; on overflow the pipe is closed so the producer gets `EPIPE`),
**parse stops storing** past the row cap (counting the true total for the title), and the **model**
holds at most those rows – so neither the buffered `String`, the intermediate `Vec`, nor the store
can blow up on `grep . /`. This keeps the command line as the query interface (P4) while giving
results the spatial follow-through the transcript can't.

*The results also route **into** the browser, lazily.* While the pane is open, the columns badge
directories with a count of matches in their subtree and tint matched files – so the hits are
navigable spatially, not just as a flat launchpad. The naïve reading (“highlight matches across
folders”) is incoherent: a search spans dozens of folders but only a few columns are on screen.
The resolution: the result set is a **queryable index** (matched paths + per-ancestor counts), not
a global highlight, consulted **per visible row** in `bind`/refresh – so there's no concurrency to
reconcile; a column only ever marks what it's showing. Badges live with the results pane (cleared
on close), so it's a mode you enter and leave, not persistent chrome. A column with nothing selected
**scrolls its first hit into view** – a matching file or a folder holding matches – when it opens
and when the results change; a column with a selection keeps showing it, since that's its place in
the path.

---

## Architecture these shape

- **Miller columns = a horizontal stack of `GtkListView`s** over `GtkDirectoryList`
  (async + live monitor). Backed by `NavState` (P2); selecting truncates-right then appends
  the next column or the preview. **Ask GIO only for what we render:** the enumerated
  attribute set is a per-file cost, and `standard::icon`/`standard::content-type` each force
  per-file content *sniffing* – so we request the cheap `standard::fast-content-type` and
  derive the row icon at bind time (visible rows only). *File* MIME icons are then resolved against a
  fuller icon theme (Papirus, if installed) so specific types read as themselves where the base theme
  ships only generic ones – but that stays inside the same discipline: it runs at bind for visible rows
  only, off the already-cheap `fast-content-type` (no extra sniff), and `GtkIconTheme` caches by
  name/size, so a big directory pays one SVG load per *distinct type*, not per row. (Folders and chrome
  stay on the base theme – a separate `IconTheme` object is consulted, so the display's theme is
  untouched.) Equally, the async load fires
  `items-changed` in bursts, so each reaction is kept O(of the change): the header counts are
  maintained **incrementally** (a burst only appends, so it adds its items in O(added); a full
  recount runs only on the rare removal), and the O(n) **reselect** scan is **coalesced into one
  idle pass** that runs after the burst settles – so loading is O(n) total, not O(n²). Scale is a
  first-class case, not an afterthought: a directory of thousands must open instantly. **Cross-modal hover
  is pointer *intent*** – a row sliding under a still pointer during a scroll isn't intent, so the
  hover sync is suppressed *while the pointer is over a scrolling column*; otherwise the
  synthesised enter/leave storm repaints the map and churns every column's CSS dozens of times a
  second and janks the scroll. Two refinements make this precise rather than a heuristic: (1) the
  storm only occurs *under* the pointer, so suppression is gated on the pointer being inside the
  scroller – a *programmatic* scroll (keyboard nav, breadcrumb/console/map-driven selection) with
  the pointer elsewhere moves the adjustment but is not a user scroll, so it neither suppresses
  hover nor clears the highlight. (2) Suppression is lifted by *genuine pointer movement*, **not a
  timer**: on Wayland scroll events arrive with gaps, and a timer expires inside them and re-arms
  the highlighter mid-scroll (whose redraw stalls the next frame → the scroll stutters in a loop);
  a motion controller on the scroller – whose coordinates change on a real move but not when
  content scrolls under the pointer – is the correct signal. And a hover is *targeted*, not
  broadcast: an entry is a row in the column whose directory is its parent, so the highlight goes
  to that one column (and the previously-hovered one is cleared) – not a walk of every
  column's rows. (The treemap likewise resolves the hovered path to a node index once per change,
  so the per-frame draw is an index lookup, not an O(n) path compare.)
- **Columns hold their width.** Every column opens at one default width, computed once at startup
  from the first monitor: about its width / 8, so a half-screen window shows about four columns at a
  comfortable reading width, clamped to 140–900 px (1920 px is assumed if the monitor can't be
  read). The preview column opens at one and a half times that. Opening or closing columns and
  resizing the window never rescale a column; only a drag on its handle, or a double-click (fit to
  content), changes it. When the columns outgrow the window, the stack scrolls horizontally and
  navigation reveals the deepest column (below). Shrinking columns to share the window is the
  Miller-columns failure mode this avoids: deep nesting makes every column unreadably narrow. The
  column root sets `hexpand: false` explicitly, because a child's `hexpand` propagates *up* to a
  container without its own, and every column would then expand to share the viewport.
- **Revealing is an explicit act of navigation, not a side effect of width.** Any navigation
  (drill-in, jump to a favourite/breadcrumb, console `cd`, back/forward, result/map selection)
  scrolls the **deepest** column into view – the place you navigated to – with its near-context
  filling leftward; a path that fits shows whole. Landing on the destination matters more than
  seeing the route in: revealing the leading trail instead would hide the place you jumped to
  (clicking “Trash” would leave Trash off-screen). Collapsing, deselecting, or any unrelated width
  change leaves the scroll where the user left it; tying the reveal to the navigation *intent*, not
  the geometry, is the right altitude (a hook on the scroller's width would snap right on every
  collapse). The jump must not also *focus* the deepest column: focusing it makes the scroller
  auto-scroll to it on its own, which races the reveal; a mouse jump leaves focus where it is.
- **The breadcrumb is also where you copy a path.** Each segment navigates on click, shows its
  full path as a tooltip, and **copies that path on right-click** (directly – no menu for a
  one-item action), confirmed by a transient tooltip-styled “Copied” flash. It's the generic
  primitive (any depth) of which “copy the current path” is the deepest-segment case.
- **Favourites are saved jump targets, not a separate place-space.** Because the root is the
  system root and navigation is “jump to a point in the one tree” (P2), a favourite
  needn't be anything more than a stored path + an icon; clicking it is an ordinary `NavigateTo`.
  So the rail is a thin persisted list (a slim, full-height left sidebar), not a bookmarks subsystem
  – and Trash is just the favourite pointing at the trash files dir, reachable like any folder.
  Adding goes through a directory's context menu or the rail's “+” (the target is that folder), and
  the icon picker reuses the app's own symbolic set so favourites read as part of the chrome (dimmed
  at rest; the favourite whose folder *is* the current location lights up, so the rail also shows
  position, not just destinations). **Devices** share the rail: a mounted drive, phone or network
  share is a place to jump to, an unmounted one mounts on click. Mounting, unmounting and ejecting go
  through GIO directly and are not recorded: they change what is reachable, not what is stored (P3).
- **Command surface (`console`)**: above the browser, top to bottom – the transcript (P5), which
  grows with its output up to a cap and then scrolls; the seam bar carrying the breadcrumb (with
  runtime versions, git state and a clock beside it) and the busy spinner; and a growable multi-line
  `❯` input at the seam with the browser, whose prompt also shows and hides the transcript. Commands
  run via `gio::Subprocess` in the current dir (through `mise exec` when mise is installed); `cd` is
  intercepted (P4); FS changes flow back into the columns via the directory monitor (P3 – mutations
  are reflected, not just logged).
- **Selection model**: `GtkMultiSelection` (P6); multi-select is non-navigating and is the
  target for recorded batch mutations (P3).
- **One process, many windows.** An installed build is a single application instance: a second
  launch, a launcher click or `xdg-open` on a folder opens a new window in the running process. Each
  window is its own component with its own `NavState`, tabs and undo stack (P2); what they share
  lives in files. The `org.freedesktop.FileManager1` service (“show in folder” from other apps) is served
  only while astrolabe is the default handler for folders, so those calls reach whichever file
  manager the desktop has chosen.
