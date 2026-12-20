#!/bin/bash
# T2753. Build a disposable Linux desktop from the T2749 guest, without user state.
set -euo pipefail
base=$(realpath "$1")
ctl=$(realpath "$2")
root=$(mktemp -d)
echo "Guest root $root"
test -f "$base/blent-display-guest"
test -f "$base/lib/modules/$(uname -r)/modules.dep"
cp -a "$base/." "$root/"
mkdir -p "$root"/{etc,run,tmp/.X11-unix,var/log,var/lib/xkb,root,usr/bin,usr/lib/systemd,home/trial}
mkdir -p "$root/bundle/bin"
mkdir -p "$root/bundle/scripts" "$root/bundle/packaging/icons"
cp scripts/{install,user-registration,write-desktop-entry,write-systemd-service}.sh scripts/blent.{desktop,service} "$root/bundle/scripts/"
cp packaging/linux-payload.conf "$root/bundle/packaging/"
cp packaging/icons/{blent,blent-pen}.svg "$root/bundle/packaging/icons/"
. packaging/linux-payload.conf
IFS=: read -ra programs <<< "$BLENT_PROGRAMS"
for name in "${programs[@]}" "$BLENT_USB_HELPER"; do
    cp "target/release/$name" "$root/bundle/bin"
done
cp host/evdi/evdi_helper "$root/bundle/bin/"
cp -L /lib/libevdi.so.1 "$root/lib/libevdi.so.1"
install -m 755 scripts/provision-webcams.sh "$root/usr/local/libexec/blent/provision-webcams"
cp "$ctl" "$root/usr/bin/v4l2loopback-ctl"
cp -a --parents /etc/pam.d/{other,common-auth,common-account,common-password,common-session,common-session-noninteractive} \
    /usr/lib/pam.d/polkit-1 /usr/lib/polkit-1/polkitd \
    /usr/share/dbus-1/{system.conf,system.d/org.freedesktop.PolicyKit1.conf} \
    /usr/share/polkit-1/actions/org.freedesktop.policykit.policy \
    /usr/share/{X11,libinput,xkeyboard-config-2,glvnd,fonts/truetype/dejavu} /usr/lib/xorg /usr/lib/systemd/systemd-udevd \
    /usr/lib/udev/rules.d/{50-udev-default,60-input-id,60-drm,60-persistent-input,71-seat}.rules "$root"
cp /usr/bin/bash "$root/bin"
for name in cp mv ln mkdir chmod dirname realpath timeout stat install readlink mktemp env rm cat; do
    cp "/usr/bin/gnu$name" "$root/usr/bin/$name"
done
cp -L /usr/bin/{dbus-daemon,dbus-uuidgen,pkexec,lsusb,adb,ffmpeg,ffprobe,xkbcomp,xrandr,xinput,xwininfo,udevadm,setpriv,sed,grep,setsid,awk,glxinfo} "$root/usr/bin/"
libs=/usr/lib/x86_64-linux-gnu
drivers=(
    "$libs"/{libGL.so.1,libEGL.so.1,libEGL_mesa.so.0,libGLX_mesa.so.0,libGLX.so.0}
    "$libs"/{libXcursor.so.1,libXrandr.so.2,libXfixes.so.3,libXinerama.so.1,libXi.so.6,libX11-xcb.so.1}
    "$libs"/{libxkbcommon-x11.so.0,libusb-1.0.so.0,libudev.so.1,libgallium-*.so}
    "$libs"/security/pam_{env,permit,deny,unix,umask}.so
    "$libs"/{gbm/dri_gbm.so,dri/swrast_dri.so}
)
cp -L --parents "${drivers[@]}" "$root"
while read -r library; do
    cp -L --parents "$library" "$root"
done < <(ldd "$root"/{bundle/bin/blent*,usr/bin/*,bin/bash} "${drivers[@]}" \
    /usr/lib/polkit-1/polkitd /usr/lib/systemd/systemd-udevd /usr/lib/xorg/{Xorg,modules/drivers/modesetting_drv.so,modules/input/libinput_drv.so} |
    awk '/=> \/(lib|usr)\// { print $3 }' | sort -u)
for module in virtio_dma_buf virtio_gpu virtio_input; do
    zstd -dq -c "$(modinfo -n "$module")" > "$root/$module.ko"
done
modules="$root/lib/modules/$(uname -r)"
for module in mc videodev v4l2loopback; do
    zstd -dq -c "$(modinfo -n "$module")" > "$modules/$module.ko"
done
printf 'mc.ko:\nvideodev.ko: mc.ko\nv4l2loopback.ko: videodev.ko mc.ko\n' >> "$modules/modules.dep"
cp scripts/benchmarks/installed-seat-init.sh "$root/init"
chmod +x "$root/init"
(cd "$root" && find . -print0 | cpio --owner=0:0 --null -o -H newc --quiet) > "$root.cpio"
