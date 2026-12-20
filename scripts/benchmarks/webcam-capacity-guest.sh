#!/bin/bash
# T2747. No host device forwarding, sharing, display or network.
set -eu
kernel=$(realpath "$1")
root=$(mktemp -d)
mkdir -p "$root"/{bin,dev,sys,proc}
cp /usr/bin/busybox "$root/bin"
ln -s busybox "$root/bin/sh"
cp "$(dirname "$0")/../provision-webcams.sh" "$root/ensure"
cp "$2" "$root/bin/v4l2loopback-ctl"
cp /usr/bin/flock "$root/bin/"
while read -r library; do
    cp -L --parents "$library" "$root"
done < <(ldd "$2" /usr/bin/flock | awk '/=> \// { print $3 } NF > 1 && $1 ~ /^\// { print $1 }' | sort -u)
while read -r action source _; do
    if [[ $action == insmod ]]; then
        zstd -dq -c "$source" > "$root/$(basename "$source" .zst)"
    fi
done < <(modprobe --show-depends v4l2loopback)
cat > "$root/init" <<'GUEST'
#!/bin/sh
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
insmod /mc.ko
insmod /videodev.ko
insmod /v4l2loopback.ko devices=1 video_nr=20 card_label=Unrelated exclusive_caps=1
sh /ensure &
peer=$!
sh /ensure && wait "$peer" && sh /ensure || poweroff -f
names=$(cat /sys/class/video4linux/video*/name | sort)
echo "$names"
[ "$names" = "Blent Front
Blent Rear
Unrelated" ] || poweroff -f
[ "$(cat /sys/class/video4linux/video20/name)" = Unrelated ] || poweroff -f
# Keep an independent opener across provisioning and writer exit.
exec 7</dev/video0
exec 8<>/dev/video0
flock -xn 8 || poweroff -f
exec 8>&-
sh /ensure || poweroff -f
if v4l2loopback-ctl delete /dev/video0; then poweroff -f; fi
exec 8<>/dev/video0
flock -xn 8 || poweroff -f
exec 8>&-
exec 7<&-
rmmod v4l2loopback && echo CAPACITY_RETIRED
poweroff -f
GUEST
chmod +x "$root/init"
echo "Trial artifacts in $root"
(cd "$root" && find . -print0 | cpio --null -o -H newc --quiet) > "$root.cpio"
timeout 60 qemu-system-x86_64 -machine accel=kvm:tcg -cpu max -m 768 -nodefaults -no-user-config \
    -nographic -serial stdio -monitor none -net none -no-reboot -kernel "$kernel" \
    -initrd "$root.cpio" -append 'console=ttyS0 quiet rdinit=/init panic=-1' | tee "$root.log"
grep -q '^CAPACITY_RETIRED' "$root.log"
