# Independent contracts and dependency versions

Owner decision 2026-11-22: define Blent's public/domain API contracts independently
of their implementations and third-party libraries. Keep requests, responses,
errors, schemas and ownership/lifetime requirements in focused contract modules.
Implementations depend on those contracts through explicit adapters. Keep vendor
handles, concrete library types and runtime assumptions inside the adapter that
owns them; do not expose them through shared domain contracts. Test the contract
independently and verify each adapter against it. A library upgrade should update
its adapter and current callers without changing unrelated domain code.

Owner decision 2026-12-07: target one version of each library per shipped
target and feature set. Use published upstream releases when upgrading the
library and its consumers. When published consumers require incompatible
versions, keep the constraint visible until compatible releases are available.

When adding or upgrading a dependency:

- Inspect direct and transitive normal/build dependency graphs for each shipped
  build. Count distinct versions per package name; distinguish build-only inputs,
  other-target lockfile entries and libraries actually selected for the bundle.
- Reuse shared dependency declarations where appropriate; remove unused direct
  dependencies and keep test-only dependencies in their test scope. Upgrade
  current consumers/adapters together where this eliminates older versions.
- Record unavoidable duplicate versions in TODO.md with the exact consumer chains,
  incompatible constraints, affected build and concrete removal prerequisite.
  An adapter does not override a third-party consumer's dependency requirements.
  Do not hide duplication with aliases, compatibility shims, forced incompatible
  substitutions, notice deletion or feature removal. Preserve actual platform
  capabilities, native ownership, tests and explicit work pauses.
- Verify affected contracts, adapter lifecycle/regression tests and release builds;
  regenerate notices and source inventories from the dependencies actually used
  by the rebuilt bundle. Do not claim fewer runtime libraries from lockfile counts
  alone, or performance gains without measurement.

Packaged Linux builds bundle the pinned libevdi, whose version matches the
vendored `host/evdi/evdi_lib.h`. A source build links the libevdi installed on
the system, which can differ. The display helper compares the loaded library with
the header once at startup; a difference is reported in one log line that names
both versions, and is not rejected (owner decision 2026-12-23, T2926).

For Linux native releases, `make build` uses one locked Cargo invocation
for the host and GUI. `make build-audio` adds the standalone audio helper
to that invocation. The package and feature
selection lives in `packaging/appimage/rust_build.py`. The GUI and daemon
share the host library with accessory transport enabled. Only the
`host/audio` package depends on PipeWire. Building the GUI or the host by
itself does not require the PipeWire SDK.

Source and notice selection queries the same roots together. Cargo expands
the normal and build dependencies of each root, including shared subtrees,
so the inventory can record every selecting manifest. Keep that provenance
and the locked release selection in sync when changing workspace members.
