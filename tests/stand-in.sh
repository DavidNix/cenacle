#!/bin/sh
# Isolated PATH contains only the four copies of this file.
set -eu
id=${0##*/}
test "$CENACLE_CHILD" = 1
printf '%s\n' "$@" > "$HOME/$id.args"
pwd > "$HOME/$id.cwd"
/bin/cat > "$HOME/$id.stdin"
if test "$id" = opencode && test -f opencode.json; then
    /bin/cat opencode.json > "$HOME/opencode.policy"
fi
if test -f "$HOME/attempt-write"; then echo "attempted change" > PLAN.md; fi
case "$*" in
    *"--model "orphan*|*"--model "hanging*)
        trap '' TERM
        /bin/sleep 12 &
        echo "$!" > "$HOME/$id.helper"
        case "$*" in *orphan*) printf finished; exit 0 ;; esac
        wait ;;
    *"--model "offline*) echo 'model unavailable' >&2; exit 17 ;;
    *"--model "empty*) exit 0 ;;
    *"--model "denied*)
        echo "warning: headless command requires approval" >&2
        echo "Antigravity denied Bash" >&2
        echo '{"event":"init","conversation_id":"agy-111"}'
        echo '{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","display_name":"Bash"}]}}'
        exit 0 ;;
    *"--model "partial*)
        echo '{"event":"result","result":{"status":"SUCCESS","response":"Looks good","denied_actions":[{"action":"read_file"},{"action":"command","display_name":"Bash"}]}}'
        exit 0 ;;
    *"--model "blank*)
        echo '{"event":"init","conversation_id":"agy-111"}'
        echo '{"event":"result","result":{"status":"SUCCESS","response":""}}'
        exit 0 ;;
    *"--model "no-result*)
        echo '{"event":"init","conversation_id":"agy-111"}'
        exit 0 ;;
    *"--model "timeout*)
        echo '{"event":"result","result":{"status":"TIMED_OUT","response":""}}'
        echo 'request deadline exceeded' >&2
        echo 'closing session' >&2
        exit 124 ;;
    *"--model "deadline*)
        echo '{"event":"init","conversation_id":""}'
        echo '{"event":"result","result":{"status":"ERROR","error":{"message":"print timeout exceeded"}}}'
        exit 1 ;;
    *"--model "waiting*)
        echo '{"event":"result","result":{"status":"WAITING","response":""}}'
        exit 0 ;;
    *"--model "badexit*)
        echo '{"event":"init","conversation_id":"agy-111"}'
        echo '{"event":"result","result":{"status":"SUCCESS","response":"private partial output"}}'
        echo 'upstream error' >&2
        exit 17 ;;
    *"--model "noisy*)
        printf '%05000d\n' 0 >&2
        /bin/cat "$HOME/$id.stdin" >&2
        echo 'Authorization: Bearer do-not-print-this' >&2
        echo 'Retry after signing in' >&2
        printf '%s\n' '{"event":"result","result":{"status":"ERROR","error":"authentication expired\nAuthorization: Bearer do-not-print-this","response":"private partial output"}}'
        exit 1 ;;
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
case "$id $*" in
    "agy "*)
        echo '{"event":"init","conversation_id":"agy-111"}'
        echo '{"event":"step_update","step_update":{"text_delta":"ignore"}}'
        echo '{"event":"result","result":{"status":"SUCCESS","response":"agy reply","conversation_id":"agy-111"}}' ;;
    "claude "*--output-format*)
        echo '{"type":"result","is_error":false,"result":"claude reply","session_id":"claude-111"}' ;;
    "codex "*--json*)
        echo '{"type":"thread.started","thread_id":"codex-111"}'
        echo '{"type":"item.completed","item":{"type":"reasoning","text":"ignore"}}'
        echo '{"type":"item.completed","item":{"type":"agent_message","text":"codex reply"}}'
        echo '{"type":"turn.completed","usage":{"input_tokens":123}}' ;;
    "opencode "*--format*)
        echo '{"type":"step_start","sessionID":"opencode-111"}'
        echo '{"type":"text","sessionID":"opencode-111","part":{"text":"opencode reply"}}'
        echo '{"type":"step_finish","sessionID":"opencode-111"}' ;;
    *) printf '%s reply' "$id" ;;
esac
