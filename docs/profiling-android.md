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

`profile-session.py` installs only the allowlisted `.profile` and `.optimized`
packages. Their only permitted launcher is the synthetic USB probe,
`com.blent.AoaProbeActivity`. An APK that also launches `MainActivity`, or any
other Activity, is rejected before installation.

## Connection allocation baseline

Run the connection workload from the host with an explicitly selected guest
serial and the profile APK built above.

```sh
python3 scripts/benchmarks/android-allocations.py --workload connection \
  --serial "$serial" --apk android/app/build/outputs/apk/profile/app-profile.apk \
  --trials 3 --output /tmp/blent-connection-allocations
```

The driver owns a temporary profile APK install. Each trial starts a fresh
`:connection_profile` process through a profile-only broadcast receiver. No
Activity is launched. The workload exercises the production session, frame runner
and native stream workers over a private loopback connection. The synthetic peer
checks one capability record and 256 display offers that are rejected, revoked
and acknowledged in order. The runner must retire its original I/O workers,
and the peer thread must exit before the trial records retirement. The driver
then observes profile-process exit before starting the next trial.

The output includes the APK and source digests, guest fingerprint, per-trial
process identity, matched wire and lifecycle counts, timings, ART allocation
and GC, retained memory after a forced collection and process RSS high-water.
Startup runs from loopback setup to capability receipt. The exchange interval
runs from capability receipt to the last revocation acknowledgement. Retirement
runs from transport stop through native I/O and peer exit. ART and memory
counters include the peer and sampler in the same process. RSS high-water
covers the process lifetime.

The comparison reports minimum, median and maximum across the matched trials.
A counter unavailable in any trial has a JSON null comparison. T1910 uses the
same connected-stage rejection workload for the physical baseline.


### Physical connection baseline (T1910)

On 2026-12-12, a RugKing Pad 2 Pro on Android 16 (API 36) completed three
fresh-process trials. Each trial retired its original transport and peer
thread after 256 rejection and revocation exchanges and 1,539 wire frames.
Median ART allocation was 1,875,968 bytes. No GC occurred during the exchange
interval. Median settled Java and native heap use was 4,866,784 and 6,351,152
bytes. Median settled and peak RSS was 121,444 and 121,508 KiB. These
process-level counters include the loopback peer and sampling.

The production Activity remained foreground and its application, power and
display PIDs held across the sampled window. The original profile APK and
persistent file digests were verified after restoration. The profile APK SHA-256
was `06a589abafae9be24b9389a374cf34f1009c33ab29db0a63e44b0cb523be2c98`.
Raw evidence is in
`/backups/disk2/blent-work/batch7-oOy0Io/evidence/tablet/T1910`.
T1527 owns the separate workload and change comparisons.

SIGKILL, host power loss or an unreachable tablet can prevent cleanup. Reconnect
and explicitly remove only the named disposable package before retrying:

```sh
adb -s DEVICE uninstall io.github.geraldo_netto.blent.profile
# Only if an optimized profiling session was interrupted:
adb -s DEVICE uninstall io.github.geraldo_netto.blent.optimized
```

The T624 runner regressions cover temporary installation, workload failure
and interruption, package ownership and invalid APK rejection, including the
current disposable launcher badging (T1990). Development helpers are outside the
production coverage gate; these regressions remain in normal Python discovery.
