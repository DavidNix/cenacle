#!/bin/sh
# Isolated PATH contains only the four copies of this file.
set -eu
id=${0##*/}
test "$CENACLE_CHILD" = 1
printf '%s\n' "$@" > "$HOME/$id.args"
pwd > "$HOME/$id.cwd"
/bin/cat > "$HOME/$id.stdin"
case "$*" in
    *"--model "offline*) echo 'model unavailable' >&2; exit 17 ;;
    *"--model "empty*) exit 0 ;;
    *"--model "corrupt*) echo 'bad data'; exit 0 ;;
    *"--model "busy*) /bin/cat "$HOME/$id.stdin" >&2 ;;
    *"--model "barrier*)
        # Sequential launches would leave the first reviewer stuck here.
        tries=0
        until test -f "$HOME/claude.stdin" && test -f "$HOME/codex.stdin"; do
            tries=$((tries+1))
            test "$tries" -lt 150 || exit 2
            /bin/sleep 0.05
        done ;;
esac
echo "internal progress" >&2
printf '%s reply' "$id"
