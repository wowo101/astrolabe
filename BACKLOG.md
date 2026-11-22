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
- A PDF's preview came up blank (spinner, then the details panel with no page) in the build
  installed from 353856d. The current code didn't reproduce it on Wayland in a debug or an
  optimised build (Downloads, several PDFs), nor on Broadway; logging showed the page laid out at
  75% of the column every time. If it recurs: which PDF, and what was previewed just before.
- The sort order isn't remembered across sessions or shared between windows.
- Files menu items left out for now: Move to… / Copy to…, Create Link, Paste as Link, Open in New
  Window, Open With… for a folder.
- Check on Wayland what Broadway couldn't show: dragging the preview column's handle, re-sorting a
  column live, and the Trash folder's menus.

**Follow-ups noted 2026-11-20**
- Windows opened from a terminal by a second launch run with the *first* instance's environment
  (console commands, powerline probes); `mise exec` restores per-directory env, but exports made only
  in that terminal don't reach the window. `HANDLES_COMMAND_LINE` + `SEND_ENVIRONMENT` would let
  each window carry its launcher's environment.
- Verify on this machine's dbus-broker that the user FileManager1 service file wins over Nautilus's
  system one (tested on dbus-daemon only).

