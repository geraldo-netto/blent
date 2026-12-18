#!/usr/bin/env bash
# One documentation/notice set for tarballs and native packages.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
DEST="${1:?usage: copy-distribution-docs.sh DEST}"
mapfile -t paths < "$ROOT/packaging/distribution-docs.txt"
if ((${#paths[@]} == 0)); then
    printf '%s\n' 'Distribution documentation inventory is empty.' >&2
    exit 1
fi
for path in "${paths[@]}"; do
    case "$path" in
        /*|..|../*|*/..|*/../*)
            printf 'Invalid distribution documentation path: %s\n' "$path" >&2
            exit 1
            ;;
    esac
    file="$ROOT/$path"
    if [[ ! -f "$file" || $(realpath -e -- "$file") != "$file" ]]; then
        printf 'Distribution documentation entry is not a canonical regular file: %s\n' "$path" >&2
        exit 1
    fi
done
mkdir -p "$DEST"
# Archive only the listed files, including when building from an exported source tree.
tar -C "$ROOT" --no-recursion -cf - -- "${paths[@]}" | tar -C "$DEST" -xf -
