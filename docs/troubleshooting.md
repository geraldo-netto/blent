# Troubleshooting

Start with `blent doctor`. It checks configuration, tools, devices, adb and
selected desktop/decoder state. ADB is Android's debugging connection tool;
EVDI creates the extra Linux display. Doctor offers diagnostic suggestions;
it does not certify every desktop or encoding combination. Include the exact
fork commit as well as host/app version numbers in a report.

Doctor checks the daemon's reported tablet sessions when available. Without a
live session report, it selects an authorized ADB candidate, preferring USB,
even if the tablet app is absent; the package check then reports installation
instructions. This diagnostic selection does not start sharing or install anything.

Autostart diagnostics recognize both the systemd user service and an enabled
desktop login entry. States such as `static`, `masked` and `enabled-runtime` are
reported by name; a failed or unreadable observation is reported as unavailable.
Doctor does not enable, disable or rewrite either autostart route.

Android shows **Restoring video…** while the authenticated computer still
requests display sharing and video is unavailable. The stream can reconnect
independently of the control connection. Compare the host's video session
timestamps with tablet `BlentVideo` and `BlentTouch` logs to identify the cause.

## Tablet output returns slowly after a service restart on Cinnamon X11

On December 12, 2026, the tablet output returned 13.2 seconds after daemon
startup. The helper started about 1.2 seconds after the daemon and spent about
11.9 seconds acquiring the EVDI card. Relative to the DRM connector event,
RandR reported the tablet output after 27 ms, Cinnamon requested the tablet
mode after 90 ms, and the encoder supplied its configuration after 212 ms.
Xorg and Cinnamon kept their original process IDs through the layout change.

At cold login on the same host, the interval from daemon startup to EVDI
connection was 8.0 seconds. Mode negotiation followed in 75 ms. Both timings
come from one observation each. The native acquisition trace identifies the
wait before EVDI connects, without isolating an individual library call.

On December 17, two Linux service restarts with a RugKing Pad 2 Pro gave the
following timings. The helper measured the four calls with a monotonic clock.
The final column runs from the host video connection to the first tablet render
acknowledgement in the host journal.

| Start | Card discovery | evdi_open | Lease and connector check | evdi_connect | First render ACK |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 53 µs | 12.060 s | 43 µs | 146 µs | 12.276 s |
| 2 | 64 µs | 12.722 s | 60 µs | 162 µs | 12.943 s |

Two separate diagnostic starts using the same bundled libevdi 1.15.0 reported
`Wait for master timed out` before opening card0 as a DRM slave. Xorg ran as
root and the helper user could not read its file descriptors. The pinned
library scans processes between its 50 sleeps of 100 ms. That scan time is
additional. The five-second stream configuration warning can therefore precede
a successful first frame. Extending that timeout would not shorten acquisition.

In libevdi 1.15.1, the attached open entry points delegate to `evdi_open`.
All released open entry points therefore use the same Xorg master wait and
process-descriptor scan. [Public API](https://github.com/DisplayLink/evdi/blob/v1.15.1/library/evdi_lib.h#L97-L102)
· [Attached opens](https://github.com/DisplayLink/evdi/blob/v1.15.1/library/evdi_lib.c#L604-L625)
· [Xorg master wait](https://github.com/DisplayLink/evdi/blob/v1.15.1/library/evdi_lib.c#L230-L395)

T2691 requires a released open path that verifies readiness with the access
the helper already has. A candidate still needs repeated isolated Xorg starts
through the first tablet ACK, with lease and connector checks.

Look for `[evdi-helper] startup` in the service journal. Compare `discovery_us`,
`open_us`, `lease_us` and `connect_us` for the same card. The lease includes a
second connector check. A returned connect call alone does not establish that
a frame reached the tablet.

Input mapping retries when the helper announces its card. A pending connector
during startup needs no XInput change. If the target stays unavailable after
EVDI connects, check the active outputs with `xrandr --current --prop`.
If the output is active and mapping still fails, check `xinput list --short`.

## "Failed to start helper" / "evdi-helper exited prematurely"

Read the preceding error. Possible causes include a missing/incompatible
EVDI module or userspace library, permissions, a busy card, invalid EDID or a
missing helper executable. Check `modinfo evdi`, `cat /sys/devices/evdi/count`
and `ldd` on the installed `evdi_helper`. The desktop distinguishes a
pending capacity check, an unreadable device count, and an absent module.
An absent module is confirmed through Linux's module inventory. A loaded
module can report zero devices.

If the module is loaded but has too few devices, use GUI system setup and
follow its reboot guidance. Setup reuses existing devices and refuses live growth
under Xorg (or when it cannot determine whether Xorg is running). Review
`initial_device_count` in `/etc/modprobe.d/blent-evdi.conf` before rebooting;
preserve other options and administrator-managed settings. Setup never changes
an existing file, so a lower count there persists after every reboot. If the
count is right but `cat /sys/devices/evdi/count` still reports fewer devices
after a restart, check whether the initramfs loads EVDI with an older copy. Follow
[change the number of tablet displays](installation.md#change-the-number-of-tablet-displays)
to check and rebuild it.

**Do not unload EVDI or write directly to `/sys/devices/evdi/add` in a running
Xorg session.** Driver changes can disrupt the desktop. The installer preserves
existing devices and boot configuration; see [safe capacity changes](installation.md#evdi-setup-and-safe-capacity-changes).

## `update-initramfs` prints depthcharge messages

When you rebuild the initramfs, you may see:

```text
Cannot build depthcharge images when no board is specified.
Not booted with depthcharge, so ignoring that.
```

These lines come from the `depthcharge-tools` package, not from Blent. That
package writes kernel images for Chromebook (ChromeOS) firmware. Its hook runs
after every `update-initramfs`. On other computers it writes nothing and exits
successfully, so the initramfs is still built correctly.

To stop the messages on a computer that is not a Chromebook, remove the package.
First confirm that `grep cros_secure /proc/cmdline` prints nothing; on a
Chromebook booted by depthcharge, keep the package. Then check that nothing else
needs it:

```sh
apt-get -s purge depthcharge-tools
```

The simulation should list only `depthcharge-tools` under "will be REMOVED".
Then remove it:

```sh
sudo apt purge depthcharge-tools
```

This removes its initramfs, kernel and boot-service hooks. Afterwards, apt may
report packages it pulled in (such as `cgpt`, `lz4`, `vboot-kernel-utils` and
`vboot-utils`) as no longer needed. Before running `sudo apt autoremove`, review
the list from `apt-get -s autoremove`. If your initramfs uses lz4 compression
(`COMPRESS=lz4` in `/etc/initramfs-tools/initramfs.conf`), keep `lz4`.

## "Failed to open /dev/uinput"

Check whether the module is loaded and the current desktop seat has access.
From a source checkout, when the Blent udev rule is missing:

```bash
sudo modprobe uinput
sudo install -Dm644 packaging/60-blent-uinput.rules /etc/udev/rules.d/60-blent-uinput.rules
sudo udevadm control --reload
sudo udevadm trigger --name-match=uinput
```

Run Blent as the logged-in desktop user; do not use a root daemon as a
permission workaround.

## The app keeps opening and closing / "did not authenticate"

Check that the app and host came from the same checkout. For the ADB route,
check that ADB still shows the tablet as authorized. A stale token, failed token delivery or
mismatched builds can cause this; an older app is not the only explanation.
Authentication is always required; there is no disable switch. ADB delivers
attachment credentials automatically. Direct USB remembers approved fingerprints
by default and asks again when the peer fingerprint changes. Delivery retries back off, potentially to ten minutes; reconnecting the
cable triggers a fresh attempt. Do not include session tokens in public logs.

## Interrupted USB trust or identity

The Linux USB broker resumes a complete interrupted trust update or identity
publication using the original record. An incomplete or conflicting record fails
closed. Its launcher now reports an observed startup exit promptly; another elected
broker still starting keeps the normal readiness wait.

For damaged saved trust, use the absolute path of the matching installation’s
`blent-usb-broker`. Source and tarball installs usually put it in `~/.local/bin`.
For an AppImage, use `usr/bin/blent-usb-broker` inside its permanent extracted
directory, or extract the matching image first and use the resulting absolute
path. In the commands below, set `broker` to that path.

When set, `XDG_STATE_HOME` must be absolute and nonempty. The default when it
is unset is `~/.local/state`. A custom broker uses its explicit `--state` path.

Run repair after the broker for that state directory has exited. A live owner
causes an in-use error. Request normal termination with SIGTERM to that identified
broker process and wait for its cleanup before retrying; retain the stable lock
files. The reset command requires explicit confirmation:

```sh
"$broker" --state "${XDG_STATE_HOME-$HOME/.local/state}/blent/connection" \
  --reset trust --confirm-reset
```

This removes remembered tablet approvals and interrupted trust files while
preserving the host certificate/key. Reconnect and approve the tablets again.
For incomplete or invalid host identity storage, explicitly select the broader
reset instead:

```sh
"$broker" --state "${XDG_STATE_HOME-$HOME/.local/state}/blent/connection" \
  --reset identity --confirm-reset
```

Identity reset also removes every approval bound to the former identity. The next
broker start creates a new identity, which requires renewed approval on the tablets.
Both resets retain durable intent through interruption and finish it before admitting
trust. Unsafe file permissions, links or foreign ownership require correcting the
filesystem problem; a reset reports that failure and preserves its recovery marker.

On Android, use **Settings → Saved computers → Reset saved computers**, then
confirm. This preserves the tablet identity. See [saved computers](saved-computers.md)
for cancellation and cleanup behavior. The host repair adapter is Linux-only.

## The tablet stays disconnected and `adb devices` shows `offline`

The tablet can stop answering ADB over USB while the cable stays attached. The
display stops, `adb devices` lists the tablet as `offline`, and `blent doctor`
reports `ADB connection offline: <serial>`. The Linux desktop Tablet view
marks the connection **ADB offline** and shows recovery guidance for its
transport. Blent logs the change once in the service journal.

On Linux the service then resets the tablet's USB link after
`adb_offline_reset_seconds` (default 30 seconds), as if the cable were replugged,
and logs each attempt. While the tablet stays offline it retries with doubling
delays up to 15 minutes. If the tablet still does not return, replug the cable
or turn USB debugging off and on again on the tablet. See the
[settings guide](settings.md#other-controls) to change or disable the reset.

If ADB lists the tablet as `device` again, follow `ADB admission` entries
for its serial in `journalctl --user -u blent`. Blent reports changes in the
reason for waiting. `Probe` means the tablet check is pending. `Retiring`
means the previous slot is still reserved. A confirmed return wakes the
original route cleanup worker so it can recheck identity and mappings.
Leave the reverse mappings in place during cleanup.

A `cleared` entry can also mean the device disappeared. Confirm reconnection
with the tablet connection message and a moving picture. If it stays blank,
save the service journal, `blent status`, `adb devices -l` and the reverse
listing for the same tablet before restarting the service.

## Black screen on the tablet

1. Check `blent status` and the connection route shown in the GUI.
2. For ADB only, check `adb devices` and `adb -s TABLET_ID reverse --list`
   for the assigned ports (8890/8891 by default for the first slot). For paired
   direct USB, check the desktop connection/trust status instead; ADB listings
   do not diagnose that route.
3. For a service launch, inspect `journalctl --user -u blent -n 200`.
   Direct GUI launches log to `~/.local/share/blent/daemon.log`.
4. Check the selected encoder and desktop Display settings. The virtual
   output may be disabled, or FFmpeg may lack the selected encoder.

If `blent doctor` reports that display inventory is unavailable or has no
matching output, check for the reported EVDI connector in your session's
Display Settings. On X11, `xrandr --current --query` also lists the outputs.

For a foreground debug run, first stop the service with
`systemctl --user stop blent` (or stop an unmanaged daemon with
`blent stop`), then run `RUST_LOG=blent=debug blent start`. This can
attach an EVDI display; it is not a read-only diagnostic. Do not deliberately
repeat a session-crashing attachment on your working desktop; see below.

## Touch or pen land on the wrong screen

Wayland mapping checks KWin D-Bus. X11 writes use native XInput/RandR;
install `xinput` and `xrandr` for discovery and readback. Mapping runs on attachment and mode changes, and graphics-tablet
mode targets a physical screen. KScreen selection honors the enabled physical
output's current KScreen priority; the former priority bug (T299) has regression
coverage. Check mapping after mode changes. When no mapping adapter responds, Blent reports that automatic mapping is
unavailable. Use manual mapping in your compositor’s input/output settings if
supported. `blent doctor` gives the same guidance.

For an X11 session, inspect `xrandr --listproviders` and `xrandr --query`.
If the EVDI provider is not linked, the general command is
`xrandr --setprovideroutputsource EVDI_PROVIDER SOURCE_PROVIDER`, replacing
both names/IDs with the appropriate providers from that output. Do not assume
the source is provider 0. Display-server/driver support is required; this
command changes the live display configuration.

Automatic KScreen placement requires a Wayland session and an executable
`kscreen-doctor`. An empty `XDG_CURRENT_DESKTOP` does not disable it.
Blent applies a layout only after the tool reports the matching EVDI connector.
If placement is unavailable, use your session's display settings.

## Cinnamon or Xorg restarts when connecting

A 2026-09-17 incident report
recorded an Xorg crash during an EVDI attachment. The root cause and mitigation
remain unverified; its former TODO item T222 was retired without a fix. A later startup-geometry fix does not establish that
the crash is fixed. Preserve the journal and Xorg/coredump evidence; further
reproduction needs an isolated session.

## The on-screen keyboard pops up or remains disabled

Blent saves KDE's keyboard setting before suppressing it while touch devices
exist, then attempts restoration. Invalid/unreadable saved state prevents a new
suppression; failed persistence also leaves the keyboard unchanged (T334).
Restoration failures are logged and the saved state is retained for retry.
Once restoration is recorded, a failed file removal leaves a cleanup record
that Blent can retry without changing the keyboard again.

If the keyboard remains disabled, inspect the log and restore your desired mode
in **System Settings → Virtual Keyboard**. Repair a damaged saved state before
retrying; simply restarting the daemon is not a guaranteed recovery.

## Video stutters when the mouse crosses between the tablet and a monitor

On composited X11 with EVDI, Blent draws the pointer itself across every
monitor sharing the tablet’s X11 screen while a tablet display is active. One
owner then keeps the pointer through monitor boundaries, which avoids the
slowdown. The pointer on those monitors follows Blent’s sampling rate of up to
60 Hz. Keep any AMDGPU `SWcursor` setting needed for desktop stability.

If stutter appears only at the boundary, open **Display → Pointer** in the
desktop application and check that it says **Drawn by Blent on every screen**.
`blent doctor` prints the same choice on its `pointer` line.

To limit Blent’s drawing to the tablet output, for example when a faster monitor
makes the 60 Hz pointer noticeable, choose **Drawn by Blent on the tablet only**.
Choose **Drawn by the desktop** to let the X server draw the pointer everywhere.
Then press **Save & restart all displays**; the tablet reconnects with the new
choice. The same setting is `cursor_scope = "continuous"`, `"surface"` or
`"native"` in `config.toml`. The `BLENT_X11_CURSOR` environment variable used
by earlier builds is no longer read; remove it from any service override.

## Wi-Fi is stuttery

The historical locked-radio test had a median close to USB, but much longer
tail delays. Your network may differ. See [benchmarks.md](benchmarks.md).
Use USB when those delays are disruptive. `blent wifi --off` does not close
the tablet's adb network listener; see [SECURITY.md](../SECURITY.md).

## A required GLIBC version is not found

The binary or one of its libraries was built against a newer glibc than the
runtime provides. The portable workflow targets glibc 2.36; local builds may
need newer versions regardless of the displayed Blent version. Use a build
matching your distribution, or rebuild with the documented portable toolchain.
Do not replace the system glibc to satisfy an application binary.

## A busy EVDI card is selected despite another free card

Automatic sessions lease free cards rather than assigning them by enumeration
order. Restarting capture prefers its previous card if still free, otherwise
it searches the current card set. Explicit helper `--card` pins remain strict.
If every card is connected or leased, automatic growth is refused under Xorg.
Use [system setup and reboot guidance](installation.md#evdi-setup-and-safe-capacity-changes)
instead of repeatedly starting capture. Outside Xorg the helper may request more
capacity; check its error and EVDI permissions if that fails. Include
card/connector state in reports without removing another application's display.

## Getting more help

Open a [fork issue](https://github.com/geraldo-netto/blent/issues) with the
build commit, `blent doctor` output and relevant log excerpt. Remove tokens,
device serials and other personal information before posting.
