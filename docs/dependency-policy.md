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


For Linux native releases, `make build` builds the host and GUI manifests
separately using the locked Cargo options in
`packaging/appimage/rust_build.py`. Notices and source selection use those same
build units. On 2026-12-12, after adding the GUI journal adapter, Cargo 1.100.1
reported the same 329 distinct
normal/build packages on x86-64 Linux for the former workspace build and the
union of the two manifest builds. The manifest builds used seven additional
package/feature combinations, including a GUI dependency on the host without
native audio. The old workspace build unified features across those roots.
