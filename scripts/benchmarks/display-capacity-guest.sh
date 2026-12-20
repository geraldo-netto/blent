#!/bin/bash
# T2749. Guest-only DRM setup, no host device forwarding.
set -euo pipefail
kernel=$(realpath "$1")
root=$(mktemp -d)
echo "Evidence in $root"
mkdir -p "$root"/{bin,dev,sys,proc,tmp,usr/local/libexec/blent}
cp /usr/bin/{busybox,flock,pgrep} "$root/bin"
ln -s busybox "$root/bin/sh"
cp scripts/{provision-display,setup-evdi}.sh "$root/usr/local/libexec/blent"
target/debug/blent-edid 1280 720 60 "$root/display.bin"
touch "$root/blent-display-guest"
cc -std=c11 -O2 -Wall -Wextra -Werror -Ihost/evdi scripts/benchmarks/display-capacity.c \
    host/evdi/{device,edid}.c -levdi -o "$root/probe"
while read -r library; do
    cp -L --parents "$library" "$root"
done < <(ldd "$root/probe" /usr/bin/{flock,pgrep} | awk '/=> \// { print $3 } NF > 1 && $1 ~ /^\// { print $1 }' | sort -u)
modules="$root/lib/modules/$(uname -r)"
mkdir -p "$modules"
for module in ttm drm_ttm_helper evdi; do
    zstd -dq -c "$(modinfo -n "$module")" > "$modules/$module.ko"
done
printf 'evdi.ko: drm_ttm_helper.ko ttm.ko\ndrm_ttm_helper.ko: ttm.ko\nttm.ko:\n' > "$modules/modules.dep"
cat > "$root/init" <<'GUEST'
#!/bin/sh
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
[ ! -d /sys/module/evdi ] || poweroff -f
sh /usr/local/libexec/blent/provision-display.sh 1 || poweroff -f
ls /sys/class/drm
/probe && [ "$(cat /sys/devices/evdi/count)" = 1 ] && echo DISPLAY_REUSED
poweroff -f
GUEST
chmod +x "$root/init"
(cd "$root" && find . -print0 | cpio --null -o -H newc --quiet) > "$root.cpio"
timeout 120 qemu-system-x86_64 -machine accel=kvm:tcg -cpu max -m 768 -nodefaults -no-user-config \
    -nographic -serial stdio -monitor none -net none -no-reboot -kernel "$kernel" \
    -initrd "$root.cpio" -append 'console=ttyS0 quiet rdinit=/init panic=-1' | tee "$root.log"
grep -q '^DISPLAY_REUSED' "$root.log"
