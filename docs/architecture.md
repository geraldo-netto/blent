# Architecture

<details>
<summary>Platform scope and related design records</summary>

This describes the Linux host and Android client in the current checkout.
Windows has an [authenticated USB/Wi-Fi connection preview](windows-port.md),
daemon lifecycle, optional per-user autostart and an opt-in native touch/mouse
preview for a selected monitor. Native fixture tests cover these contracts;
physical tablet acceptance remains unqualified (historical T522). Display capture and full input support
remain unavailable. Known behavioral
limits are tracked in [TODO.md](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/TODO.md); describing a path does not certify
it on every desktop or device.

The [staged ownership decision](decisions/2026-09-17-session-media-ownership.md)
defines the contracts, implementation order and evidence gates for raw-frame,
packet, decoder, resource-budget and power-policy changes. The current CLI
fallback remains supported; proposed interfaces there are labelled separately
from the existing implementation.

Android [saved-computer controls](saved-computers.md) use an application-owned
coordinator and the existing private trust worker. USB connection and offline
maintenance share one access slot through original worker/store and completion-
relay retirement. View loss revokes commands without discarding accepted work;
independent media owners retain their separate cleanup obligations.

</details>

## How the pieces fit

Blent makes an extra computer display available on an Android tablet. The host
captures and compresses its pictures; Android decodes them. Touch and control
messages travel back separately. Camera, microphone and speaker sessions have
independent Start/Stop, consent and cleanup.

```mermaid
flowchart LR
    Desktop[Linux desktop] --> Capture[EVDI capture helper]
    Capture --> Encoder[FFmpeg encoder]
    Encoder --> Video[Video transport]
    Video --> Android[Android decoder and screen]
    Android --> Control[Authenticated input and control]
    Control --> Host[Host session]
    Host --> Capture
```

Shared contracts define messages and ownership. Linux and Android adapters own
their operating-system resources. A session may stop accepting work immediately,
but its resources stay reserved until the original workers finish cleanup.

| Read about | Reference |
| --- | --- |
| Picture delivery | [Pipeline](#pipeline), [video format](#video-tcp) |
| Tasks, buffers and cleanup | [Processes and settings](#processes-and-settings) |
| Input and settings messages | [Control WebSocket](#inputcontrol-websocket) |
| Pausing display work | [Activity signal](display-activity-signal.md), [quiescence](display-quiescence.md), [wake policy](display-wake-policy.md) |
| Access and process isolation | [Security model](#security-model) |
| Pixel conversion | [CPU conversion](#cpu-conversion-dispatch) |

The sections below retain exact implementation details for maintainers. Expand
the relevant topic when implementing or diagnosing that part.

<details>
<summary>Detailed capture, encoder, decoder and input pipeline</summary>

## Pipeline

1. **Virtual display.** A C helper opens an EVDI device and presents a generated
   EDID for the selected resolution and physical size. Generated serials and
   cache filenames include the display instance, so equal-geometry tablets remain
   distinguishable to X11 mapping. Explicit custom EDIDs retain
   their supplied identity. EVDI and RandR matching share
   the same 32,768-byte limit. RandR identity checks validate extension
   count and complete block checksums. The desktop compositor supplies frames. On Wayland, automatic
   placement requires an executable `kscreen-doctor` and a matching EVDI
   connector in its output inventory. Other sessions manage placement through
   their own settings.
2. **Capture.** The helper requests updates, grabs BGRA pixels, converts damaged
   chroma-aligned regions to NV12 (BT.709, limited range) and sends raw frames
   through a FIFO in the runtime directory for the stock FFmpeg CLI path.
   Optional native-worker libx264 defaults to the shared-slot adapter described below.
   Shared input reuses an AVFrame header. Each lease supplies a separate
   read-only AVBuffer. The worker releases its reference as soon as submission
   returns, including errors. The last outstanding native reference returns
   the slot to its original ring.
   After a partial FIFO write the helper quarantines that
   FIFO inode and reports `FIFO_RESET <device> <inode>`. The host retires the
   encoder reader and replaces the FIFO before encoding resumes. A retained,
   idle writer descriptor prevents EOF from racing ahead of the reset report;
   it closes when the helper opens the replacement FIFO or shuts down. The helper
   and virtual display stay attached; delayed reports for old inodes are
   ignored. If the helper cannot identify the damaged FIFO (`fstat` fails), it
   cannot name an inode to quarantine: the writer stops capture and the helper
   exits with a failure status instead of reporting a clean shutdown (T2920).
   Encoder-only restarts also reap the previous reader and rotate the
   FIFO, so the next encoder cannot consume an old frame suffix. The target FPS is not a guarantee of capture throughput.
3. **Encode.** The default FFmpeg child uses NVENC, VAAPI, software libx264, libvpx VP9 or libaom AV1.
   Automatic selection probes compatible CLI profiles off the capture path.
   Current peers add bounded live render-ACK comparisons, a synthetic fidelity
   guard and exact decoder configuration receipts before activation/recovery;
   explicit choices remain. Capture/encoding time is outside that live ACK metric.
   VP9/AV1 framing, profiles and peer checks are described in [video codecs](video-codecs.md).
   NVENC uses VBR/constant-quality targeting, VAAPI uses CQP, and libx264 uses
   CRF with VBV limits. VAAPI CQP is intentionally uncapped; the Linux bitrate control is disabled for explicit VAAPI choices.
   VAAPI requests async depth one only when stock encoder help advertises it.
   The explicit `h264_vaapi_baseline` choice maps to stock H.264 VAAPI with
   Constrained Baseline/CAVLC; existing selections retain their profile policy.
   B-frames/lookahead are disabled on the low-latency paths. An optional
   native libavcodec encoder runs in a private Blent child; it does not support
   `ten_bit`. Its baseline VAAPI adapter accepts immutable NV12 from FIFO or
   explicitly selected shared slots, then uploads into independently owned
   hardware surfaces using the configured render node. Automatic VAAPI input
   retains FIFO. Other VAAPI profiles, VP9 and AV1 remain unavailable in this
   optional build; use the default FFmpeg child path for those profiles.
4. **Keyframes and delivery.** The FFmpeg CLI requests a random-access keyframe each second of
   elapsed capture time, including the five-fps idle floor. After a backward
   host-clock step, the CLI preserves subsequent positive input intervals.
   Pictures sharing a timestamp stay ordered one microsecond apart. FFmpeg compares
   elapsed time at that same microsecond resolution, so a picture exactly at
   the keyframe deadline qualifies. Actual recovery
   also waits for capture, encoding, packetization and transport. The software
   regression checks recovery under 1.6 seconds at idle. The optional native
   encoder can honor a next-frame keyframe request; its periodic GOP counts
   frames. The TCP server skips a lagging client's backlog to a retained IDR,
   or waits for another IDR if necessary.
5. **Decode.** Android receives length-prefixed encoded access units through
   the selected ADB or direct USB route and feeds MediaCodec, rendering to a SurfaceView. Negotiated
   automatic selections name a compatible decoder and request only its advertised
   standard low-latency/operating-rate hints. Legacy/manual defaults request the
   legacy hints (including a Qualcomm vendor key) and a 2x operating rate without
   querying advertised support; experimental replay profiles can omit hints or
   gate them on capabilities. The watchdog can omit hints during recovery. None
   of these requests confirms effective latency or throughput. MediaCodec
   selection does not guarantee a hardware decoder; support is device-dependent.
   The output watchdog reconnects after four queued frames and more than 1.5
   seconds without output, measured from the first picture submitted after the
   last output or restart. Idle time before that picture creates no obligation.
   Two stalls disable latency hints. Only four output
   frames spanning at least 1.5 seconds, with no gap longer than that window,
   clear the failure streak. Recreating the codec starts a new recovery window;
   once selected, the hint fallback persists for that receiver's lifetime,
   including stop/start and codec changes.
6. **Input.** A WebSocket carries touch, pen and control messages back to the
   host. Enabled uinput devices exist while a tablet is attached: touchscreen,
   pressure/tilt/eraser/button pen, and an absolute pointer used with the pen.
   `input_touch`, `input_pen` and `input_pointer` control creation; the pointer
   also requires the pen. Wayland mapping uses KWin D-Bus. X11 uses
   native XInput/RandR writes, with `xinput`/`xrandr` discovery and readback.
   Other desktops need their own mapping facilities.
   Before touch creation on Cinnamon/X11, the Linux adapter installs a scoped
   cursor-visibility policy through Cinnamon D-Bus. It keeps the physical mouse
   visible during touch use and removes its signal handlers when that exact
   touchscreen disappears. Failed creation expires pending handlers after ten
   seconds; an unavailable desktop policy warns without disabling touch.
   This changes no saved desktop settings and injects no mouse events.
7. **Latency loop.** Every video frame has a sequence number, echoed after the
   Android render callback. Host p50/p95 measure encoded-packet readiness to
   acknowledgement receipt, including the return path and excluding capture,
   encoding and packetizer assembly. See [measurement boundaries](benchmarks.md#how-latency-is-measured).

Timing history belongs to a decoder epoch. Arrival, output release and render
notification records use one guarded 64-arrival history; codec replacement
retires that epoch. A validated sequence-tag cache accelerates lookups while
collisions retain the newest-first history search. Render callbacks recheck
codec ownership at acknowledgement, including callbacks paused across replacement.
Duplicate callbacks retain their ACK behavior but contribute at most one split
diagnostic per arrival. Host ACK lookup uses an offset for contiguous sequences,
including wrap, and the original search for discontinuous sequences. Reports
summarize outside the tracker lock and recycle their sample storage afterward.
Windows of at most 64 samples are sorted; larger windows use sorted/reverse
fast paths or select the p95 and p50 order statistics and scan the upper tail
for the maximum. T597 measurements
recorded exactness checks and distribution-dependent costs, without claiming a
frame-latency improvement. A T404 replay
recorded the earlier sort-based implementation, lookup tradeoffs and allocation
counts.

</details>

<details>
<summary>Process ownership, cleanup, buffers and settings</summary>

## Processes and settings

Requested stream settings and applied helper configuration own separate copies
of the same capture geometry value. It includes pixel dimensions, physical
dimensions, frame rate and stream scale. A change to any of these fields causes
the Linux capture manager to retire a running helper before it applies the new
configuration.

### Host retirement bounds

Host control waits and resource lifetimes are separate. Process, session, native
control-worker and capture-task owners reserve capacity before spawning work.
Timeout, cancellation or owner drop transfers unfinished ownership to a bounded
retirement pool; capacity becomes reusable only after actual reap/join and
associated cleanup. A stuck item therefore consumes its slot instead of allowing
unlimited replacement. Other admitted items can still finish. Admission errors
are explicit and do not trigger automatic retries.

Native thread joins and dependent-resource destruction run on isolated cleanup
threads, at most one per retiring admitted owner. This matters because a thread's
`is_finished` can precede its thread-local destruction. Cleanup panic retains the
slot as quarantined; sibling retirement continues. The shared observer polls
pending records with a 5–100 ms exponential observation backoff, reset by
admission or completion. Empty or entirely quarantined pools block until a new
admission. Captured commands retain 1 ms observation for the first eight idle polls,
then back off to a 10 ms cap,
reset on output progress; waits are clipped to the caller’s deadline. These caps
trade up to 100 ms retirement-publication latency and 10 ms command observation
latency for fewer idle wakeups. Only original native completion releases
capacity. These are control deadlines, not real-time guarantees
against a stalled executor, kernel or filesystem.

Environment settings apply to the host process. Capacity pools read their setting
on first use; restart the host after changing capacity. Invalid, zero and
out-of-range values are rejected. Set these through the launch environment or a
systemd user-service environment override.

| Setting | Default | Accepted range | Tradeoff |
| --- | --- | --- | --- |
| `BLENT_MONITOR_WORKERS` | 1 | 1..64 | GUI monitor-discovery owners, including stalled or retiring workers. |
| `BLENT_WIFI_ATTEMPTS` | 8 | 1..64 | Active/retiring Wi-Fi attempts; one owner per address until native join. |
| `BLENT_CONTROL_WORKERS` | 8 | 1..64 | Shared camera/audio/persistence control threads, including retiring owners. |
| `BLENT_CONFIG_WORKERS` | 2 | 1..64 | Independent reusable configuration snapshot/edit threads and their bounded queue; more workers permit concurrent storage calls, while unfinished calls retain their original slots. |
| `BLENT_PROCESS_LIMIT` | 128 | 1..4096 | Owned command/media children, including unreaped children and dependent cleanup. |
| `BLENT_INPUT_LIMIT` | 64 | 1..4096 | Linux input backends, including unfinished constructors and original device identity cleanup. |
| `BLENT_SESSION_LIMIT` | 64 | 1..4096 | Session supervisors, including unfinished worker handles. |
| `BLENT_TASK_LIMIT` | 64 | 1..4096 | Independently owned capture/media tasks, including started blocking work. |
| `BLENT_ADB_MAPPING_LIMIT` | 16 | 1..4096 | Active and retiring temporary camera/audio mappings; each retains its cleanup worker and endpoint reservation. |
| `BLENT_INPUT_WORKER_LIMIT` | 16 | 1..4096 | Active and retiring direct-input workers; stalled native calls retain their original thread and admission. |
| `BLENT_DISPLAY_ROUTE_LIMIT` | 16 | 1..4096 | Active and retiring display ADB route owners; each retains its original worker and device/local-port leases until settlement. |
| `BLENT_ACTIVITY_LIMIT` | 1 | 1..4 | Active and retiring host-activity sources; each retains its admission until original retirement. |
| `BLENT_DISPLAY_CONTROL_CLIENTS` | 8 | 1..64 | Concurrent same-user display-control request/reply jobs; further connections wait to be accepted. Read when the monitor binds its control server. |
| `BLENT_REAP_TIMEOUT_MS` | 100 ms | 1..60000 ms | Additional control wait after signalling; persistence uses this as its shutdown wait. |
| `BLENT_SESSION_STOP_MS` | 5000 ms | 1..60000 ms | Session capture grace before abort and bounded final observation. |
| `BLENT_RUNTIME_STOP_MS` | 1000 ms | 1..60000 ms | Linux final Tokio shutdown wait after admitted session/display-route/activity/input/control cleanup settles. |
| `BLENT_ENCODER_STOP_MS` | 1000 ms | 1..60000 ms | Encoder-task completion wait before refusing replacement. |
| `BLENT_CAPTURE_ACK_MS` | 2000 ms | 1..60000 ms | Original capture-control request ACK budget; read when its helper channel is attached. Cancellation does not renew a pending request’s deadline. Expiry requires original-helper recovery, never synthetic quiescence. |
| `BLENT_RUNTIME_HASH_CACHE_ENTRIES` | 64 | 0..256 | Process-local tuning identity digests. Zero disables retention; invalid values reject tuning-cache identity admission. Entries retain paths, stat metadata and digests, never file handles or file contents. |

Linux input reserves its backend admission before session startup, and publishes
its original completion to session retirement before the follower starts. Each
backend admits one follower; its device identity remains exclusive through actual
constructor join, device destruction and retained OSK cleanup. Cancelling a
constructor drops its result receiver, so a late native result is destroyed by
the original worker instead of entering the stopped session. Replacement waits
for original settlement. The process drain retains these input admissions too.
The input and task limits bound active/retiring work; lowering them reduces
resource use but can reject new sessions while cleanup remains pending.

Each input lifetime funds one original constructor receipt, one live/retiring
payload observation and two OSK operation observations. A fixed 4096-slot payload
pool matches the maximum backend admission; each backend admits only one payload
until its predecessor settles. Cutoff removes that payload from the live sink
immediately. Its original native devices remain owned until mapping commands and
remote mutation outcomes settle, then one admitted cleanup worker destroys them.
The same payload grant funds one final OSK restoration task through its actual
join and separate command receipts. Cleanup therefore works even when unrelated
work fills `BLENT_TASK_LIMIT`; no new shared task slot or process admission is
required after cutoff. Failed/unknown cleanup retains the original grant and
identity, while successful cleanup permits replacement.

The shared keyboard gate has a fixed two-receipt pool: one serialized operation
plus its predecessor's completion-publication gap. Read-only queries reserve two
bounded observations for their original child and output collector. Property writes
retain one original native D-Bus worker and its reply. Cancellation retains the
original keyboard-operation gate until settlement; an acknowledged rejection
settles, while a lost reply does not permit another keyboard effect.
A command or native write waiting for an unsettled predecessor polls with the
bounded command cadence: 1 ms for eight polls, then doubling to at most 10 ms
(T1886). Waiting never settles the predecessor; cancelling the waiter only stops
the wait.
Input-owned final restoration inherits the existing input admission after process
cutoff. Query receipts and mutation settlement are distinct from cleanup-task
completion, avoiding a self-wait; the task holds no reference back to its input
lifetime.
Direct daemon restoration reserves its separate one-slot process sponsor after
configuration validation and before startup effects. Shutdown consumes that existing
reservation after cutoff; it never admits a replacement cleanup owner. The direct
`Restoration::run` cleanup workflow awaits original operation settlement, including
remote acknowledgement, and can remain pending indefinitely on an unknown outcome.
Cancelling it transfers that exact operation proof to process retirement; cancelling
before gate acquisition releases the unused reservation without an effect. Unused
reservations also release on startup errors. This cleanup wait is distinct from the
unchanged five-second command-result wait described below.

Native input/OSK mutations use one operation slot per observed command port,
funded by the existing input lifetime or keyboard-operation admission. The caller
has a five-second result deadline. Cancellation or expiry ends that wait; the
original native worker, connection, request and outcome remain owned. Reuse requires
its actual join and acknowledged outcome. Bounded requests own their text fields
(at most 4096 bytes each); no caller or input-payload borrow escapes.

KWin writes resolve the service's unique D-Bus identity and await the original
Set reply. Positive and negative replies from that service settle; broker errors
proving rejection before dispatch also settle. X11 writes resolve the exact creation
name and active output on one connection, validate the matrix property, then await
the original XIChangeProperty check. Pre-dispatch errors and original X11 success
or protocol error settle. Lost transport, foreign D-Bus replies and broker NoReply
remain uncertain and retain bounded ownership. An elapsed deadline or generic
subprocess exit is not a settlement proof. Read-only discovery still uses CLI tools;
production writes no longer invoke busctl, qdbus or xinput. Actual native settlement
allows the input payload, keyboard gate and process retirement to complete.

X11 input payloads add a creation-specific suffix to the checked instance names;
product IDs retain the fixed 0..4095 instance range. One process-owned issuer
stores a CSPRNG 128-bit namespace and a checked 64-bit sequence, with constant
storage and no issued-name history. Issued names are ASCII and at most 69 bytes,
within uinput's 80-byte field. Entropy failure issues nothing and can retry;
sequence exhaustion or a poisoned issuer rejects before cursor preparation or
native construction. The sequence never wraps or reuses a value in this process.
Across process restarts, namespace separation assumes independent CSPRNG output;
it is probabilistic uniqueness, not an absolute collision guarantee.

Constructor, cursor policy and mapper share the exact immutable creation identity.
Remap retains it; detach/reattach issues a new one. Retirement drops local name
copies only after the mapper future is cut off; any original mutation owns its
copied arguments. Stale creation names and nonmatching foreign names cannot satisfy the current
creation's expected kinds. KWin keeps its stable names and does not consume this
issuer, since it persists settings by vendor/product/name. Each X11 mutation and
property reader resolves the exact observed creation name in its current registry;
numeric IDs remain snapshot cache/diagnostic data and are never reused as later
mutation selectors. Name resolution and the write share one connection; this does
not claim atomicity against arbitrary registry changes between lookup and effect.
Ambiguous names reject before dispatch; unacknowledged writes retain ownership.

Display ADB routes keep one original worker through creation, repair and cleanup.
Caller cancellation and Activity/session stop do not settle an unacknowledged ADB
server effect. Empty snapshots cannot retire an unknown creator; cleanup waits for
its original effect, and failed removal retains its outcome. Matching preexisting
and unrelated mappings remain externally owned. Network aliases require a physical
tablet identity before admission, and cleanup rechecks that identity. Stable USB
serial ownership remains available when the device exposes no separate identity.
Temporary camera and audio mappings bind network addresses to the physical
tablet identity before creation. Invitations and cleanup revalidate the binding.
A changed or unavailable identity retains the original worker and both endpoints.
Retained display cleanup checks a validated ADB inventory before device-specific
identity and mapping queries. An absent or unready serial retains every obligation
without those device queries. Failed or unsettled cleanup backs off from 100 ms
through 200, 400, 800, 1600 and 3200 ms to a five-second cap, plus command time;
a returning device can wait up to five seconds for its next observation. Every
query still waits for its original command fence. Native unplug/replug CPU and
process-rate acceptance remains unmeasured.
Native display leases use separate device and local-port namespaces: a SHA-256
identity digest names each device lock, and each port has an exact numeric lock.
Lock files remain until runtime-directory cleanup so every waiter sees the same
inode; retained file count follows distinct device identities and ports used. Leases remain held through cleanup and original native
thread exit. Higher capacity cannot override an unresolved endpoint reservation.
Linux keeps the original display ticket closed and reserved while route cleanup
reports failure, including across device reconnect. Graceful monitor shutdown
awaits that settlement. Cancelling or dropping a monitor task transfers no reuse
authority: the route worker still owns its native device/local-port leases.

Direct input uses one original native thread per backend. Command admission and
reply waiting are separate: the controller awaits a cancellable reply without
holding attachment/controller locks or blocking the async executor. Each backend
admits at most 17 outstanding commands (one executing and 16 queued); completed
but unconsumed replies retain admission too. Cancellation revokes that authority,
discards unstarted commands and wakes idle cleanup. A successor waits behind the
original native operation. Backend loss retains the original worker in the bounded
retirement pool until actual native thread exit; dropping a reply cannot revoke a
successor's authority. The session supervisor retains this same original proof
before listener startup, so session/endpoint reuse cannot outrun input retirement.
Failed native release retains its original device/session on that same thread.
The status projection exposes `cleanup_pending`; commands cannot overtake that
cleanup. Retries occur every 100 ms only while release is rejected, with one
warning per cleanup episode. Provisional native sessions are retained before
fallible configuration save. Adapter command/cleanup unwinding preserves the
existing session for retirement. Completion requires successful cleanup and actual
thread exit; an unexpected outer panic/destructor failure cannot pass that fence.
Eventual cleanup assumes native release eventually succeeds. Forced process
termination cannot honor this in-process ownership contract. The Windows process
entry closes direct-input admission after destroying producers/runtime and waits
for original input workers to settle before normal return. This wait has no elapsed
time cutoff; pending native cleanup continues to consume bounded capacity.

The portable USB monitor keeps at most one native retirement record per slot,
installed before the first shutdown await. A pending record excludes its slot,
serial and proven physical aliases; other slots continue polling. Normal shutdown
waits for those original session completions. The original route owner also holds
the session proof, preserving native device/local-port leases if the monitor is
lost. Route cleanup and input completion must both settle before those leases are
released. On setup/refresh failure the monitor stops the session before awaiting
route retirement, avoiding a dependency cycle. Windows display-route cleanup
failure handling/native acceptance remains separately tracked in T1352.

Input WebSocket connections reserve a 16 KiB read buffer by default (owner choice
2026-11-22). Message and frame admission remain capped at 64 KiB. Across the
16-handler ceiling, configured read capacity is 256 KiB; this excludes payload
queues, socket/kernel storage and other runtime allocations.

While awaiting direct input, a socket reads ahead at most 16 frames of at most
64 KiB each. Close, read failure or overflow revokes the controller; buffered
frames preserve wire order and are discarded at cutoff. This bounds the extra
per-connection payload to 1 MiB, plus the current/incoming frame and transport
buffers. There is no detached per-command waiter or unbounded result queue.

Larger capacities allow more concurrent work and retain more memory/handles when
resources stall. Shorter waits return control sooner but can report incomplete
retirement during ordinary cleanup. Process retirement reports graceful exit,
exit after signalling, or incomplete retirement, together with a completion
ticket and a typed `RetirementError` when grace is unrepresentable or signalling
fails. Invalid grace skips waiting, reports incomplete retirement, and transfers
child/lease cleanup through the same owner Drop path. Audio uses a 500 ms grace, camera children 1 second,
and capture children 1.5 seconds after SIGTERM; the reap budget follows. Camera
producer collection has a separate 3-second bound. Camera device locks and
capture FIFO inode leases survive unconfirmed native retirement. FIFO replacement
requires the previous capture retirement tickets to be complete.

Session state can be `Retiring` after control returns, followed by `Stopped` when
all owned session task handles finish. The Linux daemon observes primary-session failure,
extra ADB-session failure and unexpected connection-monitor loss (T1510).
It logs the cause, closes new admission, runs original cleanup and returns an
error so the service unit's `Restart=on-failure` can act. A simultaneous explicit
shutdown takes precedence. Extra ADB liveness is checked on the existing monitor
turns; reporting failure precedes its potentially delayed native cleanup. Cleanup failures publish `Failed`, including
late failures observed by retirement ownership; a prior failure is preserved.
These tickets describe their particular owner: nested native children/tasks retain
their own admissions and completion tickets. An already-committing configuration
transaction retains its atomicity and result after its control wait expires;
queued transactions are cancelled.

Started blocking work cannot be stopped by task abort. Optional native encoding
runs in a supervised process, with parent-death signalling, generation checks and
bounded compressed packets. Shared raw leases survive until codec final reference
release inside the worker; replacement waits for actual child retirement. A stuck
worker retains capacity until reaped. This does not recover a GPU/kernel-wide hang.
The Linux daemon registers and retains SIGTERM/SIGINT observation before reading
configuration or admitting resources. An independent observer latches a stop and
immediately closes process admission, including while initialization is blocked.
Configuration validation still runs and reports its original failures; only a
typed admission-cutoff rejection caused by a requested stop becomes a graceful
exit. A startup checkpoint precedes runtime/PID publication; later admissions
serialize against the same cutoff. Existing owners retain their original cleanup
proofs, and a remembered stop reaches the normal shutdown workflow after startup.
The Linux entry point closes session/display-route/activity/input/control admission on normal
return, error return or unwind. It asks active session/route owners to stop and
keeps Tokio running until all original completion tickets settle, including the
activity source stopped or cancelled by daemon teardown. Its process registry
retains at most 12421 pending observations (session/route/input maxima of 4096 each,
four activity sources, shared/config control-pool maxima of 64 each, and one
direct keyboard-restoration sponsor). Custom
control pools consume the same total observation bound; they are not collectively
limited to the shared pool's 64 slots. Explicit exhaustion rejects new work even during the gap
between pool release and completion publication. The pools remain the resource owners; the registry retains only
original completion observations. Failed cleanup keeps the process alive and
prevents new admission. Eventual exit requires original cleanup to succeed and
native/task retirement to become observable; a deadline does not grant release.
The daemon entry retains its PID publication and signal listener through this
drain, including failed startup and unwinding. Pending observations are logged
immediately and every five seconds, grouped by their admission source locations.
These groups identify code ownership sites, not independently enumerated kernel
objects. Repeated SIGTERM/SIGINT requests log that original retirement is still
pending; they do not release resources or escalate to a forced kill (T1509).
Only after this drain does the final Tokio shutdown budget apply. Any unrelated,
unadmitted blocking work still running after that budget ends with process exit,
as covered by the separate bounded-runtime fixture; this is not a successful
native-retirement report. Control worker observations include original thread and
TLS destruction. Before draining these proofs, shutdown closes the static shared
configuration executor's queue and transfers its original workers to retirement.
Initialization and queue cutoff are serialized; process admission closes first,
so an unfinished initializer cannot delay the other producers' cutoff. Queued
requests are discarded under the existing panic boundary; already-started storage
calls retain their actual outcomes. Idle shared workers no longer pin exit, and
retained Store views cannot submit work after process cutoff.
The Wi-Fi process-exit fence remains independent.
The Linux GUI runs its eframe workflow on the calling thread inside the same
runtime owner. Window closure, GUI errors and unwinding retain admitted media
controllers through their original native thread/TLS completion before process
exit. The adapter adds no ownership to the separate status/update/action threads;
those retain their existing contracts. Non-Linux GUI entry behavior is unchanged.
Windows job/reaper acceptance and native counters are not established by these
Linux results. Their former T737 tracking was retired without claiming completion;
the current Windows validation obligations are listed in [TODO.md](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/TODO.md).
Command output also has the byte and collection bounds below.


### Command output limits

`SyncCommandExt` and `AsyncCommandExt` collect stdout/stderr through two bounded
kernel pipes and one admitted native collector. The collector alternates 16 KiB
reads between streams, checks byte limits before extending either result buffer,
and returns an explicit `InvalidData` error on overflow. No temporary output
files grow on disk. Async callers receive moved buffers through a one-shot
channel; pipe reading and buffer allocation happen off their executor. Both
stdin delivery and child completion are watched alongside collector failures.
Overflow therefore interrupts a child that is blocked while ignoring stdin.

| Setting | Default | Accepted range |
| --- | --- | --- |
| `BLENT_COMMAND_STDOUT_BYTES` | 4 MiB | 1..64 MiB, in bytes |
| `BLENT_COMMAND_STDERR_BYTES` | 1 MiB | 1..64 MiB, in bytes |
| `BLENT_COMMAND_TOTAL_BYTES` | 5 MiB | 1..128 MiB, in bytes |
| `BLENT_COMMAND_COLLECTORS` | 128 | 1..4096 active plus retiring collectors |

Byte limits are read per command; collector capacity is read on first use and
requires a host restart to change. A total limit smaller than a stream limit is
valid and imposes the stricter combined bound. Invalid settings and
unrepresentable command deadlines fail before child creation. Buffers grow on
demand; each allocation's requested capacity is at most the smaller of its stream
and total limits. The sum of the two capacities can exceed the combined *used-byte*
limit when unused buffer capacity is retained, but cannot exceed the sum of those
two per-buffer bounds. Kernel pipe storage and the 16 KiB scratch buffer are
additional bounded storage. Higher limits support larger diagnostics at the cost
of more retained memory; output beyond any limit is an error, not silent truncation.

After the direct child exits, collection drains available buffered bytes without
waiting for inherited writer handles to close. It does not capture an indefinitely
running descendant's later output. Successful child exit preserves its status and
does not signal descendants. Timeout, cancellation or collection failure retains
the existing owned process-tree retirement policy; an already-reaped child's PID
is never signalled again. Delegated or privileged work can still outlive that
process tree. Intentional background launches use `spawn_reaped` instead of output
capture.

The command deadline includes collection, with the configured reap budget
following failure. A held native read cannot block the control executor: its
collector admission and handles remain owned until actual thread cleanup. Unix
uses nonblocking pipe reads; Windows uses its explicit pipe-readiness adapter.
Windows cross-compilation is checked; native Windows execution/counters remain
unvalidated (see the Windows obligations in [TODO.md](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/TODO.md)). Collection start/spawn still involves native OS calls, so this is not a
hard real-time guarantee against a stalled kernel.

`AsyncCommandExt::output_input_retained_observed` is the explicit execution path
for an admitted owner that must preserve a mutation reply. It has no execution or
collection deadline, while retaining the same stdin/output grants, collector
admission and original child/collector proof reporting. Dropping this execution
future still initiates normal native retirement; the mutation owner therefore
keeps it alive after its own caller cancels or expires. Existing bounded command
APIs retain their execution and collection deadlines unchanged.

The C helper is assembled from independently linked modules. `capture.c` owns
the EVDI mode, registered native pixel framebuffer and event callbacks; callbacks receive
that capture context through EVDI's `user_data`. `conversion.c` owns a worker
pool whose jobs borrow input, output, dirty masks and horizontal spans until
conversion completes.
Native and scaled conversion retain their separate inner loops and BT.709 math.
By default, the helper sets a ceiling from startup CPU affinity (minus two,
clamped to 1..128 participants including the caller). The Linux-only
`conversion_threads` setting accepts 0 for Auto or a manual 1..128 capacity,
independent of the affinity heuristic. Auto starts with the caller alone.
Each new mode caps participants at the full-frame job count (one per 262144
source pixels rounded up, limited by output chroma rows). For complete
unscaled frames above 262144 pixels Auto budgets at least four participants
within those row and affinity limits. Partial updates retain their original
work budget. At 640×480 this trades two extra worker stacks for lower p95. A change in count
joins the old pool between conversions before starting replacements. Logs
report the ceiling or manual request and actual counts on pool startup.
Dirty-work size limits the active
jobs; empty masks skip dispatch, small updates stay on the caller, and selected
workers divide dirty rows equally. Work size counts the actual span width;
every buffer retains its own stale-region history. This is a per-helper work
budget, not a global CPU-time quota;
conversion measurements recorded thread,
vectorization and multi-session tradeoffs.
The Linux-only `pipe_capacity_mib` preference is published atomically in the
private runtime directory after startup/configuration save. Saves retain the
cross-process configuration lock through publication, and startup reads the
latest preference under that same lock. Concurrent GUIs and startup cannot
publish an older snapshot after a newer save. Publication failure preserves
the saved preference and reports an error; a later startup can retry it. Any
requested daemon restart happens after releasing the configuration lock. The FIFO writer
checks it on open and at most once per second between complete writes. Linux
refusals retain queued bytes and are retried; T226 inode retirement remains
independent. The helper reports `F_GETPIPE_SZ` over its existing stdout channel; the host
publishes a private status snapshot bound to the helper process and FIFO inode.
GUI status never opens the FIFO, so it cannot wake an encoder waiting for its
writer or interfere with frame/EOF delivery.
See [pipe capacity](pipe-buffer.md) for settings and host-limit instructions.

`frame_exchange.c` owns three frame slots. Each slot contains an NV12 buffer,
its dirty-row mask and horizontal spans, and the frame's capture timestamp.
Publication and writer claims rotate whole slots under the exchange mutex.
EVDI rectangles are clipped and expanded to complete scaled
2×2 chroma blocks. Each dirty chroma row tracks the enclosing interval and up to two
known-clean gaps. Conversion skips gaps of at least 128 output pixels when
they save at least half the interval. Other gaps are reconverted.
Mask bits determine whether a span is valid, so clearing a bit retires its
interval. New damage merges into every buffer's history, and masks/spans travel
with their pixel buffers through publication and writer claims. Initial buffers,
mode changes and the existing 64-rectangle overflow fallback refresh all pixels.
A region replay measured local
conversion savings and full-frame overhead. The FIFO still carries complete
NV12 frames into FFmpeg; H.264, Android decoding and the wire contract are
unchanged. This is not a changed-tile network protocol.
Publishing swaps pointers; the writer claims an immutable lease containing the
pointer, size, generation and capture timestamp. The writer selects the latest frame after pacing.
The lease spans every partial write. Mode retirement invalidates the generation and waits for
the lease to end before reallocating; a stalled writer keeps the old allocations
alive until shutdown joins it. The kernel buffer is unregistered before mode
replacement frees it. A media pause invalidates the same way but does not wait
(T2923): the event loop keeps running, the lease and buffers stay with the
writer, and the pause acknowledgement is withheld until the exchange is
quiescent. While the exchange is not ready, the writer's release also writes
the FIFO demand hint that the event loop polls, so that acknowledgement does
not wait for a poll timeout when the hint descriptor is available.

FIFO capture converts and publishes each damaged grab at once. A dispatch of
cursor callbacks records its damage immediately and leaves one conversion
request for the capture loop (T2913). The loop serves it at the shared
publication deadline: in the same iteration when a read period has passed
since the previous FIFO frame, otherwise at the next read deadline, so the
frame shows the latest cursor position at most one read period after it
moved. A grab, mode or reader-refresh frame published meanwhile carries the
cursor and retires the request; without a reader the request is dropped and
the recorded damage waits for the next frame.

`writer.c` owns FIFO pacing and idle keepalives. Pacing follows an absolute
schedule at the target FPS, so write and wait time do not slow the stream. A
write up to one frame period late keeps its slot, which lets the next frame
follow it by less than a period; a write more than one period late restarts
the schedule from the current time (T2914). Any three consecutive frames
therefore span at least one period: the stream can carry one catch-up frame
after a delay, never a burst. `fifo_writer.c` owns the active
descriptor and quarantined inode/descriptor, retaining the same `FIFO_RESET`
contract with the Rust supervisor. Shutdown joins the writer and conversion
workers before freeing their buffers. These ownership interfaces retain mutexes,
condition variables and atomics; moving state into contexts does not replace
synchronization. `evdi_helper.c` applies parsed options, loads the EDID before
device acquisition and owns signals and ordered teardown. `options.c` parses the
CLI and environment, `edid.c` loads and validates the EDID, and `device.c` acquires
an exclusive DRM handle lease. The module test links the C
files separately, while the existing injected-syscall harness retains the full
helper regressions, including sanitizer checks and FIFO recovery integration.

T405 replaces avoidable periodic checks with event or deadline waits. Capture reads dirty rectangles from registered buffer 0 at the configured FPS.
Each loop iteration observes the clock once and waits in `ppoll(2)` for the unrounded nanosecond remainder of the nearer read or shared-ring publication deadline (T2912).
After 250 ms of empty reads, idle checks back off through 250, 500 and 1000 ms,
each capped at the configured `idle_read_max_ms` (100–1000, default 1000).
A changed frame or a cursor, mode, power or resume event restores the active cadence.
A change without such an event can take up to one idle interval to be sampled.
A lower maximum shortens that first-update delay after a static screen and
causes more idle wakeups: up to ten reads per second at 100 ms against one at 1000 ms.
A writer with a cached frame waits
until the 200 ms keepalive deadline, while one without a cached frame waits for
publication or shutdown. Native FIFO writes try nonblocking output first and
wait on `POLLOUT` only after `EAGAIN`; the one-second continuous-stall limit and
partial-frame quarantine remain. That wait also lists an `eventfd` owned by the
frame exchange (T2923). The capture owner signals it after every generation
invalidation (pause, mode retirement) and at shutdown; the writer drains it and
rechecks generation and shutdown, so a full pipe does not delay those
transitions. The wait is entered once and lasts until the stall limit; it has
no shorter periodic recheck (T2939), so only pipe space or that descriptor ends
it earlier. A token
that invalidated nothing costs one retry of the same frame. The handler for
SIGINT and SIGTERM only stores the shutdown flag: a writer blocked on a full
pipe acts on it when shutdown signals the descriptor, after the event loop has
left. The helper blocks both signals
after it connects the display and before it starts the writer and the conversion
workers, which inherit the mask. The capture loop passes `ppoll(2)` a mask that
unblocks them atomically for the wait, so a stop signal that arrives between the
loop's flag check and the wait ends that wait at once (T2976). `ppoll` leaves a
signal pending while a descriptor is ready, so the loop also opens the mask once
after each ready return. The original mask is restored after shutdown.
The helper does not start a FIFO writer
when this descriptor cannot be created. Startup without a reader still retries every
50 ms, and capture without a mode still uses its 100 ms fallback. The open retry
is retained deliberately (T2916): a reader blocked in a blocking `open` of the
FIFO, which is how the stock FFmpeg CLI opens its input, raises no inotify
`IN_OPEN` event until a writer opens the FIFO, so an event wait would never
attach it. Measured evidence: a scratch probe on Linux 7.0.0-48-generic on
2026-12-23 saw no event from a blocked reader within 500 ms, one immediately
from a nonblocking reader, and a successful nonblocking writer open against the
blocked reader. The retry therefore attaches such a reader at its next attempt.

An idle writer gives up a retired reader (T2975). The host retires the reader
and replaces the FIFO inode on every pause and on every encoder replacement
that keeps the helper. A pause wakes the writer, which closes its descriptor,
reports the lost reader to the frame exchange and does not reopen the path
until capture resumes. Resume therefore converts nothing while no reader is
attached and converts once when the replacement reader is. A resume that
overtakes the writer cannot lease a frame for the retired reader: the exchange
withholds every frame until the writer has taken the release. Without a pause,
each idle decision of a writer that holds a cached frame, at most 200 ms apart,
first probes the write end with a zero-timeout `poll`; a pipe without a reader
reports `POLLERR`, and the writer releases it instead of writing a keepalive
into it. This is a bounded recheck and not an event, because the writer waits
on a condition variable and cannot wait on the descriptor at the same time.
Tradeoff: one extra `poll` per idle decision. A release reports
`PIPE_CAPACITY 0 0 0 0 0` like any other close, never quarantines the inode
and keeps an existing quarantine in place.

The optional Rust encoder polls data readiness with a latched `eventfd` stop
signal. A writerless FIFO can report persistent `POLLHUP`, so that state waits
for inode/open notifications instead of polling the FIFO repeatedly. The watch
follows `/proc/self/fd/<reader>` to bind the owned inode even if its path changes.
If notifications are unavailable or the inode moves, EOF retries fall back to
a cancellable 5 ms wait. Codec configuration uses a retained `watch` value:
publication wakes initial-config waiters without a check/subscribe race, while
the five-second startup deadline remains. Video-server stop is also latched;
input-server cancellation follows its owning task and no longer checks an
unused running flag.

The Rust `capture` module supervises settings changes, startup cancellation,
encoder sessions and retry ordering. `capture::helper` owns the helper child,
FIFO creation, preferred-card identity and geometry announcements;
`capture::encoding` owns encoder children/tasks; `encoder_worker` adapts the
independent private protocol to native execution and compressed packet delivery. `capture::cli_encoder` translates policy to FFmpeg arguments and drains its
encoded output. `capture::placement` handles desktop placement, while
`capture::process` provides bounded termination and validated orphan retirement.
Its shutdown diagnostics report the direct child's observed exit status and
retain the capacity warning when native retirement is still unconfirmed.
Capture crash recovery first verifies original helper/encoder retirement, then
waits at the current retry delay: 2, 4, 8, 16 and at most 30 seconds. A pipeline
that has run for at least 30 seconds resets the next delay to 2 seconds; clean
settings/mode transitions do not wait. Display loss or shutdown interrupts the
wait. An unconfirmed native retirement prevents replacement and does not advance
the retry state.
The reader task retains its consumed outcome while its original idle controller
retires. Both session event orders log recoverable read/assembly errors and
restart only after cleanup. A task panic or incomplete retirement fails the
session; strict cleanup callers still receive reader work errors. Cancelling a
cleanup wait retains the original outcome for the next wait.
Display mode loss and shutdown revoke the enclosing attempt before its inner
reader loop handles another event. The supervisor retires the original helper;
that helper's native cleanup disconnects and closes its EVDI device. Teardown
does not send a separate KScreen disable command. Host-activity suspension uses
the distinct retained-monitor quiescence path.
The `media` module owns codec, packet, generation and live-settings contracts,
so streaming, input and encoding do not depend on capture management.
`ivf` reads bounded VP9/AV1 packets and classifies random-access headers.
`framed_annex_b` reads stock FFmpeg tee/framecrc metadata followed by each exact
H.264/HEVC encoded packet from the same pipe. It checks bounded stream metadata,
length, codec, timestamp order and checksum before `annex_b` assembles the packet
using the shared NAL scanner in `annex_scan.rs`. No following picture is needed to flush
the current one. Borrowed complete NALs copy into bounded contiguous access-unit
storage. Keyframe configuration
is inserted before large slices, avoiding a second picture copy at publication.
Immutable `MediaBytes` preserve each queued packet's configuration and full
backing-allocation identity. NAL, access-unit and combined-configuration bounds
apply before queue admission. A CLI assembly report
recorded the ownership limits, real H.264/HEVC decode checks and comparison with
the committed T384 baseline. The [current replay](benchmarks.md#annex-b-packetizer-replay)
uses the production framed reader. The historical unframed measurements remain in the report. A framed packet report
measured the subsequent sparse-cadence improvement. `capture::fifo` owns the
created FIFO inode through an `O_PATH` descriptor, which does not count as a
pipe reader or writer. Cleanup removes only that owned inode if it still occupies
the path; an unstarted manager, a manager already shut down, or an old owner
cannot remove a subsequently replaced FIFO. Partial-frame recovery creates and
pins the replacement before atomically publishing it, then transfers ownership.
This prevents inode reuse during recovery and keeps cleanup bound to the current
generation.
FIFO raw frames still have no in-band
sequence, size or generation header; both processes must use this reset
protocol rather than assuming a close/reopen establishes a frame boundary.

T418 adds a separate shared raw-input adapter for the optional in-process
encoder. `common::raw_frame` defines a portable, versioned packed-NV12 descriptor
and bounded layout; Linux implements handoff through an inherited private
`SOCK_SEQPACKET` pair and sealed-size memfds in `raw_socket`/`raw_memory` and
`raw_ring.c`. This does not implement Windows or macOS native transport.
The helper converts directly into a reserved slot; acquire/release atomics move
it through FREE → WRITING → READY → READING → FREE. The receiver maps pixels
read-only and wraps the lease in a stock read-only libavcodec `AVBufferRef`.
Only the final buffer reference releases the slot, including references retained
by the codec. New sessions and modes use a fresh nonce/generation and mapping;
old leases keep their mapping alive. Descriptor, dimensions, stride, slot, size,
sequence, generation and seals are checked before admitting pixels.

Shared capture runs in the capture loop without the FIFO writer or pixel
exchange allocations. A full ring retains a pending fresh update and coalesces
intermediate captures. The loop attempts publication once after the latest grab.
A pending frame is admitted once per dirty-read slot of the absolute read
schedule and no sooner than three quarters of a read period after the previous
publication (T2911). A read tick therefore publishes the frame it grabbed
whether it ran earlier or later against its deadline than the previous tick,
a pointer-rate stream of cursor updates publishes once per read period, and
an idle or late period does not allow a second frame in the same slot. After
a tick that runs more than a quarter period late, at most three following
frames are published on the spacing deadline instead of in their tick. A
publication that ends after the following read deadline uses that deadline's
slot, so the overdue read's frame is carried by the next slot's publication. Without
a pending frame the last one is republished every 200 ms; resume publishes its
full frame at once.
Setup and release notifications wake it immediately. Missing hints and full
sockets retry after 100 ms. Each shared slot retains
its own dirty-row and bounded-span history (T570/T768). Conversion updates only
that acquired slot's dirty regions and then clears its history; clean-slot idle
publication reuses its existing pixels. Initial allocation and invalidation mark
all pixels dirty. Damage can accumulate while a slot is leased, but its pixels
remain immutable until the final consumer releases it and capture reacquires it.
Cancellation, peer death and partial startup retire owned descriptors and maps.
A matched T418 replay recorded the
libx264 latency improvement and lifecycle regressions. `raw_transport=auto`
defaults to shared memory only for that validated in-process encoder; the stock
CLI/VAAPI path and automatic NVENC input keep FIFO.

The optional native worker drains libavcodec one packet at a time. The
synchronous writer borrows the payload until it writes the complete header
and payload or reports an error. The worker keeps the original packet alive
across interrupted and partial writes. It releases that packet before asking
the codec for another. The parent validates the packet length, allocates
bounded storage and charges its existing delivery budget. Raw shared-slot
ownership is independent of the encoded packet.

The T402 retained-packet fixtures exercise delayed consumers, including
charging a full allocation for a retained subrange. The production worker
uses the stock allocator and has no delayed native packet queue.

### Settings storage and platform boundaries

`blent-config::model` owns the portable settings schema, sanitization and edit
merging. Saves compare each field with the editor's original snapshot, including
nested camera fields, and merge changes into the latest locked configuration.
Unchanged fields retain the latest saved value; the last edited save wins for
the same field. Clearing an optional field counts as an edit. Arrays are merged
as complete values. Its `storage` adapter owns transactional files; `commands`
owns bounded process execution; `linux` owns Linux process/runtime state. Default features
retain the existing Linux API, while `--no-default-features` builds policy and
version comparison without filesystem/process adapters. CI checks that boundary
on WebAssembly; this does not make the daemon or GUI Windows-compatible.

The `platform` feature supplies shared service entry points.
Configuration location queries are fallible,
so missing/relative Linux bases cannot redirect writes into the current
directory. Windows uses known folders and owned process jobs. Its private
runtime ACL/lease foundation passed the scoped
T493 native validation.
The [Windows preview](windows-port.md) implements lifecycle and selected-monitor
touch/mouse; display capture remains unavailable. New GUI and thread-exit
validation gaps remain explicit in [TODO.md](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/TODO.md).

The `blent` library builds attachment ownership, authentication, control and
video transport, bounded encoded queues, latency accounting and session
orchestration for every host target. `session::CaptureBackend` supplies capture
resources and returns owned workers; `input::backend::InputBackend` supplies
injection and follows attachment/mode changes. Native display identity belongs
to each adapter. Linux constructs these adapters around its existing capture
manager and uinput implementation; other platforms must provide their own
implementations before runtime capabilities can be enabled.

Attachment credentials use the operating system CSPRNG through stock
`getrandom`, with shared token comparison in `blent-config::credentials`.
Private token persistence remains a platform responsibility. The video socket's
best-effort send-buffer hint uses stock `socket2`, preserving the existing
128 KiB request without Unix file descriptors in the shared transport.

`blent-config::diagnostics` separates executable/version evidence from backend
implementation and runtime readiness. Its native probe uses platform discovery
and bounded command services; Windows CLI and GUI consume the same report.
The GUI collects versions through its cached background status worker, keeping
dependency probes out of rendering and retaining explicit unsupported states.

### Process responsibilities

- `blent`: daemon, adb monitor, per-tablet sessions, tray and settings state.
  The Linux `session::Spec` constructs native adapters and delegates to the
  shared library's `session::Spec` for every slot. Preparation exposes settings
  before producers start so the
  primary daemon can snapshot persistence and CLI overrides. Both listeners
  bind before any session worker starts. `session::Runtime` owns the capture,
  server, display-gate and shutdown tasks; stopping a slot waits for capture
  cleanup before retiring its remaining tasks. Daemon-wide shutdown reaches
  every slot, while disconnecting an extra tablet stops only that runtime.
  Mode/settings persistence remains a primary-daemon responsibility.
- `evdi_helper`: one per active display slot, leases one free EVDI card.
  Automatic sessions skip connected cards and contend through nonblocking
  exclusive DRM-inode locks. A restarting session prefers its previous card
  when free, then searches other cards; it does not reserve an inactive card.
  Card removal or another application's use can change the assignment.
  The helper publishes the actual card for placement/input mapping. If no card
  is available, it may add one only when the Xorg safety guard permits it.
  Under Xorg, preallocate cards before login; a failed or disallowed addition
  leaves capture waiting/retrying. See [installation](installation.md).
  An explicit helper `--card` pin remains strict and never falls back.
- `ffmpeg`: one per active encoding slot, unless built with the optional
  in-process encoder.
- `blent-gui`: host configuration and start/stop controls. Apply & Restart
  runs one background save and restarts only after successful persistence.
  Controls remain editable during a save; completion preserves those newer
  edits and merges unrelated disk changes into the saved baseline. Save,
  Discard and daemon actions wait for that operation to finish. A save failure
  retains edits for retry; a restart failure still leaves the saved baseline
  current. Closing the process can interrupt a pending job; atomic replacement
  preserves either the old or new config, not a partial file.
  Encoder/display edits on disk generally require a daemon
  restart; tablet control messages can update live settings. The Wi-Fi
  reconnect address is reread from disk for each attempt.

The ADB monitor (`monitor.rs`) consumes device results independently. Discovery
keeps the last confirmed package eligibility while a transport remains in the
inventory. Failed or malformed `pm path` results mean unknown, so they cannot
replace an attached tablet or admit an unverified new one (T413). A successful
package-path response confirms presence; an empty normal absence response
confirms removal. This follows Android's
[package-path command](https://android.googlesource.com/platform/frameworks/base/+/main/services/core/java/com/android/server/pm/PackageManagerShellCommand.java).
Failed, timed-out or malformed device listings also preserve the last confirmed
inventory (T443). A successful, correctly headed empty listing confirms that
no usable device remains; offline/unauthorized entries are not usable transports.
The monitor logs once when a transport becomes `offline` and once when it is no
longer listed that way, and `blent doctor` reports each offline transport as a
failure (T2498). Failed or malformed listings keep the previous offline set.
A USB transport that stays offline for `adb_offline_reset_seconds` gets one USB
link reset at a time (T2499). The shared policy in `common/src/adb_offline.rs`
decides when; the Linux adapter `host/src/usb_reset.rs` resolves the unique
sysfs device reporting that serial and issues `USBDEVFS_RESET`. The reset runs
as the sole global ADB job, so it never overlaps listing or Wi-Fi commands.
Discovery
owns up to four concurrent identity/package probe sequences; device mutation
jobs own up to four forwarding/launch/recovery sequences, with one mutation
owner per transport. The two reverse routes and app launch stay ordered within
that owner. A separate single job serializes this monitor's global inventory
and Wi-Fi reconnect commands. It publishes each completed inventory before
starting a due reconnect. A busy job keeps recovery due until the next free
tick. Independent CLI invocations remain separate.
Existing eligible devices remain available while their refresh is pending.
Known physical identities keep the USB preference and stable primary selection.
Display Stop suppresses every proven ADB alias of that tablet for the service
lifetime. Start on a recognized alias clears the suppression. A replacement
with a different physical identity remains independently eligible.

Every ten seconds, ready display routes also schedule bounded reverse-mapping
verification through the same per-device mutation owner (T557). The portable
`adb_reverse` policy parses the snapshot and rejects conflicting destinations
before proposing missing routes. The host adapter restores only missing video
and control mappings with `--no-rebind`, protecting a concurrent new destination.
Repair keeps the current capture session, credentials and Android launch history;
it does not relaunch the activity. Failures retry on the next recovery cadence.
Camera forwarding has its own lifecycle and is outside this display repair.

Pending extra runtimes belong to the monitor, not to command futures. Disconnect
cancels that transport's work and retires its runtime independently; a retiring
slot cannot be reused until cleanup joins. Promoting an extra to primary retires
its former slot and readiness before replacing its forwarding. Daemon shutdown
aborts and joins inventory/device jobs, then joins all retiring runtimes. Command
cancellation has the delegated/privileged-work limits described in
[development](development.md#lifecycle-command-deadlines); it cannot undo
remote ADB actions already accepted. A
discovery replay measured local fairness and
shutdown without touching EVDI or a desktop.

Attachment metadata is producer-owned (`attachment.rs`). Before forwarding or
launching a replacement, the monitor advances a control epoch and invalidates
geometry synchronously. A boolean presence watch can therefore coalesce rapid
detach/attach without keeping the previous tablet's geometry. Accepted control
sockets capture that epoch before authentication; retired sockets cannot claim
controller ownership or dispatch metadata/input. Each dispatch is serialized
with epoch invalidation, and retirement cancels a stalled control writer.

A direct USB/Wi-Fi handoff preserves geometry only when discovery proved both
transports belong to the same physical tablet. It still retires the old control
epoch. An observed absence or an unknown/different identity requires new native
and physical dimensions. Metadata received during forwarding setup belongs to
the new epoch and survives a delayed display-gate consumer. Extra slots apply
the same rules through their session runtime; their transport migration still
recreates that slot. Capture waits for current geometry before starting a helper.

Daemon startup is arbitrated by an exclusive `daemon.lock` file in the validated
runtime directory. The original open descriptor is retained through PID publication,
startup failure and entry-level native exit drain. A contender still loading its
configuration has no lease and cannot veto another start. The stable lock file is
never unlinked; process exit releases the descriptor. PID files and process scans
remain discovery hints, not startup authority.

The CLI and GUI share the Linux CLI grammar and same-user daemon discovery.
A PID file is a hint: its entry receives priority only after UID, liveness and
full command-line validation. Missing, stale or diagnostic-command PID entries
fall back to process discovery. An active user service routes GUI actions through
systemd; otherwise a live direct daemon takes precedence over an installed
inactive unit. Doctor uses the same daemon validation and one read-only process
inventory. Helpers and encoders are associated by same-user ownership, executable
identity and the configured slot's exact FIFO argument; unrelated capture
processes and concurrent diagnostic commands do not count as orphans. Its
remediation uses validated Blent stop/start operations rather than broad
process-name signals. Linux Stop captures each validated daemon identity and pins
all candidates with PID file descriptors before signalling any of them. It sends
SIGTERM and observes those original handles until the client budget expires;
it never escalates to SIGKILL. A reused PID cannot become the signal target.
Observation timeout leaves the daemon and its native cleanup ownership intact.

GUI status owns a cancellable poll worker. It revalidates a cached daemon
identity each cycle and falls back to an owner/name-prefiltered inventory;
destructive actions retain full discovery. Program/autostart probes expire
after ten seconds or UI action completion. Dynamic setup/session state still
refreshes every cycle; ADB device queries are skipped without live assignments.
Status changes request repaint, while pending actions retain a short repaint
timer. Dropping the window stops future samples after any in-flight probe.
Status-polling fixtures recorded
probe counts, refresh limits and lifecycle regressions.

Autostart uses an XDG desktop entry to start the loaded systemd user unit when
available. This also supports desktops such as Cinnamon that do not activate
`graphical-session.target`; both launch paths start the same unit, which keeps
one daemon. Without an available unit, the entry starts the daemon directly.
The installers and GUI share the service-entry template; the source installer
and GUI also test their generated direct commands against each other. The Autostart checkbox changes only future-login registration. Explicit lifecycle
controls manage the current daemon; direct start/stop follows the same validated
daemon-discovery rules.

The Android foreground service follows the Activity's started lifecycle,
including waiting for connection and graphics-tablet mode; it is not proof
that video is currently being decoded. Window brightness and preferred display
mode are app-local controls, separate from host stream FPS and encoding.

Daemon settings and mode persistence share one filesystem worker with one
waiting queue slot. Their watch channels coalesce subsequent updates while a
transaction is pending. Successful completion advances the settings baseline;
failed edits remain pending for the next update. Shutdown cancels lock waits
and joins the worker, including any already-started filesystem commit. Neither
aborting an async caller nor dropping a handle rolls back an in-progress write.

### Monitor inventory

`host/src/display_desktop.rs` selects optional display adapters and defines the
typed output inventory used by placement, input mapping and diagnostics.
Wayland display-power observation probes the Mutter and Muffin DisplayConfig
interfaces concurrently on the session bus. Each probe checks the original bus
owner and reads `PowerSaveMode` within its acquisition deadline. If neither
interface supplies an observation, or both claim authority, the capability is
unavailable. A failed initial read from a known owner remains subject to the
source recovery rules. X11 keeps its independent DPMS probe.

`host/src/kscreen.rs` owns the KScreen commands, parser and placement adapter.
Placement derives logical bounds from pixels and scale; input
mapping chooses a connector; diagnostics report raw mode dimensions and color
profiles. They share parsing without conflating these policies. Missing fields
retain the established defaults, and a missing connector name remains distinct
from an empty name. Graphics-tablet mapping prefers an enabled physical output
marked primary by the current `priority: 1` schema,
then falls back to the first enabled physical output in inventory order.

</details>

<details>
<summary>Exact wire formats and Android decoder contracts</summary>

## Protocol

Slot indices start at zero. Default video port is `8890 + 2*slot`; default
input port is `8891 + 2*slot`. Both listeners bind to `127.0.0.1`; configured
base ports must leave non-overlapping valid ports for every slot.

Applications require both connections to present the same 64-character hex
credential for their logical tablet attachment. Detach, replacement and slot
reuse invalidate that credential and its connection leases. A proven same-tablet
USB/Wi-Fi handoff preserves the credential but retires the old connections.
Video authentication has a three-second deadline; WebSocket upgrade and input
authentication share a three-second accept-to-authentication deadline.

Initial attachment, explicit reconnect and authentication retries deliver
credentials through the shell-permission protected `TokenReceiver` broadcast.
Only an enabled, fresh-attachment auto-launch may open `TokenActivity` and the
launcher. Credential delivery alone starts no Activity or foreground service.
A started Android session observes token
changes and reconnects with the new credentials. A stopped session stays stopped
and consumes the latest stored token when the user returns. Update host and APK
together; the token receiver is required for this recovery path. Tokens travel on ADB shell stdin,
never in the local ADB process arguments. Fake-ADB and API 27/34 lifecycle tests
cover delivery, permission declarations, active rotation and background resume;
physical replay is not established by those fixtures. The broader T382
validation campaign is closed as `wont_fix` for now.

### Video TCP

The application client sends exactly 64 ASCII token bytes, with **no newline or
length prefix**, before receiving video. The low-level server API also supports
an explicitly unauthenticated standalone composition for isolated callers/tests;
applications do not expose it. That composition sends immediately and accepts no
client prefix. After authentication, any client bytes are unexpected and close
the viewer. EOF releases its capture subscription even without frames.

Transport liveness is mandatory. There is no control offer, socket acknowledgement
or worker capability switch. Presence belongs to the original admitted socket;
closure revokes its read-only view. A replacement acquires its own presence only
after admission. No old acknowledgement or optional token prefix is consumed.

Capture observes viewers through the independent read-only `ViewerActivity`
contract. Each original queue receiver owns one membership; its drop removes that
membership and actual subscription together. The registry retains weak membership
references and reads the original connection's presence source without copying
mutable authority. Liveness readiness requires viewers present and every member's
source active; unmanaged receivers and closed sources deny it. Membership changes
and original source closure wake an observation armed before reading current state.
Old observations may retain read views, but cannot retain membership or grant a
replacement permission. Empty/closed views wait without periodic polling.
Production TCP admission bounds viewers to sixteen. These observations provide
policy input, never native retirement proof.

Android always accepts the strict type-2 contract: body length 2, type byte 2 and
version byte 1, with no codec/frame/render callback. After the existing initial
configuration wait (at most five seconds), an admitted idle socket gets one
six-byte liveness record every two seconds without requiring pixels or an encoder.
Successful configuration/frame writes reset that deadline; obsolete queued frames
do not. `BLENT_VIDEO_LIVENESS_MS` accepts 100–5000 ms (default 2000): shorter
intervals add traffic/wakeups, longer intervals reduce them while remaining below
Android's ten-second read timeout. Invalid values reject the connection before it
subscribes or requests an IDR. Existing one-second whole-write and batch deadlines
also bound liveness writes.

The server sends:

| Field | Encoding |
| --- | --- |
| Packet length | Four-byte unsigned big-endian integer; excludes these four bytes, includes type and all payload bytes |
| Packet type | One byte: 0 for codec configuration, 1 for frame, 2 for liveness |
| Type 0 payload | H.264/HEVC Annex B parameter sets, or the [VP9/AV1 configuration envelope](video-codecs.md#framing) |
| Type 1 payload | Four-byte unsigned big-endian sequence number, then encoded access-unit bytes |
| Type 2 payload | Exact version byte 1; whole body length 2; every admitted original socket |

The codec is announced on the input/control connection; there is no separate
codec-name field in the video packet header.

Each session retains at most eight broadcast packets and admits at most sixteen
video connections, including pending authentication. `video_queue` also limits
admitted encoded backing storage to 32 MiB per session: frame and CSD clones,
queued batches, initial/last-sent headers and slices share one charge until their
last owner drops. A slice retains the original allocation's full capacity.
Encoded storage cannot move into another session without new ownership/accounting.
Four sessions therefore admit at most 128 MiB of this storage; this is not a
process RSS cap. Unpublished encoder/parser buffers, allocator metadata, raw
frames and kernel socket buffers are outside that bound.

Frame payloads must fit Android's existing 8 MiB + 1 wire-length limit (including
type and four-byte sequence); CSD has the same wire limit without a sequence.
A refused frame starts an IDR recovery interval: dependent frames are refused
until an IDR is admitted. The optional encoder receives a keyframe request;
CLI FFmpeg keeps its existing periodic IDR schedule. Sequence allocation and ACK
meaning remain unchanged. Initial cached CSD is charged and validated before
it is sent, even when no frame has arrived.

A whole framed write and a whole retained batch each have a one-second deadline.
Expiration closes that viewer and releases its subscription; a partially sent
packet is never resumed on a new connection. Batches reuse bounded deque storage,
consume at most eight packets per drain, and retain the existing latest-IDR
backlog rule. Control admission remains independently capped at sixteen sockets
with its three-second upgrade/auth deadline.

### Input/control WebSocket

The first message is `{"type":"auth","token":"…"}` when authentication is
required. A representative host greeting is valid JSON:

```json
{"status":"connected","width":2960,"height":1848,"video_width":2960,"video_height":1848,"bitrate":20000,"fps":60,"codec":"h264","pen_only":false,"touch":true,"pen":true}
```

The server sends `status: "mode"` for subsequent mode/settings notifications.
`video_width` and `video_height` describe the requested encoded dimensions for
[decoder capability negotiation](video-codecs.md#negotiation).
Android validates codec, encoded dimensions and FPS as one control format for
both capability queries and decoder setup. A format change retires the old
receiver generation before publishing all fields and restarting. Native panel
updates do not overwrite the negotiated size, and queued greetings from retired
control connections cannot apply it. Initial greetings must provide codec and
both encoded dimensions; missing fields stop video instead of inventing a size.
Partial updates may retain fields from an established valid format. Explicitly
malformed formats stop video instead of configuring an unsupported size. VP9/AV1 also retain their framed configuration headers.

`codec` is `h264`, `hevc`, `vp9` or `av1`. `bitrate` (kbit/s) and `fps`
come from the same encoder-settings read guard; both are omitted when no shared
settings source exists. Android exposes the validated pair as an observation
bound to the original control connection. Missing or malformed members cannot
form a pair; connection cutoff clears the observation. The coordinator uses the
current observation to seed the settings UI without creating saved overrides.
Draft edits keep their chosen fields while untouched fields follow host updates.
`width` and `height` describe the requested virtual-display geometry before
stream scaling. They share the same settings snapshot as FPS, codec and encoded
dimensions, including after negotiation and reconnect. Before negotiation the
configured geometry is used; without shared settings, startup input dimensions
remain the fallback. These requested sizes do not confirm display attachment.
An invalid resolution/FPS update leaves the settings watch unchanged, so it
cannot retire the working capture session. The requesting control socket receives
`status: "settings_rejected"`, an `error` string and the current `fps`/`bitrate`.
The operation field identifies config, resolution, or mode. Only a config refusal rolls back stream overrides.
Rejected config replies also echo the submitted fields in `requested`; Android
checks the echoed request against the last submission for each affected field
and checks the connection generation again when the UI callback runs. A matching
rejection restores the confirmed value for that field in preferences and reconnect
parameters. Later independent edits survive, including edits made while the
callback waits. The settings sheet shows the rejection reason.

The Android client marks its control connection authenticated only after
`status: "connected"` from the current socket. Disconnects clear that state;
callbacks from replaced sockets cannot restore it. Rust serialization and
Android's pen-mode UI use the same `control-connected.json` regression fixture.

`MainActivity` is Android's composition and lifecycle entry point. Its
`SessionCoordinator` owns control/video transitions, token replacement, user
settings events and observable state for that Activity instance.
An unexpectedly ended display worker retries while the display is still wanted,
with delays from 500 ms to 30 seconds. Connected display status resets the delay.
The application-owned worker lane still requires original native retirement
before starting a replacement. If the original process exits after receiving
the surface and before confirming its release, the next display admission
recreates that SurfaceView. The worker confirms native retirement and its Surface release separately from any execution error. An absent or failed release confirmation requires a fresh SurfaceView after the original worker dies.
Stop, lost surface, changed routes and a newer
Activity cancel or supersede the old retry; no retry grants new display consent.
Worker-event mailboxes keep 32 ordered events within a 512 KiB encoded-text
budget and one replaceable rendered receipt within its own 512 KiB encoded-text
budget. These are serialized-text bounds, not total JVM heap measurements.
The worker encodes once and the receiving Binder thread decodes once. Event
consumption runs on the default coroutine dispatcher; render acknowledgements
reach the synchronized control sender directly, while presentation adapters
dispatch status to their existing UI owners. Ordered-event exhaustion still
fails closed; receipt replacement cannot exhaust that queue. Native retirement
continues to require the original worker's settlement. A generation-matched
terminal event lets the parent request worker exit immediately, including after
Stop. Without that event, the existing 500 ms grace remains. Terminal events
never prove process death: replacement still waits for the original Binder
death and completion of outstanding START, STOP, EXIT, death-link, unbind and
unlink calls. The resource lane or metadata query keeps one original cleanup
job across bounded waits. A late completion can return its slot. A failed
native cleanup keeps the slot unavailable. Direct worker callers retain the
same obligation and can resume waiting after a timeout.
Its `ReleaseCheckOwner` owns the optional update request independently of media
work. It cancels unfinished requests on stop or when checks are disabled, and
checks request generations again when queued results reach the UI. Resuming
can retry a cancelled check; a completed check is not repeated for that Activity
unless the preference is disabled and re-enabled. `HttpReleaseChecks` uses
OkHttp's asynchronous calls with a 15-second whole-call deadline, in addition
to 10-second connect/read timeouts, so a trickling response cannot retain the
request indefinitely. Tests use injected calls and a local HTTP endpoint.
`ActivityWindowPolicy` owns brightness/refresh overrides, immersive mode and the
orientation sensor. Focus regain still rereads the saved window preferences;
backgrounding stops streaming and unregisters the sensor. Preferences affect
only this app's window, preserving other apps' system display settings.

Compose rendering (`BlentUi.kt`) observes `StreamPresentation` and immutable
`SettingsValues`; it emits `SettingsEvent` commands instead of accessing Prefs,
VideoReceiver or TouchCapture. The settings sheet composes focused display,
orientation, mode, stream and update sections. Draft bitrate/FPS changes still
require Apply, which sends only fields edited away from current host values.
Persisted overrides contain only explicit fields and are resent on reconnect.
The clear action removes retained intent and revokes outstanding settings notices;
it does not undo already accepted host changes. Rejections retain only previously
explicit fields, updated to the confirmed host values. Local display controls apply
immediately. Recomposition does not
create/restart a session, and queued video/control callbacks retain their
ordering and generation checks. Hidden statistics no longer start a one-second
presentation sampling loop; visible statistics still update once per second.

`StreamingPowerBinding` observes the original Activity and control source.
The application-owned power runtime admits only current foreground requests;
queued callbacks cannot restore a retired owner's demand. `StreamingService`
handles foreground notification and delivery, while the isolated `:power` worker
owns native wake locks. A failed service start is reported without killing the
independent media sessions. Stop withdraws demand immediately; actual lock,
worker and queued-call retirement remains independently required.

Normal eligible display work requests CPU and Wi-Fi wake locks. Battery saver
omits the CPU lock and retains Wi-Fi only for active network or unknown-route
media. Confirmed USB withdraws Wi-Fi demand immediately; inactive network demand
has a five-second grace. Paused, unavailable or background display work requests
no display wake locks or screen-on flag. Camera/audio consent stays independent.
Brightness, refresh, FPS, scale, quality and decoder profile do not change with
this switch. The [wake policy](display-wake-policy.md) defines the full state table,
original-owner checks and cleanup barriers.

The monitor supplies actual ADB transport to each attachment generation. The
accepted control lease snapshots that route into an optional `transport` greeting
field (`usb` or `network`), independently of physical identity. The host omits the
field when the route is unknown. Android treats missing or unrecognized values as
unknown and resets the observation on connection retirement. Active media on an
unknown route retains Wi-Fi wake demand in battery saver. The loopback socket
address and USB charging state never determine the route. Network ADB can use a
medium other than Wi-Fi; this metadata does not identify the radio.

### Android decoder lifetime

Android's `VideoReceiver` coordinates run generations, Surface readiness and
visible connection state. `VideoTransport` owns the socket from before blocking
connect until retirement, with a socket factory for tests; an old worker closes
only its own socket. `VideoPacketReader` owns reusable framed-input storage and
passes borrowed config/frame payloads through `VideoPacketSink`. Consumers finish
using that storage before the next read. Framing tests cover split headers,
payloads, EOF, invalid lengths/types, sequence wrap and buffer growth.

`DecoderSession` owns MediaCodec, its render/callback threads and the output
watchdog, with injectable codec/thread factories and clocks. Receiver and
decoder retain a common monitor for Surface/generation handoffs. Blocking input
and output operations borrow a `CodecLifetime` outside that monitor. Retirement
closes admission, detaches the codec and waits at most 500 ms for its cleanup
worker; native stop/release waits until every borrowed operation finishes. A
process-wide retirement registry prevents a newly created Activity/receiver
from allocating another codec while native cleanup remains unfinished. This is
a retirement barrier, not a one-active-codec limit. A permanently stuck native
call retains its storage and prevents decoder reconnection in that process.
Codec setup runs on the receiver's I/O worker. It reserves a startup under the
shared monitor and process-wide startup gate, then creates, configures and
starts the codec outside the receiver monitor. It rechecks ownership and
Surface/run validity between stages and publishes the finished codec under the
monitor only if the attempt is still current. Invalidating a pending startup
prevents publication; the worker retains its local codec until the native call
returns, then retires that unpublished codec. The startup gate prevents another
attempt across Activity recreation until this attempt finishes; unfinished
native cleanup continues to block new allocation through the retirement registry.

Codec invalidation interrupts the transport so reconnect obtains fresh
configuration and a keyframe. Feeds check run generation and codec identity;
the input adapter is published with the codec owner, consumer and timing epoch
and detached with that decoder.
Output workers revalidate ownership before updating the watchdog. Render
callbacks revalidate ownership before acknowledgement. `FrameTiming` owns
arrival/release measurements per epoch; `ReceiverStatistics` retains separate
counters for each run.

Production keeps synchronous input/output and the current default hint policy;
negotiated decoder selections remain authoritative when present. DecoderSession
captures format, callback and output adapters for each admitted startup. Public
packet/output contracts are independent of Android and the concrete lifetime
owner; native adapters borrow the original codec through DecoderCodecAccess.
CodecInputAccess provides the shared slot admission, complete-fill validation and
submission path. PresentDecodedOutput presents every output without lookahead.

CallbackDecoder, DecoderMailbox, direct input, supported/unhinted hint alternatives
and render-latest policies belong to `scripts/benchmarks/android-decoder/experiments`.
They are included in standalone replay and normal regression tests, and excluded
from application production source sets. Experimental callback operation confines
codec input/output to a Handler and
owns at most two detached access units, including the one being submitted.
Admission and pending input share a 200 ms deadline; expiry resets/reconnects
rather than dropping a dependent encoded frame. Closing the mailbox wakes
blocked producers. Callback mode does not call synchronous dequeue methods.
The normal-priority callback Handler is separate from the selectable synchronous
output-thread priority. A decoder replay
recorded the measured tradeoffs and the limits of render-notification timing.

The replay-only synchronous input path uses `ChannelPacketReader` and
`DirectReplayInput.feedReplayInput`, sharing production native input admission.
The reader belongs to `scripts/benchmarks/android-decoder/input`; it is included
in the standalone replay and normal regression tests, not the production APK.
It validates the wire prefix before borrowing a codec input slot, reads the
payload into that slot outside the receiver monitor and queues only a complete
payload. An absolute packet deadline and channel close bound transport reads;
retirement keeps borrowed native storage alive until the reader returns. This
path requires its caller to close the transport on retirement and is incompatible
with the callback mailbox. `VideoReceiver` continues using reusable heap staging:
a socket-input replay found no useful
latency improvement on the measured tablet. Direct buffers remove one application
copy here; they do not establish kernel-to-decoder zero-copy.

Android's `SessionCoordinator` holds `ControlSession` for the WebSocket,
authentication and reconnects. `ControlGreeting` reads host input, format and
mode observations. `ControlSettings` retains stream settings across reconnects.
`ControlCapabilityReports` uploads decoder capabilities for the original socket.
`TouchCapture` binds the input
surface to `MotionTranslator`, which owns pointer slots and ordered Android
samples. `PenMessage` and `TouchMessage` own their JSON field layouts. Connection
callbacks and touch handling share the `TouchCapture` monitor so input cannot
overtake the opening handshake. The control session accepts a WebSocket factory
for isolated tests.
Host control transport/controller leases live in `input.rs`; `input/wire.rs`
owns the JSON schema. Dispatch uses narrow `InputSink` and `SettingsSink`
interfaces. The Linux backend owns uinput devices and follows attachment, mode
and card changes; KWin/X11 output selection lives in its mapping adapter.
`SessionSettings` applies geometry/configuration policy, including the existing
live persistent auto-resolution setting. Greetings still snapshot live encoder
settings. Adapter contract tests run without desktop services or real devices.
Malformed controller input retains the connection and emits at most one warning
per second per listener, including controller replacements. Each warning reports
the number suppressed since the preceding warning. Parser errors and frame text
are independently escaped and limited to 256 bytes plus a truncation marker;
formatting stops at the bound rather than constructing the complete diagnostic.

`input::event_writer` serializes native `input_event` fields into a reusable,
zeroed 64-event buffer per device. Each existing `SYN_REPORT` boundary flushes
that frame immediately; proximity, button and tip frames stay separate and no
future input sample is awaited. Native sizes/offsets come from libc, keeping
timestamps and padding initialized without reading Rust struct padding. The
writer retains `write_all` short-write/interruption handling. A failed batch is
retired before I/O so the next sample cannot replay a delivered prefix; already
accepted kernel events cannot be rolled back. Overflow fails without emitting
a partial batch, and dropping a device does not flush unfinished input. Generic
writers exercise the same pen/touch methods in the normal regression suite.

The shared `input-motion.json` fixture is checked against Android translation
and Rust deserialization/serialization; stylus history has separate ordering,
pressure, tilt and eraser coverage.

Every control send checks transport acceptance. A refused send cancels that
socket, clears authenticated state and local touch slots, and schedules a new
connection. Host controller teardown releases active contacts. Interrupted input
is not replayed; accepted samples keep their original order. The latest encoder
settings are replayed on reconnect. A pending mode choice survives refusal and
is cleared once queued; queue acceptance does not prove delivery or host adoption.
No second application queue or history/ACK sampling is introduced.

Scalar counters record accepted/refused sends, current and peak socket queue
bytes, and Android sample age at enqueue. They retain no message content and are
logged on explicit disconnect. Queue bytes exclude framing and OS buffering;
sample age uses Android uptime and excludes time waiting inside the socket queue.
See the [replay workload and measurement limits](benchmarks.md#android-control-replay).

Examples of individual client messages (one JSON object per WebSocket message):

```json
{"type":"touch","x":0.5,"y":0.3,"pressure":1.0,"action":0,"slot":0}
{"type":"pen","x":0.5,"y":0.3,"pressure":0.8,"tilt_x":12.0,"tilt_y":-3.0,"eraser":false,"button":false,"action":2}
{"type":"resolution","width":2960,"height":1848,"width_mm":314,"height_mm":195}
{"type":"config","bitrate":20000,"fps":60,"encoder":"h264_nvenc"}
{"type":"mode","pen_only":true}
{"type":"rendered","seq":1234,"decode_us":14200}
```

The `resolution` record carries Android's logical display pixels in landscape
order for Auto resolution. Blent re-observes them on display and configuration
changes. It retains the first usable physical size estimate for that display
within the Activity so a pixel mode change does not resize the EDID in
millimetres. Manual host dimensions continue to select the virtual desktop
size independently. Android's active physical mode is a separate observation.

Android publishes `tablet_resolution_state` after the authenticated greeting.
It includes the active physical pixel size, a bounded list of supported sizes,
the window's availability and a revision. The desktop targets the original
tablet display lease, controller and revision. The host allows one pending
`tablet_resolution_request` at a time on that controller and correlates the
Android response by request ID. A null requested size releases the window's
resolution preference. For a requested size, success requires matching active
mode readback. A replaced controller discards its pending request and inventory.

Touch uses the top-level `touch` record on every backend. Direct-input `event`
records carry mouse events only; internal touch commands are not a second wire format.

Coordinates are normalized to 0–1; wire tilt values are degrees. Touch actions
are 0 down, 1 up, 2 move and 3 cancel. Android system cancellation, palm
reclassification and replacement of an unfinished gesture emit cancel. Direct
input preserves the cancelled contact phase (Windows marks the native release
cancelled). Linux uinput has no cancellation flag: it retires only the affected
slot without synthetic position changes, so applications may interpret that
release normally. Pen adds 3 hover, 4 exit/cancel, 5/6 stylus-button
down/up. Pen tip-up publishes its final axes and releases pressure/touch while
retaining tool proximity. Exit/cancel and controller teardown release the tool,
tip and button. Every pen record carries a required boolean `button` field.
Positional samples report the current primary stylus-button state; button events
report their new state and proximity-exit reports false. Omitted or null button
state is rejected. Actions 5/6 still carry the current explicit button events.
Changed button state is synchronized after tool entry and before tip-down,
restoring a held modifier across Android's hover-to-contact transition.

Android [hover events](https://developer.android.com/reference/android/view/MotionEvent#ACTION_HOVER_EXIT)
refer to a view/window, not an unambiguous hardware proximity signal. Blent
ends its virtual tool proximity on hover-exit, including view-boundary exits,
and restores it from subsequent down/hover samples. It does not infer continued
physical proximity or delay release after a real exit. A reconnect releases
previous controller state; new samples report the current button state again.
`pen-lifecycle.json` exercises stylus/eraser, held-button contact, tip-up, real
exit, cancellation, view boundaries and reentry across Android and Rust tests.

Physical dimensions, eraser and decode timing have defaults when omitted;
config messages may omit settings they do not change. The Linux
input adapter clamps tilt to ±90° and emits milliradians with an axis resolution
of 1000 units/radian. This matches [libinput's angular conversion](https://gitlab.freedesktop.org/libinput/libinput/-/blob/1.26.2/src/evdev-tablet.c#L371)
within 0.03° of the clamped wire value; Android's degree protocol is unchanged.

</details>

## Security model

Default authentication, local token storage and loopback binding restrict
access but do not protect against processes with the same-user/adb privileges.
Runtime directories are checked for ownership, permissions and a non-symlink
private final component before returning token/FIFO paths. Errors stop startup
or capture and are reported by doctor; unsafe existing directories are not
silently changed or replaced with another runtime location. USB carries the
stream over the cable; Wi-Fi setup opens the tablet's adb TCP listener and
carries the stream over that connection. See [SECURITY.md](../SECURITY.md) for
trust boundaries, update checks and uninstall behavior.

### Keyboard restoration state

KWin keyboard suppression reads the live mode (0, 1 or 2). Before switching
from a nonmanual mode to manual, Blent durably saves the live preference,
replacing a stale record when needed. State is written and synchronized in a
temporary file, published atomically, and followed by a directory sync.
Restoration applies a pending preference only while KWin still reports manual
mode. A live nonmanual preference takes precedence. An empty, invalid,
unreadable or nonregular `~/.local/share/blent/osk-restore` file leaves the live
keyboard unchanged and is retained for repair. An unavailable mode or failed
D-Bus restoration leaves a pending preference for retry.

After restoration succeeds or a live preference has superseded the backup,
Blent durably records that only file cleanup remains. A failed unlink is logged
and retried without another keyboard write, including after daemon restart.
An abrupt exit or storage failure before recording restoration completion leaves
the pending preference. Recovery still consults the live mode in that case.
KWin's mode value alone cannot identify who selected manual mode.

Capture keeps runtime-directory and FIFO paths as native `PathBuf`/`OsString`
values through creation, helper and encoder arguments, in-process reads,
diagnostics and cleanup. Non-UTF-8 bytes are preserved; lossy display formatting
is used only in messages. Token and FIFO resources use the same runtime directory.

### Capture orphan retirement

Before attaching, capture scans same-user processes and checks executable names
and native argument boundaries: `evdi_helper --capture-fifo <path>` or
`ffmpeg -i <path>` for this session's FIFO. Spaces, regular-expression characters
and neighboring FIFO names do not widen the match. Process snapshots are
revalidated after opening [Linux PID file descriptors](https://man7.org/linux/man-pages/man2/pidfd_open.2.html),
so signals remain bound to the original process. All selected processes receive
SIGTERM, share a 1.5-second grace, then receive SIGKILL if needed with a further
0.5-second exit budget. Failure to confirm retirement prevents new capture.
Orphan retirement requires `pidfd_open` (Linux 5.3+) and `pidfd_send_signal` to be
available; there is no PID-only signalling fallback. A run without matching
orphans does not need those syscalls. Doctor shares the capture-role/FIFO matcher
for reporting but never signals processes.

The benchmark-only `DecodedOutputDrainer` policy decodes all input and can release
older already-decoded outputs without presentation, with a four-output batch cap.
Production uses `PresentDecodedOutput` and releases each buffer once inside its codec borrow.
**Smooth video** is enabled by default. Turning it off requests immediate presentation.
When enabled, the setting uses the negotiated capture frequency and the tablet's monotonic clock. The first picture after startup or a gap over
120 ms is released immediately. During continuous playback the clock builds a 45 ms
reserve from packet arrival over three frames. For intervals near a whole capture tick, it
adjusts that reserve by up to 5 ms in either direction. A hold longer than two
ticks is never extended by the tick correction. A late decoder output, an expired arrival
record or a missing sequence requests immediate presentation. The clock
retains scalar timing state for one decoder output thread. The display surface controls
actual presentation and buffer return. Capture retains its 200 ms
keepalive. The T492 live sparse checks
found two-second CLI keyframe gaps at one input/s and about one-second ACK
delay for H.264 High; Constrained Baseline stayed responsive. Lower idle work
therefore needs coordinated keyframe scheduling and profile-aware validation.
This does not enable arbitrary encoded-reference dropping.

On December 12, 2026, the RugKing Pad 2 Pro hardware decoder replayed the same
360-picture H.264 Constrained Baseline fixture at 30 fps with four start phases
per setting. The stream used 1280×800 pictures and a 60 Hz capture clock.
SurfaceFlinger presentation timestamps were matched to individual decoder frames.

| Tablet refresh | Smooth video | Matched / sent pictures | Gaps >42 ms | Gaps >47 ms | Median feed to presentation |
|---|---|---|---|---|---|
| 60 Hz | Off | 1,416 / 1,440 | 65 / 1,412 | 65 / 1,412 | 37.7 ms |
| 60 Hz | On | 1,440 / 1,440 | 5 / 1,436 | 5 / 1,436 | 53.4 ms |
| 90 Hz | Off | 1,440 / 1,440 | 91 / 1,436 | 0 / 1,436 | 33.2 ms |
| 90 Hz | On | 1,440 / 1,440 | 8 / 1,436 | 1 / 1,436 | 51.1 ms |

The decoder reported every picture rendered and zero explicit discards across
these 16 trials. SurfaceFlinger lacked a match for 24 immediate pictures at
60 Hz. Smoothing reduced long holds at the cost of 16–18 ms median latency
on this profile. A second 16-trial set using H.264 High showed a smaller effect:
at 60 Hz, gaps over 47 ms fell from 67/1,413 to 57/1,420. At 90 Hz neither
setting produced a gap over 47 ms in 1,432 intervals each. These measurements
cover decoder feed through surface presentation on one tablet. They exclude
network transit and the time from touch input to the host drawing its response.

The Linux idle worker consumes receipt and viewer changes on every wake, but
repeats native lease publication only after a 250 ms renewal interval or a cadence
change. Rejection clears immediately, including when the last published cadence
was already compatible. Native publication still checks the original admission
after blocking filesystem work; the request expires after 1.5 seconds. The
publication clock is per worker, advances only after successful IO and owns no
resource or retirement proof. It adds no frame queue and does not delay Stop or
viewer-epoch revocation. Scheduling or IO delays can still expire a request and
restore the compatible cadence.

<details>
<summary>CPU conversion and native C ownership reference</summary>

## CPU conversion dispatch

The Linux EVDI helper inherits `BLENT_CONVERSION_SIMD` from the host process.
Default `auto` selects runtime-checked AVX2 for unscaled conversion when average
work per dirty chroma row is at least 256 pixels. Scales 2 through 4 use AVX2 box
reduction, including short spans. CPU and OS
AVX2 support are both required. Without AVX2, `auto` uses the SSSE3 box reducer
for scale 2 when the CPU supports it, and portable code for every other scale.
`portable` disables the wider dispatch while retaining ordinary compiler SIMD.
`avx2` also forces the AVX2 unscaled kernel for narrow spans. `ssse3` selects the SSSE3 tier even
when AVX2 is available. The helper log names the widest tier its policy can use.
Box reduction uses
a fixed 1 KB scratch tile per worker and preserves integer rounding before chroma
averaging. Unsupported or unknown values fail helper
startup before opening capture resources. Values are case-sensitive.

The setting trades wider-vector throughput against CPU-specific frequency and
short-span overhead. Release flags retain their portable baseline. The conversion
contract owns policy and arithmetic; the Linux helper adapter maps the environment
to that policy. Kernel selection is published with each job batch and cannot
change while workers hold borrowed frame buffers.

Each conversion job is checked before any buffer is accessed: pixel order, scale
1 to 4, even output dimensions of at least 2, a stride covering the scaled output
row, a source extent that fits in an int, and the chroma-row range. A rejected job
stops capture without publishing its frame. The job does not carry the source
height, so its caller remains responsible for providing that many source rows.

The helper defaults to `BLENT_CAPTURE_FORMAT=native`: conversion reads the
registered BGRA/RGBA framebuffer directly, using an independent pixel-order
contract. Cursor images stay premultiplied BGRA; the overlay blends into the
surface's channel order and restores its original bytes. The helper enables
EVDI cursor events once, before it connects the display; the capture loop
does not repeat the request (T2918). An enabled cursor event whose image has
an unsupported format, a null buffer, a zero dimension or geometry or storage
the overlay rejects is not fatal (T2927): the helper restores and damages the
pixels under the drawn cursor, discards the previous image, releases the
transferred buffer and keeps capturing without a drawn cursor. It writes one
stderr line naming the first reason (`format`, `empty image` or `storage`) and
one when a later valid image is drawn; repeated failures in between are
silent. Mode, framebuffer allocation and writer failures still stop capture. RGBA capture avoids
one framebuffer allocation and its normalization pass. `canonical` retains
the separate RGBA-to-BGRA copy for comparisons and troubleshooting, at the cost
of extra memory and copying; BGRA capture uses one source buffer in either mode.
Unknown values fail startup before device access. Neither option changes NV12
color arithmetic, buffer leases or damage-history ownership.

EVDI dirty reads acknowledge pending flips synchronously. Blent keeps its one
registered framebuffer for the mode lifetime. It arms no native one-shot update:
EVDI can keep such a request pending indefinitely on a static screen. Capture
uses an absolute nanosecond deadline and skips missed periods. Activity wakes
cannot bypass the configured FPS cap for scheduled reads.

On composited X11 desktops, the active EVDI encoder can present the mouse in a
click-through ARGB window. The host samples the pointer at up to 60 Hz and
follows its XFixes image and hotspot. The saved `cursor_scope` setting
(Display tab, **Pointer**) selects the scope. The daemon reads it when display
sharing starts and passes it to the cursor worker as an argument.

| Value | Cursor drawing |
| --- | --- |
| `continuous` (default) | One worker draws across the whole X11 screen, including physical monitors, while its compositor and uniquely identified tablet output are present. |
| `surface` | Blent draws on its uniquely identified tablet output. Other outputs use the native pointer. |
| `native` | The X server draws the pointer. |

A missing setting selects `continuous`. Other values are rejected: an invalid
`config.toml` falls back to defaults with a warning, and the worker refuses an
unknown scope. The former `BLENT_X11_CURSOR` environment variable is not read.
On other desktops the setting is saved but unused, and the desktop application
hides its control.

In continuous mode the owner keeps the same window and XFixes hide across
monitor boundaries. Its sprite window owns a per-screen X selection. Other
workers stand by while that selection is held. When a tablet disappears or
the compositor exits, the owner restores native drawing before releasing its
selection. On worker loss, X releases its selection, window and cursor hide
when its connection closes. Other eligible workers can then take over.

### Native C ownership contracts

Pixel conversion jobs and exchange leases are public, portable C data contracts.
Pool worker/lock/kernel layout and exchange buffers/history live in private owner
headers. Capture and writer use atomic damage, readiness, wakeup and latency
operations; they do not lock exchange internals. The composition root allocates
owners, and native fixtures retain explicit private access.

</details>

### USB broker maintenance scheduling

Live control sockets and worker channels wake the dispatcher directly. Inventory
scans retain their two-second freshness interval when discovery is needed; accept
retry, approval/setup expiry and eligible automatic reconnect use their actual
deadlines. Only finished inventory and closing native owners require periodic
completion observation (100 ms), because their original completion handles have
no notification interface. An idle dispatcher with no due work has no periodic
timer. These schedules never substitute for the original native completion proof.
