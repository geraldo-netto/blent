#!/usr/bin/env bash
# The checkout directory is the stable identity shared by its release entry points.
# Nested builders inherit the open file description, including its exclusive lock.
set -euo pipefail
if [[ ! ${BLENT_RELEASE_LOCK_FD:-} =~ ^[0-9]+$ || ! . -ef /proc/self/fd/$BLENT_RELEASE_LOCK_FD ]]; then
    exec {BLENT_RELEASE_LOCK_FD}<.
    export BLENT_RELEASE_LOCK_FD
fi
flock -nx "$BLENT_RELEASE_LOCK_FD" || {
    echo 'Another release owns the build outputs for this checkout.' >&2
    exit 1
}
if [[ ${BASH_SOURCE[0]} == "$0" ]]; then exec "$@"; fi
