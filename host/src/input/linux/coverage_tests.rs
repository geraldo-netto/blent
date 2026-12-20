//! T497: real constructor/retirement paths with a fail-closed private uinput shim.
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const TEST: &str =
    "input::linux::coverage_tests::t497_uinput_construction_errors_and_owned_retirement";

fn isolated() {
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let root = directory.path();
    let library = root.join("uinput-mock.so");
    let compiler = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-Wall", "-Wextra", "-Werror"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/uinput_mock.c"))
        .arg("-o")
        .arg(&library)
        .output()
        .unwrap();
    assert!(
        compiler.status.success(),
        "{}",
        String::from_utf8_lossy(&compiler.stderr)
    );
    for failure in [
        0,
        UI_SET_EVBIT,
        UI_ABS_SETUP,
        UI_DEV_SETUP,
        UI_DEV_CREATE,
        u64::MAX,
    ] {
        let device = root.join(format!("device-{failure}"));
        if failure != u64::MAX {
            std::fs::write(&device, "").unwrap();
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("LD_PRELOAD", &library)
            .env("BLENT_T497_UINPUT_FILE", &device)
            .env(
                "BLENT_T497_UINPUT_LOG",
                root.join(format!("ioctl-{failure}")),
            )
            .env("BLENT_T497_UINPUT_FAIL", failure.to_string())
            .env("PATH", root)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_RUNTIME_DIR", root)
            .env("XDG_CURRENT_DESKTOP", "test")
            .env("XDG_SESSION_TYPE", "x11")
            .env("DISPLAY", "invalid")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "failure {failure}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn assert_intercepted() {
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"blent_test_uinput_active".as_ptr()) };
    assert!(
        !symbol.is_null(),
        "T497 refuses device constructors without the syscall shim"
    );
    let probe: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(symbol) };
    assert_eq!(unsafe { probe() }, 497);
}

fn construction_contract() {
    let names = DeviceIdentity::for_instance(127).unwrap();
    for flags in 0..8 {
        let cfg = InputConfig {
            devices: blent_config::InputDevices {
                touch: flags & 1 != 0,
                pen: flags & 2 != 0,
                pointer: flags & 4 != 0,
            },
            ..Default::default()
        };
        let devices = InjectDevices::create(&cfg, &names);
        assert_eq!(devices.touch.is_some(), cfg.devices.touch);
        assert_eq!(devices.pen.is_some(), cfg.devices.pen);
        assert_eq!(
            devices.pointer.is_some(),
            cfg.devices.pen && cfg.devices.pointer
        );
    }
    let long_name = "x".repeat(160);
    drop(UInputDevice::create(&POINTER, &long_name, u16::MAX).unwrap());
    let log = std::fs::read_to_string(std::env::var_os("BLENT_T497_UINPUT_LOG").unwrap()).unwrap();
    assert!(log.contains("axis 0 0 65535 211"));
    assert!(log.contains("axis 47 0 9 0"));
    assert!(log.contains("axis 26 -1571 1571 1000"));
    assert!(log.contains("device 6 17747 65535 1 79"));
    assert_eq!(
        log.matches(&format!("request {UI_DEV_CREATE}\n")).count(),
        log.matches(&format!("request {UI_DEV_DESTROY}\n")).count()
    );
}

fn native_creations() -> usize {
    std::fs::read_to_string(std::env::var_os("BLENT_T497_UINPUT_LOG").unwrap())
        .unwrap()
        .matches("request 21761\n")
        .count()
}

async fn owner_contract() {
    let devices = Arc::new(std::sync::Mutex::new(InjectDevices::empty()));
    let mut owner = DeviceOwner {
        desktop: blent_config::desktop::Desktop::current(),
        devices: devices.clone(),
        touch_registered: false,
        lifetime: lifetime::Lifetime::new().unwrap(),
        payload: None,
        mapping_identity: None,
    };
    let original = owner.lifetime.completion();
    let cfg = InputConfig {
        devices: blent_config::InputDevices {
            touch: true,
            pen: true,
            pointer: true,
        },
        ..Default::default()
    };
    assert_eq!(
        owner
            .create_devices(&cfg, &DeviceIdentity::for_instance(0).unwrap())
            .await,
        3
    );
    assert_eq!(TOUCH_DEVICES.load(Ordering::SeqCst), 1);
    // T1439: an active payload cannot admit another native construction.
    let before = native_creations();
    assert_eq!(
        owner
            .create_devices(&cfg, &DeviceIdentity::for_instance(0).unwrap())
            .await,
        0
    );
    assert_eq!(native_creations(), before);
    assert_eq!(devices.lock().unwrap().count(), 3);
    for (pen_only, card) in [(false, None), (true, Some(17))] {
        devices
            .lock()
            .unwrap()
            .inject_touch(100, 200, 300, 0, 0)
            .unwrap();
        assert_eq!(owner.release_for_remap(pen_only, card), 3);
        assert_eq!(devices.lock().unwrap().active_slots, 0);
    }
    owner.remove_devices().await;
    assert_eq!(TOUCH_DEVICES.load(Ordering::SeqCst), 0);
    assert_eq!(owner.release_for_remap(false, None), 0);
    owner
        .create_devices(&cfg, &DeviceIdentity::for_instance(0).unwrap())
        .await;
    drop(owner);
    assert_eq!(devices.lock().unwrap().count(), 0);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !original.is_complete() {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(TOUCH_DEVICES.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn t497_uinput_construction_errors_and_owned_retirement() {
    let Ok(failure) = std::env::var("BLENT_T497_UINPUT_FAIL") else {
        isolated();
        return;
    };
    assert_intercepted();
    crate::test_logging::enable();
    if failure != "0" {
        let error = match UInputDevice::create(&POINTER, "fixture", 3) {
            Ok(_) => panic!("T497 constructor ignored the injected syscall failure"),
            Err(error) => error,
        };
        assert!(!error.to_string().is_empty());
        assert!(create_device(true, "failed", || UInputDevice::create(
            &POINTER, "fixture", 3
        ))
        .is_none());
        return;
    }
    construction_contract();
    owner_contract().await;
    t2810_follow_session().await;
    diagnostic_contract();
    for fd in [-1, i32::MIN, i32::MAX] {
        assert!(unsafe { UInputDevice::ioctl_val(fd, UI_SET_EVBIT, 0) }.is_err());
        assert!(unsafe { UInputDevice::dev_setup_and_create(fd, "", 0) }.is_err());
    }
}

fn diagnostic_contract() {
    let contact = AbsoluteContact::from_normalized(0.5, 0.25, 0.5);
    for action in 0..=u8::MAX {
        log_missing_pen(&contact, (0.0, 0.0), false, action);
        note_pen_action(action);
    }
    let log = crate::test_logging::text();
    assert!(log.contains("Mode is now second screen"));
    assert!(log.contains("Mode is now pen-only"));
    assert!(log.contains("Pen DOWN"));
    assert!(log.contains("Pen UP"));
}

#[test]
fn t1430_device_identity_range_is_checked_and_every_admitted_identity_is_distinct() {
    let mut names = std::collections::HashSet::new();
    let mut products = std::collections::HashSet::new();
    for instance in 0..=4095 {
        let identity = DeviceIdentity::for_instance(instance).unwrap();
        assert!(names.insert(identity.touch));
        assert!(names.insert(identity.pen));
        assert!(names.insert(identity.pointer));
        assert!(products.insert(identity.product_touch));
        assert!(products.insert(identity.product_pen));
        assert!(products.insert(identity.product_pointer));
        assert_eq!(identity.product_touch as u32, instance * 16 + 1);
        assert_eq!(identity.product_pen as u32, instance * 16 + 2);
        assert_eq!(identity.product_pointer as u32, instance * 16 + 3);
    }
    for invalid in [4096, 65535, 65536, u32::MAX] {
        assert_eq!(
            DeviceIdentity::for_instance(invalid).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
    let mut value = 1430u32;
    for _ in 0..256 {
        value = value.wrapping_mul(1664525).wrapping_add(1013904223);
        assert!(DeviceIdentity::for_instance(value | (1 << 16)).is_err());
    }
}

#[tokio::test]
async fn t2810_late_randr_change_wakes_settled_mapping() {
    if std::env::var_os("BLENT_T2810_PRIVATE").is_none() {
        let result = std::process::Command::new("xvfb-run")
            .arg("-a")
            .arg(std::env::current_exe().unwrap())
            .arg("t2810_late_randr")
            .arg("--nocapture")
            .env("XDG_SESSION_TYPE", "x11")
            .env("BLENT_T2810_PRIVATE", "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    Layout::subscribe().unwrap().check_disconnect().await;
    let (_tablet, mut tablet) = watch::channel(true);
    let (_mode, mut mode) = watch::channel(false);
    let (_card, mut card) = watch::channel(Some(1));
    let (mapped, done) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        wait_for_mapping_change(
            &mut tablet,
            &mut mode,
            &mut card,
            &mut Layout::open(
                blent_config::desktop::Desktop::CinnamonX11,
                lifetime::Lifetime::new().unwrap(),
            )
            .await,
            async move {
                mapped.send(()).unwrap();
            },
        )
        .await
    });
    done.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!task.is_finished());
    let initial = std::process::Command::new("xrandr")
        .arg("--current")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&initial.stdout).contains("screen connected 1280x1024"));
    assert!(std::process::Command::new("xrandr")
        .args(["--output", "screen", "--primary"])
        .status()
        .unwrap()
        .success());
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .expect("late layout change ignored")
            .unwrap()
    );
}

// Runs only under the T497 uinput shim with no external mapping tools.
async fn t2810_follow_session() {
    let (attached, tablet) = watch::channel(true);
    let (mode_tx, mode) = watch::channel(false);
    let (_card_tx, card) = watch::channel(Some(1));
    let devices = Arc::new(std::sync::Mutex::new(InjectDevices::empty()));
    let task = tokio::spawn(follow_input_devices(
        tablet,
        mode,
        card,
        devices.clone(),
        lifetime::Lifetime::new().unwrap(),
        DeviceIdentity::for_instance(7).unwrap(),
        InputConfig {
            devices: blent_config::InputDevices {
                touch: false,
                pen: true,
                pointer: false,
            },
            ..Default::default()
        },
    ));
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while devices.lock().unwrap().count() == 0 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        mode_tx.send(true).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        attached.send(false).unwrap();
        while devices.lock().unwrap().count() != 0 {
            tokio::task::yield_now().await;
        }
        drop(attached);
        task.await.unwrap();
    })
    .await
    .unwrap();
}
