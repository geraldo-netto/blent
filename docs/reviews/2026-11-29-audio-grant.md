# T1576 audio grant ownership

A production host stream used to allocate a PCM queue in the shared session,
clone its grant and authenticate its own grant bytes twice on microphone
streams. Nothing supplied PCM to that queue. The PipeWire helper already owns
the actual PCM queue, and the host controller owns stop and completion receipts.
The host now issues one grant after authenticating the tablet request. Its
wire generation advances across streams in the same process and fails closed
on exhaustion. Each transport owns its frame sequence. Native readiness and the
grant write share an absolute five-second monotonic deadline.

## Allocation measurement

The permanent Linux `audio_grants` test uses the existing system-allocator
counter. It counts requested heap bytes during grant/reader setup for a single
stream, including generation of the credential. On the old path it started a
fresh AudioSession and connected it using the grant; the new path issues the
grant and obtains its frame reader. Socket buffers, native process setup and
the helper's functional PCM queue fall outside the measured section. The
counts are allocation requests, independent of elapsed time or process RSS.

| Direction | Buffer | Original requests / bytes | Current requests / bytes | Bytes saved per handshake |
| --- | ---: | ---: | ---: | ---: |
| Microphone | 20 ms | 37 / 39,952 | 35 / 368 | 39,584 |
| Microphone | 40 ms | 37 / 39,952 | 35 / 368 | 39,584 |
| Microphone | 200 ms | 37 / 41,928 | 35 / 368 | 41,560 |
| Speakers | 20 ms | 37 / 39,952 | 35 / 368 | 39,584 |
| Speakers | 40 ms | 37 / 39,952 | 35 / 368 | 39,584 |
| Speakers | 200 ms | 37 / 41,928 | 35 / 368 | 41,560 |

Reproduce with `cargo test --locked -p blent --test audio_grants -- --nocapture`.
The original implementation failed the 1 KiB bound. The current test also
checks equal cost across profiles and distinct successive grant generations.

## Production boundary regressions

| Safety obligation | Exercised owner and permanent regression |
| --- | --- |
| Authenticated start, capability mismatch, and obsolete/short offers | Rust request/response socket tests T718, T1298 and T1588. Android T717/T1576 mutates every byte in the returned ticket and grant and truncates it at every offset. A changed offered generation binds subsequent PCM to the changed value; an obsolete packet cannot enter that connection. |
| Fail-closed entropy and nonrepeating identity | Rust T736, T717 and T1576 check unsupported profiles, failed entropy, independent direction grants, concurrent exhaustion and rejection of old frames by a fresh frame reader. |
| Handshake and PCM deadlines | T717/T1576 exhausts the original five-second budget during a partial grant write. T718, T724 and T1243 exercise continuous consent, partial frames, partial grants, disconnect and original helper cleanup. |
| Receive, render, queue clocks and stale audio | Shared frame reader and native queue tests T717 and T720 check sequence and monotonic timestamps, clock regression, drift, expired or empty PCM, and silence after replacement. Native T718/T719 tests cover the isolated PipeWire source and sink. |
| Stop, asynchronous failure and original retirement | Real controller T717/T1576 holds one native completion, stops twice, keeps the sibling streaming and rejects restart until the original completes. T995 covers error and panic with outstanding native work. T1085 checks stale publishers after cutoff. A late old receipt cannot settle a new native owner. |
