# Standalone packaging

Install Space Explorer as a real desktop app (launcher entry + icon + binary on
`PATH`), so it runs without `mise run`:

```sh
mise run install     # → ~/.local  (override with PREFIX=/usr/local sudo …)
mise run uninstall
```

`install.sh` builds the release binary (`--features console,syntax,treemap,pdf`),
copies it to `$PREFIX/bin/space-explorer`, and installs a `.desktop` entry whose
`Exec` is the **absolute** binary path (graphical launchers don't inherit your
shell `PATH`). It also makes Space Explorer offerable as a folder handler
(`MimeType=inode/directory`). With `$PREFIX/bin` on your `PATH`, the
[`explore`](../contrib/explore.fish) command and a terminal `space-explorer` work too.

## App icon

The `.desktop` references the icon name `dev.wopperer.SpaceExplorer`. Drop a
**square SVG** at `dist/dev.wopperer.SpaceExplorer.svg` and (re-)run
`mise run install` — until then the launcher shows a generic icon (the app is
otherwise fully installed).

Some freely-licensed sources for a space-themed icon (see the project chat for
specific picks). Prefer a **no-attribution** license to keep things simple:

- **Microsoft Fluent Emoji** — MIT, colorful (🚀 rocket, 🔭 telescope, 🪐 ringed
  planet, 🛰️ satellite, 🧭 compass): <https://github.com/microsoft/fluentui-emoji>
- **Google Noto Emoji** — Apache-2.0, clean/flat: <https://github.com/googlefonts/noto-emoji>
- **openclipart** / **SVG Repo (CC0 section)** — public domain, quality varies:
  <https://openclipart.org> · <https://www.svgrepo.com>
- Attribution-required (credit in About/README): **Twemoji** (CC-BY 4.0),
  **OpenMoji** (CC-BY-SA 4.0 — also share-alike on edits).
