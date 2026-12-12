#!/usr/bin/env bash
# Run only in a clean disposable container: no display server or host devices.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR
source "$(dirname -- "${BASH_SOURCE[0]}")/smoke-lib.sh"
[[ -f /.dockerenv ]]
trap 'echo "Package smoke failed at line $LINENO" >&2' ERR
case "$1" in
  debian)
    exec /source/scripts/ci/appimage-smoke.sh
    ;;
  arch)
    # Minimal images omit docs by default; test the package's full inventory.
    sed -i "\|^NoExtract.*usr/share/doc|d" /etc/pacman.conf
    pacman -Syu --noconfirm
    # A container shares the host kernel: exercise userspace dependencies only.
    pacman -U --noconfirm --assume-installed evdi-dkms /artifacts/blent-[0-9]*.pkg.tar.zst
    ;;
  *) echo "Unknown distro: $1" >&2; exit 2 ;;
esac

# Direct control must work with neither a systemd PID 1 nor a user bus.
[[ $(cat /proc/1/comm) != systemd ]]
unset DBUS_SESSION_BUS_ADDRESS
blent --version
blent status
blent stop
command -v ffmpeg
command -v adb
HELPER=/usr/lib/blent/evdi_helper
smoke_linked_libraries /usr/bin/blent /usr/bin/blent-gui "$HELPER"
# The system's libevdi must not satisfy this check accidentally.
smoke_evdi_library "$HELPER" "$(readlink -f "$(dirname "$HELPER")/libevdi.so.1")"
smoke_helper_usage "$HELPER" /tmp/helper-usage
smoke_documentation /usr/share/doc/blent \
    LICENSE THIRD_PARTY_LICENSES.md licenses/libevdi-LGPL-2.1.txt README.md

/source/scripts/ci/direct-control-smoke.sh

# Install only the test display server/tools here. GUI libraries must come
# from the package's runtime dependencies, not from the smoke environment.
case "$1" in
    debian) apt-get install -y --no-install-recommends xvfb x11-utils ;;
    arch) pacman -S --noconfirm --needed xorg-server-xvfb xorg-xwininfo ;;
esac
timeout 20 /source/scripts/ci/gui-smoke.sh
