#!/bin/bash
# T2750. Build from the T2749 initramfs tree. No host peripherals forwarded.
set -euo pipefail
kernel=$(realpath "$1")
base=$(realpath "$2")
packages=$(realpath "$3")
root=$(mktemp -d)
echo "Seat evidence in $root"
test -f "$base/blent-display-guest"
cp -a "$base/." "$root/"
mkdir -p "$root"/{etc,run,tmp/.X11-unix,var/log,var/lib/xkb,root,usr/bin,usr/lib/systemd}
printf 'root:x:0:0:root:/root:/bin/sh\n' > "$root/etc/passwd"
printf 'root:x:0:\nvideo:x:44:\ninput:x:101:\nrender:x:102:\ntty:x:5:\n' > "$root/etc/group"
cp -a "$packages/usr" "$root/"
cp -a --parents /usr/share/{X11,libinput,xkeyboard-config-2} /usr/lib/xorg /usr/lib/systemd/systemd-udevd /usr/lib/udev/rules.d/{50-udev-default,60-input-id,60-drm,60-persistent-input,71-seat}.rules /usr/bin/{Xwayland,xkbcomp,xrandr,xinput,udevadm} "$root"
libs=$packages/usr/lib/x86_64-linux-gnu
while read -r library; do
    cp -L --parents "$library" "$root"
done < <(LD_LIBRARY_PATH=$libs:$libs/weston ldd /usr/lib/xorg/{Xorg,modules/drivers/modesetting_drv.so,modules/input/libinput_drv.so} \
    /usr/bin/{Xwayland,xkbcomp,xrandr,xinput,udevadm} "$packages"/usr/{bin/{wayland-info,weston},sbin/seatd} \
    "$libs"/{weston/{libexec_weston,kiosk-shell}.so,libweston-14/{drm-backend,xwayland}.so} |
    awk '/=> \/(lib|usr)\// { print $3 }' | sort -u)
for module in virtio_dma_buf virtio_gpu virtio_input; do
    zstd -dq -c "$(modinfo -n "$module")" > "$root/$module.ko"
done
cc -static -O2 -Wall -Wextra -Werror scripts/benchmarks/display-seat-touch.c -o "$root/touch-trial"
cp scripts/benchmarks/display-seat-init.sh "$root/init"
chmod +x "$root/init"
(cd "$root" && find . -print0 | cpio --null -o -H newc --quiet) > "$root.cpio"
for server in xorg weston reconnect; do
    timeout 110 qemu-system-x86_64 -machine accel=kvm:tcg -cpu max -m 1200 -nodefaults -no-user-config \
        -device virtio-vga -device virtio-tablet-pci -device virtio-keyboard-pci \
        -nographic -serial stdio -monitor none -net none -no-reboot -kernel "$kernel" \
        -initrd "$root.cpio" -append "console=ttyS0 quiet rdinit=/init panic=-1 seat_trial=$server" |
        tee "$root.$server.log"
done
for server in xorg weston reconnect; do grep -q '^SEAT_STABLE' "$root.$server.log"; done
