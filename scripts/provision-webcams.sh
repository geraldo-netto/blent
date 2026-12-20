#!/bin/sh
# T2747. Install root-owned in /usr/local/libexec/blent. No caller-supplied
# paths, labels, module options, capacity or deletion operations.
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH
set -eu

find_webcam() {
    node=
    for entry in "$video_root"/video[0-9]*; do
        [ -d "$entry" ] || continue
        name=$(cat "$entry/name") || return 1
        if [ "$name" = "$1" ]; then
            node=/dev/${entry##*/}
            return 0
        fi
    done
}

ensure_webcam() {
    find_webcam "$1" || return 1
    [ -z "$node" ] || return 0
    v4l2loopback-ctl add -x 1 -n "$1" || return 1
    find_webcam "$1" && [ -n "$node" ]
}

webcam_capacity() {
    flock -x 9 || return 1
    ensure_webcam 'Blent Front' || return 1
    front=$node
    ensure_webcam 'Blent Rear' || return 1
    # T2824. Device creation precedes udev's group and ACL assignment.
    # Hold the creation lock until both specific nodes have been initialized.
    if command -v udevadm >/dev/null 2>&1; then
        udevadm wait --timeout=5 --initialized=yes "$front" "$node"
    fi
}

[ "$#" -eq 0 ] || exit 2
video_root=/sys/class/video4linux
[ -d /sys/module/v4l2loopback ] || modprobe v4l2loopback devices=0
webcam_capacity 9</sys/module/v4l2loopback
