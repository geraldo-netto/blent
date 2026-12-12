# shellcheck shell=bash
# Shared probes for smoke tests in disposable CI containers.

smoke_idle_daemon_config() {
    mkdir -p "$1/blent"
    cat > "$1/blent/config.toml" <<'CONFIG'
input_touch = false
input_pen = false
input_pointer = false
check_updates = false
auto_launch_app = false
CONFIG
}

smoke_fake_helper() {
    cat > "$1" <<'HELPER'
#!/bin/sh
touch "$0.called"
exit 97
HELPER
    chmod +x "$1"
}

smoke_helper_unused() {
    [[ ! -e "$1.called" ]]
}

smoke_wait_daemon() {
    local pid=$1 log=$2 attempts=$3 attempt
    for ((attempt=0; attempt<attempts; attempt++)); do
        if ! kill -0 "$pid"; then
            cat "$log"
            return 1
        fi
        if grep -q 'daemon running' "$log"; then
            break
        fi
        sleep 0.1
    done
}

smoke_start_xvfb() {
    local root=$1 display_number
    local -n server_pid=$2
    Xvfb -displayfd 3 -screen 0 1280x1024x24 -nolisten tcp \
        3> "$root/display" > "$root/xvfb.log" 2>&1 &
    server_pid=$!
    for _ in {1..50}; do
        if [[ -s "$root/display" ]]; then break; fi
        if ! kill -0 "$server_pid" 2>/dev/null; then
            cat "$root/xvfb.log"
            return 1
        fi
        sleep 0.1
    done
    [[ -s "$root/display" ]]
    read -r display_number < "$root/display"
    export DISPLAY=:$display_number
}

smoke_windows() {
    xwininfo -root -tree
}

smoke_has_blent_window() {
    grep "$@" '"Blent"'
}

smoke_linked_libraries() {
    local binary loaded
    for binary; do
        loaded=$(ldd "$binary")
        printf '%s\n' "$loaded"
        if grep -q 'not found' <<< "$loaded"; then return 1; fi
    done
}

smoke_evdi_library() {
    local helper=$1 expected=$2 loaded
    loaded=$(ldd "$helper" | awk '/libevdi.so.1 =>/ { sub(/^.*=> /, ""); sub(/ \(0x.*$/, ""); print }')
    [[ $(readlink -f "$loaded") == "$expected" ]]
}

smoke_helper_usage() {
    local helper=$1 report=$2 status=0
    "$helper" > "$report" 2>&1 || status=$?
    [[ $status == 1 ]]
    grep -q 'Usage:' "$report"
}

smoke_documentation() {
    local directory=$1 file
    shift
    for file; do
        test -s "$directory/$file"
    done
}
