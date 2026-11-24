# Backlog — open follow-ups

`README.md` is the current state, `DESIGN.md` the principles, `LOG.md` the dated reasoning.

Open work is **Phase 7 — Files replacement** in the README roadmap: the 2026-11-19 review fixes,
then system integration, clipboard/DnD interop, standard shortcuts, devices & trash, extract,
properties & permissions, progress & cancel, and thumbnails.

Deliberately dropped earlier (recorded in `LOG.md`): the collapsible JSON tree, graph navigation
over symlinks/tags/relations, bookmarks, the slim/transient shell prompt, the 1px split-divider
trim, kinetic-scroll speedup tuning, a dedicated "excellent highlighting" pass, the full-screen-TUI
guard, and the embedded VTE terminal (removed 2026-11-19). Thumbnails, once dropped, are back in
Phase 7.

**Follow-ups noted 2026-11-22**
- The sort order isn't remembered across sessions or shared between windows.
- A script that starts a GUI app in the background (`xdg-open "$1" &`) passes on its output pipe
  and process group: the log shows the run as running until the app quits, and Stop closes the
  app. Files launches scripts detached. Finish the run when the script exits, if it bites.
- The map header counts what it leaves out but doesn't name it; a tooltip could list the
  mounts and unreadable folders. The column header counts a hard-linked file once per name, and
  map cells count a file linked into two of them in both.
- Files menu items left out for now: Move to… / Copy to…, Create Link, Paste as Link, Open in New
  Window, Open With… for a folder.
- Check on Wayland what Broadway couldn't show: dragging the preview column's handle, re-sorting a
  column live (choosing a sort key crashes `gtk4-broadwayd` 4.24.1 in `append_node_ops`, on the
  2026-11-22 build too), the Trash folder's menus, and the icon picker sliding up to stay on screen.
- Rows at display scale 1.5: text and the folder arrow look slightly too high against the icon and
  the highlight. At scale 1 on Broadway the icon, the arrow and the capitals are centred in the
  highlight to within half a pixel. Measure on the real display before changing anything.

**Follow-ups noted 2026-11-20**
- Windows opened from a terminal by a second launch run with the *first* instance's environment
  (console commands, powerline probes); `mise exec` restores per-directory env, but exports made only
  in that terminal don't reach the window. `HANDLES_COMMAND_LINE` + `SEND_ENVIRONMENT` would let
  each window carry its launcher's environment.
- Verify on this machine's dbus-broker that the user FileManager1 service file wins over Nautilus's
  system one (tested on dbus-daemon only).

