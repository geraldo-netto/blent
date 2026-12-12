#!/usr/bin/env bash
# T236: real idle daemon lifecycle with no systemd, display devices or user bus.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR
source "$(dirname -- "${BASH_SOURCE[0]}")/smoke-lib.sh"
[[ -f /.dockerenv && $(cat /proc/1/comm) != systemd ]]
unset DBUS_SESSION_BUS_ADDRESS
SMOKE_ROOT=$(mktemp -d)
export XDG_CONFIG_HOME="$SMOKE_ROOT/config"
smoke_idle_daemon_config "$XDG_CONFIG_HOME"
smoke_fake_helper "$SMOKE_ROOT/helper"
blent --encoder libx264 --helper "$SMOKE_ROOT/helper" > "$SMOKE_ROOT/daemon.log" 2>&1 &
DAEMON_PID=$!
trap 'kill "$DAEMON_PID" 2>/dev/null || true; wait "$DAEMON_PID" 2>/dev/null || true; rm -rf "$SMOKE_ROOT"' EXIT
smoke_wait_daemon "$DAEMON_PID" "$SMOKE_ROOT/daemon.log" 50
blent status | grep -F "running (PID: $DAEMON_PID)"
blent stop
wait "$DAEMON_PID"
smoke_helper_unused "$SMOKE_ROOT/helper"
