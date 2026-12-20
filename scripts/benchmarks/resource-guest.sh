#!/bin/bash
# T2753. Extend the disposable display-capacity guest without host devices.
set -euo pipefail
kernel=$(realpath "$1")
base=$(realpath "$2")
ctl=$(realpath "$3")
test -f "$base/blent-display-guest"
root=$(mktemp -d)
cp -a "$base/." "$root/"
cp scripts/provision-webcams.sh "$root/ensure"
cp "$ctl" "$root/bin/v4l2loopback-ctl"
while read -r library; do
    cp -L --parents "$library" "$root"
done < <(ldd "$ctl" | awk '/=> \// { print $3 }' | sort -u)
modules="$root/lib/modules/$(uname -r)"
for module in mc videodev v4l2loopback; do
    zstd -dq -c "$(modinfo -n "$module")" > "$modules/$module.ko"
done
printf 'mc.ko:\nvideodev.ko: mc.ko\nv4l2loopback.ko: videodev.ko mc.ko\n' >> "$modules/modules.dep"
cat > "$root/init" <<'GUEST'
#!/bin/sh
[ "$$" = 1 ] && [ -f /blent-display-guest ] || exit 1
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
set -e
trap 'poweroff -f' EXIT
[ ! -d /sys/module/v4l2loopback ]
[ ! -d /sys/module/evdi ]
sh /ensure
[ ! -d /sys/module/evdi ]
[ "$(cat /sys/class/video4linux/video0/name)" = "Blent Front" ]
[ "$(cat /sys/class/video4linux/video1/name)" = "Blent Rear" ]
exec 7</dev/video0
exec 8<>/dev/video0
flock -xn 8
exec 8>&-
if v4l2loopback-ctl delete /dev/video0; then exit 1; fi
sh /usr/local/libexec/blent/provision-display.sh 1
/probe
sh /ensure
exec 8<>/dev/video0
flock -xn 8
exec 8>&-
exec 7<&-
rmmod v4l2loopback
[ "$(cat /sys/devices/evdi/count)" = 1 ]
/probe
echo RESOURCES_INDEPENDENT
GUEST
(cd "$root" && find . -print0 | cpio --null -o -H newc --quiet) > "$root.cpio"
timeout 120 qemu-system-x86_64 -machine accel=kvm:tcg -cpu max -m 768 -nodefaults -no-user-config \
    -nographic -serial stdio -monitor none -net none -no-reboot -kernel "$kernel" \
    -initrd "$root.cpio" -append 'console=ttyS0 quiet rdinit=/init panic=-1' | tee "$root.log"
grep -q '^RESOURCES_INDEPENDENT' "$root.log"
