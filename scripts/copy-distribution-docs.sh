#!/usr/bin/env bash
# One documentation/notice set for tarballs and native packages.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="${1:?usage: copy-distribution-docs.sh DEST}"
mkdir -p "$DEST"
# T1913: local historical evidence under docs/ is untracked and never shipped.
while IFS= read -r path; do
    tar -C "$ROOT" --exclude=docs/reviews --exclude=docs/benchmarks -cf - "$path" | tar -C "$DEST" -xf -
done < "$ROOT/packaging/distribution-docs.txt"
