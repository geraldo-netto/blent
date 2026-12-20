#!/bin/sh
[ "$$" = 1 ] && [ -f /blent-display-guest ] || exit 1
/bin/busybox --install -s /bin
chmod 755 / /usr/local /usr/local/libexec /usr/local/libexec/blent
export PATH=/usr/bin:/bin:/usr/sbin HOME=/home/trial DISPLAY=:0 XDG_RUNTIME_DIR=/run/trial
export XDG_SESSION_TYPE=x11 LIBGL_ALWAYS_SOFTWARE=1 USER=trial LOGNAME=trial
export LD_LIBRARY_PATH=/usr/lib/x86_64-linux-gnu
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
mkdir -p /dev/shm /dev/pts "$XDG_RUNTIME_DIR"
mount -t devpts devpts /dev/pts
chmod 700 "$XDG_RUNTIME_DIR"
chmod 1777 /tmp /tmp/.X11-unix /dev/shm
printf 'root:x:0:0:root:/root:/bin/sh\ntrial:x:1000:1000:trial:/home/trial:/bin/bash\n' > /etc/passwd
printf 'root:x:0:\nvideo:x:44:trial\ninput:x:101:trial\nrender:x:102:trial\ntty:x:5:\ntrial:x:1000:\n' > /etc/group
chown 1000:1000 "$HOME" "$XDG_RUNTIME_DIR"
ip link set lo up
printf 'messagebus:x:103:103:bus:/run/dbus:/bin/false\npolkitd:x:104:104:polkit:/run/polkit:/bin/false\n' >> /etc/passwd
printf 'messagebus:x:103:\npolkitd:x:104:\n' >> /etc/group
mkdir -p /run/dbus /run/polkit /var/lib/dbus /etc/polkit-1/rules.d /usr/share/polkit-1/rules.d
dbus-uuidgen --ensure
chmod 4755 /usr/bin/pkexec
dbus-daemon --system
/usr/lib/polkit-1/polkitd >/polkit 2>&1 &
cat > /usr/lib/udev/rules.d/99-trial.rules <<'RULES'
SUBSYSTEM=="video4linux", GROUP="video", MODE="0660"
SUBSYSTEM=="usb", ENV{DEVTYPE}=="usb_device", GROUP="video", MODE="0660"
RULES
/usr/lib/systemd/systemd-udevd --daemon
insmod /virtio_dma_buf.ko
insmod /virtio_gpu.ko
insmod /virtio_input.ko
udevadm trigger
udevadm settle
cat > /bin/trial <<'RUN'
#!/bin/sh
exec /usr/bin/setpriv --reuid=1000 --regid=1000 --init-groups "$@"
RUN
chmod +x /bin/trial
export PATH="$HOME/.local/bin:$PATH"
cd "$HOME" || poweroff -f
trial bash /bundle/scripts/install.sh --user-install "$HOME/.local/bin" || poweroff -f
printf 'Section "Device"\n Identifier "virtio"\n Driver "modesetting"\n Option "AccelMethod" "none"\nEndSection\n' >/etc/xorg.conf
/usr/lib/xorg/Xorg :0 vt1 -noreset -nolisten tcp -config /etc/xorg.conf > /server 2>&1 &
sleep 2
trial xrandr --current | grep ' connected' || poweroff -f
trial glxinfo -B | grep 'renderer string' || poweroff -f
trial blent --version || poweroff -f
trial blent doctor >/diag 2>&1
grep -m1 'initial_device_count=.*Xorg or Xwayland' /diag || poweroff -f
trial bash -c 'pkexec --disable-internal-agent /usr/local/libexec/blent/provision-webcams; test "$?" -eq 127' || poweroff -f
sh /usr/local/libexec/blent/provision-display.sh 1 >/guard 2>&1 && poweroff -f
grep 'Xorg or Xwayland.*initial_device_count=1' /guard || poweroff -f
[ ! -d /sys/module/evdi ] && [ ! -d /sys/module/v4l2loopback ] || poweroff -f
echo ZERO_CAPACITY
trial adb devices
trial blent-gui > /gui 2>&1 &
sleep 3
trial xwininfo -root -tree | grep '"Blent"' || poweroff -f
cat /sys/class/input/event*/device/name >/tmp/input.before
# Only this guest's fixed, argument-free operation is approved after the denial test.
cat >/etc/polkit-1/rules.d/10-camera.rules <<'RULE'
polkit.addRule(function(action, subject) {
    if (subject.user == "trial" && action.id == "org.freedesktop.policykit.exec" &&
        action.lookup("program") == "/usr/local/libexec/blent/provision-webcams")
        return polkit.Result.YES;
});
RULE
sleep 1
trial bash -c 'pkexec --disable-internal-agent /usr/local/libexec/blent/provision-webcams && exec 6<>/dev/video0 7<>/dev/video1 && flock -xn 6 && flock -xn 7' || poweroff -f
rmmod v4l2loopback || poweroff -f
cat /sys/class/input/event*/device/name | cmp - /tmp/input.before || poweroff -f
[ ! -d /sys/module/evdi ] || poweroff -f
echo GUEST_READY
[ "${blent_console:-0}" = 1 ] || poweroff -f
exec setsid -c /bin/bash --noprofile --norc -i
