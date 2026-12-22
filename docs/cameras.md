# Use a tablet camera as a Linux webcam

Blent can send the tablet's front or rear camera to a Linux calling application.
Start requires a request on the computer and Android camera permission.
Direct USB also requires a separate tablet Start for each offer. The tablet
controls show the current camera worker status beside the admitted offer.
A fresh ADB request can start capture immediately when Android permission is
already granted.
When USB sharing ends, a previously received ADB invitation stays off until you
press **Start camera** again or the computer sends a fresh invitation.

```mermaid
flowchart LR
    A[Computer requests front or rear camera] --> B{Connection}
    B -->|Direct USB| U[Tablet user starts this offer]
    B -->|ADB| P[Check Android camera permission]
    U --> P
    P --> C[Selected camera streams to Linux]
    C --> D[Blent Front or Blent Rear webcam]
    D --> E[Your calling app]
```

ADB sessions use [Blent-owned temporary connections](adb-media-mappings.md).
Leave those mappings under Blent's control until cleanup finishes; unrelated
ADB operations remain available.

The host **Cameras** tab controls camera sharing: Front/Rear, resolution, frame
rate, bitrate, clockwise rotation (0°, 90°, 180° or 270°), mirroring and whether sharing continues while the tablet app is
hidden or its screen is locked. Lens, resolution, tablet image tuning and shadow correction stay visible; the remaining
profile controls are under **Advanced camera settings**. Android shows status,
its required camera permission prompt, and explicit **Start camera** / **Stop
camera** actions; camera profile configuration stays on the computer.

Open Blent on the tablet, then choose a lens and press **Start camera** on the
computer. For direct USB, press **Start camera** on the tablet for this offer.
For ADB, the invitation starts capture once Android camera permission is granted;
there is no additional per-invitation Start prompt. Grant camera permission if
requested. Pairing alone does not start capture. In Google Meet or another application, select
**Blent Front** or **Blent Rear**, matching the host selection. Both ordinary
Linux webcams exist while sharing runs, but only the selected lens is live;
the inactive endpoint is black. A browser's webcam picker does not switch lenses.

**Tablet image tuning** can change while the camera is streaming. **Manual tuning**
is the default. Open **Tablet image adjustments** to change exposure compensation,
metering, noise reduction or anti-flicker when the selected camera supports them.
Manual exposure uses native steps measured from zero, up to ±3 EV. For example,
a camera with 0.7 EV steps can reach ±2.8 EV within that limit when its hardware
range permits. The slider and numeric editor use the same steps.
**Auto tune** uses native face-priority metering on cameras that advertise both
face detection and the face-priority scene mode.
The tablet camera handles face detection and exposure, and Blent uses zero
exposure compensation. On other cameras, Blent meters the received video before
host shadow correction. It raises exposure in dim scenes, lowers it in bright
scenes, and requests center metering for backlit subjects when supported.
Automatic exposure compensation stays within the camera's range and ±2 EV.
Auto tune can also request fast noise reduction and automatic anti-flicker.
Video-driven adjustments need two matching observations at least 750 ms apart
and acknowledgement of the previous request.
On cameras with both FAST and OFF edge modes, Auto tune requests fast sharpening
when the source image has enough light and visible edges. It turns sharpening off
in dim, backlit or low-detail scenes to limit noise amplification. Other cameras
keep their default sharpening. Returning to **Manual tuning** reapplies your
saved manual values and restores the camera's default sharpening. The CLI option
is `--image-mode manual|auto`. Both modes keep the selected bitrate policy.

**Shadow correction** offers **Off**, **Auto** and **Manual**, with a 0–100% strength
slider. Defaults are **Auto at 40%**. Auto meters the central half of each source
axis before rotation adds black bars. It smooths the correction over successive frames. When at least a quarter
of those samples are dark, their brightness sets the correction target. Manual
uses a fixed correction target. Both protect highlights, preserve black/white endpoints and
leave chroma unchanged. Zero strength or a gamma of exactly one skips the lookup table.
An identity mapping after rounding also skips the pixel pass. Quarter turns
apply the curve while sampling active output luma, leaving bars untouched. Exposure smoothing
continues for subsequent live strength changes. This is image processing,
not face detection or sensor exposure control; it cannot recover missing detail
and can make captured noise more visible. The bounded luma pass owns only scalar
state and a 256-entry lookup table. The CLI controls are
`blent cameras --shadow-mode auto --shadow-strength 40`.
**Shadow correction**, strength, mirror and rotation apply to the next processed
frame of the current session; they do not reopen the camera, decoder or transport.
In **Manual tuning → Tablet image adjustments**, the camera’s capabilities
determine which controls are available. Exposure compensation, metering, noise reduction and anti-flicker apply
live, as do bitrate ceiling, floor and adaptive bitrate. Unsupported choices are
disabled. Exposure defaults to **0 EV**; metering and anti-flicker use **Device
default**. Positive exposure can brighten the face but clip highlights or blur
motion. Center metering favors the middle of the image without detecting faces.
Use **Reset tablet adjustments** to restore neutral sensor settings. Acknowledgement
means the tablet accepted the request; the sensor pipeline can take several frames.

**Noise reduction** offers **Device default**, **Off** and **Fast** when advertised
by the camera. Device default is the initial choice. Fast may soften fine detail
and can behave like Off on some cameras; Blent adds no host-side denoising buffer.
The high-quality camera mode is not offered because it can reduce frame rate.
Try Fast only if shadow correction makes noise distracting.

**Image processing threads** in Advanced camera settings defaults to **2** and
accepts **1–4**. More workers can reduce host filtering time but consume additional
CPU and memory; choose 1 for the lowest worker count. This controls filtering only,
without enabling frame-threaded decoding. The CLI option is `--filter-threads`.

**Video decoding** in Advanced camera settings chooses **Software** (default),
**Hardware** or **Auto**; the CLI option is `--decoder software|hardware|auto`
and the saved key is `camera.decoder`. Software never measures or opens a GPU.
Hardware and Auto run a short paced trial when the camera starts, before the
tablet is invited: two seconds of a generated stream at the camera size and
agreed rate through the production decoder, filters and readback, first with
software and then with each accessible Linux VAAPI render node. A GPU result is
used only when every frame matches the software output exactly. Auto keeps
Software unless a GPU drops fewer frames, sustains the rate when software does
not, has a p95 delay lower by more than 10% (at least 2 ms) or, otherwise, uses
more than 10% less decoder CPU, including frame transfer and conversion.
Hardware uses the best matching GPU even when software measured better. Without
a matching GPU both fall back to Software and Camera statistics name the reason.
If a GPU decoder fails during a session, the next tablet connection of the same
start uses Software. Trials are reused until Blent exits for the same camera size,
rate, image processing threads and GPU list. See
[the T2809 measurements](benchmarks.md#t2809--webcam-decoder-trials-22-december-2026).

**Save** persists preferences. Lens, dimensions, FPS, freshness budget, image processing threads, video decoding, transport and background
policy changes display **Restart required** and wait for **Restart camera**.
When started from **Tablets**, live adjustments and Restart use that camera’s
admitted tablet, even if the saved target is automatic or you select a different
tablet.
Stop the camera before starting it for another tablet; editing the saved target
alone does not retarget a running session.

The live preview shows the selected webcam’s exported image, including rotation,
mirroring and automatic brightness. It retains up to 640 pixels on its longest
side and fits a 640×480 area or the available window width, preserving aspect
ratio. Smaller source images retain their original detail. Each fresh preview
wakes the GUI immediately. If it falls behind, the GUI uses the newest thumbnail
without replaying older frames. The preview shares the existing capture. Leaving the
Cameras tab drops cached thumbnails and stops requesting conversions.
Webcam output continues. Returning waits for a new frame. Stopped or stale
previews clear rather than retaining the last camera image. At **0°**, the
preview follows the tablet’s orientation. Use **Rotate clockwise** for extra
correction if the image still appears sideways or inverted. The adjustment
applies live and preserves the exported webcam dimensions.

The camera helper is embedded in the host GUI through a reusable host library.
No separate helper command or display daemon is needed. Closing the host window
while camera or audio sharing is active minimizes it and retains the original
session. Restore it from the taskbar, or on Linux use the tray or application
launcher: tray clicks and repeated GUI launches restore the
existing window and its camera/audio state. Admission remains held through native
shutdown; launching again during cleanup does not create a replacement owner.
Window focus remains subject to the desktop compositor.
**Stop camera** requests capture cleanup and black output. Closing an idle
window exits it normally. A replacement waits for the original output workers
and FFmpeg decoder and, for direct USB, the original registration to retire.
Unconfirmed cleanup keeps replacement pending; Stop also cancels that pending
start. ADB mappings remain owned through cleanup under the
[exclusive-endpoint contract](adb-media-mappings.md). T1258 mapping acceptance
covers the selected RugKing tablet and recorded ADB version, independently of
camera capture. Camera operations never attach EVDI or restart display sharing.

**Save** saves camera preferences without starting capture. **Start camera**
uses the current controls; **Restart camera** applies changed controls to an
active camera. Opening the host never restores capture automatically. After
an error, correct its cause and press Start/Restart to retry. The tablet can stop
capture or restart the existing computer request while that session remains
available. Its Start action is disabled without a request. Tablet Stop ends
capture without stopping display/input or deleting the computer’s camera outputs;
use Stop on the computer to retire the entire camera session.

**Continue while hidden or locked** defaults off. For ADB, the computer
request selects this setting; a previously granted camera permission is not a
per-request tablet approval. Direct USB additionally requires the tablet’s
**Allow camera in background** choice for the current offer. When enabled, Android starts a
camera foreground service with a persistent notification and holds a CPU wake
lock until capture ends. Start with Blent visible on the tablet; Android's
[camera service restrictions](https://developer.android.com/develop/background-work/services/fgs/service-types#camera)
require foreground permission to initiate this service. Once running, the
Activity may hide or the screen may lock. Lock/sleep actions can require a
manual Android unlock before later foreground-only sharing; the host does not
bypass the tablet’s lock. Foreground-only mode stops when the
Activity hides. With ADB, reopening the app can resume an outstanding host
request while its session remains available and permission remains granted.
Direct USB requires a new local Start after its foreground-only offer is withdrawn. Background mode costs additional tablet power.

Camera sharing carries video only. Optional [tablet microphone and speaker
sessions](audio.md) are implemented separately on Linux/Android, with independent
Start/Stop controls and permissions. Separate selected-device microphone/duplex
acceptance passed under T859;
camera acceptance does not establish it or acoustic AEC effectiveness. Sustained
drift, acoustic quality and other providers remain unqualified. NFC remains
planned separately.

## Prepare the devices

Install your distribution's `v4l2loopback` module package, ADB and FFmpeg. Module
installation/loading may require administrator access and Secure Boot signing.
With both default device preferences, Start checks for the two labels.
For missing capacity it requests polkit authorization for the
[installed helper](#optional-linux-capacity-helper) and scans again.
Without that optional helper, provision both labels in advance. For example,
when loading a new module with numbers 20 and 21 available, run

```sh
sudo modprobe v4l2loopback devices=2 video_nr=20,21 \
  card_label="Blent Front,Blent Rear" exclusive_caps=1,1
```

Leave existing modules and other applications' devices in place.
Your user must have read/write access to these nodes, normally through the
desktop's device-access policy or the `video` group.

Use the updated Android APK and host GUI from the same checkout, preserving the
[release signing identity](release-signing.md). For the default ADB route, connect through
authorized ADB. Leave **Tablet serial** empty with one connected tablet; enter
its ADB serial when multiple tablets are connected. Refresh/reopen a browser's
camera picker if it cached devices before sharing started. A full Stop may end
a browser’s capture track; select the webcam again after a later Start.

For an unreleased checkout, build with `cargo build -p blent-gui` and run
`./target/debug/blent-gui`. Building the checkout does not update an older
installed AppImage automatically.

## Diagnostic command and profile limits

The CLI remains available for headless diagnostics, with the same pipeline:

```sh
blent cameras --lens rear --background --serial TABLET_SERIAL \
  --width 1280 --height 720 --fps 30 --bitrate 3000 --rotation 180 \
  --front-device /dev/video20 --rear-device /dev/video21
```

The command explicitly starts the selected lens (default Front); omit
`--background` for foreground-only capture. Ctrl-C/SIGTERM requests stop and
awaits the original pipeline cleanup. A Ctrl-C registration error also requests
stop and awaits cleanup before returning its diagnostic. Do not run
it alongside GUI camera sharing: both enforce exclusive output ownership.

The rate is a maximum. 30 FPS is the default request. An invitation above
30 FPS needs passing calibration evidence for the same explicitly selected
tablet (ADB serial or USB peer), lens and output size, measured by the same
Blent version within the last 30 days. Missing, failed, stale or unreadable
evidence and automatic tablet selection offer at most 30 FPS. Evidence lives
in `~/.local/share/blent/camera-calibration.toml`; it is attached when the
camera starts and is never written to the settings file. The tablet app
accepts invited rates of 5–60 FPS and refuses a rate the lens AE ranges,
stream durations or encoder do not advertise. The tested RugKing lenses
advertise at most 30 FPS, so their calibration above 30 FPS fails.

To calibrate, select the tablet, lens, resolution and a frame rate above
30 FPS, then press **Calibrate N FPS** under **FPS calibration** in Advanced
camera settings while the camera is stopped, or run
`blent cameras --calibrate --fps 60 --serial TABLET_SERIAL`. Blent invites
the requested rate, discards three seconds after the first decoded frame,
then takes twenty half-second samples of the two-second Camera2 capture,
decoded and virtual-camera output rates. It passes only if every sample of
every stage reaches 95% of the rate with no skipped frame IDs or pool drops.
It records the result, passed or failed, and stops; a failure, including no
stream within 60 seconds, shows **Camera unavailable: FPS calibration
failed**. An unreadable evidence file is left unchanged and the calibration
fails. The settings page shows the saved result, whether it is current and
the resulting ceiling. Starting the camera normally afterwards uses it. A 60 FPS request stays saved. Both the CLI session log and
connected statistics show the requested and agreed rates. Actual sensor
cadence may differ. An unsupported offer fails instead of changing the
reader format midstream.

Default capture is 1280x720, 30 FPS and a 3000 kbit/s H.264 target. Optional
`--mirror` mirrors exported video. Width accepts even values 160–1920; height
accepts even values 120–1080; requested FPS accepts 5–60 and bitrate accepts 256–20000
kbit/s. The tablet checks the lens, encoder and any scaling requirements for each request. A bitrate target is not a measured traffic rate.
Larger profiles cost USB bandwidth, decoding/encoding work and tablet power.

Sensor flags configure the new CLI session:

| Flag | Default | Meaning |
| --- | --- | --- |
| `--exposure` | `0` | Exposure compensation in hundredths of an EV: `100` requests +1 EV. Accepted range −300 to 300, further limited by the camera and rounded to its exposure steps. |
| `--metering` | `device` | `device` keeps device metering; `center` requests center metering when advertised. |
| `--noise` | `device` | `device`, `off` or `fast`; nondefault modes require camera support. |
| `--flicker` | `device` | `device`, `auto`, `hz50` or `hz60`; nondefault modes require camera support. |

For example, add `--exposure 100 --metering center` to brighten a supported
camera's center subject. These flags neither edit saved preferences nor adjust
another running session. Use the GUI's live camera controls for an existing
GUI-owned session; launching another CLI camera command is not a live update.

The resolution chooser lists 180p (320×180), 360p (640×360), 450p (800×450),
480p (640×480, 4:3), 540p (960×540), 720p (1280×720) and 1080p (1920×1080).
720p is the default. The tablet prefers a camera-native size at the requested frame rate.
For a non-native 180p, 450p or 540p output, Blent can scale a 360p input on the
tablet GPU. For non-native 720p it can downscale a 1080p input, and for non-native
1080p it can upscale a 720p input.
The camera must advertise the input and the encoder must accept the output and
frame rate. The tablet rejects camera sizes with a known frame duration too long
for the requested rate. A camera that omits stream timing uses its camera-wide
advertised frame-rate range as the available admission evidence. The tablet
scaled path requires Android 10 or later, a camera input advertised for
SurfaceTexture, and an advertised hardware surface-input AVC encoder that
supports the output size and frame rate. While streaming,
the desktop shows the tablet capture and encoded output dimensions. Upscaling
produces more output pixels from the same captured detail. On the tested tablet
scaling used additional CPU and memory. 1440p (QHD) and 2160p (4K UHD) exceed
the current camera profile limits. Lower frame rates and bitrate can reduce the
tablet-to-computer stream. The calling application's own resolution, bitrate and network behavior
determine internet usage; the Blent camera bitrate controls its USB stream.

## Direct USB camera integration status

For paired USB, choose **Direct USB** under **Advanced camera settings** and paste
the full **Tablet** fingerprint from USB connection controls. Choosing USB clears
the ADB serial; choosing ADB clears the USB peer. **Save** saves; **Start/Restart camera**
applies the profile without restarting display sharing.

The host needs an `accessory-transport` build. On Android, the offer shows the
requested lens and requires local **Start camera**. **Allow camera in background**
is available only if the computer requested it, and starts off for each new owner.
Pairing and Android permission remain separate. Stop affects only camera sharing.

Direct USB remains experimental. T858 acceptance
observed front 640×360 and rear 320×180 delivery on an API 36 RugKing Pad 2 Pro,
with debugging on/off, fresh consent after software-only reconnect, separate Stop
and original worker retirement. That build downscaled native 640×360 capture to 320×180 on the host.
Other devices/providers and unrestricted latency or leak freedom are not qualified.

Starting a **new USB connection** can reset that tablet's USB transport and briefly
interrupt an ADB desktop connection. Starting camera sharing on an **existing
authenticated USB connection** does not reset USB. Source loss or revocation ends
the camera registration; start a new host request to invite again.

The host allows two minutes for local media approval by default. Expiry ends the
invitation; it does not prove cleanup or restart capture. Advanced independent
resource deadlines are described in the [technical reference](camera-reference.md#direct-usb-camera-integration-status).

## Adjust freshness and bandwidth

The host appends an H.264 access-unit delimiter after each picture packet so the
decoder can emit it without waiting for the next camera frame. Configuration-only
packets remain unchanged. This removes the parser's frame-boundary wait; it does
not bound sensor, decoding or calling-application latency.

The experimental freshness setting defaults to **150 ms**, range **50–2000 ms**.
It limits extra encoder-queue age, not total camera delay. Lower values can discard
more stale frames but cause more freezing. A fresh keyframe is needed after a gap;
a two-second wait without one stops sharing.

Adaptive bitrate is on by default. Your bitrate is the ceiling; the default
minimum is **1000 kbit/s**, capped by that ceiling. The controller lowers the
target under pressure and raises it after sustained healthy feedback. Turn off
adaptive bitrate for a fixed target. Hardware may not meet a target exactly.
[Exact rules and measurements](camera-reference.md#freshness-and-recovery) explain
the limits; a 150 ms setting does not promise 150 ms recovery or camera latency.

For packet schemas, worker/frame ownership and historical Chrome/USB checks,
read the [camera technical reference](camera-reference.md). Windows and macOS
webcam output adapters are not implemented; Windows preview disables Start.

### Camera statistics

During a session, open the tablet’s **Camera** tab and read **Details** at
the bottom of the window. **Approve camera on tablet** appears for a confirmed
permission request. **Waiting for video** means the stream has yet to arrive.
If video is arriving without a statistics report, Details shows **Camera
measurements unavailable**. Camera2 capture counts
distinct, increasing sensor timestamps from capture-start callbacks received
in the last two seconds on Android (up to 255 starts). It includes captures
that never reach the encoder. Callback batching can affect short windows.
No recent starts or no complete report for two seconds shows as unavailable.
The last two seconds of decoded
frames and successful fresh virtual camera writes are counted independently.
Allow two seconds for the initial window to fill. Every decoded frame has a new
ID even for a static scene. The periodic refresh of an old ID counts as a repeat.
Black safety frames are excluded. Skipped IDs become known on the next successful
write and may include frames discarded when the pool was full. Counts restart on
reconnection. Hiding the preview leaves the output measurements running.

Output latency starts when the host publishes a transformed frame. It excludes
sensor, encoder, transport and decoder delay. A successful write cannot establish
the rate observed by an application such as Meet.

Set `BLENT_CAMERA_TRACE=1` on the host camera process before starting it to
show estimated Android-to-write p50 and p95 ranges. This adds FFmpeg logging
and parsing work. A wider range indicates greater timing uncertainty.
**Camera2 callback** omits the time before Android delivered the callback
when the sensor clock is unknown, as on the tested RugKing. **Sensor** uses
the realtime capture timestamp. Unmatched frames do not contribute.

**Decoder** shows the saved preference, the decoder in use and its trial
measurement, any unavailable or rejected GPU, and a software fallback after a
GPU failure.

Compare **Preview published** with **Texture updates**. A lower texture rate
with stable low delay indicates skipped thumbnails. Increasing texture age
indicates the GUI is falling behind. Texture updates measure submission to egui.
Display scanout and compositor presentation are outside this measurement.

On Linux the default paths are preferences. For each lens Blent tries the
matching **Blent Front** or **Blent Rear** label at the default number first,
then other matching numbers in ascending order. Nondefault paths are pinned.
Each opened device must still match its label and grant an exclusive lock.
A nondefault path disables automatic provisioning for the pair.

### Optional Linux capacity helper

For on-demand provisioning install the distribution's v4l2loopback module,
v4l2loopback-ctl, util-linux and polkit. An administrator can install the
fixed operation from the reviewed checkout with

```sh
sudo install -D -o root -g root -m 0755 scripts/provision-webcams.sh /usr/local/libexec/blent/provision-webcams
```

Keep the directory and all parents under administrator control. The helper
accepts no arguments. It can load v4l2loopback with zero initial devices
and adds only missing Front and Rear labels with exclusive capabilities.
Concurrent creators lock the same module directory. Where udevadm is
installed, the helper requires its `wait` command and waits up to five
seconds for udev to initialize both labelled nodes before returning
success. A timeout fails provisioning. On systems without udevadm the
device manager must provide access independently. The helper does not
grant access or change permissions. Check group membership and local
device rules if the unprivileged user still cannot open both endpoints.

The operation never deletes devices or unloads modules. An interrupted
creation may leave idle capacity for the next request. Session ownership
is the lock on each open
file description. The last worker to close it releases that claim even on
process death. Existing readers and unrelated kernel devices survive.

T2747 guest verification uses
`bash scripts/benchmarks/webcam-capacity-guest.sh KERNEL /usr/bin/v4l2loopback-ctl`.
Linux 7.0.0-48 with unrelated video20 admitted two concurrent requests and
one retry, resulting in exactly one Front and one Rear at video0 and video1.
Only the disposable guest unloads the test module during teardown.

T2824 tested three fresh loads under systemd-udevd 259.9 in QEMU.
After each provisioning request, a non-root member of the video group
immediately opened and exclusively locked both nodes. The guest applied
its own video group and 0660 device rules.

The T2748 guest held a reader across writer exit and helper retry.
The driver refused deletion while busy and a replacement writer acquired
the released lock. Stop never requests deletion, even without a reader.
