#!/usr/bin/env bash
# T308: two actual extraction runtimes; retiring the GUI must preserve the daemon.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR
source "$(dirname -- "${BASH_SOURCE[0]}")/smoke-lib.sh"
[[ -f /.dockerenv ]]
IMAGE=$(readlink -f -- "$1")
ROOT=$(mktemp -d)
DAEMON='' GUI='' SERVER=''
cleanup() {
    "$IMAGE" --appimage-extract-and-run stop >/dev/null 2>&1 || true
    for pid in "$GUI" "$DAEMON" "$SERVER"; do
        [[ -z $pid ]] || kill "$pid" 2>/dev/null || true
        [[ -z $pid ]] || wait "$pid" 2>/dev/null || true
    done
    rm -rf "$ROOT"
}
trap cleanup EXIT
export XDG_CONFIG_HOME="$ROOT/config" LIBGL_ALWAYS_SOFTWARE=1 WINIT_UNIX_BACKEND=x11
unset DBUS_SESSION_BUS_ADDRESS WAYLAND_DISPLAY
smoke_idle_daemon_config "$XDG_CONFIG_HOME"
smoke_fake_helper "$ROOT/helper"
"$IMAGE" --appimage-extract-and-run --daemon --encoder libx264 --helper "$ROOT/helper" > "$ROOT/daemon.log" 2>&1 &
DAEMON=$!
smoke_wait_daemon "$DAEMON" "$ROOT/daemon.log" 100
grep -q 'daemon running' "$ROOT/daemon.log"
smoke_start_xvfb "$ROOT" SERVER
"$IMAGE" --appimage-extract-and-run --gui > "$ROOT/gui.log" 2>&1 &
GUI=$!
for _ in {1..100}; do
    kill -0 "$GUI"
    if smoke_windows | smoke_has_blent_window -q; then break; fi
    sleep 0.1
done
smoke_windows | smoke_has_blent_window
kill "$GUI"
wait "$GUI" || true
GUI=
kill -0 "$DAEMON"
"$IMAGE" --appimage-extract-and-run status | grep 'running (PID:'
"$IMAGE" --appimage-extract-and-run stop
wait "$DAEMON"
DAEMON=
smoke_helper_unused "$ROOT/helper"
