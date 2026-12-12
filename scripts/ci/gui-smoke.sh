#!/usr/bin/env bash
# T314: dlopen dependencies are invisible to ldd; exercise the installed GUI.
# Called only inside native-package CI containers, using their own Xvfb.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR
source "$(dirname -- "${BASH_SOURCE[0]}")/smoke-lib.sh"
[[ -f /.dockerenv ]]
GUI_SMOKE_ROOT=$(mktemp -d)
GUI_PID=
XVFB_PID=
cleanup() {
    if [[ -n "$GUI_PID" ]]; then
        kill "$GUI_PID" 2>/dev/null || true
        wait "$GUI_PID" 2>/dev/null || true
    fi
    if [[ -n "$XVFB_PID" ]]; then
        kill "$XVFB_PID" 2>/dev/null || true
        wait "$XVFB_PID" 2>/dev/null || true
    fi
    rm -rf "$GUI_SMOKE_ROOT"
}
trap cleanup EXIT
mkdir -p "$GUI_SMOKE_ROOT/config/blent"
printf 'check_updates = false\n' > "$GUI_SMOKE_ROOT/config/blent/config.toml"
export XDG_CONFIG_HOME="$GUI_SMOKE_ROOT/config"
export WINIT_UNIX_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
smoke_start_xvfb "$GUI_SMOKE_ROOT" XVFB_PID
blent-gui > "$GUI_SMOKE_ROOT/gui.log" 2>&1 &
GUI_PID=$!
sleep 3
cat "$GUI_SMOKE_ROOT/gui.log"
kill -0 "$GUI_PID"
smoke_windows > "$GUI_SMOKE_ROOT/windows"
cat "$GUI_SMOKE_ROOT/windows"
smoke_has_blent_window -q < "$GUI_SMOKE_ROOT/windows"
if grep -q 'panicked' "$GUI_SMOKE_ROOT/gui.log"; then exit 1; fi
