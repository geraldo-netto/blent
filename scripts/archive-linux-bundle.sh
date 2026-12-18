#!/usr/bin/env bash
# Publish a verified archive from the already staged Linux bundle.
set -euo pipefail

bundle="${1:?usage: archive-linux-bundle.sh STAGED_BUNDLE}"
directory="$(dirname -- "$bundle")"
name="$(basename -- "$bundle")"
archive="$directory/$name-linux-x86_64.tar.gz"

# Keep the candidate on the destination filesystem for one atomic replacement.
stage=$(mktemp -d -- "$directory/.linux-bundle.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
candidate="$stage/archive.tar.gz"

tar -C "$directory" -czf "$candidate" -- "$name"
tar -tzf "$candidate" -- "$name/blent.apk" >/dev/null
mv -fT -- "$candidate" "$archive"
