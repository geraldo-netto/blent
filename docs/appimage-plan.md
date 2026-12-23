# Install and use the AppImage

Use the AppImage to run Blent without installing its desktop libraries separately.
You still need a compatible Linux desktop, EVDI driver and device permissions;
follow [installation prerequisites](installation.md#linux-artifacts-and-prerequisites).

AppImage, an Arch recipe and a portable tarball are the Linux build formats.
Check [releases](https://github.com/geraldo-netto/blent/releases) for published files.

```mermaid
flowchart LR
    A[AppImage file] --> B[Run directly]
    A --> C[Register for this user]
    C --> D[Installed copy and desktop launcher]
    D --> E[GUI or background daemon]
    H[Host driver and permissions] --> E
```

Run directly to try the package. Register it to keep a stable installed copy and
launch it from your desktop menu. Neither route installs the kernel driver.

## Launch and install for your user

On Linux x86-64 with glibc 2.36 or newer, replace `X.Y.Z` with the version
in your downloaded or built filename:

```bash
image=./blent-X.Y.Z-x86_64.AppImage
chmod +x "$image"
"$image"                  # GUI
"$image" status           # daemon CLI
"$image" --daemon --help
```

Stop any running Blent daemon before explicitly registering this distribution:

```bash
"$image" --install-user
```

User registration installs the taskbar and tablet-mode tray icons in the user's
hicolor theme, rebuilds the GTK icon cache when available, and signals the
theme change to running desktops.

Registration installs these files:

| Component | Location or behavior |
| --- | --- |
| Bundle | `$XDG_DATA_HOME/blent/appimage/Blent.AppImage` or `Blent.AppDir`; default data directory: `~/.local/share` |
| Command launchers | `~/.local/bin/blent` and `~/.local/bin/blent-gui`, both using this distribution |
| Desktop launcher and user service | Point to the installed copy |
| Previous GUI executable/link | Saved under `$XDG_DATA_HOME/blent/appimage/gui-backup.*/blent-gui` for rollback; its symlink target is unchanged |

The installed wrapper extracts the image when needed, so it works without FUSE
(the filesystem facility normally used to mount an AppImage). Registration
preserves preferences and autostart intent. Existing desktop login entries are
redirected to this copy; an enabled service gets its entry repaired even when
the desktop does not activate `graphical-session.target`.

Registration does **not** start streaming, enable autostart, activate EVDI,
uninstall packages or change system configuration. Use the GUI to change
autostart. Repeated registration reuses the managed launcher; paths and arguments
with spaces or shell metacharacters remain literal.

### Update a registered AppImage

1. Stop the daemon and close the old GUI.
2. Register the new AppImage with `--install-user`.
3. Open the installed desktop launcher.

Preferences stay in the same user location.

Keep the installed image in place. A running portable GUI reports a missing
launcher if its outer image moves. It uses systemd only when the service's
installation marker matches this image path; otherwise it starts its own
foreground daemon.

### Remove a user registration

First [stop Blent and its sharing sessions](../SECURITY.md#how-to-uninstall-completely).
Remove the following entries if they belong to this AppImage registration.
Use the default directories below unless you registered with absolute
`XDG_DATA_HOME` or `XDG_CONFIG_HOME` values.

| Location | Blent-owned entries |
| --- | --- |
| `~/.local/share/blent/appimage` | `Blent.AppImage` or `Blent.AppDir`, plus `blent`, `blent-gui` and `gui-launcher` wrappers or links. Inspect `gui-backup.*` separately. |
| `~/.local/bin` | `blent` and `blent-gui` links pointing to the registered bundle or its wrappers |
| `~/.local/share/applications` | `blent.desktop` |
| `~/.local/share/icons/hicolor/scalable/apps` | `blent.svg` and `blent-pen.svg` |
| `~/.config/systemd/user` and `~/.config/autostart` | `blent.service` and `blent.desktop`, respectively |

After removing the user unit, run `systemctl --user daemon-reload` if a systemd
user manager is available.

## Without FUSE; replacing libevdi

The [runtime supports extraction](https://docs.appimage.org/user-guide/troubleshooting/fuse.html):

```bash
"$image" --appimage-extract-and-run
# Or retain an editable directory:
"$image" --appimage-extract
./squashfs-root/AppRun --install-user
```

User installation holds the user registration lock through bundle publication
and launcher registration. A concurrent AppImage or source installation for the
same data directory is rejected; retry after the first finishes. The lock file
remains at `$XDG_DATA_HOME/blent/.install.lock`; do not remove it to bypass an
active installer. Extracted bundle
renames target the exact directory. Registration retains the previous bundle,
service unit, launchers, and icons until every publication succeeds. A failed
attempt restores the previous files. If the installer is killed, a later run
first tries to restore the saved registration under the same lock. A failed
restoration reports the location of the retained recovery files.

Registration from a manually extracted directory copies it to
`$XDG_DATA_HOME/blent/appimage/Blent.AppDir`. Registration from automatic
extract-and-run copies the original image. The launcher propagates extraction
mode to children. Every independently launched daemon invokes the outer image
again and owns its own runtime lifetime; closing the GUI cannot unmount the
daemon's files. Manually extracted execution uses the persistent directory.
Both launch and registration accept `APPIMAGE` only when the inherited `APPDIR`
resolves to the executing Blent directory. Foreign inherited values are discarded,
so launching an extracted Blent from another AppImage cannot register that program.

`usr/bin/libevdi.so.1.15.0` remains unmodified and replaceable, with the
`libevdi.so.1` link beside the helper. Use an extracted directory to replace it
with an ABI-compatible library and retain the applicable license notices.

## Bundled dependencies and host requirements

The bundle supplies desktop programs and libraries. Your computer supplies the
kernel, graphics drivers and device access. The details below help diagnose
library or codec problems; ordinary installation does not require changing them.


The bundle contains the GUI, daemon, helper, Bash, pinned upstream **FFmpeg
6.1.6/ffprobe**, Debian ADB and discovered dependencies. FFmpeg is built from
unmodified, checksum-pinned source on Debian 12, with its libav libraries linked
into the executables. Its external libx264, libx265, libvpx and libaom codec libraries
have a private search directory that takes precedence over matching host
libraries. AppImage therefore uses its selected codec build independently of
the operating system's FFmpeg package.

The build includes H.264/HEVC/VP9/AV1 VAAPI and H.264/HEVC/AV1 NVENC support,
plus software H.264, VP9 and AV1. A compiled backend still needs compatible
host hardware/drivers and a usable tablet decoder. Automatic selection retains
the existing compatibility, quality, measured timing and render-progress checks;
installing a newer codec library does not prove that AV1 or HEVC is fastest.
The generic x86-64 build retains runtime CPU dispatch rather than requiring
the build machine's instruction set. Stock source receives no codec patches;
Blent supplies its existing low-latency runtime options.
The bundled libx265 software encoder also preserves the existing HEVC framing
regressions; it is not an additional automatic-selection candidate.

Other matching host library SONAMEs are preferred, with bundled fallbacks, for
GPU and desktop integration. Dynamically loaded X11/Wayland libraries are also
included; the helper prefers its sibling libevdi. Private search paths apply
only to bundled executables. AppRun does not set a global `LD_LIBRARY_PATH`
that could affect host utilities. This is an ABI baseline, not a promise that
every distribution or graphics stack works.

The host still supplies its matching glibc/loader, GPU implementations and kernel
interfaces. EVDI/DKMS for the running kernel, graphics drivers, `/dev/uinput`, USB
permissions and any Xorg/compositor integration remain host setup. Follow
[installation prerequisites](installation.md); the bundle includes the explicit
`usr/share/blent/setup-evdi.sh` tool. Core host utilities and a Linux desktop
session are required. No package smoke check deliberately attaches EVDI.

## Build inputs, licenses and sources

This section is for packagers and redistributors. Keep matching source archives
and notices with the binary package. The checks below verify collected inputs;
they do not establish legal completeness.

### Reproducible inputs

`packaging/appimage/build.py` consumes the portable Debian 12 Linux bundle.
`packaging/ci/Dockerfile` supplies the dependencies and matching source indexes.
Packaging tools are pinned with SHA-256 in `tools.json` and runtime sources in
`runtime-inputs.json`; a changed or missing digest fails before execution. Every bundled ELF is checked against the
glibc 2.36 ceiling. The AppImage and portable tarball use the same ABI check.
Shipped executables must expose a numeric glibc version requirement. Dependency
libraries may have no glibc requirement. Private glibc ABI references and
requirements above 2.36 fail. Missing libraries or corresponding sources fail packaging.
`ffmpeg.json` pins the upstream FFmpeg source and NV codec headers;
`ffmpeg_bundle.py` verifies them before extraction/build. Packaging builds this
version with two compiler jobs by default (`--ffmpeg-jobs 1..128`); a previously
built prefix may be supplied with `--ffmpeg-prefix`, but its recipe, executable
hashes, versions and encoder inventory must pass verification. Downloaded source
archives and verified CLI prefixes live under `--ffmpeg-cache`. Cache keys include
the pinned recipe and archives, configure flags, native tool bytes, Debian package
versions, architecture and compiler environment. A warm build verifies the prefix,
sources and notices before reuse. Successful builds release the private source and
object trees. Failed builds keep their private tree for diagnosis.

### What to distribute

The required `blent-<version>-AppImage-sources.tar.gz` asset contains exact
Debian corresponding-source archives and descriptors, Rust dependency sources,
the pinned libevdi source, upstream FFmpeg/NV header archives with their build
manifest, and AppImage runtime source. Debian archive checksums
are verified against their source descriptors. `usr/share/doc/blent/bundled`
contains dependency copyright files and a version/license/source manifest.
Project source is supplied by the matching release tag. Keep the source asset,
notices and matching project source alongside any redistribution.

### Rust notices and source selection

Rust notices retain their crate-relative paths, including nested font licenses,
`UNLICENSE`, notice directories and Cargo's declared `license_file`. The manifest
records each notice's SHA-256 and verifies its bytes against the corresponding
crate source archive. Missing declared files, absent or empty notices, symlinks
and nonregular notice files fail packaging. Existing output paths are not replaced.
Notice discovery is filename-based; it does not establish legal completeness.

Some published crates omit their workspace license texts. The repository's
`packaging/appimage/supplemental-notices/manifest.json` pins the recovered texts by
exact crate version. The collector verifies crate metadata, manifest bytes,
upstream revision and notice hashes, then adds them under `.blent-upstream-notices/`
in an owned temporary source copy. Notice outputs and source archives preserve
that namespace; the output manifest records supplemental provenance. Cargo's
cache remains unchanged. Unknown/mismatched versions and missing required inputs
fail; no license text is inferred or downloaded.

The release script and collector share the host/GUI build options in
`packaging/appimage/rust_build.py`. Source selection queries the host, GUI and audio helper together
for Linux x86-64 using locked, offline Cargo metadata and `cargo tree --edges
normal,build`. Each expanded tree selects dependencies. Metadata supplies exact
package identities and source paths. This excludes dev-only dependencies and
dev-feature unification while retaining build helpers and the native audio adapter.
The union is deduplicated by package ID, and each crate record identifies its
selecting build manifests. Ambiguous identities, external path dependencies and
missing roots fail explicitly. Cargo caches must already contain selected inputs.

### Publication checks

The publisher verifies the AppImage, source archive, Arch recipe, Linux tar,
APK and `SHA256SUMS` as one complete asset set before publishing. Maintainer: [Geraldo Netto](https://github.com/geraldo-netto).

### Extraction runtime ownership (T1622)

The runtime is built from checksum-pinned type2-runtime 20251108 and its pinned
musl, zlib, zstd, FUSE and squashfuse sources. Blent's extraction lifecycle patch
is included in the corresponding-source asset under `blent-runtime-build/`, with
its build recipe, tool versions, runtime checksum and native qualification fixture.
The runtime uses musl's allocator; it does not link mimalloc.

Each extraction invocation owns a private `mkdtemp` directory and pins its inode
with one descriptor. The original AppRun child borrows that tree. The parent
blocks and synchronously forwards TERM/INT/HUP while observing that exact child;
it removes the tree only after reaping the child, including nonzero exits.
Unknown wait outcomes retain ownership and report the failure. A failed extraction
or fork has no child borrow and can clean up immediately. Cleanup checks the
pinned root identity and never follows symlinks. Packaging admits at most 63 nested
directory levels, funding musl's 64-descriptor traversal plus the root pin.

Before the spawn no child exists to receive a forwarded stop (T2973). The runtime
polls the blocked TERM/INT/HUP without waiting before every extracted entry and
once more immediately before the fork. The first stop found is consumed: no
further entry is written, AppRun is not started, the partial tree is removed like
a failed extraction and the runtime exits 127, the status a forwarded stop that
ends the child already produces. A stop whose inherited action is ignore, as
under `nohup`, is not consumed; it stays pending and is forwarded to the child
after the spawn. The poll runs between entries, not inside one, so a stop waits
for the entry being written. A stop arriving after the last poll is forwarded
to the new child. `--appimage-extract` has no owner and is not polled.

Successful cleanup assumes the filesystem permits removal and the original child
eventually retires. Cleanup errors return failure and name the retained directory
for manual removal; `NO_CLEANUP` explicitly requests retention. SIGKILL, a host
crash or a child that never retires can leave an extraction behind. No deadline
makes live files safe to remove. The actual-runtime fixture checks concurrent
invocations, signal forwarding, retention before retirement and removal afterward,
and that a stop pending on entry writes no entry, starts no AppRun and exits 127
while an ignored one still runs AppRun; it runs before every AppImage assembly.
Native fault tests run in the normal Python tooling suite. These checks do not
exercise a physical FUSE mount.

To reproduce only the runtime from an unpacked corresponding-source asset:

```sh
python3.12 sources/blent-runtime-build/runtime_build.py \
  --sources sources --workspace /tmp/blent-runtime-reproduction --jobs 2
```

Use a fresh workspace. Debian 12 ships Python 3.11, which lacks
`tarfile.data_filter`. The packaging image (`packaging/ci/Dockerfile`) therefore
builds a checksum-pinned CPython 3.12.16 from python.org as
`/usr/local/bin/python3.12`, and the image build fails if the filter is missing
(T2738). The packaging entry point defaults to `python3.12`.
Set `BLENT_PACKAGE_PYTHON` in the container to select another executable with
`tarfile.data_filter`. Run `python3.12 -c "from tarfile import data_filter"`
to check the default interpreter. The build verifies the filter before staging
and checks every runtime archive digest before extraction. Keep the payload
compiler, linker and runtime build in Debian 12 to preserve its ABI.

Build tools are GCC, Make, Autoconf, Automake, Libtool,
Meson, Ninja, pkg-config, patch, Python and mksquashfs. They are packaging tools,
not new requirements for an installed Blent application.

T1630 also qualifies explicit `--appimage-extract-and-run` and environment-only
`APPIMAGE_EXTRACT_AND_RUN` invocation against ordinary and bounds-instrumented
runtime builds. The instrumented executable is a packaging test artifact; the
shipped runtime reserves the argument terminator without sanitizer dependencies.

The packaged FFmpeg launcher declares its native executable and codec files for
[tuning-cache runtime identity](ffmpeg-runtime-identity.md). The host rehashes
these components when opening a tuning context.
