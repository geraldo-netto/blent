# T1832 Linux generated mutation runner qualification

On 2026-11-29 the supervised runner at `b5e2f580` caught all five generated
mutants in the progressing fixture. Each fault run returned an incomplete
campaign with exit code 1. All four runs preserved the same five inventory
records, byte-for-byte identical to the earlier counter fixture with SHA-256
`1265304bbf5e9933b4c309903b0a1b2d9b61ca280521c29b515708336b92a71e`. Linux 7.0.0-43-generic, cargo-mutants 27.1.0, Cargo and rustc 1.100.0, and
Bubblewrap 0.9.0 were used.

| Scenario | Runner exit | Baseline | Caught | Stalled | Cancelled | Unstarted |
| --- | ---: | --- | ---: | ---: | ---: | ---: |
| Progressing build and test | 0 | passed | 5 | 0 | 0 | 0 |
| Confirmed barrier stall | 1 | passed | 1 | 1 | 1 | 2 |
| SIGTERM during candidate tests | 1 | passed | 0 | 0 | 2 | 3 |
| Failing baseline | 1 | failed | 0 | 0 | 0 | 5 |

The dependency-free fixture kept `src/lib.rs` and its boundary test unchanged.
A build script generated three successive square-table entries. The integration
test checked each entry and emitted its completed ordinal. Both phases crossed
at least two one-second checkpoints. The normal baseline and five candidate
tests verified all three entries. Each candidate used the baseline's phase
commands. The fixture checkout was clean after each run. Each private source
and worker tree matched all 19 snapshot file names and hashes.

The stall control used a private Rust barrier with two required participants
and a single holder. The owning test emitted `BLENT_STALLED` immediately before
waiting. For cancellation, an external observer waited for the candidate test's
ready file, sampled the runner's live descendants with Linux pidfds and sent
SIGTERM to the runner. All 8 sampled processes exited, including 2 native
fixture test processes. The failing baseline used a real Rust assertion and
Cargo returned 101 before any candidate ran.

## Reproduction

The artifact contains the five crate files, fixture profile, full generator inventory,
manifests, runner reports, checkpoint observations and native phase logs.
[Qualification artifact](artifacts/2026-11-29-generated-mutation/t1832.json.gz)

Extract its
`fixture_files` into a fresh Git checkout, copy `scripts/mutation` from
`b5e2f580`, and add `fixture_profile` to `profiles.json` as `t1832-fixture`.
Commit the fixture. Keep the output outside the checkout. Set `CARGO_HOME` to
an empty directory, leave Cargo and cargo-mutants on PATH, and set `RUSTUP_HOME`
to the installed toolchain directory. Run once per scenario with a fresh output
directory.

```sh
RUST_TEST_NOCAPTURE=1 RUST_TEST_THREADS=1 PYTHONDONTWRITEBYTECODE=1 \
T1832_SCENARIO="$scenario" T1832_WITNESS="$output/witness" \
python3 scripts/mutation/run.py --profile t1832-fixture --output "$output" \
  --jobs 2 --build-jobs 1 --checkpoint-interval 1
```

The scenario values are `progress`, `stall`, `cancel` and `baseline-failure`.
For `cancel`, send SIGTERM to the runner PID after
`$output/witness/lane-0/awaiting-owner` appears. Counts of work already
completed by the other lane during a stall depend on scheduling.
