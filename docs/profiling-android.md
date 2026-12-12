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


### Physical connection comparison (T1527)

The same RugKing Pad 2 Pro ran each of two domains with three fresh profile
processes per build and domain. The comparison build restores the original
allocating mux credit snapshot and timeout-child wake wait. The current build
uses the retained snapshot and direct select-based wake. Only those two
production sources differ between the comparison builds.

The rejection domain exercises the mux and native stream on 256 exchanges
and 1,539 wire frames per trial. A second headless domain
(`--workload connection-flow`) drives the production local producer and shared
wake adapter over an actual loopback socket. Each trial admits 256 paced frames
(339,904 bytes) in a repeating 64, 1,024, 4,096 and 127-byte sequence. A bounded
synthetic endpoint refuses each original payload twice and checks its identity
and bytes at transfer. The production stream owner cancels and retires its
257th pending read before the report records completion.

| Domain | Median allocated bytes, before / current | Median settled RSS KiB, before / current | Median peak RSS KiB, before / current |
| --- | ---: | ---: | ---: |
| Management / mux | 1,949,696 / 1,875,968 | 121,408 / 121,360 | 121,472 / 121,432 |
| Local producer / wake | 995,328 / 1,028,096 | 120,564 / 120,544 | 120,752 / 120,580 |

No workload GC occurred in the 12 trials. The 32,768-byte flow allocation
difference is a process-level observation that includes the socket peer,
sampling and active wait count variation. It cannot attribute a material cost
to producer or receipt handling. The samples are descriptive and the
loopback path owns no accessory, camera or audio device. Raw counters, build
identities, the exact comparison patch and restoration checks are in
`/backups/disk2/blent-work/batch7-oOy0Io/evidence/tablet` under `T1527-*`.


### Physical display-worker recovery (T1631)

On 2026-12-12, a RugKing Pad 2 Pro on Android 16 (API 36) replayed a fixed
1280×800 H.264 clip at 30 frames/s through the current display surface,
private worker, MediaCodec and authenticated control receipt path in a
temporary profile APK. The production Android main process and desktop
session remained in place while the tablet display switched to the profile
Activity.

The steady trial acknowledged 359 of 360 supplied frames. The native
main-thread counter measured 20 ms of CPU over an 11.67 s live interval.
In each loss trial, Binder receipts continued during a 2.2 s UI hold.
The exact original profile display PID was terminated. The app observed
its Binder death, then finished retiring the original before admitting a
new worker PID. Each replacement acknowledged 359 of 360 supplied frames.
Main-thread CPU was 80 and 70 ms over the two approximately 16.72 s live
intervals. Both replacement workers also retired at teardown.

Twelve physical screenshots matched the changing reference clip in their
sampled windows. SurfaceFlinger did not supply per-layer presentation
timestamps. The screenshot matches describe sampled content and the
render acknowledgements describe the worker/control path.

The original profile APK and tablet foreground were restored. Recovery
also restored the production display worker and presented two requested
host colors. Both existing ADB mappings held. The only new persistent
profile file was the 24-byte AndroidX installer marker. After archiving and
removing that file, the original inventory, file sizes and file modification
times matched preflight. Evidence and the exact diagnostic APK and patch
are in `/backups/disk2/blent-work/batch7-oOy0Io/evidence/tablet/T1631*`.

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
