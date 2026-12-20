#!/bin/sh
# T2747. Install root-owned in /usr/local/libexec/blent. No caller-supplied
# paths, labels, module options, capacity or deletion operations.
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH
set -eu

ensure_webcam() {
    for entry in "$video_root"/video[0-9]*; do
        [ -d "$entry" ] || continue
        name=$(cat "$entry/name") || return 1
        if [ "$name" = "$1" ]; then return 0; fi
    done
    v4l2loopback-ctl add -x 1 -n "$1"
}

webcam_capacity() {
    flock -x 9 || return 1
    ensure_webcam 'Blent Front' || return 1
    ensure_webcam 'Blent Rear'
}

[ "$#" -eq 0 ] || exit 2
video_root=/sys/class/video4linux
[ -d /sys/module/v4l2loopback ] || modprobe v4l2loopback devices=0
webcam_capacity 9</sys/module/v4l2loopback
