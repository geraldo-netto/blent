# Benchmarks

Blent has dated measurements, not a universal speed or battery-life guarantee.
Results depend on hardware, settings and workload. There is **no matched total
speedup measurement** comparing upstream with the current fork.

For tuning, start with [video settings](video-codecs.md), [pipe capacity](pipe-buffer.md)
and [scheduling](scheduling.md).

## Python benchmark entry points

Run benchmark commands from `scripts/benchmarks`, for example
`python3 scripts/benchmarks/codec-latency.py --help` from the repository root.
When extending a benchmark, import the module that owns the operation.
For example, `codec_latency` owns paced replay, `codec_artifacts` owns packet
and fixture framing, and `decoder_device` drives individual decoder trials.

## Cursor cadence on mixed refresh rates

On December 12, 2026, the Linux continuous cursor worker updated its X11 sprite
about 58 times per second on every virtual output tested. The worker uses one
60 Hz timer across the desktop. Switching a CRTC to 120 Hz did not increase
its update rate.

| Configured RandR outputs | Pointer location | Updates/s | Median interval (ms) | 95th percentile interval (ms) | Worker CPU (% of one core) |
| --- | --- | ---: | ---: | ---: | ---: |
| 59.94 Hz | First output | 57.87 | 16.70 | 19.32 | 1.25 |
| 120 Hz | First output | 57.89 | 16.57 | 19.38 | 1.00 |
| 59.94 and 120 Hz | 59.94 Hz output | 57.87 | 16.62 | 19.29 | 1.25 |
| 59.94 and 120 Hz | 120 Hz output | 57.90 | 16.70 | 19.35 | 1.00 |

Each value is the median of three four-second trials. A private Xorg server
used the dummy driver (0.4.0-1build1) with 640×480 outputs, an identified
tablet EDID and a compositor selection owner. The fixture moved the pointer
every 2.5 ms plus X11 call time and counted changes in mapped sprite position.
CPU is the worker’s user and system time from procfs divided by elapsed time.
The 10 ms CPU counter resolution gives 0.25 percentage-point steps per trial.
All 12 workers exited on owner-pipe closure and released their sprite.

This measures X server geometry. Physical presentation and a change to the
sampling policy remain open under T2130. The fixture, configured modes, raw
measurements and binary fingerprint are in
`/backups/disk2/blent-work/batch7-oOy0Io/evidence/root/t2285/`.

## Running tablet probes

Build the probe APK on the host. Pass it to the device driver with `--apk`.
The decoder matrix accepts `--baseline-apk` and `--candidate-apk` for the
selected variants. Each driver checks the APK package name, refuses a
preinstalled copy, and removes its temporary install when the workload finishes
or receives Ctrl-C or SIGTERM.

For a generated audio, camera, capability or isolation probe with an external
workload, run the workload through the same installer. For example:

```sh
python3 scripts/benchmarks/profile-session.py --serial "$serial" \
  --package com.blent.audiobench.candidate --apk "$apk" -- "$workload"
```

## Reading past results

Read each result with its date, source revision, platform, settings and workload.
A *baseline* is the version used for comparison. A *cohort* groups trials run
under the same conditions. A *replay* feeds recorded or synthetic input into
one component. A drop in CPU time during a replay needs a separate end-to-end
measurement to establish a change in screen latency or battery life.

Historical instructions can depend on the original checkout, tools or hardware.
The raw historical reports are outside the repository. Use the
[user guide](../README.md) for current instructions and the
[current TODO](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/TODO.md)
for outstanding work. In a dated report, *proposed* describes an intent,
*implemented* means code existed, *validated* identifies the checks that ran,
and *blocked* records a missing prerequisite at the time. For acceptance
evidence, look up the checks for that revision and workload.

## Fork measurement guide

| Report | What it establishes, and what it does not |
| --- | --- |
| Fork performance | Matched changes and resource counts, with implementation status; no total speedup claim. |
| First physical baseline | AMD VAAPI, Ulefone tablet and sustained USB battery observations. Different hardware from the upstream series below. |
| Scheduling | High gets more CPU under contention; no consistent live video-latency gain. High is requested by default; Normal remains available. |
| GPU prototype (removed 2026-12-12) | Historical: matched USB trials measured process CPU down 32.7% and source-update-to-render-ACK median up from 28.72 to 37.43 ms. The opt-in X11 GPU capture helper was never shipped and has been deleted; EVDI/FIFO is the only capture path. |
| Conversion and workers | T383 dirty-work scheduling, scaled kernels, scalar/vector comparisons and 128 participants. Isolated CPU results, not display or battery gains. |
| Packet storage | Owned libavcodec buffers, allocation/pool reuse and slow-consumer retention; only this stage is measured. |
| CLI assembly | T407 recorded owned reads and bounded assembly against T384 with 1/2/4 sessions. Current replay profiles the framed reader. |
| Timing bookkeeping | T404 Android lookup cache and Rust acknowledgement/sample reuse: lookup times and allocation calls, not display latency or power. |
| Decoder profiles | T386 lifetime/recreation checks, 84 profile and 36 correlated trace trials. Keeps synchronous defaults and distinguishes output from render notifications. |
| Frame pacing | T399: 96 valid trials and whole-picture admission. Sparse input increased delay; render-latest found no ready backlog. Defaults retained. |
| Codecs | Matched quality, VAAPI depth/concurrency and physical decoding. T400 gates depth one and low-latency H.264; failed VAAPI HEVC and slow software AV1 remain documented. |
| Power policy | T388 opt-in setting, tests and USB lock lifecycle. That report does not establish sustained battery-life improvement; its desktop/power follow-ups are historical status. |
| Decoder input | T403 staging versus direct codec-buffer reads. Staging stays default; no kernel zero-copy or battery claim. |
| Input batching | Native bytes and synchronization checked; writes fell from 256 to 38 for the recorded sequence. Counting writers, not live input latency. |
| Readiness | T405 native writer/optional Rust reader versus the preceding revision: cancellation, 1/2/4-session CPU, reads and frame age. |
| Pipe capacity | Isolated host transport: 1–32 MiB requests and slow-reader frame age. The experiment does not alter installed applications. |
| Lossless RGB | T419 host frame/rectangle/tile/XOR and native decompression. No production mode; reconstruction, presentation and battery gains were not established. |
| USB 2.0 | The selected tablet negotiated 480 Mb/s; ADB throughput and 2,960 replay pictures checked. Charging/battery results are separate. |

The 2026-09-17 performance research separated
hypotheses from measurements. The broader T382 multi-tablet campaign remains
declined; an old report's proposed follow-up does not reopen it.

## Historical upstream series

Historical results inherited from the upstream project (historical upstream),
retained with their original numbers. They describe one host and one tablet,
not measurements rerun on this fork. The initial series covers 1.0.0–1.1.0;
the CPU/capture sections also contain explicitly labeled 1.2.0 follow-ups.
Their separate measurement dates were not recorded here. No raw sample set
is included, so the statistical results cannot be independently reconstructed
from this document alone.

## Test configuration

| | |
| --- | --- |
| Initial series dates, as reported | 2026-08-26 to 2026-08-31 |
| Initial series versions | upstream 1.0.0–1.1.0; later comparisons labeled below |
| Host | Laptop, NVIDIA GeForce RTX 5060 Laptop GPU, Bazzite (Fedora Atomic) with KDE Plasma 6 on Wayland, kernel 7.2 |
| Tablet | Samsung Galaxy Tab S9 Ultra (Snapdragon 8 Gen 2), 2960×1848 @ 90 Hz |
| Link | USB-C cable, adb over USB; Wi-Fi tests on a 5 GHz (tablet) / 6 GHz (host) link to the same router, RSSI −37 / −44 dBm |
| Stream | 2960×1848, 90 fps target, constant-quality VBR (`quality = 12`, `bitrate` cap 60 Mbps), H.264 NVENC unless stated |
| Desktop content | a mostly static desktop with occasional window movement; bitrate on a static desktop settles around 0.5–4 Mbps |

## How latency is measured

An acknowledgement (ACK) is the tablet's message that its render callback ran.
It does not prove the physical moment a pixel became visible. In the tables,
**p50** is the median and **p95** is the value at or below which 95% of samples fall.

```mermaid
flowchart LR
    A[Capture and encode] --> B[Complete encoded packet ready]
    B --> C[Queue and send]
    C --> D[Tablet decodes and renders]
    D --> E[Render callback sends ACK]
    E --> F[Host receives ACK]
    B -. Host timer starts .-> F
```

The host timer runs from the complete packet being ready until the host receives
the ACK. It excludes capture, encoding and earlier packet assembly. The precise timer definitions follow.

The daemon starts a host-clock timer when a complete encoded access unit is
ready for broadcast, after encoding and CLI packetizer buffering. The app
returns its sequence number after Android's `onFrameRendered` callback runs;
the timer stops when the host receives that acknowledgement over the input
socket. The current log label **packet-ready→render-ACK (host clock)** measures **encoded
packet ready → render acknowledgement received**, including forward queueing,
transport, decoding/rendering, callback scheduling and the return message.
It is not a camera measurement of pixels becoming visible.

The tablet's **arrival→render-callback (tablet clock)** value covers complete-frame
arrival to execution of its render callback. Each interval reports its own
sample count; missing tablet durations can give them different populations.
Historical logs call these intervals **encode→display** and **decode+render**.
Their legacy **wire** estimate subtracts independent medians. That subtraction
does not isolate transport, host queueing or acknowledgement time. T457 removes
this invalid decomposition; no replacement component can be reconstructed
without the missing paired historical samples.
Current benchmark readers accept only current producer labels. Historical reports
remain historical; obsolete labels are not interpreted as current measurements.

Capture, encoding, and time already spent assembling an access unit are outside
that host timer. The helper's separate `capture→fifo` timer begins after
`evdi_grab_pixels` returns and ends after the frame is written to the FIFO;
it excludes the compositor wait and the grab itself. Each report retains only
the first 256 successful fresh writes since the preceding report, including
partial writes that take a second or longer to finish. The helper records
nonnegative microseconds, excludes keepalive repeats and reports additional
samples dropped at capacity as `omitted`. Both percentiles use the first sorted sample whose
cumulative fraction reaches the requested percentage (rank `ceil(n*p/100)`).
The logged count is sampled observations, not all
frames; the five-second reporting interval can be delayed. These uncorrelated metrics
do not add up to a measured total display latency.

Active EVDI dirty reads follow an absolute nanosecond schedule. The native poll
wait rounds up to milliseconds without changing that schedule; late wakeups
skip missed reads. Static content backs off to one read per second. Read cadence is distinct
from changed frames, published frames and delivered display FPS.

## Results

### Encoded packet to acknowledgement, USB

| codec | p50 | p95 | notes |
| --- | --- | --- | --- |
| H.264 (NVENC) | 18–22 ms | 23–31 ms | default |
| HEVC (NVENC) | 15–18 ms | 20–23 ms | lower reported latency on this tablet; not a universal codec advantage |
| HEVC Main10 (10-bit) | 16–17 ms | 19–22 ms | similar reported range to 8-bit HEVC |

Alongside the ~22 ms H.264 host-clock figure, the tablet separately reported
about 15 ms from frame arrival to render callback. These independent summaries
do not establish a remaining 5–7 ms transport/queueing component. Encoding time
was outside the host measurement.
On this hardware, `stream_scale = 2` (a quarter of the pixels) brought the
reported p50 from 22 ms to 16 ms at the cost of softer text.

### USB vs Wi-Fi (H.264, quiet link)

| | USB | Wi-Fi, no radio lock | Wi-Fi, with lock (1.0.0+) |
| --- | --- | --- | --- |
| p50 (median of 5-second windows) | 22.0 ms | 32.0 ms | 22.8 ms |
| p95 (median of windows) | 25.3 ms | 113.7 ms | 78.6 ms |
| windows with p95 < 60 ms | 7/7 | 14/73 | 10/31 |
| worst single frame | 32 ms | 5775 ms | 2546 ms |

With the radio lock, this test's median approached USB, while long delays
remained. These observations are consistent with a benefit from reducing
radio power saving; they do not isolate the cause of every delay or establish
that signal strength/router changes cannot help. Other networks and tablets
can behave differently.

### Host CPU

| encoder path | pipeline CPU (helper + encoder) |
| --- | --- |
| ffmpeg child process (default) | ~190 % of a core |
| in-process libavcodec (`--features inproc-encoder`) | ~97 % |

The reported packet-to-acknowledgement latency was similar; this metric does
not establish encoder latency, because its timer begins after encoding.

Historical helper measurement: 96 % of a core before 0.4.0 while the output
was disabled (a poll-loop deadline bug), 1.6 % afterward. Current daemon
lifecycle stops the helper when no display session is needed; the historical
number is not a measurement of current unplugged-daemon CPU usage.

The upstream 1.2.0 follow-up reports FFmpeg 8 encoder-process CPU changing
from ~280 % to ~12 % of a core at a 90 fps target after moving BT.709 tags to
the input to avoid a CPU colour conversion. This is a different version and
measurement from the helper-plus-encoder table; do not compare their totals
as if they were the same workload.

### Frame rate ceiling of the EVDI capture cycle

The helper requests an update, waits for the driver's event, then grabs the
frame into its own buffer. The recorded request wait includes compositor and
driver work; these timers do not prove that every compositor serializes its
next render behind the helper's copy. Upstream measurements at 2960×1848
under continuous motion (the helper reports these stages every 5 seconds):

| half of the cycle | 1.1.0 | 1.2.0 |
| --- | --- | --- |
| compositor answers a request | 9–11 ms | 9–11 ms |
| helper copies the frame (`evdi_grab_pixels`) | 6.3–6.7 ms | 4.0–5.0 ms (huge pages) |
| frames delivered at a 90 fps target | 52–57 /s | 58–63 /s |

At the reported 90 fps target, this setup delivered roughly 60 frames/s.
That does not establish an invariant ceiling for other workloads, drivers or
future changes. `stream_scale` scales after the grab, so it does not reduce
the framebuffer being copied; lowering the virtual resolution does. A
PipeWire/dmabuf path is a proposal whose copy count and performance would
need implementation and measurement.

## Limitations

- One host, one tablet model. Decode/render is a substantial part of the
  measured packet-to-ack interval; total display latency was not measured.
- The historical 90 fps/quality-12 setup is not the fork default: host FPS is
  60, quality is 18, and the app now requests a 60 Hz display mode by default.
- The legacy wire estimate is an invalid decomposition: subtracting independent
  percentiles cannot isolate transport, host queueing or any other stage.
- "Windows with p95 < 60 ms" is a coarse stutter indicator, not a standard.
- This inherited upstream series contains no AMD/Intel VAAPI or libx264 measurement.
  Fork reports above are separate experiments, including AMD VAAPI.

Reports with other hardware are welcome as
[compatibility issues](https://github.com/geraldo-netto/blent/issues/new?template=compatibility.yml);
include the exact commit, hardware, encoder/settings, workload and several
`Latency packet-ready→render-ACK` log lines. The log label alone does not describe a
reproducible benchmark.


## Android control replay

This developer test checks how input messages queue and recover under load.
It uses fake sockets; its numbers are not physical tablet latency.

<details>
<summary>Commands, recorded counts and measurement limits</summary>


T387 adds `ControlLoadTest`, a normal automated test with a repeatable synthetic
input workload. Run it with:

```sh
./android/gradlew -p android testDebugUnitTest --tests com.blent.ControlLoadTest --rerun-tasks
```

The test replays up to 4,800 stylus MotionEvents, each with three historical
samples plus its current sample, and one rendered-frame acknowledgement every
four events. One fake socket drains immediately; another stops at an intentionally
small 8 KiB queue to exercise refusal and whole-connection recovery. The test
asserts ordering-related counts, queue bounds and recovery, without elapsed-time
or allocation thresholds. Per-message JSON remains unchanged.

`T387_RESULT` JSON lines appear in the test XML's `system-out` under
`android/app/build/test-results/testDebugUnitTest/`. The
2026-09-17 raw result recorded the source
hashes, JDK, host and method. In that replay the draining case accepted 20,401
messages; the stalled case accepted 80, refused one and retired the connection
at a peak measured queue of 8,112 bytes. This fake limit is not a production
queue policy: Blent retains OkHttp's existing queue bound.

The artifact's allocation count is the test thread's JVM allocation during the
replay, including synthetic MotionEvents and fake transport encoding. Its GC
count/time applies to the entire test JVM. The sample-age distribution was
constructed at 12, 8, 4 and 0 ms; it validates measurement plumbing and is not an
observed tablet-input latency distribution. These single-run figures establish
neither an Android ART baseline nor a performance improvement. Physical device,
network and thermal validation remains scoped to T388. The broader T382
campaign is closed as `wont_fix`; maintainer multi-tablet testing is outside
the current scope.

Runtime `ControlStatisticsSnapshot` summaries in `BlentTouch` logcat provide
accepted/refused counts, current/peak queue bytes and sample-age count/sum/max.
The counters use scalar storage and exclude tokens and input coordinates.
Measure ART allocation/GC with Perfetto or the Android profiler alongside these
counters when collecting a device baseline. Queue size cannot show delivery or
remote application of a message; use the host response for authoritative mode.

</details>

## Annex B packetizer replay

The packetizer groups encoded video data into complete pictures for transmission.
The current replay feeds synthetic packets through the production framecrc reader and Annex B assembler.

<details>
<summary>Commands, before/after table and exact measurement method</summary>


The 2026-09-17 T384 replay profiles Annex B access-unit assembly independently
of FFmpeg, EVDI, networking and Android. It predates the current framecrc
wrapper and does not measure that wrapper. The raw results
recorded the source hashes, parent commit, Rust 1.90 toolchain, CPU, container
image and all three samples per workload. These are instrumented synthetic
microbenchmarks, not measured changes in tablet FPS or end-to-end latency.

The workloads use deterministic H.264/HEVC syntax with parameter sets,
first/continuation slices and periodic IDR/IRAP markers. Payloads are markers,
not decodable pictures. `fragmented` feeds 40 pictures in seven-byte chunks
three times; `dense` feeds 400 pictures in 16 KiB chunks four times;
`large_nal` feeds two pictures with 1 MiB primary-slice payloads in 4 KiB chunks
twice. Each workload has an unmeasured warmup. Setup and result formatting are
outside the measured region; parser/packet allocation and destruction are inside.

| Codec / workload | Allocations, before → after | Median replay time (ms), before → after |
|---|---:|---:|
| h264 / fragmented | 19,191 → 390 | 2.762 → 0.125 |
| hevc / fragmented | 19,296 → 396 | 2.710 → 0.121 |
| h264 / dense | 8,224 → 3,300 | 1.182 → 0.761 |
| hevc / dense | 8,236 → 3,308 | 1.172 → 0.798 |
| h264 / large_nal | 2,102 → 32 | 519.052 → 4.787 |
| hevc / large_nal | 2,108 → 36 | 518.341 → 5.160 |

Allocations exclude reallocations, which were reported separately in the raw results.
Requested bytes sum allocation sizes; they are not peak retained memory.
Explicit-copy counters cover packetizer payload/header copies and buffer-front
shifts, excluding allocator-internal relocation and metadata copies. Scan
counters sum the spans passed to the scanner, not memory-bus traffic. For
H.264 `large_nal`, about 4.19 MB of input previously supplied about 1.09 GB to
repeated scans; the cursor reduces that to about 4.20 MB. Its explicit copies
fall from about 14.71 MB to 10.50 MB. Input buffering and access-unit assembly
still copy payload bytes; this is not a zero-copy pipeline.

The historical T384 packetizer retained an incremental scan cursor and rechecked
possible split-prefix bytes. It borrowed complete NALs from an input buffer and
shared immutable codec configuration through `Bytes`. The current reader receives
complete AVPackets from FFmpeg, checks their size and checksum, and delivers
each packet to the Annex B assembler. Queued packets retain their original
headers across parameter-set changes.

The normal test suite compares chunk sizes 1–129, mixed three/four-byte prefixes,
incomplete tails and large payloads. Complete framed packets preserve payloads across fragmentation. A packet ending in an empty NAL is rejected. The software encode/decode regressions run against stock FFmpeg. Timing has no pass/fail threshold.
The allocator and copy/scan counters are compiled only into the default host's
test binary, and measurement is enabled only on the calling test thread.

Run the current replay safely without opening a display or input device:

```sh
cargo test --locked --release -p blent --bin blent t384_ -- --nocapture
```

The instrumented-baseline patch for parent `5bbeb5b` belonged to the untracked
historical evidence, so reproducing that baseline needs a maintainer's local copy.

Use the recorded toolchain and compare source hashes before comparing results.
`T384_PROFILE` lines contain the raw JSON. Three samples on a shared workstation
support this local comparison; broader hardware, power and multi-tablet claims
are not established. The broader T382 campaign is closed as `wont_fix` for now.

</details>
