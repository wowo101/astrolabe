# Backlog

Known gaps and open follow-ups. [`FEATURES.md`](./FEATURES.md) describes what Astrolabe does now,
[`DESIGN.md`](./DESIGN.md) why, and [`LOG.md`](./LOG.md) how it got there.

## Open

- The sort order isn't remembered across sessions or shared between windows.
- A script that starts a GUI app in the background (`xdg-open "$1" &`) passes on its output pipe
  and process group: the log shows the run as running until the app quits, and Stop closes the
  app. GNOME Files launches scripts detached. The run could finish when the script exits.
- The map header counts what it leaves out but doesn't name it; a tooltip could list the mounts
  and unreadable folders. The column header counts a hard-linked file once per name, and map
  cells count a file linked into two of them in both.
- GNOME Files menu items not offered: Move to… / Copy to…, Create Link, Paste as Link, Open in New
  Window, Open With… for a folder.
- Windows opened by a second launch from a terminal run with the *first* instance's environment
  (console commands, path-bar probes). `mise exec` restores per-folder environment, but exports
  made only in that terminal don't reach the window. `HANDLES_COMMAND_LINE` with
  `SEND_ENVIRONMENT` would let each window carry its launcher's environment.
- Keyboard range selection (Shift+`j`/`k`) isn't wired up; Shift-click works.
- Per-command flag completion in the console (for example through `carapace` when installed).

## Unverified

The automated tests run on GTK's Broadway backend, which can't show everything:

- dragging the preview column's handle, re-sorting a column live (choosing a sort key crashes
  `gtk4-broadwayd` 4.24.1), the Trash folder's menus, and the icon picker sliding up to stay on
  screen, which need a check by hand on Wayland;
- that the user `FileManager1` service file wins over Nautilus's system one under dbus-broker
  (tested with dbus-daemon).

## Out of scope

Considered and left out, with the reasoning in `LOG.md`: an embedded terminal, a collapsible JSON
tree, graph navigation over symlinks, tags and relations, bookmarks beyond favourites, a
full-screen-TUI guard for the console, and "share via".
