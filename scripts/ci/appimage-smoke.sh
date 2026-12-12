#!/usr/bin/env bash
# T308: clean-container runtime closure before installing any GUI test packages.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR
source "$(dirname -- "${BASH_SOURCE[0]}")/smoke-lib.sh"
[[ -f /.dockerenv ]]
ROOT=$(mktemp -d '/tmp/blent image.XXXXXXXX')
trap 'rm -rf "$ROOT"' EXIT
cp /artifacts/*.AppImage "$ROOT/Blent.AppImage"
chmod +x "$ROOT/Blent.AppImage"
cd "$ROOT"
./Blent.AppImage --appimage-extract >/dev/null
APP="$ROOT/squashfs-root"
export PATH="$APP/usr/bin:$PATH"
smoke_linked_libraries "$APP/usr/bin/"{blent,blent-gui,evdi_helper,bash}
smoke_evdi_library "$APP/usr/bin/evdi_helper" "$APP/usr/bin/libevdi.so.1.15.0"
"$APP/AppRun" --daemon --version
"$APP/AppRun" status
./Blent.AppImage --appimage-extract-and-run status
ffmpeg -hide_banner -version
ffprobe -hide_banner -version
adb version
ffmpeg -hide_banner -loglevel error -f lavfi -i testsrc2=size=64x64:rate=1 -frames:v 2 -c:v libx264 -f null -
smoke_documentation "$APP/usr/share/doc/blent" \
    LICENSE THIRD_PARTY_LICENSES.md licenses/libevdi-LGPL-2.1.txt bundled/manifest.json
smoke_helper_usage "$APP/usr/bin/evdi_helper" "$ROOT/helper"
# Registration uses a stable outer image even in extraction mode.
export HOME="$ROOT/home" XDG_CONFIG_HOME="$ROOT/config" XDG_DATA_HOME="$ROOT/data"
./Blent.AppImage --appimage-extract-and-run --install-user
"$HOME/.local/bin/blent" status
# The existing idle-daemon and GUI tests use only this extracted distribution.
mkdir -p "$ROOT/commands"
ln -s "$APP/AppRun" "$ROOT/commands/blent"
printf '#!/bin/sh\nexec "%s/AppRun" --gui "$@"\n' "$APP" > "$ROOT/commands/blent-gui"
chmod +x "$ROOT/commands/blent-gui"
export PATH="$ROOT/commands:$PATH"
/source/scripts/ci/direct-control-smoke.sh
# Xvfb and Mesa are host graphics/test prerequisites, not bundle dependencies.
apt-get update
apt-get install -y --no-install-recommends xvfb x11-utils libgl1-mesa-dri libglx-mesa0 libegl-mesa0
/source/scripts/ci/gui-smoke.sh
/source/scripts/ci/appimage-lifetime-smoke.sh "$ROOT/Blent.AppImage"
