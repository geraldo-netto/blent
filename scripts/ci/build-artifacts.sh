#!/usr/bin/env bash
# Linux package fixtures from real portable binaries; no Android placeholder APK.
set -euo pipefail
cd "$(dirname "$0")/../.."
. packaging/linux-payload.conf
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target-portability}"
BLENT_RELEASE_TARGET="$CARGO_TARGET_DIR" EVDI_LIBRARY_DIR=/opt/evdi/library make build
VERSION=$(sed -n 's/^VERSION = //p' Makefile)
D="dist/blent-$VERSION"
rm -rf "$D"
./scripts/stage-linux-bundle.sh "$CARGO_TARGET_DIR/release" "host/evdi/$BLENT_DISPLAY_HELPER" "/opt/evdi/library/$BLENT_EVDI_LIBRARY" "$D"
python3 scripts/ci/verify-portability.py "$D/bin"
tar -C dist -czf "dist/blent-$VERSION-linux-x86_64.tar.gz" "blent-$VERSION"
# T2883: the AppImage source inventory reads the whole locked graph offline.
cargo fetch --locked --target x86_64-unknown-linux-gnu
# Already inside the build container: execute the package program locally.
export PATH="$PWD/scripts/ci:$PATH"
export BLENT_EVDI_SOURCE=/opt/evdi
bash packaging/build-packages.sh
