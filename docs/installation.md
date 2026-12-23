# Installing Blent for Linux

Blent needs a Linux desktop program and an Android app built from the **same
checkout**. Use matching files from the [fork releases](https://github.com/geraldo-netto/blent/releases)
or [build both programs from source](development.md#building-from-source).
The instructions below also apply to locally built artifacts.

**Before connecting a display:** read the [current limitations](compatibility.md#current-fork-limitations).
A Cinnamon/Xorg crash during virtual-display attachment remains unresolved; its
former TODO item T222 was retired without a fix.
Save your work before testing an affected desktop.

```mermaid
flowchart LR
    A[Choose matching desktop and Android builds] --> B[Install desktop files]
    B --> C[Check driver and input permissions]
    C --> D[Reboot if setup requests it]
    D --> E[Run blent doctor]
    E --> F[Install Android app and connect]
```

## Choose an installation

The portable packages target **Linux x86-64 with glibc 2.36 or newer**. This is a
library compatibility baseline, not certification of every desktop or GPU.
Local source builds may need a newer glibc.

| Route | What to do |
| --- | --- |
| Source checkout | Follow [development](development.md#building-from-source). Build both applications from that checkout. |
| `blent-<ver>-x86_64.AppImage` | Follow [AppImage setup](appimage-plan.md). It bundles desktop libraries but still needs host driver and permission setup. |
| `blent-<ver>-PKGBUILD.tar.gz` | Install AUR `evdi-dkms`, extract the recipe, then run `makepkg -si`. |
| `blent-<ver>-linux-x86_64.tar.gz` | Extract it, inspect `scripts/install.sh`, then run `./scripts/install.sh`. |

The Arch recipe downloads its declared source tag. Use the source route for an
unreleased checkout without that tag. `makepkg -s` installs repository packages;
it does not build AUR dependencies. Install [evdi-dkms](https://aur.archlinux.org/packages/evdi-dkms)
separately. Review each package transaction before accepting it.

For an artifact set with a checksum
manifest, run `sha256sum -c SHA256SUMS` beside **all** files listed in it. Missing
files fail verification. See [release integrity](../SECURITY.md#release-integrity)
for signing limits.

## Linux artifacts and prerequisites

EVDI is the kernel driver that creates the extra display. Its userspace library,
**libevdi**, lets Blent communicate with that driver. Installing one does not
install or update the other.

| Requirement | Purpose |
| --- | --- |
| EVDI module compatible with the running kernel | Creates the extra display |
| FFmpeg with a usable encoder | Compresses the display stream |
| ADB | Connects the development/debugging USB route |
| libusb-1.0 shared runtime | Supports the native USB route |
| libdrm, libevdi and GUI libraries | Connect the desktop components |
| GPU drivers and access to `/dev/uinput` | Graphics support and touch/mouse input |

Automatic dependency installation covers Debian/Ubuntu and Arch-family systems.
Other distributions need manual setup with their own package manager. Detection
matches whole `ID`/`ID_LIKE` words; unknown families receive guidance without
repository changes or dependency installation.

| Family | FFmpeg / ADB packages | EVDI package to check |
| --- | --- | --- |
| Debian/Ubuntu | `ffmpeg`, `adb` | `evdi-dkms` for your kernel |
| Arch | `ffmpeg`, `android-tools` | AUR `evdi-dkms` |

Check `modinfo evdi` and, for DKMS installations, `dkms status`. If a driver build
fails, inspect its build log, kernel compatibility and installed kernel headers.
Follow your distribution or [EVDI upstream](https://github.com/DisplayLink/evdi)
instructions. No single version fixes every kernel combination.

For fast-reconnect failures, use a compatible stock kernel module containing
[upstream PR590](https://github.com/DisplayLink/evdi/pull/590).
[v1.15.1](https://github.com/DisplayLink/evdi/releases/tag/v1.15.1) includes it and
the import-page sizing fix from v1.14.16; check distribution backports separately.
An isolated comparison
reproduced a missing scanout after reconnect without a modeset on Ubuntu 1.14.15
and restored the frame on stock 1.15.1. That result does not validate every desktop
or import boundary. The historical T749 checks record those limits; this review
did not install or reload the host module.

### Which libevdi is used?

Portable tarballs/native packages place libevdi v1.15.0 beside the helper and use
an `$ORIGIN` library lookup. Source installations may use the system library;
if its version is not 1.15.0, the helper logs both versions at startup and continues;
switching from a tarball to a system-linked source build retires the bundled library and its link. A failed install restores both. See [development](development.md). AppImage bundles its own userspace dependencies.

On Debian-family systems, the installer checks for `libevdi.so.1` in a bundle or
system location for prebuilt programs, and the system `libevdi.so` linker file
for source builds. It checks standard locations plus `/usr/local/lib`,
`/usr/local/lib64` and their architecture subdirectories. If needed, it requests
`libevdi1` or `libevdi-dev`, respectively. FFmpeg, ADB and GUI dependencies are
handled separately. Source installation also installs build headers on Debian-family systems and checks for USB, PipeWire, SPA, DRM and libclang before building. The kernel module is still required.

## EVDI setup and safe capacity changes

The full installer and native package hooks preserve loaded EVDI devices:

| Situation | Setup behavior |
| --- | --- |
| Enough devices already exist | Reuse them immediately. |
| More are needed; Xorg is absent | Load the module if needed and add only the missing devices. The default is one display. |
| Xorg or Xwayland is running, or the process inventory cannot be checked | Defer loading/growth to reboot. |
| Provisioning fails | Report failure and ask you to check setup and reboot. |

Arch package installation and upgrades activate EVDI and uinput using the
package-owned module settings and udev rules under `/usr/lib`. An existing
`/etc/modprobe.d/blent-evdi.conf` takes precedence in the boot-capacity report.
The package hook leaves local overrides in place.

Source/tarball installation, `make setup-system` and GUI setup use the
same privileged setup transaction (`scripts/setup-system.sh`). They preserve an existing
`/etc/modprobe.d/blent-evdi.conf` exactly. When the file is absent, the GUI writes
its selected tablet capacity (one to four) and the other routes write the one-display
default. Both also set `initial_loglevel=3`, which keeps EVDI kernel warnings and
errors but drops its informational messages (the driver default is 4). EVDI 1.14.15
and 1.15.1 provide this parameter. Review empty, invalid or externally managed files
manually; do not overwrite them blindly. Setup never edits a preserved file,
including its comments. Only its `options evdi` line takes effect, so a comment
that names a different count is stale. Correct or remove that comment by hand. The transaction refreshes Blent’s owned
uinput rule and boot module list, configures physical GPU boot ordering where
possible, then reloads/triggers udev. Configuration write
errors stop setup before activation. Unavailable GPU ordering, udev or safe EVDI
activation produces actionable warnings; installed configuration remains for
manual activation or reboot. AppImage user registration does no privileged setup.

GUI setup requests its selected capacity for the current session. If live growth
is unsafe, it reports deferred EVDI activation while still configuring input
permissions. When `/etc/modprobe.d/blent-evdi.conf` provides the selected count,
the GUI asks you to restart. When a preserved file provides fewer devices, the GUI
names its `initial_device_count` and asks you to raise it before restarting.
The shared setup transaction ends with one
`blent-setup-result: uinput=… evdi=… boot-capacity=…` line for this purpose.
Under Xorg or Xwayland, the capture helper uses free, pre-created devices and refuses
automatic hot-add when none are free. Review `initial_device_count` and reboot
before starting Xorg to make more capacity available. Existing leases/displays
are preserved.

When a live X server prevents expansion, guarded setup reports the active
logind session, desktop and session type per seat where available. This
snapshot is diagnostic. A Wayland session may still have Xwayland, and
any other seat's X server also prevents growth. Missing seat information
cannot override the system-wide check. Camera setup is independent.

Boot options apply at the next module load. This guard avoids Blent-triggered
hot-add under detected Xorg or Xwayland; it cannot prevent an external display server from
starting concurrently or cure unrelated driver/compositor faults.

### Optional on-demand display capacity

For installations where automatic module loading is appropriate, an
administrator can install the reviewed helper pair in a root-controlled
directory. This opt-in applies to daemon starts, including service starts.

```sh
sudo install -D -o root -g root -m 0755 scripts/setup-evdi.sh /usr/local/libexec/blent/setup-evdi.sh
sudo install -D -o root -g root -m 0755 scripts/provision-display.sh /usr/local/libexec/blent/provision-display
```

With missing capacity and no detected X server, a display start requests
polkit authorization for the configured limit (1–4). The fixed operation
accepts only that count. It uses guarded setup without changing boot
options. An unavailable helper, refusal or unsafe seat leaves existing
cards available. Remove the provision-display entry to disable the request.
Keep one boot device per simultaneous tablet display on Xorg and Wayland
with Xwayland, plus capacity needed by other users. Live creation can
rearrange existing screens (see T2750 in the benchmarks). Missing display
capacity does not require disabling independent media sharing.

### Change the number of tablet displays

Each tablet slot needs its own EVDI device. Setup prepares one by default, which
matches the default **Tablets** limit of 1. To use more tablets at once:

1. Set **Tablets** in the Display settings (1–4) and apply.
2. In General, select **Set up display and input**. If
   `/etc/modprobe.d/blent-evdi.conf` does not exist, setup writes
   `initial_device_count` with the selected number. Without Xorg or Xwayland, it also adds
   the missing devices immediately.
3. If setup reports enough existing devices, those devices are ready even
   under Xorg. That capacity is available without restarting. With Xorg
   running, setup defers loading EVDI or adding any missing devices.
4. If the file already exists, setup keeps it unchanged, including other options
   such as `initial_loglevel` and its comments. If its count is lower than
   selected, the GUI names it. Edit the `options evdi` line yourself, for example
   `options evdi initial_device_count=2 initial_loglevel=3`, and keep any other
   options on that line.
5. Rebuild the initramfs only if it contains the EVDI module itself. Check with
   `lsinitramfs /boot/initrd.img-$(uname -r) | grep 'evdi\.ko'` on Debian/Ubuntu
   or `lsinitcpio /boot/initramfs-linux.img | grep 'evdi\.ko'` on Arch. If that
   lists the module, run `sudo update-initramfs -u` or `sudo mkinitcpio -P`.
   Otherwise EVDI loads after the root filesystem is mounted and reads
   `/etc/modprobe.d` directly. Debian-family images may also hold a copy of
   `blent-evdi.conf` without the module. That copy is unused, and a rebuild only
   refreshes it.
6. If setup deferred activation, check the module and boot configuration,
   then restart. Check `cat /sys/devices/evdi/count` and `blent doctor` after
   setup or after a restart. The **tablet slots** line reports the selected
   and available devices, and the **Tablets** setting shows the same assessment.

Do not unload EVDI or write to `/sys/devices/evdi/add` in a running Xorg
session to skip the restart.

## Start the host

Run `blent doctor` to check setup, then start the host from the GUI. If the command
is not on `PATH`, use `~/.local/bin/blent` or add `~/.local/bin` to your shell's
path. `blent start` runs a foreground session in a terminal.

To start at login, enable **Start Blent with the desktop** in the GUI. The setting
controls future logins only. Use the separate start/stop controls to change the
current daemon (the background desktop process).

- With systemd, a desktop login entry starts `blent.service`. This also works on
  desktops such as Cinnamon that do not activate `graphical-session.target`.
  If that target already started the service, systemd keeps the same daemon.
- Without systemd, the entry runs the daemon directly, without automatic service
  restart supervision.
- Disable autostart in the GUI to disable both the service and login entry.
  `systemctl disable` alone leaves the desktop login entry in place.
- If an enabled unit's user manager is unreachable, restore that manager before
  changing the route or disabling the unit. Blent reports an error in this case.

On desktops that activate `graphical-session.target`, this starts/enables the unit:

```sh
systemctl --user enable --now blent
```

The full source/tarball installer enables the service and creates its login entry
when the user manager is reachable; otherwise it creates a direct-daemon entry.
It reports the route and does not start the daemon during installation.
`make install` preserves the autostart preference and repairs the entry for an
already enabled service. Otherwise it points an existing direct-daemon entry at
the newly installed `blent`, keeping its other keys; it never creates one.
Switching to systemd replaces a direct-daemon entry.

The user service starts the shared ADB server in an independent scope before
connecting to it on loopback port 5037. Stopping Blent preserves that server and
other applications' connections. If the server exits, Blent's service reports
ADB unavailable instead of starting a replacement in its own process group;
restart Blent to recreate the server in an independent scope. If ADB is not
installed, direct USB remains available. Other ADB startup failures are reported.

With a local user manager, the shared USB broker also runs in an independent
scope. It can serve multiple Blent clients and survives a display-daemon restart;
its own resource retirement controls shutdown. Tray-launched settings windows and
release-page applications also have independent lifetimes, so leaving a window
open does not prevent the display daemon from restarting.

### Source installation notices

Source installs collect the release Cargo dependency graph offline, including
build dependencies. The inventory records checksums of the staged programs and
helpers. System libraries and external programs such as FFmpeg remain separate.
Find the manifest and notices under `share/doc/blent/bundled` beside the
installation’s `bin` directory. A reinstall replaces the managed inventory.
Use **About → Open installed bundle notices** to read the local page in a
browser. When the page or manifest is missing, About offers project notices
separately. Those do not describe the installed payload.

### Installed paths

| Files | Location |
| --- | --- |
| User programs | `~/.local/bin` |
| Launchers and icons | `$XDG_DATA_HOME`, default `~/.local/share` |
| User service | `$XDG_CONFIG_HOME/systemd/user`, default `~/.config/systemd/user` |
| Desktop login entry | `$XDG_CONFIG_HOME/autostart/blent.desktop`, default `~/.config/autostart/blent.desktop` |

Both user installers use these paths; empty/relative XDG values use the defaults.
They hold one registration lock, `$XDG_DATA_HOME/blent/.install.lock`, from the
first program until the last launcher, service and login entry are published. A
second concurrent installation fails without changing them; retry afterwards.
Native packages use system-wide paths. For a custom program directory, use
`make install BIN_DIR=/absolute/path`; launchers, service, helper and stop commands
refer to that directory.

Autostart does not supply drivers or permissions. On another init system, arrange
for `evdi` and `uinput` to load at boot. Do not assume it reads `/etc/modules-load.d`.
For example, OpenRC uses the existing `modules` list in
[`/etc/conf.d/modules`](https://github.com/OpenRC/openrc/blob/master/conf.d/modules).
A device manager without udev-compatible rules also needs its own `/dev/uinput`
permission setup. Check both with `blent doctor`.

## Android and first connection

1. Install the matching APK. A debug build produces
   `android/app/build/outputs/apk/debug/app-debug.apk`. Android **8.1/API 27** is the
   minimum; the tablet must also decode the chosen video format.
2. For the ADB route, enable USB debugging in Android Developer options. On many
   devices, tapping *Build number* seven times reveals that menu. Connect a
   data-capable cable and accept the computer authorization prompt.
3. Start the host. It sets up ADB forwarding and, by default, launches the app.
   Enable/place the EVDI output in desktop Display settings if necessary. KDE
   Wayland has the most automation; see [compatibility](compatibility.md).

Turn USB debugging off before selecting the paired, debugging-free USB route;
Blent reserves devices for ADB while they advertise debugging.
For the paired USB route and separate camera/audio permissions, see the
[main guide](../README.md). ADB authorization and Blent pairing are distinct.

The Android app defaults to 50% brightness and a 60 Hz display-mode preference
while its window is in use. Change them in its gear menu. They do not change
other apps' system settings; stream FPS is a separate control.

New configurations use [automatic encoder selection](video-codecs.md#automatic-selection)
with `libx264` fallback after tablet negotiation. Existing explicit choices stay
unchanged; choose `auto` or a supported encoder in Linux settings.

## Capture pipe capacity

Linux **Settings → Video → Advanced video settings → Capture pipe buffer** offers 1, 2, 4 and 8 MiB; default: 1 MiB.
Changing only this setting does not restart the display. The GUI shows actual
capacity and copyable commands for raising the kernel limit. See
[pipe configuration](pipe-buffer.md) for tradeoffs, commands and rollback.

## Initial window placement

On X11, Blent centers on the current primary monitor at launch, using live
coordinates, the available desktop work area, actual decorated window size and
scale. It checks at most 25 times for the window to become visible; if it does
not, placement stays with the window manager. Any monitor count/layout is allowed.
An oversized window keeps its top-left controls on that monitor; later user moves
are preserved. Missing primary-monitor data or a failed query leaves placement
to the window manager, with a standard-error message. On Wayland, the compositor
controls placement.

## GPU ordering before EVDI (T700)

The full installer, `make setup-system` and GUI system setup run
`scripts/gpu-boot-order.sh` before provisioning EVDI. It writes
`/etc/modprobe.d/blent-gpu-order.conf`, requesting that bound, loadable physical
GPU drivers load before EVDI. To run it separately, with those drivers bound:

```sh
sudo bash scripts/gpu-boot-order.sh
```

The helper deduplicates modules and maps NVIDIA to `nvidia_drm` and `virtio_pci`
to `virtio_gpu`. EVDI, simpledrm, built-in drivers and vanished devices add no
entry. It warns if no loadable physical GPU is found; it cannot discover an
unbound GPU or make a missing driver available.

Publication is atomic. Existing files and managed symlinks, including empty
configurations, are preserved. Review the file after changing GPU/driver.
The helper does not reload modules or restart the desktop. Its `softdep` rule
applies at the next EVDI load and requests ordering, not guaranteed GPU readiness.
If EVDI loads from the initramfs (the early boot image), follow your distribution's
procedure to include the rule/modules and regenerate that image.

AppImage includes this helper under extracted `usr/share/blent/`; its user
installer does not run privileged setup. An administrator can run it explicitly.

For system changes and removal, see [security and installation effects](../SECURITY.md).
For failures, follow [troubleshooting](troubleshooting.md) before repeating setup.

### Review existing boot settings before changing or removing Blent

Run `blent doctor` and compare the live count in
`/sys/devices/evdi/count` with the effective `options evdi` lines from
`modprobe --showconfig`. Check `/etc/modprobe.d/blent-evdi.conf`, any
local overrides and `/etc/modules-load.d/blent.conf`. Preserve existing
options and unrelated entries. The display Start helper requests runtime
capacity only. System setup also installs boot configuration. On Xorg
or Xwayland, provision capacity before login and reboot if required.

After uninstalling, review local changes against your pre-install backup.
Remove only entries introduced for Blent that no other application needs.
Check any pre-existing v4l2loopback device numbers, labels and module
options before changing webcam startup. Leave active drivers loaded.
A reader may still hold a camera after the writer stops. Rebuild the
initramfs if it includes the changed settings and verify after reboot.
