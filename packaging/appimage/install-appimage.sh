#!/usr/bin/env bash
# Explicit user registration; never remove a system package or activate EVDI.
set -euo pipefail
[[ $# -eq 0 ]] || { echo 'Usage: Blent.AppImage --install-user' >&2; exit 2; }
umask 077
[[ ${HOME:-} = /* ]] || { echo "HOME must be absolute." >&2; exit 2; }

absolute_base() {
    case "$1" in /*) printf '%s' "$1" ;; *) printf '%s' "$2" ;; esac
}
DATA_BASE=$(absolute_base "${XDG_DATA_HOME:-}" "$HOME/.local/share")
CONFIG_BASE=$(absolute_base "${XDG_CONFIG_HOME:-}" "$HOME/.config")
DEST="$DATA_BASE/blent/appimage"
REGISTRATION="$DEST/.registration.in-progress"

configure_application_directory() {
    local entry directory
    entry=$(readlink -f -- "${BASH_SOURCE[0]}") || return
    directory=$(readlink -f -- "${entry%/*}/../../..") || return
    if [[ $(readlink -f -- "${APPDIR:-}" 2>/dev/null || :) != "$directory" ]]; then
        unset APPIMAGE
    fi
    export APPDIR="$directory"
    TOOLS="$APPDIR/usr/share/blent"
}

record_staging() {
    if [[ -d $REGISTRATION ]]; then printf '%s\0' "$1" >> "$REGISTRATION/staging"; fi
}

# This subshell owns staging through renderer failure, interruption and rename.
# -T protects the exact destination even if its type changes after inspection.
publish_file() (
    local destination=$1 mode=$2 temporary
    shift 2
    temporary=$(mktemp "${destination%/*}/.blent.XXXXXXXX") || exit
    trap 'rm -f -- "$temporary"' EXIT
    record_staging "$temporary" || return
    "$@" > "$temporary" && chmod "$mode" "$temporary" &&
        [[ ! -d "$destination" ]] && mv -fT -- "$temporary" "$destination"
)

check_stopped() {
    local state
    state=$("$APPDIR/usr/bin/blent" status)
    case "$state" in
        *'blent is not running'*) ;;
        *) echo 'Stop the running Blent daemon before installing this AppImage.' >&2; exit 1 ;;
    esac
}

# Keep the same lock inode through registration. Children inherit the lock so
# caller loss cannot admit a replacement while an original command still runs.
# T1962: source installs take the same user registration lock.
lock_installation() {
    mkdir -p -- "$DEST" || return
    exec {INSTALL_LOCK_FD}> "$DATA_BASE/blent/.install.lock" || return
    flock -n "$INSTALL_LOCK_FD" || {
        echo 'Another Blent installation owns user registration; retry after it finishes.' >&2
        return 1
    }
}

registration_paths() {
    if [[ $1 = image ]]; then printf '%s\0' "$DEST/Blent.AppImage" "$DEST/blent"; fi
    printf '%s\0' "$DEST/blent-gui" "$DEST/gui-launcher" \
        "$HOME/.local/bin/blent" "$HOME/.local/bin/blent-gui" \
        "$CONFIG_BASE/systemd/user/blent.service" "$CONFIG_BASE/autostart/blent.desktop" \
        "$DATA_BASE/applications/blent.desktop" "$DATA_BASE/icons/hicolor/icon-theme.cache" \
        "$DATA_BASE/icons/hicolor/scalable/apps/blent.svg" "$DATA_BASE/icons/hicolor/scalable/apps/blent-pen.svg"
}

checkpoint_file() {
    local path=$1 backup=$2
    if [[ -L $path || -f $path ]]; then
        cp -a --reflink=auto -- "$path" "$backup"
    elif [[ -e $path ]]; then
        printf 'Invalid AppImage registration destination: %s\n' "$path" >&2
        return 1
    fi
}

checkpoint_registration() {
    local mode=$1 path index=0
    registration_paths "$mode" > "$REGISTRATION/paths" || return
    while IFS= read -r -d '' path; do
        checkpoint_file "$path" "$REGISTRATION/file.$index" || return
        index=$((index + 1))
    done < "$REGISTRATION/paths"
    if [[ $mode = extracted ]]; then
        touch "$REGISTRATION/extracted" || return
        if [[ -e "$DEST/Blent.AppDir" || -L "$DEST/Blent.AppDir" ]]; then
            touch "$REGISTRATION/had-appdir" || return
        fi
    fi
    touch "$REGISTRATION/ready"
}

restore_file() (
    local path=$1 previous=$2 temporary
    if [[ ! -e $previous && ! -L $previous ]]; then
        rm -f -- "$path"
        return
    fi
    temporary=$(mktemp -d "${path%/*}/.blent-restore.XXXXXXXX") || return
    trap 'rm -rf -- "$temporary"' EXIT
    record_staging "$temporary" || return
    cp -a --reflink=auto -- "$previous" "$temporary/file" && mv -fT -- "$temporary/file" "$path"
)

restore_appdir() {
    local previous="$REGISTRATION/original-appdir" installed="$DEST/Blent.AppDir"
    [[ -f "$REGISTRATION/extracted" ]] || return 0
    if [[ -e $previous || -L $previous ]]; then
        rm -rf -- "$installed" && mv -T -- "$previous" "$installed"
    elif [[ ! -f "$REGISTRATION/had-appdir" ]]; then
        rm -rf -- "$installed"
    fi
}

restore_registration() {
    local path index=0 status=0 backup
    [[ -f "$REGISTRATION/paths" ]] || return 1
    while IFS= read -r -d '' path; do
        restore_file "$path" "$REGISTRATION/file.$index" || status=1
        index=$((index + 1))
    done < "$REGISTRATION/paths" || return
    restore_appdir || status=1
    if [[ -f "$REGISTRATION/gui-backup" ]]; then
        IFS= read -r -d '' backup < "$REGISTRATION/gui-backup" && rm -rf -- "$backup" || status=1
    fi
    return "$status"
}

clean_registration_staging() {
    local path staging="$REGISTRATION/staging"
    [[ -f $staging ]] || return 0
    while IFS= read -r -d '' path; do
        rm -rf -- "$path" || return
    done < "$staging" || return
    rm -f -- "$staging"
}

settle_registration() {
    if [[ -f "$REGISTRATION/ready" && ! -f "$REGISTRATION/committed" ]]; then
        if ! clean_registration_staging || ! restore_registration; then
            printf 'AppImage rollback incomplete. Retained recovery files in %s\n' "$REGISTRATION" >&2
            return 1
        fi
    fi
    clean_registration_staging || return
    rm -rf -- "$REGISTRATION"
}

finish_registration() {
    local result=$?
    settle_registration || exit 1
    exit "$result"
}

begin_registration() {
    if [[ -e "$DEST/Blent.AppDir.previous" || -L "$DEST/Blent.AppDir.previous" ]]; then
        echo 'Resolve the previous interrupted AppDir installation first.' >&2
        return 1
    fi
    if [[ -e $REGISTRATION || -L $REGISTRATION ]]; then
        [[ -d $REGISTRATION && ! -L $REGISTRATION ]] || return 1
        settle_registration || return
    fi
    mkdir -- "$REGISTRATION" || return
    trap finish_registration EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM
    checkpoint_registration "$1"
}

install_image() {
    publish_file "$DEST/Blent.AppImage" 755 cat "$APPIMAGE" || return
    LAUNCHER="$DEST/Blent.AppImage"
}

install_extracted() {
    local temporary="$REGISTRATION/.appdir.next" installed="$DEST/Blent.AppDir"
    mkdir -- "$temporary" || return
    cp -a -- "$APPDIR/." "$temporary/" || return
    if [[ -f "$REGISTRATION/had-appdir" ]]; then
        mv -T -- "$installed" "$REGISTRATION/original-appdir" || return
    fi
    mv -T "$temporary" "$installed" || return
    LAUNCHER="$installed/AppRun"
}

write_service() {
    local marker
    marker=$(printf '%s' "$LAUNCHER" | od -An -tx1 | tr -d ' \n') || return
    printf '# BLENT_APPIMAGE_PATH_HEX=%s\n' "$marker" || return
    bash "$TOOLS/write-systemd-service.sh" "$ENTRY" "$TOOLS/blent.service"
}

install_service() {
    mkdir -p -- "$CONFIG_BASE/systemd/user" || return
    publish_file "$CONFIG_BASE/systemd/user/blent.service" 600 write_service
}

install_icons() {
    local theme="$DATA_BASE/icons/hicolor" icon
    mkdir -p -- "$theme/scalable/apps" || return
    for icon in blent.svg blent-pen.svg; do
        publish_file "$theme/scalable/apps/$icon" 644 cat "$APPDIR/usr/share/icons/hicolor/scalable/apps/$icon" || return
    done
    # A running desktop watches the theme root. Indexed GTK themes also need
    # their cache rebuilt when icons are added to an existing subdirectory.
    touch -- "$theme" || return
    if command -v gtk-update-icon-cache >/dev/null; then
        gtk-update-icon-cache -q -f -t "$theme" || return
    fi
}

install_desktop() {
    mkdir -p -- "$DATA_BASE/applications" "$HOME/.local/bin" || return
    install_icons || return
    publish_file "$DATA_BASE/applications/blent.desktop" 600 bash "$TOOLS/write-desktop-entry.sh" "$ENTRY" "$TOOLS/blent.desktop" --gui || return
    ln -sfnT -- "$ENTRY" "$HOME/.local/bin/blent" || return
    install_gui_entry
}

backup_gui_entry() {
    local entry=$1
    [[ -e "$entry" || -L "$entry" ]] || return 0
    mkdir -- "$REGISTRATION/legacy-gui" || return
    mv -T -- "$entry" "$REGISTRATION/legacy-gui/blent-gui"
}

link_gui_entry() {
    local entry="$HOME/.local/bin/blent-gui"
    if [[ -L "$entry" ]] && [[ $(readlink -- "$entry") = "$DEST/blent-gui" ]]; then return 0; fi
    backup_gui_entry "$entry" || return
    ln -sT -- "$DEST/blent-gui" "$entry"
}

keep_gui_backup() {
    [[ -d "$REGISTRATION/legacy-gui" ]] || return 0
    local backup
    backup=$(mktemp -d "$DEST/gui-backup.XXXXXXXX") || return
    printf '%s\0' "$backup" > "$REGISTRATION/gui-backup" || { rmdir -- "$backup"; return 1; }
    mv -T -- "$REGISTRATION/legacy-gui" "$backup"
}

write_gui_entry() {
    cat <<'GUI_SCRIPT'
#!/bin/sh
# BLENT_APPIMAGE_GUI_WRAPPER=1
set -eu
launcher=$(readlink -f -- "$0")
exec "${launcher%/*}/gui-launcher" --gui "$@"
GUI_SCRIPT
}

install_gui_entry() {
    # A sibling link avoids embedding user paths in executable shell text.
    ln -sfnT -- "$ENTRY" "$DEST/gui-launcher" || return
    publish_file "$DEST/blent-gui" 755 write_gui_entry || return
    link_gui_entry
}

write_entry() {
    cat <<'ENTRY_SCRIPT'
#!/bin/sh
set -eu
launcher=$(readlink -f -- "$0")
export APPIMAGE_EXTRACT_AND_RUN=1
exec "${launcher%/*}/Blent.AppImage" "$@"
ENTRY_SCRIPT
}

install_entry() {
    ENTRY=$LAUNCHER
    [[ $LAUNCHER = "$DEST/Blent.AppImage" ]] || return 0
    publish_file "$DEST/blent" 755 write_entry || return
    ENTRY="$DEST/blent"
}

update_autostart() {
    local entry="$CONFIG_BASE/autostart/blent.desktop"
    if systemctl --user is-enabled blent.service >/dev/null 2>&1; then
        mkdir -p -- "$CONFIG_BASE/autostart" || return
        publish_file "$entry" 600 cat "$TOOLS/blent-service-autostart.desktop"
    else
        [[ -f "$entry" ]] || return 0
        publish_file "$entry" 600 bash "$TOOLS/write-desktop-entry.sh" "$ENTRY" "$entry" start
    fi
}

check_destination() {
    local destination
    destination=$(realpath -m -- "$DEST")
    case "$destination/" in
        "$APPDIR/"*) echo 'Installation destination must be outside the source AppDir.' >&2; return 1 ;;
    esac
}

configure_application_directory
check_stopped
check_destination
lock_installation
# State may have changed between the first check and acquiring the destination.
check_stopped
if [[ -n ${APPIMAGE:-} && -f $APPIMAGE ]]; then
    begin_registration image
    install_image
else
    begin_registration extracted
    install_extracted
fi
install_entry
install_service
install_desktop
update_autostart
keep_gui_backup
touch "$REGISTRATION/committed"
systemctl --user daemon-reload 2>/dev/null || true
printf 'Installed at %s\nAutostart preference is unchanged; enable it in Blent settings.\n' "$LAUNCHER"
