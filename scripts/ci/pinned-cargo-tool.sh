#!/usr/bin/env bash
# T2840: reuse a restored pinned cargo subcommand only when its version and the
# Rust toolchain that built it both match; otherwise install it again. Prints the
# directory to prepend to PATH.
set -euo pipefail

toolchain_identity() {
    rustc -vV | sha256sum | cut -d' ' -f1
}

tool_version() {
    local binary=$1 name=$2
    "$binary" "${name#cargo-}" --version 2>/dev/null || true
}

reusable() {
    local root=$1 name=$2 version=$3
    [[ -x $root/bin/$name ]] || return 1
    [[ $(cat "$root/toolchain" 2>/dev/null) == "$(toolchain_identity)" ]] || return 1
    [[ $(tool_version "$root/bin/$name" "$name") == "$name $version" ]]
}

install_tool() {
    local root=$1 name=$2 version=$3
    rm -rf -- "$root"
    cargo install "$name" --version "$version" --locked --root "$root" >&2
    toolchain_identity > "$root/toolchain"
}

main() {
    [[ $# -eq 3 ]] || { echo "usage: $0 NAME VERSION ROOT" >&2; return 2; }
    local name=$1 version=$2 root=$3
    if reusable "$root" "$name" "$version"; then
        echo "Reusing $name $version from $root" >&2
    else
        install_tool "$root" "$name" "$version"
    fi
    reusable "$root" "$name" "$version" || { echo "$name $version failed verification" >&2; return 1; }
    echo "$root/bin"
}

main "$@"
