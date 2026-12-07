#!/usr/bin/env bash
# Blent installer — works from a source checkout or a release tarball.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(dirname "$SCRIPT_DIR")"
BIN_DIR="${HOME}/.local/bin"

# Match the configuration adapter: unset, empty or relative XDG values use
# HOME defaults. A relative value must not install files into the checkout.
xdg_base() {
    case "$1" in
        /*) printf '%s' "$1" ;;
        *) printf '%s' "$2" ;;
    esac
}
DATA_BASE=$(xdg_base "${XDG_DATA_HOME:-}" "$HOME/.local/share")
CONFIG_BASE=$(xdg_base "${XDG_CONFIG_HOME:-}" "$HOME/.config")
APP_DIR="$DATA_BASE/applications"

GREEN='\033[0;32m'; YELLOW='\033[1;33m'; RED='\033[0;31m'; NC='\033[0m'
info()  { echo -e "${GREEN}[INFO]${NC} $1"; }
warn()  { echo -e "${YELLOW}[WARN]${NC} $1"; }
error() { echo -e "${RED}[ERROR]${NC} $1"; }

is_prebuilt() { [ -f "$PROJECT_DIR/bin/blent" ]; }

has_evdi_library() {
    # Source linking needs the unversioned development link. A prebuilt helper
    # instead needs its runtime SONAME, supplied by a bundle or the system.
    local name=libevdi.so directory
    if is_prebuilt; then
        name=libevdi.so.1
        [ -f "$PROJECT_DIR/bin/$name" ] && return 0
    fi
    for directory in /usr/local/lib /usr/local/lib64 /usr/local/lib/* \
                     /usr/lib /usr/lib64 /usr/lib/* /lib /lib64 /lib/*; do
        [ -f "$directory/$name" ] && return 0
    done
    return 1
}

install_debian_evdi_library() {
    has_evdi_library && return 0
    local package=libevdi-dev
    if is_prebuilt; then package=libevdi1; fi
    sudo apt-get install -y "$package" || \
        warn "$package did not install — supply libevdi separately (see docs/development.md)"
}

install_debian_deps() {
    local gui_deps=(libusb-1.0-0 libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon-x11-0)
    sudo apt-get update
    # Independent transactions: missing libevdi or a failed DKMS build must
    # not prevent runtime tools from installing, including in prebuilt bundles.
    sudo apt-get install -y ffmpeg adb "${gui_deps[@]}" || \
    sudo apt-get install -y ffmpeg android-tools-adb "${gui_deps[@]}" || \
        warn "Check the package names for your release"
    if ! is_prebuilt; then
        sudo apt-get install -y build-essential pkg-config libdrm-dev libusb-1.0-0-dev \
            libpipewire-0.3-dev libspa-0.2-dev libclang-dev libxkbcommon-dev libwayland-dev \
            libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libssl-dev || \
            warn "Source development packages could not be installed; checking installed dependencies before build"
    fi
    install_debian_evdi_library
    sudo apt-get install -y evdi-dkms || \
        warn "evdi-dkms did not install — you may need linux-headers-$(uname -r)"
}

install_arch_deps() {
    sudo pacman -S --needed --noconfirm ffmpeg android-tools libusb libx11 libxcursor libxi libxkbcommon-x11
    # evdi is not in the official repositories on Arch — it only
    # exists in the AUR, so asking pacman for it can never succeed.
    if pacman -Qq evdi-dkms >/dev/null 2>&1 || pacman -Qq evdi >/dev/null 2>&1; then
        info "evdi already installed"
    elif command -v yay >/dev/null 2>&1; then
        yay -S --needed --noconfirm evdi-dkms
    elif command -v paru >/dev/null 2>&1; then
        paru -S --needed --noconfirm evdi-dkms
    else
        warn "evdi lives in the AUR. Install it with an AUR helper, e.g."
        warn "    yay -S evdi-dkms"
        warn "then run this script again."
    fi
}

install_distro_deps() {
    # Match whole supported ID/ID_LIKE tokens.
    case " $1 " in
        *' debian '*|*' ubuntu '*) install_debian_deps ;;
        *' arch '*|*' manjaro '*|*' endeavouros '*|*' cachyos '*) install_arch_deps ;;
        *) warn "Unknown distro. Install manually: ffmpeg, adb (android-tools), libusb-1.0, evdi + libevdi, and GUI libraries: X11, X11-xcb, Xcursor, Xi, xkbcommon-x11" ;;
    esac
}

install_deps() {
    . /etc/os-release 2>/dev/null || true
    local id="${ID:-unknown}"
    local like="${ID_LIKE:-}"

    install_distro_deps "$id $like"
}

has_libclang() {
    local library
    local -a candidates
    if [[ -n ${LIBCLANG_PATH:-} ]]; then
        candidates=("$LIBCLANG_PATH" "$LIBCLANG_PATH"/libclang.so* "$LIBCLANG_PATH"/libclang-*.so*)
    else
        candidates=(/usr/lib/libclang.so* /usr/local/lib/libclang.so* /usr/lib/llvm-*/lib/libclang.so* /usr/lib/*/libclang-*.so*)
    fi
    for library in "${candidates[@]}"; do
        [[ -f $library ]] && return 0
    done
    return 1
}

check_source_deps() {
    local missing=0
    pkg-config --exists libusb-1.0 libpipewire-0.3 libspa-0.2 libdrm || {
        warn "USB, PipeWire, SPA or DRM development packages are missing"
        missing=1
    }
    has_libclang || { warn "libclang is missing; install its development package"; missing=1; }
    return "$missing"
}

# Say what is missing before the build fails on it in a less obvious way.
check_deps() {
    local missing=0
    command -v ffmpeg >/dev/null 2>&1 || { warn "ffmpeg not found"; missing=1; }
    command -v adb    >/dev/null 2>&1 || { warn "adb not found"; missing=1; }
    has_evdi_library || \
        { warn "libevdi not found for the selected source/runtime route (see docs/development.md)"; missing=1; }
    if ! is_prebuilt; then check_source_deps || return 1; fi
    [ "$missing" = 0 ] && info "Dependencies look complete"
    return 0
}

# ~/.local/bin is only added to PATH at login on most distributions, and only
# if it already exists. Installing into a directory we just created therefore
# gives "blent: command not found" straight after a successful install.
check_path() {
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) return 0 ;;
    esac
    warn "$BIN_DIR is not in your PATH. Add it with:"
    warn "    echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.bashrc"
    warn "or log out and back in — most shells pick it up once the directory exists."
}

build_if_needed() {
    # Release tarballs ship prebuilt binaries next to this script's parent
    if is_prebuilt; then
        return
    fi
    # Cargo tracks source/dependency changes; make also rebuilds the helper.
    # A daemon binary alone says nothing about the other outputs or freshness.
    info "Building from source (needs rust + gcc)..."
    make -C "$PROJECT_DIR" build
}

stage_install_binaries() {
    local src_bin="$1" staged="$2" helper="$1/evdi_helper" name
    # T1928: every build route produces the whole set. A missing program fails
    # before publication, so launchers never refer to an absent or older GUI.
    for name in blent blent-gui blent-audio blent-usb-broker blent-usb-io; do
        cp "$src_bin/$name" "$staged/$name" || return
    done
    if [ ! -f "$helper" ]; then
        helper="$PROJECT_DIR/host/evdi/evdi_helper"
    fi
    cp "$helper" "$staged/evdi_helper" || return
    # Only program files are staged so far.
    chmod +x "$staged/"* || return
    if [ -f "$src_bin/libevdi.so.1.15.0" ]; then
        cp -P "$src_bin"/libevdi.so.1* "$staged/" || return
    fi
}

backup_install_set() {
    local source destination
    for source in "$staged/"*; do
        destination="$BIN_DIR/${source##*/}"
        if [[ -L "$destination" || -f "$destination" ]]; then
            ln -PT -- "$destination" "$previous/${source##*/}" || return
        elif [[ -e "$destination" ]]; then
            error "Invalid binary destination: $destination"
            return 1
        fi
    done
}

retire_bundled_evdi() {
    local soname=libevdi.so.1 payload=libevdi.so.1.15.0
    is_prebuilt && return 0
    [[ -e "$staged/$soname" ]] && return 0
    # Retire only the exact link and regular file layout installed by the bundle.
    [[ -L "$BIN_DIR/$soname" && $(readlink -- "$BIN_DIR/$soname") == "$payload" ]] || return 0
    [[ -f "$BIN_DIR/$payload" && ! -L "$BIN_DIR/$payload" ]] || return 0
    mkdir -- "$transaction/retired" || return
    mv -T -- "$BIN_DIR/$soname" "$transaction/retired/$soname" || return
    mv -T -- "$BIN_DIR/$payload" "$transaction/retired/$payload"
}

restore_retired_evdi() {
    local path failed=0
    for path in "$transaction/retired/"*; do
        [[ -L $path || -f $path ]] || continue
        mv -T -- "$path" "$BIN_DIR/${path##*/}" || failed=1
    done
    return "$failed"
}

rollback_install_set() {
    local name failed=0
    for name in "${published[@]}"; do
        # A failed rename leaves the staged entry in place.
        if [[ -e "$staged/$name" || -L "$staged/$name" ]]; then continue; fi
        if [[ -e "$previous/$name" || -L "$previous/$name" ]]; then
            mv -fT -- "$previous/$name" "$BIN_DIR/$name" || failed=1
        else
            rm -f -- "$BIN_DIR/$name" || failed=1
        fi
    done
    restore_retired_evdi || failed=1
    return "$failed"
}

finish_install_set() {
    if [[ $committed = yes ]] || rollback_install_set; then
        rm -rf -- "$transaction"
    else
        error "Binary rollback incomplete. Recover the previous files in $transaction before retrying."
        return 1
    fi
}

publish_install_set() {
    local source name
    for source in "$staged/"*; do
        name=${source##*/}
        published+=("$name")
        mv -fT -- "$source" "$BIN_DIR/$name" || return
    done
    committed=yes
}

install_binaries() (
    local src_bin="$PROJECT_DIR/target/release" committed=no
    local transaction="$BIN_DIR/.blent-install.in-progress"
    local staged="$transaction/next" previous="$transaction/previous"
    local published=()
    if is_prebuilt; then src_bin="$PROJECT_DIR/bin"; fi
    # A stable transaction directory excludes concurrent installers. Keep its
    # backups if rollback cannot settle. Each rename preserves live inodes.
    if ! mkdir -- "$transaction"; then
        error "Another install or unresolved rollback owns $transaction"
        return 1
    fi
    trap finish_install_set EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    mkdir -- "$staged" "$previous" || return
    stage_install_binaries "$src_bin" "$staged" || return
    backup_install_set || return
    retire_bundled_evdi || return
    publish_install_set || return
    info "Binaries installed to $BIN_DIR"
)

install_desktop_entry() {
    # Absolute path: the app menu does not necessarily have ~/.local/bin on
    # its PATH, so a bare "blent-gui" can be a menu entry that does nothing.
    local staged
    staged=$(mktemp "$APP_DIR/.blent-desktop.XXXXXXXX") || return
    if bash "$SCRIPT_DIR/write-desktop-entry.sh" "$BIN_DIR/blent-gui" "$SCRIPT_DIR/blent.desktop" > "$staged" \
        && mv -fT -- "$staged" "$APP_DIR/blent.desktop"; then
        info "Desktop entry installed (Blent in the app menu)"
        return 0
    fi
    rm -f -- "$staged"
    return 1
}

install_icons() {
    # The menu entry and the tray look the icon up by name in the hicolor
    # theme; without this they fall back to a generic or blank picture.
    local ICON_DIR="$DATA_BASE/icons/hicolor/scalable/apps"
    if [ -f "$PROJECT_DIR/packaging/icons/blent.svg" ]; then
        mkdir -p "$ICON_DIR"
        cp "$PROJECT_DIR/packaging/icons/blent.svg" "$PROJECT_DIR/packaging/icons/blent-pen.svg" "$ICON_DIR/"
        # KDE keys its icon cache on the theme directory's mtime.
        touch "${ICON_DIR%/scalable/apps}" 2>/dev/null || true
        command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "${ICON_DIR%/scalable/apps}" 2>/dev/null || true
        command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 >/dev/null 2>&1 || true
    fi
}

write_user_service() {
    bash "$SCRIPT_DIR/write-systemd-service.sh" "$BIN_DIR/blent" "$SCRIPT_DIR/blent.service" "$BIN_DIR/evdi_helper"
}

write_installed_user_service() {
    mkdir -p "$CONFIG_BASE/systemd/user" || return
    local staged
    staged=$(mktemp "$CONFIG_BASE/systemd/user/.blent.XXXXXXXX") || return
    if write_user_service > "$staged" && [ ! -d "$CONFIG_BASE/systemd/user/blent.service" ] && mv -fT "$staged" "$CONFIG_BASE/systemd/user/blent.service"; then
        :
    else
        rm -f "$staged"
        return 1
    fi
}

install_autostart_entry() {
    local directory="$CONFIG_BASE/autostart" staged
    mkdir -p "$directory" || return
    staged=$(mktemp "$directory/.blent.XXXXXXXX") || return
    if "$@" > "$staged" && [ ! -d "$directory/blent.desktop" ] && mv -fT "$staged" "$directory/blent.desktop"; then
        return 0
    fi
    rm -f "$staged"
    return 1
}

install_desktop_autostart() {
    if systemctl --user is-enabled --quiet blent.service 2>/dev/null; then
        error "The user service is enabled but its manager is unreachable; restore the user manager before changing autostart"
        return 1
    fi
    install_autostart_entry bash "$SCRIPT_DIR/write-desktop-entry.sh" "$BIN_DIR/blent" "$SCRIPT_DIR/blent-autostart.desktop" start
}

retarget_direct_autostart() {
    # T1942: a direct entry names the daemon path. Keep the preference and the
    # entry's other keys, but start the program from this installation.
    local entry="$CONFIG_BASE/autostart/blent.desktop" service
    [ -f "$entry" ] || return 0
    service=$(grep '^Exec=' "$SCRIPT_DIR/blent-service-autostart.desktop") || return
    grep -qxF -- "$service" "$entry" && return 0
    install_autostart_entry bash "$SCRIPT_DIR/write-desktop-entry.sh" "$BIN_DIR/blent" "$entry" start
}

configure_managed_autostart() {
    if [ "${1:-enable}" = enable ]; then
        systemctl --user enable blent.service || return
    fi
    # Repair existing enabled installations even when preserving the preference.
    if systemctl --user is-enabled --quiet blent.service 2>/dev/null; then
        install_autostart_entry cat "$SCRIPT_DIR/blent-service-autostart.desktop" || return
    else
        retarget_direct_autostart || return
    fi
    info "User service installed; desktop login follows the autostart preference. Start now with: systemctl --user start blent"
}

install_user_service() {
    write_installed_user_service || return
    # A successful reload proves a usable user manager. No process is started
    # here: module/uinput setup still follows in a full installation.
    if systemctl --user daemon-reload 2>/dev/null; then
        configure_managed_autostart "${1:-enable}" || return
    elif [ "${1:-enable}" = enable ]; then
        install_desktop_autostart || return
        info "Desktop autostart enabled (no systemd user manager); start now with: blent start"
    else
        retarget_direct_autostart || return
        info "No systemd user manager; desktop autostart preference unchanged. Enable it in Blent settings."
    fi
}

# T1962: one owner for the shared menu, icon, service and login registration.
# The AppImage installer takes the same lock; children inherit it until exit.
lock_registration() {
    mkdir -p "$DATA_BASE/blent" || return
    exec {REGISTRATION_LOCK_FD}> "$DATA_BASE/blent/.install.lock" || return
    flock -n "$REGISTRATION_LOCK_FD" || {
        error "Another Blent installation owns user registration; retry after it finishes."
        return 1
    }
}

install_files() {
    lock_registration || return
    mkdir -p "$BIN_DIR" "$APP_DIR"
    install_binaries
    install_desktop_entry
    install_icons
    install_user_service "${1:-enable}"
}

system_setup() {
    info "System setup (needs sudo): EVDI module and input permissions"
    sudo bash "$SCRIPT_DIR/setup-system.sh" "$PROJECT_DIR/packaging"
}

main() {
    # Make has built the programs; install only user files without enabling
    # autostart, installing dependencies or changing system/module settings.
    if (( $# )); then
        if [[ $# != 2 || $1 != --user-install || -z $2 ]]; then
            error "Usage: install.sh [--user-install BIN_DIR]" >&2
            return 2
        fi
        BIN_DIR="$2"
        install_files no-enable
        return
    fi
    echo "================================================"
    echo "  Blent installer"
    echo "================================================"
    install_deps
    check_deps
    build_if_needed
    install_files
    system_setup
    echo ""
    info "Done! Launch 'Blent' from your app menu (or run: blent-gui)"
    info "Install the APK on your tablet. Direct USB: turn USB debugging off and pair in Blent Connections. ADB: enable USB debugging and authorize this computer."
    check_path
}

main "$@"
