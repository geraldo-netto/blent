#!/bin/sh
# Disposable QEMU init only. Never invoke EVDI changes on the build host.
[ "$$" = 1 ] && [ -f /blent-display-guest ] || exit 1
/bin/busybox --install -s /bin
: "${seat_trial:?missing guest server selection}"
export PATH=/bin:/usr/bin:/usr/sbin HOME=/root DISPLAY=:0 XDG_RUNTIME_DIR=/run/wayland
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
mkdir -p /dev/shm /dev/pts "$XDG_RUNTIME_DIR"
mount -t devpts devpts /dev/pts
chmod 700 "$XDG_RUNTIME_DIR"
chmod 1777 /tmp /tmp/.X11-unix
export LD_LIBRARY_PATH=/usr/lib/x86_64-linux-gnu:/usr/lib/x86_64-linux-gnu/weston
/usr/lib/systemd/systemd-udevd --daemon
insmod /virtio_dma_buf.ko
insmod /virtio_gpu.ko
insmod /virtio_input.ko
udevadm trigger
udevadm settle
ls /sys/class/drm /dev/input
[ ! -d /sys/module/evdi ] || poweroff -f
sh /usr/local/libexec/blent/provision-display.sh 1 || poweroff -f
udevadm settle

start_server() {
    if [ "$seat_trial" = xorg ]; then
        printf 'Section "Device"\n Identifier "virtio"\n Driver "modesetting"\n Option "AccelMethod" "none"\nEndSection\n' >/etc/xorg.conf
        /usr/lib/xorg/Xorg :0 vt1 -noreset -nolisten tcp -config /etc/xorg.conf -extension GLX >/server 2>&1 &
    else
        seatd >/seat 2>&1 &
        sleep 1
        export LIBSEAT_BACKEND=seatd WAYLAND_DISPLAY=wayland-0
        printf '[output]\nname=DVI-I-1\napp-ids=simple-touch\n' >/etc/weston.ini
        weston --config=/etc/weston.ini --additional-devices=card1 --socket=wayland-0 --backend=drm --renderer=pixman --shell=kiosk-shell.so --idle-time=0 >/server 2>&1 &
        sleep 3
        [ "$seat_trial" != reconnect ] || return 0
        Xwayland :0 -nolisten tcp -noreset -shm >/xwayland 2>&1 &
    fi
    sleep 4
}

snapshot() {
    xrandr --current | grep ' connected' > "$1.outputs" || return 1
    xinput list --short > "$1.inputs" || return 1
    xinput list-props "$pointer" | grep "Coordinate Transformation Matrix" >> "$1.inputs" || return 1
    cat "$1.outputs" "$1.inputs"
    if [ "$seat_trial" = weston ]; then
        wayland-info | grep -E 'wl_output|wl_seat|logical_|capabilities:|current,' > "$1.native" || return 1
        cat "$1.native"
    fi
}

start_touch() {
    [ "$seat_trial" = weston ] || return 0
    echo 'SUBSYSTEM=="input", ATTRS{name}=="Blent Seat Trial", ENV{WL_OUTPUT}="DVI-I-1"' > /usr/lib/udev/rules.d/99-touch.rules
    udevadm control --reload || return 1
    /touch-trial &
    sleep 1
    WAYLAND_DEBUG=client weston-simple-touch >/touch-events 2>&1 &
    sleep 2
    taps=0
}

check_touch() {
    [ "$seat_trial" = weston ] || return 0
    grep -q 'logical_width: 1280, logical_height: 720' "$1.native" || return 1
    grep -q 'logical_width: 1280, logical_height: 800' "$1.native" || return 1
    grep -q 'associating input device .* with output DVI-I-1 (DVI-I-1 by udev)' /server || return 1
    count=$(grep -c 'wl_touch.*down(.* 639[.].*, 359[.]' /touch-events)
    [ "$count" -gt "$taps" ] || return 1
    taps=$count
    echo "DELIVERED_TAPS $taps"
}

baseline() {
    touch /hold
    /probe &
    holder=$!
    sleep 2
    [ "$(cat /sys/class/drm/card1-*/status)" = connected ] || return 1
    mv /hold /second
    pointer="Virtual core XTEST pointer"
    if [ "$seat_trial" = xorg ]; then
        xrandr --listproviders
        # virtio-vga with software modesetting has no PRIME Source Output.
        # Retain a non-identity input map on the guest's primary screen.
        pointer="QEMU Virtio Tablet"
        xinput set-prop "$pointer" "Coordinate Transformation Matrix" 0.5 0 0.5 0 1 0 0 0 1 || return 1
    fi
    start_touch || return 1
    sleep 1
    snapshot before && check_touch before
}

check_guard() {
    touch /check-guard
    /probe >/native 2>&1 || return 1
    cat /native
    grep -q 'refusing DRM hot-add' /native || return 1
    mv /check-guard /checked
    sh /usr/local/libexec/blent/provision-display.sh 2 >/guard 2>&1 && return 1
    cat /guard
    grep -q 'Xorg or Xwayland.*initial_device_count=2' /guard || return 1
    [ "$(cat /sys/devices/evdi/count)" = 1 ] || return 1
    echo GUARD_HELD
}

grow_guest() {
    check_guard || return 1
    # Deliberately test the kernel operation outside the protected production
    # helper on the synthetic guest adapter only.
    echo 1 > /sys/devices/evdi/add || return 1
    udevadm settle
    [ "$(cat /sys/devices/evdi/count)" = 2 ]
}

compare_seat() {
    snapshot after || return 1
    cmp before.outputs after.outputs && cmp before.inputs after.inputs || return 1
    if [ "$seat_trial" = weston ]; then cmp before.native after.native && check_touch after || return 1; fi
}

exercise() {
    baseline || return 1
    grow_guest || return 1
    sleep 1
    compare_seat || return 1
    /probe || return 1
    [ "$(cat /sys/class/drm/card1-*/status)" = connected ] || return 1
    sleep 2
    compare_seat || return 1
    touch /release
    wait "$holder" || return 1
    echo SEAT_STABLE
}
geometry() {
    wayland-info > /geometry || return 1
    grep 'logical_width:' /geometry
    grep -q 'logical_width: 1280, logical_height: 800' /geometry || return 1
    [ "$(grep -c 'logical_width: 1280, logical_height: 720' /geometry)" = "$1" ] || return 1
    [ "$(cat /sys/devices/evdi/count)" = 1 ]
}

reconnect() {
    touch /hold
    geometry 0 || return 1
    for cycle in 1 2 3; do
        sh /usr/local/libexec/blent/provision-display.sh 1 || return 1
        /probe &
        holder=$!
        sleep 2
        geometry 1 || return 1
        touch /release
        wait "$holder" || return 1
        mv /release /released
        sleep 2
        geometry 0 || return 1
        echo "RECONNECTED $cycle"
    done
    echo SEAT_STABLE
}

start_server
if [ "$seat_trial" = reconnect ]; then reconnect; else exercise; fi || tail -35 /server /seat /xwayland /var/log/Xorg.0.log
poweroff -f
