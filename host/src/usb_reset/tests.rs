//! T2499: the Linux adapter resolves one USB device by serial and resets only it.
use super::*;

fn device(sysfs: &Path, name: &str, files: &[(&str, &str)]) {
    let dir = sysfs.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
}

fn tablet(sysfs: &Path, name: &str, serial: &str, bus: &str, dev: &str) {
    device(
        sysfs,
        name,
        &[("serial", serial), ("busnum", bus), ("devnum", dev)],
    );
}

#[test]
fn t2499_resolves_the_unique_device_node_for_a_serial() {
    let root = tempfile::tempdir().unwrap();
    let sysfs = root.path().join("sys");
    tablet(&sysfs, "usb3", "0000:0b:00.3\n", "3\n", "1\n");
    tablet(&sysfs, "3-2.4.2", "8002RH1010011900\n", "3\n", "7\n");
    tablet(&sysfs, "3-2.4.1", "8002RH10100119\n", "3\n", "6\n");
    device(&sysfs, "3-2.4.2:1.0", &[("bInterfaceClass", "ff\n")]);
    std::fs::write(sysfs.join("not-a-directory"), "").unwrap();
    assert_eq!(
        device_node(&sysfs, Path::new("/dev/bus/usb"), "8002RH1010011900").unwrap(),
        Path::new("/dev/bus/usb/003/007")
    );
    tablet(&sysfs, "1-1", "WIDE\n", "127\n", "127\n");
    assert_eq!(
        device_node(&sysfs, Path::new("/d"), "WIDE").unwrap(),
        Path::new("/d/127/127")
    );
}

#[test]
fn t2499_missing_ambiguous_and_malformed_devices_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let sysfs = root.path().join("sys");
    let dev = Path::new("/dev/bus/usb");
    assert!(device_node(&sysfs, dev, "USB").is_err(), "no sysfs");
    tablet(&sysfs, "1-1", "USB\n", "1\n", "2\n");
    assert!(device_node(&sysfs, dev, "OTHER").is_err(), "absent");
    assert!(device_node(&sysfs, dev, "US").is_err(), "prefix only");
    assert!(
        device_node(&sysfs, dev, "USB\n").is_err(),
        "serial with newline"
    );
    tablet(&sysfs, "2-1", "USB\n", "2\n", "3\n");
    assert!(device_node(&sysfs, dev, "USB").is_err(), "ambiguous");
    for (bus, number) in [
        ("", "1"),
        ("x", "1"),
        ("-1", "1"),
        ("0", "1"),
        ("1", "0"),
        ("1", "1000"),
        ("65536", "1"),
        ("1", "4294967296"),
    ] {
        let sysfs = root.path().join(format!("bad-{bus}-{number}"));
        tablet(&sysfs, "1-1", "USB\n", bus, number);
        assert!(device_node(&sysfs, dev, "USB").is_err(), "{bus}/{number}");
    }
    let sysfs = root.path().join("no-numbers");
    device(&sysfs, "1-1", &[("serial", "USB\n")]);
    assert!(device_node(&sysfs, dev, "USB").is_err(), "missing numbers");
}

#[test]
fn t2499_reset_reports_open_and_ioctl_failures() {
    let root = tempfile::tempdir().unwrap();
    let missing = reset_node(&root.path().join("absent")).unwrap_err();
    assert!(format!("{missing:#}").contains("Cannot open"));
    let file = root.path().join("not-a-usb-device");
    std::fs::write(&file, "").unwrap();
    let ioctl = reset_node(&file).unwrap_err();
    assert!(format!("{ioctl:#}").contains("USB reset of"));
    assert!(reset_in(&root.path().join("sys"), root.path(), "USB").is_err());
}

#[test]
fn t2499_unknown_serial_never_resets_a_real_device() {
    let error = reset("T2499-NO-SUCH-SERIAL").unwrap_err();
    assert!(
        format!("{error:#}").contains("T2499-NO-SUCH-SERIAL")
            || format!("{error:#}").contains("unavailable")
    );
}
