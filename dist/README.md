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
shell `PATH`). It also makes Astrolabe offerable as a folder handler
(`MimeType=inode/directory`). With `$PREFIX/bin` on your `PATH`, launching `astrolabe [DIR]` from a
terminal works too.

## App icon

Ships with **`dev.wopperer.Astrolabe.png`** — a gold astrolabe on a blue squircle,
original artwork generated with Google Gemini's image model and extracted for the icon
(see `dev.wopperer.Astrolabe.png.LICENSE` for provenance). It's a **512 px square master**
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
