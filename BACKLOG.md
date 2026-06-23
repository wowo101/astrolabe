# Backlog — open follow-ups

Tracked work not yet done. Rationale for each lives in `LOG.md` (dated entries);
`README.md` is the current state, `DESIGN.md` the principles. Roughly priority-ordered
within each group. Surfaced by the post-feature code review (2026-06-23).

## Performance / robustness

- [ ] **Bound the search stdout read.** `read_stream_to_string` (`src/app.rs`) buffers a
  search subprocess's *entire* stdout into one `String` before parsing — `grep . /` or a
  huge tree can OOM before the row cap applies. Cap/stream the read (stop after N bytes/lines,
  close the pipe so grep gets `EPIPE`) and show truncation in the results title. The *model*
  row cap (`MAX_ROWS = 5000`, `src/results.rs`) is already in place; this bounds the upstream
  `String` + `Vec<ResultRow>`. — see LOG "re-cap the results model".

- [ ] **Render PDF off the main thread.** `render_pdf_first_page` (`src/preview.rs`) runs
  poppler + cairo synchronously on the UI thread. It's size-capped (`MAX_PDF_BYTES = 100 MB`),
  but a complex in-cap PDF still janks on selection (and arrow-keying through a folder of PDFs
  renders each). Move to a worker thread/async with a "rendering…" placeholder. — see LOG
  "PDF size cap + preview inset retry".

## Maintainability

- [ ] **Dedup preview/column helpers.** (a) Extract `show_texture(&self, &Texture)` — the image
  and PDF branches duplicate `set_paintable` + `zoom.set(1.0)` + `set_size_request(-1,-1)` +
  `set_visible_child_name("image")`. (b) Extract an extension helper for `is_markdown`/`is_json`
  (same `basename → extension → lowercase` shape). (c) Extract **one** row child-navigation
  helper shared by `column.rs` `bind` and `row_badge` — the positional sibling-walk is duplicated
  and silently breaks badge refresh if a row child is reordered. (Optionally: a small
  previewer-handler list if more file types land.)

- [ ] **Unify the preview floating-panel inset.** `apply_content_inset` (`src/preview.rs`)
  reserves the panel's height three times — `text_view.top_margin`, `icon.margin_top`
  (`panel + PAD*2`), `image.margin_top` (`panel + PAD`) — with drifting constants; a new preview
  page must remember its own margin or render under the panel. Reserve the panel height once
  (top inset on the stack container, or have the overlay measure/reserve).

- [ ] **Encode the symlink "type follows the link" GIO invariant in one place.** Broken-symlink
  detection (`file_type() == SymbolicLink`), the drill arrow, the dir checks, and the sorter all
  silently depend on `GtkDirectoryList` following links so a working link reports its *target's*
  type. Capture it in one documented helper (`is_dir` / `is_broken_link`) or an explicit attribute
  so the invariant is checkable, not folklore across ~6 sites.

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
