# Project Log — thinking traces

The *why* behind the project's current state. Newest entries first. `README.md` and
`FEATURES.md` hold the current state; this file holds the reasoning, alternatives, and research that produced it.

---

## 2026-12-17 — Audio in the preview, the same way as video

Wolfgang asked for an audio player built like the video one, except that it plays with sound.
He chose that selecting another file stops it, as for video; a player that keeps going while you
browse would need a home outside the preview column. He also chose the embedded cover art as the
still, else the file's icon, over reading tags in the sandbox as well. In his music folder about 1
in 60 files has embedded art (a sample of 60), and none of the 2,734 album folders has a cover
image file, so the icon will be the usual sight.

The video page became a media page with two kinds. A video swaps in the video view on Play; audio
keeps the still in view and shows GTK's control bar over its foot. The still is the same
`thumbnails::still`: the audio thumbnailer (`ffmpegthumbnailer -a`) pulls the cover. A FLAC with
art gave a 1024 px cover in 0.4 s; an MP3 without failed in 0.1 s, and its failure record answered
the next ask in 0.14 ms. Audio also loses the 50 MiB thumbnail limit: on 117–231 MiB files the
thumbnailer took 80–120 ms, reading only the header. Playback was checked off-screen on Broadway
into a fake sink, with the sound servers pointed at nonexistent sockets: it starts unmuted at
volume 1, plays, and stops cleanly.

A review caught two things. Playlists sniff as `audio/x-mpegurl` and similar, so they matched the
`audio/` prefix and got a play button; a local `.m3u8` with web addresses would have had GStreamer
fetch from the network on Play. Text playlists descend from `text/plain` in gio's type tree, so the
text check now follows that tree and shows them as text (as it now does `.desktop` files); the
media page refuses every playlist type. And GTK's control bar shows no error, so an unplayable
file left an inert bar: GTK does report one (checked off-screen with a junk `.mp3`), and the page
now shows “Can't play this file” with GStreamer's reason in a tooltip. Audio that keeps playing
while the window is minimised was left as is; media players behave that way.

DESIGN's principle now covers audio: selecting it decodes nothing in-process, and it starts with
sound because sound is what the click asked for, where a video's picture is already the glance.

---

## 2026-12-17 — Videos: thumbnails at any size, a still and a player in the preview

Wolfgang asked for video thumbnails and previews. Row thumbnails already covered videos through
`ffmpegthumbnailer`, but generation stopped at 50 MiB, GNOME Files' limit. That skipped 101 of the
658 videos in his home folder. The limit guards against thumbnailers that read the whole file, and
the video thumbnailer doesn't: it seeks to one frame. Measured on 0.3–1 GiB files, 150–250 ms
each. So videos now have no size limit; the 15 s timeout and the sandbox's CPU cap still bound a
bad file. The limit is per content type (`video/*`), since the cost belongs to the thumbnailer's
way of reading.

The preview showed a video's icon. Three shapes were offered: a still with click-to-play, a player
that starts on selection, and a still alone with Quick Look for playback. Wolfgang picked the
still with click-to-play, muted until he turns the sound up. Autoplay would decode every clip the
arrow keys pass through. It would also run GStreamer in-process on every selected file, where
the still comes from the same bubblewrapped thumbnailer as the rows. The still is cached at
`xx-large` (1024 px), so other apps reuse it. A cached `x-large` (512 px) is also accepted;
anything smaller would show blurred. Measured on a 979 MiB file: 0.7 s to make, 24 ms from the
cache. With the old cap the same call returned nothing, which is what the test checked against.

GTK 4 has GStreamer built in, so the player (`GtkVideo` over a `GtkMediaFile`) needs no new
dependency, only the codec packages. Checked off-screen on Broadway: `play()` before the stream is
prepared still starts it, it stays muted, and pause plus `clear()` closes the file. Any new
preview, or the stack leaving the video page, stops the player, the way the PDF view drops its
document. The player and button can't take focus, so the arrow keys stay with the columns.

A review found that making a still could not be cancelled: arrowing through uncached videos
started one 1024 px run per video passed, each up to 15 s, on GIO's shared blocking pool. Now the
preview reads the cache first, waits 150 ms of rest before making a still, and the sandbox's poll
loop kills a thumbnailer whose asker has gone (rows too: a row that scrolls away mid-run now
stops its thumbnailer, and caches nothing for that file).

DESIGN gains a principle: selecting a video decodes nothing in our own process, and playing it
is a click. A first draft said no glance decodes untrusted data in-process. That was wrong. GDK
decodes PNG, JPEG and TIFF in-process; a probe on GTK 4.24 saw no loader child for them, while
gdk-pixbuf started glycin's bwrap child. The principle was narrowed to video, and the preview
comment that credited glycin with image decoding was corrected.

---

## 2026-12-14 — Tab colours: the active tab is chrome

Wolfgang wanted the active tab in the chrome colour (title bar, rail) and the others darker. The
first version gave the active tab the window's own ground, which in dark mode came out darker than
the background tabs. Now the active tab is the title bar's ground (window plus 4 % ink) and the
strip behind the others is that ground under black: 6 % in light mode, 25 % in dark, where 6 %
moved the colour by two levels and didn't show. The strip carries a `dark` class from the style
manager to pick the step. Sampled on Broadway: active 242 and 43, the same as the title bar and
rail; background tabs 229 and 32.

---

## 2026-12-14 — Tabs: a tab is a saved location

Wolfgang asked for Finder-style tabs: above the command log and path bar, square, filling the
width and shrinking equally as more open. He chose a strip across the full window width (the rail
starts below it), hidden while there is one tab, with a + button, a × per tab, drag to reorder, and
middle-click or a menu item to open a folder in a new tab.

**What a tab owns.** Two shapes were on the table. Fully separate browsers – each tab a live
component with its own columns, map, results and log – would mean splitting the 4,700-line window
component in two and holding every hidden tab's widgets and monitors. The other shape follows from
P2: the columns are already a function of the location, and every jump (a favourite, back) rebuilds
them from it. So a tab is just a saved location – folder, selected file, back/forward history, the
columns' horizontal scroll – and switching is a navigation. Wolfgang chose this. Undo, the log,
results, sorting, hidden files and column widths stay per window. No layer gave: P2 moved from "per
window" to "per tab" without changing what it says, which is some evidence that it was the right
abstraction.

**Details.** New tabs from a folder (middle-click, Open in New Tab) open at the end of the strip in
the background, the way Finder appends; Ctrl+T and + open at the current folder and switch.
Closing the active tab activates its right neighbour, else its left. Ctrl+W, an application
accelerator, now asks the active window to close a tab; the last tab closes the window from an
idle, since closing drops the component whose update is running. A drag reorders only within its
own strip: each strip remembers the tab it is dragging, and a strip with none refuses the drop. The
strip is a homogeneous `GtkBox` of overlays (title, × at the left) and not `AdwTabBar`, whose tabs
are rounded and which needs an `AdwTabView` holding a child per page. `util::scroll_to` generalises
`scroll_to_end` so a tab can come back to where its columns were scrolled; scheduled after the
navigation's own scroll to the end, it lands last.

**Review.** An independent review found no fault in the index bookkeeping and five smaller
problems, all fixed. The first drag carried the string "astrolabe-tab", which GTK offers as plain
text: dropped on the command line it inserted those words, and tabs lit up as targets under any text
or file drag. The drag now carries the tab widget, a type only the strip accepts; a tab from another
window isn't among the strip's children and is refused. A homogeneous box needs n × the widest tab's
minimum, so past about fifteen tabs it would have forced the window wider; the strip now sits in a
scroller. A restored scroll stayed armed for half a second and could snap back after a collapse; it
now disarms once reached. The tab buttons no longer take focus, and a switch that removes the
focused column hands focus to the deepest one, so the keys keep working. The × is hidden, not
transparent, away from the pointer, so a tap can't close a tab unseen.

**Checked.** Unit tests cover the tab list's index rules (close, step, move), and fail when the
close or move rule is broken. A throwaway hook on Broadway opened twelve tabs beside the first,
switched to the third and closed the first: the strip showed twelve equal tabs, the switched-to
tab stayed active and the columns showed its folder. With 25 tabs the window stayed 1024 px wide and
the strip scrolled.

---

## 2026-12-02 — 0.3.0, the first public release

0.3.0 is the first version published with the repository public. It is a minor bump: the 85
commits since 0.2.1 add features (all PDF pages, indexed search, thumbnails, Properties, light and
dark, devices, scripts) and change the licence to MPL-2.0, and the app stays below 1.0. Wolfgang
added the name's origin to the README: an astrolabe is an instrument for orientation, and so is
this.

---

## 2026-12-02 — Open-source release: MPL-2.0, docs for users, a GPL-clean PDF crate

Wolfgang wants to publish Astrolabe. He asked for the docs to match the app, a README trimmed to
what a prospective user needs, a check for secrets and personal information, and a licence that
is quite permissive but encourages work built on Astrolabe to stay open.

**Licence: MPL-2.0.** A licence survey compared MIT/Apache, MPL-2.0, LGPL-3.0, EUPL-1.2 and
GPL-3.0. MPL-2.0 fits the brief. Anyone may combine Astrolabe with other code, closed code
included, but changes to Astrolabe's own files stay open (file-level copyleft). LGPL's relinking
terms fit Cargo's static linking badly. EUPL lets derivatives move to weaker licences. GPL-3.0
would require everything built on Astrolabe to be open, more than he asked for. Each source file
carries an SPDX line; `NOTICE` holds the copyright, euclio/fm's MIT notice (its column patterns are
adapted in `column.rs`) and the binary's terms. The app icon, whose note had allowed use only
"as part of Astrolabe", is now under the same licence.

**The binary is GPL-3.0.** Release builds link Poppler, which is GPL version 2 or 3. That makes
the shipped binary a GPL work as a whole whatever the source licence; MPL-2.0 §3.3 allows that
combination. The tarball now carries `LICENSE`, `NOTICE` and the GPL-3.0 text.

**The PDF crate was swapped.** The `poppler` 0.6 crate declares `GPL-2.0` (only), and relm4 pulls
in `fragile`, which is Apache-2.0 only; Apache-2.0 is not compatible with GPL version 2, so no
licence could cover a binary holding both. The gtk-rs `poppler-rs` 0.24.1 is MIT and matches our
glib 0.20. `src/pdf.rs` now opens documents with `Document::from_bytes`, whose reference-counted
bytes poppler keeps alive itself; the old crate's `new_from_data` needed the caller to outlive the
document. All tests, including the PDF window test, pass on it.

**Personal information.** A scan of every revision found no credentials, no email addresses in
file contents and nothing about other people. The author's name stays (it is on the licence and
the commits); machine specifics went from LOG (a home path, a username in examples, the names of
his own scripts and tools) and from a test fixture.

**Review.** An independent review of the release found no wrong licence statement, and these,
now fixed: `sudo` resets the environment, so the documented `PREFIX=… sudo dist/install.sh` installed
to root's home, after building as root; the install now refuses to build as root and the docs say
`sudo env PREFIX=…`. The README lacked rustup, base-devel and the runtime libraries a prebuilt
tarball needs; DESIGN's drag-and-drop rule was stale; one GTK test could run on the real desktop.
The tarball now also carries `THIRD-PARTY-LICENSES.txt`, the licence texts of the 128 crates
compiled in (MIT and Apache-2.0 ask for their notices in copies), written by
`dist/third-party-licenses.py` in the release workflow. I had also described `ö` `ä` as the keys
right of `P` on a German keyboard; they sit right of `L`.

**Docs.** README is now the user's overview: features, requirements, install, essential keys,
licence. The roadmap's 470 lines described current behaviour in phase order; they moved, rewritten
by area and without history, to the new `FEATURES.md`. Build, tests, code layout and releases moved
to the new `CONTRIBUTING.md`. DESIGN.md was audited against the code. Six claims were false and are fixed: columns hold
their width (they no longer auto-fit the window), more acts than Replace ask first, the undo stack
is per window, the console grows, the map can't select by rubber band, and the env lives behind
`Contexts`. Its history and phase numbers went too.
BACKLOG.md lists open work, unverified behaviour and what is out of scope. CLAUDE.md's document
model names the new split.

---

## 2026-12-02 — PDF pages: sharp on a 1.5× screen, the bar over the page, ö ä

Wolfgang's first use raised three things.

**Blur.** He found the pages blurrier than in his document-library viewer. On his 1.5× screen, the
renders came out at the right size: a page shown 580 px wide was rendered 870 px wide. The loss was
in drawing. Probes through GTK 4.24's GL renderer, on a real text page, scored sharpness as the
spread of a Laplacian filter over the same crop (texture alone 11.1):

| Drawn as | Score |
|---|---|
| scaled-texture node, trilinear (what we drew) | 2.2 |
| scaled-texture node, linear / nearest | 3.5 / 5.0 |
| plain texture node, on the pixel grid | 11.0 |
| plain texture node, half a device pixel off | 7.0 |
| plain texture node, 1,200 px render shown at 870 | 9.5 |

Two other suspects scored lower. poppler's cairo output scored 3.09 against pdftoppm's 3.30 at the
same width, on a different crop. That viewer's oversampling (rendering wider, then scaling down) lowered
the score. The page widget now draws a plain texture node, one texel per device pixel, shifted onto
the device pixel grid. At 1.5× a page at an odd position would otherwise sit half a pixel off. A
render made for another size (mid-pinch) is stretched, still as a plain node. The window test
asserts the node type and the 1:1 size, and fails on the old drawing; the grid shift has a unit
test, since Broadway runs at 1×.

**The bar.** He wants the page bar to float over the page, with each page filling the panel's
height. The room kept for it below each page is gone; the bar covers the page's foot again, by
choice.

**Keys.** `[` `]` became `ö` `ä`, the German-layout keys his Niri config uses in place of DMS's
bracket bindings. Neither key had a binding in astrolabe, and the browser's key handler
already leaves typing in the rename and find fields alone.

---

## 2026-12-02 — PDF preview: every page, paged and zoomable

Wolfgang asked for the PDF preview to page and scroll as his document-library
viewer does. The preview had shown only page 1, at 75% of the pane width, zooming 0.25×–8×. He
chose, when asked: each page fitted whole into the panel, as in that viewer; a page counter, ‹ › buttons
and `[` `]`; and re-rendering at the shown size after a pinch.

**Which layer gave.** DESIGN called the embedded preview a *glance* and left the fuller look to
Sushi. Paging a whole document stretched that word. The principle gave: a glance at a document
reaches all of it, and the line now sits at reading tools (selection, search, outline,
annotations), which stay with the platform's viewer.

**How it renders.** One worker thread per open document owns the bytes and the poppler document
(the crate's document isn't `Send`, and reopening per page would re-parse). The main thread hands it
a queue of (page, width) jobs, replaced whenever the scroll rests: the pages within half a panel of
the view, nearest the middle first, as that viewer does. Each job renders at the page's shown width in
device pixels, capped at 3,200 px and ~15 M pixels. Pages more than two panels away drop their
textures, since a long document scrolled end to end would otherwise hold every page. Dropping the
document closes the queue, and the worker exits after its current page. Measured on a 456-page,
49 MB magazine PDF: open 43 ms, every page's size 54 ms more, a page render 0.2–0.6 s.

**Pages are a small custom widget.** A `GtkPicture` reports its texture's pixel size as its natural
size, so a 1,400 px render would widen the column; the page widget measures exactly the size the
layout gives it and draws the texture scaled into it with trilinear filtering.

**The zoom anchor.** As in that viewer, the spot under the fingers is taken once when the pinch begins
and held as a fraction down its page. The scroll position that keeps it there often lies beyond the
content's last allocated size, which lags a relayout by a frame or more. The first version waited
500 ms for the content to grow; under Broadway's slow frame clock the horizontal position expired
unapplied and the spot drifted 140 px. The position now waits until it lands, the user scrolls, or
another relayout replaces it.

**Review.** An independent review found five layout defects, each now fixed and checked:

- In a mixed-size document, every page was stretched to the widest, because a vertical box
  stretches a `Fill` child. Pages are now centred.
- With pages smaller than the panel (slide decks), the counter could never name the first or last
  page, because "the page across the panel's middle" can't be either. The counter now names the page
  showing the most of itself, and the first or last at the scroll's ends.
- The floating bar covered each page's foot. Fitted pages now leave room for it, and so does the
  column's end.
- A pinch drifted sideways (30 px in the reviewer's probe) when the page was narrower than the panel,
  because the spot was held as a fraction of the content's width. It is now held as a fraction of
  the page's width.
- With "always show scrollbars", pages were fitted to the scroller instead of the view inside it,
  and overflowed by the scrollbar's width.

Measuring the pinch from GTK's own coordinates exposed one more bug. The horizontal scroll was set
inside the viewport's allocation, where GTK drops the re-allocation it asks for: the adjustment
moved, but the pages stayed put, 188 px off, until the next scroll. The value is now set from an
idle. A page whose render fails can be asked for again. Textures more than twice as fine as shown,
left over from a zoom-out, are re-rendered smaller.

**Checks.** Unit tests cover the fit, render widths and caps, the layout model, page lookup, the
nearest-first order and the anchor arithmetic, and poppler opening and rendering both pages of a
two-page PDF under five awkward file names. `pdf_view_in_a_window` (Broadway) runs the real view: each
page's allocation matches the model, page 1 fills the panel above the bar (in a document with a landscape page 2), pages 1–2 render at their
device width and nothing farther does, `[`/`]` land on page tops with the counter following to the last page, far
pages drop their renders, the bar clears page 1, a 2× zoom keeps the spot under the fingers within
1 px of its page (measured from GTK's allocation after two frames), and with room-taking scrollbars
the fitted pages fit the view. It fails on each of eight broken variants: a 1 px gap mismatch, no
eviction, no half-panel margin, no re-application of the pending scroll, stretched pages, no room
for the bar, the content-width anchor, and fitting to the scroller's size.

---

## 2026-11-30 — CI: the walk test no longer depends on `fd` being installed

CI had failed on every push since the search field landed, always on one test. It checked the `fd`
command the name walk builds, but `walk_argv` looked `fd` up on `PATH` itself. The Ubuntu runner has
no `fd`, so there the `find` fallback was built and the test's expectations didn't fit. Hiding `fd`
from `PATH` reproduced the failure locally. The app was never wrong; the test only held on a
machine with `fd`.

`walk_argv` now takes the `fd` path as an argument; the caller looks it up. The test builds both
commands, with and without `fd`, so it gives the same result anywhere and now covers the `find`
branch, which nothing tested before. **Checked:** it passes with `fd` hidden from `PATH`, and it
fails when the `find` glob loses its `*…*`.

---

## 2026-11-30 — Results list: the arrow keys steer the browser too

With hover-select gone, Wolfgang found the list inconsistent: a clicked row showed its file in the
browser, an arrowed-to row looked just the same but didn't. He asked for one of two models – keys
move only a highlight and Enter opens (as a click does), or keys select the file too – chosen on
the reasons.

**Keys select.** In the columns the arrow keys move the selection and the selection *is* what's
shown (P2, P6); a results list that worked otherwise would teach two meanings for one highlight.
Steering is navigation – ephemeral, nothing on disk changes (P3) – so following the highlight live
costs nothing to undo. Keyboard-highlight-then-Enter suits a launcher whose action is expensive or
irreversible, which this isn't. **The design gave**, and DESIGN now says the highlight has one
meaning.

- The list's selection-changed steers the browser. It doesn't move keyboard focus, so ↓↓↓ walks the
  results while the browser and preview follow.
- A click on the row already selected, or Enter, steers there again (the browser may have moved on);
  a selection that lands on the result already shown – the list re-filling around it – doesn't.

**Checked** on Broadway: running `list.select-item` (the action the arrow keys run) on the second
result opened `dir70/zz-target-hit.txt` in the browser with its preview. Before this change nothing
steered on selection; only `activate` did.

---

## 2026-11-30 — Results list: hovering no longer selects

Wolfgang: with the pointer resting over the results list, each ↓ moved the highlight down and then it
jumped back to the row under the pointer; the next ↓ jumped down again, the one after had to be
pressed twice.

**Cause (from GTK 4.24.1's source, `gtklistfactorywidget.c`):** with `single-click-activate` on, each
row's motion controller runs `list.select-item` on **enter**. GTK re-sends enter when the rows change
under a pointer that hasn't moved, so the row beneath the pointer kept taking the selection back from
the keyboard. Nothing else in GTK or our code selects on hover. Not reproduced headless: Broadway has
no pointer without a browser client, and no headless browser or pointer injector is installed here.

**Fix:** single-click mode is off. Each row carries its own click gesture that opens the result on a
single click (it claims nothing, so the list's own gesture still selects the clicked row); Enter and
a double click open it through `activate`. Arrow keys only move the highlight, as before.

---

## 2026-11-30 — Columns scroll to their first search hit; a stronger match wash

Wolfgang asked that navigating search results scroll the folders with results, and the first
result, into view, and that matched files stand out a little more.

- A column with **nothing selected** scrolls its first hit (in list order: a folder with matches or
  a matching file) into view, once when its listing first finishes loading and again whenever the
  results change. `scroll_to` moves the least it can, so a hit already on screen stays put. A column
  with a selection is left alone: its selected row is its place in the path, already scrolled to.
- The matched-file wash goes from 22 % to 36 % accent, still lighter than the selection bar.

**Checked** on Broadway with 80 folders where the hits sit in `dir70` and `dir75`: after `s
target-hit`, the folder column showed `dir65`–`dir70` with the badge on `dir70` (it starts at
`dir00` without the scroll); navigating into `dir70` (61 files, the match last) scrolled the new
column to the matching file.

---

## 2026-11-30 — Identical copies fold into one search result; `locate` fixed

Wolfgang still saw "multiple entries for the same file" searching `michigan`: five rows of
"01 - Long Waves and Great Surges.pdf" under `Clients/UdK/2020`, `2021`, `2022`, `2024/Folien` and
`2026/Slides`. Their SHA-256 sums all differ – yearly versions, five files. Asked how to show them,
he chose to **merge only byte-identical files**, marking the row with the count and/or locations.
So those five stay five rows, and true copies become one.

- `parse` now records each hit's size (non-empty regular files only). `Merged` keeps the listed
  files by size and, for each newly listed file, returns pairs to compare with listed files of the
  same size – at most 8 per size, so a crowd of equal-sized small files can't make pairs by the
  square.
- The app compares each pair on a worker thread (`files_identical`): the last 64 KiB first (versions
  of a document usually differ there), then the whole file in step, stopping at the first
  difference. Files over 256 MiB and files on network or FUSE mounts aren't compared – a whole-file
  read over the shared uplink, or a hung mount holding a worker. A search's comparisons share a
  cancel flag, set when it's stopped or superseded, so typing doesn't pile up stale reads. A file
  whose size or modification time changes during the read, or that doesn't end where its size said,
  isn't identical. Identical → `merge_copy` folds the
  lower row into the higher one, carrying its own copies along, so merges in any order end in one
  row. A pair whose row has already gone does nothing.
- The row reads "path  (+N identical)"; its tooltip lists every location. The column badges count
  the copies too, and the verb's logged count is of files, copies included.

**Review fixes.** An independent review found: a merged content row lost its copies when a name hit
moved it up to the names (now the whole row moves, and a name hit for one of its copies moves it
too); a merge dropped the folded row's snippet; comparisons of superseded searches ran on; network
mounts would have been read in full; a file truncated mid-read could pass as identical. All fixed,
the first two with regression tests that failed first.

**Checked:** unit tests for the pairing, the merge (including chained merges) and the byte
comparison (including a first-byte difference and a stopped comparison); breaking the comparison (first byte only) and the merge (keeping the lower row) each
failed a test. Headless over `/tmp/astro-dupe` (two identical files, one of equal size that
differs): one row with "(+1 identical)", one separate row, a badge on each folder. One of 18 headless
runs aborted in the throwaway screenshot hook (`snap.to_node()` was empty – Broadway hadn't drawn
the window), not in Astrolabe's code.

**`locate` works.** After Wolfgang set `PRUNE_BIND_MOUNTS = "no"` and rebuilt the DB (01:57),
`plocate -c /home/<user>/` counts 1 572 773 entries (it was 0).

---

## 2026-11-30 — Search moves into the console as `s`; one result per file

Wolfgang's first use: results appearing below the console while he typed in the header felt wrong –
the answer showed up away from the question. He offered two fixes: an `s` shortcut for the search
command, or a command/search switch on the console. **The design gave.** We chose `s <words>`,
searched live as you type: a mode switch would add a state to the one surface that you'd have to
see and remember, and a verb is already how the console says "this line is a search" (`cd` works
the same way). Ctrl+F puts `s ` in the line, as Ctrl+L puts `cd `. The header field is gone.

- The console reports its line once typing pauses for 150 ms. An `s <words>` line runs the search
  (not logged – typing is navigation, P3). Enter logs it and *adopts* the live search, so it doesn't
  run again; its count lands in the transcript when every source has answered. Esc on a search line
  clears it, and that closes the results.
- Completion skips a search's words: path suggestions for "borges" were noise, and a dropdown would
  take the arrow keys.
- `s` isn't on PATH here, so the short verb shadows nothing.

**One entry per file.** Wolfgang asked for each matching file once, at its first match. The indexed
search already listed each file once; a console `grep`/`rg` listed one row per matching line.
`results::parse` now keeps a file's first line only, and the count is of files.

**`locate` stays.** It's the standard command from the plocate package (`/usr/bin/locate`), not
something Astrolabe added. It found nothing in home because of `/etc/updatedb.conf`'s
`PRUNE_BIND_MOUNTS`; fixing that needs root, so it's Wolfgang's to run.

**Review fixes.** A second review found edge cases, now handled: ↑ recalling a submitted search
that was still running stopped and restarted it (a line matching the current search, typed or
submitted, now leaves it alone); adoption ignored the hidden-files setting (queries now compare
words, folder and hidden); "Search all of Home" didn't resolve symlinks, so Enter re-ran a widened
search; skipping completion for a search's words also dropped history suggestions (only path
completion is skipped now).

**Checked:** parse tests for `s`/`search` and one-row-per-file; on Broadway, Ctrl+F then typing
"borges" over `~/Documents` filled the pane under the console line (1 name, 49 content hits).

---

## 2026-11-30 — Indexed search: a header field over LocalSearch and a live walk

Wolfgang asked for search, ideally indexed, and chose: LocalSearch with an `fd` walk for its gaps; a
Ctrl+F field in the header, left of the window controls, plus a console verb; the current folder's
subtree with a way to widen to Home; names first, then contents.

**What the machine offers, measured.** LocalSearch 3.12 is now installed (as a Nautilus dependency)
and running: 72 566 files indexed under `$HOME`, contents included. That falsifies the 2026-07-04
survey's "no usable content indexer". It skips hidden files and every folder holding a `.git`, so
none of `~/Repositories` is in it. plocate's DB, meanwhile, has **no entries under `/home`**:
`/home` is the btrfs subvolume `@home` from the same device as `/`, `updatedb` reads that as a bind
mount, and `PRUNE_BIND_MOUNTS = "yes"` prunes it. So the `locate` verb has been finding nothing in
home here; README and DESIGN now say so. Fixing it is a root edit to `/etc/updatedb.conf`, left to
Wolfgang.

**Querying LocalSearch.** `localsearch search` has no folder scope and mixes names with contents, so
we send our own SPARQL through `tinysparql query --dbus-service org.freedesktop.LocalSearch3`.
Traps found on the way: without a `GRAPH tracker:FileSystem { … }` clause the same name query took
12–35 s (it walks every graph); with it, ~70–300 ms for a substring scan. Full-text with snippets in
the ranked query took 8–23 s for a common prefix (`the*`, `a*` – the review measured it): the index
builds a snippet for every match before it ranks and limits, and a ranked-and-limited subquery
returns the literal `v_ie:ftsSnippet` in place of the snippet. So contents come in two steps:
ranked URLs (~0.1 s for `the*`), then snippets for the top 20 by URL (~0.5 s), filled in place.
`tinysparql query --arg` fails to parse values in 3.12 ("Invalid parameter type"), so literals are
escaped into the query instead. The CLI prints `None` for an empty answer and joins columns with
`, `, so each row is projected as one marked string (`astrolabe:<uri>\t<snippet>`). Names use a
substring scan (`CONTAINS(LCASE(?name), …)`) because full-text matches only word prefixes, and a
name search should find `strolab` in `astrolabe`. Contents use full-text with each word as a prefix
term.

**Both sources always run.** Running `fd` only "where the index doesn't reach" would need knowing
where the `.git` folders are, which is itself a walk. A warm `fd` over `~` takes ~65 ms, so the walk
runs beside the index on every query and the merge dedupes. Batches append below the names already
listed and content hits stay last, so nothing on screen jumps when a slower source lands; a content
hit whose name also matches moves up. Each source is its own process group, killed when a keystroke
supersedes it; a generation number drops late answers.

**Scope.** The field fixes its folder when its text goes from empty to a query: clicking a hit
navigates, and a scope that followed the cwd would re-run the search under you. "Search all of Home"
appears while the scope sits below home.

**Checked:** unit tests for escaping, full-text terms, parsing (index rows, walk lines, hidden paths,
missing files) and the merge's splices; mutating the hidden filter and the content-to-name move made
the parse and merge tests fail. A throwaway test ran the generated commands against the live index
(names, contents and walk all answered; `strolab` in home came only from the walk, inside repos). A
throwaway hook on Broadway typed "borges" into the field over `~/Documents` and rendered the window:
field beside the window controls, 1 name and 49 content hits, badges in the columns. After the
review fixes, "the" over Home had every source answered within 2 s (1918 names, 129 content hits),
and the generated snippet query returned 20 snippets in 0.5 s.

**Review fixes.** An independent review found, besides the snippet cost: stopping the verb dropped
the search, leaving "searching…" forever (stop now keeps the list and says "stopped"); emptying the
field closed a console `search` that had replaced it (searches now record whether the field started
them); widening a running verb logged it as stopped (its transcript entry moves to the widened
search); a slow `grep` finishing after a newer search replaced its list (the pane now has a claim, the
run id current when a search started, and an older console search only logs its count); a scope
reached through a symlink got no index hits (the scope is resolved first); a content hit promoted to
the names lost its snippet.

**Seen, not changed.** LocalSearch returns some documents for "borges" whose snippet shows only
"BORGMANN" (stemming is off; an exact `fts:match "borges"` returns them too). That's the index's
answer; we show it as given.

---

## 2026-11-24 — One-pixel dividers, path rule, lighter sort label, square map corner

Four refinements Wolfgang asked for.

**Dividers.** Measured on Broadway, light scheme, scale 1. Two seams were 2 px. Under the title bar,
libadwaita's own bottom line sat on top of the path bar's top border (and of the rail's). Above
the map, the split's handle sat on top of the seam bar's top border. The search results split
also used GTK's default handle, under the results pane's own border. Each seam now gets one rule,
and the title bar's line is the only one at the top. The log's rule moved to its own bottom edge,
so it hides with the log. The results split takes the same 1 px handle as the map split. The 18 %
rules under the console and the results became 12 %, like the rest. After the change every
divider on the window scanned 1 px.

**Path and console.** The path bar now has a rule below it, between the path and the command line.

**Sort label.** Adwaita draws button labels bold. The action bar's buttons now inherit the UI
font's weight, so "Name ↑" sits in the same weight as the rest of the window. Only the sort button
has a label there; the sort popover's direction pair keeps Adwaita's bold.

**Map corner.** The map rounded its bottom-right corner to niri's first `geometry-corner-radius`
(12). niri now squares tiled windows and rounds floating ones itself, so the map's corner stuck
out. The map now clips to its square bounds, which still keeps a zoom inside it, and the niri
config reader is gone.

`DESIGN.md` is unchanged: no principle moved.

---

## 2026-11-24 — Folder icons, map hues, CI, no held-set label

**Row alignment.** A niri window screenshot at scale 1.5 gave the numbers. In the selected row the
highlight's centre is at device row 412.5, the name's capitals 412.5, the arrow and padlock 412.
The layout was centred to half a device pixel. The folder icon's body sits under its tab, low in
its 16 px box: in a plain row the name's capitals centre on 250.5 and the arrow on 250, while the
folder's body centres 2 device px lower. That made the text and arrow look high. Folder icons now
sit 1 px higher, by margins that cancel, so the row keeps its height. File icons fill their box
and stay put. On Broadway the folder icon moved from rows 192–207 to 191–206; the name and arrow
didn't move.

**Map colours.** Each cell's hue came from a hash of its name, so neighbours could match by chance
(`.cache` and `.local` side by side in one brown, in the screenshot). The name's hue is now the
starting point. The layout gives cells out largest first, and a cell whose hue sits within 40° of
a touching, larger cell turns by the golden angle until it clears all of them (or as far as 16
turns allow). The hues are part of the layout, so the zoom textures and the settled map agree. A
resize can change which cells touch, and with it a small cell's colour. Neighbours are found
through a 32 px bucket grid, and cells 2 px or less across (border only) are left out. Release
build, 20,000 cells: comparing every pair took 0.84 s; the grid alone took 24 ms with even sizes
but 0.90 s with sizes falling as 1/i², where the tiny cells pile into a few buckets; leaving the
tiny cells out brings that to 6 ms, and the even case to 20 ms.
Test: `touching_cells_get_different_hues`, which fails with the spreading
switched off.

**CI.** Every push since at least 2026-11-22 failed CI on two trash tests. Locally they never ran:
`gio trash` refuses files on this machine's tmpfs `/tmp`, and the tests skip when it does. On the
runner `/tmp` is on disk, so `gio trash` worked, but listing `trash:///` needs the gvfs daemon,
which only starts on a session bus, and the runner has none. Reproduced here with the scratch dirs
on the home disk: both fail with GIO's plain local backend, and both pass under `dbus-run-session`.
CI now installs gvfs and runs the tests under `dbus-run-session`, and sets
`ASTROLABE_REQUIRE_TRASH`, which makes the skip a failure. With it set, the tests fail on the
tmpfs `/tmp` here, so the gate can fail.

**Held-set label.** Wolfgang asked to drop the "Copy 3" / "Move 1" label beside the eye toggle. A
cut still shows on the greyed rows; a copy now shows nowhere until it is pasted.

---

## 2026-11-24 — Title bar, cut, favourites picker, sort popover

Four points from use.

**Title bar.** In light mode Adwaita draws the header white (#ffffff), while the rail beside it
is the window ground plus 4 % ink (#f2f2f3). The main window's header now uses the rail's rule.
The rule carries a class: a bare `headerbar` selector, at application priority, also painted the
Properties dialog's header, which libadwaita leaves transparent. In dark mode
the two were already close (#2e2e32 against #2c2c30); both are now #2b2b2f. Measured on
Broadway in both schemes.

**Cut.** Cut dimming already worked, but it set the opacity of the whole row. The row you cut is
usually still selected, so the blue bar turned pale and the row didn't look greyed out. The
opacity now sits on the row's contents, so the bar stays solid; hidden files and broken links got
the same treatment. Wolfgang also asked that another action cancel a cut. Any file action the app
issues now ends it once it succeeds: rename, trash, delete, new folder, compress, extract, a drop,
undo, redo, a permission change in Properties, Restore, Empty Trash. A failed or polkit-cancelled
action leaves the cut. A move-paste of the cut releases it itself once the move lands; while one is
running, nothing else ends the cut, so a failed move still keeps the set. Navigation and selection keep the cut, because that is how you
reach the destination. Typed commands and scripts also keep it: most typed commands (`ls`) change
nothing. *Which layer gave:* the design; DESIGN.md gains "a cut is half of one gesture". Checked
on Broadway: after Ctrl+X the held-set label showed (82 dark pixels in its area); after Ctrl+Shift+N
it was gone (0) and the row was no longer dimmed.

**Favourites.** On Wolfgang's display the icon picker never appeared, so no favourite could be
added; `~/.config/astrolabe/favourites` had never been written. The picker pointed at the whole
rail, which runs the full height of the window, and opened below it. GTK lets a popover below or
above its anchor only flip vertically and slide sideways (`gtkpopover.c`, `create_popup_layout`:
`FLIP_Y | SLIDE_X` for top and bottom, `FLIP_X | SLIDE_Y` for left and right). niri keeps window
popups within the window's width and the output's height. Below a full-height window there is no
room, and none above either, so the picker landed off-screen. Broadway doesn't constrain popups:
there it opened past the window's bottom edge, and adding worked from both "+" and the context
menu. The picker now opens to the right of the "+", where it may slide up to stay on screen.
Not yet seen on niri itself.

**Sort popover.** Its width followed the direction labels, so it changed with the key (191 px for
Name). Each direction button now holds a stack of every label that side can show, which measures
as the widest, so the popover's width no longer depends on the key; the pair spans it. Measured at
270 px with Name chosen. Choosing another key crashes `gtk4-broadwayd`, with the old build too, so
the other keys were not measured.

**Not done: row alignment.** Wolfgang sees text and the folder arrow slightly too high at display
scale 1.5. At scale 1 on Broadway, the icon (centre 172), the arrow (171.5) and the capitals
(171.5) all sit in the highlight's centre (171.5). A window screenshot would have replaced a
pending cut on his clipboard, so it waits.

---

## 2026-11-22 — Old map totals recount in the background

After `trash-purge` freed 202.8 GB, the running Astrolabe still showed home at its old size. The
map reuses a cached folder total while the folder's own inode and mtime are unchanged. A deletion
deep inside `~/.local/share/Trash` changes the trash folders, but not `~` or `~/.local`, so their
totals looked valid. Astrolabe's own commands drop the totals of every folder above what they
write; changes from outside had no such path, and only a restart cleared them. *Which layer gave:*
the design. P7 already says a size that lies is worse than a slow one.

Every walked total now records when it was counted. Framing a folder shows a cached child total
older than five minutes at once, marked `~`, and recounts it on the worker thread; the cell
updates when the recount lands. A quiet recount has no "Computing…" badge and waits for the zoom
to finish before changing cells. A stale total of 0 is walked as missing, so what it left out
isn't counted twice.

The age limit is a trade-off. A full count of `/` reads the disk for about a minute, so recounting
on every visit would keep the disk busy while moving around a big tree. Five minutes shows outside
changes soon enough. Alternatives considered: watching every cached folder with inotify (up to
260k watches) and fanotify on the whole filesystem (needs root).

Checked on Broadway with the limit cut to five seconds. A 1 MB file was written two levels below
the framed folder; `folder-b`'s mtime stayed the same. Reframing then showed 1.2 MB where it had
shown 196 KB. With the five-minute limit, the same steps left the old total, so the check can fail.
Test: `walked_totals_go_stale_after_the_recount_age`.

---

## 2026-11-22 — Disk-usage rule: review fixes; the UI harness can't reach the desktop

An independent review of the size rule found these, all fixed:
- **Symlinks.** A folder reached through a symlink (`~/data -> /mnt`) wasn't in the mount table under
  the path the columns show, so its mounts read as subvolumes and were walked. Lookups now use real
  paths.
- **Second views.** A mounted btrfs top level (subvolid 5) or a bind mount had the same device as `/`
  and counted as the same filesystem, so the disk was counted twice. The rule now reads mountinfo's
  `root` field and `subvol=`: only a whole subvolume that the start doesn't already show is the same
  filesystem. A mount point is checked even when the device doesn't change.
- **Snapshots outside `.snapshots`** (btrbk, Timeshift, Docker's btrfs driver) were counted in full.
  Read-only subvolumes now count as snapshots. `BTRFS_IOC_SUBVOL_GETFLAGS` reads the flag without
  privileges; checked on `/home`, `/` and `/var/cache` (flags 0), and a plain folder gives EINVAL.
- **ZFS datasets** were dropped silently. zfs, ceph, lustre and similar now count as storage, while
  snap images (squashfs) and lxcfs don't.
- **Properties on a symlinked folder** showed the link's size. Roots are followed again.
- The map's header notes are kept with each render, so a re-entrant header write can't drop what
  zero-size folders left out. A change to the mount table drops the size cache.

The wording changed from "other filesystems" to "other mounts", since a bind mount is the same
filesystem. Hard links count once within a cell; a file linked into two cells is in both, and the
docs say so. `/` still reads ≥ 333.4 GB with the same notes.

**The UI harness opened a real app on Wolfgang's desktop.** At 20:57 a test click opened
`fx/zeta.txt`. GIO found no default in the sandboxed config and took the first system handler,
Readest, which appeared on his Wayland session with the sandbox's empty library. Another session
killed it. `.scratch/ui/run.sh` now:
- starts the app without `WAYLAND_DISPLAY` or `DISPLAY`;
- runs it on a private D-Bus whose only service folder is empty;
- points `XDG_DATA_DIRS` at a mirror of `/usr/share` without `applications` and `dbus-1`;
- replaces the terminal and openers with logging stubs, and makes a logging no-op the default app
  for text/plain.

Checked both ways: with the stub, Enter on `zeta.txt` logged the open and nothing else started;
without it, the same Enter started no process.

---

## 2026-11-22 — One rule for sizes; the map counts btrfs subvolumes

At `/` the map claimed 22.3 GB. It stopped at every change of device number, and btrfs gives each
subvolume its own: `/home` (458 GB then), `/var/cache` (25 GB) and `/var/log` were left out without a
word, and 36 folders only root can read counted as 0. Five places computed sizes three ways: the
map (allocated, recursive, one device), Properties (length, recursive, one device), the column
header (length of the direct files), a selection's summary (length of the files only, folders 0)
and a single file (length). *Which layer gave:* the principle P7 already demanded true sizes; the
design broke it, and P7 now states the rule.

- `src/du.rs` holds the rule. The mount table decides what is the same filesystem: a device change
  without a mount entry is a nested subvolume (same); a mount of the same device and type is another
  subvolume (same); `.snapshots` is left out, since snapshots share data with the live files and
  would count it again; anything else is another filesystem, mentioned only if it stores files.
  With no mount table, every crossing is another filesystem.
- Totals are space on disk everywhere; Properties adds content size. The map header and a
  selection's summary say what they leave out; `≥` marks a total missing unreadable folders.
- At a storage mount point the header adds the disk's used space (`statvfs`, as `df`).
- The selection summary counts in the background (Properties' walker, moved into `du`), folders
  included, refining a few times a second; a newer selection or a single file cancels it.
- The column header keeps to the files directly in the folder and says so by its shape
  ("9 files (2.1 MB)"), with their space on disk.

Considered and dropped: marked map cells for left-out mounts. A cell needs an area, and counting a
mount to get one is what the rule avoids; the header note says it instead. Showing the disk's used
space at every mount point compares a subvolume's count with the whole disk at `/home`; it is
labelled "used on this disk" so it reads as a fact about the disk.

Checked on this machine: `/` settles at ≥ 333.3 GB with home 254 GB, swap 32 GB and `/var` 25 GB,
noting snapshots, `/boot` and 66 unreadable folders, next to 415 GB used on the disk (`df`: 445.6e9
bytes). A seven-item selection with a folder reads 216 KB, as `du` does. Tests:
`subvolumes_of_one_disk_are_one_filesystem`, `root_level_counts_subvolumes_of_its_own_disk`,
`unreadable_folders_are_counted_as_left_out`, each shown able to fail.

---

## 2026-11-22 — Scripts ▸ in the context menu

Wolfgang runs scripts from Files' context menu and wanted
the same here before Astrolabe becomes his main file manager. He chose to share Files' folder,
`~/.local/share/nautilus/scripts`, so links placed there serve both apps, and to send output to the log.
*Which layer gave:* the principle, a little. P3 said scripted work stays in the console. Running a
finished script on a selection is a Files gesture like Compress, so P3 now lists it among the
recorded actions. Writing scripts and bulk work stay in the console.

The menu follows Files 51's layout, read from the menu definition inside `/usr/bin/nautilus`. Scripts ▸
closes the open section of the file menu, ends with Open Scripts Folder, and is absent from the
empty-space menu. A script gets what Files passes: the selected names as arguments, the column's
folder as working directory, and the newline-ended path and URI lists plus the current URI. Both of
his scripts read the path list first. Names are passed as Files passes them, a leading `-`
included. The run goes through the console's command path, so it is logged, streams its output
and can be stopped. Files gives the script no such record. It skips the folder's env overrides and
`mise exec`: a script must not pick up a project's toolchain or fail on its untrusted `mise.toml`.
The logged line writes the script as `~/'…'`, which `sh` expands (checked); the full path took a
whole line. Menu items carry paths as bytes, so a script whose name isn't valid UTF-8 reaches the
action and gets its refusal message.

An independent review found a bug that predates this change, which scripts made easy to hit. A
right-click on a row already inside a multi-selection didn't tell the app, so the action target
could still be an earlier right-click in another column. Repro on Broadway: select all seven
entries of `fx`, right-click the folder `sa` in the column to the left, close the menu, right-click
an entry of the set and run a probe script. Before the fix the script got `sa`'s path; after it,
the seven names. Trash, Copy and Compress read the same target, so Trash could have hit the wrong
folder. A right-click now always sends its target set. The template listing and the new script listing share one folder
walker, which takes a labelling rule: a template's stem, or an executable's full name.

Checked on Broadway with a probe script: one file, all seven entries of a folder, a sub-folder
submenu, a non-executable file left out, and Open Scripts Folder. The display server crashed once,
after the seven-entry run had finished, with an assertion in its own node decoding
(`decode_nodes: node != NULL`), as it does on other re-layouts. Tests: `scripts_are_the_executable_files`
and `scripts_get_what_files_passes`, each shown able to fail.

---

## 2026-11-22 — The sort button names the current order

With the file buttons gone the bar has room, so the sort button now shows the order beside its icon:
the key's short name (Name, Type, Modified, Created, Size) and an arrow, ↑ for ascending and ↓ for
descending. Before, the order was visible only by opening the menu. *Which layer gave:* the design.
P8's view section already holds options that act on everything below; showing an option's state on
its button is how the eye toggle already works. The face is updated in the same function that
applies a new order. Only the popover changes the order, so the face can't drift. Long keys get
short names (“Modified”, “Created”) because the button sits in the header bar. Its width changes with
the key and moves the eye toggle a little; a fixed width would leave a gap after the short keys.
Checked on Broadway: “Name ↑” at start, “Size ↓” after choosing Size, “Name ↓” after Z–A.

---

## 2026-11-22 — PDFs whose names hold `#`, `?` or `%` previewed as an icon

The paper “The Cognitive Domain of a Glider…” showed an enlarged icon in the preview column instead of
its first page. Its file name contains `#2`. The `poppler` crate (0.6.0, the latest release) builds the
`file://` URI for `poppler_document_new_from_file` by pasting the path in unescaped. poppler then read
`#2…` as a fragment and opened a file that doesn't exist, and the preview fell back to the icon. A
`?` cuts the path the same way, and `%xx` is decoded into another name. *Which layer gave:* the
design – it trusted the crate's path API. `render_pdf` now reads the bytes itself and passes them to
`new_from_data`; the buffer is declared before the document so it outlives it, because poppler
borrows it without copying. A preview reads the whole file into memory, capped by the existing
100 MB limit. The other routes were weighed and dropped. Calling poppler-glib's FFI directly with a
`gio::File` URI would need a second document type, because the crate's wrapper can't be built from a
raw pointer. `poppler-rs` 0.26 is a different binding on a newer glib than gtk4-rs 0.9. The test
`pdf_renders_whatever_its_name` renders a tiny inline PDF under five names. Before the fix it failed
for exactly the `#`, `?` and `%25` names.

---

## 2026-11-22 — The action bar loses its file buttons

Wolfgang doesn't use New Folder, Trash, Compress, Copy, Cut, Paste, or the Trash folder's Restore and
Empty Trash buttons; he acts through keys and the context menu. *Which layer gave:* the principle
(DESIGN P8). It put every action in the bar, each live when its target existed; the revised P8 keeps
the bar for what has no target in the content (navigation and undo history, the view options) and
leaves file actions to the gestures at the selection. Restore and Empty Trash stay reachable from
the Trash folder's context menu. The held-set label ("Copy 3") stays at the bar's end.

---

## 2026-11-22 — The preview's header stops floating; the column narrows to 1.5×

The blank PDF preview Wolfgang reported was an empty PDF, so nothing to fix there (two test windows
on his desktop and the logged layout had shown the page laid out correctly).

- **Metadata header above the content.** The panel floated over the content (95% opaque) with the
  text and icon inset by its measured height, a scheme built when the preview was the bottom pane.
  In a column it covered the top of a PDF page and image. It is now an ordinary header with the
  content below, so the inset measuring and its resize and realize hooks are gone.
- **Opening width 1.5× a column** (was 2×); double-click on its handle returns to it, and dragging
  can't make it narrower than one column.

---

## 2026-11-22 — First use: the preview column's reveal, the map's dimming, the sort toggle

Wolfgang's feedback on the installed build.

- **The preview column opened out of view.** `scroll_to_end` scrolled from an idle, which on Broadway
  runs after the new column is laid out (Broadway draws at once) but on Wayland can run before the
  frame that lays it out, since frames follow the display's clock. It now also scrolls after the
  next change to the scroll range, dropping that second pass after half a second if the range
  doesn't change. Directory columns go through the same function.
- **The map dimmed everything but the selection.** *Which layer gave:* the design. The dimming came
  from the multi-selection highlight, written when the map was the only place a set showed; with the
  map always visible it hid the folder it's meant to show. Selected cells are now lightened with an
  accent ring, and the others stay as they are.
- **The sort direction pair** shows the chosen half with an accent tint.

---

## 2026-11-22 — Sort keys and directions, a Files-style context menu, the preview as a column

Three requests from Wolfgang, design choices asked up front: the sort popover's layout (key radios
over a direction pair), thumbnails' default (on, `--no-thumbnails`), which extra Files items to build
(only New Document), and the preview column's width (twice a column, draggable).

**Sorting.** `SortMode` became a key (`SortKey`: name, type, modified, created, size) plus a
direction; each key starts in its natural direction. Date created reads `time::created`, which GIO
fills from the same `statx`; `/proc` returned it for 0 of 613 entries against 47 of 47 in a home
folder, so a missing birth time falls back to the modification time. `GtkStringSorter` has no sort
order, so a Z–A name or type sort compares through a `CustomSorter` with the arguments swapped,
forgoing GTK's precomputed keys (the earlier type-sort measurement put that at 2×: 26.8 against
13.2 ms on 5,135 entries); only the reversed string orders pay it. "Show thumbnails" left the
popover for a process-wide flag; `command_line` now adds the `.` start argument whenever no path is
given, so `astrolabe --no-thumbnails` still opens the current folder.

**The context menu** is a native `GtkPopoverMenu` over a `GMenu`, laid out from the menu definition
inside the installed Nautilus 51.1 (`nautilus-files-view-context-menus.ui`, read out of its
GResource): background — New Folder, New Document, Open in Console │ Paste, Paste as Link, Select
All │ Empty Trash │ extensions │ Properties; selection — open (Extract, Open With…, Open) │ drive │
Cut, Copy, Move to…, Copy to… │ Rename, Paste Into Folder, Compress, Move to Trash, Delete
Permanently, Restore │ extensions │ Properties. Left out: Move to…/Copy to…, Create Link, Paste as
Link, Open in New Window, Star, Scripts, Email, Set as Background, Run as a Program, drive items (the
rail has them). Our Open With stays a submenu of apps where Files opens a chooser dialog; Files'
"Open in Console" is named after GNOME's terminal app, so ours says "Open in Terminal" (it opens
`$TERMINAL`). New Document is hidden while the templates folder is empty, as in Files; Wolfgang's
`~/Templates` is empty today, so the item won't show until a template is added.

- **A popover parented to a list view never re-sizes.** The menu measured 198 px of content and got
  172, clipping Properties behind a scrollbar: GTK re-sizes a popover only when its parent calls
  `gtk_popover_present` from its allocation, which `GtkListView` doesn't. A tick callback
  re-presents it while open (then 198/198). The old hand-built menu had the same parent but a
  content size that didn't change after popup.

**The preview is a column again, the map stays.** *Which layer gave:* the principle (DESIGN P7).
It said the bottom pane shows what's in the selection, the map for a directory and the preview for a
file, swapping with the selection. Using it, the swap hid the map at the moment a selection makes
the map most useful, and the preview sat far from the row it described. The revised principle: in a
Miller browser the column right of a selection *is* its contents (children, or a file's preview, or
a set's summary), and the map is a persistent context that highlights the selection. The bottom pane
is map-only; the map's count·size overlay for a set is gone, since the seam and the preview column
both carry it. The preview's column reuses the column resize handle (now `wire_resize_handle`,
shared). Two attempts at revealing it failed first: an idle scroll queued before the preview
component had processed its `Show` (visibility then lived in the component), and
`GtkViewport::scroll_to` on the just-shown column, which scrolled to the start. The app now owns the
column's visibility, sets it synchronously, and the idle scroll-to-end lands.

**Independent review, and what it changed.** Picking a file in a shallower column left the map
framing the old deepest folder (the preview used to cover it), so `show_file` re-frames when the
framed folder isn't the file's. Trashing a whole multi-selection left its summary up, since the set
shrinking sends no selection change; after each command the app now drops vanished members and
collapses, shows the survivor, or re-summarises. The column-handle CSS was scoped to `.columns >
.column`, which the preview column isn't, so its handle had no width. The menu now leaves out what
the app refuses inside the Trash; Open With sniffs a file whose name gives no type; New Document
refuses non-UTF-8 names like the other actions; the re-present tick stops after half a second once
the menu is settled; and the preview's pages went back to automatic scrollbars, since their
`External` vertical policy existed only so the old bottom pane could collapse flat.

**Checked on Broadway** (headless, a throwaway hook rendering the window and popovers to PNG, input
injected over its websocket): the sort popover; the preview column for an image, a binary file and a
two-item summary; the map highlight and seam for a file and a set; hiding on a folder selection;
double-click-to-fit through the shared handle (140 → 182 px); both menus on files, folders and empty
space; New Document creating `Text File.txt` from a sandboxed templates folder and starting the
rename; Paste Into Folder copying a file; Select All; the map re-framing to `fx` with `alpha.md`
highlighted after picking it from a shallower column; trashing a two-file set closing the preview
and clearing the target. The sort orders have an ignored test
(`sort_orders`) that runs every key both ways on a display; it was shown to fail on a broken
expectation and on a removed creation-time fallback.

- **Broadway's limits here:** `gtk4-broadwayd` aborts on `!reused_node->consumed` whenever a column
  re-sorts or the map collapses (the build before these changes too), when a popover opens over the
  treemap, and on Select All in a long column; menus were checked on a build without the treemap.
  A drag that leaves the 5 px handle doesn't reach its gesture, so the preview column's drag-resize
  is unchecked; its double-click shares the column code checked above. Not checked: the undo of New
  Document, the Trash-folder menus, and anything on Wayland.
- **A sandboxing trap:** the test sandboxed `XDG_DATA_HOME` so trashing stayed out of the real Trash.
  Actions run through `mise exec`, which then saw no installed tools and began downloading Node
  (stopped with about 23 MB fetched). The harness now points mise at its real folders with `MISE_OFFLINE=1`.

---

## 2026-11-20 — Deleting the previewed file closes its preview

Wolfgang reported that deleting a PDF in Downloads left its preview open. Instrumented on Broadway:
trashing the selected file fired the selection model's `items-changed` (one removed) and left the
selection empty, with no `selection-changed`, so the column never told the app. `prune_missing`
only covers directories in `nav.path`, not a selected file.

- **Which layer gave (DESIGN P8, the design):** "the monitor reflects contents, not `nav.path`"
  gained a second exception, the selection. The column's coalesced re-apply pass (already run after
  every live change) now checks whether `desired` is gone from disk; if so it clears it and emits
  `Deselected`, the same path as clicking empty space. `path_vanished` moved to `util.rs` for this.
- **Checked:** with `a.txt` selected, trashing `b.txt` emitted nothing; trashing `a.txt` emitted
  the deselect and the bottom pane went back to the map.
- **Accepted cost:** undoing the trash brings the file back unselected.

---

## 2026-11-20 — Double-click-to-fit, second pass: the drag measured from the moved handle

The first fix (below) didn't hold on Wolfgang's machine (niri, scale 1.5, trackpad): each
double-click left the column a few pixels narrower. A debug log from his session showed it: in
Downloads (a 248-character name) the fit measured 1744 px and set 900 (the cap); about 35 ms later,
with no real movement, `drag-update` reported an offset of −660 px, the threshold passed, and the
width went back to the pointer: 240 → 218 → 204 → 188 over three double-clicks. When the fit moves
the handle out from under a still pointer, GTK reports the pointer against the handle's new
position, so the handle-relative offset is the whole jump. The headless test missed it because
injected Broadway events stop reaching the gesture once the pointer leaves the handle.

- **Now:** the threshold is measured in the column root's frame (its left edge stays put), and the
  press that fits disarms the drag until release, since the pane may scroll to show the widened
  column and move the root too.
- **The fit adds the column's chrome** (handle and rule, 6 px), so the widest name isn't still
  ellipsized by those pixels.
- **Ellipsis toggling removed:** a label's natural width is its full text while ellipsized
  (measured on Broadway, GTK 4.24.1: 127/150/174/1911/248 px with and without, in Downloads and its
  parents). The old comment's "naive measure fits far too narrow" was most likely this same
  snap-back, misread.

## 2026-11-20 — Double-click-to-fit: the fit was undone by the drag, and floored by the rename entry

Wolfgang reported that a double-click on a column divider made it jump out and back instead of
fitting. Two causes, both shown on Broadway with input injected over the Broadway websocket
protocol (a throwaway Python client) and logging in a throwaway build:

- **The drag undid the fit.** Every press starts the handle's `GestureDrag`. The fit runs on the
  second press; with a 1 px wobble before release, `drag-update` set the width back to the pointer
  (log: fit 140 → 246, then drag 246 → 150). Without the wobble only the fit ran. A drag now
  resizes only past `gtk-dnd-drag-threshold`; with the threshold lowered to 2 px for the test, a
  1 px move was ignored and 3 px and 5 px moves resized.
- **The fit had a floor of ~246 px.** Each row's name slot is a `GtkStack` of the label and the
  rename entry; a homogeneous stack counts the hidden entry's natural width, so a column holding
  only a short name fitted to 246 px. With `hhomogeneous` off it fits to 150 px.
- **Test limit:** injected events don't keep the implicit grab once the pointer leaves the 5 px
  handle (no release reaches the gesture, in the old code too), so a long drag couldn't be
  exercised headless; it runs the same code as before once past the threshold.

---

## 2026-11-20 — Light mode: follow the system's colour scheme

Wolfgang asked for a light mode that switches with the system. The app forced dark from its first
libadwaita commit, to keep text readable on panes styled for dark. The stylesheet had since moved
to named colours and `currentColor`, so dropping `ForceDark` was enough for the chrome;
`StyleManager`'s default scheme follows the settings portal live.

- **Fixed colours audited** (grep for hex and `rgba` in `src/`): GtkSourceView schemes (preview,
  console input and transcript), powerline markup (clock, separators, git state, runtime colours),
  Markdown quote and link tags. Each now has a light and a dark value in `theme.rs`. Light values
  are set by contrast against the powerline's ground as rendered in light (`#dbdbdc`): 4.5–5.6:1.
  A first set chosen against the window background (`#fafafb`) fell to 3.5:1 on that ground, so it
  was darkened. The separator stays faint in both. Python's yellow (1.3:1 on light) became Python's
  blue.
- **Left alone:** the search-match tag, the "Copied" toast and the treemap's labels set both
  foreground and background, so they read on either scheme; the treemap picks its ink by cell
  luminance already; the completion ghost (`#888a85`) is mid-grey on purpose.
- **Live switching:** source buffers and Markdown tags subscribe to `StyleManager`'s `dark`
  notification through `theme::follow`, which holds the object weakly and disconnects when it is
  finalised, since the console makes one buffer per command. The powerline re-composes its markup
  each second and only touches the label on change, so it picks up a switch within a second with no
  subscription.
- **Checked on Broadway** with a throwaway build that rendered the window to PNG, started light
  (`ADW_DEBUG_COLOR_SCHEME=prefer-light`), then flipped `StyleManager` to dark and back: chrome,
  columns, rail, powerline and the preview's highlighting all followed both ways. Not seen: the
  rendered-Markdown tags, the treemap and the console transcript in light, and a switch driven by
  the real desktop setting (the portal path).

---

## 2026-11-20 — Thumbnails and the properties dialog (merged branch)

Built in a worktree (each feature reviewed independently there), merged here.

- **Thumbnails, sources weighed:** tumbler isn't installed here (no `Thumbnailer1` service);
  gdk-pixbuf decodes PNG through glycin's out-of-process loaders (2.3 ms per image against 0.4 ms
  with GDK's own loader), so GDK decodes and writes and the tEXt keys are added by hand; running the
  `/usr/share/thumbnailers` entries *unsandboxed* was rejected — they parse untrusted files. They run
  in bubblewrap (read-only `/usr`, no network, `prlimit` 64 MiB / 30 s), and the output is read
  without following symlinks and decoded only as a ≤ 4096 px PNG. The cache lookup agreed with GIO's
  `thumbnail::path` on all 5,068 files tested.
- **Measured on Broadway, release, 5,000 JPEGs:** load 196–206 ms (baseline) / 207 (off) / 214 (on);
  p95 tick 16.3 / 16.4 / 16.2–16.3 ms; per-bind 30 → 41 µs. Two regressions found and fixed by
  measuring: a `fork` fallback (bare program name + cleared env) stalling binds to 86 ms, and load
  churn (+42 ms) from rows asking while the directory loaded — a 60 ms settle took it to +7 ms.
  Broadway caveat: with no browser attached, ticks measure main-thread stalls, not real frames.
- **The toggle isn't persisted**: nothing else in the app persists view settings yet; a settings
  file is a separate decision.
- **Properties' chmod undo restores absolute octal modes** per item (the brief's choice). A symbolic
  per-item inverse would leave unrelated bit changes made in between alone — offered to Wolfgang.
- **Which layer gave (P8, the design):** elevation was keyed only on the padlock
  (`access::can-write` of the written directory). chmod needs ownership instead, so `Reversible`
  gained attribute targets and one `elevate` that checks both at each run; the permanent delete,
  the one non-reversible action, keeps a plain write-dir check (`elevate_for_writes`).
- Wired at merge: Alt+Enter, and FileManager1's `ShowItemProperties`, open the dialog.
- Open gaps: a multi-item chmod that fails part-way isn't recorded (no undo for what it changed);
  completion is inferred from the disk rather than from `CommandDone`; elevation is covered by a
  unit test only (no real polkit prompt was raised).

## 2026-11-20 — Review of the system-integration merge

- **set-default / unset-default could leave Astrolabe pinned.** With no explicit folder default,
  set-default recorded nothing and unset-default kept Astrolabe. It now records the *explicit*
  default it replaces (read from the `[Default Applications]` sections, desktop-specific list
  first) or `none`, and unset removes the line for `none`. Both cases tested in a sandbox with a
  symlinked `mimeapps.list`. **Hypothesis falsified on the way:** I expected `xdg-mime default` to
  replace a Stow symlink (it writes `.new` then `mv`s); in the sandbox it wrote through and kept the
  link. So set-default edits the dotfiles repo's tracked `mimeapps.list` — where that change belongs.
- **install.sh can make Astrolabe the implicit default** where no explicit one exists (the
  user-level entry outranks `/usr/share`): docs corrected and install says so. Not the case here
  (explicit Nautilus line, checked).
- **FileManager1 follows the default while running** (an `AppInfoMonitor`), registering or
  releasing the name. Before, set-default with Astrolabe running broke Show in folder: the bus
  started a service-mode Astrolabe that couldn't take the app name and exited.
- **Per-window leaks now that the process outlives windows**: the powerline's 1 Hz tick held its
  label forever (now weak refs, stops itself); handlers on the process-wide volume monitor and
  display clipboard are disconnected in `App::shutdown`.
- A launch or D-Bus call with only non-local URIs opens home (a first launch used to exit without a
  window) / returns `InvalidArgs` instead of silent success.

## 2026-11-20 — Single instance, windows, FileManager1, set-default (merged branch)

Built in a worktree, merged here.

- **Not `RelmApp`**: it runs one root component built at startup (and would build a window even in
  D-Bus service mode). Each window is its own `App` controller, kept until GTK's `window-removed`
  — `destroy` never fires while the controller holds the window (probed). Closing a window shuts its
  `App` down; the column-leak tripwire reported every column freed.
- **Debug builds stay `NON_UNIQUE`** (`cfg(debug_assertions)`), the old footgun guard; release
  builds are unique with `HANDLES_OPEN`; `ASTROLABE_UNIQUE=1` overrides for testing. A bare launch
  passes `"."` so the hand-off opens the launching shell's directory. Arguments reach GApplication
  as raw bytes (gio-rs's `&str` API would mangle non-UTF-8 names).
- **FileManager1 is gated on GIO's view of the default**, checked at startup — Wolfgang's choice:
  until he switches, Show in folder stays with his current file manager. The `set-default` script
  installs a *user* service file, which outranks Nautilus's system one — tested on `dbus-daemon` in
  a private session; the real bus here is dbus-broker, untested.
- **Which layer gave (P2, the principle):** "location is a single source of truth" now reads per
  window, and shared state lives in files. Two windows saving favourites from their own in-memory
  lists would have lost each other's edits.
- Verified on a private D-Bus session with sandboxed XDG dirs and Broadway: hand-off by URI,
  relative path and bare launch; Ctrl+N/W/Q; open-on-file selecting a hidden file; all three
  FileManager1 methods, including activation of a stopped instance via the service file; both
  scripts end to end in a sandboxed HOME. `ShowItemProperties` selects the item until the properties
  dialog lands. Ejecting from one window: every window also leaves a mount on GIO's
  `mount-pre-unmount` signal (all windows share the process), so their open folders don't keep it
  busy — unverified on hardware, like the rest of the device code.

## 2026-11-20 — Clipboard and drag-and-drop with other apps (merged branch)

Built in a worktree, merged here. Copy/Cut publish one clipboard entry in four formats
(`x-special/gnome-copied-files`, Dolphin's `application/x-kde-cutselection`, plain paths, and a
`gdk::FileList` that GTK serialises to `text/uri-list`); Paste with nothing held reads another app's
clipboard and *mirrors* it into the held set, so it reuses `transfer` whole (overwrite dialog, undo,
release-on-move). Drags carry a `gdk::FileList`; drops accept nothing else, which closes the review's
"dropped text moves files" hole.

- **Which app a drag came from is invisible to a GTK4 drop target** (only formats and the negotiated
  action are), so Files' "move from file managers, copy from others" can't be copied. Stand-in: move
  on the same filesystem when the source allows a move, else copy; a browser offers only copy, so it
  is never moved from.
- **"Is the clipboard still ours?" compares content**, because `is_local()` stayed true on Broadway
  after the clipboard was cleared (measured in a probe).
- Esc releases our clipboard claim for a held copy as well as a cut, so the held set and the system
  clipboard never disagree.
- **Untested on Wayland**: Broadway's clipboard is per-process and it has no usable DnD, and there is
  no headless compositor here. Unit tests cover the encoders, parsers, non-local refusal and the
  drop rule; an ignored Broadway test round-trips the clipboard. Real cross-app paste and drag need a
  hands-on check.

## 2026-11-20 — Review of the feature commits: the Trash view was unsafe

An independent review of the shortcut/extract/trash/devices/progress commits found:

- **"In the Trash" tested the deepest column**, so selecting a trashed *folder* (which opens a
  column for it) made the app think you'd left the Trash: Delete re-trashed the item (libgio has no
  "already in Trash" guard), orphaning its origin record. Worse, selecting `files` itself from the
  `Trash` column made Delete offer `rm -rf ~/.local/share/Trash/files`. The checks now look at the
  *selection*: trash gestures delete permanently only when every selected item is a direct child of
  the Trash; anything else inside the Trash tree is refused for rename, cut, paste, new folder,
  trash and delete.
- **Permanent delete in the Trash left `.trashinfo` files behind** (`gio trash --empty` lists
  `files/`, so they'd stay forever). It now uses `gio remove trash:///<name>` — checked by hand that
  it removes both the item and its record.
- **`rm -rf` followed mounts** inside the deleted folder (an sshfs share inside `~/work` would be
  wiped remotely): now `--one-file-system`.
- Progress reopened the log every second (now once); the watcher walked every pasted tree before a
  same-filesystem `mv` had even finished (now it waits a second first, and backs off to 4× the walk
  time); Alt+↑ depended on whether a file or folder was selected (now the focused column's
  parent); Ctrl+L replaced a half-typed command; Ctrl+A ignored Caps Lock and one-item folders; F5
  only re-checked entry counts (now a forced re-read, scroll kept); '/' found the next match after
  the selection instead of the first; device-change bursts rebuilt the rail repeatedly (debounced
  400 ms).

## 2026-11-20 — A left click after a right-click opens the row

Right-click selects its row without opening it (so a folder doesn't descend under the menu). The
next left click on that row then looked like a click on an already-open selection, which for a file
starts the slow-click rename — so "right-click, dismiss, click to preview" renamed instead. The
column remembers a right-click-only selection until the user moves the selection, and a left click
on it opens it.

## 2026-11-20 — Progress for long copies and moves

The transfer stays a plain `cp -r -T` / `mv -T` command (P8), so progress is measured from the
outside: the sources' total size once, then the targets' size about once a second, walked off the
main thread (a tick is skipped while the previous walk runs). No bar for the first second, so quick
transfers show nothing. Considered: copying in-process with `g_file_copy` progress callbacks —
exact, but it would make the transfer stop being a command the log can show and teach. `rsync
--info=progress2` was the other option; it isn't installed everywhere and changes the command's
semantics (merging) — the very thing `-T` exists to prevent.

## 2026-11-20 — Devices in the favourites rail

GIO's volume monitor (backed by gvfs' udisks2 monitor here) supplies the list; a mount shows if it
has no volume (network), its drive is removable, or it sits under `/run/media`, `/media`, `/mnt` or
gvfs' FUSE tree — so internal partitions and `/` stay out, as in Files. Mount/eject call GIO
directly with a `GtkMountOperation` (passwords, "device busy"): they change what is reachable, not
what is stored, so per P3 they aren't recorded file actions; failures go to the log. Eject first
navigates out of the device, because an open column's directory monitor holds the filesystem busy.
App messages must be `Send`, so devices travel as keys (UUID / device node / root path) and are
re-resolved against the monitor. **Unverified on hardware**: no removable device was attached; the
listing was checked to be empty here, which is correct but proves little.

## 2026-11-20 — Trash view: Restore, Empty Trash, delete permanently inside the Trash

The Trash favourite already led to `$XDG_DATA_HOME/Trash/files`, a plain folder of trashed items
with no way back. Inside it, Restore runs `gio trash --restore <trash:/// uri>` per item (the
origin comes from the item's `.trashinfo`, percent-decoded), recorded and undoable (undo re-trashes
from the restored path). Trashing from the Trash makes no sense, so there the trash gestures become
a confirmed permanent delete. Considered and set aside: browsing `trash:///` itself, which would
cover every drive's trash but needs non-path locations in `NavState` (P2 is path-based throughout).
An end-to-end test trashes a scratch file, restores it through the real command and undoes it.

## 2026-11-20 — Extract Here

Mirror of Compress: `mkdir dest && bsdtar -x -f archive -C dest`, recorded and reversible (undo
trashes the folder). Always into a fresh folder named after the archive, instead of Nautilus'
"single top-level item goes straight in" heuristic — one predictable rule, and a tarbomb can't
scatter files into the current folder. A test builds a zip with a quote in a member name and a space
in the archive name and extracts it through the real command string.

## 2026-11-20 — Standard keyboard shortcuts; '/' find

GNOME Files' keys where they exist (Ctrl+C/X/V, F2, Delete, Shift+Delete, Ctrl+A, Ctrl+Shift+N,
Alt+←/→/↑, Alt+Home, Ctrl+L, Ctrl+H, F5/Ctrl+R). Two tables: browser keys only while focus is in the
columns (so Ctrl+C in the console still copies text), window keys anywhere (none of them is a text
editing key).

- **Type-ahead is '/'**, Wolfgang's choice: `hjkl` already move, so direct typing would be
  ambiguous. A prefix match wins over a substring match; ↓/Ctrl+G steps on and wraps.
- **Ctrl+L focuses the console with `cd `** instead of adding a separate location entry: the console
  already is the location bar, with path completion (P4: one working directory, app-owned).
- **Shift+Delete** is the one action that isn't reversible, so it asks first; it still runs as a
  recorded `rm -rf` (P3) and elevates like any action.

## 2026-11-19 — Follow-up review of the action fixes; column/preview branch merged

An independent review of the action-fix commit found that the new promise still had holes. Fixed:

- **Replace on undo/redo overwrote in place** (the trash step existed only for a forward Replace).
  Redo of a copy after you'd re-created the target merged into it — the original bug, by another
  door. Undo and redo now **refuse** on a collision and name the path in the way, with no Replace
  option. Prepending a trash step to inverses was the alternative; refused because a dialog offering
  to overwrite *while you undo a mistake* is the worst-timed question the app could ask. The entry
  ids that kept confirmation dialogs honest went with the dialogs.
- **Same-named sources overwrote each other** (`/a/README.md` + `/b/README.md` → one target, the
  second `mv -T` destroying the first): refused now. Targets of transfers still running count as
  taken, so two quick Ctrl+V's no longer pick the same "(copy)" name.
- **A failed Replace left the original in the Trash with no undo entry** (the action commits only on
  success): a restore-only entry is pushed instead, with a note.
- **An unresolvable undo pinned the stack** (re-pushed forever after the Trash was emptied). Missing
  items are skipped with a note; an entry with nothing left is dropped.
- **Stop killed only `sh`**; `a && b` and pipelines kept running and holding the pipe. Commands now
  start in their own process group and Stop sends SIGTERM to the group — a test runs
  `sleep 30 | cat`, stops it, and asserts the group is gone; it fails when only the shell is
  signalled. Elevated runs get no Stop (root's processes are out of reach).
- Case-only renames on case-insensitive filesystems (same inode) are allowed; actions refuse
  non-UTF-8 names with a pointer to the console (command strings are built with
  `to_string_lossy`, which would act on a mangled path); the dialog text says Replace trashes.

**Column/preview branch merged** (the `C*` review share, done in a worktree):

- **Every closed column leaked** its directory model (still enumerating and monitoring), list view
  and rows — closures captured the widgets that own them. Captures are weak and `shutdown` detaches
  everything; a debug-only check warns if a model outlives its column by a second.
- **The stale-check re-enumerated forever** in a busy or big folder: it compared counts mid-load and
  reacted to plain `CHANGED` events (an appended log meant a `read_dir` every 250 ms). Only
  add/delete/move events count, it waits for the load, and counts off-thread.
- **Rename and right-click**: an untouched entry no longer renames " foo" to "foo"; the slow-click
  timer can't fire mid-drag or on a row you arrowed to; recycled rows can't carry an open entry;
  right-click outside a multi-selection selects the clicked row (it acted on one row while three were
  highlighted); Ctrl-clicking away the only selection sticks.
- **Preview**: images decode off the main thread (a 5K PNG blocked 132 ms; the message now takes
  ~55 µs), stale renders are dropped by one counter, grep jumps in Markdown/JSON show raw text so the
  line matches, JSON keeps key order and big integers, large non-ASCII files no longer fall back to
  an icon when the 256 KiB cut splits a character, loose Markdown lists keep the bullet on the line.
- **Header and sort**: the header tally sits below the sort model (the second load batch of /usr/lib
  recounted all 5135 entries); the sorter is key-based (type sort 26.8 → 13.2 ms on 5135 entries).
- Favourites are escaped and written atomically (through a Stow symlink), an emptied rail stays empty,
  Trash follows `XDG_DATA_HOME`; "Open Terminal Here" uses `$TERMINAL` / `xdg-terminal-exec` and
  reaps the child (it left a zombie per launch).
- The column hands its listing's file size to the app, so selecting a file no longer stats it.

## 2026-11-19 — Review fixes: console input, results, powerline, treemap (merged branch)

The `T*` share of the review, done in a worktree and merged here.

- **Shell-shaped input is read the way `sh` reads words**, in completion, env folding and `cd`;
  anything not modelled runs in `sh` as typed instead of being guessed. Before: `cd build && make`
  navigated to a folder named "build && make"; `export A=1 && make` stored `A="1 && make"`;
  completions went in unquoted (`rm my file.txt` hit two other names); an NBSP pasted into the input
  panicked the completer; and a typed character landing on ghost text was deleted with it (the
  ghost's start mark had left gravity — reproduced in a TextBuffer test).
- **Treemap sizing follows `du -x`**: allocated blocks at every level (files at the framed level
  used apparent size, so a sparse VM image read 2 GB as a cell and 64 GB framed), one filesystem,
  hard links once. On btrfs that leaves `/home` out of `/`; in exchange `/.snapshots` isn't counted
  as copies. The cache checks inode + mtime and is invalidated for written directories.
- **The 13 s settle for 2,000 subfolders was the main loop, not the disk** (`du` takes 0.4 s): each
  child came back one at a time and re-rendered the whole layer. One worker plus 100 ms batches:
  settle 12.7–13.3 s → 0.53–0.57 s; main-thread refine 539–569 ms → 4.5 ms; /usr/lib settle
  4.9–7.5 s → 1.24 s. The framed directory is read off-thread (20k files: 47–52 ms blocked → 6.5 ms).
- **Powerline** work is tied to location changes and commands: debounced 150 ms, stale answers
  dropped, `git --no-optional-locks` (it used to take `index.lock`, which can fail a concurrent
  `git commit` — real with several agents in one repo), `.git` files (worktrees) followed, versions
  per project directory.
- **Results** parse piped `rg`/`grep -r` output (`path:text`, no line numbers), which became bogus
  paths. **ANSI stripping** is a streaming state machine (an OSC ended by `ESC \` swallowed the rest
  of the output); `\r` redraws keep the line's last state. UTF-8 split across reads is carried over.
- **Merge notes.** The streamed output now keeps one `AnsiStripper` and `Utf8Carry` per run (my
  `take_utf8` is gone; it lost the carry when a chunk also held an invalid byte). The output cap
  snaps to a newline only within an eighth of the cap — a reviewer showed one long line just over
  the cap could empty the block, marker included. `CommandDone` carries the run's directory, so the
  map invalidates where a typed command ran.

## 2026-11-19 — Review fixes: actions, command runs, selection (app.rs, actions.rs, console.rs)

The `app.rs`/`actions.rs` share of the review (`A*`, `T4–T10` in the review notes). What changed:

- **Rename refuses instead of clobbering.** It used to run `mv -- old new` unchecked: an existing
  file was overwritten, and a name matching an existing folder moved the file *into* it (whose undo
  then renamed the whole folder). Names with `/`, `.`/`..` are now refused, and a taken name too —
  Files does the same, and asking "Replace?" on a rename is a trap nobody wants. `mv -T` everywhere.
- **One "select a file" path** (`show_file`) for column clicks, search results and map clicks. A
  map click used to highlight the file without making it the action target, so Ctrl+Backspace
  trashed the *previous* selection.
- **Which layer gave (P8, the design):** "never overwrite silently" held as a principle, but the
  design honoured it only at the dialog — Replace still destroyed the original. P8 now says Replace
  goes through the trash, so the principle covers the one case undo couldn't reach.
- **Copy/move is one planner** (`plan_transfer`), shared by paste and drop. Replace on a conflict
  now trashes the existing item first (a folder is swapped whole; `cp -r` used to merge into it,
  and undo then trashed the user's pre-existing files). A copy pasted into its own folder becomes
  "name (copy)" (it used to raise a false conflict, then fail with "same file").
- **Trash undo restores exactly what that action trashed.** The old inverse was a shell `while`
  loop over `gio trash --list`: its exit status was the last iteration's (a successful restore
  reported failure), it restored every same-named entry, and under `pkexec` it silently did
  nothing. Now the trash URIs that predate the action are snapshotted, and undo resolves the new
  entry to a `gio trash --restore <uri>` command — still a recorded command (P8). Verified by a
  test that trashes two same-named files within one second.
- **Each command run has an id** carrying its output block, its search query/base and its
  clipboard release. Before, output streamed into whichever transcript was current, concurrent
  searches swapped queries, and a global "clear the clipboard on success" flag fired on any
  command's success. Output is capped (256 KiB kept) and redrawn at most every 80 ms; `yes` used to
  freeze the app with a `set_text` of the whole buffer per 4 KiB chunk. Running commands get a stop
  button (`force_exit`).
- **Searches read stdout and stderr concurrently**; `find /` with >64 KiB of "Permission denied"
  used to deadlock with the spinner stuck. Hits are shown even when some paths errored.
- Smaller: `env -u` options now precede assignments (GNU `env` stops option parsing at the first
  `NAME=VALUE`, so mixing them ran `-u` as the command); a spawn failure puts a popped undo entry
  back; `cd` to a non-directory is refused; the start argument may be a file or non-UTF-8 (it
  panicked); hover can't address a popped column (a crash); the powerline isn't rebuilt (nor git
  re-probed) when arrowing through files; arrowing through sibling folders replaces the Back entry
  instead of stacking one per folder (history capped at 500); popovers are unparented on close.

## 2026-11-19 — Scope moves to a Files replacement; the VTE terminal is removed

**Which layer gave: the principle.** The north star said "an explorer, not a file manager", with
heavy file-ops delegated to the terminal, and P3 flagged the line as an open question to revisit
deliberately. After a system re-install Wolfgang wants Astrolabe to replace GNOME Files day to day.
The three options weighed were integration-only (default folder handler, nothing else), day-to-day
replacement, and full Nautilus parity (tabs, batch rename, templates, network browsing). He chose
the middle one. What keeps it the same tool: every new gesture is still an *action in a place*,
run as a recorded, reversible command (P3, P8) — so the north star is revised, not abandoned.
Bulk and scripted work stays in the console or a real terminal.

**The `terminal` feature (embedded VTE, `terminal.rs`, `ghostty.rs`) is removed.** The console
replaced it in Phase 5; neither CI nor the release built it; `vte4` isn't installed on the
re-installed machine, so it couldn't be kept compiling; and its 49 `cfg` sites in `app.rs` would
have taxed every Phase-7 feature. `ghostty.rs` went with it (only the VTE pane read the Ghostty
config — the README's claim that it also styled `syntax` was wrong). git keeps both if a
Ghostty-backed terminal pane is ever wanted.

**Review.** Three independent read-only reviews found ~60 issues — several destructive (rename
clobbers silently; a map click leaves trash targeting the previous selection; dropping *text* from
another app moves the files it names; Replace on a directory copy merges, then undo trashes the
pre-existing files) and some hangs (a search with >64 KiB of stderr deadlocks; `yes` freezes the
app). They are being fixed as Phase 7's first step.


## 2026-07-07 — Columns didn't live-update for synced files (Syncthing's atomic writes)

**Experience.** Files syncing into a Syncthing folder didn't
appear in the open column until you switched away and back. Not "sometimes" — *reliably* invisible.

**Diagnosis (empirical).** Ruled out the usual suspects first: the directory is local btrfs (not a
network mount), inotify limits are nowhere near exhausted, astrolabe holds a correct watch on the
directory with `IN_CREATE`/`IN_MOVED_TO` in its mask, and `gio monitor` (same `GFileMonitor` backend)
caught *all 30 000* files of a fast local burst — no overflow, no drops. So the filesystem and the
event layer were fine. The discriminator was **how the writer writes.** Syncthing never writes a file
in place: it writes `.syncthing.<name>.tmp`, then **renames** it onto the final name. Reproduced
headlessly against the real GTK 4.22 stack, the difference was stark: a plain create (`touch`)
appears live; a **create-then-rename in the same monitor cycle** is *dropped entirely* —
`GtkDirectoryList`'s raw model never even changes. Insert a delay between create and rename and it
appears again. So `GtkDirectoryList` coalesces the create with the rename and loses the file. The
tiny DEVONthink JSONs (≈600–800 B, written instantly) hit the fast path every time.

**Which layer gave: a principle was wrong, not just under-applied.** DESIGN.md called the browser
"monitor-backed, so mutations reflect themselves," and treated the reconcile as a *belt-and-suspenders
exception* for the **rare** dropped event, fired only **after astrolabe's own actions**. Both halves
were too optimistic. `GtkDirectoryList`'s built-in monitor is **necessary but not sufficient** (the
CLAUDE.md invariant, again — "live updates for free" was assumed to come *with* the widget, but the
widget doesn't actually deliver it for atomic writes); and the misses aren't rare — they're the
*normal* behaviour of every tool that writes atomically (sync clients, `rsync`, most editors), and
those writes come from *outside* astrolabe, where nothing was firing the reconcile.

**Experiment.** Keep the built-in monitor as the fast path, but stop trusting it to be complete. Give
each column its **own** `gio::FileMonitor` whose only job is to *trigger* the existing
`ReconcileIfStale` on any change — its on-disk-vs-model count check then re-enumerates whatever the
built-in monitor coalesced away. The reconcile logic already existed and was already correct
(deferred, count-based, scroll-preserving); it was just gated behind `console` and only wired to
astrolabe's own mutations. Un-gated it (live updates must hold in *every* build) and added the
external trigger. Verified the fixed logic headlessly on the real stack: the Syncthing-pattern file
now surfaces live. No new deps; ~one monitor per open column (glib shares the underlying inotify
watch with the built-in one).

Cut **v0.2.1** — the first release since v0.2.0. It carries the treemap's **empty-folder honesty
fix**: a directory of only empty subfolders / zero-byte files now renders equal-area, pale-washed,
hatched placeholder cells (with luminance-picked dark label ink so the names stay readable) instead
of a misleading "Empty". A patch bump — one self-contained map-view improvement, no API or layout
change elsewhere. Same pipeline as before: annotated `vX.Y.Z` tag → `release.yml` builds the full
`console,syntax,treemap,pdf` feature set in an Arch container and publishes the tarball.

---

## 2026-07-06 — The map stops lying about "empty" folders-of-folders

**Experience.** Entering a directory that contains only empty subdirectories, the map pane read
**"Empty"** — false: it holds folders, they just carry no bytes. `build_children` drops every
zero-size entry, so such a directory yields an empty node list and trips the same
`nodes.is_empty()` branch as a genuinely empty one.

**Which layer gave: a principle sharpened.** This isn't a stray bug; it's P7's "insight must be
true" not carried far enough. The faculty's whole job is to not *lie about size* — and "Empty" is a
lie of the same kind ("no size" reported as "no contents"). So DESIGN.md P7 gains a corollary —
**"No size is not no contents"**: where the size view can't speak, the map must still show *what's
there*, not assert there's nothing.

**Design — options weighed** (the user opened the fork):
- *Reword "Empty" → "No files".* More honest, but still a passive shrug that shows no structure and
  can't tell a truly-empty folder from a folder-of-empties. Rejected — leaves the value on the table.
- *List the child names as text.* Redundant: the Miller columns already list the names to the left;
  re-listing them abandons what the map uniquely offers (the spatial view). Rejected.
- *Equal-area fallback (chosen).* When a level sums to zero size, lay the children out as **equal
  cells** — the map's own visual language — so it shows the structure it can't weight. Reuses the
  squarified layout and cell drawing; naturally covers empty subfolders, zero-byte files, and the
  mix. The literal **"Empty folder"** text is kept for the one true case: no entries at all.

**Making "equal" read as "no size", not "same size".** Equal cells could misread as "these are all
the same size", so empties are drawn with a distinct convention (the user's steer): a **pale wash**
of the cell's hue — distinctly lighter than any sized cell — plus **subtle 45° hatching**, echoing
the blank-swatch diagonal in vector editors. A zero size unambiguously marks an empty cell (a sized
map never contains one), so no new node field was needed; the zoom-texture path washes the same way
so a zoom into an all-empty dir doesn't colour-pop on settle.

**Verified** on a fixture of only-empty subdirs: header reads "· 0 B", the five children tile the
pane as equal pale-hatched cells, each named + drillable (a nested-empty child even reads
"0 B · 1 folder"). Unit tests cover the equal-area layout and that a truly-empty level still yields
no cells.

*Follow-up (same day):* the wash was too light for the cells' near-white label text — every wash
channel is ≥ 0.62, so name/size washed out and turned illegible. Kept the pale look (it *is* the
"empty" signal) and instead picked the **label ink by the cell's luminance**: dark grey on the pale
wash, flipping back to light if a dimmed multi-selection ever darkens it. So contrast is correct in
every cell state without darkening the empty look.

---

## 2026-07-06 — Fix the release workflow's stale asset list

The v0.2.0 tag push built fine but **failed at "Package tarball"**: `release.yml` `cp`'d
`dist/dev.wopperer.Astrolabe.svg` (+ its `.LICENSE`), which the icon rework had replaced with the
`.png` master and the two `-symbolic` SVGs — v0.2.0 was the first release since that rename, so the
first to hit the stale list. Fixed by globbing `dist/dev.wopperer.Astrolabe*` (the whole branded
asset set), so a future icon rename can't silently break the release the same way. Re-pointed the
(never-published) v0.2.0 tag at the fix and re-pushed.

---

## 2026-07-06 — Release v0.2.0

A **minor** bump, not a patch (0.1.4): the 27 commits since v0.1.3 are a real step, so 0.2 marks the
scope. It's also the **first release as Astrolabe** — v0.1.3's tag still said "Space Explorer", renamed
just after. (A `release: 0.1.4` commit landed on `main` first, then this superseded it once we sized
the jump right; no 0.1.4 tag was ever pushed, so no 0.1.4 release exists.) Highlights: the
space-explorer→Astrolabe rename; the app **icon** + monochrome symbolic mark; **spring-loaded
folders**; four-way **sort** switch; **content-type file icons**; **Quick Look** (Space);
`locate`/`plocate` index search; preview-pane collapse/PDF/doc fixes; and the treemap's
**progressive, accurate `du` sizing** (walk fully, refine under a badge, LRU-bounded cache) plus the
delete-**prune** hardening (ENOENT-only, self-diagnosing).

---

## 2026-07-06 — Document the reinstall-after-change step and the release process

Two process gaps closed after a "will the app I launch from DMS be the new version?" question exposed
them. (1) `~/.local/bin/astrolabe` is a *copy* from a release build, so `git commit`, `cargo build`,
and `mise run run` never touch what the launcher (app menu, DMS, `.desktop`) actually runs — you must
re-run `mise run install` after a change. Nothing said so; the README install section now does. (2)
The release process — bump `Cargo.toml`, commit `release: X.Y.Z`, annotated `vX.Y.Z` tag, push the tag
→ `release.yml` builds in an Arch container and publishes the tarball — lived only as a one-line
comment in the workflow; the README now has a "Cutting a release" section. We *do* already tag
(annotated `v0.1.0`–`v0.1.3`), but the version had drifted 27 commits behind — caught up next.

---

## 2026-07-06 — Delete/prune: symlink-aware vanish check + self-diagnosing log

Hardening for the still-unreproduced "deleting a directory under a hidden path made **all** columns
disappear, and neither breadcrumbs nor favourites brought them back" report. `prune_missing` decides
how far to collapse the column stack by finding the first `nav.path` member that no longer exists —
and it used `Path::exists()`, which **follows symlinks** and returns `false` on *any* stat error
(EACCES, EIO, ELOOP), not just ENOENT. Either could make a *shallow* ancestor read as "gone" and
collapse the whole path to root — exactly the reported symptom.

Fix: a `path_vanished` helper using `symlink_metadata` (lstat) that treats a member as gone **only on
`NotFound`** — a present entry (including a dangling symlink whose target was deleted) counts as
existing, and a transient permission/IO failure is treated as "still there" rather than a reason to
nuke the stack. The same check now guards the selection retain.

Because I still can't reproduce the original, I added the **self-diagnosis** the report needs: when
`prune_missing` collapses, it logs which member vanished, the depth, and the lstat error `kind`. An
ordinary sub-tree prune logs at `debug`; a collapse to the **root** (a shallow member reported gone —
the pathological case) logs at `warn` with the full path, so it's captured at the default log level
if it recurs. Verified live: trashing a mid-path dir logs
`prune_missing collapsing a vanished subtree … reason=Some(NotFound)` and collapses to the parent, as
expected.

---

## 2026-07-06 — Treemap cache: LRU bound (the deferred memory cost, collected)

The progressive-walk entry below flagged one deferred cost: with the time budget gone, framing a
huge tree (worst case `/`) walks the whole disk and caches **every** descendant directory into a
session-lifetime map that's never evicted. Collected now — the cache is an **`lru::LruCache`** capped
at `SIZE_CACHE_CAP` (2^18 ≈ 260k directories, a few tens of MB). Past that, the least-recently-used
directory is evicted; both a render (`build_children`, which now takes `&mut` to refresh recency on a
hit) and a completed walk keep the directories around where you're navigating hot. Eviction only ever
costs a **re-walk on revisit** — never correctness. Chose the `lru` crate (optional, gated on the
`treemap` feature) over a hand-rolled bound: it's the honest access-ordered LRU, ~200 lines, and
clearer than an intrusive-list roll-your-own.

**The precondition that made it safe.** A bounded cache is only sound if the *live render* never
depends on a cache entry surviving — otherwise LRU eviction during a walk could drop a just-sized
cell. So the refine loop no longer rebuilds each frame from the cache; it **maintains the node list
incrementally**, appending each finished child (with the size the walk already returned) to a `Vec`
it owns and re-rendering from that. The cache is now purely a cross-visit optimisation. This also
retired the per-refine `build_children` — which re-ran `read_dir(dir)` and re-`stat`ed every file
child on *every* child completion (an O(N·M) churn the review had flagged) — and drops `fill_counts`
to only the newly-landed child instead of re-counting the whole level each time.

Verified live (Broadway): home still refines to an exact 202.8 GB, `/` to 223.7 GB, no regression;
the map, seam header, and badge all render from the incremental list. (A false alarm along the way:
the map "disappeared" until I noticed the running binary was a stale `cargo build` with **default**
features — no `treemap`, no `console` — not a regression; rebuilding with the features restored it.)

---

## 2026-07-06 — Treemap sizes: the time budget lied; walk fully, refine progressively

**Symptom (from testing):** the home directory previewed at **29.5 GB** as a cell but showed
**159 GB** when opened — the same directory, two wildly different sizes. Neither was right.

**Root cause.** `du` sizing was **time-budgeted**: `WALK_BUDGET` (2500 ms) split fairly across the
framed dir's children, clamped 120–700 ms each, and `walk_sizes` returned a *partial* total when the
deadline cut it short. So the figure depended on how much of the budget reached a subtree — which
changes with zoom. Home as a cell got one ~700 ms slice → the walk only reached ~29.5 GB; home
framed spread 2500 ms across its ~20 children → reached ~159 GB. I confirmed empirically that even
`~/.local/share` alone (33.75 GB) needs 739 ms just to walk warm, so it can *never* finish inside a
700 ms slice — large subtrees were always undercounted. (After the fix, home walks in full to
**200.8 GB** — the old "opened" 159 GB was itself a truncation.)

**Which layer gave.** This is a P7 (insight faculty) call between two goods: **responsiveness** (the
budget existed so framing `/` doesn't hang on "Computing…") and **accuracy**. The *design* gave —
the hard time budget is gone — because the *principle* underneath it was wrong-headed: a disk-usage
map's whole job is to tell the truth about size, so an area that lies is worse than one that's slow.
DESIGN P7 now states this explicitly ("insight must be true"). Responsiveness is bought back a
different way: **progressive refinement** instead of truncation.

**The design now.** `walk_sizes` walks **all the way down** (no deadline) and takes a cheap
`cancelled: &dyn Fn() -> bool` instead. `show_computing` renders the already-cached children
immediately, overlays a **"Computing…" badge** on top of the (still-refining) map, then walks each
missing child in its own `gio::spawn_blocking`, `await`s it, and **re-renders between children** —
so cells pop to their true size and the header total climbs (marked `~`) until the last child lands,
at which point it's exact and the badge clears. Every fully-walked subtree is cached, so a directory
now reads the **same** size as a cell and framed, and drilling in is instant.

**Robustness for the unbounded walk.** Because a walk can now run for a long time, it must abandon
promptly when superseded. `generation` moved from `Rc<Cell<u64>>` to `Arc<AtomicU64>` so the worker
thread can see a bump; the walk checks it per directory entry and bails (leaving completed
sub-subtrees cached), and the refine loop stops between children. Navigating away mid-walk cancels
it rather than pinning a thread to completion.

**Rendering.** The old whole-pane "Computing…" *message* (which replaced the cells) is gone; the
badge is drawn over the cells like the hover highlight — outside the cached base layer, so toggling
it needn't rebuild the cell layer. `build_children` now returns `(nodes, missing)` instead of
`Result` so the caller can render the partial cells *and* know what's left to walk. The "Empty"
placeholder moved to the caller too, suppressed while computing (an empty-looking map mid-walk would
misread). Verified live on Broadway: badge shows, map refines child-by-child, header climbs from
`~3.0 GB` to an exact `200.8 GB`, badge clears.

**Post-review hardening** (independent multi-agent review of the above). Three real bugs the first
cut missed, now fixed:
- *Wrong-directory header while collapsed.* `frame_label` (the collapsed-map nav path) didn't
  supersede an in-flight walk, so a walk started while expanded kept overwriting the seam header with
  the *old* dir's name for the whole (now unbounded) walk. Fix: `frame_label` bumps the generation
  (and clears the badge) when it frames a *different* dir — collapsing on the *same* dir leaves the
  walk running, so re-expanding doesn't restart it.
- *Stuck badge on worker failure.* A `gio::spawn_blocking` join failure returned `done=false` with
  the generation unchanged, so the loop's `!done` early-return left the badge on and `sizing` set —
  and `show`'s re-entrancy guard then refused to ever re-walk that dir. Fix: split the check —
  superseded (generation moved) leaves state for the new owner; not-superseded-but-not-done means our
  own walk failed, so clear the badge and `sizing` to keep the dir re-walkable.
- *"~0 B" flash.* A refine step whose running total was still 0 showed "~0 B"; unified all three
  running-total header sites behind `write_running_header` (shows "…" for an approximate zero).

Also from review: deleted the vestigial `partial`/`overlay` path (each walked child lands in `sizes`
*before* the rebuild's lookup, so the overlay fallback was dead — `build_children` lost its `overlay`
parameter); renamed the `Treemap` field `computing` → `sizing` to stop it colliding with the widget's
`computing` badge flag; and folded the badge and the selection-overlay pill into one `draw_pill`
(+ an `Anchor`), which also added a too-small-pane guard so the badge can't overflow.

**Known cost, deferred (flagged to the user).** Removing the budget means framing a huge tree — worst
case `/` — walks the whole disk and caches *every* descendant directory into the session-lifetime
`sizes` map (never evicted). On this machine `/` settles in a few seconds warm (223.7 GB) and doesn't
crash, but on a cold cache or a much larger disk it would run longer and hold more. This is the
accepted face of "insight must be true"; if the memory/`/` case bites, the fix is to bound the
*cache* (LRU), not to reinstate a size-truncating budget.

---

## 2026-07-05 — Post-review hardening: doc layout self-corrects from show_texture

The independent review of the preview-fixes commit confirmed one altitude finding and two
cleanups (and refuted three plausible-sounding regressions — the icon-in-short-pane and two
pinch-anchor claims all turned out to be pre-existing or geometrically impossible, which is
exactly what the verify pass is for).

**The altitude finding (the one that mattered):** the first-PDF fix hardened the *heal* (the
page-size notify now defers its relayout) but left the *source* untouched — `show_texture`
still laid a doc out synchronously against a possibly-unallocated scroller (width 0 → 1px),
so correctness hinged on exactly one notify firing. Now `show_texture` self-corrects: after
the stack switch it schedules the same deferred relayout, which runs after the allocation the
switch queued — idempotent when the width was already right, and no longer dependent on a
single external signal.

**The cleanups, folded into the same change:** the deferred relayout is now one shared
`defer_doc_layout` (was about to become a fourth hand-rolled clone-then-idle block), and it
coalesces bursts with the `pending`-flag idiom from column.rs — a pane-resize drag fires one
page-size notify per allocation, and previously each queued its own idle. The zoom envelope
got names (`DOC_ZOOM_MIN`/`ZOOM_MAX` beside `DOC_WIDTH_FRAC`) instead of bare literals in the
gesture handler. Bundling the image page's five parallel handles (`picture`, scroller, zoom,
aspect, pending flag) into a clonable `ImagePage` struct fell out of the signature pressure —
`show_texture` had hit eight parameters — and shrank the PDF completion closure's captures to
two.

---

## 2026-07-05 — Preview: first-PDF 1px layout, doc zoom-out, centred icon

Three fixes from one feedback round, all in `preview.rs`.

**First click on a PDF shows no preview — likely root cause found (deterministic).** The
2026-07-04 investigation hardened the selection-echo path but couldn't confirm the cause.
Re-reading the *PDF-specific* pipeline turned up a hole the selection theory missed: when the
session's **first** preview is a PDF, the image page has never been allocated, so the render
completion's `layout_picture` reads `scroll.width() == 0` and sizes the page to **1×1 px** — a
blank pane that reads as "no preview". The intended heal (the image scroller's `page-size`
notify, fired by that first allocation) called `layout_picture` **synchronously inside the
allocation pass**, where the resulting `queue_resize` can be dropped by GTK — the neighbouring
text-page handler already defers to idle for exactly this re-entrancy. This explains the
symptom's shape precisely: PDF-only (images use content-fit with no size request, so width 0 is
harmless), first-click-only (any later preview finds the scroller allocated), and intermittent
(depends on whether the mid-allocation resize survives). Fix: defer that relayout to idle, like
its text-page sibling. Honest status: strongly implicated by mechanism, but the intermittent
repro means it still wants a hands-on confirmation (`RUST_LOG=astrolabe=debug` traces remain in
place if it recurs).

**PDFs couldn't zoom out.** The pinch clamp was `1.0..8.0` for everything — right for an image
(base 1.0 = already fits the viewport; shrinking further is useless letterboxing) but wrong for
a doc, whose base is the 75%-width column and which usefully shrinks to an overview. The
minimum is now mode-dependent: 0.25 for docs, 1.0 for images. `layout_picture` already handled
sub-1 doc zooms (it just scales the width fraction), so no layout change was needed.

**Generic-file icon: centred and bigger.** Was 64 px, top-aligned under the panel with a fixed
32 px margin — read as jammed into the corner. Now 96 px and vertically **centred in the space
below the floating panel**: with `valign: Center`, GTK centres the widget-*plus-margins* box, so
keeping `apply_content_inset`'s panel-height top margin shifts the centring region down by
exactly the panel — no new geometry code, the existing inset does the job.

---

## 2026-07-05 — install.sh clears the legacy scalable colour SVG

The new app icon didn't show up in the shell after the icon commits — the installed copy
in `~/.local` simply predated them, but re-running `dist/install.sh` wasn't enough on its
own: the *old* install had put a full-colour SVG at `scalable/apps/$APP_ID.svg`, and the
new installer never touches that path (scalable/ now carries only the symbolic mark), so
the stale telescope kept shadowing the fresh sized PNGs in icon lookup. `uninstall.sh`
already knew about this legacy file; `install.sh` now removes it too, so upgrading over an
old install self-heals instead of requiring a manual `rm`.

---

## 2026-07-05 — Symbolic mark: a hand-drawn, size-adaptive astrolabe

Added the monochrome companion to the colour app icon — two SVGs in `dist/`
(`…-symbolic.svg` + `…-symbolic-small.svg`), installed size-adaptively into the icon theme.

**Why hand-drawn, not traced.** The source render's mono glyphs were ~90-px fuzz; auto-tracing
that yields messy paths that fall apart at 16 px. Symbolic icons are drawn on a 16-px grid for
exactly that reason, so we drew one — using the AI glyphs (and the colour hero) only as muse.

**The loop, in the small.** This was `experience → abstraction → experiment` at high frequency,
and the previews drove it: a self-contained HTML page
rendering each candidate as inline `currentColor` SVG across a 128→16 px ladder on light and
dark. (The user can't see images in the terminal, and native-Wayland windows won't screenshot
under Niri, so a browser page was the shared canvas.) Several passes: minimal → +cardinal ticks
→ +hub star → an inner "rete" circle → three cardinal spokes → a stepped stroke hierarchy.

**Two principles fell out:**
- **A single mark can't serve 16 px and 128 px.** Enclosing detail (inner circle, spokes,
  alidade) that reads at 128 muds into a blob at 16. Resolved with **two forms from one design**:
  the full mark (≥32 px) and a stripped one (≤24 px, spokes + diagonal dropped) — and the icon
  theme's size buckets pick the legible form automatically (small → `16x16`/`24x24`, full →
  `32x32`/`scalable`). So "size-adaptive" is a *packaging* answer, not a compromise on either end.
- **Line weight is hierarchy.** Equal ascending steps — spokes `0.8` · diagonal `0.97` · inner
  `1.13` · outer `1.3` — make the eye read frame → structure → detail in order, which is what
  kept the busy full form legible rather than flat.

**A geometric aside worth keeping:** the user asked to grow the inner circle from a centre high
in the limb until it swallowed the central hub. That's over-constrained — a circle centred that
high can't be both small *and* reach the low hub without nearly becoming the limb (an "eclipse"
look). Surfacing the conflict with rendered options beat guessing; we kept it inscribed (centre
drifts down as it grows) rather than overflow the limb.

**Honest scope note:** nothing in-app requests a symbolic icon yet — it's installed for theme
completeness and reuse (brand mark, a future headerbar/systray glyph). `currentColor` (not a
GNOME `-symbolic` fill class) because the primary use is portable brand/web; GTK4 recolours
`currentColor` fine if an in-app consumer ever appears.

## 2026-07-05 — The seam bar as the subject header (+ open-at-half by default)

Two reports after the collapse fix: the bottom bar looked "completely gone when collapsed," and the
pane "seemed collapsed by default." Both turned out to be different bugs than they sounded — found by
**measuring**, since a native-Wayland GTK4 window can't be screenshotted under Niri (no `grim`, and
`import` grabs a black GPU buffer). Instrumented the widgets and read allocations under the X11 backend.

**"Completely gone" was wrong content, not missing geometry.** The seam is always ~28px and visible
(measured). The real problem: the seam only ever showed the *framed directory* — selecting a file
never changed it — while the thing that *did* show the file's name/size was the floating metadata
panel, which the previous fix (correctly) hides on collapse. So collapsing a file preview left a seam
naming the parent dir, and the file's identity vanished. The fix is to make the seam name **the bottom
pane's subject**: a file → name + size, a multi-selection → "N items · total", a directory → its
name + size (as before). One always-visible line that is the pane's *header* open and its *status
line* collapsed.

Guarding it needed a **pin flag** on the treemap: `set_header_file`/`set_header_summary` pin the seam
to the selection, and the directory-tracking writes (`frame_label`, `show`, and the async `du`
completion) skip while pinned — otherwise a background `du` finishing for the parent dir would clobber
the file header a beat later. `show_map_pane` unpins (the map/dir is the subject again). Verified live
(xdotool under X11): the seam re-titles on every selection.

**"Collapsed by default" was a lost race.** The "map on by default" setter was a one-shot
`idle_add_local_once`, which fires *before* the window is allocated (measured `height == 0`), so it
never set the 50% split. And since the map area requests **~8px** of height (measured), the Paned's
untouched default hands the bottom pane almost nothing — collapsed. Replaced the idle with an
`add_tick_callback` that retries each frame until the split has a height, sets ~half once, then stops.
Now reliably opens at 50% (measured across frames).

**Which layer gave:** a principle sharpened. The seam went from "the map's dir label" to "the *subject*
header" — the single line that always names whatever the bottom pane is about. Recorded in `DESIGN.md`;
it's also *why* the flat-collapse fix mattered (the seam **is** the collapsed state, so no sliver may
sit under it). The detailed metadata (type, dates) stays in the floating panel — the seam carries only
the identity worth showing at all times. Follow-up (same day, next commit): confirmed in use that the
seam + the floating panel's own name/size read double, so **dropped Name and Size from the floating
panel** — it now carries only link target, type, and dates. The seam owns identity; the panel owns
detail.

## 2026-07-04 — Collapse the preview pane *fully* flat (the metadata-sliver leak)

The 2026-07-04 "collapse flat" fix (below) only fixed the **text** page; collapsing with an image or a
generic file still left the floating metadata panel + a slice of preview. That fix set the content
stack non-vhomogeneous (measure the visible page, not the tallest) — necessary but not sufficient.

**Root cause, found by measuring, not guessing.** The collapse floor is the split end-child's minimum
height = seam + the visible stack page's minimum. The page minimums were the leak:
- the **image/icon/loading** pages carried `margin_top = inset` (the panel's height) — a *margin*
  floors a widget's minimum, so the pane couldn't collapse below ~panel-height;
- the **text** page reached ~0 only because its inset is *internal* (the text view's own top margin,
  inside a scroller), not a page margin.

**Verified the mechanism in isolation (PyGObject) before trusting it** — and it overturned my first
guess. Wrapping the icon in a `policy=Never` scroller still floored at the full child height (Never
means "can't scroll, so request it all"); `Automatic` floored at ~46px (the scrollbar's minimum
slider length — still a metadata sliver, since the panel floats at the very top); only
**`vscrollbar_policy = External`** reports a true **0** minimum (scrollable, but the ScrolledWindow
draws no bar). Confirmed the whole chain too: the `GtkOverlay` doesn't measure its floating child
(`measure-overlay` defaults false), so overlay-min = stack-min = 0, and a replica of the real
`[seam | stack]` region measured a collapse floor equal to the seam for **all four** page types.

**The fix.** Every preview page now lives in a min-0 `External`-vertical scroller, with the inset
applied *inside* it (text: the view's top margin; icon: the icon's top margin). The **image** page
stops being inset — it fills the pane with the panel floating over its top, exactly like the text
page. Kinetic/wheel scrolling is untouched (`External` only hides the ScrolledWindow's own bar, not
scrollability — the load-bearing scroll invariant holds); the visible overlay-scrollbar (already
thin/auto-hiding in Adwaita) simply no longer appears in the preview.

**Which layer gave — a principle, slightly.** The old rule "content sits *below* the floating panel"
was already only half-true (scrolling text slides *under* it). It broke on the fit-to-view image,
whose full-inset was the one thing flooring the collapse. Resolution: **the panel floats over *all*
content uniformly**; the image's special inset gave way. The cost — an image's top ~panel-height sits
under the 95% panel (Quick-Look-ish) — is the price of a bare-seam collapse, and it reads consistently
with the text page. If that coverage ever bites, revisit; for now the collapse behavior the pane
promised is the one it delivers.

## 2026-07-04 — Real app icon: gold astrolabe extracted from a generated render

Replaced the placeholder MIT Fluent-Emoji **telescope** with a purpose-made mark: a gold astrolabe
on a blue squircle, generated with Google Gemini and extracted for the icon. The telescope was always
a stand-in (it even shipped with an MS copyright LICENSE); the astrolabe *is* the project's namesake,
so the icon should be it.

**The source was a mood-board sheet, not an icon.** The render bundled one hero tile plus mockup
garnish — a fake toolbar (calendar/gear/power/sparkle/folder) and a fake picker tray (duplicate
thumbnails, two monochrome line-art variants, a `>` glyph). Only the hero was a usable asset; the rest
is AI decoration at ~80 px, and the app already uses Adwaita symbolics for UI chrome. So extraction =
*isolate the hero*, not "cut out every element." (The monochrome astrolabe could later be traced into
a symbolic/monochrome variant — noted, not done.)

**Extraction, fully scripted (ImageMagick, no `rembg` needed).** The hero sits on a light gradient with
a soft drop-shadow. A background **flood-fill from the four corners** (`-fuzz 18% -draw 'color x,y
floodfill'`) follows the squircle's own painted edge — cleaner than a guessed rounded-rect mask, which
would need pixel-perfect radius/centre matching against a slightly-imperfect AI shape. Then trim →
centre-pad to square → downscale. A faint asymmetric shadow survives the cut; kept, because it reads as
depth and vanishes below ~128 px anyway. The exact command lives in `dist/README.md` so the icon is
regenerable from a new render.

**Packaging: raster set, not a fake SVG.** The source is raster with fine detail (ring numerals, gold
shading, star field) — tracing it to real vector would destroy that, and embedding a PNG in an SVG is
just a raster in a costume. So the honest artifact is a **512 px master PNG** committed in `dist/`, and
`install.sh` fans it into the hicolor buckets (512/256/128/64/48) when ImageMagick is present, else
drops the 512 alone (the icon theme downscales). The `.desktop` still references it by *name*, so
nothing else changed. Verified end-to-end in a temp `PREFIX`: five buckets populated, uninstall clears
them (and the old scalable SVG, for upgraders).

**Layer note:** no principle moved — this is a design/packaging change. The one durable decision worth
remembering is *prefer the honest artifact to the prestigious-sounding one*: a raster master beats a
vector-shaped lie when the art is raster. Licensing moved too — the MS-copyright `*.svg.LICENSE` is
gone, replaced by a provenance note flagging that AI-image copyright is unsettled and this is the
project's own asset.

## 2026-07-04 — Spring-loaded folders (drag-hover to open a column)

**Experience that surfaced it:** dragging a file to a folder several levels deep meant dropping it in
the parent, opening the parent, dropping again, deeper — or giving up on drag and using the terminal.
The columns already *show* the depth; the drag couldn't *use* it. Finder solves this with
**spring-loaded folders**: hover a folder mid-drag and it opens so you can continue into it.

**Which layer gave:** the design. The principle (drag is the direct-manipulation twin of navigation;
navigation is the shared currency, P4) already implied this — the drag just wasn't *reaching* through
the hierarchy the way selection does. So no principle moved; we extended the design to honor one we
already held, and recorded that in `DESIGN.md`'s DnD passage.

**The load-bearing choice — reuse the click path, don't add a drag-only one.** Spring-open is
implemented as a *synthesized click*: after the dwell, we drive the column's real `MultiSelection`
(`select_path`, the same selector `apply_desired` uses) and let the existing selection-changed →
`ColumnOutput::Selected` → app "open the next column" path run untouched. That means the folder also
gets its normal selection highlight, `nav.path`/columns stay consistent, and there is exactly **one**
open-a-column code path to reason about — no parallel drag-only opener that could drift. The
alternative (a bespoke `SpringOpen` output that opens a column without selecting) was rejected for
exactly that drift risk and the missing highlight.

**Details that came out of the loop:**
- **Announce the dwell.** Dwell is invisible, so a bare timer feels like a lag/glitch. The hovered
  directory row gets a `.spring-pending` class that **blinks** (`@keyframes spring-pulse`, riding on
  top of the steady `.drop-target` fill) for the ~0.9 s wait — the first CSS animation in the app.
- **~0.9 s delay (`SPRING_OPEN_DELAY`).** Long enough that merely crossing a folder on the way to
  another one doesn't trip it; short enough to feel deliberate, not stuck. "A few seconds" (the
  request's words) felt too slow once tried.
- **Skip the already-open child.** Re-selecting the folder that's *already* the next column collapses
  it (that's the click-to-collapse behavior) — which would tear down the very column you're aiming
  into. Guard: don't arm the spring when the hovered path is in the current selection.
- **Cancel on leave and on drop.** One shared timer per column (only one row is hovered at a time);
  leaving the row or landing a drop cancels it and clears the blink.

**Scope note — no spring-*back* yet.** Finder collapses the sprung-open columns if you cancel without
dropping; here they stay (springing is real navigation, so you simply end up where you dragged). That
deviation is deliberate for a first pass — it needs the *experience* of living with it to decide
whether restoring the pre-drag column stack on a cancelled drag is worth the extra drag-lifecycle
state. Left for a later loop if it bothers in use.

**Hygiene footnote:** `cargo fmt` (rustfmt 1.9.0 here) reformats the whole tree — HEAD isn't kept
rustfmt-clean — so it was reverted; this commit hand-formats its two files to keep the diff atomic.

## 2026-07-04 — Renamed the project: space-explorer → **Astrolabe**

Renamed the whole project to **Astrolabe** (an astrolabe is a navigation-and-sighting instrument — it
fits the north star, *moving through the digital space*, far better than "explorer," and sidesteps the
generic "file explorer" collision). Done consistently across the codebase in one pass:

- **Cargo package + binary** `space-explorer` → `astrolabe` (so the crate, `target/release/astrolabe`,
  and `RUST_LOG=astrolabe=…` all follow); **app-id** `dev.wopperer.SpaceExplorer` →
  `dev.wopperer.Astrolabe`; **display name / window-title fallback** → "Astrolabe"; **favourites config
  dir** `~/.config/space-explorer` → `~/.config/astrolabe` (old favourites reset to the Home+Trash
  defaults — chosen over a migration).
- **Packaging:** the three `dist/dev.wopperer.SpaceExplorer.*` assets `git mv`'d to
  `…Astrolabe.*` (history preserved); `.desktop` `Name`/`Icon`/`StartupWMClass`, `install.sh`/
  `uninstall.sh`, the release workflow's tarball + binary paths, and `mise.toml` all repointed.
- **The `explore` launcher command was dropped** (`contrib/explore.fish` removed) — the binary is now
  `astrolabe`, so `astrolabe [DIR]` from a terminal replaces it; README/dist docs updated.
- **GitHub repo** renamed `wowo101/space-explorer` → `wowo101/astrolabe` (remote URL updated; GitHub
  keeps a redirect). The **local checkout dir** and this session's **memory folder** were renamed to
  match. The **icon** stays the 🔭 telescope for now (an astrolabe-style glyph is a later art task).

Mechanically a bulk token replace (`SpaceExplorer`/`Space Explorer`/`space-explorer`/`space_explorer`)
over every tracked non-SVG file, then surgical fixes (the dropped-command docs, the stale
`main.rs` module doc). `astrolabe v0.1.3` builds clean on all four configs; 32 tests pass.

---

## 2026-07-04 — Post-review cleanup: a `broadcast` helper for per-column sends

Two independent reviews over the sort switch + collapse fix + the quick-look cleanup found **no
correctness bugs** (all four configs clean under `-D warnings`; the reviewers verified the sort
directions, the radio-group wiring, the same-sorter-re-sorts chain, the `vhomogeneous` reasoning, and
the cfg-gating). The one worthwhile follow-up: the sort switch made
`for i in 0..self.columns.len() { self.columns.send(i, ColumnInput::X) }` appear a third time, so it
crossed the rule of three. Extracted `App::broadcast(input)` (a same-input send to every column) and
folded the five unconditional broadcasts through it — the hidden-files filter (×2), search-mark
refresh, cut dimming, and sort — leaving the *conditional* per-column send (the stale reconcile) inline
where it belongs. Needed `#[derive(Clone)]` on `ColumnInput` (all-Clone payloads) so the helper can
send a copy per column. The reviewers' explicit advice to *not* merge the `SetShowHidden`/`SetSort`
handlers or the `RefreshFilter`/`Resort` inputs was followed — those dispatch to different GTK objects
and the sort's no-op guard is a correct asymmetry. Behaviour-preserving; 32 tests pass.

---

## 2026-07-04 — Four-way sort switch (name / type / date / size)

Requested: sort by name (default), type/extension, date, or size, from a switch in the view section of
the action bar. Built it on the exact machinery the show-hidden toggle already uses, so it stays
coherent rather than a parallel system:

- **Shared `SortMode`** (`Name`/`Type`/`Date`/`Size`) on `App` as an `Rc<Cell>`, threaded into every
  `ColumnInit` (like the show-hidden flag). Each column's `CustomSorter` closure reads it; on a switch
  the app sets the cell and broadcasts `Resort`, and each column calls `sorter.changed(Different)` —
  the sort mirror of `RefreshFilter`. One switch re-sorts every open column in place (no rebuild).
- **Keys:** folders always first (in every mode, sorted among themselves by the key); among peers —
  Name = case-insensitive A→Z; Type = extension then name; **Date = `time::modified`, newest first**
  (added `time::modified` to `DIR_ATTRS` — cheap, from the lstat the enumerator already does); **Size =
  `standard::size`, largest first**. ("Date" is modified time — the reliable Linux equivalent of
  "date added," which isn't a real filesystem concept here.)
- **UI:** a `MenuButton` with a sort icon + a radio `Popover` (Name / Type / Date modified / Size),
  dimmed-at-rest like the rest of the view chrome, next to show-hidden. Console-only (that's where the
  action bar lives); other builds sort by the default Name — so `SetSort`/`Resort`/the non-Name
  `SortMode` variants are `#[cfg(feature = "console")]`-gated (or `allow(dead_code)`), and the `sorter`
  field carries the same `not(console)` allowance as `directory_list`.

Session-only (default Name), like show-hidden — no persistence yet. All four configs clippy-clean; 32
tests pass; smoke-launched.

---

## 2026-07-04 — Bottom pane collapses flat when showing the file preview

Feedback: collapsing the bottom pane while a **file** was selected didn't collapse fully — it left the
metadata panel and a slice of the preview. (With a *directory* selected — the map — it collapsed
cleanly.) Same seam/split machinery for both, so the difference was the content's *minimum height*.

Cause: the preview's content **stack** (image / text / pdf / icon / loading pages) is
`vhomogeneous` by default, so it always requests the height of its **tallest** page — the loading/icon
page, roughly a metadata panel's worth — even while showing a scrollable text/image page that could
shrink to nothing. The collapse slides the split to the seam but `shrink_end_child(false)` (which keeps
the seam from being clipped) stops it at that minimum, so the floor's worth of preview stayed on
screen. The map area has no such floor (a custom widget measuring to 0), which is why *it* collapsed
flat. Fix: `stack.set_vhomogeneous(false)` — measure the *visible* page only, so a scrollable preview
reaches 0 and the pane collapses to the seam like the map. Expanded height is set by the split, so the
open layout is unchanged. One line; both configs clippy-clean. (An unpreviewable file showing the icon
page still has that page's small min — a minor residual, not the reported case.)

---

## 2026-07-04 — Post-review cleanups (feature batch)

Two independent reviews over the feature commits (plocate search, the earlier post-review cleanups,
content-type icons, Sushi quick-look). **No correctness bugs** — all four feature configs compile,
clippy-clean, 32 tests pass; the reviewers verified the D-Bus `(ssbs)` variant against live Sushi
introspection, the `collapse_to`/`scroll_to_selected` extractions as behaviour-preserving, and the
icon `IconTheme`/`OnceCell` lifetimes. Applied the quality follow-ups:

- **Extracted `quick_look(path)`** from the `QuickLook` handler (`app.rs`) — the inline 10-arg
  `conn.call(...)` was an outlier next to the one-liner leaf launches it compares itself to (Open).
  The handler is now the guard (single selected file), the helper is the launch.
- **Named the Sushi D-Bus strings** as consts (`SUSHI_BUS`/`SUSHI_PATH`/`SUSHI_IFACE`) — matching how
  the codebase lifts magic strings elsewhere (`DIR_ATTRS`, `RICH_ICON_PROBE`).
- **`util::icon_for` demoted to private** — its only caller is `set_row_icon` now.

Behaviour-preserving; both configs clippy-clean.

---

## 2026-07-04 — Quick Look on Space, via GNOME Sushi

Feedback asked for a Preview-like floating quick-look, ideally on Space. Rather than build a second
previewer, delegate to the platform's — **GNOME Sushi** (installed on request). Introspected the live
service: the interface is **`org.gnome.NautilusPreviewer2`** (not the older `NautilusPreviewer`), with
`ShowFile(uri, windowHandle, closeIfAlreadyShown, activationToken)` + `Close()`. Wired **Space** in the
browser key controller (capture phase, already guarded so it doesn't fire while a text field is
focused) to call it on the single selected **file** — `closeIfAlreadyShown = true`, so Space toggles
(press again on the same file to dismiss). `windowHandle` is left empty (we don't export our Wayland
surface via xdg-foreign), which gives an unparented floating window — exactly the ask.

Called **natively over the session bus** (`gio::bus_get_sync` + `DBusConnection::call`, args
`(ssbs).to_variant()`), fire-and-forget — no `gdbus` subprocess (avoids the external-binary dep and a
lingering child), consistent with the app's other leaf launches (Open, Open-With, Open-Terminal-Here).
A leaf launch by nature: no filesystem effect, no undo, not recorded (DESIGN P8). `sushi` is an
optional runtime dep — without it the call is a harmless no-op. Verified the D-Bus method against a
real file (Sushi popped the window); both configs clippy-clean; smoke-launched.

---

## 2026-07-04 — Content-type icons for files (option B: base theme kept, MIME icons enriched)

Feedback #5 asked for real file-type icons "instead of the generic ones." Investigating: the row
icons are *already* content-type-derived (`util::icon_for` → `content_type_get_icon` off the cheap
`fast-content-type`). The generic look is the **icon theme**: the active theme is **Adwaita**, which
ships only *generic-category* MIME icons — `application-pdf`, `application-zip`, `text-x-rust`, … are
all missing — so those types fall through to a generic glyph. **Papirus** is installed and has the
full set. So this is theme *resolution*, not new derivation.

Chose **option B** (the user runs Adwaita as their GTK default and wanted to keep it): resolve *only
file MIME icons* against a fuller theme, leaving folders and all chrome on the base theme. A
thread-local standalone `gtk::IconTheme` is built once — the display theme's search path + the first
installed rich theme (`Papirus`/`-Dark`/`-Light`), gated on a `has_icon("application-pdf")` probe so a
box without it degrades to the base theme (file icons simply unchanged, never broken). It's a
*separate* theme object, so consulting it never touches the display's theme (the chrome). `bind` now
calls `set_row_icon`, which routes files → rich-theme `lookup_by_gicon` → paintable, and dirs / the
no-rich-theme case → `set_from_gicon` on the base theme.

**Scale invariant (P1) re-verified:** the lookup runs at `bind`, for *visible rows only*, off
`fast-content-type` (no per-entry content sniff — `DIR_ATTRS` unchanged), and `GtkIconTheme` caches by
name/size/scale, so a big directory pays one SVG load per distinct type, not per row. Smoke-launched
on a mixed directory (no jank, no crash). Falling back to **option A** (whole-app rich theme) later is
a one-liner if the base-Adwaita-folders-beside-Papirus-files mix reads as disjointed. Reverses a
*slice* of the dropped "thumbnails/icon-theme" item — the icon-theme half, not thumbnails.
Clippy-clean on all configs; 32 tests pass.

---

## 2026-07-04 — Post-review cleanups (bug-fix batch)

Two independent review agents went over the six-commit bug-fix batch. **No correctness bugs** — the
`prune_missing` keep/underflow math, the `columns.len() == nav.path.len()` invariant, the deferred
reconcile's closure lifetimes (no UAF/leak/double-disconnect/deadlock on a column dropped mid-timer),
the `apply_desired → bool`, the resize `compute_point` coordinate reasoning, and the capture-phase
`cause = User` all checked out. Applied their follow-ups:

- **`collapse_to(keep, sender)` extracted** (`app.rs`): `prune_missing` and `ColumnDeselected` shared a
  verbatim block — pop-columns-to-N + truncate + focus + the fiddly cfg-gated preview-hide /
  rebuild-breadcrumb / show-map trio. Now one helper does the structural collapse; each caller keeps its
  own selection bookkeeping around it (deselect clears the target; prune additionally `Deselect`s the
  surviving column and `retain`s existing paths). `go_to` is deliberately *not* a client — it rebuilds
  columns and reveals the deepest, so its semantics differ.
- **`scroll_to_selected(list_view, selection)` extracted** (`column.rs`): the "first selected pos →
  guard INVALID → `scroll_to`" shape recurred in the items_changed idle, `SelectChild`, and
  `RenameSelected`. One free fn now, matching the file's `selected_path`/`name_stack` idiom. (The
  `MoveSelection` scroll targets a *computed* position, not the selection, so it stays inline.)
- **Deferred scroll-restore now idle-defers its `set_value`** (`column.rs`): the one low-severity
  finding — when `loading` flips false the ListView may not have re-laid-out, so `vadj.upper()` can be
  stale and the clamp undershoot. One idle tick later the extent is settled. (Rare path — a genuinely
  missed monitor event — but cheap to get right.)

All four feature configs clippy-clean; 32 tests pass.

---

## 2026-07-04 — Index-backed search: recognise `locate`/`plocate`

Feedback asked whether we can use the machine's indexing systems for search instead of only
`find`/`grep`/`glob`. Surveyed what's actually installed: **plocate** is present with a fresh DB
(`/var/lib/plocate/plocate.db`, rebuilt today); there's no usable *content* indexer (`tinysparql` is
there but no `tracker3`/`recoll` CLI). So the clean, no-new-dependency win is filename search: teach
`search_command` to recognise `locate`/`plocate`/`mlocate` alongside the live tools. Its output is
newline-delimited absolute paths — exactly what the results pane already parses (find/glob paths) — so
the entire pipeline (results pane, column badges, byte/row caps, browser steering) is reused unchanged;
the only change is one match arm (pass-through, like grep/find, so the user keeps full control of
flags) plus a `search_recognises_*` test. Content indexing stays out of scope (no indexer to adopt) —
content search remains a live `rg`. README/DESIGN note the step from *searching* to *querying an index*.
Isolated to `actions.rs`; 32 tests pass.

---

## 2026-07-04 — First-click-no-preview: harden the user-cause path + instrument (investigation)

Feedback: **the first click on a file doesn't always open the preview** (a PDF in `~/Downloads`). The
symptom matches a hazard the code already names — the `SelectChild` comment warns that a `cause` flag
stuck on `Programmatic` makes the selection-changed handler mistake a *genuine* click for an echo and
swallow it ("row highlights but no preview"). Every programmatic path reverts the flag synchronously,
so I *couldn't* construct the stuck state by static reading, and reproducing an intermittent race needs
interactive clicking I can't drive here. So rather than ship a blind fix, this does two things:

1. **Harden the class at its source.** A real pointer press is unambiguously a *user* selection, so the
   row's primary-click handler now `cause.set(User)` up front — before the ListView processes the
   selection. Any programmatic path that (somehow) left the flag on `Programmatic` can no longer cause
   the next genuine click to be swallowed. Principled and harmless (a press *is* a user cause); it
   closes the whole echo-swallow class whether or not it was the trigger.
2. **Instrument the handoff.** `tracing::debug!` at the column's file-`Selected` emit (and the echo-swallow
   branch) and at the preview's `render` start + stale-discard — so a recurrence is diagnosable from
   `RUST_LOG=astrolabe=debug` (the treemap-placement precedent) instead of guesswork. The other
   live suspect is the PDF render-generation guard discarding the first render; the trace will show
   which (a swallowed `Selected` vs. a discarded render) if it recurs.

Honest status: **not confirmed fixed** — needs a hands-on check of the PDF-in-`~/Downloads` case, and
the trace to pin it if it still happens. Both configs clippy-clean.

---

## 2026-07-04 — Column resize: 1:1 drag and a real fit measurement

Two column-width complaints from the feedback.

**Drag felt like a rubber band, and the columns to the right vibrated.** The drag read the gesture's
offset in the *handle's own* coordinate frame — but the handle travels right as the column widens, so
a physically stationary pointer's handle-relative x shrinks by the same amount the width grew.
Working it through, `width = start + offset` collapses to `start + (pointer_delta / 2)`: width tracks
only *half* the pointer, and re-evaluating against the moved handle each event jitters the downstream
columns. Fixed by measuring against a frame that *doesn't* move: translate the live pointer
(`gesture.point`) into the column root's coordinate space (`compute_point`), whose origin is the
column's fixed left edge — so the new width is simply the pointer's distance from that edge, a direct
function of pointer position with no feedback. Tracks 1:1. (No `drag_begin`/`start` needed anymore.)

**Double-click-to-fit snapped back too narrow.** It measured `list_view.measure(Horizontal)` for the
natural width, but the row name labels ellipsize (`EllipsizeMode::Middle`) and an ellipsizing label's
natural width collapses to almost nothing — so "fit" fit to the collapsed width, not the filenames.
Now it disables ellipsis on every *realised* row label, measures the list's natural width (full
filename widths, incl. icon + insets), then restores ellipsis — all synchronous, so no frame flashes.
Off-screen rows aren't measured (virtualisation), which keeps the existing "widest *realised* row"
semantics.

`compute_point` replaces the deprecated `translate_coordinates` (CI is `-D warnings`). Both configs
clippy-clean; the drag/fit *feel* still wants a hands-on check.

---

## 2026-07-04 — Rename keeps the file selected (and in view)

Feedback: renaming a file **deselected it and could scroll it out of view**. A rename runs as
`mv old new`, so the monitor removes the `old` row (clearing the selection) and adds `new` — but the
column's `desired` still pointed at `old`, so nothing re-selected `new`, and its re-sorted row could
land off-screen.

Fix, reusing the existing selection-persistence machinery. On `ColumnRenamed` the app now points the
containing column's `desired` at the *new* path (`SelectChild(dest)`), and retargets the action
selection to it — so when `new` arrives via the monitor, the coalesced re-apply re-selects it. To also
bring it back **into view**, `apply_desired` now returns whether it actually *changed* the selection,
and the monitor-driven idle scrolls the row in only when it did. That's precisely the rename case (a
newly-appeared name being selected); a steady-state persistence re-apply doesn't change the selection,
so it neither scrolls nor fights the user's scroll during an async load. (The preview keeps showing the
file — same content — though its metadata name/mtime refresh only on the next selection; out of scope
here.) Clippy-clean on both configs; 31 tests pass.

---

## 2026-07-04 — Defer the missed-event reconcile (kills the paste double + the move scroll-to-top)

Two feedback symptoms with one root cause: **cut+paste showed the file twice in the target**, and
**a drag-drop move scrolled the source column to the top**. Both came from the belt-and-suspenders
reconcile (`ReconcileIfStale`) firing when it shouldn't.

The reconcile compares the on-disk entry count to the model's and, on a mismatch, re-enumerates
(`set_file(None)`/`set_file(Some)`) to catch a *dropped* monitor event. But it ran *immediately* on
`CommandDone`, and a monitor event routinely arrives a beat **after** the command's process exits — so
the count is transiently short by one, the reconcile mistakes that in-flight gap for a drop, and
re-enumerates. Then the still-queued monitor event fires against the freshly-rebuilt model:
- **paste (an add into the target):** the moved file is added twice → the duplicate row.
- **move (a remove from the source):** `set_file(None)` empties the model → the ListView jumps to
  position 0 → "scrolls to top."

The fix is to tell an *in-flight* event apart from a *dropped* one, and only a dropped event is a
permanent gap. So the staleness check is now **deferred** (`RECONCILE_DELAY_MS` = 250ms, inotify
delivers in a few ms): let the event land, then re-check — the count matches, so no re-enumeration.
Only a genuine miss survives the delay, and that rare rebuild now **preserves the vertical scroll**
(captured before, restored via a one-shot `loading` notify once the async reload settles) so it
doesn't jump to top either. Per-column debounce (one pending check, coalesced).

Deferral alone fixes both reported cases (the common path stops re-enumerating entirely); the
scroll-preserve covers the rare true miss. DESIGN P8's reconcile note gained the deferred/in-flight
distinction. Shipping + default configs clippy-clean.

---

## 2026-07-04 — Prune the nav path when a directory in it is deleted (and reveal spawn errors)

Two linked symptoms from the feedback: **(1)** trashing the folder you're inside left its contents
visible in the deeper columns, and **(2)** a console command then run against them failed with
"doesn't exist" *without the log opening* to show the error. They're the same event.

**The gap.** The browser is monitor-backed (P8), but a `GtkDirectoryList` monitors a folder's
*contents*, not `nav.path` (P2) — the chain of directories the columns descend through. So deleting a
directory you're standing inside removes its row from the *parent* column but leaves the deeper
columns dangling, and the console `cwd` (`nav.path`'s deepest entry) still points at the vanished
folder. `launcher.set_cwd(<gone>)` then makes `spawn` fail — and that error branch appended into a
*closed* log (no `reveal_history`), so symptom 2 fell straight out of symptom 1.

**The fix, symmetric with the contents reconcile.** After any successful command (`CommandDone`),
`prune_missing` truncates `nav.path` to its deepest still-existing prefix — `position(|d| !d.exists())`,
so the first gone member cuts everything below it (a child of a deleted dir can't exist), root always
survives. It drops the dangling columns, `Deselect`s the surviving deepest (clearing the stale child
highlight/`desired`), retains only still-existing paths in the action selection, and collapses the
bottom pane — and, being a *collapse* not a navigation, leaves the horizontal scroll put. It runs for
typed commands too (they carry no undo `commit`), so `rm somedir` reconciles the path, not just the
GUI trash. Cheap: a few `exists()` calls bounded by path depth, on the success path only.

And the spawn-error branch now `reveal_history()`s before appending, so a genuine spawn failure (the
shape a vanished cwd still takes if one slips through the prune) is surfaced instead of hidden. Both
the shipping (`console,syntax,treemap,pdf`) and `console,syntax` configs check clean; clippy clean.
DESIGN P8's monitor-reflection note gained the "the path itself has no monitor" case.

---

## 2026-07-04 — Hidden files off by default

From a round of hands-on feedback. Hidden files defaulted to *shown*, which is the reverse of
the Finder/Nautilus norm and buried real content under dotfiles. Flipped the default off: the
shared `show_hidden` flag now starts `false` (`app.rs`), and both eye toggles (the console
action-bar one and the non-console header one) start inactive to match. The reveal machinery is
untouched — the eye toggle still shows them, and `reveal_hidden_in_path` still switches show-hidden
*on* automatically when a navigation target passes through a dot-directory (so jumping to a
favourite like Trash under `~/.local/…`, or a search hit in a hidden dir, still lands correctly).
Three lines; both the shipping (`console,syntax,treemap,pdf`) and default configs check clean.

First of a feedback batch; the rest (path-pruning on delete, reveal-on-error, the reconcile
scroll/double races, rename selection, column-resize feel, and three features) follow as their
own entries.

---

## 2026-06-26 — Release v0.1.3

Cut 0.1.3. Changes since v0.1.2: the window-title fix (content only — entry below) and the CI/release
actions bumped to Node 24.

---

## 2026-06-26 — Window title: content only (shells add the app name)

The title fix doubled up: shells like DMS already compose `app name · active content` (the app name from
the app-id), so a title of "Astrolabe · <folder>" rendered as "Astrolabe · Astrolabe ·
<folder>". Corrected to the GTK/Wayland convention — the window title is **just the active content**
(the current folder; "/" at the root) and the app name is left to the shell. So DMS now shows
"Astrolabe · <folder>" with one app name and one middle dot.

---

## 2026-06-25 — CI: silence the Node 20 deprecation

GitHub warned that `actions/checkout@v4` and `softprops/action-gh-release@v2` still declare the Node 20
runtime (force-run on Node 24, deprecation pending). Bumped to the Node 24 majors: `checkout@v5` (both
workflows) and `action-gh-release@v3` (release). `Swatinem/rust-cache@v2` already runs on Node 24, and
`dtolnay/rust-toolchain` is a composite action (no Node), so both were left as-is. Verified each
version's `action.yml` declares `using: node24` before bumping.

---

## 2026-06-25 — Release v0.1.2

Cut 0.1.2: version bump → `v0.1.2` tag → the release workflow builds the Arch binary and publishes the
GitHub Release. Contents over 0.1.1: new-folder back on the action bar (the entry above).

---

## 2026-06-25 — Action bar: new-folder back in (before trash)

Reversing yesterday's removal of new-folder from the bar, per the user. Unlike rename (a single-item
action, kept to the context menu), new-folder acts on the *current directory* — handy to have at hand —
so it leads the object group: `back forward │ undo redo │ new-folder trash compress │ copy cut paste │
show-hidden`. Re-added its always-sensitive button (it doesn't track a selection, so it stays out of
`ActionButtons`); the `ActionNewFolder` handler was untouched (still used by the context menu too).

---

## 2026-06-25 — Versioning + CI + tagged releases (v0.1.1; retro v0.1.0)

Stood up the build/release infrastructure that an earlier attempt left unfinished (the repo was still
`0.0.0`, no workflows/tags/releases). Bumped to **0.1.1** (the first published release — 0.1.0 was never
actually cut; a retroactive `v0.1.0` tag marks the earlier state as a milestone).

- **CI** (`.github/workflows/ci.yml`, on push/PR): apt-installs the GTK/Adwaita/SourceView/Poppler dev
  libs, pins rust 1.96.0 (matching `mise.toml`) via `dtolnay/rust-toolchain`, then builds the shipping
  config + the base config, clippy `-D warnings`, and tests. Pure checks — push to `main` does **not**
  ship anything.
- **Release** (`.github/workflows/release.yml`, on `v*` tags): builds **inside an `archlinux`
  container** so the binary links against the same library versions as the target (CachyOS/Arch) — an
  Ubuntu build risks soname mismatches (poppler especially). Packages a tarball (binary + `dist/`
  installer assets + README) with a sha256, and publishes a GitHub Release with generated notes.
- **`dist/install.sh` is now dual-mode**: from a release tarball it installs the prebuilt binary next to
  it; from the repo it builds first. So the tarball is self-installing (`./install.sh`). Verified both
  modes (tarball mode with a stub binary; the `.desktop` validates).

Only tag pushes ship; ordinary `main` pushes just run CI.

---

## 2026-06-25 — v0.1.1 feedback: slim the action bar to set-actions

Reduced the action bar to the buttons that act on a *set*; single-item actions live in the context menu
(where they're reached anyway). New layout: `back forward │ undo redo │ trash compress │ copy cut paste
│ show-hidden`. **Removed** the bar's **rename** (single item) and **new-folder** (acts on the dir, not
a selection) buttons — both still in the right-click menu; the `ActionRename`/`ActionNewFolder` messages
and handlers stay. **Kept** undo/redo (right after back/forward, per request) and the show-hidden toggle.
Dropped the `ActionButtons.rename` field + its sensitivity rule. Trash's tooltip now notes Ctrl+Backspace.

(Resolved the contradiction in the request — the new order had listed "rename" while also saying to
remove it — by confirming with the user: drop rename, keep undo/redo and show-hidden.)

---

## 2026-06-25 — v0.1.1 feedback: full-width (edge-to-edge) row highlights

The selected-folder highlight was Adwaita's default `row:selected` — inset and rounded — and the list's
8px horizontal padding held every row off the column edges. Requested: the folder highlight should run
edge to edge between the column borders (Finder-style). Moved the horizontal inset **off the list and
onto each row's body** (`listview` padding `8px` → `8px 0`; `.row-body` padding `3px` → `3px 8px`), so a
row's body box spans the full column width while its text stays inset. The selection now paints that
full-bleed body (`row:selected` background cleared, `row:selected .row-body` → accent), and hover /
search-hit / drop-target dropped their `border-radius` to match (they already painted the body, so they
become full-width bars too — consistent). Background-only on the `row` node, so virtualization geometry
is untouched.

---

## 2026-06-25 — v0.1.1 feedback: browser key handling + window title

Three input/window fixes in `app.rs`:
- **Arrow keys reach the rename entry.** The browser's key controller is in the *capture* phase on the
  columns scroller, so it ate arrows before the focused inline-rename entry saw them (navigating the
  browser instead of moving the caret). Now it returns `Proceed` whenever a `gtk::Text` is focused —
  the rename entry (and any future text field under the columns) gets its keys untouched.
- **Ctrl+Backspace → move to trash.** A deliberate two-key combo (so a stray Backspace can't delete),
  sending `ActionTrash`; skipped while a text field is focused (it's the same controller).
- **Window title tracks the location.** Was a static "astrolabe"/"Astrolabe"; now
  "Astrolabe · <current folder>" (just "Astrolabe" at `/`), updated wherever the breadcrumb
  rebuilds. The desktop bar shows *where you are* instead of a truncated app name. `App` keeps the
  toplevel `window` to retitle it.

---

## 2026-06-25 — v0.1.1 feedback: inline rename selects only the stem

Renaming a file with a non-ASCII character before the dot over-selected into the extension: `begin_edit`
took the stem end from `rfind('.')` (a **byte** index) but `Editable::select_region` counts
**characters**, so any multi-byte char before the dot pushed the selection past the stem. Convert the
byte index to a char count before selecting. (Plain-ASCII names were unaffected, which is why it only
showed "sometimes".)

---

## 2026-06-25 — v0.1.1 feedback: console input ground

The command input (a `TextView`) read slightly darker than the `.console-bar` it sits on. Dropped the
textview's own background (`.console-input textview{,text}` → transparent) so the bar's ground shows
through and the input and bar read as one surface.

---

## 2026-06-25 — Map: don't round the bottom-left corner when the favourites rail is present

Spotted in the installed app: the map rounded *both* its bottom corners to match the window, but since
the favourites rail arrived it owns the window's bottom-left — so the map's bottom-left rounding is now
mid-window, a spurious rounded notch. Round only the bottom-right when the rail is present
(`cfg!(feature = "console")` → bottom-left radius 0), keep both when it isn't (treemap-only build, map
spans the full bottom). One-line `cfg!` in the `MapArea` snapshot clip; both configs build, clippy clean.

---

## 2026-06-25 — App icon: Fluent telescope

Picked the 🔭 telescope from Microsoft Fluent Emoji (`Telescope/Color/telescope_color.svg`) for the app
icon — colorful, reads clearly small, and evokes "exploring" for a file explorer. **MIT**, so no
attribution obligation in use, but since the SVG is redistributed in-repo the license requires its
notice be included: bundled as `dist/dev.wopperer.Astrolabe.svg` with `…svg.LICENSE` alongside.
`install.sh` already slots it into `hicolor/scalable/apps`; verified it installs and the `.desktop` still
validates.

---

## 2026-06-25 — Standalone packaging (desktop app)

"Package it for standalone use" — make it launchable from the app menu without `mise run`. Chose a
**user-level XDG install** (no sudo, no Arch packaging machinery) as the right fit for a personal app on
this box: a `dist/install.sh` that release-builds (`--features console,syntax,treemap,pdf`), drops the
binary in `~/.local/bin`, and installs a `.desktop` + icon under `~/.local/share`. `mise run install` /
`uninstall` wrap the scripts; `PREFIX` overrides the location (e.g. `/usr/local` with sudo).

Decisions worth recording:
- **Absolute `Exec` path, generated at install time** (`@EXEC@` substituted via `sed` from a
  `.desktop.in` template) — graphical launchers don't inherit the shell `PATH`, so a bare
  `astrolabe` often fails to start from a menu. This was the main reason to template rather than
  ship a static `.desktop`.
- **Folder handler**: `MimeType=inode/directory` + `Categories=System;FileManager;FileTools;` (one main
  category — `desktop-file-validate` flags two), so it can be offered as the default folder opener.
  `StartupWMClass=dev.wopperer.Astrolabe` matches the Wayland app-id for window↔launcher association.
- **Icon is left to choose**: install slots `dist/dev.wopperer.Astrolabe.svg` if present, else a
  generic icon (app still fully installed). `dist/README.md` lists freely-licensed sources (Fluent Emoji
  MIT, Noto Apache-2.0, openclipart/SVG Repo CC0; Twemoji/OpenMoji need attribution).
- Replaces the old `cargo install`-based `install` task; `contrib/explore.fish` + README now point at
  `~/.local/bin`. Verified end-to-end against a throwaway `PREFIX`: release builds, files land, the
  `.desktop` validates clean, uninstall reverses it.

---

## 2026-06-25 — Window title → "Astrolabe"

Cosmetic: the window title was the lowercase package name `astrolabe`. Set it to the proper
display name `Astrolabe` (`adw::ApplicationWindow::set_title` in the `view!`). The app-id stays
`dev.wopperer.Astrolabe` (reverse-DNS, unchanged).

---

## 2026-06-25 — Treemap cell: show subdir count too

A folder whose gigabytes live in subdirectories was rendering "1.2 GB · 0 files" — technically true but
misleading. Show the **direct subdir count** alongside the file count: `Node.file_count: Option<usize>`
became `entry_counts: Option<(usize, usize)>` (files, dirs), the `counts` cache became
`HashMap<PathBuf, (usize, usize)>`, and `count_dir_entries` (which already returned both) is now used in
full. `draw_cell` appends each count **only when non-zero**, so the example reads "1.2 GB · 12 folders",
a flat folder reads "… · 340 files", and a mixed one reads "… · 340 files · 12 folders". All configs
build; clippy clean; tests pass.

---

## 2026-06-25 — Treemap: drop the hover panel, put the file count on the cell

The floating hover panel went through three rendering bugs in a row — under-pointer flicker (native
tooltip), a lagging-ghost double (per-motion repositioning), then a random *starting* position. Each fix
exposed the next; a free-floating, flicker-free overlay that tracks the pointer reliably turned out not
to be worth the trouble for what is, after all, just a label. **The layer that gave was the design**: the
information doesn't need to float — it can live on the segment.

- **Removed the whole panel apparatus**: the `gtk::Overlay` wrapper + `gtk::Fixed` layer + `.map-tip`
  box, `fill_hover_info`/`position_panel`/`tip_position`/`HOVER_OFFSET` and their tests, the panel
  branches in the motion/leave/click handlers, the `overlay` field, and the `.map-tip` CSS. `take_parts`
  hands the app the bare `MapArea` again; the motion controller is back to just the cross-modal hover.
- **File count on the cell instead.** `draw_cell` now appends the folder's **direct file count** right
  after the size on a directory cell's second line (`1.2 GB · 340 files`), when the cell is tall enough.
  `Node` carries an `Option<usize> file_count`; `fill_counts` annotates the rendered level's directory
  nodes, memoised in a new per-directory `counts` cache (so repeated shows / revisits don't re-`read_dir`),
  and runs only on the rendered path — `frame_label` (collapsed) stays cheap. `count_dir_entries` is
  reused (its files component).

All feature configs build; clippy clean; treemap tests pass.

---

## 2026-06-25 — Treemap hover panel: position via GtkFixed (fix the jumping-to-random-spots)

After the previous round the panel started appearing in random spots, sometimes outside the map. Root
cause: it was positioned with **widget margins** (`set_margin_start/top`) on the overlay child, and the
clamping read its size back via `Widget::measure` — but **`measure` includes the widget's own margins**.
So each placement fed the previously-set margin back into the measured `pw`/`ph`, which inflated the
next position, which inflated the next measure… a feedback loop that threw the panel all over (and past
the edges). The earlier "anchor once per cell" change reduced how often it fired but didn't break the loop.

Fix: position by **absolute coordinates in a `gtk::Fixed`** instead of margins.
- The overlay child is now a `Fixed` (filling the overlay, `can_target(false)`); the `.map-tip` panel
  lives inside it and is placed with `Fixed::move_`. The panel keeps **zero margins**, so `measure`
  reports only its content and can't feed back into the position.
- The placement math is extracted into a pure `tip_position(x, y, pw, ph, aw, ah, offset)` —
  down-right of the pointer, flipping to the other side past the right/bottom edge, clamped to ≥ 0 —
  and **unit-tested** (below-right, right-flip, bottom-flip, oversized-clamp; all integral so exact
  float asserts). Run: `cargo test --features treemap`.
- Added a `tracing::debug!` line logging `x,y,pw,ph,aw,ah,left,top` per placement, so any future
  mis-placement is diagnosable from `RUST_LOG` output rather than guesswork.

Dropped the `area.queue_draw()` insurance — `Fixed::move_` invalidates the old/new rects itself, and
with stable (non-oscillating) positions there's nothing to ghost. All configs build; clippy clean;
treemap tests pass (5, incl. the 4 new placement cases).

---

## 2026-06-25 — Treemap hover panel: stop the lagging-ghost double, more transparent

Two follow-ups after the overlay rework. The panel was being **repositioned on every motion event** (to
follow the cursor): relayouting the overlay child each frame left a lagging ghost of the panel at its
previous spot — the user saw "two copies, one where the pointer is, one floating elsewhere but following."

- **Anchor once per cell, not per motion.** `position_panel` now runs only when the hovered *cell*
  changes (inside the `set_hover`-reported-change branch), like a tooltip — no per-frame relayout, so no
  trailing copy. (`set_visible(true)` still precedes `position_panel` so the panel's `measure()` is
  valid — an invisible widget measures as zero.)
- **Repaint the vacated region.** `position_panel` ends with `area.queue_draw()` so the panel's old spot
  can't linger as a stale ghost if move-damage doesn't cover it; cheap, since the map's base layer is a
  cached render node.
- **More transparent.** `.map-tip` ground `alpha(@view_bg_color, 0.9)` → `0.7`, as requested.

All feature configs build; clippy clean.

---

## 2026-06-25 — Treemap hover panel: in-surface overlay (fix the under-pointer flicker)

The hover info panel (shipped earlier today on GTK's native tooltip) flickered: a tooltip is a
*separate surface* placed at the pointer, so the moment the pointer reaches it GTK dismisses it, the
pointer is back over the map, it re-shows → a show/hide loop ("disappears when the pointer is touching
it"). Wrong tool — a tooltip is for a passive hint, not a panel you might move toward.

Reworked it as an **overlay child in the map's own surface**:
- `MapArea` is wrapped in a `gtk::Overlay`; the `.map-tip` panel is a persistent `add_overlay` child
  that we *refill* per hovered cell (not rebuild). `take_parts` now hands the app the overlay (the
  component still drives `self.area`/`self.header` directly).
- The panel is `can_target(false)` + `can_focus(false)`, so — being in the same surface — pointer
  events fall straight through to the `MapArea` and its motion controller keeps firing: **no separate
  surface to flicker against, no enter/leave churn**. (GTK4's `can_target=false` is the successor to
  GTK3's overlay `pass-through`.)
- `position_panel` offsets it ~14px from the pointer and **edge-clamps** (flips to the other side near
  the right/bottom edge) so it stays fully visible and never under the cursor.
- The panel content drives off the existing single hit-test in the motion handler (shared with the
  cell highlight and the cross-modal `on_hover`); shown on a cell, hidden over a gap / on leave.
- Reverted the global `tooltip {}` CSS (added only to back the old native tooltip) — plain text
  tooltips elsewhere return to the default look; `.map-tip` now carries its own translucent ground.

A review caught one edge: a still **click-to-zoom** replaces the nodes but fires no motion, so the
panel lingered with stale content until the next move — fixed by hiding it in the click handler (the
next move refills it). All feature configs build; clippy clean.

---

## 2026-06-25 — Post-review cleanups

Two independent review agents went over the session's commits (the `actions.rs`/`ActionButtons`
refactor, the column-width rework, nav-up deselect, and the treemap budget + hover panel). **No
correctness bugs** — the cache-poisoning invariant, the per-child budget, the deselect index, the
extraction visibilities, and the tooltip hit-test all checked out. Applied the cleanups they surfaced:

- **No full-cache clone on the truncated treemap render.** `build_children` gained an `overlay:
  Option<&HashMap>` consulted after the authoritative `sizes`, so the incomplete path passes the
  worker's approximate child totals directly instead of cloning the whole (post-`/`-walk, possibly
  huge) cache and extending it.
- `column::MIN_WIDTH` dropped back to a private `const` (only used within `column.rs` now that the
  app-side auto-fit is gone).
- Doc accuracy: "primary-monitor" → "first monitor" (GDK4 has no primary-monitor concept;
  `monitors().item(0)` is the first enumerated one) in both the `default_width` comment and README.
- Minor: hoisted the `~`-prefix out of the `write_header` `format!`.

All feature configs build; clippy clean; 30 tests pass.

---

## 2026-06-25 — An `explore` launcher command

Requested: a CLI command (`explore`) to start Astrolabe in a directory, with that directory
*selected, not root*. The **selection behaviour already holds** — `main.rs` takes the first arg as the
start dir and `App::init` calls `go_to(start)`, which keeps the browser root at `/` and *navigates* to
the target (highlighting it in its parent column). So nothing in the app changed; the deliverable was
just the launcher.

Added (a) a `mise run install` task — `cargo install --path . --features console,syntax,treemap,pdf`,
putting `astrolabe` on `PATH` (~/.cargo/bin); and (b) `contrib/explore.fish`, a fish function
`explore [DIR]` that runs the binary detached (`&` + `disown`), defaulting to the current directory.
Shipped as a contrib file (symlink/stow into `~/.config/fish/functions/`) rather than edited into the
user's dotfiles repo. README documents both steps. Kept out of the app binary itself — launching is an
environment concern, not the navigator's.

---

## 2026-06-25 — Treemap hover info panel

Requested: hovering a map segment should show a little semi-transparent floating rectangle — for a
directory, how many files it holds; for a file, the metadata the preview shows.

Built on **GTK's tooltip machinery** (`set_has_tooltip` + `connect_query_tooltip` with `set_custom`)
rather than a popover: the tooltip is auto-positioned, auto-hidden, and — crucially — never grabs the
pointer, so it doesn't fight the area's own hover (a popover under the cursor would trigger leave/enter
flicker). The query reuses the existing `cell_at` hit-test to find the node, then builds a `.map-tip`
panel: bold name, then `key value` rows — for a directory, `Contents: N files, M folders` (a cheap
non-recursive `count_dir_entries`) and `Size` (the cell's recursive du); for a file, `Type / Size /
Modified` via one gio query, mirroring `preview::show_meta`.

**Semi-transparency.** GTK shares one tooltip window per display, so it can't be styled per-tooltip.
Rather than break the plain text tooltips elsewhere (powerline, favourites, toggles, …) by zeroing the
tooltip background, gave *all* tooltips a coherent semi-transparent ground (`alpha(@view_bg_color,
0.88)` — content shows faintly through, text stays crisp); the `.map-tip` adds only the richer layout.
A uniform, subtle change; if the global tooltip look isn't wanted, the alternative is a hand-rolled
overlay (more code, flicker-prone). Treemap config builds; clippy clean.

---

## 2026-06-25 — Treemap: time-budget the size walk (root no longer "computes forever")

Framing `/` (with the map expanded) showed "Computing…" indefinitely: the size walk is recursive disk
usage, so sizing `/`'s children means walking the *entire disk*. The walk was already off-thread (so the
UI didn't freeze), but it never *settled* — the user's "the map takes forever to compute."

Fix: a **wall-clock budget**, split fairly across the framed directory's children so each gets a turn
(`WALK_BUDGET` 2.5s ÷ n, clamped per child to 120–700ms). `walk_sizes` now takes a deadline and returns
`(total, complete)`:
- A subtree that **finishes** within its slice is exact and **cached** (`out`), exactly as before — and
  any descendant that finished stays cached even if its parent didn't, so revisits *refine* progressively.
- A subtree that **runs out of time** returns its partial total and is **not cached** (no cache poisoning).
  The worker also returns a `partial` map with *every* child's total (exact or approximate), so a
  budget-truncated child still appears on the map instead of vanishing (size 0 → dropped).

The completion handler renders straight from the cache on the fast (complete) path; on a truncated walk
it overlays the approximate child totals and marks the header total `~` (via a new `partial` arg to
`write_header`). Net: framing `/` settles in ~2–3s with an approximate-but-useful map; ordinary
directories (which finish well inside the budget) are unchanged. All configs build; clippy clean; 30 tests pass.

---

## 2026-06-25 — "Open Terminal Here" in the context menu

Requested: a context-menu action that opens a terminal in the directory. The user's terminal is Kitty
and shell is fish, and this is their personal tool, so it's a direct `kitty --directory <dir> fish`
spawn (verified: both on PATH, `--directory` is the flag). Target = the clicked directory if the
right-click landed on a dir row, else the column's directory (so it also works off a file row or empty
space). Implemented as a **leaf launch** in `build_context_menu` — same rationale as Open / Open With:
launches aren't filesystem mutations, so they spawn there rather than routing through the reversible
action path. `std::process::Command::spawn` (fire-and-forget; the window is its own process). Lives in
the `console`-gated menu, where the rest of the context menu already lives.

---

## 2026-06-25 — Columns: sticky widths, calibrated default (drop the auto-fit)

The recurring "columns still don't behave as they should." The old model auto-fit every column to
`viewport / n` on every navigation, column add/remove, **and** window/pane resize — which also wiped any
manual drag on the next recompute (the resize handle felt pointless). The target behaviour the user
wants is the opposite: pick a sensible width once, then leave it to the user.

- **Auto-fit removed.** Deleted `resize_columns` and all four call sites (`go_to`, the drill-in handler,
  the `ColumnDeselected` collapse, and the viewport-change subscription); dropped the now-dead
  `ColumnsViewportChanged` message and the `page-size` notify handler. `columns_hadj` stays — it still
  drives `reveal_deepest_column` on navigation.
- **Calibrated default, computed once.** `column::default_width()` = primary-monitor width / 8 (≈ a
  quarter of a half-screen window), clamped to `[140, 900]`, with a 1920px fallback. `App` stores it as
  `default_col_width` and threads it through `ColumnInit::width`; the column applies it to its root in
  `init_widgets`, overriding the macro's static `WIDTH` fallback. On a 1920px monitor this is the old
  240 — but now it's right for ultrawides too, where 240 was cramped.
- **Sticky.** Nothing rescales a column after creation; the resize handle's drag / double-click-to-fit
  write `width_request` directly and now *persist* (no recompute to clobber them). Adding/removing
  columns and resizing the window leave every column's width untouched; the stack just scrolls.

Matches the spec the user gave (recorded so it can't drift again). All four feature configs build; clippy clean.

---

## 2026-06-25 — Fix stale selection when navigating up

Navigating *up* (e.g. to root) left the previously-selected child highlighted in the column you land
on. `go_to` highlights the trail by selecting each path entry's child in its **parent** column, but it
never touched the **deepest** column — on a drill-*in* that column is fresh, but on a jump *up* it's an
existing column still showing its old child. Fix: after the trail loop, send `ColumnInput::Deselect`
(programmatic, so no nav echo) to the deepest column, matching the existing contract that "landing on a
directory selects nothing in its new deepest column." One line; all configs build.

---

## 2026-06-25 — Favourites rail chrome: top rule + a single active cue

Two small fixes from using it:
- **The rail now has a grey top rule** (`border-top: 1px alpha(currentColor, 0.12)`) like the other
  chrome (seam, breadcrumb, console bar). Without it the rail read as *inset* — a recessed panel rather
  than a sibling of the surrounding chrome.
- **The active favourite is marked once, not twice.** It had both an accent *background* wash and an
  accent *icon tint*; dropped the background. One cue (the tinted icon) is enough and lighter — and it
  no longer competes with the hover background.

**Refactor scope — which layer gave.** The confirmed plan (step 2) listed more monolith slices after
`actions.rs` and `ActionButtons`: small `NavHistory`/`Clipboard`/`UndoStacks` structs, and lifting the
favourites *rail UI* into `favourites.rs`. Stopping there: those two slices removed the bulk of the
clutter (≈415 lines + ten fields), and the remainder is diminishing returns. The favourites-UI move is
actually *rejected*, not just deferred — the rail builder needs `AppMsg` and the `App` sender, so moving
it would invert the dependency (`favourites.rs`, today a clean model/persistence module, would depend on
`app`). The micro-structs are deferred as low-value churn over working undo/clipboard/nav logic. The
**plan layer gave** to **experience**: the user's daily-friction feedback outranks marginal internal tidiness.

---

## 2026-06-24 — Refactor step 1: extract `actions.rs` from the `app.rs` monolith

The monolith refactor (the confirmed step 2) starts with the lowest-risk, highest-yield slice:
the action plumbing for the command surface. `app.rs` shed ~415 lines into a new `src/actions.rs`
(`#[cfg(feature = "console")] mod actions;`), holding the things that are self-contained and pure —
they don't touch `App` state, so they move cleanly and carry their own tests:

- The **types**: `ClipMode`, `Reversible`, `OverwriteCheck` (+ `conflicts()`), `UndoCommit`.
- The **pure helpers**: `shell_quote`/`quote_paths`, `parent_dirs`/`dir_user_writable`/`elevate_if_needed`
  (the padlock→`pkexec` tie, P8), `dest_path`/`dest_targets`, the undo-command builders
  (`undo_move_into`/`undo_copy_into`/`undo_trash`), `overwrite_conflicts`/`overwrite_body`,
  `read_stream_capped` (+ `MAX_SEARCH_BYTES`), `search_command`, `unique_path`, `mise_on_path`, `parse_cd`.
- The **7 tests** that exercised them (the old `console_tests` module) move with them.

`dir_chain` and its tests stay in `app.rs` — it's about the column/nav layout, not actions. Because the
whole module is `console`-gated, the per-item `#[cfg(feature = "console")]`s collapsed into the one
`mod` gate; helpers became `pub(crate)`. `app.rs` pulls them back in with `use crate::actions::*`.
Behaviour-preserving: all configs build, clippy clean, 30 tests pass. Next slices: favourites rail UI,
an `ActionButtons` struct for the ~11 always-`Some` toolbar `Option`s, and small nav/clipboard/undo structs.

**Slice 2 — `ActionButtons`.** The eleven `action_*: Option<Button/Label>` fields (created together once
the header is built, then walked together in `update_action_bar`) collapsed into one `buttons:
ActionButtons` field — a `#[derive(Default)]` struct, so init is `ActionButtons::default()` and the
header build sets them in one struct literal instead of eleven assignments. The `App` field count drops
by ten with no behaviour change; the `#[cfg(feature = "console")]` repetition goes with them.

---

## 2026-06-24 — Button at-rest opacity, and an animated map collapse

- **At-rest opacity 0.55 → 0.78.** The dimmed chrome read too close to GTK's disabled state (~0.5);
  widened the gap so enabled-at-rest is clearly distinct (full on hover/checked). Applied uniformly
  to the action bar, view toggles, favourites rail, the prompt log toggle, and the map toggle.
- **The map collapse/expand now slides** (`adw::TimedAnimation`, ~200ms ease-out, on the split
  divider) instead of jumping — important because the seam bar (with the toggle you just clicked)
  changes position. The stack stays in the tree with `min-height 0` and `vexpand`, so the area
  squeezes smoothly to the seam floor rather than vanishing; `set_position` clamps each frame, so the
  collapse over-target settles exactly at the seam (which `shrink_end_child(false)` protects from
  clipping). The animation is retained on `App` while it plays.

---

## 2026-06-24 — Toolbar part 2: map toggle in an always-visible seam; chrome-dim buttons

- **Map toggle moved into the treemap's seam bar** (the third button move). The blocker was the
  anchor problem: the header hides when the map hides, so it can't re-expand itself. Fixed by
  splitting the treemap: `take_parts()` hands the **header** to an always-visible **seam bar** (with
  a ▸/▼ collapse toggle) and the **area** to the collapsible pane; the component still drives both.
  Collapse keeps the seam and pushes the split divider down so only the seam shows
  (`set_position(height)` clamps to the collapsed end-child min) — expand restores the remembered
  divider position. `refresh_treemap` now updates the seam's name/size **even when collapsed** (cheap
  `frame_label`, no `du`/layout), so the chrome tracks the current dir. Removed the vestigial
  `Treemap::widget`. The map↔preview stack is unchanged (it's the collapsible content); collapsing
  hides whichever is showing, the seam stays.
- **Action/view buttons read as chrome** — dimmed at rest (`opacity 0.55`), full on hover, full when
  a toggle is `:checked` (so show-hidden reads as on) — matching the favourites rail, per request.

With this the header bar carries no view toggles at all: log on the prompt, map in its seam,
show-hidden in the action bar.

---

## 2026-06-24 — Toolbar rearrange, part 1: prompt = log toggle; show-hidden → action bar

Two of the three requested button moves:
- **The `❯` prompt is now the log's expand/collapse toggle** (a flat arrow button on the console
  input): ▸ when collapsed, ▲ (pointing up at the log it reveals) when open. The console owns it —
  click toggles its own revealer and flips the icon; `set_history_visible` (e.g. reveal-on-output)
  keeps the icon in sync. Removed the header's history `ToggleButton`, the `ToggleHistory` message,
  and the `history_toggle` field (the console self-manages now).
- **Show-hidden moved to the end of the action bar** (after a separator) — it acts on everything
  below, like the rest of the bar. In non-console builds (no action bar) it stays in the header
  view-controls.

The **third move — the map toggle into the treemap header** — is deferred: the header is hidden when
the map is collapsed, so to use it as the re-expand anchor the bottom pane must keep the header bar
visible while only the *map area* collapses (and reconcile that with the map↔preview stack). That's a
bottom-pane restructure to do deliberately, not a button move.

---

## 2026-06-24 — Context-menu order + a reconcile for missed monitor events

- **Menu order (chosen):** Copy / Cut / Paste (when a set is held) / Rename / Move to Trash /
  Compress — the user's pick, since macOS and GNOME diverge below the agreed Open/Open-With top.
  Paste is interleaved in that position when a set is held (and still offered on empty space).
- **Missed-monitor reconcile (deleted folder lingered).** A `gio trash` of a `~` folder didn't
  disappear until re-navigation — the `GtkDirectoryList` file monitor dropped the event. The view is
  monitor-backed by design (P8, no manual sync), so rather than a blanket refresh-on-every-action
  (flicker, re-introduces the sync layer), each *visible* column whose directory an action wrote to
  now runs a **cheap staleness check** on success (`ReconcileIfStale`): compare the on-disk entry
  count (`read_dir().count()` — one `getdents`, no per-entry `stat`) to the model's `n_items()`, and
  re-enumerate only on a mismatch. No-op (no flicker) when the monitor worked — which is the common
  case — so the monitor stays primary and this just catches the rare miss; catches missed *adds* as
  well as removes. Wired from `CommandDone` via the action's `write_dirs`. (Chose the count compare
  over an O(n) per-item `exists()` scan — cheaper and direction-agnostic.)

---

## 2026-06-24 — Reveal-deepest (not trail), auto-fit columns, exact favourite highlight

Three browser-display fixes from feedback:
- **Jumps reveal the destination, not the trail.** The trail-reveal (scroll to start) left the
  *target* off-screen — clicking "Trash" (`~/.local/share/Trash/files`, 7 deep) showed `/ home
  <user> .local` but not Trash. Reverted to reveal-**deepest** for every navigation (and removed the
  `Reveal`/`jump_to`/`reveal_trail`/`scroll_to_start` machinery — simpler): you land seeing the
  place you went, with `.local/share/Trash` trailing left. (The focus-steal that made the scroll
  unreliable is still removed, so it's deterministic now.)
- **Columns auto-fit the window.** Replaced fixed-240-and-scroll with `resize_columns`: each column
  is `viewport / n` clamped to `[MIN_WIDTH, WIDTH]`, recomputed on every count change (`go_to`,
  drill/collapse in `ColumnSelected`, `ColumnDeselected`) and on viewport resize (a new
  `ColumnsViewportChanged`, from the scroller hadjustment's `page-size` notify). So few columns sit
  at the default and more shrink to share the width; it scrolls only past the floor. Default 240 ≈ 4
  columns in a half-screen window, as requested. Manual drag/double-click still overrides until the
  next auto-fit.
- **Favourite highlight is exact.** Lights up only when its folder *is* the current dir, not when
  it's merely an ancestor.

---

## 2026-06-24 — Context menu: Open / Open With, lighter weight

Added **Open** (launch the default handler) and **Open With…** (a child popover of the apps from
`AppInfo::all_for_type`, each launching the file) for a right-clicked *file*. **Order research:** macOS
Finder and GNOME Files both lead with Open then Open With, then a separator — so that part is
followed; below it they diverge (macOS puts Move-to-Trash high; Nautilus puts Cut/Copy first), so the
existing middle order is kept pending a decision. Launches run directly (leaf actions, not FS
mutations, so not routed through the recorded-command path). Items are now `font-weight: normal`
(they read as a menu, not headings). A `popdown_menu` helper closes the menu *and* the Open-With
submenu on a pick.
## 2026-06-23 — Favourites rail, take 2: slim, full-height, dimmed (option A)

The first rail felt clunky — half-height beside the browser, mostly blank, heavy full-white icons.
Reworked to the agreed option A (a places sidebar):
- **Full height.** Instead of wrapping just the browser region, the rail now wraps *everything below
  the header* (console + results + browser) — move those into a content column, rail to its left. So
  it reads as a sidebar, not a strip, and is consistent above the history too (the user's "should go
  full height").
- **Slim + dimmed.** Tight padding; icons at `opacity: 0.55` (chrome, not content) brightening to
  full on hover — fixing the "heavy white" and making the mostly-empty rail read as intentional.
- **Active = where you are.** The favourite *containing* the current location (longest path prefix)
  gets full opacity + an accent (`refresh_favourites_active`, recomputed each navigation from a stored
  `path → button` list — no rebuild per nav). So the rail isn't just launchers; it shows position.
- **Bottom "+".** A spacer pushes a "+" to the bottom that favourites the current directory — the
  always-visible counterpart to the row context-menu "Add to Favourites" (both go through the icon
  picker).

---

## 2026-06-23 — Jumping into a hidden/deep path lands correctly (the Trash favourite)

Two defects surfaced by the Trash favourite (`~/.local/share/Trash/files`):

- **Hidden ancestors broke the chain.** With show-hidden off, `.local` is filtered out of its parent
  column, so the trail couldn't select it and the path looked broken. Fixed generally in `navigate`:
  `reveal_hidden_in_path` turns show-hidden on (and syncs the eye toggle) whenever the *target's*
  path passes through a dot-named directory — *before* the columns are built, so the hidden ancestor
  is selectable. Because every navigation runs it, this also covers **search-result** jumps and
  breadcrumb jumps, not just favourites (the "make it general" the feature wanted).

- **The trail scroll was unreliable ("worked once, not twice").** `NavigateTo` grabbed focus on the
  deepest column, and GTK's `ScrolledWindow` auto-scrolls horizontally to the focused widget — pulling
  the view hard right, racing (and usually beating) the trail's scroll-to-start. A mouse jump doesn't
  need to steal focus into the columns, so `NavigateTo` no longer calls `GrabFocus`; the trail reveal
  now wins deterministically.

---

## 2026-06-23 — Treemap shows *real* storage; skips pseudo-filesystems

At `/` the map was slow and `/proc` swamped it with ~128 TB. Two causes, both fixed in `walk_sizes`:
- **Reported vs. real size.** It summed `meta.len()` — the *apparent* `st_size`. `/proc/kcore`
  reports ~128 TB (verified: `apparent=140737471590400, blocks=0`) but allocates nothing. Switched to
  **allocated** size, `blocks() × 512` (the `du` default) — sparse and pseudo files now count as what
  they actually occupy. So yes, we needed to distinguish reported from real, and "real" is the right
  one for a disk-usage map.
- **Pseudo-filesystems.** `/proc` and `/sys` are huge and virtual; walking them is the slow part of a
  root walk and pointless. Skip `/proc`, `/sys`, `/dev`, `/run` outright (`is_pseudo_fs`).
  *Considered* a `du -x`-style "don't cross filesystems" via `st_dev`, but rejected it: this machine
  has `/home` on a separate device (dev 56 vs `/`'s 38), so crossing-skip would hide the user's home
  at root — exactly the real storage they want to see. A pseudo-fs path list counts real mounts while
  dropping only the virtual ones.

---

## 2026-06-23 — A jump reveals the trail, not the deepest column

Clicking a favourite (or breadcrumb segment) to a deep location scrolled the columns hard right —
verified by instrumenting the reveal: opening a 6-deep path, `upper=1440`, viewport `page=922`, so
`scroll_to_end` landed at `value=518`, showing the *deepest* three columns and pushing the leading
directories (`/`, `home`, `<user>`) off the left. So you teleported somewhere and couldn't see how
you got there.

Split the reveal by *intent*. `go_to` now delegates to `navigate(target, Reveal, …)`: a **descent**
(drill-in, `cd`, back/forward, result/map selection — still `go_to`) reveals the **deepest** column
(the one you opened); a **jump** (`jump_to`, used by `NavigateTo` = favourites + breadcrumb) reveals
the **trail** by scrolling to the start (`scroll_to_start`), so the leading directories are in view.
A path that fits is fully shown either way; only deep jumps differ. Init still uses `go_to` (opening
*at* a dir is a descent — show its contents). Tiny change (one enum, two wrappers, one new scroll
helper); the column-building is untouched.

---

## 2026-06-23 — Columns hold a standard width again (stop the hexpand leak)

Resizable columns regressed the fixed width: columns shrank as more opened. Cause — the resizable
rework wrapped each column as `[content (hexpand) | handle]`, and GTK propagates a child's `hexpand`
flag *up* to a container that doesn't set its own. So the column root inherited `hexpand: true`, every
column hexpanded, and the stack shared the viewport width among them (narrower with each new column)
instead of holding `WIDTH` and scrolling. Fixed by setting `hexpand: false` *explicitly* on the column
root — an explicit value stops the upward propagation, while the content box still expands *within* the
column to keep the handle on the right edge. Columns now hold the standard width and the stack scrolls;
a manual drag still sets that one root's `width_request`, and since each new column is built with the
default, the width never transfers to children.

---

## 2026-06-23 — Undo re-decides too; the overwrite guard is now symmetric

Redo re-checked for overwrites but undo didn't — and undo's inverse for a move/rename is itself an
`mv` *back*, so undoing could silently clobber a file that had reappeared at the original location
(e.g. move `report.txt` out, make a new one, undo → the new one is gone). At least as reachable as the
redo gap (one fewer step), and the asymmetry is worst exactly when someone's undoing a mistake.

Unified the two ad-hoc kinds (`RedoKind`/`UndoKind`) into one **`OverwriteCheck`** carried per
direction (`redo_check`, `undo_check`): `Skip`, or `Targets(paths)` = the paths *that direction
creates*. `ActionUndo`/`ActionRedo` peek the top, run `OverwriteCheck::conflicts()` (the targets that
currently exist) and, if any, raise the same Replace/Cancel dialog (`UndoConfirmed`/`RedoConfirmed`
pop+run; Cancel leaves the entry on its stack). This also let me close the matching gap on **rename's
redo** (writes the new name) and **compress's redo** (recreates the archive) — both now `Targets`,
where before only paste/drop redo was guarded. The check is uniform: "does a path this direction
would create already exist?" — moves/renames in either direction set `Targets`, while
trash/`rmdir`/restore and a copy's trash-the-copies inverse are `Skip`. So the promise "the app never
silently overwrites on copy/move" holds forward, undo, and redo.

---

## 2026-06-23 — Favourites rail (left of the browser)

A narrow icon-only rail left of the browser with folder shortcuts: click to jump, right-click to
remove, and "Add to Favourites" (a directory's row context menu) → an **icon picker** (a popover grid
of our own symbolic icons) → committed. Persisted as `icon<TAB>label<TAB>path` lines under the XDG
config dir (`favourites.rs`; defaults to Home + Trash when absent). Trash points at
`~/.local/share/Trash/files` — a real path under `/`, so it navigates like any folder, which the
root-clamp made coherent (a favourite is just a saved jump target in the one tree; that's *why* the
root-clamp came first).

Layout: reused the results-pane trick — wrap `outer.last_child()`, but **horizontally**
(`[rail | browser]`) — so the rail sits left of the whole browser region (results + columns + map)
without caring which build assembled it. Gated on `console` (so it rides with the action bar / context
menu; the legacy terminal build has neither). The "Add" target is the *clicked* folder, carried in the
`Menu` output's `dir` field (the generic items send the column's dir; this one overrides it). Styled
to match the action bar.

Decisions: remove is right-click (cheap to re-add, so no confirm); the picker reuses the shipped icon
set rather than a free-form chooser (keeps favourites visually of-a-piece with the chrome). Persistence
is best-effort and tab-delimited — no serde, no schema to version, and a corrupt/half-written line just
drops.

---

## 2026-06-23 — Resizable columns (drag handle + double-click-to-fit)

Columns were a fixed `WIDTH`. Made each one resizable without converting the dynamic column stack to
nested `Paned`s: the column root became a horizontal box of [content (hexpand) | a thin
`.column-resize` handle], and the handle owns the inter-column separator (moved off `.column`), a
`col-resize` cursor, and two gestures — a `GestureDrag` that sets the column root's `width_request`
from the drag offset (clamped `MIN_WIDTH`..`MAX_WIDTH`), and a double-click that fits the column to
its content. "Fit" measures the **list view** directly, not the column, because the row scroller has
`hscrollbar Never` and doesn't propagate its child's natural width. The scroll/hover/click
controllers were all on the scroller/list/rows, not the root, so wrapping the root didn't disturb
them. (Fit reflects the widest *realised* row — virtualisation means off-screen rows aren't measured;
acceptable for "expand to read this.")

---

## 2026-06-23 — Root is the system root; navigation just jumps within one tree

The browser used to be rooted at the *start directory* (`path[0]`), so you couldn't go above where
you launched, and a "favourite" pointing elsewhere had no coherent home. Clamped the root to the
system root `/`: `NavState` now starts as `["/"]` with a single `/` column, and init expands to the
start directory by calling `go_to` (which builds the chain from the root). Because `go_to` already
chains from `nav.root()`, making `path[0]` always `/` means *every* navigation — breadcrumb, `cd`,
back/forward, a favourite — is just a jump to a point in the one tree, shown as the column chain from
`/` down. No new navigation machinery; the change is entirely in what the root *is*. Aligns with the
north star ("an explorer for the digital space that is your computer" — the whole space, not a
subtree) and is the enabler for favourites (next): a favourite is simply a saved jump target.

The CLI start arg now only chooses where the browser *opens*, not a boundary. Deep start dirs open
with several columns (the horizontal scroller reveals the deepest, as on any descent).

---

## 2026-06-23 — Rendered documents preview at 75% width + scroll

A PDF was fitted whole-page into the viewport like a photo — fine for an image, wrong for a document
you *read* (a tall page shrank to illegibility). Documents now show as a **column**: `DOC_WIDTH_FRAC`
(75%) of the pane width, centred, aspect-correct height, scrolling vertically when taller than the
pane. Generalised so the image page serves both: a `doc_aspect: Option<f64>` (height/width, `Some`
for a rendered doc, `None` for an image) drives one `layout_picture` used by render, pane-resize, and
pinch-zoom. Images keep their exact prior behaviour (fill + content-fit Contain + fit-at-zoom-1); the
mode difference is just alignment (a doc is `Center`/`Start`; an image `Fill`/`Fill`) and sizing
(75%·width·zoom vs. viewport·zoom). The pinch focal-anchoring from part 1 applies to both. Only PDF
is a rendered document today, but the seam is type-agnostic for future ones.

---

## 2026-06-23 — UI/preview polish (feedback round), part 1

A batch of small fixes from hands-on feedback:

- **Action-bar grouping.** A separator now sits between back/forward and undo/redo, so the bar reads
  as three groups: navigate · undo/redo · object actions.
- **Button affordances.** The header's icon buttons (action bar + view toggles) get a **hand cursor**
  (set in code via `set_cursor_from_name` — GTK gives buttons none, and its CSS has no `cursor`
  property) and a clearer **hover highlight** (`styles.css`), gated on `:not(:disabled)`.
- **Row highlight vs. line-height — drift made impossible.** The cross-modal hover (and cut/drop/
  search) backgrounds paint the row's body box, but the extra line-height was a *margin* on that box
  — *outside* the background — so the highlight left a gap top and bottom. Moved line-height into
  *padding* on the same box (a `.row-body` class), *inside* the background: every row-state highlight
  now fills the whole row, and the number lives once, in CSS. Structurally it can't drift again
  (padding is always covered by the box's own background). Padding stays on *our* box, never the
  GTK-owned `row` node (which would break virtualisation).
- **Pinch-zoom focal point.** The image preview's pinch zoom resized around the top-left, not the
  pinch point. Now each scale step reads the gesture's bounding-box centre, converts it to a fraction
  of the current content, resizes, then re-anchors the scroll adjustments to that fraction (deferred
  to idle so the new content size is laid out first) — so the point under your fingers stays put.

---

## 2026-06-23 — Redo re-decides a copy/move (closes the replay-overwrite gap)

The overwrite confirmation guarded the *forward* path but redo replayed the recorded command
verbatim — so: move A→B (no conflict, no prompt), undo, *something else* lands at B, redo → the raw
`mv` silently clobbered it. Replaying a command isn't the same as re-deciding an action.

Fixed by giving each `Reversible` a `RedoKind`: `Command` (replay `forward` verbatim — trash, mkdir,
rename, compress, which have nothing to clobber) or `CopyMove { srcs, dest }` (carry the *intent*).
`ActionRedo` now **peeks** the top; for a `CopyMove` it re-runs `overwrite_conflicts(srcs, dest)`
against the *current* filesystem and, if it now collides, shows Replace/Cancel — Replace sends
`RedoConfirmed` which pops and runs, Cancel leaves the entry on the redo stack (so a declined redo
isn't lost). No conflict (or a `Command` redo) pops and runs straight away (`redo_top`). The command
that runs is still the recorded `forward`; only the *decision* to run it is re-made. Peek-then-pop
(rather than pop-then-maybe-restore) keeps the stack correct when the dialog is cancelled.

The symmetric gap on *undo* (its inverse `mv` could clobber a file that reappeared at the original
location) is left for now — narrower, and the inverse is per-item to several parents rather than one
dest, so the check is messier; noted here so it isn't forgotten.

---

## 2026-06-23 — Overwrite confirmation: the one dialog we keep

Undo can't reverse a *silent overwrite* — a forward `cp`/`mv` that clobbered a same-named file
doesn't put the original in the trash, so there's nothing to restore (the snapshot-less limit noted
in the redo entry). The user's framing was the right one: the fix isn't to make undo magically
restore it, it's that **overwriting shouldn't happen silently**. So copy/move (paste *and* drag-drop)
now check, before running, whether any item would land on an existing entry (`overwrite_conflicts`:
`dest/<basename>` that already `exists()`); if so they raise a modal **Replace / Cancel**
(`adw::AlertDialog`) naming the collisions. Replace re-issues the op via a `*Confirmed` message that
skips the re-check (so no dialog loop); Cancel does nothing, and since a move only clears its held set
on success, a cancelled move keeps the set.

This is a deliberate exception to P8's "trash is reversible, so no confirmation" — and it *proves* the
rule rather than breaking it: confirmation is warranted exactly where the act **isn't** reversible.
Trashing asks nothing (it's undoable); overwriting asks (it isn't). The dialog's body even says so
("…can't be undone").

`adw::AlertDialog` is the adaptive, non-deprecated dialog (vs. the deprecated `MessageDialog`), but
it's gated behind libadwaita's `v1_5` feature, which `relm4`'s `adw` dep doesn't turn on. Enabled it
the same way the project already enables GTK 4.12: a direct `libadwaita = { features = ["v1_5"] }`
dep purely to flip the feature (Cargo unifies it into `relm4::adw`); we still use `relm4::adw`. The
system libadwaita is 1.7, so the 1.5 API is present at runtime.

---

## 2026-06-23 — Redo, and the scope question: undo is global, the transcript is per-directory

Asked for redo, plus: should undo/redo be per-directory like the log? **No — and answering it well
clarified the model.** The transcript and the undo stack look alike (both are command histories) but
sit on different axes. The transcript answers *"what ran here"* — spatial, genuinely per-directory
(P4), because a command is about its directory. Undo answers *"reverse my last action, wherever I
am"* — temporal, so a single **global** stack: Ctrl+Z means the last thing *I* did, not the last
thing that happened in this folder, and actions cross directories (a move/drag goes A→B), so no
directory owns the entry. Per-directory undo would reverse different things depending on where you
navigated and have nowhere to file a cross-dir move. The existing stack was already global (on
`App`), so this affirms rather than changes it — now documented in DESIGN P8.

**Redo restructured the model from "inverse only" to a reversible pair.** An undo entry was just the
inverse command; redo needs the forward too, so an entry is now `Reversible { forward, inverse,
write_dirs }` (one `write_dirs` — reversing touches the same places). Undo runs `inverse`, redo
re-runs `forward`, and the *same entry* moves between an undo and a redo stack rather than being
rebuilt.

The commit-on-success threading got more general and more correct. Instead of "push inverse on
success," the running command carries an `UndoCommit` (`Action` / `Undo` / `Redo`) applied in
`CommandDone` gated on the exit status:
- `Action` success → push to undo, **clear redo** (a fresh action starts a new branch); failure →
  nothing.
- `Undo` success → push to redo; **failure → back onto undo** (the world didn't change, so it's
  still undoable — important now that a cancelled polkit prompt is a likely failure).
- `Redo` symmetric.
This put-back-on-failure is why undo/redo issue *optimistically* (pop at click) yet stay truthful.
`Ctrl+Shift+Z` redoes (scoped to the browser like Ctrl+Z, so it doesn't shadow the input's text
redo); a redo button sits next to undo.

Verified: builds on all three configs, 27 tests green, launches clean. The overwrite-confirmation
(next) closes the "undo can't un-overwrite" gap by making overwrites non-silent in the first place.

---

## 2026-06-23 — Undo, as inverse commands (and: the elevation report was Unix semantics)

Two things from one report: "I deleted a padlocked file in ~/ without a pkexec box" and "we need
undo."

**The elevation wasn't broken — it's correct Unix semantics, no code change.** Whether you can
*delete/rename/trash* a file is governed by write permission on its **containing directory**, not on
the file. A padlock is `access::can-write` on the *file* (can't edit its contents); a read-only or
foreign-owned file sitting in `~/` (which you own) can still be removed, and `gio trash` — a move
within your home filesystem — needs write on the source dir and the trash dir, which you have. So no
elevation was *needed*, and forcing a prompt there would be wrong. `elevate_if_needed` already keys
on the right thing: the **parent** for trash/rename/move-removal, the **destination** for
copy/mkdir/compress. It fires in `/usr`, `/etc`, … (verified `can-write: FALSE`), not for a locked
file in your own home. The padlock is a *content-edit* heads-up; it doesn't imply deletion needs
root. The real answer to "it's gone and I didn't expect that" is **undo**.

**Undo = the inverse action as a command (P8), not a snapshot engine.** Each mutating action already
builds a shell command; undo just builds and runs the *reverse* one through the same path, so it
streams/records/reflects/elevates identically:
- move/rename → move each item back to its origin; copy → trash the made copies; new-folder →
  `rmdir`; compress → trash the archive.
- **trash → restore**, the awkward one. `gio trash --restore` takes only a `trash:///` URI, *not* an
  original path (verified: "Location given doesn't start with trash:///"), and `gio trash --list` is
  `uri<TAB>/original/path`. So the inverse is a POSIX `read` loop that matches each target's original
  path (robust to spaces/metacharacters) and restores its URI — looked up at restore time, since we
  don't learn the URI when trashing. (Also learned `/tmp` is a "system internal mount" gio won't
  trash to — orthogonal to us.)
- **Pushed only on success**, threaded *per command* (the completion future sends `PushUndo` when the
  forward exit is 0). So a failed or polkit-cancelled action leaves nothing to undo, and two quick
  actions can't swap inverses (the bug a single `pending_undo` cell would have had). Mirrors — but is
  cleaner than — the existing `clear_clipboard_on_success`.
- Surfaced as an actions-bar button (next to `< >`) and **Ctrl+Z scoped to the browser** (the key
  controller is on the columns scroller, so it doesn't shadow text-undo in the console input).

Known limit, documented: command-based undo can't resurrect data a forward `cp`/`mv` silently
*overwrote* — there's no snapshot. Typed commands aren't auto-undoable (you're driving the shell;
type the inverse yourself). Verified end-to-end by running the exact generated trash/move command
forms (with spaces in names) through a real round-trip, plus the unit tests on the inverse builders.

---

## 2026-06-23 — Sudo elevation: un-dropped, and shipped (the padlock made actionable)

We'd dropped in-app sudo elevation in the scope close-out earlier today; the user asked for it back,
so it's the one revived item. *Which layer gave:* the **scope decision**, not a principle — P8 always
implied it (the padlock *surfaces* write permission; elevation is the matching *action*), we'd just
judged it out of scope. The judgement was wrong for this user; the principle stands and now has its
action.

Design choices, all flowing from "actions are commands on one path" (P8) and the medium:
- **Trigger = the padlock signal, on the affected directory.** A mutating action checks
  `access::can-write` (exactly what the padlock reads) on the directory it *writes to* — the parent
  for trash/rename/move-removal, the destination for copy/mkdir/compress/move-addition — via a new
  `dir_user_writable` + `parent_dirs`. Absent attribute ⇒ assume writable, so we never prompt
  gratuitously. Read-permission elevation is deliberately out of scope: the padlock is about *write*.
- **`pkexec`, not `sudo`.** A Wayland GUI has no controlling TTY; `sudo` would block on an absent
  stdin, while a polkit agent prompts graphically. Verified on this box: `pkexec` present,
  `access::can-write` FALSE on `/usr` / TRUE on `$HOME`, `polkitd` running.
- **One uniform wrap: `pkexec sh -c '<cmd>'`.** A bare `pkexec <prog>` prefix can't carry the
  subshell `compress` builds (`(cd … && bsdtar …)`); wrapping the whole command in `sh -c` covers
  every action identically. The inner command keeps its `--` and per-path `shell_quote`, and the
  whole thing is one shell-quoted argument, so the P8 path-safety invariant survives the wrap. The
  command still flows through the *same* execution (`elevate_if_needed` only rewrites the string the
  action emits) — streams, records, reflects via monitors, like any command.
- **Cancellation is just a non-zero exit.** Dismissing the polkit prompt makes the command fail;
  since a move clears its held set only on success, a cancelled elevated move keeps the set. The
  error text streams to the log (reveal-on-output), so the user sees *why* nothing happened.

Wired into trash, paste (move/copy), drag-drop (move/copy), rename, new-folder, and compress. Builds
on all feature configs; the GUI click-through (a real polkit prompt) wasn't automated, but the
trigger signal and `pkexec` availability were verified directly on this system.

## 2026-06-23 — Scope decision: close out the roadmap, drop the deferred extras

With `libadwaita` theming done, we took stock and decided to **stop here on planned scope**: pursue
nothing further beyond what's shipped. The roadmap and backlog carried a long tail of "someday"
ideas; keeping them as open `[ ]` items misrepresents the project's state (it reads as unfinished
when it's actually at a deliberate resting point). So they're **dropped**, not deferred — removed
from the `README.md` roadmap (which is *current state*, no rejected paths) and recorded here:

- **Phase 4 graph navigation** (follow symlinks/tags/relations as columns) and **bookmarks** — the
  most ambitious "beyond trees" ideas; interesting, but not worth the build against current value.
  (Search, the third "beyond trees" item, *did* ship as the Phase-6 results view.)
- **Slim/transient shell prompt** — already obsolete once the console input became the prompt and
  the powerline carried the path; just never struck from the list.
- **Polish tail**: thumbnails / icon-theme integration, a dedicated "excellent highlighting" pass,
  the 1px-hairline divider trim, kinetic-speedup tuning, overscroll bounce (already dropped).
- **Collapsible JSON tree** — the pretty-printed + syntax-highlighted view is the intended
  structural preview; a full `GtkTreeListModel` tree isn't worth the widget build.
- **In-app sudo elevation** of actions and the **no-full-screen-TUI guard** — the padlock already
  surfaces write permission; elevation and a TUI guard are scope we're choosing not to take on.

Also tidied two stale checkboxes to match reality: the `euclio/fm` fork-vs-build decision (resolved:
build fresh + borrow) and Phase 6's header ("in progress" → complete; share-via was dropped earlier).
`BACKLOG.md` now reads as **clear**. This is the *experience → abstraction* loop applied to scope
itself: the project is at reflective equilibrium, and the docs should say so.

---

## 2026-06-23 — libadwaita theming: a proper Adwaita application foundation

The app already *used* Adwaita widgets (`adw::ApplicationWindow`, `adw::HeaderBar`), `StyleManager`
ForceDark, and Adwaita named colours throughout `styles.css` (`@view_bg_color`, `@accent_bg_color`,
`@accent_fg_color`) — but `main.rs` only ever called `gtk::init()`. **libadwaita was never
initialised.** `RelmApp::new` would have done it (via `relm4::init()` + an `adw::Application`), but we
build our own application for `NON_UNIQUE`, so the init was silently skipped — the Adwaita base
stylesheet that *defines* those named colours and backs `StyleManager` wasn't guaranteed loaded.

Fixed the foundation: `main.rs` now calls `adw::init()` (which also inits GTK, so it still precedes
`set_global_css`'s display need) and builds an **`adw::Application`** instead of a plain
`gtk::Application` (still `NON_UNIQUE`; `RelmApp::from_app` takes any `IsA<gtk::Application>`). That
makes it a real Adwaita app: the base stylesheet loads, `StyleManager` works (we keep ForceDark for
the Ghostty-dark surface), and the **system accent colour flows into `@accent_color`** — so the
existing accent-keyed CSS (match badges, selection) now tracks the desktop while staying dark.
Verified: launches cleanly on Wayland (no Adwaita/GLib warnings or criticals; runs the loop).

This closes the roadmap's `libadwaita` theming item — the last open piece we chose to pursue.

---

## 2026-06-23 — Markdown: don't render a bare bullet for an empty list item

`render_markdown` inserted the `"• "` (plus its leading newline) the instant a `Tag::Item` started,
so an item with no `Text`/`Code` event — an image-only item, or a genuinely empty one — left a stray
bullet on its own line. Buffered it instead: the bullet is held in a `pending_bullet` cell at item
start and *flushed* by the first thing that proves the item has content (a content insert, a nested
block, or a nested list); `End(Item)` drops it if nothing flushed it. Non-empty items render
identically (the flush reproduces the old newline-then-bullet order); empty ones now render nothing.
Cosmetic; closes the BACKLOG item.

---

## 2026-06-23 — Unify the preview floating-panel inset (reserve the panel height once)

`apply_content_inset` reserved the panel's height *three times* with drifting constants —
`text_view.top_margin` = `PAD + panel`, `image.margin_top` = `panel + PAD`, `icon.margin_top` =
`panel + PAD*2`. Worse, the reservation was per-named-widget, so any **new** page had to remember to
add its own margin — and the render spinner page I'd just added did exactly the wrong thing (no
inset; I'd hidden the bug by centring it). That's the smell the review named: a new page silently
renders under the panel.

Reworked it to reserve the height **once** (`inset = panel + PAD`) and apply it by *kind*, not by
name:
- the **text page** (the only one that scrolls *under* the panel) takes the inset as the text view's
  internal top margin, as before (realized-only, to avoid the `validate_onscreen` abort);
- **every other page** takes the inset as its widget top margin, applied by **walking the stack's
  pages** and skipping the text scroller — so image, icon, the spinner, *and anything added later*
  are covered automatically with no per-page constant.

`apply_content_inset` now takes `(stack, meta, text_view)` instead of the explicit
`(meta, text_view, icon, image)`; the `image_scroll` model field fell out as dead (the zoom gesture
uses the init-local). Builds on all three feature configs. Closes the BACKLOG inset item.

---

## 2026-06-23 — Dedup preview/column helpers (review #3)

Three duplications the review flagged, each a latent bug rather than mere noise:
- **`show_texture`** (`preview.rs`). The image and PDF branches both did `set_paintable` +
  `zoom.set(1.0)` + `set_size_request(-1, -1)` + `set_visible_child_name("image")`. Extracted one
  helper; it takes the widgets (not `&self`) because the PDF path calls it from its worker-completion
  closure, which holds clones.
- **`extension_of`** (`preview.rs`). `is_markdown`/`is_json` repeated the `basename → extension →
  ascii-lowercase → to_str` shape. One helper now returns the lowercased extension; both predicates
  read it.
- **`row_widgets`** (`column.rs`) — the important one. The row's positional sibling-walk
  (icon · name stack · lock · badge · arrow) was open-coded in `bind`, `name_stack`, *and*
  `row_badge`. Three independent copies meant reordering a row child would silently break badge
  refresh while `bind` still worked. Collapsed to a single `RowWidgets` resolver that all three read
  through, so the layout assumption lives in exactly one walk.

Pure refactor; builds on base / `console,syntax,treemap,pdf` / `terminal,syntax`, suite green. Closes
the BACKLOG dedup item.

---

## 2026-06-23 — Encode the type-follows-the-link invariant in one helper

Nine sites across `column.rs` open-coded `info.file_type() == FileType::Directory` (drill arrow,
the open/rename/launch file branches, the multiselect size tally, the `Selected` output, the header
tally, and the dirs-first sorter), plus one `== SymbolicLink` for broken-link detection. Every one
silently depended on a `GtkDirectoryList` property — it enumerates *following* symlinks, so a
working link reports its **target's** type (a link to a dir is `Directory`, hence drillable) and
only a *broken* link reports `SymbolicLink`. That invariant lived nowhere; it was folklore re-derived
at each site, so a reader couldn't tell the dir checks and the broken-link check were the same
assumption, and a future enumeration-flag change would have to be found in all ten places.

Captured it in two documented helpers in `util.rs` — `is_dir(info)` and `is_broken_link(info)` —
whose doc-comments state the follow-symlinks dependency, and routed all ten sites through them. Pure
refactor (no behaviour change, no principle moved — the design simply names what it relied on);
builds clean on base / `console,syntax,treemap,pdf` / `terminal,syntax`. Closes the BACKLOG item.

---

## 2026-06-23 — Render PDF off the main thread (P1: don't jank selection)

The PDF preview rendered poppler + cairo *synchronously on the UI thread*. Size-capped, but an
in-cap complex document still froze the frame on selection — and arrow-keying through a folder of
PDFs rendered each one in turn, a sustained stutter. That's a direct P1 (native feel) violation: the
central interaction (moving the selection) must stay smooth.

Moved the render off-thread, mirroring the treemap's `du` pattern (`gio::spawn_blocking` +
`glib::spawn_future_local` + a generation guard):
- **Split the render at the GTK boundary.** `render_pdf_first_page` (built the `gdk::Texture`
  inline) → `render_pdf_pixels(&Path) -> Option<PdfPixels>` (poppler/cairo only — CPU work,
  returns owned `Vec<u8>` + dims, no GTK/poppler objects cross the thread) on the worker, and
  `pdf_texture(PdfPixels)` (builds the `MemoryTexture`) on the main thread. Building the texture from
  raw bytes on the main thread sidesteps any question of off-thread GTK-object construction.
- **A spinner placeholder.** A new "loading" stack page (centred spinner + "Rendering…", so the
  floating metadata panel can't occlude it — no inset needed) shows the instant a PDF is selected;
  it swaps to the rendered page when the worker returns.
- **A generation guard kills stale renders.** `render` bumps `render_gen` on every call; the PDF
  completion handler discards its result if the generation moved on — so arrow-keying never paints a
  page that's no longer selected (and a failed/encrypted PDF still falls back to the icon).

Honors P1; no principle moved (the design caught up to it). Closes the BACKLOG "render PDF off the
main thread" item. Verified: type-checks and the suite passes with `console,syntax,treemap,pdf`; the
worker/spinner interaction itself needs a display + a real PDF to see (not headless-testable).

---

## 2026-06-23 — Bound the search stdout read (close the last unbounded stage)

The results *model* was re-capped earlier, but the stage before it was still unbounded:
`read_stream_to_string` buffered a search subprocess's *entire* stdout into one `String`, and
`parse` then built a `ResultRow` per line into a `Vec` — both before the 5000-row model cap applied.
So `grep . /` could OOM at ingestion regardless of the model cap (the lesson from the re-cap entry,
finished one stage upstream).

Bounded the whole pipeline so no stage can blow up:
- **The read is byte-capped** (`MAX_SEARCH_BYTES` = 8 MiB). `read_stream_to_string` →
  `read_stream_capped`, returning `(String, truncated)`; on overflow it stops *and closes the pipe*
  (`stream.close`) so a still-running producer gets `EPIPE` and exits instead of blocking on a full
  pipe. A truncated read can stop mid-line, so the partial tail (after the last `\n`) is dropped
  before parsing.
- **`parse` stops storing past `MAX_ROWS`** but keeps counting, returning `(rows, total)` — the
  intermediate `Vec` is now bounded too, while the title still reports the true total.
- **Truncation is surfaced**: `SearchDone` carries `truncated`; the results title reads
  `N+ results (output truncated)` and the log summary matches, so a capped search is honest rather
  than silently partial.

Same reader is reused (capped) for stderr. Closes the BACKLOG "bound the search stdout read" item.

---

## 2026-06-23 — Removed stale HANDOFF.md

`HANDOFF.md` (from `52082ea`) was a handoff for two "feel" features — the treemap **zoom animation**
(since **implemented**, DESIGN P7) and the browser **scroll bounce** (since **dropped**, a
deliberate scope call). Both subjects are resolved, and open work now lives in `BACKLOG.md`, so the
doc was obsolete. It was already deleted in the working tree; committed the removal.

---

## 2026-06-23 — Added BACKLOG.md (durable handover of open follow-ups)

The post-review follow-ups were only in the ephemeral in-session task list, which doesn't survive
into the repo or a fresh session — a weak handover. Captured them in a committed `BACKLOG.md`
(perf/robustness: bound the search read, off-thread PDF; maintainability: dedup helpers, unify the
preview inset, encode the symlink-follow invariant; optional: empty-bullet fix, collapsible JSON
tree), each pointing back to its `LOG.md` rationale. README's status block now links to it. The
three-doc model gains a fourth: README = current state, DESIGN = principles, LOG = history,
**BACKLOG = open work**.

---

## 2026-06-23 — Doc reconciliation (review findings #4/#5)

The review found the docs out of sync after ~20 commits advanced the project through Phase 6:
- README's top **Status** block still said "Phases 0–1 done … Next: Phase 2 leftovers" — rewrote it
  to the current state (Phases 0–6 implemented; rich preview, console + search badges, treemap,
  symlinks, terminal; Phase-4 insight features the open frontier).
- DESIGN's Phase-6 paragraph said "**Status: in progress**" while its closing line said "Phase 6 is
  complete" — set the status to **implemented**.
- **share-via** was "complete (dropped)" in DESIGN but an open "[ ] (postponed)" item in README —
  reconciled to **dropped** in both.
- Fixed a stale **Alt → Ctrl** drag-copy modifier in DESIGN and three code comments (the code uses
  `CONTROL_MASK`; the comments predated the Alt→Ctrl switch).

---

## 2026-06-23 — Code-review fixes: PDF size cap + preview inset retry on map

Two preview robustness fixes from the review:

- **PDF size cap.** poppler renders synchronously on the main thread; unlike the image path (capped
  at `MAX_IMAGE_BYTES`) the PDF branch had no cap, so a huge/hostile PDF would freeze the UI. Gate
  it on `size <= MAX_PDF_BYTES` (100 MB) → over the cap shows the icon. Off-thread render is a
  tracked follow-up.
- **Inset retry on realize.** `apply_content_inset` skips the text-view top margin while the view is
  unrealized (setting it then trips the GtkTextView validate-onscreen assertion). The only retry was
  an unrelated resize, so the *first* preview shown before realization could render with its top
  behind the floating panel. Added a `connect_map` handler that re-applies the inset once the view
  maps — the realization event itself, not a side effect of resizing.

---

## 2026-06-23 — Code-review fix: re-cap the results model (virtualisation ≠ unbounded)

Review caught a regression from the GtkListView rewrite: I'd removed the 5000-row cap believing
virtualisation made it unnecessary. It doesn't — virtualisation bounds the *widgets*, not the
*model*: `set_rows` still allocates a `ResultObject` per row into the `ListStore`, and `parse` builds
a `ResultRow` per hit, all synchronously on the UI thread. A match-everything search moved the freeze
from rendering to ingestion. Restored the cap at the model layer (first `MAX_ROWS` = 5000, with an
`N of M results` note) and corrected the README/DESIGN "no cap" wording. The lesson: a virtualised
view only fixes the render layer; backpressure on an unbounded data source has to be at the data
layer. (Bounding the upstream stdout read — `read_stream_to_string` buffering the whole search output
— is a tracked follow-up.)

---

## 2026-06-23 — PDF document preview (poppler)

PDFs preview as their rendered first page (behind a `pdf` feature, since it needs the poppler-glib
system library). `render_pdf_first_page` opens the doc (`poppler` crate — the old 0.6 binding, the
only one on crates.io; its cairo-rs unifies with gtk4-rs's 0.20), renders page 0 onto a cairo
`ImageSurface` at a scale targeting ~1600px on the long edge, and wraps the surface bytes in a
`gdk::MemoryTexture` (cairo ARGB32 = BGRA-premultiplied on little-endian). It reuses the **image**
page, so a PDF is **pinch-zoomable** for free. Any failure (not a PDF, encrypted, broken) falls
through to the icon. Enabling `render` on the poppler crate was required (its `Page::render` is
feature-gated). `run-map` now includes `pdf`. Verified: a real PDF rendered to a 1131×1600 texture,
no crash; base builds (no `pdf`) unaffected.

This completes preview steps 4–7 (Markdown, JSON, broad-language highlighting, PDF, pinch-zoom).
A code review of the whole run is next.

---

## 2026-06-23 — Pinch-to-zoom for image previews

Image previews can now be pinch-zoomed (touchpad). The picture lives in a ScrolledWindow (so it
pans when enlarged); a `GtkGestureZoom` captures the base zoom on gesture-begin and, on
scale-changed, sets the picture's size request to `viewport × zoom` (clamped 1–8×) — at 1.0 it
clears the request and just fits. A new image resets to fit. The floating-meta inset now applies to
the image *scroller* (not the picture inside it), so a zoomed/panned image stays below the panel.
(The gesture itself can't be driven in a headless smoke test; verified the image page renders
through the new scroller without crashing.)

---

## 2026-06-23 — Broad-language highlighting: shebang fallback

GtkSourceView already highlights ~all the languages it ships, via
`guess_language(filename, content_type)` — so "broad" was mostly already there. The real gap was
**extensionless scripts** (a `bin/deploy` with no `.sh`): with no telltale name and a generic text
content-type, nothing matched. Added a `shebang_lang` fallback — parse the `#!` line (handling
`/usr/bin/env interp`), map the interpreter to a GtkSourceView language id (sh/python3/js/ruby/
perl/lua/php/awk/tcl/r), and use it when the name/content-type guess comes back empty. Verified an
extensionless `#!/usr/bin/env python3` script highlights as `python3`.

---

## 2026-06-23 — Structural preview: pretty-printed JSON

JSON files are pretty-printed (`serde_json` parse → `to_string_pretty`) before being shown, then
syntax-highlighted as JSON by the existing GtkSourceView path — so a minified blob becomes a
readable, indented, coloured structure. Invalid JSON falls through to the raw-text path. This is the
*minimal-custom-code* reading of "structural JSON": indentation + highlighting, near-zero widget
code. A fully **collapsible tree** (expand/collapse nodes) would be a sizeable `GtkTreeListModel` +
`ListView` build — deferred as a possible follow-up if the interactivity proves worth it. Verified:
a one-line minified object rendered as 15 indented lines, no crash.

---

## 2026-06-23 — Structural preview: rendered Markdown

Markdown files now render as styled text rather than raw source. `pulldown-cmark` (small, pure-Rust,
default-features off) walks the document and we insert into the preview's existing text buffer with
`TextTag`s — headings (bold + scaled), strong/emphasis, inline code and code blocks (monospace +
tinted, indented), lists (bulleted, nested-indented), blockquotes (indented + dim italic), links
(accent + underline), and rules. Reusing the text view means it scrolls and honours the floating-
meta inset for free; block layout is the text view's job, we only insert + tag. In the `syntax`
build the source buffer's language is set to `None` first so GtkSourceView doesn't fight our tags.
Verified on README.md (~24k chars rendered, no crash). JSON is the next commit.

---

## 2026-06-23 — Command replay: ↑/↓ recalls the directory's history

↑ in the input now brings back the previous typed command (newest first), ready to submit; ↓ walks
back toward newer and past the newest restores the live draft. Per-directory (reusing the same
history that feeds autosuggestion), reset on a directory change and on any edit. ↑/↓ still drive the
completion dropdown when it's open — recall only kicks in when it isn't.

The fiddly bit was the interaction with completion: setting the recalled line would normally re-pop
the dropdown, and then the next ↑ would navigate *that* instead of recalling further. Fixed with a
new `Completer::set_line` that replaces the input under the `applying` guard (so `on_changed`
skips it) and dismisses any suggestion. The index transitions (↑/↓/draft, clamping at the oldest)
are a pure `recall_step` fn with unit tests, since the keystroke path is hard to drive in a test.

---

## 2026-06-23 — Autocomplete dropdown left-aligns with the token

The dropdown still appeared at the line start, not the word being completed — even though
`point_at` computed the right anchor x (verified: token after `cd ` → x=26). The cause was
GtkPopover: it *centres* on the pointing-to rect, and a wide dropdown centred on a left-ish token
clamps its left edge to 0 (the line start). Fix: give the dropdown a **fixed width**
(`POPOVER_WIDTH`, content ellipsised so it can't grow past it) and make the pointing-to rect that
same width — so the popover's centre lands half a width right of the token, leaving its left edge
exactly at the token. (Measuring the popover to size the rect didn't work — it reports 0 before
realization.)

---

## 2026-06-23 — Search results routed into the browser (directory badges)

Built the "results into the browser" idea. The objection that motivated the design — *you can't
highlight matches across many folders at once* — is right, and the resolution is to not try:
instead of a global highlight, a search builds a **queryable index** once (a `SearchHits` of matched
paths + a per-ancestor `subtree` count map), shared with every column. Each column consults it **per
visible row** in `bind`/refresh — a directory shows an accent pill counting the matches in its
subtree, a matched file gets a faint accent wash — so a column only ever marks what it's showing.
No cross-folder concurrency to reconcile; the badge trail simply leads you down to the hits.

Tied to the results pane's lifetime (as agreed): the index is built on `SearchDone` (capped at
200k results — beyond that the ancestor walk isn't worth it and badges aren't useful guidance) and
**cleared on `CloseResults`**, each followed by a broadcast `RefreshSearch` so realized rows update;
newly-bound rows (as you drill) read the index in `bind`. The flat virtualised list stays the
launchpad; the badges add orientation — complementary, which is why the `GtkListView` rewrite wasn't
wasted.

Mechanics: a hidden badge `GtkLabel` per row (between the lock and the drill arrow); the `search`
field/badge/`apply_search_marks` are non-gated (empty + invisible in non-console builds), while the
`RefreshSearch` input and `row_badge` lookup are `console`-gated (search only exists there). Verified
against a `grep` in the repo: the root column's `src` directory badged `count=231`, no crash.

---

## 2026-06-23 — Symlinks are recognised and marked

Symlinks were a gap — the `standard::is-symlink` attribute had even been dropped during the perf
pass (nothing consumed it). Re-added `is-symlink` + `symlink-target` to `DIR_ATTRS` (no measurable
load cost — verified on `/usr/bin`'s ~3.3k entries with many links: 72→70 ms).

Empirically checked how GIO surfaces them through the default (follow) enumeration: a working link
reports its *target's* type (so a link to a dir is already drillable, a link to a file previews),
while a **broken** link reports `type == symbolic-link` — that's the broken tell. So:
- The column row italicises a link's name (`.symlink`) and sets a `→ target` tooltip; a broken link
  is additionally dimmed (`.broken-symlink`) and its tooltip says `(broken)`. Classes/tooltip reset
  on recycle.
- The preview shows a **Link target** metadata row, read via a separate `NOFOLLOW` lstat (the main
  render query follows the link, so it describes the target, not the link).
- `symlink_target()` is only called when `is_symlink()` — calling it otherwise trips a GLib-GIO
  CRITICAL ("should not be reached"); verified none appear.

Verified against a scratch dir of links (dir/file/broken): all three detected correctly
(`broken=true` only for the dangling one; real files not flagged), no crash, no criticals.
Following links *as graph columns* (`beyond trees`) stays a separate Phase-4 idea.

---

## 2026-06-23 — Results pane is a virtualised GtkListView (no row cap)

The results pane was a `GtkListBox`, which builds a widget per row and isn't virtualised — so a
match-everything search would freeze/OOM, which the input-hardening batch had stopgapped with a
5000-row cap. Rewrote it as a `GtkListView` over a `gio::ListStore` of a small `ResultObject`
GObject wrapper + a `SignalListItemFactory` + `SingleSelection`: only on-screen rows are
materialised, so the cap is gone and a million-hit search fills the pane smoothly. (Verified: a
`grep` returning hundreds of matches drove ~205 `bind` calls, not one-per-result — virtualisation
confirmed — with no abort.)

Behaviour preserved: single-click activation steers the browser, the title shows `N results`, the
public API (`new`/`set_rows`/`clear`/`parse`/`ResultRow`) is unchanged. **Zebra striping dropped:**
`:nth-child` can't address virtualised, recycled rows, and styling the row node fights
virtualisation — so, like the columns (which also don't stripe), selection + hover carry the
affordance. Remaining bound on a giant search is now the unbounded stdout read + parse (proportional
to grep's output), not widget building — a deeper follow-up if it ever bites.

---

## 2026-06-23 — Action-bar icons one step smaller

Shrunk the leftmost header buttons (nav + object actions) to match the view toggles: 14px symbolic
icon + tight padding, min-size released (`.action-bar button`). The two header groups now read at
the same lighter weight.

---

## 2026-06-22 — Fix: preview crash (GtkTextView validate_onscreen abort)

Running the app and selecting a text file aborted hard:
`Gtk:ERROR ... gtk_text_view_validate_onscreen: assertion failed: (priv->onscreen_validated)`.

Cause: the floating-panel inset (batch 2) made the preview text view's `top_margin` *dynamic*
(`apply_content_inset` set it from an idle / the resize hook). Setting `top_margin` on a
`GtkTextView` while it is **not yet realized** leaves its line layout unvalidated and trips GTK's
`validate_onscreen` assertion. (The original code only set the margin once at construction — before
realization is fine; *re-setting* it later, pre-realization, is not.) A second, coupled bug:
setting `top_margin` can add a vertical scrollbar → the viewport width changes → the `page-size`
resize hook fires → it set the margin again → an endless re-apply loop (observed ~60×/frame).

Fix: set the text view's `top_margin` only when it's **realized**, and only when the value
actually **changes** (idempotent — breaks the feedback loop); the resize hook now defers to idle so
it can't mutate margins re-entrantly inside the allocation pass it fires within. The first preview
gets tucked when the page-size hook fires post-realization. Verified: the inset applies exactly
once (`8 → 116`), no loop, no abort, across repeated runs.

**Process lesson (the reason this shipped):** my "smoke test" was `timeout 5 cargo run …`, but a
fresh `cargo run` *recompiles* this GTK crate for longer than 5 s, so the timeout was killing the
**compile** — the binary never launched and the window never opened. Every "smoke clean" this
session only proved "compiles + tests pass," never real rendering. Correct method, now used:
`cargo build` first (no timeout), then run the **prebuilt** binary under a timeout, and grep for
`Bail out!`/`assertion`/`ERROR` (not just `panic`/`CRITICAL`). Recorded so it isn't repeated.

---

## 2026-06-22 — Code-review batch 8: icon fallback (no stale recycled icon)

Since we dropped `standard::icon` from `DIR_ATTRS` and derive the row icon from `fast-content-type`,
`icon_for` could return `None` if that attribute was ever absent — and `bind` only set the icon when
`Some`, so a recycled `GtkListView` row would keep the *previous* item's icon. `icon_for` now always
returns an icon (a generic `text-x-generic` fallback when the attribute is missing), and `bind` sets
it unconditionally. Near-unreachable in practice (the fast type is essentially always present), but
it removes a latent wrong-icon-on-recycle bug and the conditional set.

---

## 2026-06-22 — Code-review batch 7: input hardening (caps + clipboard sanitize)

Three local-DoS / safety findings from the security angle. Threat model is a hostile or accidental
input the user browses, not a remote attacker:

- **Image decode cap.** `Texture::from_file` decoded any browsed image on the main thread; a
  multi-GB file froze/OOM'd it (the text path was already capped at 256 KB, the image path wasn't).
  Skip decoding past `MAX_IMAGE_BYTES` (64 MB) → show the icon. Pixel bombs (tiny file, gigapixel
  surface) aren't caught by a byte cap, but GTK ≥ 4.20 decodes in glycin's sandboxed, memory-limited
  loader, which is the backstop there.
- **Search result cap.** The results pane is a non-virtualising `GtkListBox`; a match-everything
  search would build a widget per hit → freeze + OOM. Cap materialised rows at 5000 and show
  `N of M results` (stored rows stay aligned with built widgets, so activation indices are correct).
- **Clipboard sanitize.** A directory name may legally contain a newline; copying its path verbatim
  and pasting into a terminal would execute the trailing segment. `copy_path` now strips control
  characters — they never belong in a real path, so the clipboard content is safe to paste anywhere.

---

## 2026-06-22 — Code-review batch 6: incremental column header

The coalescing fix had bounded the header recount to ~once per load-settle, but it was still a full
O(n) scan each time it ran. Made it genuinely incremental: a `HeaderCounts {dirs, files, size}`
tally is seeded once and updated from the `items-changed` deltas — on the append-only load path
(`removed == 0`) each burst folds in only its `added` items (O(added)), and a full recount runs
only on a *removal* (filter toggle / deletion — rare), which also re-syncs the tally to truth so
drift can't accumulate. The same fold (`add_to_header`) feeds both the incremental add and the
recount, so they can't disagree. The reselect scan stays coalesced into the idle (it's genuinely
O(n) and order-dependent); only the header moved out of it. Net: the header is now O(added) on the
hot path instead of O(n)-per-settle.

---

## 2026-06-22 — Code-review batch 5: hover efficiency (target the owning column + cache map index)

Two per-event/per-frame costs the review's efficiency angle flagged on the hover path:

*Targeted, not broadcast.* `AppMsg::Hover` sent `SetHover` to **every** column, each walking its
visible rows toggling CSS — including columns that can't contain the path. A hovered entry is a row
in the column whose directory is its *parent*, so we now resolve that one column (by matching
`path.parent()` against `nav.path`) and send the highlight only there, clearing the previously-
hovered column (tracked in `last_hover_col`). On genuine cross-row pointer travel this drops from
O(columns × rows) CSS churn per crossing to one column's row-walk.

*Index, not path, per frame.* The treemap's static-layer snapshot found the hovered cell with an
O(n) `PathBuf` compare **every frame**. The hovered path is now resolved to its `nodes` index once
(in `set_hover`, and re-resolved in `set_nodes`), so the per-frame draw looks the cell up by cheap
index equality (`nodes.get(i)` guards a stale index). Same fix family as the base-layer cache: the
per-frame draw scales with what changed, not with the directory size.

---

## 2026-06-22 — Code-review batch 4: maintainability cleanups

No behaviour change — paying down the smells the review's maintainability/altitude angles found:

- **Treemap cache owns its invalidation.** The three base-layer mutators each hand-cleared
  `base_cache`; a future 4th would forget and ship a stale render node. Funnelled through one
  `invalidate_base()` (documented: call it for nodes/selection/overlay/message, never for hover).
- **`render_static` doc/attr.** Removed a stale one-line doc left above the new doc block, and a
  now-dead `#[allow(clippy::too_many_arguments)]` (the fn dropped a param and is under the lint's
  threshold — confirmed clippy-clean on the treemap build).
- **Scroll-motion sentinel.** Replaced the NaN-initialised `(f64,f64)` "last position" + double-
  negative compare with an explicit `Option<(f64,f64)>` (`None` = first event), so the first-move
  semantics are stated, not riding on NaN-compare quirks a future simplifier could silently break.
- **One depth in the reselect handler.** `ColumnSelected` computed the keep/truncate depth as
  `index+2`/`index+1` in two places (column list vs `nav.path`); derived it once so they can't desync.

---

## 2026-06-22 — Code-review batch 3: `--` end-of-options guard on action commands

The security angle flagged a hardening gap: GUI actions build shell commands by interpolating
`shell_quote`d paths, which correctly blocks *injection* (a filename like `$(reboot)` is passed
literally) — but single-quoting does **not** stop a path beginning with `-` from being parsed as an
*option*. A file literally named `-rf`, `--`, or `-i` reaching `mv`/`cp -r`/`mkdir`/`gio trash`/
`bsdtar` is argument-confusion (e.g. `mv '-rf' dest` treats `-rf` as flags). Added `--` before the
path operands in every action command: paste (`cp -r`/`mv`), drag-drop move/copy, rename (`mv`),
create-folder (`mkdir`), trash (`gio trash`), and compress (`cd --` + `bsdtar … --`). Threat model
is local (a malicious filename in a browsed repo), severity moderate; this closes it. Path safety is
now a stated two-part invariant in DESIGN: quote every path **and** `--`-guard the operands.

---

## 2026-06-22 — Code-review batch 2: preview insets (image occlusion + measure timing)

The floating-metadata panel's content inset was set per-page, and the image page was missed: an
image rendered with its top behind the 95%-opaque panel (the text and icon pages were tucked, the
`picture` page wasn't). Extracted the inset to one `apply_content_inset(meta, text_view, icon,
picture)` that tucks all three pages — the scrolling text slides *under* the panel (top margin =
inset), the non-scrolling image and icon sit *below* it (same top margin, no occlusion).

Two timing fixes for the inset (it must equal the panel's rendered height, which depends on the
panel's allocated width via wrapping): the per-render sync now **defers the measure to idle**, so
it runs after the layout pass when the panel's width is known (the first preview otherwise measured
against a 0/fallback width); and a **resize hook** re-applies the inset when the pane width changes
(via the text page scroller's viewport-width signal — the same width-change signal the breadcrumb
uses), so a mid-preview resize that re-wraps the metadata no longer leaves the inset stale.

---

## 2026-06-22 — Code-review batch 1: explicit column reveal + pointer-gated hover suppression

A multi-agent review (focus: performance/stability, maintainability, security) flagged that two
recent fixes were the right behavior at the wrong altitude. Fixed both at depth:

*Reveal is descent, not geometry.* The `notify::upper` hook force-scrolled the columns to the
right edge on **every** width change — including column *removal* — so collapsing yanked the view
right; the earlier idempotent-reselect fix only dodged its symptom. Replaced it with an explicit
`reveal_deepest_column()` called only from the descent paths (`go_to`, and the drill-into-a-new-
directory branch of `ColumnSelected`). Collapse / deselect / file-select no longer touch the
horizontal scroll. The idle-deferred "scroll to `upper`" body (which waits out the layout race)
is now `util::scroll_to_end`, shared with the breadcrumb's reveal (which keeps its `notify::upper`
trigger — a breadcrumb *should* track to the current segment), killing a byte-for-byte duplicate.

*Hover suppression is for scrolling under the pointer.* The suppression flag was set on **any**
vertical-adjustment change, so a programmatic `scroll_to` (keyboard nav, or a breadcrumb / terminal
`cd` / map-driven selection) flipped the column into "scrolling" and emitted `Hovered(None)` —
clearing the cross-modal highlight and suppressing hover until the mouse next moved, even though
the user never scrolled. Gated suppression on the pointer being *inside* the scroller (tracked via
the existing motion controller's enter/leave): the crossing storm only happens under the pointer,
so a scroll with the pointer elsewhere is correctly ignored. The Wayland-gap fix (lift on motion,
not a timer) is unchanged.

---

## 2026-06-22 — Re-selecting the open directory is idempotent (no rebuild, no scroll jump)

Bug: in a deep path, selecting a file then clicking the current directory's row in its parent (to
get back to the map) jumped the browser left so the *parent* column was the rightmost — the
current directory scrolled out of view.

Cause: a click on an already-selected row is treated as "collapse onto this directory" and emits
`Selected{is_dir:true}`. The handler unconditionally **popped every column past the parent and
re-added the child** — so the already-open (and freshly loaded) directory column was torn down and
recreated. That re-add churned the scroller's content width, and the `notify::upper` reveal-right
hack fired against the transient layout and settled on the wrong column. (It also threw away the
loaded list and reloaded it async — exactly the cost we'd just optimized.)

Fix the cause, not the scroll symptom: re-selecting the directory that's *already* the next column
is now **idempotent** — keep that column, send it a new `Deselect` (clear selection in place,
programmatic so it doesn't echo as navigation), and collapse only columns *deeper* than it. No
teardown, no async reload, no width churn, so nothing moves. The normal drill-into-a-new-directory
path is unchanged. Debt paid down: a no-op interaction no longer does the most expensive thing.

---

## 2026-06-22 — Hover highlight kept up: cache the treemap's static cell layer

With scrolling fixed, *intentional* pointer movement revealed a different lag: the hover highlight
(list **and** map) trailed the pointer, with a visible catch-up delay. Cause: the treemap's
`render_static` re-rendered **every cell with CPU cairo on every frame** (`append_cairo` + a
`draw_cell` loop with per-cell fill, stroke, clip, and text). A hover changes one cell's state but
queued a full repaint of all of them — ~4.7k cairo cells for the example directory — which
saturated the main thread, so the map redrew slowly and the (cheap) list CSS updates queued behind
it. Both lagged for the one reason.

Fix: **cache the static cell layer as a GSK render node** (`base_cache`, keyed by size, drawn
without the hover) and, per frame, composite that cached node and redraw only the single hovered
cell on top. The base is rebuilt only when something *in* it changes — nodes, selection, overlay,
message — never on hover. Hovering is now one cached `append_node` + one `draw_cell`, independent
of directory size. (General lesson, same as the load fix: per-frame work must scale with what
*changed*, not with the whole dataset; a one-cell change shouldn't cost a full-map repaint.)

---

## 2026-06-22 — Hover suppression: resume on movement, not a timer (Wayland scroll gaps)

The scroll-jank fix (suppress hover while scrolling) still stuttered intermittently. Diagnosis
from use: on Wayland, libinput delivers scroll events with **gaps**, and the 120 ms timer that
cleared the `scrolling` flag expired *inside* a gap — re-arming the hover highlighter mid-scroll.
Its redraw stalled the next frames, so the scroll visibly stopped; then the next scroll event
arrived, set the flag again, and the cycle repeated — a stutter loop. So the timer was the bug,
not just a tuning value.

The flaw was conceptual: a *timer* infers "scrolling stopped" from the absence of events, but on
a lossy event stream absence is ambiguous. The signal that actually means "the user wants to
hover" is **the pointer moving** — and a row sliding under a still pointer is never that, however
long the scroll pauses. So suppression is now lifted only by genuine pointer movement: a motion
controller on the `ScrolledWindow` (whose *local* coordinates change when the pointer moves but
**not** when content scrolls under it — the viewport is fixed) clears the flag; the timer is
gone. A scroll step still sets the flag (and clears any stale highlight once). This also fixed
the principle: "suppress while scrolling" became "hover follows pointer movement," which is what
we meant all along.

---

## 2026-06-22 — Preview metadata floats over the scrolling content

The metadata panel sat in a vertical box *above* the text scroller, so the file scrolled in a
boxed region below it. Made the panel **float over the content** instead: the content stack now
fills the pane (a `GtkOverlay`), and the metadata panel is an overlay child pinned to the top,
**95% opaque**, so the text scrolls faintly *underneath* it while the panel stays put — a bit of
polish, and it reclaims the vertical space the panel used to occupy.

For the file not to start hidden behind the panel, the text view's **top inset tracks the panel's
height** (`sync_content_inset`, called whenever the metadata is rebuilt — it measures the panel's
natural height for the current width). So the first line sits just below the panel at rest, then
slides behind it as you scroll. The icon page's top margin tracks it the same way. The old
separator is gone — the panel carries its own bottom rule.

---

## 2026-06-22 — View toggles one step smaller

The three header view toggles (history · treemap · show-hidden) read a touch heavy at the
default header-button size. Made them one step smaller — smaller symbolic icon (14px) and tighter
padding, with min-size released so the button fits the content. Done via a single `view-toggles`
class on the linked container (styled in CSS) rather than touching each of the three
feature-gated `ToggleButton` call sites; they stay standard linked toggles, just smaller.

---

## 2026-06-22 — Smooth scrolling on large lists; copy-on-right-click with a "Copied" flash

*Scroll jank was the hover sync, not rendering.* With loading fixed, scrolling a big list was
still janky. The cause: each row has an `EventControllerMotion` that emits `Hovered` on
enter/leave for the cross-modal highlight — but **scrolling drags rows under a stationary
pointer**, and GTK synthesizes a crossing (enter/leave) for every row that passes under it. At
scroll speed that's a storm of `Hovered` events, each round-tripping to the app to `queue_draw`
the whole treemap *and* broadcast a `SetHover` CSS toggle to every column. So the highlight
machinery ran dozens of times per second mid-scroll. The intuition ("synced highlighting walking
a large tree") was right.

Fix at the root, generically: **hover is a pointer-*intent* signal, and a row sliding under a
still pointer isn't intent.** A column now tracks a debounced `scrolling` flag (set on every
vertical-adjustment change — which covers kinetic momentum too — and cleared 120 ms after the
last step); the motion handlers bail while it's set, and entering a scroll clears any stale
highlight once. No storm, no per-crossing redraws. Chosen over the alternative of *capping*
highlighting to the N largest treemap cells: that would have cut the per-event cost but left the
event storm (and the message/CSS churn) in place — a bandaid on a symptom rather than the cause.

*Copy-on-right-click.* The earlier "right-click → menu → Copy Path" was one click too many for a
one-item menu. Right-click now copies the segment's path **directly**; the tooltip advertises it
("…path… / Right-click to copy"); and a small **tooltip-styled "Copied" popover** flashes at the
pointer and fades after 900 ms (autohide off — it's a passive confirmation, not a menu, so it
neither grabs input nor dismisses on click).

---

## 2026-06-22 — Large directories load fast; copy a path from the breadcrumb

Loading and scrolling a big directory (reported on ~4735 files in a Rust `target/.../deps`)
was extremely slow. Measured rather than guessed — two independent causes, both addressed
generically:

*The attributes we ask GIO to enumerate are a cost.* `GtkDirectoryList` requested
`standard::icon` **and** `standard::content-type`, each of which forces GIO to compute the
*sniffed* content type for every entry. Benchmarking `enumerate_children` on the offending
directory: `name,type` = **16 ms**; `+icon` = **652 ms**; `+content-type` = **621 ms**;
every other attribute ≈ 5 ms. `content-type` wasn't even read in the column (only the preview
queries it, separately) — pure waste. Fix: request the cheap, name/extension-based
`standard::fast-content-type` instead and **derive the icon at bind time** with
`content_type_get_icon` (only for the handful of visible rows; a directory's fast type is
`inode/directory`, which already maps to the folder icon — no special case). Also dropped the
unused `is-symlink` and `owner::user`. Net enumerate: **~850 ms → ~70 ms (12×)**. The general
rule, now a principle: *ask GIO only for what we render.*

*An O(n²) hidden in a per-signal scan.* The async load delivers items in many bursts, firing
`items-changed` repeatedly, and the handler recomputed the header (O(n) scan) and re-applied
the desired selection (O(n) scan) **on every burst** — O(n²) overall, seconds of main-thread
jank that also blocked scrolling. Fix: coalesce that work into a single `idle_add_local_once`
guarded by a `Cell<bool>` flag (the same defer-to-idle pattern the completion code already
uses). The idle is lower priority than the load I/O, so a burst schedules the work once and it
runs after the burst settles — O(n) total. (The two fixes compound: 12× cheaper per item *and*
n× fewer scans.)

*Copy a path from the breadcrumb.* Typing out a deep path to run a command made the gap obvious.
Rather than a current-path-only button, the generic primitive: **right-click any breadcrumb
segment → "Copy Path"** copies *that* segment's absolute path — and since the deepest segment is
the current directory, that covers "copy the path I'm looking at" while also letting you grab any
ancestor. Each segment now also carries a **full-path tooltip** (useful on its own, and a hint
that the path is grabbable). Reuses the existing `context-menu` popover styling.

---

## 2026-06-22 — Batch: log record, autocomplete, results/preview (systematised)

A grab-bag of feedback, grouped by root cause rather than patched case-by-case:

*Log as a complete, readable record.* The `❯` prompt was **inside** the GtkSourceView buffer, which
threw off the shell lexer → no highlighting; moved `❯` to a separate label so the view highlights only
the command (also aligns the caret with the input). Searches now record a **summary line** (`N results`)
in the transcript — the command + outcome build history without opening the log. The repeat button is
now dim-but-visible (the hover-from-`opacity:0` was effectively invisible). (The "no history" report is
the per-directory model: a command logs in the directory it ran in; navigating via a result lands you
in another dir's empty log — now clearer with the visible summary.)

*Autocomplete correctness.* Directory-only commands (`cd`/`pushd`/`rmdir`, via `wants_directory`) pass
a `dirs_only` flag so completion offers only directories. The dropdown no longer pre-selects a row:
**Enter submits** the line unless you've arrowed into a choice (`accept_selected`), **Tab** always
completes (first if none selected), ↓/↑ start the selection.

*Results → preview.* A generic **busy spinner** in the seam bar shows while *any* command runs
(command count drives it) — feedback for slow greps. Results-row **selection** now beats the stripe
(`:selected` CSS). The empty-preview + no-scroll were one root cause: the text view lived inside the
*outer* ScrolledWindow, so `scroll_to_mark` couldn't move it and a short new file showed the old scroll
position (blank). Restructured the preview — fixed meta header + the text view in **its own scroller**
— so scrolling is native, scroll-to-line works, and new files start at the top.

---

## 2026-06-22 — Pre-release refinements: pane behaviour, preview scroll, repeat

A round of "feel" fixes ahead of the release review:

- **Transcript grows to fit, then scrolls.** Was a fixed-height (280) bottom-anchored pane; now the
  scroller uses `propagate-natural-height` + `max-content-height(280)` and the bottom-anchoring spacer
  is gone, so the log starts at the height of its first output and grows with more until it caps and
  scrolls (top-anchored).
- **Panes don't open unless they have something to show.** Removed both eager opens: the log opens
  only when a command produces *output* (`CommandOutput` → reveal), not on typing — so a silent
  command leaves it closed; the results pane opens only on a *well-formed* search (`SearchDone` with
  empty stderr), so an errored search routes to the log and **doesn't pop the pane** (and a clean
  search with zero hits still shows an empty list). Refines DESIGN P8: reveal is tied to output for
  *all* commands now, not just actions.
- **Preview scroll/highlight actually works.** It selected + `scroll_to_iter`'d before the just-shown
  view was laid out (a flash, no scroll). Now: a persistent highlight tag on the matched line +
  `scroll_to_mark` (which defers until the view is allocated), and the preview pane is shown *before*
  rendering. `ResultSelected` reordered accordingly.
- **Repeat button.** Each transcript command row gets a `view-refresh` button (revealed on row hover)
  that re-runs it through the same `on_submit` path as typing + Enter; the Console now holds
  `on_submit` as an `Rc<dyn Fn>` so both the input and the buttons share it.

---

## 2026-06-22 — Results: errors → log, scroll preview to the hit

Two refinements from use:

- **stderr vs stdout.** A search ran `STDERR_MERGE`, so an error (e.g. grep in a bad dir) became a
  bogus result row. Searches now use `STDERR_PIPE`: the future reads **stdout** (→ results) and
  **stderr** (→ transcript, revealing the log) separately, so the list holds only real hits (empty on
  no matches) and errors land in the log where expected. (Content-routing, not exit-code — `grep`
  exits 1 on "no matches", which isn't an error.) Searches now resolve on completion via two reads
  rather than streaming, so dropped the `SearchOutput` message.
- **Scroll to the hit.** Clicking a grep result now opens the file *and* scrolls the preview to the
  matched line and selects it — `ResultSelected` carries the line; `PreviewMsg::ShowAt` renders then
  `scroll_to_line` (select the line + `scroll_to_iter`, deferred to idle). The preview now keeps its
  text view to do this.

---

## 2026-06-22 — Search → results view (last Phase-6 block)

The results pane, the last block before first release. Routing decision (with the user): **auto-route
recognised search tools** (`grep`/`rg`/`ag`/`find`/`fd`, plus a `glob <pat>` → `find . -name` convenience)
rather than a separate search field — the command line stays the one interface (P4/P5). The command is
still **echoed + recorded** (history/autosuggest), but its **output routes to the pane**, not the
transcript: detected in `RunCommand` by the first token; the spawn future emits `SearchOutput`/`SearchDone`
instead of `CommandOutput`/`CommandDone`; output accumulates in `Search{query,base,buf}` and is parsed on
done. New `results.rs`: pure `parse()` (grep `path:line:text` → row; else a bare path; resolved against
the search dir — tested) + a `Results` widget (striped list, header with a close button). Laid out by
**wrapping the browser area in a vertical Paned** (results on top, hidden until a search; resizable).
**Selecting a row steers the browser** — `ResultSelected` does `go_to(parent)` + `SelectChild` + preview
(or `go_to` for a directory). Closing clears it. New principle in DESIGN: search results are a *second,
transient view of a set of paths* that drives navigation. This closes Phase 6 (share-via dropped).

---

## 2026-06-22 — Code review of the console-input feature; acted on findings

Ran the independent multi-agent review over the autocomplete + history + syntax work (`51b8c34..HEAD`).
Most flagged "correctness" candidates were **refuted** on inspection: the byte-offset slices
(`c[token.text.len()..]`, `line[text.len()..]`) are safe because `starts_with` guarantees the offset
is a char boundary; ghost text can't reach a submitted/recorded command because Enter `dismiss()`es
(strips the ghost) before reading the buffer; `create_tag("ghost").expect()` is on a fresh buffer;
`pick_scheme` is cfg-gated. Acted on the real ones:

- **Stale ghost across navigation**: a path ghost is resolved against the shown directory, so it goes
  wrong if you navigate elsewhere while it lingers. The Console now holds the `Completer` and
  `dismiss()`es it in `set_dir` when the directory actually changes.
- **Duplicated sh source-buffer setup** (input + `command_entry`): factored a `sh_buffer()` helper
  (language + scheme + highlight).
- **DESIGN.md** updated: added the "input is an assisted command line" principle (live completion +
  history + highlighting) and marked autocomplete/syntax done in the Phase-6 status.

Noted but not changed (acknowledged trade-offs): a `GtkSourceView` per transcript command line is
heavier than a label (the price of highlighting); `history` and `transcripts` are parallel per-dir
maps with different eviction (benign divergence).

---

## 2026-06-22 — Completion fixes: re-entrancy crash, anchor, history highlighting

Feedback + a runtime bug from the highlighted input:

- **GtkSourceView warnings/assert** ("invalid iterator", "start_offset < end_offset"). Cause: the
  ghost-text buffer edits ran *inside* the `changed` emission, re-entering the highlight engine and
  invalidating its iterators; plus an empty insert (a candidate equal to the token) tripped its
  assert. Fix: `on_changed` now **defers** the recompute to an idle tick (coalesced, guarded), so we
  never edit the buffer mid-emission; and `apply` skips empty inserts.
- **Dropdown anchor**: it sat at the token start; now it anchors at the **fragment being completed**
  (the basename after the last `/`), so it lines up with what you're typing. Added a `min-width` so a
  short candidate can't collapse the box onto the text.
- **History highlighting**: transcript command entries (`❯ …`) are now a read-only `GtkSourceView`
  (shell language + scheme, background dropped via `.command-view` so only token colours show),
  matching the input — gated on `syntax`, label fallback otherwise.

---

## 2026-06-22 — Input syntax highlighting (GtkSourceView)

The console input is now a `GtkSourceView` with the **shell** language + the app's dark scheme (gated
on `syntax`; plain `TextView` fallback, so `console`-without-`syntax` still builds). Reused the
preview's scheme picker (`preview::pick_scheme`, now `pub(crate)`). Everything downstream keeps
working through the `gtk::TextView` base — the completer takes the upcast view, the ghost tag is a
buffer tag. One interaction: syntax highlighting adds its own tags, which could repaint the dim ghost
text; fixed by bumping the ghost tag to top priority before applying it. Completes the
autocomplete + syntax-highlighting feature set (live completion, history autosuggest, highlighting).

---

## 2026-06-22 — History autosuggestion (same surface)

Folded per-directory command history into the completion surface, as scoped. The `Completer` now
merges, ahead of token completions, this directory's past **typed** lines that extend what's typed
(most-recent-first, deduped) — both kinds are just `Candidate { display, insert, finish, chain }`
("insert this remainder at the cursor"), so history and completion share the ghost/dropdown machinery
for free. Source: a new per-directory `History` map (`Rc<RefCell<HashMap<dir, Vec<String>>>>`) the
Console writes on submit via `record_history` — gated to **typed** commands only (`reveal=true`), so
action-issued `gio trash`/`cp`/`mv` don't pollute suggestions; capped at 200/dir, consecutive dups
coalesced. Next: input syntax highlighting.

---

## 2026-06-22 — Autocompletion reworked to live ghost text + dropdown

Feedback: the Tab-only popup wasn't the wanted interaction. Reworked to **live, as-you-type**
suggestions in a new **`completion.rs`** `Completer` (the GTK UI/state; `complete.rs` stays the pure
candidate logic): on every text change, one match shows as **ghost text** (a dimmed in-buffer tag,
cursor kept before it) accepted with **Tab**; several show in a **dropdown** anchored at the token,
moved with **↑/↓**, accepted with **Enter/Tab** or a click; **Esc** dismisses. Enter accepts the
dropdown but a lone ghost is Tab-only (Enter submits, after stripping the ghost so it's never run).
Completing a directory chains into its contents; a finished item adds a space and stops.
Implementation notes: ghost text lives in the buffer (dimmed tag, bounded by marks) and is stripped
before each recompute and before submit; an `applying` flag guards the re-entrant `changed` our own
edits cause; suggestions only show with the cursor at end-of-line. Dropped the now-unused
`common_prefix`. The history autosuggest will reuse this same surface next.

---

## 2026-06-21 — Console autocompletion (paths + command names)

Tier-1 completion, the cheap high-value slice we scoped (paths + command names now; flags later via an
optional carapace layer). Pure logic in **`complete.rs`** (tested): `token_at` finds the word under the
cursor + whether it's command position; `candidates` returns command names (PATH executables +
`cd`/`export`/`unset`, scanned once and cached) in command position, else filesystem entries relative
to the directory (`~` and hidden-aware, dirs keep `/`); `common_prefix` for the Tab fill. The UI lives
in `console.rs`: Tab on the input → one match fills in (trailing space), several fill the common prefix
and open a non-autohide popover (so you can keep typing to narrow) listing basenames, click to pick;
Esc dismisses. The completion resolves relative paths against the console's current dir (now an `Rc`
so the key handler can read it). Next: history autosuggestion, then input syntax highlighting.

---

## 2026-06-21 — Revert custom toggle styling → standard component (HIG)

The accent/dim styling was *worse*. Pulled it out and went back to the **standard** GtkToggleButton in
a **linked** header-bar group, with no custom CSS — the conventional GNOME pattern. Per the
[GNOME HIG buttons page](https://developer.gnome.org/hig/patterns/controls/buttons.html), a toggle's
state is the theme's **"pushed in" (set) / "popped out" (unset)**, and *"linked toggle buttons are
primarily used to fit an option into a relatively short space, such as a list row or header bar"* —
exactly this case. Which layer gave: the **design** (custom styling was the wrong call; the standard
component conveys state conventionally — don't repaint it).

---

## 2026-06-21 — View-toggle state legibility

Feedback: an *inactive* (dark/flat) toggle read like a *pressed* (active) one — the default
checked-overlay is too subtle in the dark theme. Made state unambiguous: an **active** toggle is
**accent-coloured** ("lit") at full opacity, an **inactive** one is **dimmed** (0.55). So "on" is a
positive colour signal rather than a shade difference. Moved the terminal **catch-up** button out of
the toggle group (it's an action, not a toggle, so the dimming shouldn't touch it).

---

## 2026-06-21 — Crash fix (drag payload), header view group, Ctrl-copy cursor

- **Crash on multi-item drag.** My NUL-joined drag payload panicked at the source: GTK string content
  is a C string, so an embedded NUL is `GStrInteriorNulError` — and it aborted in `connect_prepare`,
  i.e. on drag *start*, for any 2+ selection. Switched the separator to **U+001F (Unit Separator)** —
  a control char that survives a C string and never appears in real paths. (So the review's "use a
  byte a path can't contain" was right in spirit but NUL is unusable in this carrier.)
- **Ctrl-copy cursor didn't show.** A DnD motion's `current_event()` doesn't carry the keyboard
  modifier, so `copy_modifier_held` always read false. Read the **live keyboard state from the seat**
  (`Display::default_seat().keyboard().modifier_state()`) instead — drives the action *and* the "+"
  cursor (returned from enter/motion).
- **Header view controls** unified into one **linked group of icon toggles**, ordered to mirror the
  window top→bottom: console (top pane) · treemap (bottom pane) · show-hidden (now an eye toggle, was
  a labelled switch). Was a mix of toggle-buttons + a switch in layout-unrelated order.

---

## 2026-06-21 — Code-review fixes + double-click-open (no debt)

Acted on the independent code review (and added a global CLAUDE.md rule to always do so). All findings
fixed rather than deferred:

- **#1 Paste lost the cut set on a failed move.** The command pipeline now awaits the subprocess exit
  (`wait_check_future`) and `CommandDone { success }` carries it. A move-paste no longer clears the
  clipboard eagerly; it sets `clear_clipboard_on_success`, and `CommandDone` clears only on success
  (a failed move keeps the held set, dimmed).
- **#2 Multi-drag** payload switched from newline- to **NUL**-joined (the one byte a path can't hold).
- **#3 Context-menu New Folder / Paste** now act on the **right-clicked column's** directory: the
  `Menu` output carries the column's `dir`, and `ActionNewFolder(Option)` / `ActionPaste(Option)` take
  an explicit target (bar = `None` = deepest; menu = `Some(dir)`).
- **#4–#6 De-duplication:** `quote_paths`, `unique_path`, and (column) `name_stack` helpers; `cp -r`/
  `mv` building funnels through `paste_into`; create-folder through `create_folder_in`.
- **#7 Clipboard single-sourced:** `hold_clipboard` / `clear_clipboard` are the only mutators (they
  set `clipboard` + `clip_mode` + the derived `clipboard_held` + cut dimming together), so they can't
  drift.
- **#8 Transcripts capped** at 128 dirs (LRU; the current dir is always MRU, never evicted).

Two feedback items folded in:

- **Drag copy modifier Alt → Ctrl.** Alt isn't a GDK DnD modifier (and niri grabs Alt+drag), so the
  "+" never showed. Ctrl is GDK's native copy modifier — cursor feedback now works; read via the drop
  target's `current_event` and returned from enter/motion.
- **Double-click opens files** with the default handler (`AppInfo::launch_default_for_uri`). This
  collided with "click selected → rename" (a double-click is two clicks on a selected item), so rename
  is now a *delayed* single click (400 ms) that a double-click cancels — the Finder model.

Process note: earlier this session several commits landed directly on `main`; resuming branch-first.

---

## 2026-06-21 — Phase 6: compress; drag/rename polish; image-preview diagnosis

- **Compress** (last bar action + context menu): zips the selection into `archive.zip` in *its* dir
  (the focused column's directory — the selection shares it), then enters rename on the new archive
  (reusing `RenamePath`). Runs `bsdtar -a -c -f` (libarchive; `zip` isn't installed, `bsdtar` is and
  writes valid zips) inside a `(cd … && …)` subshell — a leading `cd` would be intercepted as a
  navigation, but a subshell isn't.
- **Drag cursor**: it showed "+" (copy) by default and Alt did nothing. The drop targets now return
  the action from `enter`/`motion` based on the live Alt modifier (`drop_action`), so the cursor shows
  move by default and copy under Alt — and the drop reads the same.
- **Click-outside cancels rename**: the entry's focus-out already cancelled for focus-taking clicks;
  empty-space clicks don't move focus, so the empty-click handler now also flips any open edit back to
  the label.
- **Rename entry** square (no rounded corners) to match the row.
- **Image previews "broken" → environment, not code.** GTK 4.22 loads images via glycin; the
  machine was missing `glycin-loaders`, so `Texture::from_file` failed and the preview fell back to
  the icon. Documented the runtime dep (`pacman -S glycin-loaders`); no code change.

---

## 2026-06-21 — Phase 6: context menu, multi-drag, Alt-copy, rename polish

A batch from testing feedback:

- **Bug: create-folder's rename reverted to "untitled folder".** The commit derived the old path from
  the *selection*, but a just-created folder is edited *without* being selected, so the `mv` targeted
  the wrong/no path. Fixed by deriving the old path from the **edited row** itself (via `hover_rows`),
  which is also more correct for ordinary renames.
- **Click an already-selected item → rename.** The capture-phase click gesture already handled
  already-selected *dirs* (collapse-to-here); its file branch now triggers inline rename instead of
  doing nothing. Dirs keep collapse-on-click (and rename via the menu/button) — clicking a selected
  dir means "go up to it", which would conflict.
- **Multi-item drag + Alt-copy.** The drag payload is now newline-joined paths (the whole
  multi-selection if the dragged row is in it); the drop splits them. Alt at drop → `cp -r` instead of
  `mv` (read via the drop target's `current_event` modifier state). Both source and target offer
  MOVE|COPY.
- **Context menu (right-click).** A popover built per right-click with the applicable items: object
  actions (Copy/Cut/Rename/Trash) only on a row, **Paste** only when a set is held (a shared
  `clipboard_held` cell, like `show_hidden`), **New Folder** always. Items emit `Menu(action)` mapped
  to the same `AppMsg::Action*` as the bar — one action path. Right-click targets the row via a
  *programmatic* select (no navigation) + a `ContextTarget` output, so right-clicking a directory
  doesn't descend into it.

---

## 2026-06-21 — Phase 6: drag & drop (direct-manipulation move)

The direct-manipulation twin of cut/paste. Each row is a `DragSource` providing its path (a String
content provider) and a `DropTarget` accepting one: a drop on a directory row moves the source into
it, a drop elsewhere (file row or the list's empty space) moves it into the column's directory (so
columns gained a `dir` field for that fallback). Directory rows highlight (`.drop-target`) while a
drag hovers. The drop emits `Dropped{src,dest}` → the app runs `mv` via `RunCommand{reveal:false}`
(P8), skipping the no-op when the source is already in `dest`. Same one-path-one-record story as the
buttons; the file monitor reflects the move. Default action is MOVE; multi-item drag and a
copy-modifier are deferred. Completes the Phase-6 core action set (trash / copy / move / rename /
create / drag-drop).

---

## 2026-06-21 — Phase 6: create folder (create + name in one gesture)

`mkdir` a free "untitled folder" name in the current dir (a real command, P8), then immediately
enter inline rename on it. The wrinkle: the new row appears *asynchronously* (file monitor), so we
can't rename it right away. The column gained a `pending_rename` path + `RenamePath` input: if the
row is already realized it edits now, otherwise `bind` starts the edit when that path binds (deferred
to idle so the row is mapped before focusing). Refactored the rename-start into a `begin_edit(row)`
helper shared by `RenameSelected` and the pending path. So create reuses the rename machinery —
create and name are one flow.

---

## 2026-06-21 — Phase 6: inline rename

Rename edits the name in place. The fiddly part is GtkListView recycling: `bind` navigates the row's
children by position, so the edit widget can't be inserted/removed at rename time without corrupting
that. Solution: the name slot is a **`GtkStack`** (label "view" + entry "edit") that's *always* part
of the row — Rename just flips the visible child, so the structure is stable for the recycler. The
Rename button sends `RenameSelected` to the focused column; the column scrolls the row into view,
fills the entry (name stem pre-selected), and focuses it. Enter emits `Renamed{old,new}` (the app
runs `mv` via `RunCommand{reveal:false}`, P8); Esc/focus-out flips back with no change. The committed
mv is reflected by the file monitor like every other action.

---

## 2026-06-21 — Action feel: quiet history, cut dimming, empty-click deselect

Three pieces of use-feedback on the action bar:

- **Actions shouldn't barge the history open.** Force-revealing the transcript on every button action
  was startling, and not opening it would hide streamed output. Resolved by tying the reveal to
  *output*, not to the act: typed commands open it immediately (`RunCommand{reveal:true}`), button
  actions don't (`reveal:false`) — but the first output chunk reveals it (`CommandOutput` →
  `reveal_history`). Since trash/cp/mv succeed silently and the browser already reflects the change
  (P8 monitors), a successful action stays quiet; only output-worth-seeing (an error) pops the panel.
  Also slowed the slide 200→350ms so the reveal is a gentle motion, not a snap.
- **Cut should grey out the held rows** until paste/cancel (copy shouldn't). Columns gained a
  `SetCut(paths)` input; the app broadcasts the move-set on Cut (and an empty set on Copy / paste /
  Escape-cancel). Rows in the set get a dimmed `.cut` class (applied in `bind` for recycled rows and
  pushed to realized rows immediately). Escape cancels a held set.
- **Clicking empty space in a column deselects it** (convention). A click on the list view that
  doesn't `pick` a row clears that column's selection + `desired` and emits `Deselected{index}`; the
  app collapses the columns to its right (general nav — not console-gated). 

---

## 2026-06-21 — Action bar lives on the title-bar chrome

Feedback: the action buttons should be on standard chrome, continuous with the title bar — not a
separate strip on the content background. Moved the whole action group into the `adw::HeaderBar` as
its leftmost `pack_start` group (so `< >` stays leftmost), and shifted the view toggles (history /
treemap / catch-up) to `pack_end` on the right. They now read as chrome because they *act on* the
content rather than being part of it — sharpened P8. Dropped the strip's border/background CSS
(the header bar provides the chrome).

---

## 2026-06-21 — Phase 6: copy/move as mark-then-paste

Added **Copy / Cut / Paste** to the action bar. Picked mark-then-paste over a folder-picker dialog
or a prefilled command (the three options weighed): the destination stays the *current directory*
(P4), so copy/move use the same "where" currency as navigation — no modal, no typed path. Copy/Cut
hold the selection (a `clipboard: Vec<PathBuf>` + `clip_mode`), shown faintly as "Copy N"/"Move N"
next to Paste; Paste emits a real `cp -r …`/`mv …` into `nav.deepest()` via `RunCommand` (P8 — one
execution path, recorded, monitor-reflected). A move clears the held set (sources gone); a copy
keeps it (paste into several places). Next: inline rename + drag & drop (the direct-manipulation
twin of the same copy/move operation).

---

## 2026-06-21 — Phase 6: the action bar (`< >` navigation + Trash)

Built the actions bar at the **top of the content** (above the console). It governs everything
below it, beginning with navigation — so `< >` back/forward sit at the leftmost. New principle **P8**:
the bar governs everything below; actions are commands (P3), not a parallel mutation path; the
browser is monitor-backed so mutations reflect themselves.

- **Back/forward** walk a per-session history of visited locations (deepest dir per visit), recorded
  centrally in `rebuild_breadcrumb` (every nav goes through it). A back/forward step sets the cursor
  then navigates under a `nav_history_lock` so the trip itself doesn't record; a *new* visit
  truncates the forward branch (classic browser model). Button sensitivity tracks cursor position.
- **Trash** routes a real `gio trash '<path>'…` through `AppMsg::RunCommand` — reusing the entire
  execution path (echo, `mise exec` context, live streaming, per-dir history). No new mutation code.
  No confirmation (trash is reversible). Paths are `shell_quote`d for `sh -c`.
- **Action↔UI sync — solved for free.** Worried this would need a sync layer; it doesn't: the columns
  are `GtkDirectoryList`-backed with live file monitors, so a trashed row disappears on its own. This
  retroactively justifies "actions = real commands" as safe rather than a hazard, and is now P8.
- Target tracking: `selection` is set on `ColumnSelected`/`ColumnMultiSelected` and cleared on
  `go_to` (landing on a dir selects nothing yet); the Trash button enables only when it's non-empty.

Scoped deliberately to bar + nav + Trash. Copy/move/rename need a destination/name input flow
(picker? inline rename? a "marked for copy" clipboard?) — that's the next design beat.

---

## 2026-06-21 — Actions, increment 2b: per-directory command history

Each directory now keeps its own transcript, completing "navigating between contexts" (env + history).
Chose the **widget-swap** model over store-as-data-and-rebuild: the console holds a
`HashMap<PathBuf, Transcript>` (each a transcript `Box` + its "no history yet" hint + live
output block) and swaps the scroller's child on `set_dir`; the widgets *are* the history, so
already-rendered output is never re-rendered (keeps the stable-transcript property for free).
`append_command`/`stream_output`/`finish_output` operate on the current directory's transcript via a
`with_current` helper. `App::rebuild_breadcrumb` (called on every nav change, and at init) drives
`console.set_dir(deepest)`; unvisited dirs show a faint "No history in this directory yet." Evolves
DESIGN P4: from "stateless per-command" to "each directory is a context" (env + history; still no
persistent shell process, which stays a future backend behind the `Context` seam).

---

## 2026-06-21 — Empty space past the columns reads as column area

When the open columns don't fill the window width, the leftover space showed the *window* (chrome)
background, while the columns' lists use the libadwaita *view* background — so it read as "bare
chrome". Gave `.columns-pane` (the scroller) `background-color: @view_bg_color`, so the uncovered
area matches the list background; the last column's existing `border-right` is the separator. One
line; the terminal build's runtime override (which already sets `.columns-pane` to the terminal
background) still wins there.

---

## 2026-06-21 — Fix first-click-no-preview: GtkStack won't switch to an invisible child

The `SE_SELDEBUG` trace exonerated the column: the first click on `mise.toml` *does* emit
`Selected(is_dir=false)` (cause=User). The bug was in the bottom pane. The preview widget starts
`visible=false` (its model flag, until the first `Show`), and **`GtkStack` silently refuses to make
an invisible child its visible-child** — so `show_preview_pane()`'s `set_visible_child_name("preview")`
was dropped on the *first* file selection; the first `Show` then made it visible, so every later
selection worked (and a sibling-then-back masked it). Fix: in the treemap build the stack owns
visibility via page-switching, so force the preview widget `visible(true)` when adding it to the
stack (no `Hide` is ever sent in that build, so it stays visible). Removed the `SE_SELDEBUG` probe.

---

## 2026-06-21 — History animates open; selection debug probe

- **History expands, not snaps.** The transcript is wrapped in a `gtk::Revealer` (SlideDown, 200ms);
  `set_history_visible` toggles `reveal_child`. The console's height is now driven by the revealer +
  the command line (no height-request swap), so opening/closing slides.
- **mise `[tools]` ≠ env vars** (user question): `[tools] node = "24"` declares a *tool version* on
  PATH, not a `$node` variable — `node --version` / `which node` is how you read it; only `[env]`
  makes variables. (Confirms our `mise exec` integration provides the directory's tools too.)
- **Selection probe (temporary, env-gated):** intermittent "first click on a file shows no preview,
  but a sibling then it works" persists. The `cause` logic *should* be `User` on a fresh column, so
  reasoning hasn't pinned it — added `SE_SELDEBUG`-gated logging in `selection_changed`/`items_changed`
  (cause, count, selected path, branch taken) to capture a real repro, then fix + remove.

---

## 2026-06-21 — Commands read each directory's declared (mise) env

Clarified the env question: environment is per-process, so nothing — not our env-map, not a persistent
shell — makes a variable visible to a *separately* launched terminal (sibling processes never share
env; an interactive `export` is session-local everywhere). The real "directory env other tools see"
is **declared, file-based** env (direnv `.envrc` / mise `[env]`). The genuine gap: our commands
inherited the *app's launch* env, not the *target directory's* declared env, so a command in another
project didn't match a real terminal there.

Decision: **read declared env** (no writing, no faking). Implementation (mise is guaranteed — the app
launches via `mise run`; no direnv present here): run each command through `mise exec` with cwd = the
command's dir, so it picks up that directory's mise env; our session overrides go **on top** via
`env KEY=VAL` / `env -u KEY` so they still win. Verified: `mise exec -- env FOO=session sh -c …`
shows both the mise-declared vars and `FOO`, and a session override beats mise's declared value.
Falls back to plain `sh -c` + launcher `setenv` when mise isn't on PATH. Interactive `export` stays
session-local (correct). Continuously-existing shells remain a separate future axis (functions/aliases).

---

## 2026-06-21 — Console: open history on send

Sending a command now opens the (closable) history layer if it was collapsed, so output is visible
without manually toggling it — the header toggle is stored on `App` and set active in sync.

---

## 2026-06-21 — Actions, increment 2a: per-directory env contexts

Decision from the design round: build the **Context as a seam**, env-map backend now, a
continuously-existing-shell backend a possible drop-in later (the `TerminalBackend` pattern). New
`context` module (`console` feature): `Contexts` holds per-directory env **overrides**
(`Some`=set, `None`=unset/mask); `overrides_for(dir)` walks ancestors shallowest-first so a deeper
context wins (**env inherits down**); `effective(dir, var)` = process env + overrides, used to expand
`$var` at set-time. `parse_env_op` recognises `export NAME=VALUE`, `unset NAME`, and a bare
`NAME=VALUE` (a *single* assignment — `NAME=v cmd` is a per-command prefix and still runs); `expand`
does `$NAME`/`${NAME}` substitution (so `export PATH=$PATH:/x` works). In `RunCommand`: env ops fold
into the cwd's context (recorded in the transcript, not spawned); other commands apply the dir's
overrides onto the launcher (`setenv`/`unsetenv`) which already inherits the process env. Pure logic
is unit-tested (parse/expand/inherit). Per-directory **history** is the next sub-increment (2b).

---

## 2026-06-21 — Stable transcript: hold back trailing newlines

Testing the live stream surfaced a glitch: a command ending in `\n` (every `echo`) flashed a trailing
empty line that `finish_output` then trimmed away — a *post-hoc modification* of already-rendered
content. The transcript must feel **immutable** once drawn. Fix: keep the raw accumulated text
alongside the label and display it `trim_end_matches(['\n','\r'])`, so a trailing newline is held
back until more output makes it an interior separator; the visible text only ever grows and
`finish_output` no longer rewrites anything (it only drops a wholly-empty block).

Roadmap note from the same review: console input **syntax highlighting** generalised beyond regex to
shell-command structure; and **excellent preview syntax highlighting** flagged as a deliberate
differentiator for a later dedicated pass.

---

## 2026-06-21 — Actions, increment 1: live-streaming console

Start of Phase 6. The console captured command output one-shot (`communicate_utf8_async`, all output
at the end). Actions will run as real shell commands, and the agreed progress model is a **live view
of execution** (better than a percentage — you see files as `cp -v`/`rsync` processes them). So:
spawn with `STDOUT_PIPE | STDERR_MERGE`, then read the stdout pipe in chunks via
`read_bytes_future` in a `spawn_future_local` loop, sending each chunk to the transcript
(`Console::stream_output`) and a `CommandDone` at EOF (`finish_output` trims/drops the block). One
output block per command accumulates chunks (a `Label` for now; a `TextView` buffer later if output
gets huge). The subprocess is kept alive in the future so its pipe isn't finalised early.

**Decisions captured for the rest of Phase 6** (from the design round): action/`< >` **nav bar at the
very top** (it governs everything below); **per-directory contexts** — env **inherits down** the tree
(overrides stay local), command **history is per-directory** (navigating = switching context; evolves
P4 from "stateless" to "per-directory context, still no persistent shell process"); **execution via
real shell commands** with the live view above; **delete → trash, no confirm**; **results pane**
between console and browser (striped, resizable, selection steers the columns); **action target =
always the selection**. Build order: contexts → actions bar → compress/share → results → autocomplete.

---

## 2026-06-21 — Deferred cleanups (clean slate before actions)

Behavior-neutral refactors deferred from the review, done now:

- **`node_layout` cached.** The squarify was re-run on every draw *and* every pointer-motion
  (`child_at`). Now `MapArea::layout(w,h)` memoises the `(usize, Rect)` list (an `Rc`), keyed by
  size; `set_nodes` invalidates it. Drawing and a new `cell_at` hit-test share one computation, so
  hover/selection redraws no longer re-squarify. `child_at` is gone.
- **`CellState` enum.** `draw_cell`'s `hovered`/`selected`/`dimmed` bool soup is one
  `enum { Normal, Hovered, Selected, Dimmed }`, resolved once per cell in `render_static`; precedence
  (selected > hovered > dimmed) lives in one place, ready for future states (drop-target, search-hit).
- **Camera-math deduped.** The two near-mirror context/subject affine blocks in `render_transition`
  are one `layer_transform`/`camera_axis` pair + a `draw_layer` compositing helper; the per-layer
  opacity is the only remaining difference.

No functional change; build/clippy/tests green across all feature combos.

---

## 2026-06-21 — Address the code review (pre-actions)

Fixed the review findings worth doing before the actions work:

- **No redundant subtree walks** (#2): a `computing: Option<PathBuf>` flag tracks the dir being
  sized; a re-entrant `show` for that same dir now returns early instead of bumping the generation
  and spawning a second whole-subtree walk. The flag is set in `show_computing`, cleared by the
  matching-generation completion and by `show_ready`.
- **No stuck "Computing…"** (#3): the worker-completion future populates the cache (idempotent, even
  if superseded), then — for the owning generation — clears the flag and renders; a failed walk falls
  through to "Empty" instead of leaving the pane wedged.
- **Selection cancels the zoom timeline** (#5): `Treemap::set_selection` now `pause()`s the
  `adw::TimedAnimation` in addition to the `MapArea` dropping the `Anim`, so a multi-select during a
  zoom doesn't leave the animation ticking.
- **Dedup** (#7): the "Empty"/"Computing…" centred-text is one `centered_dim_text` helper.

Not changed, with reasons: **#1** (multi-select highlight hidden behind "Computing…") is unreachable
in practice — you only multi-select within a directory you're already viewing, whose sizes are
cached, so it never enters the computing state. **#4** (stale selection leak) is already prevented by
`show_map_pane`/`show_preview_pane` clearing the selection on every pane switch. Deferred as
low-risk, behavior-neutral cleanup (no bug): caching `node_layout` (squarify is microseconds for
typical dirs), the `CellState` enum, and the camera-math dedup.

---

## 2026-06-21 — Selection-echo one-shot fix; opacity; review; actions plan captured

**Bug: "row highlights but no preview" (intermittent).** The column's `cause` flag (which swallows
the *echo* of a programmatic selection so it doesn't loop back as a user navigation) was sticky:
the echo branch `return`ed without reverting to `User`, and `SelectChild` never reverted either. So
after any programmatic re-selection (trail, map file-click, live re-apply) `cause` stayed
`Programmatic`, and a later genuine click whose path matched `desired` was swallowed — selected
(highlighted) but no `Selected` emitted, so no preview, until a click on a *different* item reset
it. Fix: `Programmatic` is now a **one-shot** — set only around the synchronous `apply_desired`
(in `SelectChild` and in the `items-changed` live-refresh), reverted to `User` immediately after.

**Window opacity → 95%.** Backdrop *blur* needs a compositor protocol GTK/niri don't expose, so per
the agreed fallback the window is now 0.95 opaque (was 0.93).

**Code review (pre-actions).** Ran a multi-angle review of `main...HEAD`. Cleanest findings to fix
before the actions work: (1) the multi-selection highlight/overlay is suppressed while the map shows
"Computing…" (the message branch in `snapshot` wins over the selection) — same "highlight but no
summary" symptom for *uncached* dirs; (2) no same-dir guard before `show_computing` + unconditional
generation bump → a single drill re-walks the subtree once per redundant `show` call (wasteful, not
a freeze); (3) `show_computing`'s worker-error arm leaves "Computing…" stuck forever; (4) the async
tail doesn't reset a stale selection or route through `show_ready` (two render paths drift);
(5) `node_layout` is re-squarified on every draw *and* every pointer-motion `child_at` — cache it.
Plus cleanup (centered-text/camera-math duplication, `draw_cell` flag-soup → a `CellState` enum).

**Captured (Phase 6 — acting on objects):** core copy/move/delete/rename; QoL compress + "share
via"; CLI grep/glob feeding a **second, striped, closeable results view**; an **actions bar below
the console** with **`< >` back/forward** at the left; **console autocompletion** (paths + params)
and **regex syntax highlighting**. Design TBD; recorded in the README roadmap.

---

## 2026-06-21 — Feedback round: ownership lock, rounded map corners, multiselect fix

Three from testing:

- **Multiselect-during-zoom fix.** Multi-selecting while a zoom animation was in flight showed the
  transition (which ignores the selection set + overlay) until it finished, so the highlight/summary
  appeared late — the intermittent "first click highlights but no summary". A selection is a
  settled-state highlight, so `set_selection` now cancels any running zoom and renders immediately.
- **Ownership / sudo awareness.** Items the current user can't write show a **padlock** in the
  browser rows, via gio's `access::can-write` (added to `DIR_ATTRS`) — gio resolves real access
  (owner/perms/uid) for us, so no new deps and it covers files *and* folders. The right hook for the
  coming actions work (you'll know before acting whether you need elevated rights).
- **Rounded map corners.** The map sits at the window's bottom edge, so its bottom corners are now
  clipped to a rounded rect (`push_rounded_clip` in the GSK snapshot) matching the window — radius
  read from niri's `geometry-corner-radius`, else 12px (GTK4's own default isn't readily queryable).

Still open from this round: **pinch-to-zoom** in the image preview (a non-trivial `gtk::Picture`
zoom/scroll interaction — deferred to its own pass).

---

## 2026-06-21 — Off-thread `du` sizing

The treemap sized directories with a synchronous recursive walk in `show()`. Because the walk
caches every descendant, the *first* `show(root)` walked the **entire tree on the main thread** —
a multi-second UI freeze at startup on a big home dir. Now: `build_children` is read-only on the
size cache and returns `Err(missing)` for child dirs not yet sized; `show` renders immediately when
everything's cached (with the zoom animation), else shows "Computing…" and runs `walk_sizes` on a
worker (`gio::spawn_blocking`), merging the result and rendering via `glib::spawn_future_local` on
the main thread. A generation counter discards results superseded by newer navigation. The worker
walk is pure/`Send` (its own `HashMap`, no shared cache); it records every dir it visits, so one
walk fills the whole subtree cache → subsequent navigation is instant (and animates). The cache and
widgets stay main-thread-only (the local future captures the `Rc`s; only the `Send` walk is offloaded).

---

## 2026-06-21 — Multiselect↔map; scroll selection into view

Completes the map. A multi-selection (P6) is now **spatial**: chosen the "map + summary overlay"
option — the bottom pane shows the map with the selected cells highlighted (accent ring), the rest
**dimmed** ("these, against everything else" — P7), and a small dark pill near the bottom with the
count·size. `ColumnOutput::MultiSelected` now carries the selected `paths` (not just count/size) so
the map can mark them; `Treemap::set_selection(paths, overlay)` drives it; `show_map_pane` /
`show_preview_pane` clear it so a later single-select or nav resets the highlight. Non-treemap builds
keep the preview-pane summary (its `PreviewMsg::Summary` is now `#[allow(dead_code)]`, used only there).

Also: selecting from the map now **scrolls the row into view** in the browser — `SelectChild`
scrolls the selected position after applying it (was highlight-only), so a map pick below the column
fold isn't left off-screen.

Captured for later (the user's request): **back/forward** navigation-history buttons, to land with
the actions toolbar when we build acting-on-objects.

---

## 2026-06-21 — File interaction in the map

Clicking a file cell now previews it, completing the bottom-pane model (map for a directory, preview
for a file) from the map side. The `TreemapActivate` file branch (previously a no-op) shows the
preview pane for the file and sends `SelectChild` to the current dir's column so the browser
highlights the same row — the map and browser stay mirrored (P7). Consistent with a browser
file-selection, just initiated from the map. (Trade-off inherent to the single-pane model: previewing
a file replaces the map until you select a directory again — accepted when we chose the shared pane.)

---

## 2026-06-21 — Treemap dir/file marker (chevron on directories)

You couldn't tell a folder from a file in the map without glancing at the columns. Considered two
icons (folder/file — too much clutter) and area texturing like diagonal stripes (wrong connotation:
reads as "inactive / partially selected", and would need a legend). Chose to mark **only
directories** with a "›" in the top-right corner — the *meaningful* distinction is drillable-vs-not,
and "›" is already the browser rows' drill affordance, so it needs no legend and files stay clean
(absence is the signal). Static render only (the animation layers stay glyph-free, like labels;
you click the settled map). The name label reserves room so it doesn't run under the chevron.

---

## 2026-06-21 — Breadcrumb ellipsis + hover; "Empty" map message

Refinements after the previous window-growth fix made the breadcrumb merely *scroll*. Scrolling is
a poor primary affordance for a breadcrumb (you lose the overview), so it now **collapses from the
left with a "…"**: always show root + the current dir, drop middle segments (nearest root first) as
width runs out, scroll only when even `root … current` overflows. Implemented in `powerline.rs` by
building the full bar, measuring it against the scroller's allocated width (CSS-accurate because the
widgets are parented before measuring), then rebuilding as `root … tail` with as many tail segments
as fit; re-run on path change and on resize (hooked to the hadjustment `page-size` notify — viewport
width — which our content changes don't perturb, so no loop).

**Breadcrumb hover → cross-modal highlight.** Hovering a segment now highlights that directory in
the columns and map, via the same `AppMsg::Hover(path)` path as map↔browser hover — so `Powerline`
gained an `on_hover` callback. Consistent with P7 (one selection/hover state, many views).

**Empty directories** now render an "Empty" message in the map instead of a blank pane (covers both
truly-empty dirs and ones whose content is all zero-byte, since the treemap maps disk usage).

Next (then the map is feature-complete): file interaction in the map, then the multiselect↔map tie.

---

## 2026-06-21 — Window stopped growing with path depth; drop the treemap glow

Reported as "the window expands when the *columns* exceed its width — should scroll instead." But
measuring the widgets' requested widths at a deep path proved otherwise: `columns_scroller`
min/nat = **58** (it already collapses and scrolls), while the **powerline** min = **735** and
growing — the path **breadcrumb** is a plain box whose *minimum* is the sum of its segments, so the
window can't be narrower and the WM grows it. The columns and breadcrumb both grow with depth, hence
the misattribution. Fix: put the breadcrumb in a horizontal `ScrolledWindow` (policy `External` — no
visible bar) auto-scrolled to the deepest segment, so its min collapses; powerline min dropped to
307 (the *static* git/runtime/clock group) and no longer tracks depth. Also set the columns
scroller's `propagate-natural-width = false` explicitly (defensive — it already measured small).

Dropped the treemap's blue selection **glow** (the framed dir is named in the header; the glow was
redundant chrome) and removed the 3px inset it required, so cells fill the pane edge-to-edge.

---

## 2026-06-21 — Treemap animated zoom (GPU), bottom-pane file preview, ascend

The big motion piece, rebuilt from the reverted attempt — plus two changes it pulled in.

**Animation — two-layer camera, not per-cell morph.** The HANDOFF framed the ideal as per-cell
rect interpolation matched by path. But single-level parent↔child moves have *no* shared cells
(parent's children vs the child's children), so there's nothing to match. The persistent subject is
the **child's children**; the right model is a **two-layer camera**: subject + parent-context share
one camera mapping the child's cell ↔ the viewport. Subject emerges-from/collapses-into the cell;
context scales+fades around it, registered at the cell. Each cell's per-frame rect is one affine of
a *fixed* layout, so `subject(s) = (1−s)·A + s·I` and the context is the inverse framing — both
reduce to one transform + opacity per frame, parameterised by `s`. (First cut only faded the
context in place — wrong; it must scale with the camera or you just see a cropped parent.)

**Rendering — GPU textures, after a perf review.** First built on `gtk::DrawingArea` + cairo,
re-squarifying and re-rasterising every frame: visibly stuttery. A perf-analysis pass (sub-agent +
GSK docs) said: move to a `gtk::Widget` subclass with `snapshot`, render each *static* layer once
into a cached node, per frame push only transform + opacity. Did that. Still hitched at zoom start;
**measured** it: layouts ~65µs, cairo cell-draw ~125µs, but `render_texture` **8–10ms** (first call
~80–100ms, GPU/shader warmup). The cost was uploading a full-window *cairo bitmap*; rebuilding the
layers from **GSK color nodes** (GPU-native quads) dropped `render_texture` to ~1.5ms. Warming the
pipeline once at `realize` moved the ~80ms first-use cost off the first zoom. Net per-zoom build
~5ms, well under a frame. Labels are dropped during the morph (distort under scale; illegible
mid-flight anyway) — they return on the settled frame, which still draws via cairo.

**Bottom pane = map for a directory, preview for a file.** Clicking a file used to show a preview
*column*; now the bottom pane (a `gtk::Stack`) swaps the map for the file preview+metadata. They're
the same question ("what's in the selection") for the two kinds of selectable thing, and it frees
the columns of file-preview chrome (DESIGN P7). The preview was built as a fixed-width column, so
in the pane it needed `hexpand/vexpand` + cleared width to fill (the reported "black strip" bug).

**Ascend.** There was no working "go up": Left/`h` only moves focus, and re-clicking a selected
ancestor doesn't re-emit (`GtkSingleSelection` fires only on change). Added two affordances: the
treemap **header** is clickable (the frame border is too thin), and a capture-phase click on an
already-sole-selected directory row **collapses to it** (emits the existing `Selected`), driving the
map's zoom-out. Modifier-clicks pass through so set-building (P6) is untouched.

**Re-entrant `show()` guard.** A drill fires `refresh_treemap` twice (go_to + the selection echo);
the second same-dir call used to clear the in-flight zoom. It now refreshes cells without touching a
running animation.

**Dropped for now:** the browser **overscroll bounce** — a deliberate scope call (was Phase 3).

---

## 2026-06-21 — Run each launch as its own instance (NON_UNIQUE)

`RelmApp::new` builds a **single-instance** `GApplication`: a second `mise run` registers the
same app id, finds the running primary instance, sends it an *activate*, and exits — so freshly
built code **silently never runs** (you keep interacting with the stale process). This wasted a
whole debugging cycle ("the animation fix isn't working" — because the fix wasn't running). Fix:
build the `gtk::Application` ourselves with `ApplicationFlags::NON_UNIQUE` and `RelmApp::from_app`,
so every launch is independent. `from_app` doesn't init GTK (unlike `RelmApp::new`), so we call
`gtk::init()` explicitly before `set_global_css` (which needs a display). Single-instance window
re-use isn't worth the dev footgun for a spike; revisit if multi-window UX ever wants it.

---

## 2026-06-20 — Revert zoom animation to baseline; motion handoff

The zoom animation (`81330f7`) didn't work as intended on test. Reverted it (`d4d70e5`) to the
working instant-zoom **status quo ante** so the next session restarts from a clean baseline;
**cross-modal hover is kept** (working well). Wrote `HANDOFF.md` with requirements + status quo +
suspects for the two remaining motion pieces — the zoom animation (with notes on why the attempt
likely failed: `add_tick_callback` lifetime, trigger detection, transform math) and the
not-yet-started browser scroll **boundary bounce** (GTK4 has no built-in overscroll; needs a custom
transform + `adw::SpringAnimation`). The attempt stays in history at `81330f7` for salvage.

---

## 2026-06-20 — Cross-modal hover (browser ↔ map)

The shared selection state made tangible: hovering a directory row in the browser highlights the
matching cell in the treemap, and hovering a map cell highlights the matching browser row.
- **Map → browser**: a motion controller on the DrawingArea hit-tests the cell under the pointer,
  brightens it, and reports the path (`on_hover`) → app → `ColumnInput::SetHover`.
- **Browser → map**: a per-row motion controller (added in the factory *setup*, on the child box we
  own — never the GTK row node, per the earlier crash lesson) reports the row's path on enter/leave
  via `ColumnOutput::Hovered` → app → `Treemap::set_hover`. Rows are looked up by path through a
  per-column registry (path ↔ child box) maintained in bind/unbind; the highlight is a CSS class on
  the child box (`.hover-hl`), safe against listview recycling.
- App routes a single `AppMsg::Hover(Option<PathBuf>)` to both sides (idempotent, no feedback loop).

Builds across all feature combos; no init crash. The *feel* needs hands-on testing. Next: the zoom
animation, then the browser-scroll boundary bounce.

---

## 2026-06-20 — Clock → time-since-last-commit; console history closed by default

Two quick ones ahead of the motion pass:
- The powerline **clock** now shows **time since the last commit** when in a repo (async
  `git log -1 --format=%ct`, relative "now/5m/3h/2d/1w", recomposed each second); falls back to the
  wall clock outside a repo. ("Last git status change" read as repo freshness = last commit.)
- **Console history closed by default** — we're optimising the browser/map half now, so the
  scrollback starts collapsed (command line stays). Toggle to open it.

---

## 2026-06-20 — Powerline status bar (path + runtimes + git + clock)

The seam bar became a real powerline (`powerline.rs`), replacing the plain breadcrumb:
- **Left**: clickable path breadcrumb (path-segment clicks wired to `NavigateTo` at construction).
- **Right group** (angled `\u{e0b2}` cap whose colour matches the group ground): **runtime**
  versions detected per dir by marker file (Cargo.toml→rust, package.json→node, go.mod→go,
  pyproject/requirements→python) + **git** (branch from `.git/HEAD`, dirty from `git status`) +
  **clock**. Nerd Font glyphs (JetBrainsMono Nerd Font, set in CSS); composed via Pango markup
  (per-segment foreground colours).
- **Async + cached**: git-dirty and `<tool> --version` run via `gio::Subprocess` (no UI block);
  versions cached per tool. The clock recomposes the group markup once a second.
- **PATH caveat**: runtime probes need the tool on `PATH`. Launched raw, `rustc` (mise-provided)
  isn't found and the rust segment is silently absent; via `mise run` (mise-activated env) it
  resolves. Documented in the README.

Replaced `App.breadcrumb` (a `gtk::Box`) with `App.powerline`; `rebuild_breadcrumb` now delegates
to `powerline.update(&nav.path)`. Test: `parse_version`. The full powerline closes the bar work.

---

## 2026-06-20 — Treemap header in the seam; de-bold breadcrumb (prepping the bar)

Small refinements:
- The framed dir's name was a dark band *inside* the map (read like stray chrome). Moved it out
  into a real **header strip in the seam** between browser and map (a `gtk::Label` above the
  `DrawingArea`, styled as chrome) — and added the dir's **size after the name** in the same
  toned-down shade the cells use for sizes (Pango `alpha`). The map drawing is now pure map.
- **De-bolded the breadcrumb** segments (`font-weight: normal`) — tidying the bar before we
  return to it to add git/time (the powerline).

---

## 2026-06-20 — Treemap: zoomable single level + glow + go-up

The nested multi-level map kept "too many levels open." Pivoted to the **standard zoomable
treemap** (the user: "it probably is the standard way for a reason :-D"):
- The map frames **one** directory + its children (squarified, cached `du`). Click a child dir →
  zoom in (it becomes the frame); click the frame → go up a level (clamped at the navigator root).
  The browser carries the deeper hierarchy, so the two mirror one level at a time.
- **Selection glow**: a soft blue accent border marks the frame as the current/selected dir.
- `TreemapActivate` now distinguishes frame-click (== deepest → go to parent) from child-click
  (drill). `refresh_treemap` shows just `deepest` (not the path chain).

Verified at `target/debug`: frame titled "debug", glow border, children `deps` 2.0 GB /
`incremental` 839 MB / `build` 270 MB — one clean level. Landed as the verifiable core; the
unverifiable, motion-heavy pieces — **cross-modal hover** (browser↔map highlight) and the zoom
**animation** — come next as a focused pass.

---

## 2026-06-20 — Cohesion polish (and two GtkListView gotchas)

Engaging with the map "while it's hot" — the verifiable polish, ahead of the deeper map
interaction rewrite:
- **Window opacity 0.93** (`root.set_opacity`). Backdrop blur postponed — it's a compositor
  feature and niri has none.
- **Preview width doubled** (240 → 480) — a preview wants more room than a directory listing.
- **Map chrome**: an 8px inset + subtle ground + a 1px top seam, to tie it into the app.
- **Killed the scroll-edge shadow** (the "drop shadow" under the columns): global `undershoot`/
  `overshoot` nodes set to no background/box-shadow. That was GTK's overflow indicator, not a real
  drop shadow.
- **Line-height**: a touch more, via margins on the row's *child box*.

Two GtkListView gotchas cost a couple of crashes (logged so we don't repeat them):
1. **Padding on the `row` node breaks virtualization** — `gtk_list_base_update_adjustments:
   bounds.y == 0` bail-out. Bump line-height on the child box (margins), never the row node.
2. **Don't mutate the GTK-owned row node during `bind`** — reaching `row.parent()` to add a
   stripe class crashed it (`gtk_widget_insert_after`/`measure` null-widget). So zebra
   **pin-striping is deferred** until there's a safe approach (likely a custom drawing or a
   gizmo), rather than touching the listitem widget.

---

## 2026-06-20 — Treemap: nested contextual view (mirror the browser's segment)

Refining the map to see if it really works. The ask: the map should show *the same segment the
browser shows* — the selected dir, its children, its parent, its grandparent — nested.

- Rewrote `treemap.rs` from a flat map of one directory to a **nested** map of the nav-path tail
  (grandparent → parent → selected → children). `build` walks the active chain: the child on the
  path is subdivided (recurse), siblings are context leaves; ancestors render as title-band frames
  around the selected level's children. Verified at `target/debug`: outer `target` band → `debug`
  band → `deps` 2.0 GB / `incremental` 828 MB / `build` 270 MB — the structure and the weight in
  one view.
- **Directory-size cache** (`HashMap<PathBuf,u64>`, recursive memoised `du`) so re-walking the
  parent/grandparent context as you navigate stays cheap — the first walk of a big tree (e.g.
  `target`) is paid once.
- **On by default** (the map is part of the view, not an extra); the split sizes itself once
  allocated (deferred to idle so it works at startup).
- **No drop shadow** browser→map: cleared `box-shadow` on the split separator, the columns pane,
  and its scroll under/overshoot nodes.
- Mode decision recorded in P7: nested zoom-and-sync, *not* highlight-only (a big sibling crowds a
  highlighted small item to invisibility). Dynamic-range failure persists (target dominates its
  level to a single band) — nesting + drilling cope; log-area scaling is the other lever, deferred.

Next (deferred): selection/child highlight + the multiselect set-tie; then the powerline bar.

---

## 2026-06-20 — Treemap as a third co-visible pane (zoom-and-sync)

Looking at the prototype reshaped the design (the loop again). Two corrections:

- **Co-visible, not a replacement.** The map shouldn't take the columns' place — it should be a
  *third pane below the browser*, combinable with the columns and the command surface, because the
  value is seeing the **hierarchy and the map at once** ("ah, *this* is so big" / "on this level
  everything's small" land when the structure is in full view beside the areas). Reworked the
  toggle from replace→co-visible: columns + treemap now live in a resizable vertical `Paned`; the
  toggle shows/hides the bottom pane and sizes it to ~45% of the available height (adapts to whether
  the console is open). The map is **synced to the browser** — rebuilt on `go_to` *and*
  `ColumnSelected`, so navigating the columns moves the map.
- **Navigation mode: zoom-and-sync over highlight-only.** Weighed (A) a fixed map that just
  highlights the active item — rejected, because a large sibling crowds the highlighted small one to
  invisibility, so you lose what's active — against (B) zoom-into-a-dir resets the resolution, synced
  with the browser. Chose B. The refinement (next iteration): keep the *previous level as visible
  context* with the current selection + its children highlighted within it — a nested zoom + preview
  so the frame is never lost. Captured in DESIGN P7.

Verified the three panes co-visible (console + columns + map, breadcrumb "astrolabe › target",
map showing target's `debug` at 3.2 GB). Next per plan: the powerline bar; then iterate the map's
contextual framing + selection tie.

---

## 2026-06-20 — Treemap prototype (the "insight" modality)

Prototyped the treemap (P7) behind a `treemap` feature (`mise run run-map`) — the new, unvalidated
modality, so build it small and *look*.

- `treemap.rs`: read the current dir's children, size each by recursive `du` (symlink-safe, budgeted),
  squarified layout (Bruls/Huizing/van Wijk — fill rows along the shorter side while aspect ratio
  improves), drawn on a `DrawingArea` with cairo (per-name hue, dirs brighter; name + size labels).
  No new deps (cairo via gtk4). Unit test asserts the layout tiles the whole rect within bounds.
- Integration: a header toggle swaps the columns area for the map; clicking a directory drills in
  (the map *navigates*), up is via the breadcrumb; the map follows nav (rebuilt in `go_to`). Gated
  `not(terminal)` — it targets the console future, and the terminal layout nests columns in a Paned.
- **First look = immediate insight**: the repo is `target` at 3.2 GB, everything else KB. That's the
  honest answer to "where's my disk going?" — but it also shows the dynamic-range failure mode: one
  dominant item degenerates the map to a single rect. Drilling fixes it (target's own breakdown is
  balanced); log-area scaling is the other lever, at the cost of area-honesty. Noted, not solved.
- Deliberately *not* yet: the selection tie (P7's real promise — highlight a multi-selection as
  regions, and let the map drive/scope selection), file interaction, and off-thread sizing.

Validates the modality: a treemap of my space reads as insightful and is navigable by drill. Next
per the plan: the powerline bar, then iterate the map's selection tie.

---

## 2026-06-20 — Multiselect, closable history, and the north star

Built multiselect (P6) and immediately, looking at it, two things surfaced — the loop working:

- **Multiselect** (`GtkMultiSelection`): plain click stays single-select-and-descend; Ctrl/Shift
  build a set; >1 collapses the columns to the right and shows a "N items / total size" summary in
  the preview pane (terminal, non-navigating). Keyboard range-extend deferred (the column nav keys
  are eaten by the app's capture controller — needs explicit wiring).
- **Closable history.** First cut toggled the whole console; the user corrected: *the command line
  stays, only the history closes.* That's the better cut — the input + path bar are cheap and
  always useful; the scrollback is the layer you shed. So the toggle hides only the transcript and
  drops the region's fixed height, shrinking it to the input. Captured as P5's "closable layer".
- **North star.** The clarifications crystallized the framing: this is **an explorer for the digital
  space of the computer**, not a file manager — navigation + insight + action as three views of one
  state. Added as DESIGN.md's north star, with the feature test: does it make the space more
  comprehensible/navigable, or is it just file-ops (→ terminal)?
- **Treemap ↔ multiselect (P7).** Multiselect raised "how is a set represented beyond a column?" The
  answer — highlighted regions in the treemap, which can also drive/scope selection — is the same
  single-source-of-truth state (P2) shown spatially. Captured for Phase 4.

---

## 2026-06-20 — Formalizing the process and the principles (DESIGN.md)

A meta-step. The navigation/mutation distinction that fell out of the "should GUI actions be
recorded?" question turned out to be load-bearing, so we're capturing principles as first-class
artifacts instead of letting them live only in commit messages.

- New **`DESIGN.md`**: the principles layer between README (state) and LOG (traces). Seeded with
  P1 native feel, P2 location-as-single-source-of-truth, **P3 navigation vs. mutation** (the
  central cut), P4 one-app-owned-cwd, P5 transcript-logs-the-command-modality, P6
  selection-is-the-action-target.
- **CLAUDE.md** now states the working loop: *experience → abstraction → experiment → experience*,
  aiming at a reflective equilibrium among principles / design / habits — held by changing
  whichever layer is the odd one out, not always the design.
- Sharpened P3 with the user's reframe: **navigation is *between* directories; actions happen *in*
  a directory (cwd) and *on* the selection (targets).** This makes the scope question (what the
  navigator does vs. what's delegated) explicit and important rather than incidental — flagged as
  an open, growing question rather than a settled line.
- Roadmap: the **slim/transient-prompt** item is retired as obsolete — under the command-surface
  design there's no separate shell prompt to slim (the input *is* the prompt; history is the
  transcript, not scrollback). The seam bar instead grows into a **powerline** (path + git + time),
  deferred until **multiselect** is validated. Multiselect added to Phase 1 as the next step:
  non-navigating, the target for acting-on-selection and recorded batch mutations.

---

## 2026-06-20 — Console polish: breadcrumb-in-bar, input `❯` prompt, icon margin

Post-stage-2 feedback ("feel is already very nice"):
- The seam bar was empty under `console` — the breadcrumb widget was built but never parented (only
  the terminal/no-terminal layouts placed it). Now `Console::new` takes the breadcrumb and embeds it
  as the bar content; CSS strips the breadcrumb's own border/padding inside `.console-bar` so the bar
  provides the chrome. The path now shows (and stays clickable) right where the prompt info lives.
- Input grew a `❯` prompt, top-aligned (stays put as the input wraps to multiple lines). A
  `.console-transcript` inset (8px) matches the input prompt inset so entry carets and the input
  caret line up vertically — the chat-stream read.
- No-preview file icon was jammed under the metadata; now top-aligned with a 32px margin.

---

## 2026-06-20 — Command surface stage 2: execution (stateless + app-owned cwd)

The console now *runs* things. Decided model (confirmed): **stateless per-command, app-owned cwd** —
no persistent shell session. The columns are the source of truth for "where am I", and `cd` is the
integration point.

- **Enter submits**, Shift+Enter inserts a newline (capture-phase key controller on the input, so we
  intercept Return before the TextView would insert it).
- **`cd` is intercepted, not executed** (`parse_cd`): resolve the target against the current dir
  (handles `~`, absolute, relative, `..` via canonicalize) and `go_to` it — the browser navigates,
  no subprocess. This is the whole wager: the path bar/columns and the shell cwd can't drift apart
  because there's only one cwd, owned by the app.
- **Everything else runs once** via `gio::Subprocess` + `SubprocessLauncher` (cwd = current dir),
  `communicate_utf8_async`. Chose GLib's subprocess over a thread deliberately: its callback runs on
  the main loop, so it can touch widgets / send `AppMsg` from it — and `AppMsg` isn't `Send` anyway
  (it carries `gio::File`), so a thread + `sender` wouldn't have compiled.
- Output is **ANSI-stripped** (`strip_ansi`, CSI/OSC) and appended as a transcript entry. Without a
  PTY most tools emit plain text anyway; the strip is a safety net. (PTY + real colour = later; so
  is live streaming — right now it's a one-shot capture on process exit.)
- Transcript **sticks to the bottom**: scroll on the vadjustment `upper` notify deferred to idle —
  same fix as the preview auto-scroll. Scrolling at append time raced the allocation and stuck at
  the top (saw it in the first screenshot; second confirmed bottom-anchored).
- FS changes from commands (mkdir/rm/…) reflect in the columns for free via `GtkDirectoryList`'s
  monitor — no extra wiring.

Verified by injecting `echo` / `ls -la` / `cd src` at startup and screenshotting: output rendered,
and `cd src` selected `src` and opened its column. Tests: `parse_cd` (only `cd` matches; relative
resolves against cwd) + `strip_ansi`.

Next (stage 3): the powerline bar (path/git/time) + slim/transient prompt; then results-into-browser
(grep/find highlight columns). Backlog: live output streaming, ANSI colour, per-dir history.

---

## 2026-06-20 — Fixes: console height, focused input, preview meta-on-top + width

Batch from testing the console layout:
- Console region taller (240→320) for more history space; input grabs focus on startup in console
  mode (blinking caret, ready to type — and it sits outside the columns' key controller, so typing
  doesn't trigger hjkl nav).
- Preview: **metadata block moved to the top** (header, not footer), content below.
- Preview **width robustly capped to a column**: root is now a `ScrolledWindow` with hscroll
  `Never`, and all children have small min-width (Picture can-shrink; text wraps `WordChar`; meta
  value labels wrap `WordChar` so long tokens break instead of pushing the pane wide). This was the
  "non-general" width bug — a wide image or long value used to stretch the pane past a column.
  Verified via screenshot.

---

## 2026-06-20 — Command surface stage 1: layout skeleton

Built the chat-surface layout behind a `console` feature (`mise run run-console`), kept the VTE
`terminal` feature working alongside. `console.rs` = a fixed-height (240px) region: a scrolling
transcript (vexpand, with a dim hint anchored at its bottom), a placeholder `~` bar, and a
multi-line `TextView` input pinned at the seam. In `app.rs` it's inserted after the header (above
the columns); the browser fills the rest. No execution yet — this is to feel the layout.

Gotcha: the transcript's `vexpand` bubbles up via GTK compute-expand and made the whole region
grow; fixed by `set_vexpand(false)` on the region (height-request pins it, browser takes the
slack). Verified via niri screenshot. Foundation decision for stage 2 (execution) still to confirm:
(a) stateless per-command + app-owned cwd, designed per-dir-ready (per-dir history early, per-dir
env later).

---

## 2026-06-20 — Design pivot: chat-style command surface (replacing the VTE terminal)

A long design discussion (the path bar → the prompt-drift problem → "must the terminal behave
like a terminal?"). The drift problem: a fixed GTK bar can't stay glued to a terminal prompt that
moves down as output accumulates — because prompt info lives *with* the moving prompt. Resolved by
rethinking the terminal itself.

**Converged model — a chat-style command surface, not an embedded terminal.**
Layout top→bottom: header / **command region (fixed height)** / **browser**. The command region is
a chat panel: a scrolling **history transcript** at the top (empty slack when sparse — can show
hints), the **path/git/time bar**, and a **growable multi-line input** pinned at the bottom (the
seam with the browser). Multi-line input grows *upward* (pushes the bar up), chat-style; the region
height is **fixed** (history scrolls within it) — not growing the window (no-go on niri) nor
shrinking the browser (jumpy). May A/B fixed vs growing later. On send, command + output fly up
into history; input stays at the seam. The bar is the input's permanent header → **slim live prompt
+ transient (full) prompt in history** finally coheres (and keeps per-command context in scrollback).

**Deliberate constraint:** a chat composer is not a full terminal screen, so **no in-app
full-screen/interactive TUIs** (vim/top/less/ssh-TUI) — those launch an external terminal. Accepted
— it keeps the surface to what's genuinely useful in a file tool, and most file ops reflect into the
browser anyway.

**Implementation:** custom surface (NOT VTE) — a GTK textarea input + a transcript view; commands
run via a PTY (for colors/exit codes) with ANSI parsed into styled history entries (a small parser,
or `libghostty-vt`). Replaces `terminal.rs`/VTE; build behind a new feature during the transition.

**Open decision (gates execution):** cwd + shell state —
- (a) **Stateless per-command + app-owned cwd**: each command spawns fresh in `NavState`'s current
  dir; `cd` is intercepted → navigates the browser (one cwd = nav = bar = where commands run).
  Simple, deepest integration; *but* no persistent shell env/aliases/functions across commands.
- (b) **Persistent shell session in a PTY**: feed commands to a long-lived shell, capture per
  prompt; preserves env/aliases, `cd` persists (OSC 7); more complex, closer to "a terminal."
  Lean: (a).

**Staged build:** (1) layout + growable input + transcript skeleton (test the feel); (2) PTY
execution + styled output + the cwd model; (3) powerline bar + slim/transient prompt; (4)
results-into-the-browser (grep highlight, etc.).

---

## 2026-06-20 — Breadcrumb path bar at the seam (browser↔terminal integration)

The shared concept between browser, terminal, and prompt is the current path — so a breadcrumb
built from `NavState` is the natural integration point. Added a clickable breadcrumb at the
columns/terminal seam (top of the terminal pane; below the columns when there's no terminal). It
rebuilds from `nav.path` on every change, so it reflects clicks, keyboard `hjkl`, *and* terminal
`cd`. Clicking a segment navigates the columns and cd's the shell.

Implementation: generalized the old terminal-only `navigate_to` into a core `go_to(target, sender)`
(rebuilds columns via `dir_chain` + common-prefix diff, highlights the trail, rebuilds the
breadcrumb); un-gated `ColumnInput::SelectChild` and `NavState::root` (now used by core
navigation); added `AppMsg::NavigateTo(PathBuf)`. `dir_chain` is fully core now, so its tests run
in the default build (5 tests total). Decided against literally fusing breadcrumb + prompt — the
prompt is shell-rendered text inside the VTE grid, so the seam placement gives the unified feel
instead. Verified via screenshot (breadcrumb renders at the seam).

Follow-up (agreed): slim + transient prompt so the live prompt drops the path (breadcrumb owns it)
while scrollback keeps per-command context. Opt-in; injects Starship config.

---

## 2026-06-20 — Fix: "preview only on 2nd click" was a scroll/layout race

Adding `eprintln` instrumentation made the bug vanish → it's a timing race, not a logic error.
Cause: the auto-scroll-to-right hack ran `set_value(upper)` *synchronously* inside the
hadjustment `"upper"` notify, which fires before the newly-shown preview (or new column) is
allocated — so it scrolled to a stale maximum and left the preview just off the right edge; a
second click forced another layout that revealed it. Fix: defer the scroll to `idle_add_local_once`
so it runs after allocation. (The `eprintln` had been accidentally delaying the same chain.)
Removed the debug instrumentation.

---

## 2026-06-20 — Refactor P7: test seams

Extracted pure functions and covered them with unit tests (no display server needed): `util::
format_size`, `preview::is_textual`, `ghostty::parse_str` + `ghostty::resolve` (the config/theme
parser + override precedence + palette indexing the review flagged as zero-coverage edge cases),
and `app::dir_chain` (the path-chain / navigation math, extracted from `App::chain_for`). 7 tests
green (`cargo test` = 2 default; `--features terminal,syntax` = 7). `mise run lint` clean.

---

## 2026-06-20 — Refactor P3a: PreviewPane → relm4 Component

Promoted the preview from a plain struct (poked via `show`/`hide`) to a relm4 `SimpleComponent`
with inputs `Show(gio::File)` / `Hide`. `App` now holds a `Controller<Preview>`, embeds
`preview.widget()`, and sends messages via `preview.emit(...)` — idiomatic, encapsulated, and
the right seam for the planned structural-preview growth. The `#[watch] set_visible` handles
show/hide. Also added a unit test for `is_textual`.

Note on P3b (TerminalPane → Component): deferred. The terminal already has the `TerminalBackend`
trait as its swap seam (VTE→Ghostty) and a clean message-ish boundary via the `on_dir_change`
callback; converting it to a full relm4 Component is churn with little marginal value right now.
Revisit if/when the terminal grows more behavior.

---

## 2026-06-20 — Refactor P2: simpler selection model (SelectionCause)

Replaced the three-flag selection logic (`suppress` + `desired` + `desired_emit`) with two
fields: `desired: Option<PathBuf>` and `cause: SelectionCause { User, Programmatic }`. The
selection-changed handler swallows the *echo* of our own programmatic selection (when
`cause == Programmatic` and the new selection equals `desired`); anything else is the user's
intent (sets `desired`, `cause = User`, emits). `apply_desired` just re-selects `desired`; the
handler decides emit-vs-swallow from `cause` — so persistence of a user selection re-emits (the
preview follows), while the terminal highlight stays silent. Keyboard moves set `cause = User`
first. Drops one `Rc<Cell>` and the entangled boolean; same behavior, clearer rule.

---

## 2026-06-20 — Refactor P1: NavState as the single source of truth

Per the architecture review. Replaced the four hand-synced, partly terminal-gated state fields
(`focused_col`, `root_path`, `active_dir`, `column_dirs`) with one **unconditional** `NavState
{ path: Vec<PathBuf>, focused }`. `path` has one entry per column (`path[0]` = root); the column
widgets are kept in sync with it. `active_dir` is now just `nav.deepest()` (= `path.last()`),
`root` is `path[0]`. The non-terminal build now maintains the same path model (it previously had
none), which is what the planned treemap/breadcrumb will render from. `nav.path.len()` is the
column count used by keyboard nav, so the field is read in both builds. Behavior unchanged;
builds clean both configs, `cargo test` green, no runtime warnings.

Next refactors: P2 (simplify the selection `desired/desired_emit/suppress` model), P3 (promote
panes to relm4 Components), P7 (more tests).

---

## 2026-06-20 — Consolidation: TerminalBackend trait, catch-up, scroll-to-visible

- **`TerminalBackend` trait** (terminal.rs): `widget()` / `set_directory()` / `catch_up()`. The
  VTE impl is now `VteTerminal`; `crate::terminal::backend(...)` returns `Box<dyn TerminalBackend>`,
  and `App` holds the boxed trait object — the seam for a future Ghostty backend.
- **Catch-up action**: a header-bar button (`go-jump-symbolic`) → `AppMsg::CatchUp` →
  `terminal.catch_up(active_dir)`, which feeds Ctrl-E + Ctrl-U to discard any half-typed line,
  then cds. The manual override for when smart-cd holds back.
- **Keyboard scroll-to-visible**: enabled the GTK 4.12 API feature (added a direct `gtk4` dep
  with `v4_12` so Cargo unifies it across the graph) and call `ListView::scroll_to` after a
  keyboard `MoveSelection`.

Also ran an architecture review (see the review notes folded into the plan): the next refactors
to do before treemap are a single unconditional `NavState` (path as source of truth), simplifying
the `desired/desired_emit/suppress` selection model, promoting the panes to relm4 Components, a
shared `util.rs` (de-dup `format_size`/attrs/quoting), and test seams for the pure logic.

---

## 2026-06-20 — Tweaks: preview width, lighter dimming, real toggle

- Preview pane back to a regular column width (240) — reads as just another column.
- Hidden-file dimming lightened (opacity 0.45 → 0.6).
- Replaced the icon ToggleButton with a labelled `gtk::Switch` ("Show hidden") in the header bar.

---

## 2026-06-20 — Hidden-files toggle

Each column's model chain now has a `FilterListModel` whose `CustomFilter` reads a shared
`show_hidden` flag (`Rc<Cell<bool>>`, passed in via `ColumnInit`). A `ToggleButton` in the header
bar flips the flag and broadcasts `RefreshFilter` to every column (`filter.changed(Different)`).
Default = show (dimmed); toggle hides. This header bar is the planned home for sorting options.
(The dimming itself landed with the column-robustness commit.)

---

## 2026-06-20 — Force dark theme (fix light-mode black-on-black)

In light mode the explorer showed black text on our forced-dark pane background (we pin the pane
bg to the Ghostty dark `#222226`, but label text followed the system theme). Since the terminal
is always Ghostty-dark, honoring system light/dark for the panes can't look cohesive anyway — so
we **force the app dark** (`adw::StyleManager::set_color_scheme(ForceDark)`) and set the explorer
text color to the Ghostty foreground in the same rule. Simplest cohesive fix; revisit only if we
ever want a light-themed variant.

---

## 2026-06-20 — Column robustness: selection persistence, overview header, hidden dimming

- **Fixed two selection bugs**, both rooted in the `GtkDirectoryList` refresh/async-load dropping
  the `SingleSelection`: (1) the highlight vanishing on a live refresh — `~/.claude.json` churns
  because Claude rewrites it; (2) "preview only appears on the 2nd click" when clicking during a
  load. Fix: remember the chosen path (`desired`) and re-apply it on every `items-changed`,
  re-emitting so the preview/columns follow. The terminal-driven highlight uses the same path but
  suppressed (`desired_emit = false`) so reverse-sync doesn't loop. (CPU stays ~11% on load — no
  runaway from the re-apply.)
- **Per-column header**: folders / files / total (immediate, non-recursive) size, recomputed on
  `items-changed`. Added `standard::size`.
- **Hidden files dimmed** via a `.hidden` row class (full hide-toggle next).
- FS changes from the terminal already refresh columns (`GtkDirectoryList` monitors); the
  persistence fix makes that robust.

---

## 2026-06-20 — Preview polish: content inset, always-on metadata, icon fallback

Feedback round on the preview pane:
- Content inset (top/sides) now matches the columns' 8px list padding, via TextView margins
  (`set_top/bottom/left/right_margin`) rather than CSS (GtkSourceView doesn't honor CSS padding
  on its text area).
- The metadata is now an **always-visible compact footer** below the content (separator + Name /
  Type / Size / Created / Modified), instead of a fallback-only page. Added `time::created`.
- Files we can't render inline (binary, etc.) show a large themed icon in the content area
  rather than nothing.

---

## 2026-06-20 — Syntax highlighting in the preview (GtkSourceView)

Chose **GtkSourceView** (`sourceview5` 0.9, matching gtk4 0.9) — the GTK-native source viewer
with built-in language definitions (Markdown, JSON, + hundreds) and dark style schemes. It's a
drop-in `GtkTextView` subclass, so far less work than wiring syntect's highlight spans into
TextView tags. Behind a `syntax` feature (needs the `gtksourceview5` system lib).

When enabled, the preview's text page is a `sourceview5::View`/`Buffer` with line numbers and a
dark scheme (`Adwaita-dark`, falling back to classic-dark/oblivion/solarized-dark). On show, the
language is detected via `LanguageManager::guess_language(filename, content_type)`. Without the
feature it falls back to the plain `TextView`. Compiled + ran clean with `terminal,syntax`
(gtksourceview 5.20). `mise run run-term` now enables `terminal,syntax`.

This is highlighting only; *structural* previews (rendered Markdown, collapsible JSON tree) are
parked in the Phase 3 backlog.

---

## 2026-06-20 — Preview moved into the column stack

Per feedback, the preview shouldn't be a pinned right pane — it should be the rightmost column
of the scrolling stack, just after the selected file's column. Restructured: the scroller's
child is now a `stack_box` (HBox) holding the factory `columns_box` *and* the preview widget, so
both scroll together and the preview sits right after the columns. Since a file selection
truncates columns to the selected one, the preview always lands immediately to its right.
Widened to ≈2× a column (480px). Dropped the separate `main_area` wrapper; the keyboard
controller now lives on `columns_scroller` (still excludes the terminal, which is the paned's
other child). Builds clean; launches without warnings.

Next (requested): syntax highlighting / structure for at least Markdown and JSON — likely via
GtkSourceView (`sourceview5`), the GTK-native source viewer with built-in language definitions.

---

## 2026-06-20 — Phase 1: file preview pane + keyboard navigation

**Preview pane** (`preview.rs`, plain `PreviewPane` struct like `TerminalPane`): a fixed-width
pane to the right of the columns (in a new `main_area` HBox), hidden until a file is selected.
On a file selection it queries the file info and shows: image (`gdk::Texture::from_file` →
`Picture`), text (UTF-8, capped at 256 KB; strict so binary falls through), or a metadata grid
(name/type/size/modified). Shares the terminal background and gets a left separator. (Avoided
`ContentFit`/`Picture` v4_8 builder — not in our gtk feature set; `Picture::new()` scales by
default.)

**Keyboard navigation:** columns gained `MoveSelection(delta)`, `SelectFirst`, `GrabFocus`
inputs. An `EventControllerKey` on `main_area` (capture phase) maps arrows + vim `hjkl` to
`AppMsg::Nav`: up/down move the selection within `focused_col` (emitting a normal selection, so
preview/columns/terminal all follow); right/left move between columns (right does SelectFirst +
GrabFocus on the next column). Scoping the controller to `main_area` — not the window — is what
keeps it from stealing `hjkl` while typing in the terminal (which lives in the paned's other
child). `focused_col` tracks the active column (set on every selection).

Notes: dropped the `gtk::ListView::scroll_to` call (v4_12-gated, not in our features) — selection
moves but doesn't auto-scroll-to-visible yet; minor. Startup focus is grabbed on column 0 (may
need a click if it doesn't take before first map). Verified: both feature configs compile and the
app launches and stays up with no warnings/criticals; interactive feel (key nav, preview
rendering) is for the user — screenshotting our window is unreliable here (focus contention with
the session's own Ghostty).

Backlog captured from testing feedback: terminal "catch up" action (discard input + jump), and
the split divider still reading slightly thick.

---

## 2026-06-20 — Fix: forward-cd regression + thin split divider

Testing surfaced that browse→terminal cd had regressed (reverse + highlight still fine).

- **Root cause:** the "smarter cd" detected typing via VTE's `commit` signal, but `commit`
  also fires for the terminal's automatic replies to queries (cursor-position reports, etc.),
  so `dirty` got stuck true and *every* auto-cd was skipped. **Fix:** detect unsubmitted input
  with a key controller instead (`EventControllerKey`, capture phase) — `dirty` is set only by
  real keystrokes; Enter/Escape/Ctrl-C/U/D clear it. Terminal output/replies can't affect it.
  (Worst case if the controller ever misses: `dirty` stays false → cd always fires, i.e. the
  safe direction.)
- **Split divider:** narrow `Paned` handle + `paned.split > separator` CSS so it matches the
  1px column separators.

Debugging note (cost me time): the app is a **single-instance GtkApplication**, so relaunches
forwarded to a stale instance and exited — instrumented builds logged nothing and screenshots
showed old/focus-contended windows. `pkill -f 'target/debug/astrolabe'` also matched its
own shell (exit 144). Use `pkill -x astrolabe` + `setsid` for a clean instance. Screenshot
validation is unreliable here anyway (the conversation's own Ghostty grabs focus), so this fix's
final check is interactive.

---

## 2026-06-20 — Terminal feel pass: cohesive chrome, path highlight, smarter cd, padding

Refinements after "feels much more natural", per a punch-list:
- **Cohesive chrome:** dropped the window transparency — it read as two floating windows over
  the desktop. Window is opaque again; the explorer pane background is set at runtime (via
  `set_global_css`) to the terminal's bg (dankcolors `#222226` from the Ghostty config) so both
  panes are one surface. (`background-opacity` dropped from the config reader.)
- **Path highlight on cd:** terminal-driven navigation now highlights the followed trail —
  each parent column programmatically selects the child entry (`ColumnInput::SelectChild`),
  retried as the async `DirectoryList` populates, guarded by a `suppress` flag so the
  programmatic selection doesn't echo back as a user navigation.
- **List padding:** 8px inset on the column listviews (horizontal + above the first row).
- **Smarter cd** (user chose "don't cd while I'm typing"): track unsubmitted input via VTE's
  `commit` signal (newline/Ctrl-C/Ctrl-U clear it); `set_directory` skips while dirty, so it
  never clobbers a half-typed line.
- Dropped **"open terminal here"** from the backlog — redundant now that clicking a dir cd's there.

(Note: the path-highlight needs an interactive cd to observe; logic verified to compile and the
rest confirmed via niri screenshot — cohesive bg, padding, clean prompt.)

---

## 2026-06-20 — Terminal UX: Ghostty look, clean prompt, incremental sync, resizable split

The wager held ("kinda cool"), so polished the terminal toward daily-driver feel.

- **Ghostty look, read live** (`ghostty.rs`): a small parser for `~/.config/ghostty/config`
  + its referenced theme (config overrides theme). Applied to VTE: font (JetBrainsMono Nerd
  Font 11), `cell-height-scale` from `adjust-cell-height`, dankcolors palette/fg/bg, white
  cursor, selection colors, `background-opacity`. Reading at runtime means matugen theme
  regens are picked up for free.
- **Clean prompt**: the prior build spawned `$SHELL` (zsh → p10k/CachyOS wizard). Now we spawn
  the login shell **fish** (matching Ghostty, which has no `command=` so uses the passwd shell)
  with `-C 'function fish_greeting; end'` to blank the CachyOS fastfetch greeting. Result: fish
  + Starship, clean.
- **Incremental sync** (`navigate_to`): instead of clear-and-rebuild, diff the current column
  dirs (`column_dirs`) against the target chain, pop past the common prefix, push only the new
  tail. Maximises visual stability; also makes echoed cds no-ops. `column_dirs` mirrors the
  factory and is maintained on both selection and terminal-driven moves.
- **Resizable split**: replaced the appended fixed-height terminal with a vertical `gtk::Paned`
  (start = columns, end = terminal, end non-resizing/non-shrinking).
- **Transparency**: window background set transparent via CSS (`window.se-root`), columns pane
  given an opaque backdrop, VTE paints its own 0.95 bg → desktop shows through the terminal
  only. Effect is subtle on niri (no blur); flagged for a later keep/drop decision.

**Bug found via screenshot + fixed:** the terminal spawned in `$HOME`, reported that cwd via
OSC 7 on startup, and the (working!) reverse-sync yanked the navigator to `~`. Fix: spawn the
shell in the navigator's root dir so both start aligned. Verified by focusing our window by
app-id (`niri msg --json windows` → `focus-window` → `screenshot-window`) — columns and prompt
both show the launch dir. (Targeting by app-id matters: a plain `screenshot-window` had grabbed
whatever was focused — once Cider's onboarding.)

Interactive feel of the tightened sync is the next thing for the user to judge.

---

## 2026-06-20 — Terminal embedded + bidirectional cwd sync (the wager)

Completed the spike by adding an embedded terminal and wiring it to the navigator both ways —
the core wager is that browse + terminal together are genuinely useful.

- **vte4 0.8** is the gtk4-0.9-compatible release (0.10 needs gtk4 0.11). Two API corrections
  from the first guess: `spawn_async` takes `argv: &[&str]` (not `&[&Path]`) and a
  `child_setup: Fn()` closure (not `Option`). `feed_child(&[u8])`, `current_directory_uri()
  -> Option<GString>` confirmed from source.
- **Sync, both directions:**
  - browse → terminal: `TerminalPane::set_directory` feeds `cd <quoted path>` to the running shell.
  - terminal → browse: a `"current-directory-uri"` notify (OSC 7) rebuilds the column stack to
    that path via `App::navigate_to`.
  - Echo loop broken with guards: `last_dir` (the terminal ignores a cd it just sent) and
    `active_dir` (the app ignores the OSC 7 echo of its own selection).
- **Verified** by launching on the niri session and screenshotting the window
  (`niri msg action screenshot-window` + `wl-paste`): columns render with icons/dirs-first/
  chevrons, and the VTE shell runs embedded below. Interactive feel of the sync is the user's
  call — can't be judged from a screenshot.
- Notes: the launched `$SHELL` was zsh (p10k wizard showed). OSC 7 reverse-sync relies on shell
  integration — fish emits it natively; zsh/bash get it from `/etc/profile.d/vte.sh` (shipped by
  the `vte4` package). `TerminalPane` is a plain struct for now (not a relm4 component) — it's the
  seam for the future `TerminalBackend` (VTE → Ghostty). Pane is fixed-height; resizable split and
  "open terminal here" are deferred.

---

## 2026-06-20 — Phase 0 gate PASSED: native scroll feel confirmed

Tested the spike interactively on the Wayland session. **Scroll feel is good** — the
trackpad kinetic/inertial momentum decelerates natively, the way Nautilus does and the way
GPUI conspicuously did *not*. This validates the central thesis of the whole project: GTK4
over GPUI was the right call precisely on the load-bearing requirement (native feel), and
GPUI's stalled Wayland-scroll PR no longer matters to us.

Two scroll-polish wants surfaced, both deferred to Phase 3 (neither is a blocker):
- **Kinetic speedup** — scrolling could be a touch faster per gesture. GTK4 exposes
  `kinetic-scrolling` as on/off only; there's no public deceleration/speed knob, so tuning
  means a custom scroll controller adjusting scroll deltas.
- **Overscroll bounce** — there's no macOS-style rubber-band at the edges. GTK4 has no
  built-in bounce (only a faint undershoot shadow), so this is genuinely custom: detect
  overscroll past the adjustment bounds and animate a spring-back transform
  (`adw::SpringAnimation` is the natural tool).

Decision impact: GTK4 is now locked as the stack. Next real fork is build-fresh vs. fork
`euclio/fm` (still leaning build-fresh + borrow).

---

## 2026-06-20 — Phase 0 spike: it builds and runs

Assessed `euclio/fm` with two sub-agents (one on the column/view/nav architecture, one on
build infra) and used the findings to write the first runnable code.

**What fm taught us (and we borrowed):**
- Columns = a `FactoryVecDeque` of directory components; model chain is
  `GtkDirectoryList → SortListModel → selection → GtkListView`.
- The per-row `gio::File` comes from the synthetic **`"standard::file"`** attribute that
  `GtkDirectoryList` attaches to each `GFileInfo` (the one non-obvious API detail).
- Stack: relm4 0.9 / gtk4 0.9 / libadwaita 0.7, **MIT**. System deps: gtk4, libadwaita,
  libpanel, gtksourceview5, poppler.

**Two deliberate simplifications vs fm** (to keep the spike's system deps to what's already
installed — gtk4 + libadwaita):
- Plain horizontal `gtk::Box` instead of `libpanel`'s `Paned` (no resizable dividers yet;
  fine for a spike).
- `GtkSingleSelection` with single-click drill-in instead of `MultiSelection` (simpler, and
  matches the "click to expand the next column" feel we want).

**Infra:** rustup was present but had no default toolchain; rather than set a system-wide
default, mise pins Rust 1.96.0 for the project (`mise.toml`) and provides the task runner.
The `mise run` task runner additionally needs the `usage` CLI (it errors without it), so
that's pinned in `mise.toml` too and installs automatically.

**Result:** builds clean (after dropping one unused import) and **launches + renders on
Wayland** (6-second smoke test, no crash, no GLib criticals). The binary stays up and shows
the starting directory as the first column.

**Still open:**
- The real Phase-0 gate — *does the trackpad scroll feel native?* — needs interactive testing;
  it can't be judged headlessly. This is the whole reason GPUI was set aside, so it's the
  decision point before investing further.
- The `terminal` feature is scaffolded but not compile-verified: needs `vte4` installed
  (`pacman -S vte4`) and possibly a `spawn_async` signature tweak.
- Fork vs. build-fresh on fm: currently leaning **build-fresh + borrow**, since the spike
  already stands alone, we want a clean/permissive base, and we need terminal integration
  that fm doesn't have.

---

## 2026-06-20 — Deep research: GTK4 stack, terminal options, Miller-columns design

Goal of this round: validate the GTK4 direction with concrete libraries — check forgetty's
status, find GTK4 libs to use or learn from, and pull in any useful Miller-columns research
— then turn it into a real architecture and phasing.

### Findings

**`euclio/fm` is the key discovery.** A Rust + GTK4 + relm4 file manager that *already
implements Miller columns*, **MIT-licensed**, ~245★, 143 commits, early-stage ("manipulating
important files with it risks data loss"). Uses `libpanel`, `libadwaita`, `GtkSourceView`. No
terminal. This is a far better starting point than porting Pantheon's Vala/GTK3 — same
language, same toolkit, same view paradigm, permissive license. Pantheon Files drops to a
*secondary* behavioral reference.

**Terminal embedding — VTE4 first, Ghostty later.**
- `libghostty-rs` (Uzaaft) — Rust FFI + safe API for libghostty-vt, but renders via
  **macroquad**, not GTK. So it gives the VT *engine* in Rust but no GTK widget; we'd render
  cells to a GTK surface ourselves (significant work).
- `forgetty` (vikgmdev) — the one GTK4 + Ghostty terminal, but **daemon-architected** and of
  unknown/early maturity. Embedding a daemon-client terminal into our process is awkward.
- The libghostty ecosystem skews to SwiftUI/AppKit and Flutter; **GTK4 + Ghostty is
  under-served.**
- `VTE4` (vte 0.80, GTK4) is mature, LGPL, and proven in Rust+GTK4 (e.g. OxTerm with tabs +
  split panes).
- → Decision: ship the MVP terminal on **VTE4** behind a `TerminalBackend` trait, and swap to
  a Ghostty backend later when forgetty/libghostty-rs (or a GTK renderer over libghostty-vt)
  is ready. Do not block the project on Ghostty.

**Widget correctness.** `GtkColumnView` is a *table-with-columns* widget — **not** Miller
columns. Miller columns = a horizontal stack of `GtkListView`s, one per directory level. Each
list should be backed by **`GtkDirectoryList`**, a `GListModel` that enumerates a directory
asynchronously and updates live via a file monitor — this hands us async loading + inotify
for free. `GtkListView` virtualizes rows, so large directories are fine.

**Miller-columns UX research.**
- One level per column aligns with **Hick's Law** (fewer choices → faster decisions) and the
  **7±2** working-memory limit — keep columns scannable.
- Known failure mode: deep nesting packs in more columns until each is too narrow, forcing
  horizontal scroll. Finder's fix: **fixed/min column width + auto-scroll** to keep the
  active + preview columns visible. We adopt that.
- There's research on Miller columns for **graph / knowledge-base navigation** (e.g. library
  interfaces over knowledge graphs), not just file trees — fuel for the longer-term
  "insightful navigator" goal (follow symlinks, tags, or relations as columns).

### Architecture & phasing rationale
- Navigation state modeled as a **path (list of selected entries)**; columns are a pure
  function of that path → predictable and fully keyboard-driveable. Selecting an entry
  truncates columns to the right and appends the next column (dir) or a preview pane (file).
- **Fork-vs-scratch:** lean toward forking / heavily borrowing from `euclio/fm` (MIT) for the
  column core, since it already solves the hard part; decide for real after a Phase-0 spike.
  We're read-mostly, so fm's "data loss" caveat (file ops) matters less to us.
- Phase 0 exists specifically to **re-validate native Wayland kinetic scroll feel** on
  GtkListView before investing — that feel is the whole reason GPUI was set aside.

See the README for the resulting architecture and roadmap.

---

## 2026-06-19 — Initial exploration and framework decision

Starting question: is a sleek, Finder-style column file browser realistic to build on
Linux, and how — Electron-wrapping yazi, or something else?

**Rejected wrapping yazi.** Its DDS IPC coordinates *running* yazi instances; it's not a
headless backend API. The only reusable part (directory listing) is trivial (`std::fs`); the
hard parts (thumbnails, mounts/trash, file ops, inotify, drag-drop) don't exist in yazi in
reusable form.

**Existing GUI apps tried and rejected** by the user: Pantheon Files (the one Linux manager
with a real column view) and COSMIC Files (column view still only a feature request) — neither
felt right.

**libghostty turned out to be embeddable now** (not just the VT parser, as Hashimoto's older
essay implied): cmux (macOS), forgetty (GTK4), GPUI+Ghostty, and ghostty-web (Ghostty VT in
WASM, rendered in a DOM). So Ghostty can be embedded natively or in a webview; you pair its
engine with a renderer.

**Architecture matrix considered** (navigator × terminal, each native or web):
- A. All-native GTK4 — best Wayland scroll feel, most cohesive. ← chosen
- B. All-native GPUI (+ gpui-component) — highest visual ceiling, but blocked by Wayland
  scroll (below).
- C. Native shell + webview navigator + native terminal — worst hybrid (WebKitGTK feel-tax
  *and* native↔web bridge pain). Dropped.
- D. All-web in one DOM (Electron + ghostty-web) — cleanest *web* integration, but heavy and
  not native feel.

**Tauri rejected:** its most-cited weakness is Linux/WebKitGTK — the weakest engine, unpinnable,
worst at exactly the "smooth feel" things (scrolling, `backdrop-filter`, fonts). For a
Linux-only, feel-driven app that lands squarely on us.

**The deciding factor — Wayland scroll feel.** On Wayland the *toolkit* owns scroll physics.
GTK4 is the reference implementation; GPUI doesn't match native scroll yet — a tracked gap
([zed#14473](https://github.com/zed-industries/zed/issues/14473), plus #10081/#45857/#17230).
The user had already felt GPUI's non-native scroll. The fix,
[PR #55857](https://github.com/zed-industries/zed/pull/55857), is *implemented* (tests + demo
video 2026-06-19) but **stalled**: opened 2026-05-06 by a first-time contributor with zero
maintainer reviews after ~6 weeks. Realistically months from merging, and GPUI is pre-1.0
(git pin) regardless. → GPUI is a "watch this PR," not a bet.

**GPUI licensing note:** the `gpui` crate is **Apache-2.0** (verified in its `Cargo.toml`),
separate from the Zed app's GPL-3.0; `gpui-component` (longbridge) adds virtualized List/Table
+ dock layout. Genuinely attractive once the scroll gap closes.

**Decision:** build on **GTK4 + Rust**. Native Wayland scroll feel is the load-bearing
requirement and GTK4 is the gold standard.
