# Use the tablet microphone and speakers

Blent can present the tablet microphone as a Linux input device and send sound
from a Linux application to the tablet speakers. Each direction has its own
Start/Stop controls. Starting Blent, applying settings or reconnecting does
**not** start audio or change your system's default sound devices.

```mermaid
flowchart LR
    M[Tablet microphone] --> I[Blent Microphone on Linux]
    I --> A[Your calling or recording app]
    A --> O[Blent Speakers on Linux]
    O --> S[Tablet speakers]
```

## Before you start

- Use matching Linux and Android builds. Linux audio needs a running PipeWire
  user server, its client library and SPA modules. PulseAudio-only, Windows and
  macOS audio backends are unsupported.
- Packaged builds include the isolated `blent-audio` helper. Source builds need
  `cargo build --locked -p blent-audio`, PipeWire/SPA development headers and libclang
  (`libpipewire-0.3-dev`, `libspa-0.2-dev`, `libclang-dev` on Debian-family systems).
  AppImage uses the host's PipeWire runtime to match its modules.
- Choose the connection separately for microphone and speakers in the desktop
  **Microphone** or **Speakers** tab. ADB is the default. For **Direct USB**, use the full **Tablet**
  fingerprint shown by USB connection controls. A USB target and ADB serial
  cannot be selected together. USB never silently falls back to ADB.
- Direct USB requires an `accessory-transport` build and remains experimental.
  Physical acceptance covers the selected API 36 RugKing Pad 2 Pro, not all tablets.

Missing audio dependencies fail audio Start without preventing display sharing.
For ADB, leave [Blent's temporary mappings](adb-media-mappings.md) under its control
until cleanup finishes. Other ADB operations and unrelated mappings remain usable.

## Start sharing

1. In the desktop **Microphone** or **Speakers** tab, select the connection and preferences for that resource.
   **Save** only saves them; it does not start audio or restart the display.
2. Open Blent on the tablet and choose **Start** for that direction on the
   computer. Direct USB requires local Start for the offered session. An authorized
   ADB invitation starts immediately if Android permission is already granted;
   it has no additional per-invitation approval. Microphone capture needs Android
   microphone permission; speaker playback needs no runtime permission.
3. In your calling/recording application, choose **Blent Microphone** as its input
   or **Blent Speakers** as its output. Blent does not reroute other applications
   or mirror the existing system mix automatically.
4. Choose **Stop** when finished. The session's Linux device is removed. If status
   remains **Stopping**, cleanup is still pending; that direction cannot restart
   until its original workers and connection have retired.

For ADB background audio, enable that direction’s background preference on the
tablet before accepting a computer request for background sharing. This saved
preference is distinct from direct USB’s per-offer consent. Start with the app
visible; an invitation received while hidden does not start a new audio session.

The two directions remain independent. Pairing trusts a computer; it does not
consent to recording or playback. A new USB offer needs fresh local Start.
The tablet controls show the current microphone or speaker worker status next
to the corresponding admitted USB offer.
The CLI equivalents are `blent audio --direction microphone` and
`blent audio --direction speakers`. Add `--serial TABLET_SERIAL` for an explicit
ADB tablet or `--usb-peer <full-tablet-fingerprint>` for direct USB. Ctrl-C/SIGTERM
requests stop and waits for original pipeline cleanup.

Additional CLI flags configure that new session:

| Flag | Default | Meaning |
| --- | --- | --- |
| `--processing` | `speech` | `speech` requests communication processing; `raw` requires advertised unprocessed support. Speech does not guarantee echo cancellation. |
| `--buffer-ms` | `40` | Application buffer from 20 to 200 ms in 10 ms steps. Larger values tolerate more timing variation and add lag. |
| `--background` | omitted (false) | Request continued sharing while hidden, subject to the tablet's background preference and explicit consent described above. Start with the app visible. |

These flags do not edit saved preferences or update an existing session. Stop
and start the affected audio direction to change its session settings.

A new configuration uses independent default microphone and speaker preferences.
An explicitly saved `[audio]` table must contain both direction profiles.
Loading these preferences leaves both audio sessions stopped.

## Choose settings

| Control | Meaning and tradeoff |
| --- | --- |
| Speech / Raw | Speech requests communication processing and available echo cancellation. Raw requires advertised unprocessed support; it is not available on every tablet. Neither choice guarantees acoustic quality. |
| Application buffer | 20–200 ms in 10 ms steps; default 40 ms. Smaller buffers tolerate less timing variation; larger buffers add lag. This excludes device, transport and PipeWire buffering. |
| Tablet microphone gain | 0–200%; default 100%. Android can follow the host processing choice or override it. |
| Tablet speaker volume | 0–100%, for this audio track only. |
| Built-in input/output preference | Requests the tablet's built-in microphone or speaker. The actual route is reported separately. |
| Request low-latency speaker mode | Off by default. Android may decline it; granted mode is reported. It can use more power and does not change the native buffer request. |
| Background audio | Requires a host request and explicit tablet consent/settings. Start while the app is visible. A foreground service and Stop notification keep approved background audio identifiable. |

Changing tablet settings stops that direction. Foreground-only audio stops when
the app hides. Microphone permission loss, native errors, Android silencing or an
observed route change ends capture. Microphone status shows its requested input
and the route reported by Android, including when that route is still unknown.
If Android reroutes an active microphone, the stop message identifies the new
route when available. Start the affected direction again after a route change.
Reconnecting never resumes either direction automatically.

Speaker focus denial prevents playback. Temporary focus loss pauses and clears
queued sound. Even a rapid regain waits for the renderer to flush native output
and discard pre-loss samples, including an unfinished read or partial write.
Focus regain can resume only the same active session. Permanent
focus loss stops it. Android can recreate a failed playback object and
discard the interrupted block. The replacement keeps the admitted route; if
it reports a different route, playback stops and requires explicit Start.

## Quality and troubleshooting

If Start fails, read the direction's status first: check connection/trust,
permission, PipeWire availability and supported processing mode. Raw processing
was explicitly unsupported in the selected RugKing test. Do not disable consent
to work around a failure.

The application drops stale audio and plays silence when input runs out. After
a stall, a backlog exceeding the selected buffer plus 10 ms is trimmed back to
the selected buffer. This can cause a short gap instead of retaining added delay.
Device
clock correction uses native counters when available; unavailable counters leave
bounded playback at its nominal rate and report drift as unmeasured. Buffer
settings and counters are not measurements of microphone-to-speaker delay.

Selected-device speaker
and microphone/duplex
checks passed. Later debugging-off reconnect checks
and Stop checks
observed fresh consent and original worker retirement. These are bounded observations,
not certification of other devices, sustained clock drift, echo cancellation or
acoustic latency. Muted low-latency tests found about 67 ms less counter-estimated
queued audio; they did not measure sound reaching a listener.

For exact packet schemas, deadlines, ownership rules and regression evidence,
see the [audio technical reference](audio-reference.md).

Closing the desktop window while camera or audio sharing is active minimizes it
and keeps the original sessions running. Restore it from the taskbar or, on
Linux, the Blent tray/application launcher. Use the resource’s Stop button to end
sharing; closing an idle window exits normally.

### Independent Linux audio sessions

Each direction starts its own PipeWire helper after the tablet accepts that
invitation. Stop or loss of the connection retires that direction. Reconnecting
requires a new invitation. Neither camera nor display sharing is required.
Blent does not change the default input or output. The T2751 integration test
runs both start orders with a simulated tablet and real CLI processes against
a private PipeWire server. It verifies node lifetimes and rejection of the old
invitation. Physical routing and Android consent UI are separate checks.
