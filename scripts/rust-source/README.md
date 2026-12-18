# Rust source frontend (T1221)

This development tool parses bounded batches of UTF-8 Rust compilation units
with `syn` 2.0.119. Python metric, coverage and mutation inventories use
`complexity/rust_source.py`. The parser emits a nonzero exit and a diagnostic
on stderr for malformed input. The consumer waits for successful exit before
accepting any result from a batch. Parsing skips type checking, macro expansion
and conditional-compilation evaluation.

A request on stdin starts with the ASCII bytes `BLENT-RUST-SOURCE-2` and LF.
A big-endian unsigned 32-bit unit count follows. The count is from 1 to 32.
Each unit is a big-endian unsigned 32-bit length followed by that many UTF-8
bytes. A unit may use up to 1 MiB and the batch may use up to 4 MiB of source
bytes. The last unit ends at EOF. Empty units are valid.

The stdout response starts with the same header and count. Each result starts
with its zero-based unit ordinal and its JSON byte count, both unsigned 32-bit
big-endian. Result bytes are UTF-8. A result may use up to 4 MiB and the batch
may use up to 16 MiB of JSON. Ordinals increase by one and the last result ends
at EOF. The adapter rejects malformed headers, missing or surplus results,
failed children and unsupported record versions. It supplies the original file
attribution from the request order and reaps its child on cancellation.

Each JSON result is `{ "version": 1, "records": [...] }`. Records occur in
source traversal order. Each record has these fields:

| Field | Contract |
| --- | --- |
| `kind` | `function`, `module` or literal-path `include` |
| `name` | Authored function/module identifier, or decoded include path |
| `first`, `last` | One-based inclusive source lines |
| `start`, `end` | UTF-8 byte offsets, start inclusive and end exclusive |
| `guards` | Local and enclosing `cfg` predicates, without evaluating features |
| `test_only` | Local/enclosing test attribute, `cfg(test)` or leading `cfg(all(test, ...))` |
| `detail` | Function: `{ "score": integer }`; module: `{ "inline": boolean, "path": string-or-null }`; include: null |

A predicate has `name` (string or null), optionally `value` (string or null)
or `args` (array of predicates or null). Unrecognized metadata remains unknown.
Platform filtering excludes only predicates provably false; unknown features
remain visible. Function spans include visibility/signature/body and exclude
attributes and preceding comments. Declarations without bodies are not functions.
Module paths retain the existing file-resolution policy in the Python inventory.
Only literal `include!` paths create include edges; other macro tokens stay opaque.

`score.rs` implements the metric independently of native coverage. Nonempty
functions, closures, if/loop/while/for, logical operators and nonempty match arms
increment scores. Nested function/method bodies contribute to their container
and also receive their own row. Existing 9/10 and macro-opacity oracles remain.
`owners.rs` owns source spans and attribute ancestry, without deriving ownership
from a score or a native line counter.

The adapter builds only from the locked local Cargo cache, waits for compilation,
and reuses a binary keyed by all source/manifest/lock bytes. Rust retains one
unit's AST and reuses a bounded serialization buffer across results. Python
owns one batch's request file and decoded results and closes the files after
reaping the original process. Standalone queries retain at most 32 cached
inputs and results. The coordinated file scans use batched reads and preserve
source traversal and file order. This development tool is outside application
coverage scope; permanent regressions still run in the normal metric/inventory
suites. Hosted parser tests do not establish native application/device safety.

T2730 measured seven alternating runs of two ordered passes over 56 Rust
files. All 742 records per pass matched the one-unit frontend byte spans and
metadata. Parser launches fell from 112 to four. Median wall time for the two
passes fell from 666 to 504 ms. Observed median child peak RSS was 25,368 and
25,728 KiB, respectively, and the Python driver was 26,860 KiB in both cases.
The comparison uses the debug frontend, warmed tooling and a fixed hosted
source set.

Run the normal tests from the repository root with the installed Python C/Shell
parser dependencies and JDK:

```sh
python3 -m unittest discover -s scripts/complexity -p 'test_*.py'
python3 -m unittest discover -s scripts/coverage -p 'test_*.py'
python3 -m unittest discover -s scripts/mutation -p test_scope.py
cargo fmt --manifest-path scripts/rust-source/Cargo.toml --check
```
