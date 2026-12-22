# Camera transport and resource ownership

For device setup and controls, read [camera sharing](cameras.md). This reference
specifies the stream format, freshness policy, native cleanup and evidence limits.
An owner retains responsibility for its exact devices/workers until their actual
completion; a Stop request or timeout is not that completion.

## Exported color contract

Decoded camera frames use planar 8-bit Y, Cb, Cr (YUV420), the BT.601
Y′CbCr matrix and limited range: nominal Y 16–235 and Cb/Cr 16–240,
with neutral chroma 128, SMPTE 170M primaries and the Rec.709 transfer function.
The decoder converts the input's signalled SDR primaries, transfer, matrix and
range before publishing pixels. Preview conversion and automatic brightness
consume this same normalized buffer. Frame dimensions and allocation bounds
remain those of the selected camera profile.

The Linux output adapter requests SMPTE 170M colorspace, BT.601 encoding,
limited quantization and the Rec.709 transfer function explicitly, using the
extended-pixel-format marker. It rejects a driver that changes these fields,
before admitting frame writes. Black frames use Y=16, Cb=Cr=128.

This SDR encoding contract does not establish calibrated sensor colorimetry or
HDR tone mapping. Missing H.264 metadata defaults to SMPTE 170M primaries,
Rec.709 transfer, BT.601 matrix and limited range; each signalled field takes
precedence over its default. Unsupported transfer characteristics fail decoding.
The host fills only absent/unspecified SPS fields before decoding, retaining
signalled values and other parameter-set fields. Each packet carries complete
Annex-B NAL units, as supplied by Android's encoder. An SPS is capped at 4 KiB;
normalized packets retain the 2 MiB packet limit. Packets without SPS borrow their
existing storage; rewriting admits at most one extra packet buffer and a 4 KiB
scratch buffer, one serialized SPS up to 4 KiB, and bounded parsed parameter-set
storage. These are released after decoder-input acceptance or failure.
Incorrect or absent metadata cannot establish the original camera's colorimetry. Physical image quality remains device-specific.

The adapter follows the [V4L2 pixel-format contract](https://www.kernel.org/doc/html/latest/userspace-api/media/v4l/pixfmt-v4l2.html);
normalization uses the [FFmpeg colorspace filter](https://ffmpeg.org/ffmpeg-filters.html#colorspace).

## Pipeline and wire format

Linux uses one owned native writer per virtual camera and an FFmpeg decoder for
the selected camera. Each writer configures and writes the original locked file;
it never reopens the device path. Unknown native completion keeps that ownership
held. Closing the containing host process cannot leave an external output writer
running. Android uses Camera2 and MediaCodec.
The camera stream is independent of the display and pen connections. ADB
uses a temporary reverse mapping for its authenticated local TCP connection.
ADB start invitations require an explicit front/rear lens. The probe sends
`com.blent.CAMERA_STOP` with `expected_token` and `expected_port` from its original
endpoint. Android atomically withdraws that endpoint only if both still match;
stale stops leave a newer endpoint intact. The processed acknowledgement is not
native cleanup evidence: original camera/codec owners retain retirement before
replacement. Lensless wire invitations are rejected. Internal local-lens offers
still allow explicit selection on the tablet.
Direct USB uses the brokered accessory channel and a local TCP relay without ADB.
It remains labelled experimental; selected-device physical evidence is described in
[integration status](#direct-usb-camera-integration-status). Both carry the same
authenticated stream. Its `BLCAM009` header
contains the session credential, lens identity, rotation and 20-byte capability
record (exposure step range, rational step, metering/noise/flicker availability,
native face-priority availability in bit 0 of byte 19 and native FAST/OFF edge
availability in bit 1),
then four big-endian unsigned 16-bit dimensions: capture width/height and encoded
width/height. Capture and output must have the same aspect ratio. Encoded dimensions
must match the active invitation. The remaining fields are the encoder name length
(u8, 1–128), that many printable non-space ASCII bytes, and the initial encoder
target in kbit/s (big-endian u16, 256–20000), followed by the accepted
FPS (u8, 5–60). The complete header is 107–234 bytes. Android checks
the lens range, surface size and AVC format before confirming a single
offered rate. The host rejects a different rate on every connection,
including reconnects. V4L2 setup independently rejects adjusted timing.
On Linux, `journalctl -t blent` includes camera profile writes from the desktop
and daemon, the admitted session geometry and encoder, and the issued tuning
revisions and their tablet receipts. Match the process and camera session number
when tracing a reconnect. The frame-rate and bitrate entries describe targets.
Each packet begins with a ten-byte record (control revision u64, status u8,
Camera2 starts in the last two seconds u8), followed by bounded
big-endian length-prefixed H.264 packets. Packets are capped at 2 MiB; connection,
read/write and encoder-progress deadlines bound stalled sessions. Each new lens
connection gets a new decoder; no encoded history crosses the switch.
Both applications must be updated together. After each complete packet reaches
the host decoder input, the host sends an eight-byte big-endian acceptance counter
starting at one per connection, followed by an 18-byte latest-control command
(revision u64, exposure i16 hundredths EV, metering/noise/flicker u8 each, bitrate
ceiling/floor u16 each, flags u8; all multibyte values big-endian). Flags carry
adaptive bitrate in bit 0, native face-priority metering in bit 1, and edge
processing in bits 2–3 (0: recording template, 1: FAST, 2: OFF, 3: invalid).
Exposure is measured from native index zero. Use only advertised native steps
within ±3 EV (±2 EV for Auto). The accepted wire endpoints are the resulting
minimum and maximum converted to whole hundredths toward zero. An accepted
value selects the nearest native index, with exact ties rounded away from zero.
Zero is the only allowed compensation when the camera has no exposure step.
On each connection the host checks the session's manual preset against the
new lens. If unsupported, it reports the limitation and sends device defaults.
The preset remains available for a capable lens. A change to the effective
controls advances the command revision before the new lens can acknowledge it.
The original host session owns one latest snapshot; Android applies it on its
original capture worker before native retirement. Repeated revisions have no
native effects. Receipt status 0 accepts, 1 rejects unsupported input, 2 reports
a native application failure; failure may leave some controls applied and requires
a new edit or restart to retry. A receipt is request acceptance, not sensor-result
or presentation evidence. Android permits only one packet in flight and
rejects unexpected feedback; acceptance is not decoding or presentation.
`BlentCamera` logs every 30 accepted packets: sender-side feedback duration and
extra encoder-queue age relative to the first encoded timestamp. Initial capture
and encoder delay are excluded. No host/tablet clock subtraction is performed;
the sensor timestamp source is logged, but does not establish that MediaCodec
has preserved that clock without compensation.
FFmpeg's decoder pixel budget includes alignment padding; individual allocations
are capped at 64 MiB. Output frames always use the selected desktop dimensions.

## Freshness and recovery

Freshness defaults to 150 ms (`--freshness-ms`, saved `camera.freshness_ms`,
or the Cameras tab slider; range 50–2000 ms). This experimental budget controls
extra encoder-queue age, not initial camera/codec latency. A stale encoded frame
is dropped before transmission. All dependent frames are discarded until a
fresh keyframe arrives; one sync request is sent per gap. Codec configuration
is preserved. A fresh keyframe must arrive strictly before two seconds elapse
from the sync request. The sender checks expiry even on empty encoder polls
and releases any late output without sending it. Expiry stops the session.
Lower budgets favor freshness but can cause more freezing on slow routes.
The sender retains only the current MediaCodec buffer and 8 KiB packet staging;
there is no additional frame-copy queue. The remaining freshness budget applies
to the **whole packet write plus acceptance feedback**, not separately to each
8 KiB segment or received byte. A deadline failure closes that connection;
partially transmitted packets are never continued on another stream. The host
also bounds decoder-input and feedback writes by the configured budget.

Within the still-authorized foreground/background session, transport failure
allows at most two retries with 250/500 ms backoff. Each retry first retires the
old socket, camera and codec, then starts a fresh decoder/encoder generation.
A refused connection or stalled greeting consumes one attempt. A desktop
handshake rejection, Stop, permission changes and lifecycle cancellation are terminal. Retry exhaustion leaves sharing off with an error. A failed EGL cleanup prevents
retry and keeps retirement unresolved pending settlement of the original worker.

### Adaptive bitrate

Adaptive camera bitrate defaults on. The requested bitrate is the ceiling;
`--min-bitrate` / `camera.min_bitrate` defaults to 1000 kbit/s (effective floor
is capped by the ceiling). Three pressure samples and a one-second cooldown
reduce the target by 25%; a transport failure reduces the next attempt's target
immediately. Five seconds of healthy feedback permit a 10% increase (at least
64 kbit/s), capped at the ceiling. Neutral feedback interrupts the healthy run.
Use the Cameras tab checkbox or `--adaptive-bitrate false` for a fixed target.
Lower targets can reduce quality; hardware encoders need not meet them exactly.

The 150 ms admission budget does not promise a
150 ms recovery time or camera-to-consumer latency.

## Decoder selection (T2809)

`common/src/camera/decoding.rs` holds the portable preference, trial record,
comparison and recovery state. A native adapter implements
`DecoderCapabilities`: it returns hardware candidates or an explicit reason
hardware decoding is unavailable. The Linux adapter in
`host/src/camera/decoder/hardware.rs` lists accessible VAAPI render nodes and
adds `-hwaccel vaapi -hwaccel_device NODE -hwaccel_output_format vaapi` with a
`hwdownload,format=nv12` prefix before the unchanged software filter chain.
`host/src/camera/decoder/trial.rs` generates BT.709-signalled H.264 with
access-unit delimiters, splits it after each following delimiter as the live
writer does, paces it at the agreed rate and fingerprints each complete frame.
CPU is the decoder process total read from `/proc` when output ends. Candidates
run one at a time and each child retires before the next starts. Software is
the oracle; a GPU with any differing, missing or extra frame is rejected. The
comparison order is fewer missing distinct frames, then at least 95% of the
agreed rate, then p95 delay with a 10% (minimum 2 ms) margin, then CPU with a
10% margin. Ties keep the incumbent. A decoder input, output or start failure
while a GPU is selected switches the start's later connections to software and
discards its cached trials; tablet disconnects do not.

## Backend boundary

`common/src/camera.rs` defines the portable settings, state and `CameraBackend`
Start/Stop/status contract. `host/src/camera_control.rs` owns the shared manual
session lifecycle. The GUI depends on that contract and chooses a native adapter
at one factory. Linux output ownership/V4L2, FFmpeg launch and ADB mapping live
inside `host/src/camera/`; Android's authenticated wire contract is independent
of the host OS. Windows and macOS require their own virtual-camera output and
lifecycle adapters plus native validation. An interface alone is not platform
support; the Windows preview disables camera Start.

## Current native consumer acceptance

September 29 acceptance (T621) verifies
both named V4L2 outputs through real Chrome capture, black inactive/retired frames,
rapid front/rear Stop/Start and final Android resource release on matching builds.
Physical USB acceptance (T540) also
passes black output on unplug, camera-off reconnect, explicit restart and independent
desktop recovery. That run recorded capture-helper startup at about 12.4 seconds (T558); it is
not a current startup-time guarantee.

## Historical standalone-helper validation (T539)

The host integration validation covered the
new Camera tab, background capture, rotation/preview checks and installed builds.
The following observations describe the earlier standalone-helper version.

On 2026-09-20, the connected RugKing Pad 2 Pro (Android 16) delivered both rear
ID `0` and front ID `1` through Chrome 153's real `getUserMedia` API at 1280x720.
Chrome enumerated **Blent Front** and **Blent Rear** as separate devices.
Switching, Off, background/resume, restarting capture and restarting the desktop
sidecar were exercised. The inactive device was black, returning to the app
left sharing off, and stopping the sidecar released both Android cameras while
preserving the display's ADB mappings and running service.

Automated T539 tests cover permissions, profile and packet bounds, consent,
foreground lifetime, switching, late callbacks after cancellation, real H.264
decoding, stalled/oversized input, output cleanup and mapping ownership. An actual Google Meet call, physical USB
unplug/replug, other tablets and sustained power/latency were not validated.
No camera images were retained in the evidence. Windows and macOS webcam output backends are not implemented.

## Host frame reuse

`camera.filter_threads` bounds the FFmpeg filter worker setting to 1–4, default 2.
The GUI calls this **Image processing threads**; `blent cameras --filter-threads`
sets the same value. Validation rejects out-of-range values before decoder
admission. Changing it requires Restart camera; Save only persists the preference.
Decoder and raw-output codec thread counts remain 1. Filter workers and their
scratch storage belong to the original FFmpeg child and retire with its exact
process completion; no host-side frame queue or publication slot is added.

On Linux, `BLENT_CAMERA_DECODER_PIPE_KIB` sets the requested maximum capacity
of the FFmpeg decoded-output pipe for each new camera connection. It accepts
1–1024 KiB. By default a decoded frame of at least 1 MiB requests a 1 MiB
pipe. Smaller frames keep the kernel default. Set the value to 1 to keep the
kernel default at any resolution. Blent never shrinks the pipe and limits
growth to the decoded frame size and kernel ceiling, subject to Linux page
rounding and per-user quotas. Larger pipes can reduce context switches and use
additional kernel memory while data is queued.

Each decoder connection owns a bounded pool of immutable YUV420 frame leases.
`BLENT_CAMERA_FRAME_SLOTS` defaults to 3, accepts 2..16, and takes effect on the
next connection. One additional fixed frame drains input when all leases are held;
no replacement allocation or wait for a stalled reader occurs. Lower capacities
use less memory but can discard more frames when readers are slow. Default pixel
storage is five frames, including the transform scratch: 6.91 MB at 720p or
15.55 MB at 1080p, excluding allocator
metadata, decoder buffers and the output workers' two fixed black frames. Held
leases survive Stop/reconnect without being overwritten; partial input is never
published.

T816 measured the Rust frame
staging stage, not end-to-end camera latency.

## Direct USB camera integration status

Camera connection defaults to ADB for existing profiles. In **Advanced camera
settings**, choose **Direct USB** and paste the full **Tablet** fingerprint from
**USB connection** controls. Selecting USB clears the camera's ADB serial; choosing
ADB clears its USB peer. Save remembers preferences; image adjustments apply live.
Changing the connection requires Restart camera and does not restart display. Invalid or unavailable targets fail before backend
creation. Direct USB remains labelled experimental, with physical acceptance
scoped to the API36 RugKing Pad 2 Pro described below. T932 implements
Android's original-consent/isolated-capture composition for direct USB. T973 exposes
it in the regular app's Settings: a USB request shows its lens and requires local
**Start camera** before admission. **Stop camera** affects only camera sharing.
**Allow camera in background** is local consent and is available only when the
computer requests background capture; new owners start with that choice off.
Android permission remains separate from pairing. After withdrawal, the existing
ADB camera controls return. T933 supplies
Linux host registration and pipeline composition in builds with
`accessory-transport`. An explicit `cameras --usb-peer <full-tablet-fingerprint>`
selects that peer independently of display; credentials are fresh per invocation.
Source loss or revocation ends that camera registration. Start a new host camera
invocation to issue another invitation. Builds without the feature fail explicitly
before acquiring camera devices. Production host GUI transport selection is
implemented under T974. T858 physical acceptance
passes on the selected API36 RugKing Pad 2 Pro: debugging-on/off delivery, fresh
local consent after software-only reconnect, separate Stop and original native
worker retirement before debugging restoration. Front 640×360 and rear 320×180
delivery are recorded; the latter requires native 640×360 capture as described
in [camera sharing](cameras.md#direct-usb-camera-integration-status). Older devices and other native providers remain unqualified. Private
TLS/protocol and real H.264 fixtures alone do not establish physical support on
another device, and these bounded observations make no unrestricted latency or
leak-freedom claim.

Starting a new USB connection while the tablet is already in accessory mode
resets that tablet's USB transport to discard bytes from the previous connection.
The native helper first claims the accessory interface; a busy interface rejects
the request before reset. It retains the original native device identity until
a different device object appears at the same physical port, then establishes
accessory mode and claims the new interface. A reset result or elapsed wait alone
cannot admit the old device. This connection operation can briefly interrupt an
ADB desktop connection. Starting camera sharing on an existing authenticated USB
connection performs no USB reset.

The host's direct USB registration allows two minutes for local media approval by
default. Pairing and camera permission remain separate actions within the request
window. The registration IPC/client exposes `PermissionRequired` while the tablet
needs local permission; that state retains the original pending route without
admitting media or proving retirement. Active, closing and terminal states cannot
regress to this waiting state. The native client's admission setting uses the shared 1–600000 ms resource
policy; startup and cleanup keep their separate short deadlines. Broker
`--resource-timeout-ms`, tablet USB resource deadlines and the client's selected
admission budget are independent: the first expiry cancels the request. Changing
only the broker's limit does not extend the client's budget. Expiry ends the
invitation; it never proves native cleanup or permits an automatic restart.

## Live host image controls

Shadow correction, strength, rotation and mirror use a latest-value mailbox owned
by the original camera session. Each revision is acknowledged after processing a
complete unpublished frame. A replacement has a distinct mailbox; stopped owners
reject updates, and invalid edits do not change the last admitted settings. The
GUI distinguishes pending image updates from session changes requiring restart.
Save persists preferences without issuing another camera start.

Sensor and user rotations are composed once, followed by output mirroring. A
quarter turn preserves the exported format through aspect-preserving letterboxing;
viewport edges align to the original YUV420 chroma grid. Preview and webcam output
consume the same immutable adjusted frame. Rotation uses one additional scratch
frame, funded per decoder: with N publication slots, raw-frame storage is now
(N + 2) times frame_bytes (N slots, discard, transform scratch). N defaults to 3
and is bounded to 2–16; frame_bytes is at most 1920 × 1080 × 3 / 2. No reader lease
can be overwritten, and pool exhaustion still drains/discards one whole frame.

The orientation transform also owns a reusable column-offset table with at most
1920 `usize` entries (15 KiB on a 64-bit host). It is allocated after profile
validation and reused across frames and planes. Mirror/half-turn paths copy or
reverse whole rows; quarter turns calculate axis coordinates once per row/column.
No per-frame allocation or additional published-frame lease is introduced.

### Picture timing (T2757)

When a unique Camera2 timestamp matches the encoded presentation time at
microsecond precision, a previous reply has arrived and the packet has room,
Android prefixes the access unit with a 73-byte Annex B unregistered SEI.
After the four-byte start code, type 6, payload type 5 and size 65 come
the ASCII UUID `BlentCameraFrame`, S (realtime sensor) or C (callback),
three 16-digit hex fields and byte 0x80. The fields give the sensor ID in
nanoseconds, elapsed nanoseconds from the indicated origin to encoder output
sampling and elapsed nanoseconds since receiving the preceding reply.

With tracing enabled the host matches the exact marker returned by FFmpeg
showinfo to the corresponding raw output index in passthrough mode. Missing,
late or unrecognized metadata can leave samples unavailable. Discontinuous
frame numbering stops correlation. Only fresh successful writes contribute.
For host receipt interval H and Android time since reply A, the previous
host receipt precedes Android reply receipt. The unknown forward delay
therefore lies between zero and H minus A, assuming equal monotonic clock
rates over this interval. Negative slack or slack over five seconds is
discarded. Add Android elapsed time and host receipt-to-write time to
both endpoints and take each percentile separately. No absolute host and
device timestamps are subtracted. These estimates exclude clock drift,
suspend and timestamp quantization error.
