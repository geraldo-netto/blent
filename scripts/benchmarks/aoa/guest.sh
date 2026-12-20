#!/bin/bash
# Isolated USB loopback. The matching dummy_hcd is loaded only in the guest.
set -euo pipefail
kernel=$(realpath "${1:?kernel image}")
controller=$(realpath "${2:?matching dummy_hcd.ko}")
here=$(cd "$(dirname "$0")" && pwd)
adapter=$here/../../../host/accessory
root=$(mktemp -d)
echo "Evidence: $root"
mkdir -p "$root"/{bin,proc,sys,dev,tmp}
cp /usr/bin/busybox "$root/bin"
ln -s busybox "$root/bin/sh"
cp "$controller" "$root/dummy_hcd.ko"
for module in udc-core libcomposite usb_f_ss_lb g_zero; do
    zstd -dq -c "$(modinfo -n "$module")" > "$root/$module.ko"
done
cc -std=c11 -O2 -Wall -Wextra -Werror -I"$adapter" -I/usr/include/libusb-1.0 \
    "$here"/{loopback,storage}.c "$adapter"/{accessory,availability,contract}.c -lusb-1.0 -o "$root/probe"
while read -r library; do
    cp -L --parents "$library" "$root"
done < <(ldd "$root/probe" | awk '/=> \// { print $3 } $1 ~ /^\// { print $1 }')
cat > "$root/init" <<'GUEST'
#!/bin/sh
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
for module in udc-core libcomposite usb_f_ss_lb dummy_hcd; do
    insmod "/$module.ko" || poweroff -f
done
insmod /g_zero.ko loopdefault=1 buflen=65536 qlen=8 idVendor=0x0525 idProduct=0xa4a0
sleep 1
/probe && rmmod g_zero && rmmod dummy_hcd && echo BLENT_USB_RETIRED
poweroff -f
GUEST
chmod +x "$root/init"
(cd "$root" && find . -print0 | cpio --null -o -H newc --quiet) > "$root.cpio"
timeout 120 qemu-system-x86_64 -machine accel=kvm:tcg -cpu max -m 768 -nodefaults -no-user-config \
    -nographic -serial stdio -monitor none -net none -no-reboot -kernel "$kernel" \
    -initrd "$root.cpio" -append 'console=ttyS0 quiet rdinit=/init panic=-1' | tee "$root.log"
grep -q '^BLENT_USB_RETIRED' "$root.log"
