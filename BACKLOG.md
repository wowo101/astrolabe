# Backlog — open follow-ups

Tracked work not yet done. Rationale for each lives in `LOG.md` (dated entries);
`README.md` is the current state, `DESIGN.md` the principles. Roughly priority-ordered
within each group. Surfaced by the post-feature code review (2026-06-23).

## Optional / lower

- [ ] **Markdown: suppress stray bullet for empty list items.** `render_markdown` emits `"• "`
  on `Tag::Item` start; an item with no `Text`/`Code` event (image-only or empty) leaves a bare
  bullet. Buffer the bullet until the item has content. (Cosmetic.)

- [ ] **Collapsible JSON tree.** JSON currently previews as pretty-printed + syntax-highlighted
  text (the minimal-code structural view). A fully collapsible tree (expand/collapse via
  `GtkTreeListModel` + `ListView`) was deferred as a sizeable widget build — pick up if the
  interactivity proves worth it.

## Earlier roadmap items (pre-review, still open)

Tracked in the `README.md` roadmap, not duplicated here: Phase-4 "insightful" features
(graph navigation over symlinks/tags/relations, bookmarks, richer search), `libadwaita`
theming, the slim/transient shell prompt, the 1px split-divider trim, and kinetic-scroll
speedup tuning.
