# Disposable Android worker validation

## T1906 Binder registration and retirement

Build the separate `com.blent.workertest` package with
`scripts/benchmarks/worker-project.py`, then run
`scripts/benchmarks/worker-native-tests.py --scenario death-link` against a
disposable Android guest. The runner verifies the APK digest before and after
installation and refuses an existing package.

The camera worker uses the stock Android service, Binder proxy and worker owner.
The disposable binding adapter forwards the real death recipient and holds
return from the registration callback after the native link succeeds. The guest
driver kills the identified camera worker. In each of two API 36 trials the real
recipient ran, the original retirement request reached its 500 ms wait bound
while the callback remained held, and the next retirement request waited for
callback return, original unbind and unlink. The replacement requested afterward
acknowledged startup with a distinct worker PID. The fixture accepts one held
callback and uses a single release gate, one bound worker and one death recipient
at a time. Its outer disposable installation owns cleanup on a failed trial.

The API 27 and 34 hosted regression still passes. The API 36 observation covers
Binder ordering for the held camera worker and carries no hardware timing claim.
The guest fingerprint is
`Android/sdk_phone64_x86_64/emu64x:16/BE2A.250530.026.D1/13818094:userdebug/test-keys`.
The raw event timelines, APK provenance and hosted log are retained under
`/backups/disk2/blent-work/batch4-RvfLJd/evidence/android/` in
`t1906-native-2`, `t1906-native-3` and `hosted-worker.log`.

## T1651 replacement request to connected receipt

The two APKs use `23c5caf4`, the parent of the T1563 fix, and `6ede3f03`,
the fix itself. The production Android source differs in
`AndroidWorkerRun.kt` and `WorkerMailbox.kt`. Both builds use identical
disposable fixture sources. To reproduce, extract each revision's `android/`
and `scripts/benchmarks/worker-project.py`, copy the current
`scripts/benchmarks/android-worker-tests/` into the corresponding source
tree, and run that revision's worker project builder. Run the current native
test driver with `--scenario replacement --repeats 3` against each APK.

The driver queued a successor through the production `ResourceLane` while
the original display, camera or microphone worker was live. Each worker used
real guest loopback sockets and sent its connected receipt through the stock
worker Binder protocol after the socket acknowledgement. The replacement
became eligible only after the original Binder death and release of its
original control call. The held-retirement fixture delayed remote retirement
by 125 ms after the worker reported reaching that boundary. The delayed-STOP
fixture forwarded the real command and held its return to the owner until
after Binder death. The worker-loss fixture triggered process death while the
original was still executing. The raw timeline records the request, original
settlement, successor admission and its connected receipt.

The lane owns one active worker and one pending factory. Each trial admits two
bounded loopback listeners and one socket per worker. Listeners and peer
sockets are scoped to the trial. A failed trial releases the control gate and
stops the lane. The fixture joins the lane before releasing the display handle,
and the driver uninstalls its disposable package after the run.

All 54 observations satisfied the ordering checks, with three trials per
medium, condition and revision. Before and after values below are medians
from the request to the connected receipt. The original retirement columns
measure from the request to the lane's original retirement proof.

| Medium | Original case | Before ms | After ms | Original retirement before ms | Original retirement after ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Display | Held retirement | 863.3 | 344.0 | 521.7 | 140.1 |
| Display | Delayed control | 804.1 | 302.1 | 517.7 | 26.3 |
| Display | Worker loss | 332.7 | 245.0 | 21.4 | 17.7 |
| Camera | Held retirement | 805.5 | 379.9 | 519.5 | 146.9 |
| Camera | Delayed control | 746.4 | 319.1 | 519.0 | 24.1 |
| Camera | Worker loss | 309.4 | 315.6 | 16.2 | 17.3 |
| Audio | Held retirement | 819.9 | 449.4 | 520.4 | 151.3 |
| Audio | Delayed control | 740.5 | 365.7 | 512.3 | 22.2 |
| Audio | Worker loss | 284.6 | 289.3 | 26.0 | 16.6 |

The API 36 values cover guest process startup, Binder and loopback. Physical
tablet and hardware-media latency are outside this experiment. The
worker-loss medians varied by medium. The source and APK digests, individual
timelines and per-cell medians are retained under
`/backups/disk2/blent-work/batch4-RvfLJd/evidence/android/` in
`t1651-23c5caf4-initial`, `t1651-6ede3f03-initial` and
`t1651-comparison.json`.
