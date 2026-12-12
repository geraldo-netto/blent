# Shared by the source and AppImage user installers.
xdg_base() {
    case "$1" in
        /*) printf '%s' "$1" ;;
        *) printf '%s' "$2" ;;
    esac
}

# T1962: hold the same inode through child exit, including caller loss.
lock_registration() {
    mkdir -p -- "$DATA_BASE/blent" || return
    exec {REGISTRATION_LOCK_FD}> "$DATA_BASE/blent/.install.lock" || return
    flock -n "$REGISTRATION_LOCK_FD" || {
        echo 'Another Blent installation owns user registration; retry after it finishes.' >&2
        return 1
    }
}

# The subshell owns the temporary file. The AppImage also journals its name
# for recovery after interruption. Never rename into a directory or its link.
publish_file() (
    local destination=$1 mode=$2 temporary
    shift 2
    temporary=$(mktemp "${destination%/*}/.blent.XXXXXXXX") || return
    trap 'rm -f -- "$temporary"' EXIT
    "$registration_staging" "$temporary" || return
    "$@" > "$temporary" && chmod "$mode" "$temporary" &&
        [[ ! -d "$destination" ]] && mv -fT -- "$temporary" "$destination"
)

register_service() {
    mkdir -p -- "$CONFIG_BASE/systemd/user" || return
    publish_file "$CONFIG_BASE/systemd/user/blent.service" 600 "$@"
}

install_autostart_entry() {
    mkdir -p -- "$CONFIG_BASE/autostart" || return
    publish_file "$CONFIG_BASE/autostart/blent.desktop" 600 "$@"
}

retarget_direct_autostart() {
    local tools=$1 binary=$2 policy=$3 service entry="$CONFIG_BASE/autostart/blent.desktop"
    [[ -f $entry ]] || return 0
    if [[ $policy = preserve-service ]]; then
        service=$(grep '^Exec=' "$tools/blent-service-autostart.desktop") || return
        grep -qxF -- "$service" "$entry" && return 0
    fi
    install_autostart_entry bash "$tools/write-desktop-entry.sh" "$binary" "$entry" start
}

register_autostart() {
    if systemctl --user is-enabled blent.service >/dev/null 2>&1; then
        install_autostart_entry cat "$1/blent-service-autostart.desktop"
    else
        retarget_direct_autostart "$@"
    fi
}

register_icons() {
    local source=$1 directory="$DATA_BASE/icons/hicolor/scalable/apps" icon
    mkdir -p -- "$directory" || return
    for icon in blent.svg blent-pen.svg; do
        publish_file "$directory/$icon" 644 cat "$source/$icon" || return
    done
}
