#!/usr/bin/env bash
# T2061: check the Git index, including ignored files deliberately force-added.
set -eu
tracked=$(git ls-files -- ':(top)docs/reviews' ':(top)docs/benchmarks')
if [[ -n "$tracked" ]]; then
    printf 'Keep raw review and benchmark evidence outside the checkout:\n%s\n' "$tracked" >&2
    exit 1
fi
