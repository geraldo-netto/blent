#!/usr/bin/env bash
# Blent installer — works from a source checkout or a release tarball.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(dirname "$SCRIPT_DIR")"
. "$PROJECT_DIR/packaging/linux-payload.conf"
BIN_DIR="${HOME}/.local/bin"
build_target=build
audio_debian=()
audio_arch=()
source_headers=(libusb-1.0 libdrm)

enable_audio_build() {
    build_target=build-audio
    BLENT_PROGRAMS+=:blent-audio
    audio_debian=(libpipewire-0.3-dev libspa-0.2-dev libclang-dev)
    audio_arch=(pipewire clang)
    source_headers+=(libpipewire-0.3 libspa-0.2)
}

. "$SCRIPT_DIR/user-registration.sh"
registration_staging=:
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
        name=$BLENT_EVDI_SONAME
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
            "${audio_debian[@]}" libxkbcommon-dev libwayland-dev \
            libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libssl-dev || \
            warn "Source development packages could not be installed; checking installed dependencies before build"
    fi
    install_debian_evdi_library
    sudo apt-get install -y evdi-dkms || \
        warn "evdi-dkms did not install — you may need linux-headers-$(uname -r)"
}

install_arch_deps() {
    sudo pacman -S --needed --noconfirm ffmpeg android-tools libusb libx11 libxcursor libxi libxkbcommon-x11
    if ! is_prebuilt; then
        local build_deps=(gcc make python pkgconf libdrm "${audio_arch[@]}")
        command -v cargo >/dev/null || build_deps+=(cargo)
        sudo pacman -S --needed --noconfirm "${build_deps[@]}"
    fi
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
    pkg-config --exists "${source_headers[@]}" || {
        warn "Selected development packages are missing (${source_headers[*]})"
        missing=1
    }
    [[ $build_target == build ]] || has_libclang || { warn "libclang is missing; install its development package"; missing=1; }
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
    make -C "$PROJECT_DIR" "$build_target"
}

stage_install_binaries() {
    local src_bin="$1" staged="$2" helper="$1/$BLENT_DISPLAY_HELPER" name
    local programs
    IFS=: read -ra programs <<< "$BLENT_PROGRAMS"
    for name in "${programs[@]}" "$BLENT_USB_HELPER"; do
        cp "$src_bin/$name" "$staged/$name" || return
    done
    if ! is_prebuilt; then
        helper=${EVDI_OUTPUT:-$BLENT_DISPLAY_HELPER}
        [[ $helper == /* ]] || helper="$PROJECT_DIR/host/evdi/$helper"
    fi
    cp "$helper" "$staged/$BLENT_DISPLAY_HELPER" || return
    chmod +x "$staged/"* || return
    if [ -f "$src_bin/$BLENT_EVDI_LIBRARY" ]; then
        cp -P "$src_bin/$BLENT_EVDI_LIBRARY" "$src_bin/$BLENT_EVDI_SONAME" "$staged/" || return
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
    local soname=$BLENT_EVDI_SONAME payload=$BLENT_EVDI_LIBRARY
    is_prebuilt && return 0
    [[ -e "$staged/$soname" ]] && return 0
    # Retire only the exact link and regular file layout installed by the bundle.
    [[ -L "$BIN_DIR/$soname" && $(readlink -- "$BIN_DIR/$soname") == "$payload" ]] || return 0
    [[ -f "$BIN_DIR/$payload" && ! -L "$BIN_DIR/$payload" ]] || return 0
    mkdir -- "$transaction/retired" || return
    mv -T -- "$BIN_DIR/$soname" "$transaction/retired/$soname" || return
    mv -T -- "$BIN_DIR/$payload" "$transaction/retired/$payload"
}

managed_audio_helper() {
    local manifest="$transaction/retired-notices/manifest.json"
    [[ -f $1 && ! -L $1 && -f $manifest && ! -L $manifest ]] || return 1
    python3 - "$manifest" "$1" <<'PYTHON'
import hashlib
import json
import sys

with open(sys.argv[1]) as manifest, open(sys.argv[2], 'rb') as binary:
    expected = json.load(manifest)['files'].get('blent-audio')
    sys.exit(hashlib.file_digest(binary, 'sha256').hexdigest() != expected)
PYTHON
}

retire_audio_helper() {
    local helper="$BIN_DIR/blent-audio"
    [[ -f $staged/blent-audio ]] && return 0
    [[ -e $helper || -L $helper ]] || return 0
    if ! managed_audio_helper "$helper"; then
        error "Refusing to remove unmanaged $helper. Move it first or choose another BIN_DIR."
        return 1
    fi
    mkdir -p -- "$transaction/retired" || return
    mv -T -- "$helper" "$transaction/retired/blent-audio"
}

restore_retired_binaries() {
    local path failed=0
    for path in "$transaction/retired/"*; do
        [[ -L $path || -f $path ]] || continue
        mv -T -- "$path" "$BIN_DIR/${path##*/}" || failed=1
    done
    return "$failed"
}

restore_install_binary() {
    local name=$1
    if [[ -e "$previous/$name" || -L "$previous/$name" ]]; then
        mv -fT -- "$previous/$name" "$BIN_DIR/$name"
    else
        rm -f -- "$BIN_DIR/$name"
    fi
}

rollback_install_set() {
    local name failed=0
    for name in "${published[@]}"; do
        # A failed rename leaves the staged entry in place.
        if [[ -e "$staged/$name" || -L "$staged/$name" ]]; then continue; fi
        restore_install_binary "$name" || failed=1
    done
    restore_retired_binaries || failed=1
    restore_notices || failed=1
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

build_source_notices() {
    python3 "$PROJECT_DIR/packaging/appimage/source_notices.py" "$staged" "$transaction/notices" || return
    mkdir -p -- "${notices%/*}"
}

managed_notices() {
    [[ -d $notices && ! -L $notices && -f $notices/.blent-source ]]
}

stage_notices() {
    if ! is_prebuilt; then build_source_notices || return; fi
    if managed_notices; then
        mv -T -- "$notices" "$transaction/retired-notices" || return
    elif [[ -d $transaction/notices && ( -e $notices || -L $notices ) ]]; then
        error "Refusing to overwrite unmanaged notices at $notices"
        return 1
    fi
}

restore_notices() {
    if [[ -d $transaction/retired-notices ]]; then
        mv -T -- "$transaction/retired-notices" "$notices"
    fi
}

publish_install_set() {
    local source name
    for source in "$staged/"*; do
        name=${source##*/}
        published+=("$name")
        mv -fT -- "$source" "$BIN_DIR/$name" || return
    done
    if [[ -d $transaction/notices ]]; then
        mv -T -- "$transaction/notices" "$notices" || return
    fi
    committed=yes
}

replace_install_set() {
    mkdir -- "$staged" "$previous" || return
    stage_install_binaries "$src_bin" "$staged" || return
    backup_install_set || return
    stage_notices || return
    retire_bundled_evdi || return
    retire_audio_helper || return
    publish_install_set || return
}

install_binaries() (
    local target=${BLENT_RELEASE_TARGET:-target} src_bin committed=no
    local transaction="$BIN_DIR/.blent-install.in-progress"
    local staged="$transaction/next" previous="$transaction/previous"
    local published=() notices
    notices=$(realpath -- "$BIN_DIR") || return
    notices="${notices%/*}/share/doc/blent/bundled"
    [[ $target == /* ]] || target="$PROJECT_DIR/$target"
    src_bin="$target/release"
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
    replace_install_set || return
    info "Binaries installed to $BIN_DIR"
)

install_desktop_entry() {
    publish_file "$APP_DIR/blent.desktop" 600 bash "$SCRIPT_DIR/write-desktop-entry.sh" \
        "$BIN_DIR/blent-gui" "$SCRIPT_DIR/blent.desktop" || return
    info "Desktop entry installed (Blent in the app menu)"
}

install_icons() {
    local theme="$DATA_BASE/icons/hicolor" source="$PROJECT_DIR/packaging/icons"
    [[ -f $source/blent.svg ]] || return 0
    register_icons "$source" || return
    # KDE watches the theme directory's mtime. Cache refresh is best effort.
    touch -- "$theme" 2>/dev/null || true
    command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$theme" 2>/dev/null || true
    command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
}

write_user_service() {
    bash "$SCRIPT_DIR/write-systemd-service.sh" "$BIN_DIR/blent" "$SCRIPT_DIR/blent.service" "$BIN_DIR/evdi_helper"
}

install_desktop_autostart() {
    if systemctl --user is-enabled --quiet blent.service 2>/dev/null; then
        error "The user service is enabled but its manager is unreachable; restore the user manager before changing autostart"
        return 1
    fi
    install_autostart_entry bash "$SCRIPT_DIR/write-desktop-entry.sh" "$BIN_DIR/blent" "$SCRIPT_DIR/blent-autostart.desktop" start
}

configure_managed_autostart() {
    if [ "${1:-enable}" = enable ]; then
        systemctl --user enable blent.service || return
    fi
    register_autostart "$SCRIPT_DIR" "$BIN_DIR/blent" preserve-service || return
    info "User service installed; desktop login follows the autostart preference. Start now with: systemctl --user start blent"
}

install_user_service() {
    register_service write_user_service || return
    # A successful reload proves a usable user manager. No process is started
    # here: module/uinput setup still follows in a full installation.
    if systemctl --user daemon-reload 2>/dev/null; then
        configure_managed_autostart "${1:-enable}" || return
    elif [ "${1:-enable}" = enable ]; then
        install_desktop_autostart || return
        info "Desktop autostart enabled (no systemd user manager); start now with: blent start"
    else
        retarget_direct_autostart "$SCRIPT_DIR" "$BIN_DIR/blent" preserve-service || return
        info "No systemd user manager; desktop autostart preference unchanged. Enable it in Blent settings."
    fi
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
    if [[ ${1:-} == --with-audio ]]; then
        if is_prebuilt; then
            error "Audio requires a source checkout" >&2
            return 2
        fi
        enable_audio_build
        shift
    fi
    # Make has built the programs; install only user files without enabling
    # autostart, installing dependencies or changing system/module settings.
    if (( $# )); then
        if [[ $# != 2 || $1 != --user-install || -z $2 ]]; then
            error "Usage: install.sh [--with-audio] [--user-install BIN_DIR]" >&2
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
