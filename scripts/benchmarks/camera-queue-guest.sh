#!/bin/bash
# T2531. No host device forwarding, sharing, display or network.
set -eu
kernel=$(realpath "$1")
root=$(mktemp -d)
mkdir -p "$root"/{bin,dev,sys,proc}
cp /usr/bin/busybox "$root/bin"
ln -s busybox "$root/bin/sh"
cc -static -O2 -Wall -Wextra -Werror "$(dirname "$0")/camera-queue.c" -o "$root/probe"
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
insmod /v4l2loopback.ko devices=1 video_nr=42 'card_label="Blent Queue Trial"' exclusive_caps=1
cat /sys/class/video4linux/video42/name
for mode in dma write mmap stop mmap write; do
    /probe /dev/video42 "$mode"
    echo "$mode status=$?"
done
rmmod v4l2loopback && echo QUEUE_RETIRED
poweroff -f
GUEST
chmod +x "$root/init"
echo "Trial artifacts in $root"
(cd "$root" && find . -print0 | cpio --null -o -H newc --quiet) > "$root.cpio"
timeout 60 qemu-system-x86_64 -machine accel=kvm:tcg -cpu max -m 768 -nodefaults -no-user-config \
    -nographic -serial stdio -monitor none -net none -no-reboot -kernel "$kernel" \
    -initrd "$root.cpio" -append 'console=ttyS0 quiet rdinit=/init panic=-1'
