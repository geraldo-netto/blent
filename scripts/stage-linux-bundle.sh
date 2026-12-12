#!/usr/bin/env bash
# Shared Linux bundle layout; callers own build provenance, ABI checks and APKs.
# Arguments: Rust binary directory, helper executable, libevdi file, destination.
set -euo pipefail
BINARIES=$1
HELPER=$2
LIBRARY=$3
DEST=$4
mkdir -p "$DEST/bin" "$DEST/scripts" "$DEST/packaging/icons"
. packaging/linux-payload.conf
IFS=: read -ra programs <<< "$BLENT_PROGRAMS"
for name in "${programs[@]}" "$BLENT_USB_HELPER"; do cp "$BINARIES/$name" "$DEST/bin/"; done
cp "$HELPER" "$DEST/bin/$BLENT_DISPLAY_HELPER"
cp -L "$LIBRARY" "$DEST/bin/$BLENT_EVDI_LIBRARY"
ln -sf "$BLENT_EVDI_LIBRARY" "$DEST/bin/$BLENT_EVDI_SONAME"
cp packaging/linux-payload.conf "$DEST/packaging/"
cp scripts/install.sh scripts/user-registration.sh scripts/setup-system.sh scripts/config-file.sh scripts/gpu-boot-order.sh scripts/setup-evdi.sh scripts/write-desktop-entry.sh scripts/write-systemd-service.sh scripts/blent.desktop scripts/blent-autostart.desktop scripts/blent-service-autostart.desktop scripts/blent.service "$DEST/scripts/"
cp packaging/blent-evdi.conf packaging/blent-modules.conf packaging/60-blent-uinput.rules "$DEST/packaging/"
cp packaging/icons/blent.svg packaging/icons/blent-pen.svg "$DEST/packaging/icons/"
./scripts/copy-distribution-docs.sh "$DEST/"
