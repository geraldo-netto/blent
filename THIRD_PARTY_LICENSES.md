# Third-party components

This index identifies bundled or linked components and where to find their
notices and matching source. Original license texts and copyright notices remain
unchanged. Packaging a component does not establish device support.

- Linux distribution builds enable the host’s `accessory-transport` feature.
  It uses stock Rustls, tokio-rustls, rcgen and their crypto/parsing dependencies. New locked dependency
  notices, exact crate checksums and license declarations are retained in
  [the accessory inventory](licenses/accessory-transport/inventory.json).
  These files come from the local Cargo cache; no upstream source was modified.
  The Linux USB helper links the system's unmodified libusb-1.0 shared library;
  tarballs and user installs use that system library. AppImages bundle its stock
  dependency closure, notices and corresponding source through the existing
  distribution collector. Linux bundles carry both `blent-usb-broker` and
  `blent-usb-io` as executable siblings. See [current compatibility](docs/compatibility.md)
  for the scope of physical pairing, media and provider validation.
- Camera color normalization uses unmodified `h264-reader` and its locked
  dependencies to read/write bounded SPS metadata. Exact versions, checksums and
  upstream notices are in [the camera-color inventory](licenses/camera-color/inventory.json).
  `mp4ra-rust` 0.6.0 workspace notices are pinned to its published VCS revision
  in the [supplemental catalog](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/packaging/appimage/supplemental-notices/manifest.json).
  Blent supplies the byte-formatting operation used by the parser’s diagnostics.
  This independently written workspace package uses Blent’s MIT license.
  The [formatter source](https://github.com/geraldo-netto/blent/tree/configurable-input-devices/adapters/h264-hex) and [license](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/adapters/h264-hex/LICENSE)
  ship in the matching AppImage sources and notice inventory.
- Android APKs carry project notices, the Apache-2.0 runtime dependency license,
  the MPL-2.0 public-suffix data license and its upstream source notice in
  `assets/licenses/`. The reviewed dependency coordinates and artifact hashes
  are in `runtime-dependencies.json` in that APK directory.
  APKs are ZIP archives; these files are readable without installing the app.
  Review the inventory and applicable notices whenever Android dependencies change.
- libevdi (host/evdi/evdi_lib.h, and libevdi.so.1 shipped next to the helper
  in release packages) is copyright DisplayLink (UK) Ltd. and licensed under
  the GNU Lesser General Public License v2.1 or later. It is used unmodified as
  a separate shared library. Source for the bundled v1.15.0 library:
  https://github.com/DisplayLink/evdi/tree/v1.15.0/library
  License text: [LGPL-2.1](licenses/libevdi-LGPL-2.1.txt).
- The evdi kernel module is not part of this project; it is installed from
  your distribution or built from the same upstream repository.
- The AppImage builds unmodified FFmpeg 6.1.6 from upstream source with GPL
  components enabled, including libx264. It also bundles libvpx/libaom and uses
  MIT-licensed NV codec headers. The installed AppImage's
  `usr/share/doc/blent/bundled` directory contains the exact dependency
  notices and manifests. Its required matching `AppImage-sources.tar.gz`
  asset contains the FFmpeg/header archives, build configuration and exact
  Debian sources for bundled external codec libraries. See
  [AppImage dependencies and source distribution](docs/appimage-plan.md).

- The isolated audio helper uses `pipewire`, `pipewire-sys`, `libspa` and
  `libspa-sys` from pipewire-rs 0.10.1, copyright The pipewire-rs Contributors,
  under the [MIT license](licenses/pipewire-rs-MIT.txt). The PipeWire shared
  library and SPA modules are supplied by the host system, including when
  running the AppImage.
