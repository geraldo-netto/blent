# Temporary Android profiling

The ordinary Android app keeps the stable package
`io.github.geraldo_netto.blent`. Debug and signed release APKs use that identity;
updates must use the same signing key as the installed app. Do not uninstall the
production app to run a profiling experiment.

`profile` and `optimized` are disposable applications. Both use the profile
manifest, where `com.blent.AoaProbeActivity` is the **Blent USB Probe** launcher.
The production `MainActivity` has no launcher intent in these variants.
`profile` is debuggable for ART counters; `optimized` inherits release shrinking,
is not debuggable, and uses the local debug key. Neither is a production update.

Build the allocation and optimized APKs with:

```sh
./android/gradlew -p android :app:assembleProfile :app:assembleOptimized
```

The current `profile-session.py` runner refuses APKs reporting any launcher
Activity. It rejects both disposable variants before installation because
they contain the USB probe launcher. See [T1990 in the verification backlog](../TODO.md#engineering-verification)
for reconciling the runner with the merged manifests.

SIGKILL, host power loss or an unreachable tablet can prevent cleanup. Reconnect
and explicitly remove only the named disposable package before retrying:

```sh
adb -s DEVICE uninstall io.github.geraldo_netto.blent.profile
# Only if an optimized profiling session was interrupted:
adb -s DEVICE uninstall io.github.geraldo_netto.blent.optimized
```

The T624 runner regressions cover temporary installation, workload failure
and interruption, package ownership and invalid APK rejection. The merged
disposable launcher expectation also needs updating under T1990. Development helpers are outside the
production coverage gate; these regressions remain in normal Python discovery.
