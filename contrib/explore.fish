# `explore [DIR]` — open Space Explorer in a directory (default: the current one),
# detached from the shell so the terminal stays free.
#
# The target opens *selected in its filesystem context*: the browser root stays
# `/` and the directory is navigated to (highlighted in its parent column), not
# shown as a standalone root.
#
# Install:
#   1. `mise run install` — puts `space-explorer` in ~/.local/bin (ensure that's on
#      your PATH) plus a desktop launcher; see dist/README.md.
#   2. Make this function available to fish, e.g.
#        ln -s (pwd)/contrib/explore.fish ~/.config/fish/functions/explore.fish
#      (or stow it from your dotfiles).
function explore --description 'Open Space Explorer in a directory'
    set -l target .
    if test (count $argv) -gt 0
        set target $argv[1]
    end
    command space-explorer $target &
    disown
end
