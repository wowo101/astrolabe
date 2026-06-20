# Design — principles & the architecture they shape

The layer between [`README.md`](./README.md) (what the project *is* right now) and
[`LOG.md`](./LOG.md) (dated *why* traces): the durable **principles** we've arrived at and
the **architecture** they imply.

These principles are not axioms — they're the current resting point of a loop (see the
process note in [`CLAUDE.md`](./CLAUDE.md): *experience → abstraction → experiment →
experience*). When experience pushes back on one, we change the principle, the design, or
our habits — whichever restores coherence. Record the change here, and the reasoning in
`LOG.md`.

---

## Principles

### P1 — Native feel is the soul
Smooth, native scrolling is the load-bearing requirement, not a polish item. Scrolling is
the central interaction of a column navigator; if it feels wrong, nothing else matters.
This is why the whole stack is GTK4 (reference toolkit-side kinetic scroll) rather than a
webview or a toolkit with a known Wayland scroll defect.

### P2 — Location is a single source of truth
"Where am I" lives in one place (`NavState`: one directory per column + the focused
index). The visible columns are a **pure function** of that state. No widget is allowed to
*be* the truth about location; widgets are kept in sync with the state. This is what makes
navigation predictable and fully keyboard-driveable.

### P3 — Navigation vs. mutation (the central cut)
**Navigation is movement *between* directories. Actions happen *in* a directory (the
working dir) and *on* a target (the selection).**

- **Navigation is ephemeral and already shown** — by the columns and the breadcrumb bar.
  So it is *not* recorded in the command history. Recording every move would bury real
  output under a scroll-blur of `cd`s, duplicating what the UI already shows.
- **Mutation is consequential** (it changes the filesystem), so it *is* recorded as a
  command — even when triggered from the GUI. The history then earns its keep: an audit log
  of what actually changed, and a teacher of the CLI form of each GUI action.
- The line we record on: **what mutates the filesystem, or what was explicitly typed.** Not
  pure view changes. (A typed `cd` is explicit intent and stays in the log; a clicked move
  does not. Same *operation*, different *modality* — the transcript logs the command
  modality; the columns log navigation.)

**Scope follows from this cut.** The navigator's job is to *see* and to host *light,
recorded actions*; heavy file operations are delegated (terminal/yazi). Exactly where that
line sits is an open question that grows in importance as we add acting-on-selection
features — revisit it deliberately, don't let it drift.

### P4 — One working directory, app-owned (the command-surface wager)
The columns *are* the working directory. `cd` is **intercepted and navigates the browser**
rather than spawning a shell. Because there is exactly one cwd and the app owns it, the
path display and the "shell" can never drift apart — which is the failure that killed the
fixed-path-bar-glued-to-a-terminal-prompt design. Commands are **stateless per-command**
(no persistent shell session) for now; per-directory history/env are possible later, but
the default is: a command runs once, in the current dir.

### P5 — The transcript logs the command modality
The history transcript is the record of *commands* (typed, or GUI mutations rendered as
commands) — not of navigation, and not raw shell scrollback. This is why it reads like a
chat: each entry is an intentional act and its result.

### P6 — Selection is the action target
What's selected is *what an action operates on*. Single-selection = preview + a thing to
descend into. **Multi-selection = a set to act on, and is terminal** — selecting several
files is for operating on them, not for descending (you can't descend into many things at
once). *Implemented:* `GtkMultiSelection`; plain click = single (descend), Ctrl/Shift-click
= build a set; >1 collapses the columns to the right and shows a count/size summary in the
preview pane. *Open:* keyboard range-extend (Shift-`j`/`k`); surfacing the set elsewhere
(console/breadcrumb "N selected"); and **how a multi-selection is represented in the treemap**
(P7) — the selected set as highlighted regions, a lens for "compare/scope these".

---

## Architecture these shape

- **Miller columns = a horizontal stack of `GtkListView`s** over `GtkDirectoryList`
  (async + live monitor). Backed by `NavState` (P2); selecting truncates-right then appends
  the next column or the preview.
- **Command surface (`console`)**: a fixed-height region above the browser — transcript
  (P5), the breadcrumb as the seam bar, a `❯` input pinned at the seam. Commands run via
  `gio::Subprocess` in the current dir; `cd` is intercepted (P4); FS changes flow back into
  the columns via the directory monitor (P3 — mutations are reflected, not just logged).
- **Selection model**: `GtkSingleSelection` today; moving to `GtkMultiSelection` (P6),
  where multi-select is non-navigating and becomes the target for recorded batch mutations
  (P3).
- **The `TerminalBackend` seam** (the older embedded-VTE path) remains behind its feature
  flag as the alternative to the command surface while the surface is validated.
