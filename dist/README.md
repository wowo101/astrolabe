# Standalone packaging

Install Astrolabe as a real desktop app (launcher entry + icon + binary on
`PATH`), so it runs without `mise run`:

```sh
mise run install     # → ~/.local  (override with PREFIX=/usr/local sudo …)
mise run uninstall
```

`install.sh` builds the release binary (`--features console,syntax,treemap,pdf`),
copies it to `$PREFIX/bin/astrolabe`, and installs a `.desktop` entry whose
`Exec` is the **absolute** binary path (graphical launchers don't inherit your
shell `PATH`) and whose `Exec` takes `%U`, so launchers can pass folders, files and
`file://` URIs. It also makes Astrolabe offerable as a folder handler
(`MimeType=inode/directory`) without making it the default (see below). With `$PREFIX/bin` on your
`PATH`, launching `astrolabe [DIR|FILE|URI]` from a terminal works too.

The installed (release) binary is a **single instance**: a second launch hands its arguments to the
running Astrolabe, which opens a new window there (a file opens its folder with the file selected),
and exits. So after `mise run install`, quit the running instance (Ctrl+Q) to get the new binary.
Debug builds (`cargo run`) stay independent processes; `ASTROLABE_UNIQUE=1` makes one unique.

## Default file manager

```sh
mise run set-default     # dist/set-default.sh   (same PREFIX as install)
mise run unset-default   # dist/unset-default.sh
```

`set-default.sh` makes the installed Astrolabe the desktop's file manager:

- `xdg-mime default dev.wopperer.Astrolabe.desktop inode/directory`, so `xdg-open DIR` and
  "Open folder" in other apps land in Astrolabe. The previous handler is recorded in
  `$XDG_STATE_HOME/astrolabe/previous-folder-handler` (a re-run keeps the original).
- a session D-Bus service file, `$XDG_DATA_HOME/dbus-1/services/org.freedesktop.FileManager1.service`
  (`Exec=<prefix>/bin/astrolabe --gapplication-service`), so "Show in folder" (Firefox, Chromium and
  many other apps call `org.freedesktop.FileManager1`) can start Astrolabe when it isn't running. A
  user service file outranks the system one (e.g. Nautilus's); one that was already there and isn't
  Astrolabe's is kept in the state dir.

Astrolabe serves `org.freedesktop.FileManager1` (`ShowFolders`, `ShowItems`, `ShowItemProperties`)
only while GIO reports it as the `inode/directory` default, checked when the instance starts; until
then "Show in folder" keeps going to the default file manager. `set-default.sh` warns if GIO
disagrees with `xdg-mime` (a desktop-specific `$XDG_CURRENT_DESKTOP-mimeapps.list` can override).
A running instance takes up (or drops) the role as soon as the default changes.

`unset-default.sh` reverts both: it restores the recorded handler (only if the default is still
Astrolabe), removes Astrolabe's service file and puts back one it displaced. `uninstall.sh` runs it
first, so nothing is left pointing at a removed binary. `install.sh` never changes the default.

## App icon

Ships with **`dev.wopperer.Astrolabe.png`** — a gold astrolabe on a blue squircle,
original artwork generated with Google Gemini's image model and extracted for the icon
(see `dev.wopperer.Astrolabe.png.LICENSE` for provenance and licence). It's a **512 px square master**
with transparent corners; the `.desktop` references the icon *name*
`dev.wopperer.Astrolabe`, and `install.sh` downscales the master into the hicolor size
buckets (`512/256/128/64/48 → hicolor/<size>/apps/`) when ImageMagick is present, or drops
just the 512 px into `hicolor/512x512/apps` otherwise (the icon theme then downscales).

To change it, replace that PNG (square, transparent corners) and re-run `mise run install`.
It was extracted from the source render with ImageMagick — background flood-filled to
transparent, then trimmed and padded to square:

```sh
IN=source.png    # the full-frame render
magick "$IN" -crop 720x720+155+158 +repage -alpha set -fuzz 18% \
  -fill none -draw 'color 0,0 floodfill'     -fill none -draw 'color 719,0 floodfill' \
  -fill none -draw 'color 0,719 floodfill'   -fill none -draw 'color 719,719 floodfill' \
  -trim +repage -background none -gravity center -extent 692x692 \
  -resize 512x512 dev.wopperer.Astrolabe.png
```

For a different icon, any square PNG with transparent corners works. Freely-licensed
sources if you want a drawn glyph instead — prefer a **no-attribution** license:

- **Microsoft Fluent Emoji** — MIT, colorful: <https://github.com/microsoft/fluentui-emoji>
- **Google Noto Emoji** — Apache-2.0, clean/flat: <https://github.com/googlefonts/noto-emoji>
- **openclipart** / **SVG Repo (CC0 section)** — public domain, quality varies:
  <https://openclipart.org> · <https://www.svgrepo.com>
- Attribution-required (credit in About/README): **Twemoji** (CC-BY 4.0),
  **OpenMoji** (CC-BY-SA 4.0 — also share-alike on edits).

## Symbolic mark

The monochrome companion to the colour icon: a line-drawn astrolabe (suspension ring,
limb, an inner rete circle, the alidade, and three cardinal spokes) as a hand-drawn
16-px-grid SVG. Single-colour via `currentColor`, so it renders black on its own (favicon,
README, docs) and **recolours with the theme**. Its stroke weights step thin → thick —
spokes `0.8` · diagonal `0.97` · inner `1.13` · outer `1.3` — for a clear hierarchy.

**Two size-adaptive forms:**

- **`dev.wopperer.Astrolabe-symbolic.svg`** — the full mark, for **≥ 32 px**.
- **`dev.wopperer.Astrolabe-symbolic-small.svg`** — the spokes and diagonal dropped so the
  centre stays legible, for **≤ 24 px**.

`install.sh` puts the small form in `hicolor/{16x16,24x24}/apps/` and the full form in
`hicolor/{32x32,scalable}/apps/`, both named `dev.wopperer.Astrolabe-symbolic.svg`, so the
icon theme serves the legible form for whatever size is requested. Nothing in the app
requests it yet — it's installed for theme completeness and reuse (brand mark, a future
headerbar/systray glyph). Edit the two SVGs to change it; render a preview with
`rsvg-convert -w 128 dev.wopperer.Astrolabe-symbolic.svg -o out.png`.
