# space-explorer

A sleek, native-feeling **Miller-column file navigator** (macOS Finder "column view")
for Linux/Wayland, with an **integrated Ghostty terminal pane** — built to give a
coherent mental model of the machine, not to be a full file-operations manager.

> Status: design / decision phase. No code yet. This document is the synthesis of the
> research and discussion that led to the chosen direction.
> Research current as of **2026-06-20**.

## Why

macOS Finder's column (Miller-columns) view is the one file-management affordance
missing on Linux. Existing GUI options were tried and didn't satisfy:

- **Pantheon Files** (elementary) — the only Linux GUI manager with a real column view,
  but didn't feel right.
- **COSMIC Files** — column view is still only a feature request.

The terminal option (yazi) is excellent but inherently can't deliver the wide,
mouse-driven, "many columns of history at a glance" feel that's the whole point.

The actual need is **navigation + mental model + an always-there terminal**, *not*
reimplementing file operations (those stay in the terminal / yazi).

## Hard constraints

- **Linux-only**, **Wayland** (CachyOS / Arch).
- **Native feel is the soul of the project** — smooth, native scrolling especially.
  Scrolling is the *central* interaction of a column navigator, so its feel is
  load-bearing, not cosmetic.
- **Ghostty** as the embedded terminal (or its engine), ideally sharing Ghostty config.
- **Rust** preferred.

## Options explored

### Don't wrap yazi
yazi's IPC (DDS) is for coordinating *running* yazi instances, not a headless backend
API. The only part worth reusing — directory listing — is trivial (`std::fs`). The hard
parts of a file manager (thumbnails, mounts/trash, file ops, inotify, drag-drop) don't
exist in yazi in reusable form. Wrapping it buys nothing.

### libghostty is embeddable *now* (2026)
Earlier "only the VT parser ships" framing is outdated. As of 2026 the Ghostty engine is
embedded in real apps across native and web rendering:

- **cmux** (macOS, ~22k★) — full terminal built on libghostty for rendering; reads your
  Ghostty config.
- **forgetty** — a **GTK4 terminal for Linux** built on the Ghostty VT engine. ← direct
  proof of the chosen stack.
- **GPUI + Ghostty** — documented working combo (Zed's GPU framework).
- **ghostty-web / vscode-bootty / obsidian-ghostty-terminal** — Ghostty's VT engine in
  **WASM**, rendered in a DOM (so "Ghostty in a webview" is also possible).

Nuance: there is no single turnkey "official Linux Ghostty widget" yet — you pair
Ghostty's engine with a renderer (GTK4, GPUI, or WebGPU/canvas). For each, a working
project already exists to crib from.

### Architecture matrix (navigator × terminal, each native or web)

| Option | Navigator | Terminal | Verdict |
|---|---|---|---|
| **A. All-native GTK4** (gtk-rs/relm4) | GTK widgets | Ghostty-on-GTK4 (forgetty) / VTE | **Front-runner** — best Wayland scroll feel, most cohesive, no WebKitGTK |
| **B. All-native GPUI** (+ gpui-component) | virtualized list + dock | Ghostty (GPUI) | Highest visual ceiling, but blocked by Wayland scroll (see below) |
| **C. Native shell + webview navigator + native terminal** | WebKitGTK pane | native Ghostty pane | Weakest hybrid — WebKitGTK feel-tax *and* native↔web bridge pain (drag-drop). Drop. |
| **D. All-web in one DOM** (Electron + ghostty-web) | HTML/CSS | Ghostty via WASM | Cleanest *web* integration; Electron avoids WebKitGTK, but heavy & not native feel |

### Framework notes

- **Tauri** — rejected. Its single most-cited weakness is **Linux/WebKitGTK** (the engine
  it uses there is the weakest of the three, can't be pinned, and is worst exactly at the
  "smooth feel" things: scrolling, `backdrop-filter`, fonts). For a Linux-only,
  feel-driven app, that lands squarely on us.
- **GPUI** — open source, **Apache-2.0** (verified in the crate's `Cargo.toml`; *not* GPL
  like the Zed app), but pre-1.0, lives in the Zed monorepo (pin to a git rev, frequent
  breaking changes). **gpui-component** (longbridge, third-party) adds virtualized
  List/Table + dock/panel layout — a strong fit for columns.
- **Pantheon Files** — Vala + GTK3 + Granite, GPL-3.0. The one codebase with a *working*
  Miller column view (`AbstractDirectoryView.vala`). Use as a **reference/blueprint**, not
  a fork base (not Rust, GTK3).
- **COSMIC Files** — Rust on libcosmic (iced), GPL-3.0-or-later, pre-alpha. Has file-op
  plumbing (mounts/trash/ops) but **no column view yet**; iced+Ghostty is less proven.
  Viable as a fork only if reusing plumbing outweighs those unknowns + GPL lock-in.

## The deciding factor: Wayland scroll feel

On Wayland the **toolkit** owns scroll physics (the compositor supplies no momentum), so
each framework must implement kinetic/inertial scrolling itself.

- **GTK4 is the reference toolkit-side implementation** — the behavior others are asked to
  match. Safest choice for native scroll feel.
- **GPUI does not match native scroll on Wayland yet** — a known, tracked gap:
  - [zed#14473](https://github.com/zed-industries/zed/issues/14473) — "Implement kinetic /
    inertial scrolling for Linux (Wayland)" (opened 2024-07-15, ~136★)
  - related: [#10081](https://github.com/zed-industries/zed/issues/10081) (slow trackpad),
    [#45857](https://github.com/zed-industries/zed/issues/45857) (hitching),
    [#17230](https://github.com/zed-industries/zed/issues/17230)
  - **Fix PR [#55857](https://github.com/zed-industries/zed/pull/55857)** — implements
    kinetic scrolling, has tests + a demo video (2026-06-19). **But: opened 2026-05-06 by
    a first-time contributor with zero maintainer reviews after ~6 weeks of review
    requests.** Implementation looks done; the *merge* is stalled. Realistically **months
    away, not weeks**, and may be reworked before landing. Even merged, GPUI is pre-1.0
    (git pin).

This is decisive: scrolling is the core interaction, the user has already felt GPUI's
non-native scroll, and the fix has no maintainer traction. → GPUI is a **"watch this,"
not a bet**.

## Decision

**Build on GTK4 + Rust (gtk-rs / relm4).**

- Native Wayland scroll feel (the load-bearing requirement) — GTK4 is the gold standard.
- Ghostty pane via **forgetty** (GTK4 + Ghostty VT engine).
- Column-view widget logic cribbed from **Pantheon Files** (`AbstractDirectoryView.vala`),
  reimplemented in Rust/GTK4.
- Freedesktop integration (trash, mounts, thumbnails) comes relatively cheap on this stack.
- Our own code stays permissively licensable (Pantheon used only as a reference, not
  copied).

**Re-evaluate GPUI** if/when [#55857](https://github.com/zed-industries/zed/pull/55857)
merges and stabilizes — its `gpui-component` dock+virtualized-list story is a great fit and
the only remaining blocker is the scroll gap.

## Next milestone

**"Three live columns + a working Ghostty pane in one GTK4 window."**

- [ ] GTK4 + Rust skeleton (gtk-rs or relm4), single window.
- [ ] Horizontal stack of N column views; clicking an entry pushes the next column;
      path = scroll position. (Study Pantheon's column widget for behavior.)
- [ ] Verify native kinetic scroll feel on Wayland (the thing that disqualified GPUI).
- [ ] Embed a Ghostty terminal pane (start from forgetty), sharing Ghostty config.
- [ ] Wire "open terminal here" / "reveal in pane" between navigator and terminal.

## References

- libghostty ecosystem: <https://github.com/Uzaaft/awesome-libghostty>
- forgetty (GTK4 + Ghostty): see awesome-libghostty
- cmux: <https://github.com/manaflow-ai/cmux>
- GPUI: <https://github.com/zed-industries/zed/tree/main/crates/gpui> (Apache-2.0)
- gpui-component: <https://github.com/longbridge/gpui-component>
- COSMIC Files: <https://github.com/pop-os/cosmic-files> (GPL-3.0)
- Pantheon Files: <https://github.com/elementary/files> (GPL-3.0, Vala/GTK3)
- Wayland scroll fix PR: <https://github.com/zed-industries/zed/pull/55857>
