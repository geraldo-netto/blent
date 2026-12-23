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

## Speaker PCM storage model, December 18, 2026

T2560 compares fresh and pooled short arrays for an accepted 10 ms block.
T2624 compares the pooled arrays with a pooled little-endian payload
accepted by a byte-oriented writer. The payload removes one staging-to-PCM
copy of 1920 bytes per block. The incoming copy and any copies inside the
native writer remain outside this saving.

`scripts/benchmarks/android-audio/PcmLeaseProbe.java` models staging,
conversion, queueing and synchronous writes. The accelerated replay
scripts three partial writes of 320 samples. It excludes packet headers,
discard (T2463), correction (T2464), socket IO and coroutine scheduling.
The benchmark serializes the roles. A separate fault sequence interleaves
them at handoff boundaries.

Both pools fund 21 queued blocks, one reader and one renderer, or 44,160
payload bytes. The short-array trial also holds a 1920-byte staging buffer.
Packed storage holds a heap byte buffer per slot. Each checkout gets a
distinct loan. Overflow returns the oldest queued loan. Focus loss
invalidates a pending receive and drains the queue. A writer retains its
own loan through the last synchronous call, including failure or cancellation.
The probe checks exact return counts, unique storage, saturation, invalid
payload lengths, stale settlement and reads after reuse, pause during
write, invalid write counts and cancellation after zero progress and a
partial write. It checks all 65,536 signed sample values and verifies
four-byte stereo alignment and byte-buffer position after partial writes.

### Host replay

Compile into an external directory with JDK 21. Run each mode in a separate
JVM, rotating the first mode each trial.

```sh
src=scripts/benchmarks/android-audio
javac -Xlint:all -Werror -d "$out" "$src/PcmLeaseProbe.java" "$src/PcmJvm.java"
for mode in FRESH POOLED PACKED
do
    taskset -c 20 java -Xms64m -Xmx64m -XX:+UseSerialGC -Xlog:gc -cp "$out" PcmJvm "$mode"
done
```

OpenJDK 21.0.13.1 on Linux, Ryzen 9 7945HX, nine trials per mode.
Each trial used 100,000 warmup blocks and 500,000 measured blocks.
The result line gives mode, PCM arrays allocated during measurement,
thread-allocated bytes, thread CPU ns, checksum and staging-to-PCM copies.
Sum the logged GC pauses between `begin` and `end`. The table gives medians
after adding the byte-buffer field to the shared loan. Checksums matched.

| Storage | New PCM arrays per trial | Allocated bytes per block | GC pauses per trial | Total pause ms per trial | Thread CPU ns per block |
|---|---:|---:|---:|---:|---:|
| Fresh short array | 500000 | 1968 | 55 | 2.057 | 78.3 |
| Pooled short array | 0 | 32 | 1 | 0.614 | 65.7 |
| Pooled byte buffer | 0 | 32 | 1 | 0.614 | 67.0 |

### Android emulator replay

The separate `PcmArt.java` driver used Android 16 SDK 36 x86-64 build
13818094. Compile both it and `PcmLeaseProbe.java` with Java 17 targeting
the API 36 jar. Use D8 36.0.0 with minimum API 29. The trial ran in
`app_process` with the resulting dex jar on its classpath, using a fresh
emulator, private ADB server, loopback-only network, masked host USB
devices, two virtual CPUs, 2048 MiB RAM and host audio disabled.

Each mode ran six times in rotating order. The ART storage phase used
10,000 warmup and 50,000 measured blocks per trial. All checksums matched.
The separate 48 kHz stereo PCM16 `AudioTrack` phase used gain zero, 150
blocks and nonblocking writes with a 250 ms deadline per block. All 18
track trials submitted 144,000 samples each and observed 62 or 63 positive
partial writes plus zero-progress retries. Packed delivery required zero
staging-to-PCM copies versus 150 in each short-array trial.

| Storage | ART allocated bytes per synthetic block | ART thread CPU ns per synthetic block | Track phase thread CPU µs per block |
|---|---:|---:|---:|
| Fresh short array | 1995.9 | 1146 | 63.5 |
| Pooled short array | 24.2 | 545 | 57.5 |
| Pooled byte buffer | 24.2 | 323 | 57.1 |

These are medians. ART reported zero blocking collections during the
accelerated windows, which leaves overall pause costs unknown. Host JVM
and emulator storage timing disagree on the packed versus pooled ordering.
The small difference in track CPU does not establish a hardware gain.
Production stays unchanged. Physical Android acceptance still requires
playback-cadence GC measurements, real reader/renderer contention, actual
focus and cancellation races, and exact loan settlement before storage
reuse. Packed delivery additionally needs correction across block boundaries,
nonzero gain, native failure and device-specific copy and CPU measurements.

## Linux ADB assignment lookup, December 18, 2026

T2670 compares 758ba21c with an index borrowing at most four model fields
from the current sample. Only selected rows need model parsing during
ordinary polls. The optional index occupies 80 bytes on x86-64, with no
heap storage. A successful sample needs one listing traversal, down from
one per ADB assignment plus one for forced discovery. T2387 already removed
the second ADB launch. These measurements exclude command execution.

On CPU 20 of a Ryzen 9 7945HX, Rust 1.100.1 `-O`, the harness replayed
the exact session projection functions against listings of 4, 64 and
1024 devices. Requested serials occupy the final rows in reverse order.
Values are median ns per projection over nine alternating timed batches
after warmup. Ordinary batches used floor(350000 / rows) projections,
forced discovery used floor(60000 / rows). Both include cloning the input
sessions and constructing device values. Forced runs include catalog
construction and exclude merging the final status.

| 64-row listing | One assignment | Two assignments | Four assignments |
|---|---:|---:|---:|
| Ordinary, before / after | 2508 / 1629 | 4934 / 1773 | 9700 / 2133 |
| Forced, before / after | 15732 / 14022 | 20945 / 14573 | 23179 / 14324 |

A separate ordinary control deferred model parsing in both builds.
The index then cost 1580 vs 1434 ns with one assignment and 2131 vs
5559 ns with four. The one-assignment gain over the original comes from
skipping unrelated model fields. For four assignments, the complete
ordinary change measured 596 / 434 ns at four rows and 151080 / 25063 ns
at 1024 rows.

## EVDI scheduling, December 18, 2026

GCC 13.3 at `-O3` retained the last weighted scan in d28ab0ec.
T2568 lets the final job inherit the frame end. On a Ryzen 9 7945HX,
Linux CPU 20, median of nine alternating 50,000-schedule runs per build,
the cost of measuring and partitioning a 1920×1080 frame changed as follows.
Separate counters include both measurement and partition calls to `row_work`.
Each pattern leaves five empty rows at the end and allows four participants.

| Damage | Jobs | Row evaluations before / after | ns per schedule before / after |
|---|---:|---:|---:|
| Dense | 4 | 1075 / 942 | 1041.4 / 887.7 |
| Every fourth row | 2 | 668 / 400 | 707.2 / 507.5 |
| Two gaps on two of every three rows | 4 | 1075 / 942 | 1403.5 / 1222.2 |

All boundaries matched. Timings exclude conversion, worker wakeups and display I/O.

T2652 repeated that comparison against T2568, now storing cumulative work
during measurement and finding earlier boundaries by binary search.
Every schedule still inspects 540 mask positions for measurement. The
new partition reads prefix values instead of reevaluating any rows.
The same three patterns produced identical job boundaries.

| Damage | Row evaluations before / after | ns per schedule before / after | L1 data loads per schedule before / after |
|---|---:|---:|---:|
| Dense | 942 / 540 | 772.0 / 477.2 | 6084 / 4440 |
| Every fourth row | 400 / 135 | 439.2 / 309.5 | 1886 / 1956 |
| Two gaps on two of every three rows | 942 / 540 | 1078.3 / 655.3 | 6787 / 4442 |

Loads are Linux `perf stat` user counters over three runs of 200,000 schedules
per case, including process startup. Miss counts varied too much to infer a
change in miss rate. Each private pool reserves 2160 `size_t` values
(17,280 bytes here) and writes 4320 bytes per measured 1080p dirty frame
when multiple workers are available. The capture owner finishes with the
array before publishing jobs. Ranges beyond that capacity use the T2568
scan. Tests compare split widths and plateaus on both sides of that bound.

## Optimization checks, December 17, 2026

The CPU microbenchmarks used Linux release builds on CPU 4 unless stated
otherwise. The earlier review below records the starting point. The GPU,
JVM, native integration and replay checks have separate scopes.

T2529 reduced bright 1080p Auto processing from 519.7 to 4.1 µs per frame
(median of seven 96-frame trial medians). A second replay reset the input
before each call and alternated 36 bright frames with 12 dark ones, twice per
trial. Median trial mean went from 512.9 to 259.9 µs per frame. Metering and
smoothing still run on every Auto frame. The permanent tests check the full
byte mapping including rounding at the identity boundary.

T2540 omits the preview channel in CLI sessions. The fresh-frame regression
checks that the CLI poll allocates under 4 KiB, retains no preview and
still expires the stream. Explicit reports retain preview access even
without a subscribed receiver.

T2609 keeps exclusive input planes. When a codec retains the old buffer,
Blent allocates and configures a replacement before dropping its reference.
On the T389 libx264 comparison all 16 of 16 writability checks succeeded
(64×64 and 66×34). That run saw no retention saving. T266 and T2609 hold
real FFmpeg references to exercise the other branch. The retained-input
timing below is a controlled comparison.

T2411 compares 120 mixed-size H.264 packets with two 128 KiB keyframes.
The parser's final spare capacity fell from 131,072 bytes to zero. Explicit
copies fell from 2,337,080 to 262,168 bytes. Allocation calls rose from
371 to 372 and requested bytes from 2,521,160 to 2,652,232. CPU time was
13.76 versus 14.12 µs/packet. Exact sizing alone doubled allocation traffic
on the multi-slice corpus (9.30 to 18.07 MB). Evaluate it together with T2602.
These replay probes include framing, checksum, assembly and dropping each
output. Figures use the median of seven runs after warmup, eight replays per
run, with test allocation counters enabled.

T2516 adds eight bytes per chroma row (4,320 bytes per 1080p slot).
The third run cut converted source pixels from 122,880 to 3,072 on the
three-patch replay. Seven paired 96-frame runs at scale one with one
worker gave the following median stage times in µs. Marking three patches
rose from 0.27 to 0.40 µs. Two distant patches also cost slightly more.

| Workload | Previous conversion | Three-run conversion |
|---|---:|---:|
| Three patches | 36.00 | 7.21 |
| Two patches | 4.08 | 4.44 |
| Narrow strip | 35.66 | 34.49 |
| Full frame | 711.72 | 668.56 |

T2602 transferred all 118 ordinary multi-slice allocations in the 120-packet
H.264 replay. Explicit assembly copies fell from 9,010,931 to 242,321 bytes.
Scanner input stayed at 9,010,251 bytes and requested allocations returned
to 9,304,974 bytes over 372 calls (originally 371 plus one reallocation).
The final input spare fell from 123,164 to zero bytes. CPU time went from
53.36 to 51.60 µs/packet before changing the scanner. Changed configuration,
keyframes and uncertain continuation boundaries still use assembly.

T2515 uses the already locked memchr 2.8.1. On the same H.264 frames the
isolated scanner took 1.14 µs/packet, down from 42.53. The dense control
took 4.83 versus 4.94 µs per 16 KiB, and the six-byte control took 1.68
versus 1.15 ns. Combined with T2411 and T2602, the framed reader measured
5.02 µs/packet on the scene and 1.45 µs/packet on the mixed-size input.
The scanner change added no allocation calls on either replay.

T2424 exchanges the decoder slot and the pool's discard storage for quarter
turns. This removes one 3,110,400-byte allocation per 1080p pool and one
frame copy per quarter turn. All 80 of 80 release benchmark checksums
matched the earlier run. Median unmirrored 1080p 90° time fell from 500.6
to 437.1 µs/frame over five 60-frame trials. Held reader leases remain
outside the exchange.

T2530 fills only the quarter-turn borders before sampling the active
rectangle. At 1920×1080 this avoids 981,720 bytes of overwritten
initialization across Y, U and V without a new allocation. An isolated
Rust release fixture compared the same sampler and column tables
with both the current swap and a copy-back control for the earlier
handoff. Across nine paired 350-frame batches the current 1080p swap
path changed from 444.8 to 338.6 µs for 90° and 449.2 to 340.0 µs for
270°. The copy-back control changed from 487.1 to 383.9 µs and 496.7
to 381.6 µs, respectively. All 20 measured shape, rotation and handoff
combinations improved. The hosted oracle checks active and border
bytes across mirror and live orientation changes. A bounded fixture
also checks luma and chroma placement at all 423,761 admitted even
dimension pairs.

T2545 removes a second 3,110,400-byte black image from a 1080p camera
session. Two file-backed workers wrote identical limited-range YUV black.
The regression observed one shared allocation held through the last
worker's retirement, including asymmetric shutdown.

T2477 reads the native record into the final packet starting at byte 27.
This removes the separate 1,945-byte input vector and a round trip through
960 signed samples. On prefilled memory the median of seven 250,000-block
release trials was 108 ns for decode plus encode and 8 ns for in-place
validation and framing. Both omit the native read and socket write. Tests
compare full packets including clocks and verify atomic sequence rejection.

T2479 reads active media directly into the host ring. A scripted transport
checked that the consumer saw the exact read address. The fixed 64 KiB
management and discard buffer remains. Each installed ring still reserves
its negotiated byte capacity, now initialized at admission. For 128 MiB of
simulated memory input per trial, median time per 64 KiB record fell from
2,294 to 1,140 ns (seven alternating release trials). A 1 KiB control fell
from 23 to 14 ns. This measures the ring and a synthetic input copy only.
Cancellation tests interrupted both spans and checked for stale publication.

T2491 allows the serialized Android reader to lend the native input one
contiguous ring range at a time. A wrapped record stays unpublished through
both reads and mux validation. A held output still counts against capacity.
On the host JVM, copying simulated input into a 256 KiB ring and consuming
a 64 KiB record took 831 ns versus 1,639 ns with staging. The 1 KiB control
took 23 versus 26 ns. These are medians of seven warmed 256 MiB trials.
The 64 KiB management buffer remains. The reservation holds a reference to
the original array through completion, including cancellation. No additional
payload array is allocated. Device throughput and process peak memory were
not measured.

### Accessory memory comparison

T2510 adds an explicit allocation choice to the synchronous USB echo probe.
Build with `sh scripts/benchmarks/aoa/build.sh OUTPUT_DIRECTORY` and set
`BLENT_LIBUSB_INCLUDE` to the directory containing libusb.h if needed.
**Running the probe changes the selected device's USB mode.** Use an isolated
accessory with the Android echo probe. Recheck its address and identity
before each run. Invoke `aoa-probe BUS PORT.PATH ADDRESS VENDOR PRODUCT MODE NEW_RESULT.csv`
with `heap` for aligned memory or `dma` for [libusb device memory](https://libusb.sourceforge.io/api-1.0/group__libusb__asyncio.html).
Allocation refusal fails the trial. Use only a successful worker exit and
a complete 4,096-row recording. Reconnect the device after each trial.

The CSV records sequence, payload size, echo round trip in ns, transfer
process CPU in ns and requested device memory in bytes (0 or 131,072).
Each direction owns a distinct 64 KiB payload. Header buffers are separate.
Timing includes both header exchanges and the header check, excluding
pattern generation, final payload verification and CSV output. Compare
round trips by payload size and sum payload bytes over transfer time.
Requested device bytes do not establish physical pinning or copy avoidance.
The Linux binary built and rejected invalid storage before device access.
Offline tests used simulated memory and transfers. Device throughput,
partial USB completions with device memory and asynchronous cancellation
still require a separate link. The available target was in use by ADB.

### USB replay parser

T2642 compared repeated newline search with a retained byte offset on
CPython 3.12.3. Seven paired trials per shape used 32-, 128- and 512-byte
headers, each sent as individual bytes or coalesced with the record.
For 512 one-byte fragments, a full offset reduced the logical search
range from 131,841 to 513 bytes per header and raised median process CPU
from 75.5 to 88.6 µs per whole record. Advancing the offset in 64-byte steps
also raised the median, from 74.7 to 91.7 µs. Both variants took more CPU
in all six tested shapes, so replay retains the bounded repeated search.
The regression for one-byte fragments checks a maximum-size line followed
by two completed payloads and a successful parser finish. These timings
come from local fixtures without ADB or an Android connection.

T2716 independently compared decoding a borrowed memoryview with decoding
the copied header. The single-view variant eliminated one mutable slice and
one immutable byte string per decoded header. Seven paired trials per shape still
showed higher median process CPU in all six shapes. For 32-, 128- and
512-byte coalesced headers it took 1.552, 1.632 and 1.864 µs per record,
compared with 1.434, 1.516 and 1.749 µs. Isolated decode peaks measured
with tracemalloc changed from 154 to 496 B, 346 to 553 B and 1,142 to
965 B respectively. Replay retains the existing decode. The regression
checks strict ASCII rejection, independent decoded text and safe buffer
resizing after rejection.

T2641 gives the ACK reader one reusable eight-byte receive buffer per
session. With a complete payload read it avoids materializing a returned
chunk, a growing bytearray and its immutable copy for each ACK body.
The kind byte and setup receipt retain their existing reads. In nine
paired batches of 10,240 ACKs on CPython 3.12.3, the median CPU for a
private unbuffered socketpair fell from 2.355 to 2.128 µs per ACK.
With deliberately forced one-byte reads it rose from 9.929 to 10.536 µs.
Both versions requested two reads for a complete ACK and nine for the
one-byte case. Median traced parse peak stayed at 224 B after allocating
session state. The signed decode, receipt timestamp, incomplete ACK
handling and record order are covered independently. This is local socket
evidence.

T2640 sends the 12-byte replay header and owned payload together with
vectored I/O when a timed socket supports it and the payload is at least
1 KiB. Smaller packets retain the single send. Each packet has one write
deadline covering retries and partial progress. The payload used for
the evidence file remains the original owned bytes. On private loopback
TCP with CPython 3.12.3, the final comparison used nine paired batches per
size. Median sender CPU at 8 MiB fell from 1.573 to 1.374 ms. At 1 MiB it
rose from 160.1 to 165.6 µs. A send of an 8 MiB payload avoids copying
all 8 MiB into a second object. In a separate traced eight-packet trial,
both paths used eight writes at 1 KiB. At 8 MiB, the vectored path used
101 successful writes and 37 would-block writes versus 63 successful
writes with the original path. These counts depend on receiver pacing.
A stalled private socket produced only the exact packet prefix and
timed out at 50 ms. The local measurements do not measure USB latency.

### Host PCM rendering

T2558 decodes microphone pipe records into 480-sample blocks and
keeps them in the existing bounded mono handoff. The audio callback
expands each accepted block into the channel-generic render queue.
The expansion copies 960 sample bytes and zeroes the unused half of
that queue entry. The handoff moves 968 fewer bytes of inline storage
per slot, from 1,992 to 1,024 bytes on x86-64. Twenty slots take
39,840 and 20,480 bytes respectively, apart from the shared container.

Eleven paired 60,000-record hosted trials used the original handoff,
clock metadata and complete queue transfers. At groups of one, four
and twenty records, median thread CPU changed from 17.78 to 15.41 ms,
15.48 to 13.01 ms and 15.09 to 12.64 ms. Neither path allocated in
those timed intervals. The benchmark excludes PipeWire callbacks and
physical capture. Native-adapter regressions cover partial reads,
signed bytes, flags, expiry, wraparound and the nonblocking consumer.

T2533 clears a render buffer on silence or rejection. Successful rendering
overwrites the whole buffer with a copy or resampled PCM. Thirteen paired
release trials per shape used 100,000 calls to the Rust playback queue
renderer. Median wall time per call at identity rate fell from 38.6 to
34.1 ns for mono and from 58.1 to 41.2 ns for stereo. At +1,000 ppm it
changed from 2.615 to 2.578 µs for mono and from 3.387 to 3.440 µs for
stereo. The removed clear covered 960 or 1,920 B per successful render.
A separate allocation probe observed zero allocations across 10,000
renders per shape. These measurements include clock probes but exclude
queue refill and native audio I/O.

T2532 fills each PipeWire microphone playback quantum in contiguous
little-endian runs. The callback still advances one original PCM block
at each boundary and clears an odd trailing byte. Eleven paired
20,000-call release batches used the real playback renderer and an
isolated in-process PCM source. The median of trial p95s fell from
181 to 161 ns at 127 B, 371 to 181 ns at 960 B, and 1,513 to 691 ns at
4,096 B. Zero-byte and one-byte controls kept their measured times.
The benchmark includes time sampling and queue-to-render handoff, with
refill outside the timed interval. The test checks signed bytes,
multi-block and short quanta, silence and zero callback allocations.
The timing excludes PipeWire server and device scheduling.

T2627 writes complete identity-rate microphone quanta from the
original queue spans into the little-endian callback output. Each
480-sample quantum avoids a 960-byte staging copy. An integer offset
can span two queue entries. Fractional drift still uses the existing
correction scratch and partial callback reads keep their original
carry and earliest-source expiry.

Eleven paired 100,000-quantum hosted trials measured median thread
CPU of 6.81 and 5.82 ms at zero offset, and 6.63 and 5.70 ms at
479 samples of offset. Each trial used the bounded queue and included
producing its equivalent little-endian bytes. The measurement isolates
complete quantum rendering from callback scheduling and device I/O.
Permanent tests also exercise signed bytes, drift, silence, invalid
channels and byte-exact partial expiry and callback carry.

T2625 keeps the inline microphone handoff. The fixed-pool prototype
transferred noncloneable slot descriptors through the same bounded order
and expiry policy. The producer filled one 480-sample backing before
publication and the final borrow returned its slot. Optimized disassembly
showed a 1,000-byte slot extraction and a further 992-byte transfer in the
inline callback. The pool moved metadata there and retained the original
sample array for direct rendering. A 20-entry handoff and a 20-entry playback
queue retained 60,000 bytes of slot and queue storage inline, versus 42,584
bytes with 41 pooled sample grants and the two descriptor queues. Both paths
made zero measured allocations during steady rendering.

Eleven alternating hosted pairs per shape used batches of 1, 4 and 20
admissions and 60,000 callback invocations per run. In a single thread,
median callback p95 went from 130 to 51 ns, 401 to 81 ns, and 1,793 to
310 ns. Median decode, handoff and render CPU went from 11.08 to 6.15 ms,
11.41 to 5.96 ms, and 10.61 to 5.36 ms respectively. With production and
callback work on separate hosted threads, 6,000 callbacks per run and the
coordination barriers outside measurement, callback p95 was 471 to 842 ns,
1,162 to 802 ns, and 220 to 461 ns. The higher one-block tail and mixed
cross-thread result leave the original handoff in place. The results omit
PipeWire scheduling and physical microphone input.

The hosted controls compared exact samples and receipts at four queue
depths, with expiry, reset, drift and skipped callback windows. Forced
pool exhaustion emitted a gap. An original reader stayed byte-exact while
another slot was recycled and all grants returned after final drop.

T2729 writes speaker PCM through an owned binary file descriptor after the
original READY line has flushed. Seven alternating pairs per workload used
Blent's native helper with a private PipeWire server, synthetic exact PCM
and a 4 KiB output pipe. In the normal reader workload, 616 complete PCM
records used 1,198 versus 616 write calls. With repeated read stalls, 630
records used 1,225 versus 630 calls. Each workload read 560 measured records.
Read fragments fell from 1,039 to 560 and 1,025 to 560 respectively. In the
traced processes median helper CPU was 10.94 to 9.94 ms per 80 normal reads
and 10.59 to 9.57 ms per 80 stalled reads. Median read-interval p95 stayed
near the 10 ms output cadence in both cases.

Every trial retained complete records and exact nonzero fixture PCM.
An original full pipe stopped on stdin EOF with only its two already
written records available to drain. Separate tests exercised broken pipe,
child death, final descriptor closure, and refusal to duplicate the file
descriptor. The source and sink were private synthetic PipeWire nodes.

### Canonical Annex B key packets (T2731)

Framed keys reuse their exact-sized input when the full key plan confirms
that its leading parameter sets already match the published configuration
and the unchanged payload is contiguous. A rewritten header, extra backing
capacity or retained prefix uses the existing assembly path. Readers keep
paying for the same original allocation until its final release.

Four stock FFmpeg tee clips covered H.264 and HEVC at 640×480 and 1280×800.
All 480 packet checksums matched and all 16 key packets could move unchanged.
Each clip avoided four allocations in 11 paired optimized trials. For the
1280×800 clips, measured explicit key-path copies fell from 271,579 to 72 B
for H.264 and 306,826 to 166 B for HEVC. Median CPU to assemble the four
keys went from 14.44 to 9.20 µs and 13.47 to 7.37 µs respectively. This
includes the remaining parameter-set copies and excludes decoder input and
socket publication. Tests also cover noncanonical prefixes and order,
repeated parameter sets, extra capacity and a retained old reader.

### FFmpeg tee packet checksums

T2615 compared the whole-buffer zero-seed Adler pass with checksum
updates after each read and after each 64 KiB of newly read bytes.
The Rust 1.100.1 probe used nine alternating batches per shape with
128 B to 8 MiB payloads and synthetic Tokio short reads. Per-read
updates were slower for 4 KiB received one byte at a time, with median
time rising from 16.6 to 29.9 µs. At 8 MiB with 64 KiB reads they
improved time from 289.8 to 281.9 µs. Batching measured 281.5 µs in that
shape and raised time from 278.2 to 304.1 µs for 64 KiB received a byte
at a time. Both alternatives preserved checksums and read counts. Stock
tee retains the whole-buffer pass. Regressions check that corruption and
truncation across fragmented reads publish neither a sequence nor codec
configuration. The timing covers the read and checksum, excluding FFmpeg
and encoder process scheduling.

### Camera preview conversion

T2542 uses integer steps when the destination divides both source
dimensions. For fractional multi-row previews it computes column
indices once using at most 1,280 B of temporary index storage.
Rows use the same source-coordinate rule as before. Nine alternating
Rust 1.100.1 release batches per shape wrote into reused output storage.
Median conversion time for 1280×720 to 640×360 fell from 0.921 to
0.763 ms. At 1920×1080 to 640×360 it fell from 0.917 to 0.784 ms.
A fractional 1060×718 to 640×433 fell from 1.256 to 1.100 ms.
The 2×2 control took 18.6 versus 19.1 ns. These comparisons exclude
output allocation. The regression checks every RGBA byte on seven
source shapes, including single-row, single-column and odd-sized
destinations.

T2544 uses the direct egui RGBA upload conversion for previews with
known opaque webcam pixels. Caller-supplied RGBA still applies egui's
alpha conversion. The benchmark includes construction and queuing one
upload on an existing texture handle in pinned egui 0.32.3. Across
11 paired release batches, median elapsed time at 640×360 fell from
197.5 to 94.2 µs and at 640×640 from 354.2 to 167.7 µs.
At 640×360 both paths made three allocation requests totaling 921,888 B
per upload in a separate 20-upload sample. The texture regression checks
opaque and mixed alpha bytes, skips repeat uploads for the same frame
and confirms texture retirement. The probe excludes the GPU transfer.

T2543 retains per-preview RGBA backing. A nonblocking one-buffer
return slot reused a backing only after the last preview reader dropped
it. Each publication still had a distinct live `Arc` identity. A reader
holding the first preview kept its old pixels while all 80 new previews
were generated, with zero dropped previews in either path.

Eleven paired 80-preview batches per shape isolated hosted YUV-to-RGBA
conversion and publication. At 1280×720 with one stalled reader, calls
fell from 160 to 83 and requested bytes from 73.73 MB to 2.77 MB. Median
thread CPU was 56.04 ms for separate allocation and 56.36 ms for reuse.
At 1080×1080 with a stalled reader the figures were 160 to 83 calls,
131.08 to 4.92 MB, and 94.31 to 95.65 ms. The candidate kept one extra
idle backing after readers drained, up to 1,638,400 bytes for the square
thumbnail. The allocation savings did not lower conversion time in these
batches, and the worker would hold storage while previews were idle.

### Camera decoder output transport (T2620)

A forked FFmpeg 6.1.1 fixture ran the same H.264 decode and scale,
colorspace and pad filters through a raw pipe and through three shared CPU
slots. For each of 13 alternating pairs per size, all 90 filtered frames
matched the stock command byte for byte before the host made its exclusive
pre-publication edit. The lower 640×360 output transferred 31,104,000 raw
pipe bytes per trial. The 1280×720 output transferred 124,416,000. Shared
output transferred no raw pipe bytes and used 2,160 bytes of exact slot
receipts and returns per healthy trial. The frame-transport grant was
1,036,800 or 4,147,200 bytes. The worker used one decoder and filter thread,
geometry-specific decode pixel limits and a 64 MiB per-allocation limit.

Median trial p95 from filter output to verified host frame was 251 to 88 µs
at 640×360 and 1,255 to 366 µs at 1280×720. Median worker CPU for the 90
frames was 110.14 to 102.88 ms and 448.32 to 416.54 ms respectively.
With three readers held, the child discarded new frames until the exact
original slot return. Two held edited frames survived all 86 discards and
the child exit intact. In a separate Stop case the original child exited
after control EOF, while its last delivered frame stayed readable in the
original mapping. ASan and UBSan also passed the 640×360 fixture.

The fixture synchronized each reference receipt with a control return and
included byte comparison in the timed age. Blent's current camera path
continues to use the stock raw pipe. Applying shared output in production
would require integrating the job-scoped lease and exact reader retirement
with the live decoder and camera frame pool.

### Straight camera luma correction (T2734)

Corrected mirrors and half turns map the two original luma pixels during
each exchange. The meter still reads each original frame. Chroma uses the
existing transform, and a frame with no correction still uses the plain
reversal. The operation retains only the original unpublished frame and
does not borrow the spare frame.

Nine alternating 80-frame pairs per size and adjustment combined real
metering and full layout transforms. All 324 pairs kept exact frame bytes.
At 1920×1080 with auto shadow correction, median trial p95 was 697 to 561 µs
for a horizontal mirror, 691 to 544 µs for a half turn and 625 to 515 µs
for a mirrored half turn. At 1280×720 it was 323 to 267 µs, 317 to 256 µs
and 288 to 244 µs. At 640×360 it was 86 to 68 µs, 86 to 75 µs and 80 to
66 µs. Controls covered identity orientation, correction off and manual
zero strength. The benchmark excludes decoder, device and publication time.

### Camera output initialization

T2546 fills the luma and chroma planes of the session's shared black
frame directly. The original two memset calls initialized the entire
frame and then overwrote its luma. Release disassembly showed two memset
calls in the candidate with disjoint ranges. At 1920×1080 the bytes
covered by those calls fell from 5,184,000 to 3,110,400. The single
backing is still shared by the two output workers. Across 25 paired
fresh-process Rust 1.100.1 runs, median first-frame construction went
from 810 to 786 µs at 1920×1080 and 354 to 347 µs at 1280×720. In
150-frame repeated-allocation batches it went from 48.9 to 33.7 µs and
22.7 to 15.5 µs per frame respectively. The probe includes one Arc
allocation per frame and excludes webcam startup and device I/O.

T2547 starts the one-second idle refresh period after each completed
camera output write. Frame expiry can wake it sooner. In a paused-clock
320×240 output fixture, a fresh frame at 0.5 s used to trigger an extra
115,200 B write at 1.0 s. The updated worker refreshed once at 1.5 s,
wrote black at the original 2.5 s frame expiry, and emitted one black
refresh after an eight-second scheduling delay. Stop took precedence
over a simultaneous fresh frame and wrote the final black frame.
The complete recording contained six writes and 691,200 B. Separate
native-writer fixture tests still cover progress deadlines and original
file retention through blocked writes.

### X11 output inventory parsing

T2593 scans the RandR report as borrowed text. The parser reads connected
headers without building field lists and follows each candidate's
original property boundary when looking for its EDID. A fixture with
three active outputs and one extra property row used 32 allocation
calls before the change. With 4,096 extra rows it used 4,127 calls.
Afterward both reports made five allocations and six reallocation calls,
requesting 1,408 B altogether. Both fixtures preserve the active output
order and select the same EVDI and primary physical output. This
measurement covers parsing an in-memory report.

T2594 sizes an EDID from its contiguous bounded property rows and then
decodes straight into the final byte vector. A single-output fixture
fell from three allocations to two, including its output vector. It
requested 320 B for a 128 B EDID and 32,960 B for a 32,768 B EDID,
with no reallocation. An additional valid-looking row beyond the
maximum is rejected. Nine alternating Rust 1.100.1 release batches per
size put median decoding of one block at 804 versus 480 ns and 256
blocks at 183.5 versus 116.7 µs. The probe includes checksum validation
of the decoded bytes and excludes the native RandR query.

T2595 checks only enough RandR matches to decide uniqueness. Native
input-mapping tests preserve output order and reject a second known
owner before applying the selected card filter. The single-match fixture
went from two allocations to zero, and ambiguous owners and outputs
also allocate no candidate lists. A synthetic count with 64 connectors
reduced equal-EDID comparisons from 64 to two when two owners appeared
first. When the single owner appeared at the end, both paths made 64
comparisons to establish uniqueness.

T2548 only notifies camera state observers on entry into Streaming.
Each fresh frame still extends the expiry deadline from its own
capture receipt. In the hosted paused-clock fixture, 32 fresh frames
produced zero repeated Streaming notifications, down from 32.
A late subscriber still reads Streaming. Original-frame expiry
clears the preview and publishes Waiting. A revoked attempt leaves
the Stopping state and preview intact.

### Broker stream writes

T2512 submits the frame header and nonempty body together when the
broker stream supports vectored writes. Both spans retain the current
mux reservation through any partial write, deadline and final flush.
Nine paired hosted release trials used the production TLS adapter
over two owned Linux pipes. Median exchange time per record changed
from 1.58 to 0.89 µs with 64 B data, 2.19 to 1.53 µs at 1 KiB, and
44.35 to 44.32 µs at 64 KiB. Median p95 delivery time for an
interleaved control record changed from 74.2 to 47.8 µs in the 1 KiB
case. A counted 1 KiB run with 257 data and 33 control records used
580 versus 290 successful pipe submissions and TLS records. The
64 KiB run used 821 versus 563 pipe submissions and 1352 versus
1318 TLS records. The model uses a private pipe link without USB
dispatch or a physical tablet.

T2630 retains management record encoding through stack scratch.
The direct initialized-heap candidate eliminated the final copy of
28, 29, or 73 bytes in the tested records. Both paths requested one
heap allocation of exactly the encoded length. Across 11 paired
300,000-record hosted release batches, medians changed from 29.9 to
30.9 ns for Prepared, 25.4 to 26.6 ns for Capabilities, and 34.1 to
45.1 ns for a Camera Offer. The queue fixture confirms exact charge
and unchanged queued records after refusing an invalid request.

T2662 keeps one header validation per Android frame submission.
Kotlin bytecode shows the writer previously validated explicitly
and again during encoding. It now checks the span and deadline
admission, encodes the validated header, then starts the frame
deadline. The hosted rejection fixture checks the original header
bytes and idle deadline after invalid spans, invalid headers, and
deadline overflow.

T2663 encodes and decodes fixed Android header fields in big-endian
order using the existing 40-byte storage. An isolated API 36 ART
fixture alternated the previous ByteBuffer path with fixed field
access in 14 batches of 500,000 operations per path across two process
launches. The median process allocation counter per encode fell from
48.7 B to 0 B and per decode from 96.9 B to 48.5 B. Median thread CPU
per encode fell from 183.9 to 68.3 ns and per decode from 168.5 to
70.7 ns. The allocation counter includes process-wide variation, and
decoded header objects escape in both cases. The fixture keeps the input
and output arrays fixed and measures the header codec without transport.
The hosted suite checks shared Rust vectors, every nonnegative counter
bit, malformed headers, and frame loan ownership.

### Pinned USB media discovery

T2480 advances the original discovery source without building fresh
candidates after a media route is pinned. Each poll still validates
that exact original link. A hosted fixture with four authenticated
locations and one ambiguous peer measured zero heap allocations and
zero requested bytes across 64 pinned polls. The previous path made
256 allocations and requested 38,400 B in the same fixture. Tests also
cover unbound ambiguity, original source replacement, rollback and
independent route retirement.

### Broker readiness scans

T2513 walks disjoint owner ranges when the broker wraps a readiness
round. The bounded regression visits each key once at both supported
limits. Before the change the 64-owner case visited 127 keys to poll
64 owners. Nine paired hosted release batches with synthetic owners
measured idle turns at 129 versus 75 ns for 64 owners and 1.95 versus
0.88 µs for 1024. With one owner replaced per idle turn, 1024-owner
time changed from 2.10 to 1.04 µs. A ready owner every ninth entry
kept steady turns near 20 ns at 64 owners and 24 ns at 1024. These
timings include the map scan and synthetic readiness checks.

T2514 revisits local pumps on their own I/O wakes or completed
wire activity on their channel. Active pumps get one turn per
media poll. The link still checks original leases and pending
connectors each turn. The hosted checks cover a native Unix
socket wake, the original consumer deadline, released outbound
queue space, and an idle sibling receiving new ring data.

In 11 paired hosted release batches with five admitted media
channels and 50,000 turns each, one hot source reduced local
source polls from 250,005 to 50,005. The median local phase
changed from 222 to 139 ns per turn and complete scripted
wire work from 2.53 to 2.44 µs. A rotating hot channel changed
the local phase from 219 to 160 ns and complete work from 2.52
to 2.46 µs. Idle local work changed from 157 to 46 ns. The
paired fixture checks every byte delivered through the original
session and uses synthetic local streams and wire traffic.

T2563 polls the local stream flush after the final successful write
of a leased read. The hosted duplex fixture credits six bytes after
two three-byte writes in two turns, down from three when flush was
ready. A pending flush preserves the original read, grants no credit,
and lets the other direction progress. Flush failure ends the pump
without repeating the write or confirming consumption. The fixture measures pump turns on a scripted local stream.

T2562 skips a second metadata scan when the first scan missed and
there is no sendable mux data. The Rust fixture counts 112 visits
instead of 224 across 16 idle calls after sending data, with seven
channels per scan. Android uses the same scheduling condition. The
hosted Rust and Android mux tests cover the original reservation,
terminal precedence, credit and round-robin data order.

T2631 writes Android management records into one exact-sized output
array. Each encoder checks the final write position. Camera, display and
audio offers previously requested three temporary byte arrays in
addition to the record. Capability and prepared records requested one
temporary body array each. The new path requests only the final array
for these five record types. The local consent event writer reuses the
profile writer with its own exact-sized destination. The existing
independent vectors and the new IPC checks verify the same bytes,
including invalid input rejection and independently owned output.

The private API 36 ART replay timed 18 paired batches of 40,000 records
per type across two launches. In pooled medians, display offers went
from 479 to 428 ns and camera offers from 687 to 591 ns. The process-wide
allocation counter reported 272.8 to 159.7 bytes per display offer in
both launches. It also reported zero for some allocating batches, so
the byte-array counts above come from the encoder source and the timing
observations are limited to this emulator.

T2635 keeps one validated input header while a media generation is held.
The reader checks the current hold on each poll and admits flow only when
the hold ends. The stored header has the original receive deadline.
The hosted input replay measured a median of 15.10 versus 10.18 ns per
poll on a held header, and 55.77 versus 55.11 ns per complete unheld
frame. Nine alternating pairs per case each ran 400,000 polls using the
actual input driver, Tokio deadline and mux. A separate count found one
header decode instead of 400,000 for the held case. Unheld frames still
decoded once per frame. The permanent transport checks cover expiry,
exact release and draining the closed generation before replacement.

T2636 keeps the seven-channel scheduler's ordered scan. A prototype
tracked nonempty channels in a byte and examined only those queues
while still validating every external credit. Nine paired batches of
500,000 turns measured median caller CPU time with the production
scheduler and the prototype.

| Scheduler workload | Ordered scan | Nonempty mask |
|---|---:|---:|
| Empty queues | 7.11 ns | 1.76 ns |
| Seven queues blocked by credit | 5.41 ns | 8.57 ns |
| One pending channel, repeated cancellation | 9.32 ns | 4.95 ns |
| Seven pending channels, repeated cancellation | 4.04 ns | 4.97 ns |
| One fresh offer and completed reservation per turn | 14.28 ns | 18.10 ns |

The prototype matched 100,000 deterministic offer, clear, credit,
reservation and completion operations. These measurements isolate the
scheduler. The mask saved time on empty and sparse queues, with higher
costs on credit stalls and the complete send path.

T2564 submits two borrowed ring spans when a local bridge read wraps
and the writer supports vectored I/O. It borrows the same read until
flush succeeds. The hosted loopback TCP fixture used a 256 KiB ring
and 64 KiB maximum read. Default-sized aligned reads wrapped zero
times, an initial seven-byte head offset wrapped 256 of 1024 reads,
and seeded variable reads wrapped 135 of 1024. In the offset case,
nine paired median times changed from 12.34 to 11.87 µs per read. A
257-read trace with 64 wraps cut successful submissions from 361 to
298, with nine additional would-block vectored attempts. Variable
reads took 6.89 versus 6.71 µs. Aligned reads stayed near 12.3 µs
per read. These are local bridge measurements.

T2478 keeps compact copies for short host producer reads. Directly
transferring a short read retained and charged all 65,536 bytes of
its backing. Shrinking before transfer fit the existing queue
budget and added a reallocation request. The fixture used the actual
short-read pump and mux queue with 256 KiB retained capacity and
4 KiB send quanta.

| Producer read | Compact copy | Transfer backing | Shrink and transfer | Queued records, compact / transfer |
|---|---:|---:|---:|---:|
| 256 bytes | 73 ns | 82 ns | 94 ns | 1,024 / 4 |
| 4,096 bytes | 152 ns | 109 ns | 123 ns | 64 / 4 |
| 32,768 bytes | 836 ns | 399 ns | 409 ns | 8 / 4 |
| 65,536 bytes | 706 ns | 707 ns | 706 ns | 4 / 4 |

CPU values are medians from seven alternating 20,000-read batches,
including settlement of each sent fragment. For 4 KiB reads, compact
copies requested 4 KiB per read and retained one 64 KiB scratch buffer
in the pump. Transfer requested 64 KiB per read. Shrink requested
both 64 KiB and a 4 KiB reallocation per read. The original, transfer,
and shrink paths each returned the same rejected allocation, stopped
reading while it was pending and sent it after queue progress. Native
bridge tests cover short reads, retained credit, partial writes and
flush completion.

T2465 keeps compact copies for short Android local-producer reads. A
prototype sent a view with a separate payload length through the actual
queue scheduler, charging the full underlying array. Both paths preserved
the original allocation on a refused offer and drained the same byte
length through 4 KiB fragments. The queue budget was 256 KiB.

| Producer read | Compact elapsed | Bounded-view elapsed | Queued records, compact / view |
|---|---:|---:|---:|
| 256 bytes | 1.14 µs | 4.24 µs | 1,024 / 4 |
| 4,096 bytes | 2.73 µs | 5.69 µs | 64 / 4 |
| 32,768 bytes | 19.98 µs | 22.87 µs | 8 / 4 |
| 65,536 bytes | 37.30 µs | 37.54 µs | 4 / 4 |

Elapsed values are medians from 14 paired 10,000-read batches on a private
API 36 emulator, across two launches. The fixture fills the same
synthetic native loan and drains every output slice before the next
read. The compact path retains one 64 KiB scratch array and copies only
the short prefix. The view requests a fresh 64 KiB backing and copies
zero payload bytes. Full-sized control reads transfer the array in both
paths. The hosted pump and mux checks cover refusal, stale completions,
partial credit and the complete native write lifecycle.

T2632 returns a full host producer allocation after the original
final mux fragment completes its write and flush. Its weak return
identity belongs to the original scratch slot. Each slot can keep
one configured block, up to 64 KiB, under the existing producer
scratch grant. A slot already holding scratch, a retired owner,
and an unsent or discarded fragment cannot acquire a returned
buffer. Partial producer reads keep their compact copies.

Eleven paired hosted release batches used 3,600 synthetic 64 KiB
blocks and the same scheduler bytes and order. With one block
in flight, requested allocation went from 236 MB in 3,601 calls
to 65.7 kB in two calls, including the queue's first allocation.
With four queued blocks, one return slot reduced requested
allocation to 177 MB in 2,702 calls. For 4 KiB fragments, median
scheduler batch elapsed was 2.23 to 2.12 ms with one block and
38.22 to 21.90 ms with four. These timings include synthetic
producer writes and queue transitions. The bridge regression
separately verifies that the next full read allocates zero after
the original wire flush.

T2633 returns full Android producer arrays after the original
final mux fragment and its native write and flush complete.
The return receipt holds a weak reference to the original
producer. It allows one idle array of the configured block
size, up to 64 KiB per active producer, independently of
an outstanding native read. A stopped producer clears its
idle slot and rejects later returns. Short reads retain
their compact copies.

Two private API 36 app launches compared 14 paired batches
of 512 full 64 KiB blocks. With one block in the mux, array
creations including the next native read fell from 513 to two.
With four queued blocks they fell from 513 to 386. One returned
array remained idle after each drained candidate batch. At
4 KiB fragments, median elapsed was 55.94 to 25.23 ms at
depth one and 19.58 to 17.97 ms at depth four. At 64 KiB
fragments, it was 22.86 to 9.72 ms and 17.97 to 14.62 ms,
respectively. These timings use synthetic producer reads
and the actual mux queue. The hosted regression also exercises
the exact native write transaction across partial completion.

T2634 retains the accessory loopback relay. Each socket pair
uses two 64 KiB relay buffers and adds a loopback socket write
and read in each direction. The private API 36 replay verified
every byte and both relay worker exits. In 14 paired 4 MiB
per-direction trials, median elapsed was 27.20 ms through the
relay and 10.32 ms for the direct memory-stream control. Relay
workers had a median 15 combined context switches. The control
bounds the transport comparison on emulated synthetic streams.

The API 36 stock socket factory constructed an engine socket
over a descriptor-free facade and passed through a timeout
setting. Stock provider construction and timeout configuration
are preliminary observations. One historical Android accessory
driver omits a poll operation. The target vendor descriptor
still needs dedicated AOA evidence for actual read/write
deadlines, one-sided drain, and original worker and descriptor
retirement with the current authentication and admission.
[Conscrypt socket factory](https://android.googlesource.com/platform/external/conscrypt/%2B/6e6b99f7d5794545563a5953babfe793a40c5ae5/common/src/main/java/org/conscrypt/OpenSSLSocketFactoryImpl.java) [Android accessory driver](https://android.googlesource.com/kernel/common/%2B/android-trusty-3.18/drivers/usb/gadget/function/f_accessory.c#775).

T2664 retains borrowed tablet transport writes and optional bounded
payload gathering. The comparison reserved a 40-byte prefix for an
exclusively owned whole block. For eligible 16 KiB frames it copied
40 header bytes instead of 16,424 header and payload bytes. Partial
credit left the source suffix untouched and used the existing write
paths. Mixed traffic still needs gather scratch for eligible slices
without exclusive ownership. A full 64 KiB block exceeds the configured
16 KiB gather limit and uses two borrowed writes in every case.

| Exclusive payload | Frames per batch | Borrowed / gathered / headroom writes per frame | Median batch elapsed, same order |
|---:|---:|:---:|:---:|
| 64 bytes | 512 | 2 / 1 / 1 | 43.94 / 40.19 / 34.21 ms |
| 4 KiB | 512 | 2 / 1 / 1 | 6.16 / 5.82 / 5.26 ms |
| 16 KiB | 128 | 2 / 1 / 1 | 2.52 / 2.28 / 2.23 ms |
| 64 KiB | 64 | 2 / 2 / 2 | 4.08 / 3.71 / 4.92 ms |

Each cell compares 14 trials from two private API 36 app launches.
The loopback fixture used socket writes and flush, then checked every
byte and end-of-stream. Nonexclusive 16 KiB slices still used one
write under both configured strategies, with 3.14 and 2.75 ms batch
medians despite identical copies. The timings therefore include
run-to-run transport variation. The candidate reduced eligible copy
work, with no socket call reduction over gathering and 40 extra
retained bytes per reserved backing until its last user released it.
The fixture covers transport mechanics on emulated loopback.

### Wrapped tablet receive receipts (T2728)

The local tablet consumer keeps one receipt per contiguous ring span. The
comparison submitted both wrapped spans in one write-and-flush transaction.
Two private API 36 runs used the actual loopback endpoint and native worker,
with 14 paired 80-transfer batches per size and workload and exact payloads.
A wrapped batch went from 160 to 80 submissions, wakes and flushes while
using 160 socket writes in both paths. Median process allocation deltas stayed
at 98,304 B for 2 KiB transfers and 135,168 B for 32 KiB transfers.

With a draining reader, median full-transfer p95 was 173 to 71 µs for 2 KiB
and 184 to 120 µs for 32 KiB. When the peer paused between halves, first-credit
p95 was 36 µs to 3.52 ms at 2 KiB and 135 µs to 1.25 ms at 32 KiB. Stalled
2 KiB full-transfer p95 also increased, from 2.81 to 3.52 ms. The combined
receipt therefore delays early credit under backpressure. Separate receipts
keep that original progress boundary. Aligned controls used one write,
completion and flush in either case. The fixture isolates local receive
transactions from the accessory transport and remote producer.

### Android microphone recording-health polling (T2561)

The API 29 recorder-specific lookup and the current `AudioManager`
lookup both request the full active configuration list in AOSP
Android 16. The recorder-specific method selects its recorder's
port from that result. Each call therefore uses one audio-service
request in the reviewed implementation.
[Recorder monitor](https://github.com/aosp-mirror/platform_frameworks_base/blob/android-16.0.0_r1/media/java/android/media/AudioRecordingMonitorImpl.java#L115-L124)
[Audio manager](https://github.com/aosp-mirror/platform_frameworks_base/blob/android-16.0.0_r1/media/java/android/media/AudioManager.java#L5646-L5661).

Two private API 36 app launches compared 14 paired 1,000-query
batches per state. Both methods selected the same active recording
and silencing state with one or two owned recordings. Both returned
an unavailable result after the original recorder stopped with the
other still active. Median query-thread CPU for manager and recorder
lookups was 8.45 and 8.86 ms with one recording, 8.37 and 8.44 ms with
two, and 6.95 and 7.51 ms after stopping the target. The queries
used the emulator's recording service without reading audio samples.
The current session lookup remains in use. Hosted checks cover
permission loss, route observation, silencing and the stall deadline.

### Speaker PCM discard on focus loss

T2463 validates the complete frame and drains its PCM into the reader's
existing 1,920-byte stereo staging array. At that boundary it checks
focus and the epoch sampled before the first read. A discarded frame
advances the wire sequence and timestamp. An admitted frame transfers
a fresh PCM array and must still pass the queue's original epoch check.
A truncated frame fails before admission or sequence advancement.

Two private API 36 app launches compared 14 paired batches of 4,096
stereo frames per shape. The paused and stale-epoch cases avoided one
960-sample array and one audio block object per frame. Median process
allocation deltas per frame were 2,048 to zero bytes without clock
metadata and 2,048 to 32 bytes with valid metadata. Paused frames with
clock metadata took 12.20 and 9.71 µs median thread CPU per frame.
The active control took 2.34 µs with clock metadata in both runs and
2.94 to 3.69 µs without counters. The fixture used buffered records and
synthetic focus state. Hosted checks covered the actual playback loop,
short reads, invalid counters and focus epoch changes during a read.

### Corrected audio queue rendering

T2464 lets the sole Android renderer reuse one 960-sample array for
interpolated output, including a nonzero integer offset when drift
returns to zero. The first corrected block allocates 1,920 payload
bytes for that playback session. A partial write borrows the same
array until it finishes or the writer retires, and queue resets leave
the borrowed samples untouched. Aligned playback transfers the
original fully consumed PCM block.

Two private API 36 app launches generated 14 paired 2,400-tick trials
per rate. At +1,000 ppm the 2,397 outputs included 2,200 corrected
blocks. The median process allocation delta went from 5.05 MB to
0.66 MB, and median thread CPU was 77.61 and 77.26 ms per batch. At
−1,000 ppm the results were 5.01 to 0.66 MB and 78.03 to 77.36 ms.
The zero-rate control transferred all 2,397 original arrays and
reported the same 0.59 MB allocation delta in both runs. The fixture
verified every rendered sample and metadata through three synthetic
write slices. A hosted playback regression drives real partial and
zero-progress branches before checking retirement and array reuse.

T2534 resolves the contributing Android queue block and its stereo
offset once per frame. An integral sample copies its channel pair.
A fractional sample reads a second queue block only when it crosses
the boundary. The original signed scalar oracle covers 128 input
shapes including offset, phase and positive and negative drift.

Two private API 36 app launches compared 14 paired 800-tick batches
for each rate. Both paths rendered 800 blocks per batch with matching
PCM and metadata checksums. The fixture started a producer monitor
attempt while the renderer held the same monitor. Renderer timings
covered the poll inside that monitor. Producer timings included the
synchronized handoff and scheduler delay.

| Drift | Median poll interval | Median producer wait | Trial p95 producer wait |
|---:|---:|---:|---:|
| −1,000 ppm | 31.23 to 12.63 µs | 34.66 to 15.84 µs | 39.11 to 16.20 µs |
| +1,000 ppm | 30.41 to 11.41 µs | 34.09 to 13.62 µs | 38.70 to 14.13 µs |
| Zero | 0.30 to 0.38 µs | 2.84 to 2.96 µs | 2.97 to 3.08 µs |

Each entry is the median of the listed statistic across the paired
batches. The fixture uses synthetic arrivals and clocks on emulated
ART. The zero-rate control transferred aligned original arrays.

T2626 resolves interleaved channel offsets once per contributing frame.
It reads across queue blocks only when a fractional sample actually
straddles the boundary. Integral samples copy one channel span.
For a 480-frame render at +1000 ppm with an initial offset of 479 and
phase 689,347, hosted Linux perf counted median user cycles per block
of 13,264 versus 9,488 for mono and 16,672 versus 13,988 for stereo
across nine paired 100,000-block runs. Queue interpolation was isolated
from callback I/O. The first candidate still addressed a second block
on every fractional frame and was slower in both channel widths. The
identity-rate bulk copy retained its original path.

T2666 admits a matching focus epoch and inserts its speaker block under
one entry into the queue monitor. Direct callers share the same locked
insertion. An isolated API 36 ART fixture compared the original monitor
re-entry and single-entry paths over 18 paired 250,000-block batches
across two launches. Median thread CPU was 180.0 versus 185.3 ns per
receive-and-poll pair. The fixture used aligned stereo blocks and no
native writes. Focus-epoch cutoff, overflow, discontinuity and drift
reset are covered by the hosted audio queue and playback tests.

T2667 passes the renderer-owned silence samples and fresh timestamp
straight to the speaker write boundary. A private API 36 ART fixture
ran the portable output adapter against a synthetic track and reused
one silence array. Across two launches and 18 paired 250,000-block
batches per shape, median process allocation per block changed from
153.5 to 129.4 B for complete writes and from 186.8 to 162.7 B for
partial writes. Median thread CPU changed from 380.2 to 346.5 ns and
from 624.5 to 582.5 ns, respectively. The process allocation counter
includes unrelated allocations in the test process. The fixture checks
sample identity and all written sample counts. Hosted playback tests
verify fresh silence timestamps, actual queued PCM, cancellation,
focus changes and partial-write expiry.

T2559 writes each microphone PCM payload to Okio in one call. The
sending wire lazily retains 960 B for mono or 1920 B for stereo.
In a private API 36 ART fixture with an Okio 3.6.0 buffered sink and
synthetic downstream, median thread CPU changed from 17.11 to 2.66 µs
per mono block and from 33.66 to 4.83 µs per stereo block. Each shape
had 18 paired 40,000-block batches across two processes. Warmed median
allocation was zero in both variants, and both issued one downstream
write per block. The hosted oracle checks signed rounding, clipping,
sequence and timestamp retention on flush failure, and exact bytes
when the same scratch serves successive blocks.

### Speaker capture callbacks

T2555 decodes a complete PCM block from the borrowed callback bytes and
uses its private 1920 B staging array for split blocks. Two 2880 B
callbacks produced three ordered blocks with 1920 staging bytes copied
instead of 5760. With 11 paired hosted release batches per size and
an empty graph-clock receipt, median capture-and-drain time changed
from 311 to 298 ns for 1920 B callbacks, 430 to 418 ns for 2880 B, and
3.57 to 3.29 µs for 38,400 B. Fully split 960 B callbacks staged the
same bytes and took 199 versus 198 ns. The timings exclude PipeWire
dispatch and physical audio I/O.

T2556 releases the speaker capture queue after the pop and before
encoding the block. The hosted release probe measured median mean
queue holds of 122 versus 100 ns across 11 paired batches of 100,000
blocks. A separate forced two-callback overlap observed two lock
misses and one displaced pending block before the change, then zero
misses and both blocks delivered in order. The overlap fixes both
arrival points at the encoder boundary to assess the ownership
difference. It gives no production miss-rate estimate.

T2557 keeps one mutable speaker output record and writes a shared
immutable silence record when the queue is empty. The optimized loop
clears the 1945 B mutable record once before entering the loop. Each
successful audio encode overwrites the entire record. Eleven hosted
release batches of 640,000 records per workload compared a per-cycle
clear, a silence-only clear, and static silence. The median costs were
33.8, 21.0, and 21.0 ns/record with all audio, and 23.2, 16.8, and
10.6 ns with alternating audio and silence. The pure-silence path
chooses the static buffer without touching a mutable payload. These are
record preparation costs before pipe writes and pacing.

### Camera transport sends (T2622)

The tablet writes a direct codec view with one 13-byte record header
through the original owned socket channel. It advances across partial
gathering writes under the same frame deadline used for feedback.
The caller releases its original storage only after the send finishes.
Camera output from heap buffers retains the bounded 8 KiB segment path.

Two private API 36 app launches compared 14 paired loopback trials per
payload and pacing shape. A 64 KiB bulk batch of 64 packets went from
576 to 64 write calls, with median sending-thread CPU of 25.96 and
18.79 ms. For 16 bulk 2 MiB packets, calls went from 4,112 to 16 and
thread CPU from 34.27 to 7.58 ms. Paced 2 MiB batches measured 36.32
and 7.61 ms. Each gathered call passes the original payload span and
avoids one application-level copy into Okio segments. The loopback
fixture verifies exact record bytes and original channel closure on
a blocked write. Hosted camera checks exercise deadline failures and
release before the first feedback read for the production entry point.

### Camera packet receipt reads

T2623 shares one buffered camera input between the two-byte greeting
and later feedback. In a private JDK loopback fixture using Okio 3.6.0,
strace counted three successful socket reads for a coalesced greeting
and first feedback before the change, and one with the shared buffer.
With the first byte separated by an explicit peer gate, successful
reads fell from three to two. Both split cases included one would-block
read. Hosted Android fixtures check prefetched feedback, split and
rejected replies, the original timeout and owner close.

T2549 reads the complete nine-byte frame receipt before validating its
revision and status. Invalid receipts leave the packet length unread.
The five-second frame deadline still covers incomplete receipts. On
private loopback TCP, 11 paired release batches of 50,000 receipts
reduced the median successful read count from 100,003 to 50,003.
Median elapsed receipt-read time fell from 691 to 354 ns. In a separate
in-memory fixture, forced three-byte fragments changed four reads to
three and 10.0 to 9.4 ns, while one-byte fragments kept nine reads and
changed 19.3 to 20.2 ns. The comparisons exclude packet-body I/O and
receipt validation.

T2619 fills spare capacity directly when a camera packet grows. Reads
into previously initialized bytes keep the existing exact-read path.
Nine alternating release batches using in-memory Tokio input measured
first fills of 4 KiB at 124 versus 101 ns and 2 MiB at 71.5 versus
54.0 µs. An 8 B cold fill changed from 17.7 to 19.8 ns. The comparison
includes first allocation and excludes camera pipe I/O. Both paths
retain bounded capacity and deliver only complete packets.

T2550 submits the picture and six-byte H.264 delimiter as two borrowed
spans in one vectored write to the decoder's Linux child pipe. Short writes
advance both spans in order. Configuration-only packets still emit no
delimiter. Nine paired release trials per size used a private child
draining the pipe. Median writer time per packet fell from 565 to 443 ns
at 64 B, from 1.95 to 0.70 µs at 4 KiB, and from 788 to 517 µs at 2 MiB.
A traced 257-packet 64 B trial used 514 successful scalar writes before
and 257 vectored writes after. A two-packet 2 MiB trial used 66 successful
submissions on both paths. The benchmark excludes decoding.

T2668 retains the current camera feedback lock scope. A hosted
prototype sampled each due frame outside the lock and revalidated
peer, revision, receipt, close and cadence before commit. Five forced
interleavings rejected stale samples. In nine paired batches on
separate pinned cores, median batch control p95 stayed at 40 ns over
2500 competing reads, while uncontended due observations increased
from 244.5 to 250.4 ns over 120,000 observations per batch. With
unpinned threads the median batch control p95 changed from 180 to
50 ns, but outside-lock p95 was higher in three of nine pairs. The
fixture uses the actual sampler and artificial control contention.
Production keeps its 750 ms sample interval and two-sample hysteresis.

T2551 keeps one exact SPS and its validated rewrite per decoder
connection. The fixture retains 55 heap bytes at the cache's high-water
mark. Both SPS spans together are capped at 8192 B, and the connection
drops them at retirement. Only a cache miss needs the 4096 B rewrite
scratch. Eleven paired hosted release batches measured 604 versus
33 ns per packet for one repeated SPS, 606 versus 599 ns for alternating
SPS headers, and 13.0 versus 13.5 ns for packets without SPS. An isolated
FFmpeg 6.1.1 libx264 stream with a 30-frame GOP had four SPS in 120 packets,
with three exact repeats. Normalization took 54.8 versus 34.6 ns per
packet on that stream and produced byte-identical output. Android encoder
repeat frequency varies with the source codec.

T2596 keeps sparse Android touch IDs and their ten host slots in
admission order. Two fixed ten-element integer arrays remain with
the translator. A release snapshots the original slot order in a
local integer so a refusal that clears assignments during a callback
cannot alter the remaining releases.

On HotSpot 21 the isolated assignment-and-cancel loop allocated
64, 240 and 568 B per gesture for one, three and ten contacts.
The primitive storage allocated zero after construction in the
same loop. Each median covers ten paired batches of 300,000
gestures. Two private API 36 app launches also compared the
full translator's exact messages and timestamps, including
11 attempted contacts and synchronous clearing during release.
Median time in 14 batches of 500 synthetic gestures was 372 to
340 µs for one contact, 152 to 122 µs for three, 291 to 262 µs for
ten and 255 to 245 µs for 11. The full gestural timings include
Android event reads and JSON. The isolated HotSpot allocation
measurement excludes those shared operations.

T2597 reads each tool type once per Android MOVE pointer and
keeps the result through palm release, historical samples and
current samples. The regression counts 16 tool reads before
and three after for a finger, an eraser with history and a palm.
Releasing a palm still precedes every contact event, and a
callback can immediately disable later pen events. Synthetic
events wider than the packed representation retain the same
classification and ordering through direct per-pointer reads.
[Android input dispatcher pointer-count validation](https://android.googlesource.com/platform/frameworks/native/%2B/android-17.0.0_r1/services/inputflinger/dispatcher/InputDispatcher.cpp).

Two private API 36 app launches compared exact wire messages
and timestamps. In 14 paired batches of 300 synthetic gestures,
median elapsed was 657 to 605 µs for one finger, 323 to 309 µs
for ten fingers, 266 to 253 µs for three mixed contacts with pen
history, and 686 to 662 µs for ten mixed contacts with palm
rejection. The timings include JSON and the hosted callback.

T2726 encodes typed touch samples directly as the existing JSON text. The
control lock still orders admission, queue accounting and synchronous refusal.
The touch record uses only ASCII field names and JSON numbers, so its UTF-8
size equals its character count. Android's numeric formatting preserves
signed zero and the prior handling of nonfinite readings.

Two private API 36 app launches compared 14 paired 1,200-turn batches for
one, three and ten synthetic contacts with a competing monitor user. The
immediate-drain workload sent 1,200, 3,600 and 12,000 ordered records per run.
Median monitor-entry-to-return p95 was 83.60 to 25.24 µs, 32.68 to 16.10 µs,
and 118.46 to 40.93 µs respectively. Process allocation deltas were 1.54 to
0.59 MB, 4.78 to 1.87 MB, and 15.96 to 6.28 MB, using 14, 13 and 14 pairs
with usable allocation-counter deltas. An 8 KiB stalled queue refused at
the same boundary and the two paths had identical admitted text digests.
These timings include the synthetic monitor and admission callback. Hosted
control tests separately exercise actual queue accounting and cancellation.

T2598 prepares render acknowledgement text and its UTF-8 byte
count before acquiring the control lock. The current connection
and render receipt still gate ordered admission under that lock.
The hosted tests check escaped decoder text, omitted fields,
unsigned sequences, byte-exact capacity and refusal retirement.

Two private API 36 app launches compared 96 exact before-and-after
wire records. Across 18 paired batches of 12,000 acknowledgements
for each shape, median measured serialization and sizing inside the
lock went from 13.91, 4.43 and 6.98 µs to about 44, 42 and 44 ns for
no decoder, a plain decoder name and an escaped Unicode name.
The probe retains a minimal admission callback inside the lock.
It excludes a WebSocket send and any competing input.

An isolated HotSpot 21 replay using Android's JSON classes and
Okio 3.6.0 measured 787 to 199 B, 1009 to 658 B and 2143 to
2042 B allocated per acknowledgement for the same three shapes.
These are thread-local allocations across 12 paired batches
of 150,000 acknowledgements. The ART allocation counter also
includes process activity and is retained as supporting evidence.

T2599 validates a video packet's length and type in the four-byte
header buffer before allocating frame storage. The reader retains
one connection-owned backing array. Consumers borrow its admitted
payload synchronously until the next read. An input over the protocol
cap or an invalid packet type cannot trigger frame growth.

In a private API 36 ART replay, the idle backing went from 512 KiB to
zero. A 33-byte configuration left 49 B and a startup sequence up to
32 KiB left 48 KiB, compared with 512 KiB before in both cases. The
small sequence made three growth allocations instead of zero. The
1 MiB startup and large-then-small controls both retained 1.5 MiB
and went from one to two growth allocations. In 14 paired batches
per profile, median process-wide ART allocated bytes per large
startup fell from 2.11 to 1.58 MB and median elapsed per startup
changed from 532 to 487 µs. The replay compares exact admitted packet
bytes. Allocation counters include the probe and emulator run timing
does not measure physical transport or decoder latency.

T2601 retains direct socket reads for the video length and type.
A private API 36 loopback replay compared a 4 KiB input buffer
with direct large-body reads. In 14 paired batches, median calls
to the underlying socket input changed from 720 to one for 240
liveness packets, 290 to 192 for 96 8 KiB frames, and 253 to 265
for twelve 1 MiB frames. Median elapsed per batch changed from
8.39 to 4.59 ms, 3.77 to 4.98 ms and 16.55 to 13.97 ms,
respectively. The large-frame elapsed ranges overlapped and
both included runs above 400 ms.

In both app launches, invalid lengths and unknown types stopped
the direct socket path after four and five bytes, respectively.
The buffered path fetched all 4096 queued bytes before either
rejection. This violates T1040's requirement to reject headers
before reading their payload. These are Java socket input calls
on emulator loopback. The hosted reader suite also retained its
partial input, liveness and packet-boundary checks.

T2718 keeps peak backing storage until the video reader closes.
The measured candidate waited for 240 complete frames at most
one-quarter of the current capacity. The next admitted frame could
reduce the backing to 64 KiB or 1.5 times the observed small-frame
peak, whichever was larger. Configuration and liveness packets did
not advance the window. A frame larger than the shrink target canceled
the shrink at the original synchronous borrow boundary.

Two private API 36 app launches checked all admitted bytes for each
960-frame stream. The candidate reduced final backing from 1.5 MiB
to 64 KiB after a single 1 MiB frame, with one shrink and no regrowth.
Large frames every 120 or 240 frames and 512 KiB frames every 129
produced no shrink. A 600-frame interval added one 1.5 MiB regrowth
and two 64 KiB shrink allocations while lowering average backing from
1.5 MiB to about 803 KiB. In the warmed candidate with reduced
per-frame dispatch, median elapsed over 14 batches went from 0.66
to 1.40 ms per 960-frame stream at that interval. The median large
read increased from 47 to 286 µs. With only 4 or 8 KiB frames,
backing and growth matched, while median elapsed increased from
0.64 to 1.16 ms and median batch read p95 from 0.49 to 1.36 µs.
A 120-frame window also repeatedly shrank and regrew at 240-frame
intervals. A 480-frame window kept more storage after one large
frame. The replay covers synthetic inputs in ART without physical
transport or decoder timing.

T2417 resolves the Android camera transform uniform once when the
scaler links its EGL program. A new scaler resolves its own uniform.
A missing transform fails initialization and retires the program.
Uniform locations are fixed through one successful program link.
[OpenGL ES 2.0 specification, section 2.10](https://registry.khronos.org/OpenGL/specs/es/2.0/es_full_spec_2.0.pdf#page=45).

The private API 36 EGL replay drew 12 synthetic frames on each of
three freshly opened contexts in two app launches. Each of the 72
before-and-after frame pairs had identical RGB bytes. Transform
lookups went from 12 to one per program. The replay measured lookup
counts, with actual camera capture timing outside this scope.

T2618 sends one changed camera SPS with borrowed packet spans on
either side. The normalized packet owns the replacement header
until its final write. It assembles a bounded contiguous packet
when several headers change, retaining the original order and
packet cap. The 64 KiB regression fixture requested 65,540 bytes
before the change and 29 bytes with the new path.

In seven paired hosted runs of a real Tokio pipe, one changed SPS
in a 64 KiB packet reduced median normalization CPU from 1.95 to
0.82 µs and complete write elapsed from 14.60 to 13.62 µs. At 1 MiB,
normalization changed from 31.16 to 13.00 µs and complete write elapsed
from 246.60 to 219.89 µs. The 64 KiB pairs had 300 successful submissions
and 150 partial submissions per 150 packets. The 1 MiB pairs had 680
successful and 640 partial submissions per 40 packets. Allocation,
copy and write results apply to the synthetic feed. The permanent
tests also check mixed start codes, multiple SPS records and exact
AUD order through partial vectored and scalar writes.

T2628 keeps one correction table per camera decoder, keyed on exact
gamma bits and strength. Full input metering and smoothing still run
as applicable on each frame. On x86-64 the decoder's inline brightness
state grew from 40 to 304 B with no added allocation. Eleven paired
50,000-frame hosted release batches at 640×360 measured settled Manual
metering at 1.80 µs versus 31.3 ns per frame with 50,000 cache hits.
Varying Auto metering took 5.14 versus 5.13 µs with one hit in 50,000
frames. Off remained near 21 ns. These timings exclude pixel writes.

T2669 retains direct center-grid sampling. A hosted Rust 1.100.1
fixture compared stored row and column offsets and a bounded row-slice
iterator across six geometries, including 160×120 and 1920×1080 with
nonuniform shadows. Both candidates returned identical meter values
and were slower in all six configurations across nine paired
20,000-frame batches. At 160×120, direct sampling took 2.09 µs versus
2.22 µs with offsets and 2.65 µs with row slices. At 1920×1080, the
corresponding medians were 3.51, 3.58 and 4.19 µs. Offsets added 400 B
of retained state per decoder on x86-64. The fixture measures metering
alone. The hosted oracle separately checks exact samples and smoothing.

T2629 retains the camera frame pool's first-fit scan. Rotating after
each success eliminated 80 failed uniqueness checks in 160 rolling
720p frames at 16 slots, but median elapsed copy and selection time
rose from 23.5 to 65.7 µs per frame. Starting at the last successful
slot took 64.7 µs. With no held reader the rotating scan took 68.8
versus 21.5 µs. The separate pinned Linux perf comparison counted a
median of 1047, 2743, and 2903 user cache-miss events per rolling frame
for first-fit, rotating, and last-success respectively. All candidates
dropped zero frames while a slot remained free and drained every frame
when saturated. The hosted lease test exercises all 15 admitted slot
counts and confirms exact frame consumption and immutable held frames.

T2554 keeps exact quarter-turn column offsets for luma and reuses a
second table across both chroma planes. Geometry is fixed for the
transform's lifetime. Only a change in effective source-column order
regenerates the tables. Four unchanged frames built two tables instead
of 12 in the hosted fixture. Retained x86-64 heap storage changed from
10,240 to 2424 B at 1280×720, from 15,360 to 3636 B at 1920×1080, and
from 5760 to 4320 B at 720×1080 portrait. Nine paired release batches
of fixed quarter turns were near 197 versus 197 µs at 720p, 442 versus
444 µs at 1080p, and 221 versus 211 µs for portrait. Separate pinned
perf runs counted about 1.01 versus 1.06 million user cycles at 720p
and 2.28 versus 2.24 million at 1080p. These measurements include
sampling and frame exchange. The table change reduces retained bytes
and repeated offset generation across the tested geometries.

T2553 samples rotated planes in 32×32 tiles with a 256 B stack array
on x86-64. The frame exchange and exact inverse coordinates follow the
existing placement contract. Nine paired release batches with luma
correction measured median 720p quarter turns at 209 versus 159 µs
and 1080p at 464 versus 354 µs. A copy-back probe representing fixed
destination storage took 229 versus 178 µs at 720p and 509 versus
406 µs at 1080p. Five paired pinned Linux perf samples of the current
exchange path at 1080p counted 2.44 versus 1.86 million user cycles
and 35,794 versus 19,121 cache-miss events per frame. The tested
8×16 and 16×32 tiles were slower than 32×32 at both larger sizes.

T2576 observes the last latency report boundary while recording an
encoded packet and checks elapsed time after publication. A due check
revalidates the authoritative boundary under the mutex before taking
the report. The hosted probe's 250,000 ordinary packet reports
removed 250,000 follow-up lock acquisitions. Across 11 paired
batches, uncontended time stayed near 41 ns per packet. With a
matched second thread performing 250,000 reads under the same mutex,
combined elapsed time changed from 82.2 to 68.6 ns per packet. The
probe models contention and excludes video I/O.

T2526 returns one optional video packet from each Annex B and IVF
read. It keeps parsed-header progress distinct from EOF and rejects
multiple pictures before delivery. The packet's existing media storage
and retention charge are independent of this result. The ordinary Annex
B fixture went from two heap allocations to one. Warmed VP9 IVF went
from three to two. The hosted slow-consumer replay delivered 87,381
minimum-size pictures one at a time with 262,160 versus 174,779 heap
allocations and 38,800,014 versus 5,245,710 requested bytes. Median
single-session CPU time across three runs changed from 2.73 to 2.61
µs per picture. The replay excludes capture and encoding.

### Native encoder output reads

T2565 keeps the 32-byte slot controls in the raw ring's 64 KiB control
region. The probe used one control per cache line in the isolated
64-byte layout. At eight slots it occupied 512 instead of 256 bytes
inside the same mapping. The native producer used
the actual acquire and publish operations over an owned Unix socket. A
synthetic consumer checked each slot's sequence and pixels at acquire
and final release, then retired its original slot. Each of the 28
conditions ran five paired 20,000-frame trials. Conditions covered two
through eight slots, immediate or maximum delayed release, and cores on
the same or different processor cache complexes.

| Consumer placement and release | Slot counts faster with 64-byte controls | Median elapsed ratio, 64 / 32 | Median demand-fill ratio, 64 / 32 |
|---|---:|---:|---:|
| Same complex, immediate | 3 of 7 slot counts | 1.027 | 1.052 |
| Same complex, delayed | 6 of 7 slot counts | 0.965 | 1.483 |
| Different complex, immediate | 4 of 7 slot counts | 0.963 | 1.120 |
| Different complex, delayed | 2 of 7 slot counts | 1.004 | 1.129 |

The elapsed ratios are medians across the seven slot counts, using
median elapsed time per frame within each count. The Zen 4 demand-fill
events count same-complex L3 or another core's L2, or cache fills from a
different complex on the same NUMA node, according to placement. These
are process-wide traffic measurements. They include the test's frame
and socket activity, so they cannot identify fills on an individual
slot-control address. [Linux perf Zen 4 counter definitions](https://github.com/torvalds/linux/blob/v7.0/tools/perf/pmu-events/arch/x86/amdzen4/cache.json)

T2653 keeps one scale-one kernel per frame. A span-level prototype used
portable conversion below either 128 or 256 pixels and called the
AVX2 span routine above the threshold. The 1918×1080 probe used 538
chroma rows with clipped starts and ends. It measured caller CPU over
seven 200-frame trials in each case on an AVX2 host. Each cell gives
BGRA / RGBA median microseconds. Complete output bytes matched the
forced portable result in all 420 trials.

| Dirty region shape | Automatic | Portable | AVX2 | Per-span 128 | Per-span 256 |
|---|---:|---:|---:|---:|---:|
| Wide row in every 12 | 108.45 / 96.85 | 109.67 / 97.07 | 95.70 / 87.24 | 91.73 / 83.50 | 93.64 / 84.49 |
| Alternating wide and narrow rows | 269.46 / 259.24 | 371.65 / 345.40 | 271.23 / 261.63 | 270.88 / 257.15 | 270.75 / 258.96 |
| Two spans per row | 262.25 / 256.63 | 306.10 / 308.65 | 266.10 / 256.32 | 258.72 / 255.46 | 265.52 / 258.26 |
| Three spans per row | 319.02 / 338.05 | 386.53 / 412.57 | 308.21 / 330.49 | 323.02 / 349.51 | 326.09 / 336.37 |
| Narrow rows | 40.09 / 45.55 | 40.14 / 45.11 | 43.94 / 49.57 | 40.90 / 44.95 | 40.58 / 44.45 |
| Wide rows | 520.31 / 666.78 | 701.93 / 871.71 | 529.27 / 664.74 | 529.13 / 652.11 | 529.18 / 667.08 |

The 128-pixel prototype improved seven of the twelve shape and pixel
order pairs versus automatic dispatch. The largest gains came when
infrequent wide rows were mixed with many narrow rows. The
three-span case retained better AVX2 timings with a single dispatch.

T2654 keeps the 262,144-source-pixel conversion cutoff. A probe used
the exact scheduling code at `4c509ba3` and compared half and double
that cutoff. It covered scales 1–4, 1280×720 and 1920×1080 source modes,
dense and two-in-twelve-row synthetic damage, and limits of four and
eight workers. Six paired 80-frame trials per setting matched output
hashes and respected the worker limits. The table shows ratios to the
current cutoff. Each value is the median across the four combinations
of geometry and worker limit, using each combination's median trial
result.

| Scale | Half cutoff, sparse p50 / p95 / CPU | Double cutoff, sparse p50 / p95 / CPU | Half cutoff, dense p50 / p95 / CPU |
|---|---:|---:|---:|
| 1 | 0.703 / 0.730 / 1.106 | 1.320 / 1.343 / 0.995 | 0.981 / 1.124 / 1.029 |
| 2 | 0.793 / 0.931 / 1.182 | 1.171 / 1.145 / 0.885 | 1.033 / 1.220 / 1.022 |
| 3 | 0.904 / 1.049 / 1.303 | 1.188 / 1.235 / 0.909 | 1.011 / 0.937 / 0.986 |
| 4 | 1.143 / 1.192 / 1.470 | 0.994 / 1.090 / 0.880 | 1.030 / 1.046 / 0.979 |

CPU covers the whole process, including coordination. In a separate
stress replay, four modes alternated before each of 80 conversions,
with automatic worker selection. At an eight-worker limit, the
baseline started a pool 80 times, with median trial p95 of 655 µs
and CPU of 588 µs per conversion including the mode switch. The
half cutoff started it once, with p95 262 µs and CPU 276 µs. At
a limit of four, both the baseline and half cutoff started the pool
once. This compares rapid mode changes in a hosted fixture. The
stationary sparse improvements at scales 1 and 2 consumed more CPU,
and the lower cutoff raised the measured tail for dense input at
three of four scales.

T2655 keeps ordered row measurement. Both alternative measurements
used the conversion code at `4c509ba3` with its per-pool cumulative
weights and final job boundary. One prototype visited set bits in
nonzero 64-bit words. The other only bypassed empty masks. Both
matched the baseline row count, width, split flag, and every cumulative
entry in 131,670 clipped-range checks each, including a partial final
word with set padding bits. The final job retains the exact trailing
rows. The candidates added no persistent scratch.

With a 540-row mask and four configured workers, median caller CPU
for measurement alone was 244 versus 75 ns on empty masks, 292 versus
92 ns on sparse masks, and 605 versus 497 ns on dense masks with word
iteration. At one-in-three row density it rose from 319 to 348 ns.
The empty-only candidate measured 256 versus 43 ns on empty masks and
619 versus 709 ns on dense masks. These figures are medians of seven
paired 40,000-measurement trials.

The complete 1920×1080 scale-one conversion used nine pairs per
shape and configured worker count. All output hashes and job counts
matched. Elapsed and process CPU below include worker coordination.

| Shape and worker limit | Baseline elapsed / CPU | Word iteration elapsed / CPU |
|---|---:|---:|
| Empty, 1 | 0.231 / 0.231 µs | 0.029 / 0.029 µs |
| Empty, 4 | 0.270 / 0.270 µs | 0.069 / 0.069 µs |
| Sparse, 1 | 8.29 / 8.28 µs | 7.79 / 7.79 µs |
| Sparse, 4 | 8.26 / 8.27 µs | 8.26 / 8.23 µs |
| Dense, 1 | 531.22 / 530.98 µs | 520.39 / 520.25 µs |
| Dense, 4 | 236.66 / 543.08 µs | 246.75 / 536.34 µs |

The full replay also included one-in-three masks and the original
null-mask path. The sparse gains were concentrated in work
measurement, with mixed results during full conversion. The
existing scheduling implementation stays in use.

T2566 skips visibly busy raw-ring slots before attempting to acquire
one. The successful acquire still uses compare-exchange with acquire
ordering. A hosted GCC 13.3 fixture measured nine paired 500,000-scan
batches at 2, 4, 6 and 8 slots. With all eight slots busy, failed
compare-exchanges fell from four million to zero per batch and median
thread CPU from 13.24 to 7.16 ns per scan. With only the last slot
available, attempts fell from four million to 500,000 and time from
12.49 to 6.69 ns. An immediately free first slot took one successful
attempt and about 2 ns with either path. This measures fixed occupancy
on local memory. The hosted shared-capture fixture checks that a
consumer release makes the original slot eligible without touching
adjacent busy slots.

T2567 writes full invalidation spans directly in producer-owned
raw-ring metadata and keeps the existing mask range update. The new
spans discard both prior gaps. In a hosted GCC 13.3 fixture with 1080p
metadata, median CPU for eight partially dirty slots fell from 9.77 to
2.13 µs. Eight clean slots went from 3.22 to 2.12 µs, while eight
already-full slots went from 3.22 to 2.17 µs. These are medians from
nine paired 5000-invalidation batches, including clock probes and
excluding initial-state setup. The fixture matched exact masks and
spans at 2, 4, 6 and 8 slots. Hosted capture verifies partial tail
bytes, saturated spans and no writes to the pixel mapping.

T2616 allows up to 8 KiB of read-ahead per native encoder worker.
After a large packet has drained that buffer, the next packet's header
and payload read directly from the child pipe. The reader accounts
each processed packet against Tokio's cooperative budget so buffered
delivery still yields to control work. Nine paired release trials per
size used an owned Linux pipe. At 64 B the median read-and-copy time
fell from 800 to 342 ns per packet. At 64 KiB it changed from 11.46 to
11.61 µs, while the always-buffered candidate took 13.13 µs. A traced
257-packet 64 B trial used 514 reads before and four after. At the
protocol's 8 MiB minus four byte limit, a traced two-packet trial used
260 versus 259 reads. The read-ahead buffer adds at most 8 KiB of
retained staging. Each delivered packet still holds its own backing.

T2570 attempts a nonblocking capture receive before waiting for
readiness. Inherited capture sockets must explicitly be nonblocking.
The stop signal is checked before each receive and before handing
off its packet. On an owned Linux packet pair, nine paired 50,000
packet batches at depth 32 took a median of 1.58 versus 1.27 µs per
send and receive. The queued 128-packet trace removed 128 readiness
polls and kept 128 successful receives. For 128 deliberately idle
arrivals, both paths used 128 blocking polls and 128 successful receives.
The new path also issued 128 immediate receives that found no data.
These measurements isolate the packet transport from capture.

### Shared encoder input

T2523 skips the worker's initial private planes for shared input. Across
15 alternating pairs of fresh processes the isolated libavutil 1080p
startup probe reported 3,133,568 versus zero AVBuffer payload bytes.
Median process peak RSS was 7,868 KiB in both cases. Unwritten storage
need not become resident. T2523 checks the empty header before the first
lease. T418 encoded real shared input with libx264. T787 matched the
FIFO and shared VAAPI bitstreams, keyframe flags and decoded colors on
both local render nodes at 128×128, 1280×800 and 1282×802. Both VAAPI
paths still upload pixels from the CPU.

T2524 releases the worker's own reference before packet draining on
both success and failure. With a two-slot C producer, one queued picture
and one extra FFmpeg reference, the producer had no free slot. Before
the change, retrying after dropping the extra reference still failed.
Afterward the first retry succeeded and the next publish was refused,
preserving the two-slot bound. In one traced run, the producer acknowledged
reuse 629 µs after the original publication acknowledgement, including the
intentional hold and tracing overhead. This checks event order only.
The send-after-EOF test also recovered both slots. Codec references still
control final release.

T2571 changes only the lifetime of the AVFrame header. Interposing
`av_frame_alloc` on T418's two-read shared input fixture counted three
calls before and one after, including the initial header in both runs.
The test retained the same C producer and slot count. Each lease still
requires its own AVBuffer. The T2571 regression checks header identity,
metadata reset and an independently retained previous image.

T2617 keeps the existing automatic selection for shared raw input.
Five paired replays per render node drove the in-process H.264 VAAPI
Baseline profile at 1280×800 and 60 fps, with two conversion threads.
Each run measured 60 packets between equal warm-up and cooldowns.
All ten pairs gave identical complete H.264 streams across FIFO and
shared input. The table shows medians across the runs.

| Node | Median frame age, FIFO / shared | Trial p95 frame age, FIFO / shared | Process CPU, FIFO / shared |
|---|---:|---:|---:|
| RX 6600 XT | 3.51 / 3.37 ms | 4.65 / 5.60 ms | 0.56 / 0.57 s |
| Radeon 610M | 4.70 / 4.23 ms | 9.54 / 10.41 ms | 0.78 / 0.62 s |

Frame age starts at synthetic capture and ends when the encoded
packet is ready. Process CPU includes the producer and encoder.
Every measured shared frame sampled one busy slot of four at
publication. In a separate RX 6600 XT trace, 122 FIFO raw writes
carried 187,392,000 bytes. Shared transport used 246 control writes
and 23,616 socket bytes including setup and releases, with raw pixels
in the mapped slots. The VAAPI adapter uploads CPU pixels in both
cases. Shared input reduced raw transport bytes and had higher trial
p95 frame age on each adapter.

A client-only lifecycle replay on both nodes encoded exact output at
128×128 and 1282×802. It held an original sealed frame through Stop,
old codec closure and remapping. Releasing it could not free a new
slot while all four successor slots were held. The original producer
settled through EOF and wait; a fresh child and native context encoded
and stopped independently. Display capture and installed sessions
were outside the fixture.

### FIFO and shared replay on the updated encoder

The standalone encoder benchmark now uses the production submit and drain
operations. It borrows the packet for recording and optional transmission.
T2260 checks measured output and timing order. T793 compares encoded and
decoded bytes for both 64×48 and padded 66×50 inputs with 123 frames each.

On Linux, `scripts/benchmarks/shared-encode.py` ran five alternating
FIFO/shared pairs at 1280×800 and 60 fps with two conversion threads, one
libx264 worker and affinity to CPUs 4, 6, 8 and 10. The FIFO had 4 MiB
capacity. Shared input used four slots. Each trial measured 120 frames
between 60 warmup and 60 cooldown frames. All ten complete 240-frame
streams had the same 1,361,374 bytes. The table shows medians of five
trial quantiles per mode using nearest ranks, in milliseconds.

| Interval | FIFO p50 | Shared p50 | FIFO p95 | Shared p95 |
|---|---:|---:|---:|---:|
| Synthetic capture to packet | 4.228 | 3.749 | 5.005 | 4.689 |
| Conversion complete to input ready | 0.529 | 0.026 | 0.788 | 0.053 |
| Input ready to packet | 3.391 | 3.462 | 3.986 | 4.137 |

The last pair had a higher shared p95 (5.928 ms versus 5.353 ms FIFO).
The first pair had a slightly higher shared p50. This compares two input
modes on the same updated code. It does not isolate a single change or
measure desktop capture, USB, decoding or rendering. Automatic selection
stays limited to the existing eligible libx264 configuration.

### Native libx264 worker comparison

The December 17 Linux replay used the release adapters at `067dbfcd`. Its
external benchmark copy changed the encoder worker argument, which the
standalone benchmark then fixed at one. Its historical `workers` field
counted the two conversion threads.
Each requested encoder count matched the H.264 user-data thread count in
all six runs for that setting. The six repetitions used all permutations
of 1, 2 and 4. Each process used CPUs 4, 6, 8 and 10, shared input,
1280×800 at 60 fps, quality 18 and 60,000 kbps. Each trial measured frames
60 through 119 between 60 warmup and 60 cooldown frames.

| libx264 workers | Capture to packet p50 | p95 | CPU ms/frame | Measured bytes | YUV PSNR | Luma PSNR |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 4.148 ms | 4.371 ms | 5.17 | 336,007 | 53.15 dB | 55.83 dB |
| 2 | 2.727 ms | 3.562 ms | 5.36 | 339,537 | 53.15 dB | 55.84 dB |
| 4 | 2.497 ms | 2.993 ms | 5.67 | 310,296 | 52.93 dB | 55.00 dB |

Latencies are medians of six trial nearest-rank percentiles. CPU is the
median process-tree user plus system time reported by GNU time over all
180 frames, including producer, startup and teardown. At each setting the
six full bitstreams had identical SHA-256 digests. FFmpeg decoded one per
setting. PSNR uses pooled squared error over the 60 measured pictures
against the moving gradients converted with the integer equations from
`host/tests/conversion_test.c`, peak 255. YUV weights each 4:2:0 sample
equally. Measured bytes cover the same 60 pictures.

Two workers reduced median latency by 34% with about 4% more CPU. Four
saved another 0.23 ms at the median with a larger luma error. This synthetic
test excludes Android rendering. It does not establish the live selection
criteria in [Software encoder worker capacity](video-codecs.md#software-encoder-worker-capacity).
The external runs are in `worker-sweep.WkmVf2FI` under the local evidence
directory below, with analysis scripts `worker-summary.py`,
`worker-allplanes.py` and `worker-psnr.py` in its parent.

The native and USB replay commands now accept independent
`--conversion-workers` and `--encoder-workers` values from 1 to 128.
Their defaults are 30 and 1, respectively. Each report records both
requests and an effective encoder count from H.264 user data, or
`null` when the prefix does not provide it. A FIFO/shared pair must report
the same requests and effective count. T793 checks x264's SEI independently
alongside encoded and decoded equality. T2260 exercises an encoder request
of two with a conversion request of one through the native wrapper.

The generated native replay repeated the six permutations without editing
its generated source. It used the same geometry, rate, affinity and
60-frame timing window with both shared input and a 4 MiB FIFO. All 36 trials
reported the requested encoder count, also seen in their SEI. For each
setting, the 12 complete streams were byte-identical across both modes.
Measured sizes and pooled PSNR reproduced the historical values above.
The table shows median trial latency and process-tree CPU in milliseconds.

| libx264 workers | Shared p50 | Shared p95 | Shared CPU/frame | FIFO p50 | FIFO p95 | FIFO CPU/frame |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 3.632 | 5.282 | 5.000 | 4.540 | 6.148 | 6.111 |
| 2 | 2.685 | 4.406 | 4.861 | 3.429 | 6.115 | 6.194 |
| 4 | 2.921 | 4.672 | 5.833 | 3.460 | 5.022 | 6.083 |

Two workers had the lowest median latency in both modes in this run.
These results apply to the synthetic Linux path. Physical USB measurements
require a separate run.

### VAAPI upload wrapper reuse (T2610)

The encoder keeps a fresh AVFrame wrapper per VAAPI upload. A reusable
wrapper prototype released its upload reference after the call completed.
A second upload reused the wrapper address while an independent reference
kept the first surface's original data and metadata. The probe checked
both surfaces after pool drop. Forced native acquisition failure returned
an error and allowed the same wrapper to accept the next frame.

Allocation and free took a median 48.81 ns of caller CPU per header
versus 27.59 ns for resetting one header across nine paired 500,000-call
isolated trials. In real VAAPI uploads, the smaller header cost had
mixed results. Each cell is median caller CPU / elapsed per upload
over seven alternating pairs on Mesa 26.3.2 and FFmpeg 6.1.

| Owned render node and frame | Fresh wrapper | Reusable wrapper |
|---|---:|---:|
| renderD128, 64×64 | 12.11 / 52.17 µs | 11.95 / 66.07 µs |
| renderD128, 1280×800 | 128.55 / 142.20 µs | 126.30 / 140.52 µs |
| renderD129, 64×64 | 11.49 / 45.05 µs | 11.52 / 44.63 µs |
| renderD129, 1280×800 | 130.02 / 286.48 µs | 137.38 / 197.35 µs |

The 64×64 trials timed 300 uploads per run. The larger trials
timed 80. The production test selection passed for both adapters,
including native encode and retained-surface readback. The encoder
may retain frame data after submission, independently of the caller's
wrapper. [FFmpeg encoder submission contract](https://ffmpeg.org/doxygen/6.1/group__lavc__decoding.html).

### VAAPI upload pool depth (T2611)

The current VAAPI encoder retains its four-surface upload pool.
Private Mesa 26.3.2 probes on both render nodes tested configured
pools of two, four and eight surfaces. Each admitted exactly that
many simultaneous frames and refused further acquisition before the
oldest surface was released. Releasing it made that same surface
available for a new frame. All other held frames remained readable
with their original pixels after dropping the pool owner. The
original render descriptors closed after the final frame dropped.

For 1280×800 uploads, cold DRM-client residency was 7,648 KiB GTT
and 6,168 KiB VRAM for each pool in this snapshot. The table shows
each client's residency with the pool filled. Duplicate descriptors
for a single DRM client are counted once. These observations cover
the client, including driver scratch.

| Render node | Pool size | Held GTT | Held VRAM |
|---|---:|---:|---:|
| renderD128 | 2 | 12,696 KiB | 14,372 KiB |
| renderD128 | 4 | 14,196 KiB | 18,472 KiB |
| renderD128 | 8 | 17,196 KiB | 26,672 KiB |
| renderD129 | 2 | 14,744 KiB | 12,324 KiB |
| renderD129 | 4 | 20,744 KiB | 16,436 KiB |
| renderD129 | 8 | 29,744 KiB | 24,652 KiB |

Five 70-upload batches per combination exercised controlled depths
1, 2, 4 and 8. Requests above capacity refused predictably. With
four held frames and four or eight slots, median upload p95 was
191 or 195 µs on renderD128 and 950 or 1,084 µs on renderD129.
Thirty-six separate 180-frame encodes at the current H.264 settings
matched one exact complete H.264 digest per adapter across all three
pool sizes and FIFO/shared input. This separates the actual current
codec profile from synthetic deeper retention. Device-loss acceptance
requires a dedicated render node and an authorized loss-and-restart
fixture. [FFmpeg hardware pool contract](https://ffmpeg.org/doxygen/6.1/structAVHWFramesContext.html).

### Display and camera DMA checks

The connected EVDI output was on the platform device `evdi.0`. The two
render nodes were on separate PCI devices. Blent registers a CPU pointer
through `evdi_buffer`. Its update path restores the cursor, grabs damaged
pixels and draws the cursor again. No equivalent exportable producer was
established for this virtual output. On December 17 a read-only DRM probe
of the platform node found PRIME import and export capability. The active
CRTC reported an XR24 1280×800 framebuffer. GETFB2 returned no object
handle under the normal user identity. The advertised capability alone
cannot supply the live pixels. The checks below used isolated images.

T2522 exercised libva DRM PRIME_2 on Mesa 26.3.2. Each GPU passed four
same-adapter NV12 round trips, using separate and composed layers at
130×66 (pitch 256) and 1920×1080 (pitch 2048). Each export held one
object. The RX 6600 XT at 03:00.0 used modifier `0x0200000018601b03`.
The Radeon 610M at 08:00.0 used `0x020000000401b03`.

The probe filled each visible byte with `(31*x + 5*y + 23*plane) % 251`
using byte columns and plane-local rows. It uploaded once with
`vaPutImage`, synchronized the source, exported read-only, imported on the
same display, synchronized and read back with `vaGetImage`. All visible
bytes matched. It destroyed the import, closed the exported descriptors
and destroyed the original surface in that order. This does not establish
cross-adapter support, hidden-copy counts or fencing through codec release.

A separate FFmpeg conversion test used opaque full-range 130×66 BGRA.
For each 2×2 block at block coordinates (i,j), RGB was (19i, 27j, 7(i+j))
modulo 256. The filter was
`hwupload,scale_vaapi=format=nv12:out_color_matrix=bt709:out_range=limited:out_color_primaries=bt709:out_color_transfer=bt709,hwdownload,format=nv12`.
Compared with the integer equations in
`host/tests/conversion_test.c::reference_block`, each adapter differed on
11,997 of 12,870 bytes, with maximum absolute error 31. This particular
filter chain fails exact color equivalence. The production path keeps the
existing conversion and upload. T2538 still requires an appropriate source,
equivalent conversion and final-use synchronization.

#### Direct GPU conversion into VAAPI (T2522, 2026-12-17)

`scripts/benchmarks/vaapi-dmabuf.c` uses one render-node fd for GBM
and VAAPI. A GLES 3 shader draws a synthetic linear DMA-BUF, then two
integer shader passes sample it at crop origin (2,4). They write directly
into the R8 and GR88 layers of the encoder input exported via PRIME_2
with explicit modifiers. No CPU pixel upload is issued. One hardware
frame stays owned across GL completion, H.264 submission, drain to EOF,
codec destruction and VA synchronization. Only then does the verifier
download the input and compare every visible byte against scalar BT.709.

| Input per GPU | Visible size | Mismatches per GPU | H.264 packets per GPU |
|---|---|---:|---:|
| Original block pattern AR24 | 130×66 | 0 / 12,870 | conversion only |
| Per-pixel pattern AR24 | 130×130 | 0 / 25,350 | 1 |
| Per-pixel pattern AR24 | 1280×800 | 0 / 1,536,000 | 1 |
| Per-pixel pattern XR24 | 1280×800 | 0 / 1,536,000 | 1 |

Both the RX 6600 XT and Radeon 610M matched. The encoder rejected
the short case on the RX 6600 XT (minimum height 128), so both adapters
use it as a conversion check. The comparison covers encoder input,
not decoded lossy output. Each failure ends the disposable process
without reusing uncertain resources. No device loss, repeated frame
reuse, implicit driver copy count or live performance claim is covered.
The production encoder still uploads CPU pixels.

With the Linux development headers and libraries installed, run once
per node from the project root.

```sh
cc -std=gnu11 -O2 scripts/benchmarks/vaapi-dmabuf.c -o /tmp/blent-dma-probe \
  $(pkg-config --cflags --libs gbm egl glesv2 libdrm libva-drm libva libavcodec libavutil)
/tmp/blent-dma-probe /dev/dri/renderD128
```

A Dec 18 client-only T2522 replay kept one H.264 context and one
four-surface pool per series, with depth one and no B-frames. Each
node ran 24 frames at 130×130 and 24 at 1280×800. The source alternated
linear AR24 and XR24 and changed its RGB values every frame. All 96
frames per control had the original PTS and matched every visible
input byte after VA synchronization. The immediate release control
used one surface and made 23 reuses per series. Holding two completed
readers used three distinct surfaces and made 21 reuses per series.
Their retained color data still matched when they were released after
newer submissions, and the final two held readers remained verifiable
after the encoder drained and closed.

The fixture used render nodes only. Its reads back to CPU are verification
operations. The application issued no CPU pixel upload for this path.
Qualification still needs attributable hardware transfer evidence for
driver staging and an authorized loss-and-restart fixture on a dedicated
node. The observed reuse is scoped to these same-adapter layouts and
healthy client contexts.

For T2531, Linux reported Blent Front and Rear on video20 and video21
with v4l2loopback 0.15.3 loaded. The upstream
[0.15.3 buffer request path](https://github.com/v4l2loopback/v4l2loopback/blob/v0.15.3/v4l2loopback.c#L1542-L1553)
accepts MMAP and rejects other memory types. No queue state was changed.
T2621 should compare direct filling of dequeued MMAP buffers with writes
on an isolated loopback device, retaining ownership until dequeue or
confirmed shutdown. Blent's current decoder still supplies CPU bytes.

Local measurements, probe sources and verification logs are under
`/backups/disk2/blent-work/opt-1d973916.9kHzaRva/`.

### FIFO pacing and publication

T2520 used 32 controlled bursts with a 16 ms period. Each started with
one ready picture and published three replacements at 5 ms intervals.
All 32 selections used the last picture, aged 1 ms at the deadline.
The original claim chose the first (16 ms at that deadline). No lease
was busy during any simulated wait. T274 and T324 separately stall an
actual lease immediately before I/O, exercising bounded retirement and
rejection of obsolete frames. These are controlled clock checks.

T2519 sends six simulated cursor moves in one synchronous EVDI dispatch.
The previous code converted each move. The regression counts one conversion
and one FIFO write, including the final white pixel and the restored old
background. The writer received the final callback timestamp in the same
mock clock tick, without waiting for another display event. Mode publication
and direct callback handling remain immediate. Shared capture already
aggregates changes before publishing.

T2913 moves that one conversion from the end of each dispatch to the
publication deadline that shared capture uses (T2911): at once when a read
period has passed since the previous FIFO frame, otherwise at the next read
deadline. In an injected-clock run of the production dispatch and capture
tick at 60 FPS, 16 single-move batches spread over 7.5 ms after a published
frame produced no conversion until the deadline and then one, showing the
last position with that batch's timestamp; the previous code converted 16
times. One batch per millisecond for a simulated second produced 60
conversions instead of one per batch. A move after an idle period was
converted by its own iteration. Capture-thread CPU with a real 1000 Hz
pointer was not measured.

### Scale-three box conversion (T2517)

On Dec 17, seven alternating portable/automatic pairs per workload used
1280×800 rotating inputs, 128 frames per run and CPUs 2–5. All 56 pairs
across scales 3 and 4 matched checksums. Scale 3 full-frame median run p50/p95
fell from 193.315/217.432 to 33.895/41.851 µs with AVX2. Median p50 for a
64-pixel square, narrow strip and distant damage fell from 4.128, 8.116
and 2.165 to 1.253, 3.196 and 0.902 µs respectively. The scale 4 full-frame
control measured 126.946 and 23.515 µs p50. These are host conversion times.

### RugKing USB worker trials (T2676)

Dec 17, physical RugKing Pad 2 Pro, c2.unisoc.avc.decoder, USB ADB reverse.
The shared producer and native worker benchmark above used identical moving
1280×800 gradients at 60 fps, two conversion threads, quality 18, 60000 kbps
and CPUs 4,6,8,10. Worker orders were 124, 241, 412. First-frame SEI confirmed
each budget. All 2,700 frames received a render acknowledgement, zero drops.
Medians of three runs use frames 61–240 per run for steady measurements.
Times in ms include the return trip from the render callback. The first ACK
starts at host worker launch. Decoder setup is separate.

| Workers | Capture to ACK p95/p99 | Packet to ACK p95/p99 | First ACK | Decoder setup | ACK fps | CPU ms/ACK | Peak RSS MiB | Bytes/180 frames | First / steady PSNR dB |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 21.153/22.617 | 17.712/18.614 | 114.274 | 309.510 | 59.993 | 3.483 | 73.555 | 1042233 | 54.093/53.126 |
| 2 | 21.317/24.420 | 18.278/20.295 | 105.371 | 296.696 | 59.949 | 3.596 | 75.695 | 985081 | 54.111/53.002 |
| 4 | 21.938/24.793 | 18.524/22.197 | 116.337 | 293.220 | 59.927 | 3.652 | 80.266 | 966577 | 54.152/52.903 |

Worker process CPU and RSS sampled every 25 ms include replay bookkeeping
and exclude the producer. Identical stream hashes within each budget allowed
one FFmpeg decode per budget for PSNR over YUV420 samples against the source
pattern. Neither alternative cleared the selector's p95 or quality improvement
threshold. Four also exceeded the 2 ms p99 regression allowance. Keep one
as the native automatic default and preserve manual choices. These trials
isolate the encoded stream through Android rendering. Desktop capture,
full selector negotiation and optical display latency remain outside this test.

### SSSE3 scale-two box conversion (T2944)

Measured 23 December 2026 on an AMD Ryzen 9 7945HX with GCC 15.2.0,
`-O3 -std=c11`, one conversion thread pinned to one CPU, performance governor.
Other builds were running (load average about 8 of 32 threads). Cells are the
median of seven trials, each the p50 of 64 frames, with the trial range in
brackets. The harness is `scripts/benchmarks/conversion.c`; its last argument
selects the SIMD policy. Output checksums matched for all policies.

| Source, scale 2 | Damage | Portable | SSSE3 | AVX2 |
|---|---|---:|---:|---:|
| 1920×1080 | Full | 1242.8 µs [1220.3–1268.6] | 310.9 µs [307.2–312.0] | 259.6 µs [256.2–262.1] |
| 1920×1080 | One chroma row in 64 | 23.1 µs [22.7–23.5] | 5.8 µs [5.7–6.0] | 5.0 µs [4.9–5.1] |
| 3840×2160 | Full | 5339.5 µs [5249.4–5397.5] | 2189.7 µs [2147.4–3215.4] | 2101.8 µs [1816.4–2820.8] |
| 3840×2160 | One chroma row in 64 | 82.8 µs [81.7–86.6] | 21.1 µs [20.5–21.3] | 17.6 µs [17.1–17.9] |

This CPU supports AVX2, so these rows compare code paths. They do not establish
the gain on a CPU without AVX2.

### Automatic conversion capacity (T2518)

Dec 17 Linux, ten interleaved runs per policy with a 30-participant ceiling.
Median initial pool setup fell from 533.52 to 45.66 µs at 1280×800.
Live worker stack reservations (pthread attributes, excluding caller and
libc caches) went from 232 MiB to 24 MiB, then 8 MiB at 640×480 and back
to 24 MiB on return. The eager pool stayed at 232 MiB. Resizing now costs
34.82 and 56.66 µs respectively versus under 0.1 µs with a fixed pool.

| Mode in order | First conversion µs, eager / Auto | Median run p95 µs, eager / Auto |
|---|---|---|
| 1280×800 | 108.35 / 105.65 | 92.70 / 80.41 |
| 640×480 | 49.07 / 73.39 | 52.51 / 60.80 |
| 1280×800 | 102.10 / 115.78 | 88.42 / 86.31 |

Each phase used a full dirty mask and 100 steady conversions after the first.
Allocation and capture were outside timing. The gain is startup and reserved
memory. Small-mode tails increased in this sample.

### Quarter-turn shadow correction (T2552)

Eight alternating pairs of 60 release frames on CPU 4, 1920×1080 dark
pattern, automatic metering at 100% strength. Median run p50/p95 in µs
for full correction then transform versus sampling with the same curve
were 933/949 versus 471/484 at 90°, 934/947 versus 472/482 at 270°
and 516/520 versus 513/519 at 0°. Final frame hashes matched per angle.
Input reset was outside timing. The quarter turns map 606×1080 active
luma samples instead of 1920×1080. Metering still sees the original image.

### Camera tab visibility (T2541)

Linux release test `t2541_hidden_frames_skip_conversion_until_fresh_return`
polled the live status task with the same 1080p input at 201 ms of simulated
time between frames. Each block contained 24 fresh frames. Thread CPU per
poll including allocation instrumentation was 1.21 and 0.77 µs in the two
hidden blocks versus 853.80 and 789.76 µs visible. The 48 hidden polls
allocated zero thumbnail-sized buffers and published no previews. All 48
visible polls allocated and published previews. Streaming status and expiry
remained active throughout. Explicit preview sinks remain enabled.

### Encoded slot prototype (T2612)

Keep the production pipe. Linux sealed slots eliminated one payload copy
but increased CPU and latency for the RugKing stream. The experiment ran
on the host, using all 300 packets of the first one-worker T2676 recording.
The synthetic large-packet control improved p95 but used more CPU.

| Input | Transport | Ready p50/p95/p99 µs | Through CRC p95 µs | Combined CPU µs/packet |
|---|---|---|---|---|
| Tablet replay | writev + exact read | 15.26 / 18.50 / 26.85 | 20.36 | 26.87 |
| Tablet replay | sealed slot | 34.29 / 43.14 / 55.33 | 49.57 | 56.77 |
| 64 × 1 MiB | writev + exact read | 388.52 / 561.78 / 1307.45 | 745.59 | 683.25 |
| 64 × 1 MiB | sealed slot | 405.26 / 522.40 / 996.96 | 726.55 | 831.34 |

Medians across ten alternating pairs on CPUs 4,6. Both Python paths
use a parent request and a separate producer process. Ready time starts
before the request and ends with a validated payload or read-only mapping.
The next measurement includes touching all bytes for a CRC32 comparison.
CPU includes process setup and cleanup. This isolates the Linux mechanisms
and includes Python overhead. It does not measure Tokio, USB or decoding.
Payload traffic counts explicit kernel boundary copies from packet lengths,
excluding headers, allocation zeroing, page faults and CRC reads. The pipe
copied 3,503,346 bytes per tablet run versus 1,751,673 for one producer write.

The parent charges a whole 8 MiB memfd per grant, up to 24 MiB including
two prior reader leases. It seals size before transfer. The producer adds
write and final seals and closes its descriptor before replying. The parent
checks sequence, framing, seals and extent. A failed transfer stops and reaps
the worker before credit returns. A retained view blocks lease closure, and
exhausted credits reject admission. No backing is recycled. This synchronous
experiment assumes a cooperating worker or observable exit and explicit
cancellation. A wedged live worker still needs external interruption.
Production adoption and direct codec allocation (T2613) remain blocked.

Run `taskset -c 4,6 python3 scripts/benchmarks/measure_encoded_slots.py FILE`.
FILE concatenates each big-endian u32 payload length, one key flag byte
(0 or 1) and the packet. The replay used ffprobe packet sizes and flags.
The framed input SHA-256 was
`4795006b416c261d2271e7eaa133d31afebca6e04e970f44d7268b1879f719e0`.

### Repeated damage (T2678)

On Dec 17, 12 alternating pairs of 128-frame replays at 1280×800 on CPUs
8–11 compared 84ea90fb with the changed damage merge. Median marking time
for an 8×800 strip fell from 1.864 to 0.701 µs and median CPU per iteration
from 13.399 to 12.184 µs. Full-frame marking fell from 2.074 to 1.052 µs.
Two distant 16×64 patches still took about 3.2 µs to convert. All 60 paired
final checksums matched across five scale-one workloads.

### Small native mode changes (T2679, 2026-12-17)

Same host, GCC -O3, 1280×800 → 640×480 → 1280×800, full dirty masks,
30-participant ceiling, 12 shuffled blocks per affinity with six transitions
per variant per block. Median of 72 small-mode p95 values (100 steady frames
each), two → four participants including caller, was 56.20 → 34.91 µs
unrestricted and 52.86 → 30.31 µs on CPUs 8–11. Three took 44.00 and
38.58 µs respectively. Pinned median first conversion fell 49.68 → 30.16 µs
and pool transition 31.64 → 0.04 µs by retaining the four-participant pool.
Pinned process CPU per steady conversion rose 91.40 → 95.38 µs. Two extra
worker stacks stay reserved at 640×480. Auto still respects startup affinity,
row count and successful thread creation. No change to sparse work,
manual requests or scaled modes. These measure host conversion only.

### Interruptible idle output (T2680, 2026-12-17)

RugKing Pad 2 Pro, synchronous AVC, separate debug probe with uninstrumented
decoder sources, 84ea90fb vs candidate. Six batches of five idle retirements
per build, alternating order after the first pair. A 320×180 PRIVATE
ImageReader stayed owned until cleanup. With staggered waits, release request
through confirmed retirement took 35.69 → 10.41 ms median and 57.40 →
12.41 ms p95. Render thread schedstat CPU fell 7.52 → 2.64 ms/s and
timeslices fell 31.42 → 10.36/s over the requested sample intervals.
Timeslices are a scheduling proxy, not a count of hardware wakeups.

The empty native wait requests 10 ms. With submitted and released picture
counts balanced, an empty result permits an interruptible wait up to 200 ms
outside the native borrow. Successful picture submission and retirement wake
it. A codec that drops a picture may continue polling. The balance never
authorizes release. Driver delays can still extend retirement.

Two USB runs per build replayed the same 300 AVC access units at 1280×800,
60 fps with 320 ms gaps every 75 frames including startup. Both builds
returned 600/600 render acknowledgements. Per-run decoder p95 was
12.11 and 11.90 ms before, 11.75 and 11.71 ms after. This checks resumption
on that decoder only. The installed display resumed with its original routes.

### Encoded slot pregrant (T2681, 2026-12-17)

Same 300 recorded packets and affinity as T2612. With the new
`--fps 60` option the producer accepts one grant before waiting for
simulated packet availability. A shared timestamp per packet starts
the handoff measurement in the child. Request-to-ready also includes
the wait and grant. Both modes retain the previous two leases during
handoff. Verification compares every packet's size, key flag and CRC.

| Median over ten runs per transport | Pipe | Sealed |
|---|---:|---:|
| Unpaced request to ready p95 (µs) | 14.07 | 33.89 |
| Paced availability to ready p95 (µs) | 107.38 | 204.79 |
| Paced availability through CRC p95 (µs) | 117.87 | 217.39 |
| Paced request to ready p95 (ms) | 16.75 | 16.78 |
| Paced combined CPU (µs/packet) | 132.34 | 208.19 |

The starts and scheduling conditions differ between rows. Compare
transports within rows. Pregrant still lost after moving setup outside
the availability interval. A separate single-fd packing experiment
also failed to improve unpaced p95 (34.13 → 35.75 µs, 40 runs per build).
Keep the production pipe. These Linux Python timings do not establish
a native crossover. No writable sharing or recycled backing was introduced.

#### Native control for T2681

An isolated C probe reproduced the synchronous request protocol on Linux
using GCC -O3, CPUs 4 and 6, 20 runs per transport and input in ABBA
order. It kept the previous two packets alive. Each shared request charged
a fresh 8 MiB memfd, size seals, SCM_RIGHTS delivery, pwrite, final seals,
close before reply and parent validation of ticket, header, seals and extent
before read-only mapping. Each pipe request used writev and exact reads
into a new allocation. Both checked CRC32 on every packet. The probe
included child setup, final reap and timing output in combined CPU.

| Input | Transport | Median run p95 ready (µs) | Through CRC p95 (µs) | CPU (µs/packet) |
|---|---|---:|---:|---:|
| 300 tablet packets | Pipe | 12.29 | 13.99 | 13.21 |
| 300 tablet packets | Sealed | 27.43 | 30.65 | 33.40 |
| 64 × 1 MiB | Pipe | 610.24 | 790.18 | 623.19 |
| 64 × 1 MiB | Sealed | 529.98 | 790.36 | 798.10 |

The large-packet advantage at map time disappeared after reading all
bytes. Neither input justified switching the production transport.
This success-path control is separate from the benchmark's fault tests
and from production Android latency. The source, raw measurements and
summary script are in `/backups/disk2/blent-work/gains-84ea90fb.NRzV3OEm/`
as `slot-native.c`, `*.native` and `nstat.py`.

## Single-session performance review, December 17, 2026

This section records the pre-optimization baseline. References to current
paths and proposed work here describe that revision. See the optimization
checks above for subsequent changes.

These are isolated Linux measurements of `84475be0` on a Ryzen 9 7945HX.
No tablet, live display, USB endpoint, camera device or GPU was exercised.
The benchmark variants ran outside the checkout. CPU frequency and other
system activity were uncontrolled. Times below describe the measured stage
only. They cannot be added to predict display latency.

Start with work that avoids touching bytes altogether. The measured cases
favor skipping unused previews (T2540), proving an identity luma map
(T2529), and avoiding an old-frame copy when another reference exists
(T2609). For encoded display data, test T2411 and T2602 together. A faster
scanner alone leaves the multi-slice copy in place.

### Camera datagram sender allocation experiment (T2648)

The research camera replay still emits one immutable `bytes` object per
datagram. A candidate packed the header, payload and unchanged authentication
tag into one owned `bytearray`. The emitted bytes matched at all four tested
picture sizes, and independently retained datagrams kept their contents after
the generator finished.

On Linux with CPython 3.12.3, 24 interleaved pairs per size measured generation
and Python allocation peak in separate passes. For the 2 MiB picture with
1,821 fragments, the candidate lowered streaming peak from 5,285 to 4,254 B,
raised median generation time from 3.472 to 4.117 ms, and added 43,704 B when
every datagram was retained. At 576 B it increased both streaming peak and
generation time. The measured allocation savings did not justify using the
candidate in the replay sender.

### Camera datagram receiver allocation experiment (T2649)

The research receiver retains copies of authenticated payloads. Two candidates
used bounded views during authentication and either copied the payload or
kept a read-only view of the incoming datagram. Both preserved the replay
results and isolated mutable fixture buffers before retaining their contents.

On Linux with CPython 3.12.3, nine matched runs per workload at four picture
sizes gave equal replay results. With eight 2 MiB pictures in the reassembly
window and 17,488 reordered and duplicate datagrams, the original retained
18,199,496 B in Python allocations at the end of insertion. A retained view
raised that to 23,152,560 B and increased median CPU from 3,058 to 3,254 ns per
datagram. Using views only during authentication saved 518 B at peak and
raised median CPU to 3,141 ns per datagram. The original receiver keeps the
lower measured cost across a full window.

### Camera socket replay buffer experiment (T2650)

A reusable `readinto` buffer replaced one payload allocation per packet with
one allocation sized for the largest fixture packet. It produced the same
completion counts and retained the byte, length and truncated-input checks.

On Linux with CPython 3.12.3, the replay receiver read 40 equal-sized packets
from an isolated sender process over a stream socket pair. Ten alternating
pairs per size measured receiver CPU separately from the sender. The candidate
increased the measured Python allocation peak by 520 B at all four sizes.
Median receiver CPU rose from 207 to 241 µs per run for 17,856 B packets and
fell from 15.830 to 11.984 ms for 2 MiB packets. The existing reader remains
the benchmark path because the candidate changes measured receiver cost in
both directions without lowering peak memory.

### Camera latency clip mapping (T2651)

The Linux camera latency replay maps its completed private clip read-only.
It closes the mapping after the original decoder has finished or been
retired. The 64 MiB input cap and access-unit offsets still apply.

Ten alternating pairs on CPython 3.12.3 used a synthetic clip at the cap.
Median startup including the access-unit scan fell from 51.89 to 43.93 ms.
Median peak RSS was 89,104 KiB for both paths. At the end of the scan, median
anonymous proportional memory fell from 78,320 to 12,780 KiB as the input
pages moved to file-backed storage. Six pairs using stock FFmpeg 6.1.1 at
640×480 produced the same hashes for 30 decoded frames in each run, with
median paced wall times of 980 ms for copied input and 977 ms for mapped input.

### RGB quality comparison buffers (T2644)

Two reusable `readinto` buffers produced the same RGB metrics as exact `read`
calls and rejected the same truncated and surplus input. On Linux with
CPython 3.12.3 and NumPy, ten pairs of 24-frame comparisons reduced median
peak RSS from 79,240 to 76,158 KiB while raising median CPU time from 165 to
184 ms. The Python-traced allocation peak stayed near 36.9 MB. The benchmark
retains exact `read` calls for the lower measured multi-frame CPU cost.

### RGB quality error reduction (T2645)

RGB comparisons now subtract and square channel differences in reusable
64-row blocks. The reduction counts every sample, including the last partial
block, and preserves exact integer squared errors before calculating MSE and
PSNR. In ten matched pairs of 24 frames on Linux with CPython 3.12.3 and NumPy,
the 64-row candidate kept the same quality report and reduced median CPU time
from 154 to 101 ms. Median Python-traced allocation peak fell from 36.9 to
10.7 MB. The 8-, 32- and 128-row candidates also matched the original report.

### Camera processing

At 1920×1080 with bright luma cycling through 160–235, Auto started at
gamma 1 and stayed there. The default 40% strength rebuilt a lookup table
and rewrote all 2,073,600 luma bytes per frame. The zero-strength control
kept metering and smoothing but skipped those steps. Each output matched
the entire original YUV420 frame in all 2,688 of 2,688 calls across both
sizes and settings.

| Frame size | Auto at 40% | Auto at 0% |
| --- | ---: | ---: |
| 1280×720 | 238.8 µs | 4.4 µs |
| 1920×1080 | 519.7 µs | 3.9 µs |

These are medians of seven trial medians, 96 calls per trial, alternating
setting order on CPU 4. T2529 concerns skipping an identity mapping with
the user's strength intact. Dark scenes and transitions can require the
full correction. The zero-strength run is a cost reference. A shortcut at
40% still needs validation.

`CameraPreview::from_yuv420` took 816.2 µs at 1280×720 and 858.9 µs at
1920×1080. Trial medians ranged from 815.6 to 1182.3 µs and 858.7 to
859.5 µs respectively. This includes allocation and conversion, excluding
destruction and upload. Each input byte was its index modulo 251. All
1,344 of 1,344 results had the expected 640×360 shape and 921,600-byte
length. The probe did not check colors. Each size ran seven trials of
96 calls on CPU 4, using the median of the seven middle samples.

At the time of this measurement, the CLI dropped its preview receiver at startup. The status task still
built previews on fresh frames, spacing them at least 200 ms apart.
The GUI kept a receiver even when the camera tab was hidden. T2540 and
T2541 cover those distinct demand signals. Separately, each of the two
output jobs owns a black frame. At 1080p a shared immutable frame would
remove one 3,110,400-byte payload allocation (T2545).

Separately, `common/benches/camera_transform.rs` measured 500.6 µs per 90°
turn and 149.2 µs per 180° turn at 1920×1080 without mirroring. Each is the
median of five 60-frame means on CPU 4. The quarter turn includes a scratch
copy, scaling, rotation and padding. T2424 and T2530 need separate attribution.

### Annex B scanning

T2515 compared `annex_b_offsets` with a reusable `memchr` 2.8.1
`memmem::Finder` for `00 00 01`, extending the start back one byte when the
preceding byte was zero. Both produced identical ordered start and header
offsets for all 120 generated packets and all 88,573 strings of length 0–10
over bytes 0, 1 and 2, including incomplete trailing headers.

| Input per scan | Current | Finder |
| --- | ---: | ---: |
| H.264, mean per packet | 42.53 µs | 1.10 µs |
| 16 KiB of repeated `00 00 01 41` | 4.94 µs | 20.53 µs |
| Six bytes, one four-byte prefix | 1.15 ns | 9.20 ns |

FFmpeg 6.1.1 encoded 120 frames of `testsrc2` at 1920×1080 and 60 fps
using libx264, two threads, ultrafast, zerolatency, CRF 18 and GOP 60.
FFprobe packet lengths partitioned 9,010,251 bytes. Each trial scanned the
stream 16 times, the dense control 256 times and the tiny control 100,000
times. Values are medians of seven trial means per input with alternating
order on CPU 4. Rust 1.100.1 optimized both probes. Timing excludes finder
construction, checksumming, packet assembly and delivery. Keep a short and
dense input control when comparing search strategies.

### Where encoded packets still copy

FFmpeg decoded 120 of 120 frames from the generated stream. Of its
120 packets, 118 contained two non-IDR slices and the other two contained
parameter sets and IDR slices. The 118 packets accounted for 8,768,610
of 9,010,251 encoded bytes. Each had a first slice followed by a
continuation. The layout inventory used FFprobe boundaries, Annex B start
codes and the first bit of each slice payload.

At `84475be0`, `AnnexBPacketizer::complete_packet` takes the allocation
only for an exact-sized ordinary single slice without pending prefix data.
The 118 two-slice packets therefore enter assembly even with exact-sized
reads. This is a byte count inferred from the code and packet layout.
It does not measure allocator or memory bus traffic. T2602 needs a
complete-picture validation pass before transferring unchanged bytes.
Keep the existing rejection of a second picture and charge all retained
capacity through the last reader. T2603 separately covers rewritten
keyframes where the output order can differ.

T2603 sizes a complete Annex B key picture from at most 16 validated
NAL spans. It builds the bounded output with the normalized parameter
sets first, followed by prefix and picture bytes in source order. The
incremental assembler handles cross-packet prefixes and layouts outside
the complete-picture plan. Each published frame owns its backing and
retains its immutable configuration until the last reader releases it.

A hosted optimized comparison used 11 paired batches of 120 synthetic
pictures per shape. For a 64 KiB key slice with 64 KiB of SEI and
replaced parameter sets, reallocations fell from 121 to zero per batch,
requested bytes from 47.70 MB to 15.75 MB and explicit copies from
23.60 MB to 15.74 MB. Median thread CPU was 0.60 and 0.52 ms per batch.
A cross-packet 256 KiB prefix used the incremental assembler in both
runs, at 0.55 ms per batch. With a missing parameter set the median was
1.01 ms in both runs. These timings isolate assembly from encoding.

One 120-packet 1280×800 libx264 stream matched all four key pictures and
116 ordinary pictures byte-for-byte, including sequence, configuration
and key flags. The ordinary packets incurred zero explicit assembly
copies and zero reallocations in both runs.

T2606 retains contiguous AV1 data and repeats the saved sequence only
when a key temporal unit omits it. The production parser inspected 480
IVF units from FFmpeg 6.1.1 libaom clips with the realtime Blent settings
and GOPs of 3, 15 and 30. All 56 key units carried their own sequence.
Clips covered motion at 64×64, 320×192 and 1280×800 and static bars
at 1280×800. The sample triggered zero sequence insertions.

A forced missing-sequence fixture compared the current splice with a
bounded view holding the delimiter and body in one backing and the
saved sequence in another. A 1 MiB body moved 1,048,580 bytes after its
delimiter in the contiguous splice, plus the 34-byte sequence copy.
The resulting contiguous allocation had 2,097,164 bytes of capacity.
The view retained 1,048,616 bytes including the sequence and moved no
body bytes. Through 80 writes per size on an owned Unix socket pair,
both paths needed one vectored call per record. Forced short writes
preserved one wire length and the delimiter, sequence and body order.
Retaining a backing also retained its complete charge. A refused
charge released the candidate unit when dropped.

The spliced path requested 167.8 MB over 80 one-mebibyte test joins,
including 80 reallocations. The view requested 6.4 kB of backing
metadata in the same interval. Both excluded the preallocated input
and preloaded sequence. The two-backing representation was 56 bytes
against 24 bytes for a single packet view. Stock sampled units never
needed a splice, and the synthetic joined units saved no socket calls.
The current join behavior remains exercised by the stock decode hash,
available-sequence fallback and fragmented stream checks.

### Synchronous decoder slot input (T2665)

The tablet keeps reusable heap staging for synchronous codec input.
A private API 36 app replayed H.264 IDRs of 538,799 and 1,794,317
bytes through the production heap reader and the benchmark-only
`ChannelPacketReader`. Both filled actual `c2.goldfish.h264.decoder`
slots through the production queue boundary. Across two launches,
six frames per run and 14 pairs per case, both paths matched the
expected output timestamps and sampled decoded bytes for 672 output
frames. Every original codec completed its own drain and release.

| IDR size and link | Receiver CPU per batch, heap / direct | Sampled peak managed heap increase, heap / direct | Median slot hold, heap / direct |
|---|---:|---:|---:|
| 538,799 B, bulk | 2.47 / 1.57 ms | 1.38 / 0.57 MB | 1.02 / 2.05 ms |
| 538,799 B, paced | 3.82 / 3.54 ms | 0.88 / 0.09 MB | 1.01 / 37.61 ms |
| 1,794,317 B, bulk | 4.81 / 3.26 ms | 4.53 / 1.83 MB | 1.05 / 2.26 ms |
| 1,794,317 B, paced | 7.13 / 5.01 ms | 2.84 / 0.15 MB | 2.06 / 45.83 ms |

Paced trials delayed each of 16 payload chunks by 2 ms. Heap values
are sampled process deltas after submissions. Reusable payload
staging reached 808,206 and 2,691,483 bytes for the two sizes. Direct
input saved receiver CPU and staging, and kept the native slot
borrowed while the paced socket finished. The owned loopback fixture
measures transport and codec input, with separate hosted checks for
prefix admission, incomplete payloads, deadlines, cancellation and
reader retirement.

### Encoded storage charge admission (T2528)

The host retains the mutex that guards each backing's storage charge. On a
single producer, a packet normally checks an already charged configuration and
reserves storage for its new payload. Both single-assignment candidates cost
more in that paired admission control.

| Admission on one thread | Mutex baseline | Standard OnceLock with initialization mutex | Mutex baseline | once_cell 1.21.4 |
| --- | ---: | ---: | ---: | ---: |
| Established charge | 3.65 ns | 2.11 ns | 3.63 ns | 1.05 ns |
| Established configuration plus fresh payload | 26.24 ns | 30.42 ns | 26.51 ns | 27.93 ns |
| Allocate and charge a fresh backing | 24.65 ns | 30.50 ns | 24.89 ns | 27.25 ns |
| Backing metadata on x86-64 | 32 bytes | 40 bytes | 32 bytes | 32 bytes |

These are median CPU times per admission across seven paired optimized
Rust 1.100.1 batches for each candidate and shape, using synthetic 64-byte
configuration and payload views. The paired admission includes creating and
dropping the payload backing. In the four-thread established-charge control,
summed CPU time fell from 114.25 to 2.17 ns per call for OnceLock and from
116.54 to 1.12 ns for once_cell. Corresponding wall time per call fell from
30.46 to 0.79 ns and from 31.31 to 0.40 ns. These contention runs exercised
the storage boundary in isolation.

The permanent storage tests cover concurrent same-budget admission at exact
capacity, retry after a refused first charge, rejection by a competing budget
without reserving from it, and release at the final backing owner's drop.

T2614 keeps the payload and full charge under one shared backing
owner. A media view records only its current range and a reference
to that owner. Its x86-64 inline size went from 40 to 24 B. Cold
creation plus the first clone of a 512 B exact-capacity payload
requested 584 B in three allocations before and 592 B in two
after. With 64 KiB of original capacity the same operation kept
three allocations and requested 32 B more for backing metadata.

In ten paired hosted release batches of 800,000 operations on
bytes 1.11.1, median clone/drop went from 12.24 to 2.47 ns and
nonempty slice/drop from 12.09 to 2.47 ns for exact-capacity
backing. Empty slice/drop remained near 2.5 ns. The first
nonempty slice preserves the original pointer and adds zero
allocations. Native FFmpeg tests cover retained payloads across
encoder retirement and final budget release. Both local VAAPI
adapters passed their native encoder test selections.

### Overwriting retained FIFO input

The native worker reads aligned FIFO input directly into the encoder's
planes. It keeps writable planes and allocates fresh private planes when
the codec still holds a reference. The retained frame keeps its pixels and
color metadata. The next frame receives the current NV12 color description
and a new timestamp when submitted. Padded rows have a separate staging cost.

The historical T2609 probe compared the prior
`av_frame_make_writable` path, which copied retained pixels, with the
fresh allocation now used by the worker.

| 1920×1080 NV12, prepare and overwrite | Prior detach by copy | Fresh planes when retained |
| --- | ---: | ---: |
| Exclusive input | 43.57 µs | 43.61 µs |
| One extra reference | 91.79 µs | 44.00 µs |

The isolated GCC 13.3.0 `-O3` probe used libavutil 58.29.100, CPU 4,
32-byte alignment, prebuilt planes and seven trials per condition,
alternating implementation order. Each trial had 16 warmups followed by
96 timed calls. Values are medians of trial medians. Replacement dropped
the worker reference, allocated new buffers and set color fields before
overwriting. Cloning the reference, checking results and dropping the old
reference were outside timing. All 3,136 refills including warmups
preserved the expected visible bytes and four color fields, as did all
1,568 retained originals. A separate AddressSanitizer and UndefinedBehaviorSanitizer
run with leak detection reported no errors. The timings cover allocation,
detach and overwrite. FIFO reads, codec retention frequency, failure paths
and end-to-end latency require separate measurements.

### Shared encoder callback storage (T2572)

The shared input still gives each FFmpeg buffer its own boxed lease. A
prototype stored that lease in a reserved slot of the original mapping.
Its final callback took the lease out before publishing the slot as free.
Both versions retired exact sequences when two generations' buffers were
released from different threads. Returning an allocation error from
`av_buffer_create` unwound the rejected lease and left the header's previous
buffer intact. These checks used real FFmpeg references and private sealed
memfds. [FFmpeg buffer ownership contract](https://ffmpeg.org/doxygen/6.1/group__lavu__buffer.html).

| Measure | Boxed lease | Reserved callback slots |
|---|---:|---:|
| Rust allocations per 100,000 callback lifecycles | 100,000 | 0 |
| Rust allocation bytes per 100,000 callback lifecycles | 8,000,000 | 0 |
| Median caller CPU per lifecycle | 1.538 µs | 1.536 µs |
| Median process CPU per frame in shared encode replay | 4.556 ms | 4.500 ms |

The callback probe ran nine alternating pairs on CPU 16. The replay ran
five alternating pairs at 1280×800 and 60 fps, with two conversion threads
and one x264 worker. All ten complete encoded streams matched. The
allocator counts cover Rust requests after setup. FFmpeg still allocates
native buffer references.

On x86-64 the box costs 80 bytes per active slot and is freed by its
callback. The prototype adds 16 bytes to the mapping owner and reserves
88 bytes per slot until the mapping retires. At four slots that is 368
retained bytes versus up to 320 bytes in active boxes. The caller CPU
difference was small across the callback runs. The production box keeps
the native callback as the direct owner of each lease.

### Encoder packet receiver admission (T2578)

Packet publication still samples the receiver count before recording ACK
intent, then rechecks it before charging the video budget and changing IDR
state. The permanent churn test retires the original last receiver
between those steps. The first observation still records ACK intent.
The queue consumes no bytes and raises no IDR demand for the retired
viewer.

| Hosted replay | Current two count reads | One count read | One read under the membership lock |
|---|---:|---:|---:|
| No receiver | 114.85 ns | 114.60 ns | 118.25 ns |
| One receiver | 158.55 ns | 150.93 ns | 154.81 ns |

These are median caller CPU times per packet from nine 200,000-packet
batches per configuration on CPU 16. The replay used the actual
publisher, latency tracker and Tokio-backed queue. Removing only the
second count allowed a spurious IDR after the last receiver retired.
The synchronized prototype held the membership lock through ACK
recording, budget admission and publication. It traded a second count
read for a longer lock shared with subscriber lifecycle and liveness
observations. The timed batches measured steady receiver counts.

### Encoder packet output locking (T2573)

The native encoder keeps its packet output mutex and exclusive completion
check. The current synchronous callback takes one lock per packet. A mutable
writer prototype called the same packet serializer with zero locks. It
preserved the first write error and stop request in its implementation.
The existing completion gate also rejects an outstanding output owner and a
poisoned output. The single mutable writer changes those runtime checks.

| Payload | Mutex CPU on `/dev/null` | Mutable CPU on `/dev/null` | Mutex CPU on pipe | Mutable CPU on pipe |
|---:|---:|---:|---:|---:|
| 256 bytes | 297 ns | 291 ns | 397 ns | 381 ns |
| 4,096 bytes | 297 ns | 291 ns | 562 ns | 554 ns |
| 65,536 bytes | 297 ns | 290 ns | 12,030 ns | 12,688 ns |

These are medians of nine alternating pairs. Each trial timed 32,000
256-byte packets or 8,000 larger packets after 2,000 warmups. The writer
used CPU 16 and the owned 1 MiB pipe drained on CPU 18. The small pipe
payloads saved a median paired 13 ns and 7 ns per packet. The 65,536-byte
case gained in three of nine pairs. The six native worker checks covered
partial writes, the first failure, stop propagation, output ownership and
the real worker's failed write on `/dev/full`.

### Padded FIFO reads (T2525)

The native worker keeps packed staging for padded widths. A prototype
read directly into visible row ranges, using up to 256 iovecs for one plane
at a time. Every timed comparison used the synthetic FIFO producer, a
4 MiB FIFO, two conversion threads, one libx264 thread and affinity to
CPUs 4, 6, 8 and 10. Five alternating pairs per size each timed 60 frames
after 60 warmup frames and before 60 cooldown frames. All ten complete
streams per size matched byte for byte.

| Size | Staging p50 / p95 | Row vectors p50 / p95 | FIFO read calls, staging / rows | Staging copy bytes/frame |
|---|---:|---:|---:|---:|
| 66×50 | 16 / 29 µs | 27 / 47 µs | 127 / 245 | 4,950 |
| 318×240 | 48 / 106 µs | 58 / 199 µs | 123 / 248 | 114,480 |
| 1278×800 | 706 / 1,216 µs | 686 / 1,265 µs | 127 / 732 | 1,533,600 |
| 1918×1080 | 1,412 / 2,770 µs | 1,207 / 2,062 µs | 129 / 974 | 3,107,160 |

Timings are medians of the five trial nearest-rank percentiles from
conversion complete to input ready. The call counts are from separate
strace runs on the original FIFO descriptor over 121 complete input
frames per mode, including unsuccessful reads. Row vectors copied zero
bytes in userspace and used up to 4,096 bytes of temporary x86-64 iovec
storage on the reader's stack. Packed staging retains one frame of
scratch per worker at its fixed dimensions until worker drop. The
prototype reduced the median and tail at 1918×1080. The measured tail
increased at the other three sizes. The permanent FIFO tests cover
aligned and padded input through partial reads, writer loss, cancellation
and a retained codec reference.

### EVDI conversion and worker scaling

The GCC 13.3.0 `-O3` replay used `scripts/benchmarks/c-review-conversion.c`
with 1920×1080 BGRA, 64 bytes of row padding, scale 1, one worker on CPU 4
and a full-output scalar oracle. A fixture variant replaced case 5 with
three 16×64 rectangles at x = 0, 952 and 1904, y = 100. The two gaps are
each 936 pixels, below the half-width threshold of 960. The current row
history therefore converts 122,880 source pixels for 3,072 touched.

| Damage | Current spans | Experimental 32-pixel tiles |
| --- | ---: | ---: |
| Three separated rectangles | 26.98 µs | 9.38 µs |
| Two edge rectangles | 3.15 µs | 5.48 µs |
| One 16-pixel vertical strip | 23.87 µs | 41.31 µs |
| Whole frame | 462.00 µs | 472.00 µs |

Each cell is the median of seven conversion medians with 16 warmups and
96 timed calls per trial, alternating order. Marking is timed separately.
T2516 needs an adaptive choice. A blanket tile switch would lose the
existing two-rectangle advantage.

The original case 5 with 30 two-pixel strips took 24.23 µs with spans
and 80.22 µs with tiles at scale 1. That tile variant uses the span
summary to choose a kernel and invokes it per run. Across both fixtures,
scales 1 and 2, and the worker sweep below, each of 180 process runs
checked its initial full output against the scalar oracle.

For T2656, a sibling benchmark variant counted runs and covered pixels
directly from the tile masks before selecting its kernel. It ran beside
the original span-selected variant on CPU 18, with one worker and the
same six damage shapes at each scale. Each of the 216 process runs
checked its initial full output against the scalar oracle. The table
gives medians of six trial medians. Kernel time excludes selection.

| Shape and scale | Source pixels, spans / tiles | Dispatch, span / runs | Tile kernel, span / runs | Complete tile conversion, span / runs |
|---|---:|---:|---:|---:|
| Empty, 1 | 0 / 0 | 0.22 / 1.31 µs | 0.26 / 0.26 µs | 0.49 / 1.48 µs |
| Two edges, 1 | 2,048 / 4,096 | 0.26 / 1.30 µs | 5.30 / 5.48 µs | 5.56 / 6.57 µs |
| Fine vertical strips, 1 | 118,912 / 61,440 | 0.25 / 1.30 µs | 82.92 / 76.70 µs | 83.66 / 77.03 µs |
| Fine vertical strips, 2 | 229,888 / 122,880 | 0.15 / 0.70 µs | 24.73 / 23.70 µs | 23.99 / 25.12 µs |

Run-based selection took longer in every shape and scale. The scale-one
fine-strip case had a lower complete conversion time with its selected
kernel. The original comparison remains the T2516 baseline.

On CPUs 0–7, the unmodified whole-frame replay gave the following medians
of five trials, reversing worker order each trial. Process CPU includes
marking and timing overhead. Eight participants minimized the measured
median here, with higher total CPU per frame.

| Participants including caller | Median conversion | 95th percentile | Process CPU/frame |
| ---: | ---: | ---: | ---: |
| 1 | 475.4 µs | 509.0 µs | 480.1 µs |
| 2 | 246.8 µs | 264.7 µs | 490.7 µs |
| 4 | 133.6 µs | 159.1 µs | 513.1 µs |
| 8 | 79.7 µs | 143.9 µs | 547.3 µs |

Separately, `damage_regions.c` case 3 rotated 1280×800 full frames on
CPUs 2–5. Four jobs ran at each scale. Median conversion times were 70.0,
41.0, 192.9 and 25.0 µs for scales 1–4 respectively, across seven trials
of 128 frames each. Output dimensions differ. Scale 3 uses the portable
kernel and needs a same-scale comparison (T2517). T2518 concerns how many
threads the helper starts, distinct from how many it wakes per frame.
The 28 scale runs reported checksums without an independent pixel oracle.

### Copy boundaries and ownership

Each proposed change below removes work at one boundary. Include retained
capacity, queue pressure and tail latency in comparisons. A smaller copy
can be cheaper than pinning a large backing for a slow reader.

| Boundary | Current behavior | Experiment and release condition |
| --- | --- | --- |
| EVDI → native encoder | Shared raw input already lends a read-only slot. Automatic selection is restricted to eligible libx264. | Compare other supported pairs with FIFO (T2617). Release the worker reference promptly (T2524). Only the final codec reference returns the slot. |
| Encoder worker → parent | The worker borrows one compressed packet through vectored writes. The parent reads a fresh allocation. The retained native allocator is test-only. | Test immutable shared encoded storage (T2612) before direct codec allocation (T2613). Account for the entire backing until both native and viewer use end. |
| Host and Android USB receive | Both stage a complete payload and then copy it to a channel ring. | Reserve unpublished spans (T2479, T2491). Recheck the generation after complete input. Return credit after consumption and flush. |
| Local USB send | Full buffers transfer ownership. Short reads copy into compact payloads. | Compare recycling full buffers (T2632, T2633). Wait for the last native write and final queue fragment. |
| Android decoder | Production stages compressed bytes. Direct synchronous input is replay-only and previously showed little latency benefit. | Measure CPU and slot hold on large IDRs (T2665). Close the channel on retirement and wait for native fill to return. |
| Camera | The tablet sends segments from a borrowed codec view. The host borrows packet spans around one changed SPS and copies into a contiguous packet when several SPS headers change. | Test gathering writes (T2622) and direct rotation into an unpublished slot (T2424). Retain views through complete writes. |
| Speaker and microphone | The host speaker bridge decodes then serializes unchanged PCM. Android already hands off aligned uncorrected speaker samples. | Read into final wire storage (T2477), keep correction storage separate (T2464), and compare direct identity-rate microphone output (T2627). Retire native loans before reuse. |

### DMA feasibility

At 1920×1080 and 60 full frames/s, packed NV12 carries 186,624,000 bytes/s
across **each** raw boundary. This is payload arithmetic. Actual memory bus
traffic, device copies and stalls require native measurements.

T2521 keeps the existing EVDI CPU source. A Dec 18 passive check on
EVDI 1.14.15 counted 1,357 additional captures in 40 seconds and
190 tablet render ACK samples with zero expired at 1280×800. The
Dec 17 DRM read observed PRIME capability and framebuffer metadata,
with no exportable handle in the current client context. DisplayLink's
buffer API gives the existing helper caller-owned CPU storage and
feeds dirty rectangles through its update and grab sequence.
[DisplayLink EVDI API](https://github.com/DisplayLink/evdi/blob/main/docs/details.md#buffers)
[DRM framebuffer metadata](https://www.kernel.org/doc/html/v6.18/gpu/drm-uapi.html#drm-ioctl-mode-getfb2).

An optional compositor stream needs an independent link to the exact
virtual connector. The ScreenCast portal's PipeWire serial identifies
the stream, and its optional mapping ID associates a libei region.
The producer must also establish the exact DRM connector. Cursor
selection and PipeWire DMA-BUF, format modifier and synchronization
negotiation depend on the participating backend and consumer.
Qualification requires an isolated producer to demonstrate connector
identity, cursor and damage parity, compatible planes and modifiers,
and acquire and release through the last consumer across a mode
change. Keep servicing EVDI updates for the connected output during the
comparison.
[ScreenCast portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html#org-freedesktop-portal-screencast-start)
[PipeWire DMA-BUF sharing](https://docs.pipewire.org/1.4/page_dma_buf.html).

* **Display (T2521, T2522, T2538).** The registered EVDI buffer is a CPU
  pointer. Shared slots avoid the raw pipe but still feed a VAAPI upload.
  A DMA-BUF experiment needs an exportable source for the intended output,
  compatible import and [synchronization](https://docs.kernel.org/driver-api/dma-buf.html)
  through the last consumer. Compare both CPU and render latency given the
  opposite trends in the removed GPU prototype below.
* **Direct USB accessory (T2510, T2511, T2539).** Compare
  [libusb device memory and asynchronous transfers](https://libusb.sourceforge.io/api-1.0/group__libusb__asyncio.html)
  separately. Persistent DMA allocation can fail. The two 64 KiB buffers,
  parent pipes and endpoint packet termination have distinct costs. These
  experiments do not apply to ADB.
* **Camera (T2531).** The decoder emits CPU YUV420 and the output worker
  writes a frame at a time. Verify [V4L2 DMA-BUF import](https://docs.kernel.org/userspace-api/media/v4l/dmabuf.html)
  on the actual output queue and identify a compatible producer first.
  Retain safe CPU access for preview and image processing.

The external evidence directory is
`/backups/disk2/blent-work/perf-84475be0.JGvGxVk7/`.
It contains the fixture variant, probe sources, compiler metadata, generated
stream, packet lengths, trial records and per-function complexity scores.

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

These measurements cover X server geometry. They do not measure physical
presentation or evaluate a different sampling policy. The fixture, configured modes, raw
measurements and binary fingerprint are in
`/backups/disk2/blent-work/batch7-oOy0Io/evidence/root/t2285/`.

T2569 still restores and redraws an EVDI cursor around a synchronous
snapshot. When the cursor rectangle is unchanged and the reported
desktop damage is disjoint, it leaves the original slot damage history
alone. In the shared-capture fixture, a disjoint 2×2 desktop update
converted four luma pixels instead of eight on the released original
slot. The fixture counted destination writes and preserved the leased
pixels until that slot's release. Empty, overlapping, clipped and
saturated snapshots converted 0, 16, 4 and 256 luma pixels in the final
fixture. Pending cursor damage still converted its original four
pixels alongside the disjoint update. The synchronous grab boundary
is visible in the [tagged EVDI library source](https://github.com/DisplayLink/evdi/blob/v1.15.1/library/evdi_lib.c#L683-L733).

T2582 pairs geometry and EDID requests for each connected output in the
cursor topology read. A private single-output Xvfb fixture using x11rb
0.13.2 returned the same CRTC geometry and EDID. The traced snapshot
used three request/reply exchanges instead of four, including one
combined socket write and read for the CRTC and EDID. Across 11 paired
20,000-snapshot release batches, median elapsed time was 35.6 µs versus
45.6 µs with serial queries. The worker has at most two cookies in
flight, and it discards the original pending EDID response and any
error if its paired CRTC query invalidates the snapshot. These timings
cover a local synthetic display server and one active output.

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
| GPU prototype (removed 2026-12-12) | Historical matched USB trials measured process CPU down 32.7% and source-update-to-render-ACK median up from 28.72 to 37.43 ms. The unshipped X11 GPU helper was removed. Linux captures with EVDI. Stock FFmpeg uses FIFO. The optional encoder worker can also borrow shared slots. VAAPI still uploads CPU pixels. |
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

T2467 checks render ACK window boundaries before copying samples for
encoder selection. The first ACK still anchors startup in its original
encoder epoch. The selection window still needs three warmup ACKs,
twelve subsequent samples, two seconds of observations and at least 90%
delivery. Percentiles use the copied ready window after releasing the
history lock. A replay of 50,000 ineligible checks against the same
256-receipt short history per trial reduced full snapshot calls from
50,000 to zero and sample copies from 12,800,000 to zero. Median measured
time under the uncontended lock fell from 1,035 to 44 ns. Nine paired
Rust 1.100.1 synthetic trials included the clock probes. A 40-receipt
short window fell from 205 to 40 ns. For an eligible 256-receipt window,
the copy dropped only the three warmup samples and median lock time fell
from 975 to 383 ns. This measures the selection snapshot operation on a
fixture, excluding capture, encoder performance and input or USB traffic.

T2657 gives each idle-policy worker reusable storage for its unread
ACK suffix. An unchanged ordinal skips the history lock. The worker
drains the copied suffix before awaiting another event and drops its
storage on exit. On x86-64, a one-receipt suffix requests and retains
80 B. A 256-receipt burst grows storage once to 20,480 B, which remains
the worker's high-water capacity. This excludes the in-worker Vec header
and the encoder's original history. A hosted regression recorded one
allocation for the first sample, zero for later one-sample suffixes and
one growth allocation for the 256-sample burst. In nine paired batches
of 50,000 synthetic checks against a full 256-receipt history, one fresh
sample every five checks preserved all 10,000 copies. Search visits fell
from 12,800,000 to 90,000 and mean time under lock per check fell from
91.5 to 7.3 ns in the median paired batches. The measurement includes
the timer probes and treats a skipped lock as zero held time.

T2577 keeps the original viewer-change notice armed while encoder and
renewal events wake the idle worker. The worker rearms after a viewer
change and drops the remaining notice on exit. A hosted worker fixture
with a synthetic viewer processed 16 separate tracker wakes. It armed
18 notices before the change and one afterward, including startup.
The measured wake interval allocated 49 objects and requested 4656 B
before the change versus 33 objects and 2352 B afterward. These
thread-local counters include the worker and test-runtime tasks.
The fixture also proves that an actual viewer notice rearms the wait
and that stop drops the original subscription.

T2658 reads viewer continuity and readiness under one membership lock
per Unchanged observation. The idle worker still arms change notices
before observing and performs separate checks before publishing a
lease effect. In a release fixture using the production registry with
synthetic supported capabilities, 250,000 observations acquired the
membership lock 250,000 times instead of 500,000. Across 11 paired
batches per configuration, median time per observation was 23 versus
26 ns for one viewer, 32 versus 36 ns for four, and 70 versus 72 ns
for 16. The timed fixture omits the lock-count instrumentation and
measures uncontended membership reads without native lease operations.

T2659 compared the trial's sorted percentile calculation with a fixed
256-entry stack array and with a reused vector on Rust 1.100.1.
Each shape had nine alternating 50,000-call batches against synthetic
64-byte records. Repeated partitioning took more time in 19 of the
20 shapes. For 256 ascending values, fresh-vector sorting took 91.5 ns
versus 696.7 ns with reused-vector partitioning. Reused-vector sorting
measured 85.3 ns in that shape and 949.8 versus 961.2 ns on mixed values.
It was slower by 3.4 ns for 64 duplicate-heavy values. Stack sorting
also gave mixed results. Selection retains the single bounded sort
allocation on each completed eligible observation. An independent
regression checks all 245 window sizes from 12 to 256 samples,
including ties, zero and the maximum 32-bit latency.

Active EVDI dirty reads follow an absolute nanosecond schedule. The capture
loop waits in `ppoll(2)` for the unrounded remainder of the nearer read or
shared-ring publication deadline (T2912); late wakeups
skip missed reads. Static content backs off to one read per second. Read cadence is distinct
from changed frames, published frames and delivered display FPS.

T2911 moves shared-ring publication from "one interval after the previous
publication" to the read schedule's own slots. The evidence is an
injected-clock run of the production capture tick, not an EVDI measurement:
with damage on every read and sub-millisecond lateness that fell in 301 to 306
of 600 consecutive ticks, 600 of 600 frames were published by the tick that
grabbed them at 10, 50, 60 and 90 FPS, where the previous policy deferred the
first tick that ran earlier than its predecessor. After one read delayed by
60% of a period, the two following frames were published on the spacing
deadline and the rest in their tick. Updates pending every 250 µs for two
seconds published 20, 100, 120 and 180 frames. Published frames, second wakes
and grab-to-publish latency on a native EVDI display remain unmeasured.

T2912 replaced a `poll(2)` timeout rounded up to whole milliseconds. A
timer-only probe, without EVDI, grabs or a retained source, waited on the same
absolute schedule with each call for five seconds per run, three alternating
runs per rate, on Linux 7.0.0 with 32 CPUs and a load average near 10.
Wake lateness against the deadline, as the range of the three runs:

| wait | 60 FPS p50 | 60 FPS p95 | 90 FPS p50 | 90 FPS p95 |
| --- | --- | --- | --- | --- |
| `poll`, milliseconds rounded up | 560–566 µs | 1011–1032 µs | 564–622 µs | 1008–1043 µs |
| `ppoll`, nanosecond remainder | 63–67 µs | 72–81 µs | 60–71 µs | 71–93 µs |

Maxima were dominated by scheduling: 1052–1070 µs and 89–347 µs at 60 FPS,
1063–3226 µs and 79–2961 µs at 90 FPS. The remaining lateness is consistent with the default
50 µs timer slack; its cause was not isolated. Read lateness and grab-to-publish latency
in the helper on a native EVDI display were not measured before or after.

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

### T2809 · Webcam decoder trials, 22 December 2026

`cargo build --release -p blent --example camera-decoder-trial`, then run
`nice -n 10 target/release/examples/camera-decoder-trial [WIDTH HEIGHT FPS]`.
It calls the production trial: 60 generated frames at the agreed 30 FPS,
the production FFmpeg command and filters, complete-frame readback and
software-output comparison, software first. FFmpeg 8.0.1-3ubuntu2, 32 CPUs,
RX 6600 XT (renderD128) and Radeon 610M (Raphael, renderD129). Other builds
kept the load average between 60 and 160, so absolute values are noisy.
CPU is the decoder child total. Every row had 60 distinct frames, no drops
and output identical to software.

| Size | Run | Decoder | FPS | p95 ms | CPU ms |
| --- | --- | --- | ---: | ---: | ---: |
| 720p | 1 | Software | 30.5 | 3.8 | 320 |
| 720p | 1 | RX 6600 XT | 31.6 | 16.7 | 390 |
| 720p | 1 | 610M | 31.0 | 6.2 | 380 |
| 720p | 2 | Software | 30.5 | 3.9 | 330 |
| 720p | 2 | RX 6600 XT | 31.0 | 6.7 | 390 |
| 720p | 2 | 610M | 31.2 | 6.2 | 380 |
| 1080p | 1 | Software | 30.6 | 9.0 | 690 |
| 1080p | 1 | RX 6600 XT | 31.0 | 12.5 | 690 |
| 1080p | 1 | 610M | 31.0 | 9.8 | 670 |

Auto selected Software in all three runs: no GPU reduced delay or CPU by more
than the margins. Hardware selected the 610M in the first 720p run and at
1080p, and the RX 6600 XT in the second 720p run, where both GPUs were within
the delay margin. These
trials exclude Android capture, transport, V4L2 delivery and preview.
Hardware failure recovery and incorrect-output rejection are covered by
automated tests with an unavailable render node and synthetic trials.

### T2761 · 720p AVC decode and readback, 2026-12-20

FFmpeg 8.0.1-3ubuntu2 decoded the same paced testsrc2 AVC stream per rate
with software, RX 6600 XT (renderD128, PCI 1002:73ff) and Radeon 610M
(renderD129, PCI 1002:164e). Each row gives the ranges across two runs,
reversing the trial order. The table covers unrotated output including
hardware transfer, conversion to YUV420P and reading complete frames.
CPU is FFmpeg child CPU time per 120 frames. Delay starts at packet write.
The first-to-last distinct-frame rate can exceed input cadence during startup
catch-up. Every run below returned 120 distinct frames with byte-identical
output to software at that rate.

| Input FPS | Decoder | CPU ms | Unique FPS | p95 delay ms |
| --- | --- | --- | --- | --- |
| 30 | Software | 235–254 | 30.28 | 35.5–36.0 |
| 30 | RX 6600 XT | 240–274 | 30.59–30.99 | 37.4–37.6 |
| 30 | Radeon 610M | 225–243 | 30.56 | 37.0–37.1 |
| 60 | Software | 317–320 | 60.91–61.01 | 20.9–21.4 |
| 60 | RX 6600 XT | 225–230 | 61.90–61.99 | 21.1–21.8 |
| 60 | Radeon 610M | 264–265 | 62.08–62.29 | 21.1–23.5 |

Keep software decoding as the default. The CPU reduction at 60 FPS does
not establish a latency benefit. These trials exclude preview presentation,
V4L2 delivery, failure recovery and end-to-end color qualification.

```sh
for rate in 30 60; do
    nice -n 10 python3 scripts/benchmarks/camera-decode.py "replay-$rate" \
        --only-720p --fps "$rate" --frames 120 --pairs 2
done
```

### T2758 · Camera2 burst trial

The separate camera-scale trial APK accepts `--burst` in its observer. Use
a consented, idle lens and matching `--input 1280x720 --output 1280x720`
without scaling or generated patterns. The trial checks that lens and size for
fixed 120 FPS, submits the constrained session's high-speed request list and
caps the encoder surface at 60 FPS. Compare distinct output PTS, capture
callbacks, output intervals and thermal status with an ordinary run on the
same lens. Distinct timestamps alone cannot establish distinct scene content.
After rejection or interruption, verify actual device closure and repeat the
regular case before qualifying a lens. No high-speed mode is enabled in the app.

### T2531 · Linux camera output memory, 20 December 2026

Run `bash scripts/benchmarks/camera-queue-guest.sh /path/to/vmlinuz` with
a readable kernel matching the installed modules, static BusyBox, static libc,
QEMU, cpio and zstd. The VM has no network or host webcam. Its only video node
is a disposable **Blent Queue Trial**. Require the module retirement marker
before treating a run as complete.

On Ubuntu 7.0.0-48-generic with the installed v4l2loopback 0.15.3 module,
the guest accepted 1280×720 single-planar YU12 with stride 1280, 1,382,400
bytes, limited-range 601 and 709 transfer. VIDEO_OUTPUT REQBUFS with two
DMA-BUF slots returned EINVAL both before and after format selection.
The module unloaded after close. The current FFmpeg stdout pipe also supplies
CPU bytes without an exportable buffer. No supported sharing path exists for
this pair. Keep the write path. Tuning and preview read pixels on the CPU and
black refresh needs a separately owned initialized frame.

Reconsider only with an exporting decoder and proven queue import for the
same plane offsets, strides, color and synchronization. Finish CPU access and
all preview loans before QBUF, then retain the imported buffer and descriptors
until DQBUF or confirmed queue shutdown. Compare copies and latency only after
those conditions hold.

### T2621 · Disposable MMAP output

The same guest script compares one 720p buffer at a time, in write, MMAP,
queued cancellation, MMAP, write order. Each timed run fills 240 YU12 frames,
including initial and final black refreshes. The 20 December run measured
36.38 and 35.69 µs/frame for fill plus write, and 12.36 and 12.37 µs/frame
for direct fill plus queue and dequeue. Both MMAP runs returned all 240
buffers. A separate queued stop completed STREAMOFF, unmap and buffer release,
and the next open succeeded. The guest unloaded the module.

This measures guest producer work with synthetic fills and no reader or
preview. It does not measure Blent delivery latency. Retain the current writer.
A mapped producer must validate stride, planes, size and color, finish preview
conversion into separately owned pixels before queueing, and never access
queued storage until that exact index returns or streaming is proven stopped.
On any queue failure, stop and retire the original mapping and file before
starting again. The trial exits on teardown failure so the guest can reclaim
the mapping. A live implementation must also handle readers that retain frames,
slow conversion and failures during session cancellation.

### T2759 · Offscreen Android AVC qualification

On 20 December 2026 a USB-powered RugKing Pad 2 Pro (API 36) advertised
both rates for `c2.unisoc.avc.encoder` and accepted 1280×720 Baseline AVC,
3 Mbit/s, one-second keyframe interval, EGL surface input. The test paints
eight grayscale bars and a moving stripe. Each run lasted ten minutes.

| Requested | Frames in / out | Encoded FPS | Late submissions | Observed p50 / p95 | First two seconds Y PSNR |
| --- | --- | --- | --- | --- | --- |
| 30 | 18,000 / 18,000 | 30.000 | 0 | 37.46 / 40.57 ms | 58.28 dB |
| 60 | 36,000 / 36,000 | 59.999 | 1 | 20.49 / 36.48 ms | 58.60 dB |

Output timestamps matched unique submissions. Late means more than one
frame period. Delay includes drawing and the paced polling interval, so this
does not isolate codec latency. The centre luma row had no adjacent duplicates
in either clip. PSNR uses nominal limited-range luma and a peak of 255.
This pattern cannot establish natural-scene quality. Android thermal status
remained 0 at roughly 30-second samples. Battery temperature rose from 21.5
to 21.8 °C. Both profiles sustained the synthetic load. A separate injected
60 FPS configuration refusal released that codec and encoded 90/90 frames
at 30 FPS. The fallback belongs to the trial. Live camera qualification still
requires T2758 and T2764.

To reproduce, compile `scripts/benchmarks/android-camera-encoder/AvcTrial.java`
with javac --release 11 against android-34/android.jar, then use SDK d8 with
--min-api 30 on all resulting class files to create encoder.jar. Push the jar
to a fresh temporary directory on the selected tablet, make it read-only and
run the following inside its ADB shell from that directory for each rate.
Poll `dumpsys thermalservice` and `dumpsys battery` separately.

```sh
CLASSPATH="$PWD/encoder.jar" timeout 625 app_process /system/bin com.blent.benchmark.AvcTrial 60 600 "$PWD/out.h264"
```

Pull each clip before the next run. Use `60 3 "$PWD/out.h264" refuse60` for
the refusal case. Run `python3 scripts/benchmarks/android-camera-encoder/score.py
CLIP FPS` locally with the actual rate, then remove the trial files and directory.

### T2763 · Auto Tune simulation

Run `cargo test -p blent-config --test camera_auto_tune -- --nocapture`.
This deterministic model compares 720p60 at 6, 3 and 1.5 Mbit/s with a
joint ladder that also steps down to 720p30 then 480p30. These three modes
are the simulated user limits. The controller waits for three pressure
samples, holds for four seconds after a change, and requires eight healthy
samples and enough estimated bandwidth before raising the rate.

During 65 simulated seconds, seconds 5–34 allow 2 Mbit/s and 12 million
pixels/s. Each missed frame adds six milliseconds to a synthetic 15 ms
delay. Joint tuning missed 260 requested frames versus 1,410, with mean
model delays of 39 versus 145 ms. It also delivered fewer total pixels
(1.54 versus 2.29 billion). Requested frame counts differ, and pixel count
is only a detail proxy. Both made four changes and recovered. Separate
cases cover isolated spikes, thermal pressure, stale samples and manual reset.
These values describe the model alone. Do not change the live reader format
on this evidence. Verify stable output dimensions, reader continuity and
measured image quality before enabling joint tuning.

#### T2758 · RugKing Pad 2 Pro, 20 December 2026

Both 1280×720 direct sessions accepted the fixed 120 burst. The hardware
c2.unisoc.avc.encoder delivered too few access units for 60 distinct pictures
per second even if every image differed. Reject both modes. Keep 30 as the
default. No camera images were retained or transmitted.

| Camera ID | Regular PTS (6 s) | Burst callbacks / unique PTS (45 s) | Burst median interval | Regular after burst / after forced exit (6 s each) |
| --- | ---: | ---: | ---: | ---: |
| 0 | 169 | 334 / 1332 | 33.333 ms | 164 / 167 |
| 1 | 175 | 336 / 1340 | 33.434 ms | 177 / 177 |

Callbacks may be batched. The first-to-last PTS rates were 30.00 and
29.91 FPS. Thermal status was zero at both ends of all completed runs.
Each ordinary run reported retirement. For each interruption, force-stop
only com.blent.scaletrial five seconds into a separate burst with an active
camera client. The observer rejected the absent result and the idle check
and regular capture succeeded two seconds later. The probe was uninstalled.
This short negative result establishes neither long-term thermal stability
nor moving-scene uniqueness. A faster path would need both before admission.

### T2510 · Guest USB storage comparison, 20 December 2026

Run `bash scripts/benchmarks/aoa/guest.sh KERNEL DUMMY_HCD_KO` with
a kernel matching the installed compressed modules and a matching controller.
Requires static BusyBox, QEMU, cpio, libusb development files and zstd.
Check BLENT_USB_RETIRED. CSV columns are echo, storage (0 heap, 1 DMA),
pipes, sequence, bytes, elapsed ns and worker CPU µs. Linux 7.0.0-48
under TCG, high-speed dummy_hcd and g_zero loopback, depth one, ABBA,
200 echoes per cell. Throughput counts each payload once. The pipe peer
stalls 5 ms every tenth reply. Timing includes both pipes where enabled.

| Storage | Pipes | MiB/s | Worker CPU ms | p95 ms |
| --- | --- | ---: | ---: | ---: |
| Heap | off | 19.09 | 70.93 | 1.556 |
| DMA | off | 25.35 | 30.14 | 1.181 |
| Heap | on | 9.00 | 115.14 | 5.241 |
| DMA | on | 9.63 | 79.88 | 5.814 |

Both separate 65536-byte usbfs allocations succeeded and were freed through
the claiming handle before close (128 KiB mapped per worker, heap pins zero
persistent bytes). All bytes echoed in order. Retain ordinary production
storage. DMA increased tail latency under pressure here. This measures
emulated USB and a pipe workload with production bulk writes, without Android
accessory firmware or physical DMA performance claims.

### T2539 · Depth-one terminators, 20 December 2026

The same guest runs two asynchronous heap passes. Each repeats 511, 512,
513, 16384 and 65024 bytes twenty times. With a 512-byte packet and
65536-byte gadget read, an aligned request needs a short packet to trigger
the echo. All 200 replies had the exact expected extent and contents.
Separate terminators used 160 OUT submissions (41.603 ms total, 0.802 ms
p95 per chunk). ADD_ZERO_PACKET only on aligned chunks used 100 (34.339 ms,
0.689 ms). Timing ends at callback before reading each reply. The fixture
rejects partial completions and unsupported submission without replaying
bytes. Keep production synchronous pending physical accessory confirmation.

### T2511 · Bounded USB pipeline, 20 December 2026

The T2510 guest also compares heap rings with flagged aligned writes on
one high-speed loopback. Each slot owns both transfers until callbacks.
At most four are outstanding per direction. The consumer waits 5 ms
every tenth item before draining in submission order. CSV reports queue,
depth, sequence, bytes, submission and ordered consumption ns since start.
Use the 511-byte records as small control messages.

| Depth | MiB/s | p95 submission gap ms | Consumption gaps over 5 ms | p95 control ms |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 17.60 | 5.730 | 10 | 0.623 |
| 4 | 19.08 | 5.633 | 10 | 6.531 |

All 100 records per pass matched order, size and contents. Each transfer
has a 1500 ms timeout. Short or failed records abort the benchmark.
The final outstanding reads were cancelled and drained before close and
guest driver removal. Keep the supervised synchronous production worker.
Queueing behind a stalled consumer cost more control latency than the
throughput increase warrants here. Physical Android performance remains
unmeasured.

### T2505 · Live viewer grace, 20 December 2026

Mint Xorg, installed Auto encoder, 30 s grace, 15:55:55–15:58:54 CET.
Alternate Android Settings and Blent MainActivity twenty times with a
three-second dwell after each launch. Pair the host stream session ends
with the next client connections. All 20 gaps were 4.65–5.08 s. The first
departure caused one encoder start (PID 2622445) and one off/on capture
pair (helper acknowledgements 32–33). No additional starts or toggles
occurred during short gaps. T2803 tracks that initial Auto restart.

Then leave Settings open for 37 s. The last session ended at 15:58:09.602,
capture paused at 15:58:39.605 (ack 34) and the next connection at
15:58:48.552 started PID 2677317 and resumed capture (ack 35).
Sampling card1 runtime PM every 50 ms showed active throughout with
runtime_suspended_time unchanged at 267204 ms. Zero observed resumes,
with no opportunity to measure wake cost from a suspended GPU.

#### T2761 · Preview and Linux export, 20 December 2026

Build `cargo build --release -p blent-config --example camera_preview_trial`.
Reserve an idle Blent Front endpoint exclusively, including readers. Run
`python3 scripts/benchmarks/camera_export.py NEW_DIRECTORY /dev/video20`
with its actual number. This synthetic trial sets format and rate and
leaves the last rate at 30 on success. Each complete frame goes through
CameraPreview::from_yuv420 in a separate process, a YU12 write and an
exact reader byte comparison. The reply acknowledges conversion before
writing. CPU includes FFmpeg, preview, harness, pipes and hashing over
120 frames. Delay ends after reader verification. One run per cell.

| FPS | Decoder | CPU ms | Unique FPS | p95 ms |
| --- | --- | ---: | ---: | ---: |
| 30 | Software | 1057 | 30.25 | 41.77 |
| 30 | RX 6600 XT | 1111 | 30.57 | 43.96 |
| 30 | 610M | 1130 | 30.58 | 44.77 |
| 60 | Software | 973 | 60.87 | 24.90 |
| 60 | RX 6600 XT | 988 | 62.20 | 32.50 |
| 60 | 610M | 967 | 62.05 | 27.90 |

Both missing render node trials exited 234 with zero frames. Fresh
software replays then delivered all 120 distinct frames. This tests startup
recovery in the harness. Production remains software only. Every reader
byte matched and stream hashes matched software per rate. No consistent
CPU improvement and both GPUs increased p95. Keep software decoding.

### T2749 · Native EVDI lifecycle in a disposable guest

Build the debug blent-edid tool, then run
`bash scripts/benchmarks/display-capacity-guest.sh KERNEL` with a
matching kernel and compressed modules. Linux 7.0.0-48 under QEMU TCG
started without EVDI. Guarded setup loaded the driver and provided one
device. The production card acquisition code and libevdi 1.14.15 opened
card0 three times. Each 1280×720 connection changed the kernel connector
from disconnected to connected, then back on disconnect and close. Count
remained one. No desktop compositor, physical displays or user input were
attached to the guest. The experiment cannot certify live DRM hot-add.

### T2754 · Isolated 720p preview, 20 December 2026

Build with `cargo build --release -p blent-gui --example preview_latency`.
Reserve an idle Blent Front node, then run
`xvfb-run -a env -u WAYLAND_DISPLAY XDG_SESSION_TYPE=x11 LIBGL_ALWAYS_SOFTWARE=1 python3 scripts/benchmarks/camera_lag.py NEW_DIRECTORY /dev/video20`.
One writer and one reader remained open across two passes over the same
180 unique synthetic frames. The hidden pass omits preview work. The visible
pass sends each complete YU12 frame after readback to the real Rust thumbnail
converter and egui Preview in a standalone window. The benchmark waits for
publication. It requests a framebuffer copy tagged with the frame ID and
records the response time without saving images.

| Measurement | Hidden | Visible |
|---|---:|---:|
| Exact V4L2 reads | 180 | 180 |
| Reader interval p50 / p95, ms | 33.33 / 33.67 | 33.34 / 34.01 |
| Packet send to sink completion p50 / p95, ms | 38.95 / 39.21 | 40.89 / 41.63 |
| Preview publications/s | 0 | 30.17 |
| Unique render responses | 0 | 180 |

The publication rate uses first-to-last timestamps and includes startup
catch-up. From GUI process input completion through framebuffer response,
p50/p95 were 4.25/4.91 ms. First and last 30-frame medians were 4.25 and
4.15 ms. The synthetic run reproduced neither growing delay nor lost
exports. It includes pipe and readback overhead and omits the full settings
window, Android capture, physical compositor and monitor. Native visible
and hidden tab trials still need a live source and presentation timestamps.

### T2763 · Joint camera advice and quality, 20 December 2026

The simulation above now shares its controller with the host's optional
diagnostic. With `BLENT_CAMERA_TRACE=1` and debug logging, an Auto profile
with adaptive bitrate emits a hypothetical proposal once per second.
Manual or fixed-rate operation clears the model. The probe reads live
settings and T2757 snapshots. Missing write samples break consecutive
evidence. New skipped IDs or p95 above 75 ms at the lower end of the
timing interval count as pressure. Recovery requires p95 below 35 ms at
the upper end and fresh writes at least 95% of the original agreed FPS.
Without Android timing, only the host publication-to-write age is known.
Heat and network capacity are injected in simulation only.

The live model starts at the T2760 offer ceiling. Level one halves FPS
(minimum five) and bitrate. Level two also halves both dimensions if
valid and targets a quarter of the original bitrate. The adaptive floor
is capped at the configured ceiling. These are candidates for a future
capability check. No command, encoder restart, saved setting or reader
format changes. All four simulation tests passed, including ambiguous
timing, drops, invalid limits, manual reset and recovery.

Run `python3 scripts/benchmarks/camera_ladder.py NEW_DIRECTORY /dev/video20`
on an idle reserved Blent Front device. Each two-second testsrc2 segment
was encoded with single-thread x264 veryfast zerolatency, then restored
to 720p30 for comparison against the same full-rate reference.

| Capture mode | Target kbit/s | Container kbit/s | SSIM |
|---|---:|---:|---:|
| 720p30 | 6000 | 6017 | 0.999021 |
| 720p15 | 3000 | 3205 | 0.972050 |
| 360p15 | 1500 | 1443 | 0.949284 |
| 720p30 | 1500 | 1552 | 0.985650 |

The same reader returned all 420 frames byte-exact through high, middle,
low, middle, high, bitrate-only and high segments. Read gaps were
33.33/33.45 ms p50/p95 with a 33.75 ms maximum. This verifies fixed-format
output across predecoded segment changes. It excludes live encoder
reconfiguration delay. Joint tuning reduced simulated congestion losses
but scored lower on this moving pattern at the same target rate. Keep
automatic mode switching disabled pending native renegotiation evidence.

### T2750 · Display capacity on isolated seats, 20 December 2026

The workstation's logind seat0 had one Xorg server. The window manager
reported Mutter (Muffin) under Cinnamon. RandR showed the primary
3840×2160 HDMI output and a 1280×800 EVDI output, with Blent input
devices active. The workstation did
not have a separate physical Wayland seat.

For the guest trial, first run the T2749 command above. Keep the unpacked
directory printed after `Evidence in`. On Ubuntu amd64, extract the weston,
libweston-14-0, libseat1, seatd and wayland-utils packages into one empty
directory with `dpkg-deb -x` for each package. Run
`bash scripts/benchmarks/display-seat-guest.sh KERNEL T2749_DIRECTORY PACKAGE_DIRECTORY`.
The builder uses the host's Xorg, Xwayland, udev, X11 utilities, libraries
and matching kernel modules. It boots three independent QEMU guests with
virtio graphics, keyboard and tablet, no network and no device forwarding.
The guest init script must only run as PID 1 in that disposable image.

The X server guests started with one EVDI device. A separate process held card1
connected throughout. The production C helper refused to add a device
and the setup script reported `initial_device_count=2` for the next boot.
Only the guest harness then added card2 directly, outside the shipping
guard. The production acquisition code attached and detached card2
three times while checking card1 stayed connected. Snapshots were compared
before growth, after growth and after the cycles.

| Guest | Observed result | Remaining limitation |
|---|---|---|
| Xorg 1.21.1.22, modesetting | Virtual-1 remained 1280×800. The device list and the virtio tablet's right-half coordinate transform matched throughout the snapshots. | The virtual GPU lacked PRIME Source Output. In a separate attempt RandR refused provider linking with BadValue. The existing EVDI connector was live in DRM but could not extend the desktop. |
| Weston 14.0.2 DRM, Pixman, Xwayland | Weston drove 1280×800 virtio and 1280×720 EVDI. A udev-routed direct-touch device delivered centre taps to the fullscreen Wayland client on DVI-I-1. Cumulative matching downs increased from 12 to 16 to 31. Native geometry, X outputs and transforms were unchanged. | Explicit additional DRM device at startup. No physical GPU or proof of arbitrary compositor support. |

An authorized physical trial bypassed the production guard on Cinnamon
for an independent check. Adding idle capacity increased the count from
one to two. During the subsequent connector trial the desktop grew from
5120×2160 to 6400×2160. HDMI moved from +1280+0 to +0+0 and the existing
tablet from +0+1360 to +3840+0. RandR queries stalled during attachment,
so visibility of the extra output could not be established. Xorg and
Cinnamon survived. The layout returned after detach. The second card
remained idle to preserve the first. The original input matrix was
already stale before growth (T2810). Capture also encountered a worker
restart failure after binary replacement (T2811). Playback recovered
after service restart and remapping, with causality unresolved (T2812).

This fails the stable-layout requirement. Keep live creation unsupported
whenever any Xorg or Xwayland server is present. The Weston trial does
not justify an exception. Any future exception requires physical extended
output and input validation on the specific compositor (T2813).

### T2749 · Weston reconnect from zero capacity

The third guest above booted without the EVDI module. The installed
provisioning script requested one device before Weston opened its DRM
devices. With Xwayland absent and card1 explicitly included at compositor
startup, each of three requests reused the same device. Each acquisition
added a 1280×720 logical output beside 1280×800. Each release removed the
720-line output, retained 1280×800 and left exactly one idle EVDI device.
The script checks compositor geometry and capacity for each transition.

This validates pre-compositor provisioning and later connector reuse.
It does not imply a running compositor will discover an entirely new GPU.
Screens can blink on a real modeset. Keep boot capacity on X servers and
compositors that enumerate devices only at startup. Physical exceptions
remain tracked under T2813 and end-to-end installation under T2753.

### T2753 · Independent resource lifetime in a clean kernel guest

Run `bash scripts/benchmarks/resource-guest.sh KERNEL T2749_DIRECTORY V4L2LOOPBACK_CTL`
with the unpacked display-capacity guest and matching host modules.
The guest started without either module or boot options. Webcam setup
created Front and Rear with EVDI absent. Deletion returned busy after
the writer closed while the reader stayed open. Three display cycles
completed with that reader present. Repeated webcam setup and writer
reacquisition succeeded. After all camera descriptors closed the guest
unloaded v4l2loopback and completed three more display cycles on card0.
No physical USB device, GUI, permission prompt or installed service
participated in this trial.

### T2754 · Live 720p preview component on Cinnamon X11

Use only with camera consent and an exclusively reserved Blent Front node.
Build and install the separate android-camera-scale APK, grant CAMERA and
connect one USB ADB device. Build preview_latency as above. Run
`python3 scripts/benchmarks/camera_live.py /dev/video20 1` with the selected
node and Camera2 ID. The live option sends AVC over an app-private FIFO
to USB ADB. No camera file is created. The preview window displays live
frames. The script writes black before closing the camera node. Uninstall
the test APK after measurement.

Two eight-second RugKing passes at 1280×720 and 30 FPS with software
decoding on 20 December each delivered all 236 distinct timestamps and
byte-exact V4L2 reads. With preview omitted the reader interval p50/p95
was 33.49/37.54 ms. With preview enabled it was 33.40/36.66 ms. Longest
gaps were 218 and 221 ms respectively. The visible preview published
29.21 frames/s and returned all 236 tagged framebuffer responses.
From preview input to response p50/p95 was 38.74/49.74 ms. First and
last 30-frame medians were 40.66 and 37.07 ms. An earlier pair also
returned every frame and had maxima of 214 and 241 ms.

X Present reported 489 distinct completion times on the preview window.
The next completion after each reader timestamp was 5.37/15.76 ms away
at p50/p95. Repaints can repeat the previous image. These timings do not
identify a particular camera frame at scanout. The component trial showed
occasional export gaps in both conditions and no growing preview queue.
It does not reproduce the whole Cameras tab or isolate the source of the
largest gaps.

### T2807 · Live camera transitions with one reader

Use the T2754 consent and USB setup above and run
`python3 scripts/benchmarks/camera_transitions.py /dev/video20 1`.
The guest APK checks the requested Camera2 size and AE range and encoder
size/rate. The host keeps one 1280×720 YU12 writer and one reader open.
Each five-second case closes its camera and codec before the next request.
The probe explicitly requests the final high mode after an unsupported
641×361 size is rejected by the camera size check.

| RugKing request | Distinct PTS / exact reads | PTS FPS | Reader interval p50 / p95 (ms) | Gap since previous read (ms) |
|---|---:|---:|---:|---:|
| 720p30, 3 Mbps | 146 / 146 | 29.91 | 33.50 / 38.06 | — |
| 360p15, 1.5 Mbps | 74 / 74 | 15.00 | 66.67 / 67.97 | 1157 |
| Manual 720p30 after rejection | 144 / 144 | 29.70 | 33.33 / 37.16 | 1458 |

The encoder timestamp gaps were 1330 and 1588 ms. These are whole
close/reopen trials including service startup, ADB orchestration, FIFO
setup and decoder replacement. They do not measure an in-place switch.
All emitted frames survived the fixed reader. The observed interruption
and T2763 quality loss give no reason to switch geometry automatically.
Keep bitrate-only adaptation and the normal 30 FPS default. These
measurements apply to this tablet and do not set other devices' limits.

### T2819 · Locate the long USB trial interval

The live probe now reports cumulative encoded byte offsets, including
codec configuration. The host timestamps the USB chunk containing the
end of each frame before forwarding it to FFmpeg. Compare intervals
within each clock domain. USB observations include pipe buffering.

In two further hidden/visible pairs the largest reader gap was always
between frames 235 and 236, the final pair. In the last run it was
227.35/210.26 ms hidden/visible. Excluding that last interval the maxima
were 39.90/58.53 ms. Maxima across the entire stream were 33.72/33.67 ms
for PTS, 38.29/57.79 ms for codec output and 39.52/57.16 ms for USB.
Both runs read all 236 frames. The visible run received 235 distinct
framebuffer responses, consistent with a latest-frame preview.

The long interval was downstream of USB during end-of-stream draining.
The probe closes Camera2 before closing the FIFO and the raw AVC parser
can wait for the next boundary or EOF. These measurements do not show
recurring 200 ms stalls during continuous delivery.

### T2820 · Full Cameras tab and T2754 conclusion

Use the T2754 USB setup and run `bash scripts/benchmarks/build-camera-tab.sh`
then `python3 scripts/benchmarks/camera_tab.py /dev/video20 1`. The trial
build uses the actual settings window and camera panel with a read-only
trial backend. It has no status worker, uses temporary settings, ignores
input and publishes the converted frames from the fixed V4L2 trial.
The Video tab hides the preview for the first pass. The second pass
opens Cameras and requests repaint on publication. Uninstall the trial
APK when finished.

On Cinnamon X11 each eight-second 720p30 pass returned all 236 frames
byte-for-byte. The hidden and visible publication rates were 29.24 and
29.25 FPS. Reader intervals p50/p95 were 33.38/36.83 ms hidden and
33.45/38.06 ms visible. Excluding the last drain interval, the maximum
gaps were 39.42 and 43.78 ms. The final intervals were 223 and 216 ms.

The GUI held one immutable frame through each update. A foreground GL
paint callback recorded its ID and monotonic time. The 235 distinct
preview paints each had a distinct subsequent native X Present completion
on that window. From reader delivery to the first completion following
paint, p50/p95 was 25.30/31.18 ms. First and last 30 medians were 29.15
and 26.66 ms. The window had 500 distinct completion timestamps overall.
The pairing is temporal. It estimates GUI presentation, not panel scanout
or camera-to-glass latency.

The updated preview skipped one frame and showed no accumulating delay
or sustained reduction of the export rate. These trials cannot attribute
the original report to a specific cause. They exercise a separate USB
probe and software decoder, so results need not transfer to every tablet,
transport or compositor.

### T2753 · Installed Linux seat, 20 December 2026

Start with the unpacked T2749 directory, a release build from `make build`
and a matching v4l2loopback-ctl. This fixture uses the test machine's
x86-64 Ubuntu-family paths, GNU-prefixed coreutils, compressed modules
and Xorg/Mesa libraries. Use the same kernel as the running build host.
The initramfs contains a test-only polkit rule and a console with root
access. Keep it private and disposable. The default run forwards no USB.

```sh
set -eo pipefail
out=$(bash scripts/benchmarks/installed-seat-guest.sh "$T2749_DIRECTORY" "$V4L2LOOPBACK_CTL")
root=${out#Guest root }
timeout 80 qemu-system-x86_64 -machine accel=kvm -cpu host -smp 4 -m 4096 \
  -nodefaults -no-user-config -device virtio-vga -device virtio-keyboard-pci \
  -device virtio-tablet-pci -device qemu-xhci,id=usb -nographic -serial stdio \
  -monitor none -net none -no-reboot -kernel "$KERNEL" -initrd "$root.cpio" \
  -append 'console=ttyS0 quiet rdinit=/init panic=-1' | tee "$root.log"
grep '^GUEST_READY' "$root.log"
```

Linux 7.0.0-48 booted Xorg at 1280×800 using llvmpipe. The unprivileged
user installation launched Blent. Doctor and the display helper reported
the next-boot Xorg fallback. With no authentication agent, pkexec denied
webcam provisioning and both kernel modules remained absent
(`ZERO_CAPACITY`). After guest-only authorization of the webcam helper,
the user opened and locked both nodes immediately. The module unloaded,
the input device list stayed unchanged and EVDI remained absent
(`GUEST_READY`). There was no systemd user manager or interactive agent.

For a supervised run, omit the timeout and pipe, add `blent_console=1`
to the kernel arguments and use a private QEMU monitor. Forward only
the consenting tablet after releasing its host connection. Run commands
as `trial` inside the guest. Start each lens with the display daemon stopped
and both modules absent. For example, use the following in the guest shell.

```sh
trial blent cameras --serial "$SERIAL" --lens front --width 640 --height 480 --fps 30 &
cam=$!
trial timeout 6 ffmpeg -loglevel error -f v4l2 -i /dev/video0 -frames:v 8 \
  -vf signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=- -f null -
kill -INT "$cam"
wait "$cam"
trial bash -c 'exec 6<>/dev/video0 7<>/dev/video1 && flock -xn 6 && flock -xn 7'
```

Use rear and video1 for Rear. For direct USB disable debugging, compare
both public fingerprints and approve on each side. Replace `--serial "$SERIAL"`
with `--usb-peer "$PEER"` and select **Start camera** on the tablet for
each request. Check for an active decoder and changing luma because
the waiting output can supply black frames. No footage was saved.

* ADB delivered eight frames per lens. An independent reader held the
  device busy across Front Stop. The physical unplug during Rear retired
  the decoder and preserved unrelated virtual input. After reconnection,
  Stop released the writer locks and no reverse mappings remained. An
  explicit Rear restart delivered another eight frames.
* The GUI discovered the tablet. QEMU needed USB reattachment during
  accessory enumeration. A guest control client requested a fresh connection
  and approved the verified peer once. Direct Front delivered eight frames
  and released both locks. Direct Rear delivered eight frames while the
  display helper refused Xorg hot-add and eight more after daemon exit.
  The shell waited on a background command list during Rear shutdown.
  The exact CLI signal recipient and lock release were unverified at VM exit.
  On Dec 20 the owner accepted Rear cleanup using the same two-node
  lifecycle verified for Front. No separate Rear lock measurement is claimed.

The virtio Xorg seat lacked the PRIME output needed for an extended desktop.
Live combined output, interactive denial and full GUI lifecycle acceptance
remain outstanding. The separate kernel-only trial above covers driver
coexistence.

### T2825 · GUI resource lifecycle

Run `cargo test -p blent-gui --bin blent-gui t2825` on Linux. For both
an ADB serial and a direct USB peer, the test clicks the four resource
cards individually, starts them together, stops and restarts each while
the others stay active, then stops all four in reverse order. It checks
the selected device, visible resource states, exact media transitions
and display assignment generation after each action. The 48 actions use
the egui workspace, media controllers and a private display IPC endpoint.
The display owner and streaming backends are test fixtures. Installed
daemon, graphical authorization and tablet interactions remain in T2753.

### T2826 · Independent interruption and recovery

Run these Linux tests with local sockets, PipeWire tools and the native
build dependencies available. No connected tablet is required.

```sh
cargo test -p blent --features accessory-transport --lib t2826
cargo test -p blent --test adb_mapping_retirement t2826
cargo test -p blent-audio --test audio_native t2751
```

* The USB broker test resets each of five channels with four resources
  active. It checks continued bidirectional traffic on unaffected resources,
  rejects stale work, waits for native retirement and exercises a new lease.
  Display video and input share one resource. The peer is scripted after
  authentication.
* The ADB command fixture uses a private mapping table. It drops and
  reacquires display, camera and both audio routes, checking the remaining
  mappings and preserving an unrelated entry through final cleanup.
* The display and camera test injects a capture failure, restarts the
  session on the same pair of listener ports and checks continued camera
  writes. Losing the camera readers then forces writer retirement and a
  fresh pair while the display lease remains live. Capture and input use
  test adapters and camera output uses private sockets.
* The duplex CLI test disconnects each simulated audio peer, requires a
  fresh invitation and restores its PipeWire node. The other node keeps its
  original serial and ADB route. System defaults are checked within the
  isolated graph.

These tests cover the lifecycle boundaries separately. T2753 retains
combined hardware acceptance on an installed seat.

### T2831 · Linux release rebuilds, 20 December 2026

On the same x86-64 machine with Cargo 1.100.1, prime the release artifacts,
then update only the modification time of each file below in order. Run
`CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=3 nice -n 12 python3 packaging/appimage/rust_build.py --audio`
after each touch. The explicit flag reproduces the audio-inclusive selection
measured before T2834 made audio optional. Wall times include Cargo and linking. Each cell represents
one local run with a warm dependency cache.

| Touched source | Previous two builds | Single release build |
| --- | ---: | ---: |
| gui/src/main.rs | 6.08 s | 6.06 s |
| host/src/lib.rs | 61.15 s | 40.91 s |
| common/src/lib.rs | 88.10 s | 43.61 s |

The old host and shared-code trials each compiled the host twice. The
new Cargo artifact stream contained one host library with accessory
transport and four binaries. Only the audio executable listed PipeWire
in its ELF dependencies. The source and notice inventories agreed on
326 dependency entries, with PipeWire attributed to the audio package.
These trials measure invalidation and rebuild cost. Cold builds and
changes to the contents of a module may have different costs.
