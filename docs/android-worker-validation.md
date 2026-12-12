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
