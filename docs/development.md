# Build and develop Blent

Build matching desktop and Android programs, run the checks for your change,
then package only when needed. Building does not install the programs; installation
and live display tests change the machine.

| Task | Start here |
| --- | --- |
| Build Linux and Android | [Source build](#building-from-source) |
| Run automated checks | [Running and testing](#running-and-testing) |
| Understand settings/encoder internals | [Defaults](#settings-defaults-and-scope), [encoder tuning](#encoder-tuning) |
| Make a signed Android package | [Release APK](#release-apk) |
| Prepare a release | [Maintainer workflow](#releasing-maintainers) |
| Check package portability | [Container checks](#portable-build-and-package-checks) |

```mermaid
flowchart LR
    A[Matching source checkout] --> B[Build desktop and Android]
    B --> C[Automated tests and per-function checks]
    C --> D[Package and verify]
    D --> E[Explicit installation or release]
```

## Compatibility policy

Owner decision, 2026-10-20: Blent does not require backward compatibility.
Avoid and remove compatibility-only shims, deprecated aliases, legacy APIs,
configuration/data/wire formats, migrations, wrappers and fallback paths.
Update current callers, schemas, documentation and permanent regressions together
instead of preserving obsolete paths. Keep current correctness, independent
contracts, platform boundaries and exact native resource ownership intact.
Track discoveries in `TODO.md`, with one verified commit per removal.

## Building from source

These instructions target the Linux host. The [Windows preview](windows-port.md) has its own build instructions and
explicitly incomplete runtime support. Use the fork checkout and
record `git rev-parse HEAD` when sharing results, since different commits can
carry the same version. Builds may set `BLENT_BUILD_REVISION` to their
verified source revision (including a dirty-worktree qualifier when applicable).
The GUI embeds this value in About's copyable version details; if omitted, it
explicitly reports that the build revision was not recorded. This value is
build metadata, not an independently verified signature or source attestation.

Host build needs stable Rust/Cargo, a C/C++ compiler, make, pkg-config,
libdrm headers, the **libevdi userspace development library** (including the
unversioned `libevdi.so` linker name), libusb and the GUI platform headers below.
The evdi kernel module alone cannot satisfy the helper's `-levdi` link.

On Debian 12 / Ubuntu, install the compiler and GUI prerequisites:

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config git curl ca-certificates \
  libdrm-dev libxkbcommon-dev libwayland-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libssl-dev \
  libusb-1.0-0-dev
# Only for audio sharing or full workspace tests
sudo apt-get install -y libpipewire-0.3-dev libspa-0.2-dev libclang-dev
# Install stable Rust with rustup if cargo/rustc are not already available.
```

If the distribution provides `libevdi-dev`, it supplies the linker library.
For Debian 12, or to match the bundled release library exactly, build the
pinned upstream userspace library (this does not build/load a kernel module):

```bash
git clone --depth 1 --branch v1.15.0 https://github.com/DisplayLink/evdi /tmp/blent-evdi
make -C /tmp/blent-evdi/library
sudo make -C /tmp/blent-evdi/library install PREFIX=/usr/local
sudo ldconfig
```

Runtime additionally needs `ffmpeg`, `adb`/`android-tools`, a compatible evdi
kernel module, and the permissions installed by `make setup-system`.
Microphone/speaker sharing additionally needs a running PipeWire user server;
its client library and SPA modules remain native dependencies. See [audio](audio.md).
Optional Wayland placement uses `kscreen-doctor`. Optional KWin input
mapping uses `busctl` or a supported `qdbus` variant. X11 automatic input mapping
uses `xinput` and `xrandr`. Blent reports unavailable automation and leaves manual
placement and mapping to the session. See [installation.md](installation.md).

```bash
make build            # host, GUI, USB broker, EVDI and USB helpers
make build-audio      # same build plus blent-audio
make install          # copies to ~/.local/bin, installs/reloads the user unit
make install-audio    # build and install with microphone and speaker support
make setup-system     # modprobe.d / modules-load.d / udev rule (sudo)
```

Plain Cargo builds at the workspace root, Make builds, installs and Linux packages
omit the audio helper. Explicit `--workspace` checks still cover audio. A default
build ignores any cached audio executable left by an earlier opt-in build.
A default install removes a previous audio helper only when its checksum matches
the managed source inventory. For an unmanaged or modified helper, the installer
stops so you can move it or choose a separate `BIN_DIR`.
Use `bash scripts/install.sh --with-audio` for source setup with audio dependencies.

These install/setup commands modify the machine. For a configured systemd
desktop, enable **Start Blent with the desktop** in the GUI (including Cinnamon);
`make install` does not do that. Without a user manager, launch `blent start`
in a terminal. See [installation](installation.md) before attaching EVDI.
Make delegates user-file installation to `scripts/install.sh --user-install`;
both routes honor absolute XDG data/config base directories, falling back to
HOME defaults for unset, empty or relative values.
Local, portable-release and Arch helper builds share `host/evdi/Makefile` for
the source list, C11 mode and `-Wall -Wextra -Werror`. Its default optimization
is generic `-O3`; the recipe accepts `CC`, `CFLAGS`, `CPPFLAGS` and `LDFLAGS`.
An exported `CFLAGS`, such as the `-O2` set used by distribution package builds,
replaces that default. The NV12 conversion object keeps all of those flags and
then adds `-O3 -ftree-vectorize -ftree-slp-vectorize`, because its kernels rely
on compiler vectorization; no other object overrides the caller's level.
`OUTPUT` selects the helper path and `EVDI_LIBRARY_DIR` selects an optional
linker-library directory, both relative to `host/evdi` unless absolute.

Both Linux helpers include `host/native.mk`. Use `make -j3 build` to share
three job slots with Cargo. Each helper locks its source directory during a
build and keeps objects under its own ignored `.native/`. Make preprocesses
each source, then compares the resolved source, flags, compiler executable,
recipe and object checksums before reusing that object. The link still runs
to pick up current libraries. A successful changed binary replaces its
destination atomically. Use `make clean` after replacing tools hidden behind
a compiler wrapper or changing the compiler's internal tools in place.

Direct helper invocation uses FPS 10–90, scale 1–4, conversion workers 0–128
(0 selects automatic capacity), maximum idle read interval 100–1000 ms, and card indices -1 through INT_MAX (-1 selects
automatic acquisition). Inherited capture/control descriptors must be at least 3.
Numbers are plain decimal digits, with one minus sign only for the card indices;
each option may be given once.
Malformed, repeated or out-of-range options exit with status 2 before native admission;
valid numeric descriptors still require a suitable live socket. Values are never
silently clamped. Running without an EDID argument prints the complete usage.
The source helper normally finds the system libevdi installed above; bundling
is a separate release step. Add `~/.local/bin` to PATH if needed.

Native Linux Make/source-install workflows explicitly build into the repository's
`target/release`, overriding Cargo target-directory environment/config settings.
Install, run, status, stop, list, local packaging and clean use that same output
directory. Direct Cargo commands still honor their normal target-directory
settings; the isolated CI scripts explicitly manage their own directory.

Use OpenJDK 21 for Gradle, SDK platform 34 and Build Tools 36.0.0.
The Gradle daemon uses JDK 21. Android sources still target Java 17.
The Gradle 9.4.1 wrapper runs Android Gradle Plugin 9.2.1 with built-in Kotlin.
Gradle skips unchanged Kotlin tasks. Changed tasks recompile all their Kotlin
sources because incremental compilation left anonymous media delegates calling
an obsolete interface after a signature change (T2743). This increases rebuild
time after edits.
Run `./android/gradlew -p android :app:verifySdkMetadataReader` to check
platform v4 and system-image v5 schema support. Set `ANDROID_HOME` to the SDK
root or put `sdk.dir=/absolute/sdk/path` in ignored `android/local.properties`.
SDK tools must have their licenses accepted. No connected device is needed
for unit tests or APK builds.

From the repository root, `make android` and `make android-install` follow
Gradle's daemon preference. Reusing the JVM reduces startup time for
repeated builds and keeps memory allocated between runs. Use
`make android-once` for a single debug build with `--no-daemon`.
This choice leaves the Kotlin recompilation safeguard in place.

To build and install manually, run

```bash
cd android
./gradlew assembleDebug
adb install -r -g app/build/outputs/apk/debug/app-debug.apk
```

`make android-install` uses the same `-r -g` flags: replace the matching-signed
app and request grants for its declared runtime permissions: Camera,
Microphone and, on Android 13 or later, Notifications.
These grants do not start capture. Android still controls special access, USB consent
and signature permissions. Manual APK installation uses Android's normal
permission prompts; revoked permissions remain subject to the app's checks.

Or open `android/` in Android Studio.

## Running and testing

For a live foreground run, first stop any service/direct daemon, then use
`RUST_LOG=blent=debug blent start` in the desktop session. This can attach
a virtual display; it is separate from automated validation and inappropriate
for reproducing the known Cinnamon crash on a working desktop.

Normal automated checks (with their prerequisites installed):

```bash
rustup target add wasm32-unknown-unknown # T736 portable-policy compile regression
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
./android/gradlew -p android testDebugUnitTest assembleDebug lintDebug
python3 -m unittest discover -s scripts/tests -p test_android_test_resources.py
python3 -m unittest discover -s scripts/tests -p test_make_android.py
```

Android hosted tests default to a 2048 MiB maximum heap per test JVM and a fresh
worker after 40 test classes. These limits also apply to coverage and TLS
interop tasks; `org.gradle.jvmargs` funds the separate Gradle daemon. Configure
`-PblentTestHeapMiB=128..16384` and `-PblentTestForkEvery=1..1000` with integer
values. Smaller batches release worker-owned Robolectric sandboxes/classloaders
more often, at the cost of JVM startup and instrumentation work. Smaller heaps
may need smaller batches; larger heaps/batches retain more memory. The complete
ordinary suite and coverage passed with the defaults; a smaller selected test
run does not establish a full-suite budget. Invalid budgets reject before
worker launch. Run the offline configuration regression after dependencies have
been cached by the normal Android build.

The normal host suite includes permanent C sanitizer, FFmpeg, GUI startup,
installer, AppImage assembly and current artifact tests. `.cargo/config.toml` serializes
test functions to avoid Linux ETXTBSY races between fixture writes and other
tests spawning processes; concurrency tests still run their own concurrent
clients/tasks. On Debian/Ubuntu, add:

```bash
sudo apt-get install -y python3 python3-xlib python3-tk python3-numpy python3-pil ffmpeg \
  xvfb xauth x11-utils metacity wmctrl dbus-x11 at-spi2-core orca gir1.2-atspi-2.0 libglib2.0-bin libxkbcommon-x11-0 libegl1
```

GCC's ASan/UBSan/TSan runtimes must be installed with the compiler. The GUI
startup test uses an isolated Xvfb session and accessibility bus. T1796 also
checks the control name, role and selected value within each Orca announcement.
To run it directly, use
`cargo test --locked -p blent-gui --test process_exit t1796_`. Android
tests use Robolectric API 27 and 34; Gradle downloads their test images.

The separate [complexity gate](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/scripts/complexity/README.md)
checks a maximum of nine for its supported source and test languages. It uses pinned Python
parsers and a checksum-verified Kotlin compiler; follow its setup and boundary
test instructions before running `scripts/complexity/check.py`. CI runs both
the checker tests and the audit. Its documented macro/C limitations still
require review; this is not a native SonarQube analysis.

The [per-function coverage gates](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/scripts/coverage/README.md) require 80%
executable-line coverage for each production function/method in Rust, Android,
native capture and USB C, and essential installation/packaging scripts. Benchmarks and
nonessential development tools are exempt, while their existing tests remain.
The Linux lifecycle fixtures need private PID and mount namespaces; they use
`unshare` and fail if isolation is unavailable. They never attach EVDI. Native
Windows coverage remains an explicit prerequisite in `TODO.md`.

`scripts/fake-tablet.py` pretends to be a tablet on the loopback ports
(authenticates, reports a resolution, acks frames). For a daemon with custom
`video_port` and `input_port` settings, pass both base ports as `--video-port`
and `--input-port`. The script adds twice the slot number to each base. With
`BLENT_FAKE_TABLET=fake1,fake2` and `max_tablets = 2` it exercises a
second pipeline without a second physical tablet. It still drives the real
host capture/encoder pipeline and can attach EVDI; it is not an isolated unit
test or a measure of tablet decoding. Token discovery uses the daemon's base
selection: an existing XDG_RUNTIME_DIR, then an existing /run/user/<uid>, then
HOME/.cache (/tmp/.cache when HOME is absent). Both resolve base aliases before
using `blent/token` for slot 0 and `blent/token-N` for slots 1–3. Each slot's
credential rotates on logical attachment replacement; wait for slot preparation
before connecting, and restart the client after a replacement. A proven same-tablet
transport migration keeps its key but closes old sockets. Run with the daemon's
environment; the script
reads the token and does not create runtime directories. Rust and Python test
this order against the shared runtime-bases.json fixture. The control channel
uses a five-second setup window, with a 16 KiB HTTP upgrade header limit and
a 64 KiB greeting payload limit. The client drains video
through bounded reusable storage. A successful observation reaches the requested
duration and receives a codec configuration and at least one complete frame.
Malformed packets and early closure or timeout fail the run. ACKs report complete
receipt with synthetic decode time. The T408 replay
recorded one/two/four-client copying and allocation measurements.

## Project layout

<details>
<summary>Source map for contributors</summary>

```
host/              Rust daemon
  src/main.rs        Compile-time platform entry selection
  src/linux_main.rs  Linux CLI orchestration, ADB monitor and per-tablet sessions
  src/windows_main.rs Windows preview entry and backend orchestration
  src/media.rs       Shared codec, frame-generation and live-settings contracts
  src/annex_b.rs     Bounded H.264/HEVC access-unit assembly
  src/framed_annex_b.rs  Bounded stock tee/framecrc packet framing
  src/ivf.rs         Bounded VP9/AV1 packet framing
  src/capture.rs     Capture supervision: settings, cancellation, retries
  src/capture/       Helper/FIFO, encoder, process and desktop adapters
  src/encoder.rs     optional in-process libavcodec encoder
  src/stream.rs      TCP video server, session token, IDR-aware backlog skipping
  src/input.rs       WebSocket input server, uinput devices, KWin mapping
  src/config.rs      re-exports shared settings
  src/runtime.rs     re-exports shared runtime state
  src/latency.rs     encoded-packet-to-render-acknowledgement timing
  src/tray.rs        StatusNotifierItem tray icon
  src/update.rs      release check (report only)
  src/doctor.rs      `blent doctor`
  src/osk.rs         KDE on-screen keyboard suppression over D-Bus
  src/kwin.rs        KWin D-Bus calls, through busctl or qdbus
  src/vdisplay.rs    EVDI discovery via sysfs
  src/edid.rs        virtual-display EDID cache and atomic publication
  evdi/              C helper: EVDI capture → NV12 → FIFO or leased shared slots
    capture.c        EVDI callbacks, mode and framebuffer lifetime
    capture_cadence.c dirty-read, idle and publication timing policy with explicit clock inputs
    conversion.c     per-context workers and native/scaled BT.709 kernels
    frame_exchange.c triple buffers, dirty histories and generation-tagged leases
    fifo_writer.c    nonblocking writes and damaged-inode quarantine
    writer.c         lease ownership, pacing and idle keepalives
    device.c         discovery and exclusive DRM handle lease
    edid.c           bounded EDID loading and validation
    options.c        CLI and environment options
    evdi_helper.c    capture assembly, signals and teardown
common/            settings, commands, version parsing, runtime session ledger
  src/cli.rs         Current shared CLI grammar
  src/edid.rs        shared fixed-porch EDID encoder and scalar request contract
  src/bin/edid.rs    `blent-edid` development file producer
gui/               egui desktop app: status, settings, start/stop
android/           Kotlin/Compose app: MediaCodec decoder, touch/pen capture
packaging/         AppImage builder, PKGBUILD, udev/modprobe files
scripts/           install.sh, release build, fake tablet
docs/              documentation and proposed static-site source
```

The [Windows preview](windows-port.md) distinguishes implemented lifecycle/UI/input
adapters from unavailable streaming and pending native acceptance.

</details>

## Command line

```
blent [OPTIONS] [COMMAND]

COMMANDS
  start           start the daemon
  stop            stop the daemon
  status          show daemon status
  list-displays   show compositor displays and PipeWire status
  wifi            enable ADB TCP; --off forgets/disconnects the saved address
  doctor          diagnose the setup and print fixes
                 FFmpeg CLI builds test one frame for the configured encoder
                 (libx264 for Auto) and listed H.264 alternatives. A passed
                 frame is startup evidence only, not a throughput guarantee.
  cameras         expose tablet front/rear Linux webcams (foreground command)
  audio           share tablet microphone or speakers (foreground command)

OPTIONS (override saved settings for this run)
  --encoder <NAME>      auto or a registered NVENC/VAAPI/software codec profile
  --fps <N>             frame rate (10–90)
  --bitrate <KBPS>      rate-control limit (1000–60000; not enforced by VAAPI CQP)
  --width/--height <N>  capture size (auto_resolution off)
  --quality <Q>         constant-quality target, 12–32, lower is sharper
  --stream-scale <N>    stream-only integer downscale, 1–4; 2 halves both axes
  --conversion-threads <N>  Linux conversion participants per helper: auto or 1–128
  --encoder-workers <N>     libx264 workers: auto or 1–128
  --pen-only            graphics-tablet mode for this run
  --video-port/--input-port <PORT>
  --helper <PATH>, --edid <PATH>
  -h, --help; -V, --version
```

With no subcommand, Blent runs `start`. `--width`/`--height` do not turn off
auto-resolution: set `auto_resolution = false` in config for a manual mode.
With auto-resolution disabled, Blent validates the configured capture geometry
independently of the tablet's native size. The native report must still have
nonzero width and height; an oversized native size does not invalidate a supported
manual mode. An explicit `--edid` pins the supplied EDID instead of generating one.
Before acquiring a DRM device, the EVDI helper checks that the file contains a
valid base header, exactly the advertised number of 128-byte blocks, and a valid
checksum for every block.
Generated EDIDs use the shared application data directory (`$HOME/.local/share/blent/edid`
on Linux). Missing, empty or relative HOME is rejected before cache creation.
The shared `blent_config::edid::Mode` contract produces one owned 128-byte block
without filesystem or platform effects; the host adapter owns cache publication.
Cache names identify the display instance and mode; full generated contents are
checked on reuse and atomically replaced when different, without version suffixes.
`list-displays` uses RandR on X11 and KScreen on Wayland. If the
session has no available inventory adapter, the command reports that condition.
It also shows `wpctl status` when available.

## Settings defaults and scope

<details>
<summary>Exact defaults, bounds and configuration semantics</summary>

These defaults come from `common/src/model.rs`, unless a saved config overrides
them. See the [settings guide](settings.md) for paths and user controls.

| Host setting | Default | Scope or limit |
| --- | --- | --- |
| `encoder` | `auto` | Bounded compatible-encoder probes with H.264 fallback; saved explicit choices remain |
| `encoding_gpu` | empty (Automatic) | Opaque stable identity selected in Video → Encoding GPU; `software` restricts trials to CPU. Linux VAAPI selector; missing/inaccessible selections fall back to software. Restart required. |
| `vaapi_device` | empty | Explicit VAAPI path used when `encoding_gpu` is empty |
| `fps` / `bitrate` / `quality` | 60 / 20000 kbps / 18 | Accepted ranges 10–90 / 1000–60000 / 12–32; encoder-specific rate control |
| `width` / `height` | 2960 / 1848 | Fallback dimensions; `auto_resolution = true` follows tablet geometry |
| `stream_scale` | 1 | Integer 1–4; divides stream dimensions, not capture dimensions |
| `pipe_capacity_mib` | 1 | Linux raw capture pipe request per tablet: 1, 2, 4 or 8 MiB; [live apply, kernel limits and actual capacity](pipe-buffer.md) |
| `tuning_cache_entries` | 64 | Linux retained tuning records: 1–256; applied on the next cache write without restarting media. Smaller limits use less disk but may repeat tuning; [retention rules](video-codecs.md#saved-profile-retention) |
| `encoder_workers` | 0 (Auto) | Software H.264 workers: Auto compares 1/2/4 with the CLI Auto encoder; manual 1–128. One worker remains fallback; explicit restart required |
| `conversion_threads` | 0 (Auto) | Linux conversion capacity per helper: 1–128 participants including the caller; explicit restart required |
| `adaptive_idle` | false | Experimental Linux CLI capture: measure the current automatic encoder/named decoder before trying 2 idle updates/s; fall back to 5 on missing or worse evidence. Motion retains `fps`; explicit restart required. |
| `idle_read_max_ms` | 1000 | Linux, configuration file only: longest wait in milliseconds between screen reads while nothing changes, 100–1000. Lower values can show the first change after a static screen sooner but wake the capture helper more often. Values outside the range are refused at startup; explicit restart required |
| `position` / `pen_only` | `right` / false | Placement / graphics-tablet mode |
| `cursor_scope` | `continuous` | Pointer drawing on composited X11: `continuous` (Blent, every screen), `surface` (Blent, tablet output only) or `native` (display server); other values are rejected; explicit restart required |
| `ten_bit` | false | HEVC FFmpeg path only; not HDR |
| `max_tablets` | 1 | Up to four slots; EVDI capacity required |
| `input_touch` / `input_pen` / `input_pointer` | false / false / false | Each virtual input device is off until enabled; pointer creation also requires pen |
| `input_mouse` | true | Enables finger mouse when the Windows touch/mouse preview selects it; save and restart |
| `direct_input` | absent | Optional Windows preview table: `monitor` identity and `mode = "touch"` or `"direct_mouse"`; selected mode must be enabled; save and restart; physical acceptance pending |
| `host_activity.pause_on_lock` / `pause_on_display_off` / `pause_without_viewer` | true / true / true | `[host_activity]` display pause preferences; daemon restart required; [observation support and independent power constraints](settings.md#host-activity-pauses) |
| `host_activity.viewer_grace_secs` | 30 | 0 disables; values above 600 are clamped. Keeps display work through a viewer reconnect within the grace period; daemon restart required; [tradeoff](settings.md#host-activity-pauses) |
| `video_port` / `input_port` | 8890 / 8891 | Incremented by two per additional slot |
| `check_updates` / `auto_launch_app` | true / true | Update checks and app auto-launch are optional; authentication is always required |
| `wifi_address` | empty | Set by `blent wifi`; reread for reconnect attempts |
| `adb_offline_reset_seconds` | 30 | 0 disables; values above 3600 are clamped. Linux resets the USB link of a tablet that stays ADB `offline`, retrying with doubling delays up to 15 minutes; restart required |

On Linux, **Video → Conversion capacity** offers Auto or a manual 1–128 value.
Use **Save & restart all displays** after changing it. Auto uses startup CPU affinity minus
two, with at least one participant. Manual capacity bypasses that heuristic;
dirty-work dispatch still uses fewer participants for small updates. The calling
thread counts toward the limit, so 1 creates no conversion workers. Capacity
does not limit encoder threads or the application's total threads.

The equivalent CLI override is `blent --conversion-threads 8 start`; use
`--conversion-threads auto` (or 0) to restore Auto for that run. CLI overrides
do not change saved preferences. The startup log reports requested and effective
capacity, which may be lower if worker creation fails. The setting applies to
every helper: four active tablets can request four separate pools. Higher values
consume more threads and may increase scheduling overhead; no throughput or
latency gain on larger machines has been established. Tune for the workload.

Graphics-tablet mode requires `input_pen = true`. The GUI prevents incompatible
toggle combinations; saving or starting with an incompatible file or `--pen-only`
fails with an explanation before restarting or allocating display resources.
Existing invalid files remain editable: enable Pen or disable graphics-tablet mode.

Resolution and FPS are validated together against the generated EDID's supported
**10–655.35 MHz** rounded pixel-clock range. Explicit unsupported combinations,
such as 640×480 at 10 FPS or 3840×2160 at 90 FPS, are rejected before saving,
starting capture or replacing a working stream. The GUI explains invalid drafts
before Save; rejected Android FPS requests restore the host's confirmed values
and show the reason. For a low clock, raise FPS or resolution: 640×480 needs at
least 25 FPS with these fixed porches. For an excessive clock, lower either.

Loading an old saved mode or negotiating native geometry can raise an insufficient
refresh to the lowest supported integer value while preserving the selected
pixels (640×480 at 10 becomes 25 FPS). The confirmed FPS is sent back to Android;
this fallback never lowers an excessive clock into range, and explicit CLI or
settings edits remain rejections. Display refresh and stream FPS still share one
setting. The shared EDID encoder rejects low-clock requests and advertises the
geometry's supported minimum refresh. The 10 MHz boundary is a conservative
supported-timing policy, not proof that a lower clock crashes a kernel or that an
accepted mode works on every compositor. No live desktop attach is needed for
these validation/generation checks.
The GUI offers all registered encoder/profile choices, including HEVC VAAPI;
10-bit controls are enabled for HEVC. The render-node path remains a config setting.
App brightness starts at 50%, refresh preference at 60 Hz; these persist only
in the app and do not set the host stream rate or other apps' display settings.

ADB transport preference recognizes socket serials (`host:port`, including IPv6)
and mDNS service serials (`_adb` / `_adb-tls-connect`, with optional `.local`
and trailing dot). Plain device serials retain USB classification. The shared
classifier drives selection, Wi-Fi setup eligibility and diagnostics; network
ADB alone is not proof of physical Wi-Fi/radio use. Physical deduplication still
requires a nonempty, non-`unknown` `ro.serialno`; service-name prefixes are never
used to merge tablets. This follows AOSP's [mDNS connection naming](https://android.googlesource.com/platform/packages/modules/adb/+/refs/heads/main/client/transport_mdns.cpp)
and [instance-name parsing](https://android.googlesource.com/platform/packages/modules/adb/+/refs/heads/main/client/mdns_utils.cpp).

</details>

## Encoder tuning

<details>
<summary>Per-encoder options and rate-control policy</summary>

- NVIDIA: `h264_nvenc` or `hevc_nvenc` — see the codec section of
  the [video settings guide](settings.md#video) for HEVC and `ten_bit` limits.
- AMD/Intel: `h264_vaapi`, optional `h264_vaapi_baseline`, or `hevc_vaapi`, constant-quality via `quality`.
  The explicit baseline profile maps to stock H.264 VAAPI with Constrained Baseline/CAVLC;
  it reduced decoder delay on the tested tablet at higher bandwidth. Existing selections
  stay unchanged.
  Choose **Video → Encoding GPU** to persist a stable adapter identity. Automatic
  honors an explicit `vaapi_device` path, including a saved renderD128.
  Clear the path to probe accessible Linux render nodes in numeric order with
  one H.264 frame in Auto mode or the requested VAAPI profile in manual mode.
  The CLI encoder uses the first working node. If none works, Auto retains its
  other candidates and manual VAAPI falls back to software. Changing the GPU
  selector leaves the saved path intact. HEVC supports `ten_bit = true`.
  `blent doctor` shows the requested path or GPU policy and labels the resolved
  render node as verified only after an actual VAAPI frame succeeds.
  Pinned selections restrict automatic trials to that VAAPI device and software
  encoders. Explicit incompatible codecs, missing devices and denied access use
  H.264 software; a manual hardware codec receives a bounded isolated encode probe
  before session startup. Unsupported native codecs also fall back to H.264.
  The experimental in-process build supports no explicit GPU selector and uses
  software for pinned requests. NVENC explicit device selection remains unsupported;
  Automatic preserves its existing behavior. The GUI separately reports current
  owned FFmpeg codec and opened render-device evidence; unobserved adapters remain
  unknown, and process evidence does not establish tablet presentation. This setting
  neither moves desktop composition nor enables cross-device capture (T578).
- VP9: `libvpx-vp9` or `vp9_vaapi` on a GPU with encoding support. The CLI
  uses IVF framing and requires a current tablet capability report; see
  [codec compatibility and protocol](video-codecs.md).
- AV1: `libaom-av1`, `av1_nvenc` or `av1_vaapi`, subject to actual encoder and
  tablet support. Shares IVF framing and capability checks with VP9.
- CPU H.264: `libx264`, `ultrafast`/`zerolatency`; throughput depends on CPU,
  resolution and content. No general laptop FPS limit has been measured here.

`quality` selects NVENC CQ, VAAPI QP or x264 CRF. NVENC VBR and x264 VBV
use the bitrate limit; **VAAPI CQP is intentionally uncapped**. For explicit
VAAPI selections the Linux bitrate control is disabled, with its saved value
retained for other encoders. Adjust Quality to change VAAPI quality and bandwidth.
Auto keeps the control editable and warns that VAAPI may ignore it. Android
shows the same encoder limitation; its saved bitrate remains available when the
host selects another backend. This policy does not change the encoder options
or add a bounded VAAPI mode. Do not interpret the configured bitrate as measured
throughput. Static scenes may use much less bandwidth.

Automatic selection and its measurement limits are described in
[video codecs](video-codecs.md#automatic-selection).

</details>

## Optional native encoder worker

<details>
<summary>Build, raw transport and ownership contracts</summary>

```bash
cargo build --release --manifest-path host/Cargo.toml --features inproc-encoder
```

The historical feature name remains `inproc-encoder`, but native libavcodec now
runs in a private, supervised Blent child. Shared raw slots cross exec by descriptor
without another raw-frame copy. Compressed access units cross a bounded stdout
pipe into the parent's existing packet budget; native packet retention remains
local to the worker. Stock FFmpeg needs no patches. The earlier
packet ownership measurements described
the former same-process path, not current cross-process packet delivery.

Native encoder unit tests execute the separately built production worker. The
host test runner and binary coverage collector pass Cargo's reported executable
in `BLENT_TEST_ENCODER_EXECUTABLE`, including with separate intermediate and
target directories. For a direct run with the matching build settings:

```bash
set -o pipefail
worker=$(cargo build --offline --locked -p blent --bin blent --features inproc-encoder \
  --message-format=json-render-diagnostics | jq -ers 'map(select(.reason == "compiler-artifact" and .target.name == "blent" and .target.kind == ["bin"] and .profile.test == false))[0].executable') && \
  BLENT_TEST_ENCODER_EXECUTABLE="$worker" cargo test --offline --locked -p blent --bin blent --features inproc-encoder encoder_worker::
```

The worker retains its first packet validation or write error, rejects subsequent
packets, and reports that cause on stderr with a non-zero exit status. Completion
consumes the output only after the synchronous encoder releases every output
clone. An error never makes a partially written pipe reusable.

Automatic calibration uses CLI profiles; `auto` uses `libx264` in this optional
build. Select a supported explicit encoder to override it. Keyframe requests are
coalesced over stdin. Isolation adds startup and memory cost, as
T819 paired measurements showed.
The worker needs the development libraries enabled by `ffmpeg-next` default features, plus
`pkg-config` and libclang for bindgen. On Debian/Ubuntu, in addition to the
normal build prerequisites:

```bash
sudo apt-get install -y libclang-dev libavcodec-dev libavformat-dev libavutil-dev \
  libavfilter-dev libavdevice-dev libswresample-dev libswscale-dev
```

On other systems, supply equivalent FFmpeg and clang development libraries.
Check that
`pkg-config` resolves all seven libraries above. On atomic distributions a
container can supply the build environment; the installed binary still needs
ABI-compatible FFmpeg shared libraries at runtime. `ten_bit` is not available
on this path. The default FFmpeg subprocess build needs no FFmpeg headers.
The optional build accepts `h264_vaapi_baseline` through a stock VAAPI
hardware-frame adapter using `vaapi_device`. Other VAAPI profiles, VP9 and AV1
remain rejected before capture setup.
The named Encoding GPU selector remains unavailable in this optional build;
use an empty `encoding_gpu` and an explicit `vaapi_device` for this path.
Compiling the feature does not establish hardware availability. The selected
render node, supported dimensions, and stock encoder options must work at runtime.

Raw input is configurable in the host configuration (restart the daemon after
editing):

```toml
raw_transport = "auto"
raw_slots = 4
```

`auto` selects leased shared memory for the optional in-process `libx264`
encoder, where a matched USB replay found consistently lower latency. The
stock FFmpeg CLI build and automatic NVENC input retain FIFO. `fifo` explicitly
restores the previous transport; `shared_memory` explicitly selects the Linux
shared adapter in an in-process build. A CLI build rejects that explicit choice
before starting capture. Shared NVENC capture remains unvalidated on hardware. Baseline VAAPI can explicitly
select `shared_memory`; Auto retains FIFO. The T787 evaluation
measured the removed pipe boundary and validated native shared-slot encoding.
VAAPI still uploads CPU pixels; this is not CPU-to-GPU zero-copy.
Shared capture requires a native page size that divides the 64 KiB control
region. Auto uses FIFO when that check fails. Explicit shared capture rejects
the layout before helper startup. Build the helper and host together because
version 2 descriptors reject the old 4 KiB control region.
`raw_slots` accepts 2–8 (default 4); more slots allow more retained input frames
and consume more memory, without guaranteeing lower latency. Configuration loading
clamps this range; direct validation rejects values outside it. Full slots coalesce
pending capture updates instead of overwriting encoder-retained pixels. Switching
encoders also reconfigures the helper when the automatic transport changes.
The T418 measurements do not compare software encoding against VAAPI or justify changing
an existing hardware encoder selection.

Keep FFmpeg unmodified. Use distribution packages and their matching development
libraries; implement compatibility and encoder integration in Blent's adapters
without maintaining or requiring FFmpeg patches.

### Encoder policy ownership

`common/src/encoding.rs` owns the encoder registry (also used by the GUI), preset/tune/quality options,
nominal GOP, maximum-rate value and buffer sizing. NVENC uses a one-frame buffer;
libx264 uses two frames; both keep the existing 200-kbit minimum and integer
kilobit rounding. VAAPI retains CQP and its existing maxrate argument, which does
not establish a rate ceiling.

The CLI adapter adds command syntax, periodic wall-clock IDRs, explicit
`scenecut=0` for x264, VAAPI upload filters and optional HEVC depth conversion.
The in-process adapter sets bitrate/GOP/B-frame/color fields through the typed
libavcodec context, passes buffer sizes in bits, and requests IDRs on frames.
Its input remains 8-bit NV12; baseline VAAPI uploads immutable CPU planes into
independently owned surfaces. Other VAAPI profiles, VP9 and AV1 are rejected. Both adapters use BT.709
limited-range input; CLI color tags stay before `-i` to avoid conversion.
T373 boundary tests preserve these adapter differences, while the existing
software encode/decode regressions verify color and rate behavior.

### Packetizer ownership and profiling

`host/src/framed_annex_b.rs` reads each complete CLI packet and checks its
size and checksum. `annex_b.rs` scans that packet with a local iterator from
`annex_scan.rs`. It retains bounded prefix data and parameter sets between
packets. An eligible exact-sized single slice can transfer its allocation
directly. Keep queued headers immutable when the configuration changes.

The native worker already supplies packet boundaries. The parent uses
`encoder_parameter_sets.rs` to scan keyframes for configuration. Camera
color normalization also uses the scanner. `encoder_io.rs` handles raw
FIFO input. Both three- and
four-byte prefixes, fragmented headers and multi-slice pictures are covered by
normal tests. Test-only allocation/copy/scan probes and the reproducible baseline
are documented in [the packetizer replay](benchmarks.md#annex-b-packetizer-replay).

</details>

## Release APK

The fork's permanent release key has been provisioned. See
[release signing](release-signing.md) for the public certificate, fingerprint
and build instructions. Builds use `io.github.geraldo_netto.blent` while
Kotlin classes retain the `com.blent` namespace. Official bundle/publication
tooling rejects APKs whose package, launcher or signing certificate differs
from the designated identity, and rejects debuggable APKs. Reuse the designated
key for future fork updates. Set `BLENT_KEYSTORE_PROPERTIES` to an owner-only
properties file outside Git; otherwise Gradle reads `android/keystore.properties`.

For an independent signing identity, the existing local-build mechanism is:

```bash
cd android
keytool -genkeypair -keystore blent-release.keystore -alias blent \
        -keyalg RSA -keysize 2048 -validity 10000
# keystore.properties: storeFile / storePassword / keyAlias / keyPassword
./gradlew assembleRelease     # app/build/outputs/apk/release/app-release.apk
```

The keystore and `keystore.properties` are gitignored. Create a new key only
for a new signing identity; do not regenerate an established release key.
An independently generated developer key is not the official fork key and
fails the official release verifier. Android
requires compatible signing credentials for in-place updates. Debug and
release APKs normally use different keys. See [release integrity](../SECURITY.md#release-integrity).

## Releasing (maintainers)

The portable workflow builds in a Debian 12 container and checks a glibc
2.36 ceiling. This addresses the Linux x86-64 ABI baseline, not GPU/kernel
compatibility. The host also needs Python 3.11+, binutils (including `readelf`), distrobox, Git and the Android
build/signing environment:


```bash
distrobox create --image debian:12 --name blent-build
# Inside: install the host compiler/GUI prerequisites listed above,
# plus patchelf squashfs-tools file, and stable Rust through rustup.
# Enable matching deb-src repositories for the bundled package versions.
# packaging/ci/Dockerfile provides the complete build environment.
# build-release.sh builds and bundles pinned libevdi v1.15.0 itself.

GH_TOKEN=... make publish NOTES=release-notes.md
```

Set `BLENT_BUILD_CONTAINER=name` to use a differently named build container
with `make dist` or `make publish`; an empty or unset value uses `blent-build`.

`make publish` runs `scripts/build-release.sh` and `packaging/build-packages.sh`,
checks that HEAD and both local/origin tag objects match, and refuses to
continue unless all five payloads exist: the portable Linux tarball, AppImage,
AppImage corresponding-source archive, Arch recipe and Android APK. It creates a
**draft**, uploads the five payloads and generated `SHA256SUMS`, then verifies
the complete six-file server asset inventory,
sizes and SHA-256 digests, then publishes. Any earlier failure leaves the draft
unpublished. Publishing needs Python 3.11+ on the host and `GH_TOKEN` with
release write access; credentials are read from the environment inside Python.
The Android release build runs on the host and needs the SDK/JDK and signing
key described above. No publishing command belongs in routine validation.
Version/date entries are checked literally. Before any release API request,
the publisher rechecks the original HEAD/tag object and rejects staged,
unstaged or untracked source changes made during the build. Use a dedicated
release checkout and leave it untouched until publication finishes: these
checks do not make a mutable filesystem an immutable build snapshot or detect
temporary edits that were reverted before the final check.

Ignored build outputs may change. SDK/compiler/container inputs and ignored
signing configuration/keys are supplied by the trusted release environment and
must stay fixed throughout the run; the Git checks do not attest those external
inputs. The release APK must use the fork application ID and designated certificate;
`scripts/verify-release-apk.py` verifies both before publication API writes.
The portable and local build paths stage and check a candidate tarball before
atomically replacing the final Linux release archive. A failed archive build
keeps any prior complete tarball. `make dist-local` uses the local toolchain
and requires an APK signed with the designated release key. It bundles libevdi v1.15.0 beside the helper; if the compiler cannot find
that exact library, pass `LIBEVDI=/absolute/path/libevdi.so.1.15.0`. Its tarball is
only compatible with systems at least as new as the build host. All tar/native
packages carry the notices and documentation listed in
`packaging/distribution-docs.txt`. Update the file inventory when adding,
renaming or removing distributed documentation or notices. Source archives
use the same inventory without needing Git metadata.

Local, portable and CI bundles share `scripts/stage-linux-bundle.sh`. It takes
the Rust binary directory, helper executable, libevdi file and destination;
it copies a replaceable library with its SONAME link and the common support
files. Callers retain build/ABI validation and APK creation. CI package fixtures
omit the APK; local and complete portable release bundles require it.

Before that, for a new version:

1. Bump `VERSION` in the Makefile, `version` in `host/Cargo.toml`,
   `gui/Cargo.toml`, and `common/Cargo.toml` (refresh `Cargo.lock`),
   `versionCode`/`versionName` in `android/app/build.gradle.kts` and
   `pkgver` in `packaging/arch/PKGBUILD`.
2. Add a `## X.Y.Z — YYYY-MM-DD` entry to `CHANGELOG.md`.
3. `make release-metadata DATE=YYYY-MM-DD` (or
   `scripts/update-release-metadata.sh X.Y.Z YYYY-MM-DD`): rewrites the
   source version, preparation date, candidate status and package names in
   `docs/index.html`, `docs/llms.txt`, `docs/sitemap.xml` and `CITATION.cff`.
   This does not verify publication: JSON-LD publication/download fields stay
   null and the citation has no release date. The candidate link names the
   proposed tag and may not resolve until publication.
4. Commit, tag `vX.Y.Z`, push both.

`packaging/arch/PKGBUILD` is a release template. The package builder downloads
that version's published tag over HTTPS, hashes the archive, and inserts its
SHA-256 into the distributed recipe. The tag must therefore exist before running
`packaging/build-packages.sh`. The complete tagged archive, including tracked
development evidence, has a 1 GiB download and scratch-file bound. EVDI uses
the same exact commit as the portable build and a committed archive SHA-256.
When updating EVDI, update both pins and verify the new archive digest. Arch CI
uses the generated recipe. Running `makepkg` directly on the unrendered template
cannot verify its placeholder checksum.

`make publish` re-checks all of it (`update-release-metadata.sh --check`,
the Cargo/Gradle versions, the changelog entry) and stops with a message
naming the stale file rather than publishing a page that still says the
previous version. The Android `versionCode` must be one decimal value greater
than the one in the highest earlier `v*` tag: Android rejects a lower code as a
downgrade, and an equal code does not identify a new release. The first tagged
release has no predecessor. The date defaults to today; `RELEASE_DATE=YYYY-MM-DD` overrides it.
After successful publication, review the release links and dated availability
notes in README/installation docs. Enable/deploy Pages separately if wanted;
its sitemap and robots file are deployment templates, not proof of hosting.
Update documentation branch links when the development work is merged.

## Portable build and package checks

`packaging/ci/Dockerfile` supplies Rust 1.100 on Debian 12, the pinned EVDI
userspace library, GUI libraries, sanitizers and the default workspace test
tools, including libclang for the native audio bindings. The separate
optional-encoder workflow installs the FFmpeg development packages.
The Docker base image is pinned by digest; Cargo uses `Cargo.lock`. Debian
security package updates remain enabled. Build/test tools include `patchelf` and `squashfs-tools`.
AppImage packaging downloads checksum-pinned appimagetool and builds its patched
runtime from pinned sources. The runtime recipe needs Autoconf, Automake, Libtool,
Meson, Ninja and Python 3.12 with tarfile data filters inside the packaging container. Exact Debian corresponding sources also require matching
`deb-src` indexes and network access. See [runtime ownership and reproduction](appimage-plan.md#extraction-runtime-ownership-t1622).
These tools are not dependencies for running an installed Blent package.

From the checkout, reproduce the CI environment and suite with:

```bash
docker build -t blent-ci packaging/ci
docker run --rm --cap-add SYS_ADMIN --security-opt seccomp=unconfined \
  --security-opt apparmor=unconfined \
  -v "$PWD:/work" -v blent-cargo:/usr/local/cargo/registry \
  -v blent-target:/build -e CARGO_TARGET_DIR=/build \
  -e BLENT_TEST_PRIVATE_PID_NAMESPACE=1 \
  blent-ci cargo test --locked --release --workspace
```

The seccomp exception allows the existing ThreadSanitizer test's `setarch`
fallback to disable ASLR for its own child process. The capability, AppArmor
setting and environment variable allow the fake sysfs fixture to run in
private mount and PID namespaces. The suite uses no host display sockets or
device mounts.

`.github/workflows/portability.yml` then builds portable Linux packages and
installs them in clean Debian 12 and Arch containers. The upload carries the
Linux archive and the Arch recipe archive of the same version. The Arch job runs
the production `package()` recipe on the portable binaries, then installs the
result in a second clean container. The package manager resolves ordinary
userspace dependencies; the smoke test assumes the external `evdi-dkms` prerequisite.

The Arch source `build()` recipe pins both Cargo builds to `target/`, matching
`package()` even when `CARGO_TARGET_DIR` or Cargo configuration redirects other
builds. T467 exercises the real recipe with minimal Cargo crates, both override
forms and deliberately stale binaries, then runs the packaged outputs.

These jobs check the glibc 2.36 ceiling for the daemon, GUI, helper **and
bundled libevdi**, verify the helper's `$ORIGIN` lookup and ELF dependency resolution,
check notices, and exercise an idle daemon's direct start/status/stop with
no systemd user manager or display devices. T314 also launches the installed
GUI under an isolated Xvfb and requires its window to open without a panic;
this catches runtime-loaded libraries that `ldd` cannot inspect. The test
installs only the display server and inspection tools in addition to the
package's own dependencies. These checks do not validate EVDI kernel
attachment or desktop/compositor compatibility. Separate autostart fixtures
exercise systemd availability/failure, XDG fallback and actual desktop-entry
launch using disposable programs; they do not exercise a real desktop login.

To generate the same Linux package fixtures locally:

```bash
docker run --rm -v "$PWD:/work" \
  -v blent-cargo:/usr/local/cargo/registry -v blent-target:/build \
  -e CARGO_TARGET_DIR=/build blent-ci scripts/ci/build-artifacts.sh
```

This writes package test artifacts under `dist/`, without an Android APK;
use `scripts/build-release.sh` for the complete release bundle. Both paths
share the Linux layout and ABI validator. Native install smoke scripts under
`scripts/ci/` are intended only for disposable Docker containers.

### Lifecycle command deadlines

The daemon observes pipeline shutdown for `BLENT_SESSION_STOP_MS` plus
`BLENT_REAP_TIMEOUT_MS` and one second of scheduling margin (6.1 seconds with
defaults). The CLI allows 126 seconds, covering both settings at their supported
60-second maxima plus command overhead. GUI direct and systemd commands allow
131 seconds. Client ceilings cover a daemon configured through a different
environment; they do not delay a completed shutdown. Both shipped user units use
`TimeoutStopSec=infinity`, `KillMode=mixed` and `SendSIGKILL=no`. Systemd sends
SIGTERM only to the daemon, which owns native child shutdown and cleanup; there
is no separate ExecStop command. Pending cleanup keeps the unit stopping and
prevents a restart from overtaking the original owner. A GUI command can time
out while that service operation remains pending. Forced administrative kill
or machine power loss cannot preserve this graceful-cleanup guarantee. These
command-response limits are defined in
`common/src/commands.rs`; other external commands retain their five-second
limit. The GUI runs lifecycle actions on its worker and reports an error without
starting a replacement if a direct stop times out. On Linux each bounded command
starts a private process group. Deadline expiration signals that group and the
direct child; asynchronous cancellation also signals the group before dropping
the child. Normal direct children are reaped, and successful commands preserve
their status/output without running cancellation cleanup. A synchronous child
that cannot be signalled is left with a background reaper, so waiting for that
child does not extend the command deadline.

This is a command-response deadline, not transactional cancellation of delegated
work: processes that detach, change credentials or ask another service to act
can continue. Linux checks signal permission separately for group members; a
successful group signal does not prove every member was terminated. See the
[Linux signal contract](https://man7.org/linux/man-pages/man2/kill.2.html) and
[Rust process-group API](https://doc.rust-lang.org/std/os/unix/process/trait.CommandExt.html#tymethod.process_group).
Timeout errors explicitly report this limit. The GUI's two-minute privileged
setup deadline says setup may still be running and asks the user to check its
status before retrying. It does not claim to undo configuration changes or kill
root-owned work. The Windows adapter starts children suspended, binds them to an owned job, then
resumes their original thread. Closing its kill-on-close job supplies the native
process-tree boundary (`common/src/commands/windows.rs`). This does not settle
effects delegated to an unrelated service. Other backend support remains explicit.

Permanent T328 tests use disposable process trees and an isolated Linux
subreaper, cover sync/async timeout, task cancellation, detached work and normal
completion, and verify no delayed writes from ordinary cancelled descendants.
An injected permission denial covers eventual reaping without blocking the
deadline; it does not execute privileged system setup. T094 continues to check
direct-child reaping.

### USB helper runtime

The USB broker passes its selected private runtime directory to `blent-usb-io`
through `BLENT_USB_RUNTIME_DIR`. Direct helper invocations must provide that
absolute, owned private directory explicitly. Probe lock files are opened relative
to its directory descriptor, so long runtime paths do not enlarge the bounded
per-port filename. The helper retains the lock until original process exit; stable
lock files are not unlinked during retirement.

### Attachment-only auto-launch

`auto_launch_app` opens the Android Activity once after forwarding succeeds for
a fresh logical attachment observed by the daemon. Closing the app, a crash or
background eviction requires manual reopening. Route repair, package revalidation,
USB/Wi-Fi migration proven to belong to the same tablet, and credential retries
do not bring the Activity to the foreground. A failed forwarding attempt retains
the initial launch allowance; an attempted Activity launch consumes it even if
ADB's result is lost. A confirmed absence permits one launch on reattachment.
Daemon restart begins a new observation lifetime. Unknown tablet identities are
not merged, and bounded launch-history exhaustion falls back to manual opening.

## Camera feedback probe timestamp capacity

This diagnostic measures camera feedback timing; it is not a virtual webcam
setup guide. Use [camera sharing](cameras.md) for ordinary operation.

The camera feedback probe uses the portable camera profile and measurement options;
its CLI does not expose virtual-camera output paths. The native decoder receives
only the camera profile it needs, independently of V4L2 output configuration.
The probe supports ADB targets; an explicit USB target is rejected
before native setup. Probe duration must be 1–30 seconds and the optional
`--stall-feedback-ms` injection must be 0–1000 milliseconds. Argument policy is
checked before listeners, device discovery or ADB commands.

`camera-feedback-probe` accepts `--max-samples` (default 8192, range 1–1048576).
The probe reserves storage before native setup and fails measurement on exhaustion;
it never silently truncates timestamp history. Increase the cap for longer/faster
trials when memory permits. Stored timestamps cost 8 bytes each (64 KiB by default,
at most 8 MiB), plus allocator/JSON overhead. The compact timestamp array requires
at most `21 * samples + 2` bytes including brackets. No camera frame is stored in
this history. Duration still has its independent 1–30 second limit. Current probe
decoder integration and original native retirement have permanent automated
verification.
Physical camera acceptance remains separate. The implemented T1090
[temporary ADB mapping owner](adb-media-mappings.md) follows the 2026-10-25
exclusive-endpoint decision: cancellation retains the original mapping,
listener reservations and cleanup admission until native settlement and worker
retirement. Unknown delegated outcomes remain owned; an empty listing or elapsed
deadline alone cannot release an unconfirmed creator. Cleanup is conditional on
the host process remaining alive and native outcomes eventually becoming
observable. T1258 selected-tablet acceptance
passed seven scoped cases on the RugKing Pad 2 Pro with Android 16/API36 and
ADB 34.0.4-debian, including host-requested native USB transport reconnect.
Acknowledgement delays were controlled on the host around actual ADB mutations;
physical cable removal and arbitrary native scheduling were not qualified.

## Offline host tests with a cached SDK

For an offline host test run using an already installed x86-64 Freedesktop SDK,
keep the SDK and host fixture-tool ABIs explicit:

```bash
python3 scripts/ci/test-host-offline.py \
  --sdk /absolute/path/to/cached-sdk/files \
  --codecs /absolute/path/to/matching-codecs-extra/files \
  --target-dir /absolute/path/to/owned-test-build \
  --libclang /usr/lib/llvm-18/lib
```

The default runs `cargo test -p blent --all-features --no-fail-fast` offline and
locked, including the normal integration fixtures. Extra Cargo commands follow
`--`; `llvm-cov test` is supported too. For explicit `cargo test --bins` selections,
the runner first builds the selected production binaries with matching package,
feature, profile and target options. This supplies the native encoder worker;
plain Cargo's binary-unit selection does not build that ordinary executable.
Direct Cargo runs must pass the reported path in `BLENT_TEST_ENCODER_EXECUTABLE` as shown above.
For fresh binary-unit coverage, use `scripts/coverage/rust_collect.py`; it prepares
an instrumented worker in its own target tree and attests its bytes. The matching cached codecs-extra extension
supplies libx264-enabled FFmpeg; the SDK supplies headers, remaining native Rust
libraries, interpreter and transitive RPATH (including PulseAudio's private
library directory). Real host PipeWire tools execute with their host plugin
paths; Rust adapters use SDK plugins. D-Bus, Xvfb and namespace fixtures execute
installed tools. Missing prerequisites and foreign cache prefixes/adapters fail
explicitly. This performs no installation, synchronization, fetch or download.

The selected target directory owns its sysroot link, tool environment adapters
and build artifacts. Keep it until its original Cargo/fixture processes settle;
then it can be removed as one cache. The runner replaces its process with Cargo,
preserving the caller's foreground process-group cancellation ownership. Clear
global `LD_LIBRARY_PATH`/`LD_PRELOAD` before choosing this explicit ABI. This is a
local verification environment, not a portable release build or device acceptance.
T835 retains complete-suite acceptance when excluded EVDI fixtures are ready;
no failed fixture is silently skipped.

Generate a development EDID with `make edid`, or
`cargo run --offline --locked -p blent-config --bin blent-edid -- WIDTH HEIGHT FPS OUTPUT WIDTH_MM HEIGHT_MM`.
All positional arguments have defaults (2960×1848, 60 FPS, `s9ultra.bin`, 310×194 mm);
`--instance` selects the display identity and `--name` the monitor label.
The CLI and runtime call the same encoder. Invalid requests are rejected before
opening the output file. A successful file write replaces the requested output.
