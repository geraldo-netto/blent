//! Host filesystem adapter for the shared fixed-porch EDID encoder.
use anyhow::{Context, Result};
pub use blent_config::display::{DEFAULT_HEIGHT_MM, DEFAULT_WIDTH_MM};
use std::path::PathBuf;

#[cfg(test)]
fn make_edid_sized(
    width: u32,
    height: u32,
    refresh: u32,
    width_mm: u32,
    height_mm: u32,
    instance: u32,
) -> Result<Vec<u8>> {
    Ok(blent_config::edid::Mode {
        width,
        height,
        refresh,
        width_mm,
        height_mm,
        instance,
    }
    .encode("Blent")?
    .to_vec())
}

/// Build an EDID at the default physical size.
#[cfg(test)]
pub fn make_edid(width: u32, height: u32, refresh: u32) -> Vec<u8> {
    make_edid_sized(
        width,
        height,
        refresh,
        DEFAULT_WIDTH_MM,
        DEFAULT_HEIGHT_MM,
        0,
    )
    .unwrap()
}

/// Write (or reuse) a generated EDID for this mode and return its path.
pub fn ensure_edid_sized(
    width: u32,
    height: u32,
    refresh: u32,
    width_mm: u32,
    height_mm: u32,
    instance: u32,
) -> Result<PathBuf> {
    let dir = blent_config::platform::data_dir()?.join("edid");
    ensure_edid_in(&dir, width, height, refresh, width_mm, height_mm, instance)
}

fn matching_cache(path: &std::path::Path, expected: &[u8; 128]) -> bool {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    let Ok(mut file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
    else {
        return false;
    };
    let Ok(info) = file.metadata() else {
        return false;
    };
    if !info.is_file() || info.len() != expected.len() as u64 {
        return false;
    }
    let mut bytes = [0; 128];
    file.read_exact(&mut bytes).is_ok()
        && &bytes == expected
        && matches!(file.read(&mut [0]), Ok(0))
}

fn ensure_edid_in(
    dir: &std::path::Path,
    width: u32,
    height: u32,
    refresh: u32,
    width_mm: u32,
    height_mm: u32,
    instance: u32,
) -> Result<PathBuf> {
    let edid = blent_config::edid::Mode {
        width,
        height,
        refresh,
        width_mm,
        height_mm,
        instance,
    }
    .encode("Blent")?;
    std::fs::create_dir_all(dir).context("create EDID dir")?;
    let path = dir.join(format!(
        "auto-slot{}-{}x{}@{}-{}x{}mm.bin",
        instance, width, height, refresh, width_mm, height_mm
    ));
    if !matching_cache(&path, &edid) {
        // Only complete, matching generated contents are reusable. A previous
        // interrupted write must not poison every subsequent capture attempt.
        use std::io::Write;
        let mut temporary = tempfile::NamedTempFile::new_in(dir).context("create EDID file")?;
        temporary.write_all(&edid).context("write EDID")?;
        temporary.as_file().sync_all().context("sync EDID")?;
        temporary.persist(&path).context("replace EDID")?;
        tracing::info!(
            "Generated EDID for {}x{}@{} ({}x{}mm) at {:?}",
            width,
            height,
            refresh,
            width_mm,
            height_mm,
            path
        );
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn t585_blent_monitor_descriptor_has_fixed_width_and_checksum() {
        let edid = super::make_edid(1280, 800, 60);
        assert_eq!(&edid[95..108], b"Blent\n       ");
        assert_eq!(&edid[8..10], &[0x09, 0x8e]);
        assert_eq!(
            edid.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)),
            0
        );
    }

    use super::*;

    #[test]
    fn t321_range_minimum_tracks_supported_geometry() {
        let rust = make_edid_sized(640, 480, 25, 310, 194, 0).unwrap();
        let tool = tool_edid(640, 480, 25, 310, 194).unwrap();
        assert_eq!(
            rust[113], 25,
            "T321: Rust range advertises unsupported low refresh"
        );
        assert_eq!(
            tool[113], 25,
            "T321: CLI range advertises unsupported low refresh"
        );
        assert_eq!(rust, tool);
    }

    #[test]
    fn t321_cli_rejects_low_clock_modes() {
        for fps in [10, 24] {
            assert!(
                tool_edid(640, 480, fps, 310, 194).is_none(),
                "T321: CLI admitted low clock"
            );
        }
        assert!(tool_edid(640, 480, 25, 310, 194).is_some());
    }

    #[test]
    fn t321_rust_rejects_low_clock_modes() {
        for fps in [10, 24] {
            assert!(
                make_edid_sized(640, 480, fps, 310, 194, 0).is_err(),
                "T321: Rust admitted low clock"
            );
        }
        assert!(make_edid_sized(640, 480, 25, 310, 194, 0).is_ok());
    }

    fn assert_t320_dummy_descriptor(edid: &[u8]) {
        // EDID base-block display descriptor: zero clock/reserved bytes,
        // dummy tag 0x10, and zero reserved payload. All-zero is invalid.
        assert_eq!(edid.len(), 128);
        assert_eq!(&edid[72..75], &[0, 0, 0]);
        assert_eq!(edid[75], 0x10, "T320: unused descriptor has no dummy tag");
        assert!(edid[76..90].iter().all(|&byte| byte == 0));
        assert_eq!(
            edid.iter().map(|&byte| u32::from(byte)).sum::<u32>() % 256,
            0
        );
    }

    #[test]
    fn t320_rust_unused_descriptor_is_valid() {
        for (width, height, fps) in [(1920, 1080, 60), (2960, 1848, 90), (1024, 4095, 10)] {
            assert_t320_dummy_descriptor(&make_edid(width, height, fps));
        }
    }

    #[test]
    fn t320_cli_unused_descriptor_is_valid() {
        for (width, height, fps) in [(1920, 1080, 60), (2960, 1848, 90), (1024, 4095, 10)] {
            assert_t320_dummy_descriptor(&tool_edid(width, height, fps, 310, 194).unwrap());
        }
    }

    #[test]
    fn t246_repairs_incomplete_and_wrong_generated_edids() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let expected = make_edid_sized(1920, 1080, 60, 310, 194, 0).unwrap();
        let path = ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap();
        let wrong_mode = make_edid_sized(1280, 720, 60, 310, 194, 0).unwrap();
        for corrupt in [vec![], expected[..64].to_vec(), wrong_mode] {
            std::fs::write(&path, &corrupt).unwrap();
            assert_eq!(
                ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap(),
                path
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                expected,
                "T246: damaged generated EDID was reused"
            );
        }
        let valid_inode = std::fs::metadata(&path).unwrap().ino();
        ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().ino(),
            valid_inode,
            "valid cache should be reused"
        );
    }

    #[test]
    fn t1948_repairs_fifo_without_waiting_for_a_writer() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
        let dir = tempfile::tempdir().unwrap();
        let correct = make_edid_sized(1920, 1080, 60, 310, 194, 0).unwrap();
        let path = ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap();
        std::fs::remove_file(&path).unwrap();
        let fifo = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        // Empty keeper supplies no bytes. Close it before joining even if the
        // old blocking reader misses the prompt-repair deadline.
        let keeper = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap();
        std::thread::scope(|scope| {
            let (send, receive) = std::sync::mpsc::channel();
            let directory = dir.path();
            let writer = scope.spawn(move || {
                let result = ensure_edid_in(directory, 1920, 1080, 60, 310, 194, 0);
                send.send(result).unwrap();
            });
            let ready = receive.recv_timeout(std::time::Duration::from_secs(2));
            drop(keeper);
            writer.join().unwrap();
            assert_eq!(
                ready.expect("T1948: waiting on an empty FIFO").unwrap(),
                path
            );
        });
        assert!(!std::fs::metadata(&path).unwrap().file_type().is_fifo());
        assert_eq!(std::fs::read(&path).unwrap(), correct);
    }

    #[test]
    fn t1948_does_not_reuse_matching_prefix_or_symbolic_link() {
        let dir = tempfile::tempdir().unwrap();
        let correct = make_edid_sized(1920, 1080, 60, 310, 194, 0).unwrap();
        let path = ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(1024 * 1024).unwrap();
        drop(file);
        ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), correct);
        let untouched = dir.path().join("separate.edid");
        std::fs::rename(&path, &untouched).unwrap();
        std::os::unix::fs::symlink(&untouched, &path).unwrap();
        ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
        assert_eq!(std::fs::read(&untouched).unwrap(), correct);
    }

    #[test]
    fn t246_cache_directory_is_not_returned_as_an_edid() {
        let dir = tempfile::tempdir().unwrap();
        let path = ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(
            ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).is_err(),
            "T246: helper would be given a directory instead of an EDID"
        );
    }

    // Independent DTD decoder: Linux drm_edid.h orders width low, height
    // low, then both high nibbles at offsets 12, 13, 14.
    fn physical_size(edid: &[u8]) -> (u32, u32) {
        (
            u32::from(edid[66]) | (u32::from(edid[68] & 0xf0) << 4),
            u32::from(edid[67]) | (u32::from(edid[68] & 0x0f) << 8),
        )
    }

    #[test]
    fn t114_rust_dtd_reports_exact_physical_size() {
        for (w, h) in [(310, 194), (255, 256), (4095, 4095)] {
            assert_eq!(
                physical_size(&make_edid_sized(1920, 1080, 60, w, h, 0).unwrap()),
                (w, h)
            );
        }
    }

    #[test]
    fn t114_t1702_current_cache_repairs_wrong_physical_size() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("auto-slot0-1920x1080@60-310x194mm.bin");
        let wrong = make_edid_sized(1920, 1080, 60, 255, 256, 0).unwrap();
        std::fs::write(&current, wrong).unwrap();
        let path = ensure_edid_in(dir.path(), 1920, 1080, 60, 310, 194, 0).unwrap();
        assert_eq!(path, current, "T1702 must repair the current mode identity");
        assert_eq!(physical_size(&std::fs::read(path).unwrap()), (310, 194));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn t114_cli_dtd_reports_exact_physical_size() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("display.bin");
        assert!(std::process::Command::new(tool_binary())
            .args(["1920", "1080", "60"])
            .arg(&output)
            .output()
            .unwrap()
            .status
            .success());
        assert_eq!(physical_size(&std::fs::read(output).unwrap()), (310, 194));
    }

    fn tool_binary() -> &'static std::path::Path {
        static BINARY: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        BINARY.get_or_init(|| {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .to_owned();
            let target = root.join("target/edid-tool-tests");
            let result = std::process::Command::new("cargo")
                .args([
                    "build",
                    "--offline",
                    "--locked",
                    "-p",
                    "blent-config",
                    "--bin",
                    "blent-edid",
                    "--target-dir",
                ])
                .arg(&target)
                .current_dir(&root)
                .env_remove("RUSTFLAGS")
                .env_remove("CARGO_ENCODED_RUSTFLAGS")
                .env_remove("LLVM_PROFILE_FILE")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            target.join("debug/blent-edid")
        })
    }

    fn tool_edid(w: u32, h: u32, fps: u32, wm: u32, hm: u32) -> Option<Vec<u8>> {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("display.bin");
        let status = std::process::Command::new(tool_binary())
            .args([w.to_string(), h.to_string(), fps.to_string()])
            .arg(&output)
            .args([wm.to_string(), hm.to_string()])
            .output()
            .unwrap()
            .status;
        status.success().then(|| std::fs::read(output).unwrap())
    }

    #[test]
    fn t332_shared_mode_validation_agrees_with_runtime_and_cli_at_clock_boundary() {
        for (width, height, fps, valid) in [
            (3840, 2160, 60, true),
            (3840, 2160, 74, true),
            (3840, 2160, 75, false),
            (3840, 2160, 90, false),
            (4095, 4095, 60, false),
            (640, 480, 10, false),
            (640, 480, 25, true),
        ] {
            let config = blent_config::FileConfig {
                width,
                height,
                fps,
                ..Default::default()
            };
            let rust = make_edid_sized(width, height, fps, 310, 194, 0);
            let tool = tool_edid(width, height, fps, 310, 194);
            assert_eq!(
                config.validate().is_ok(),
                valid,
                "T332: {width}x{height}@{fps}"
            );
            assert_eq!(rust.is_ok(), valid);
            assert_eq!(tool.is_some(), valid);
            if valid {
                assert_eq!(rust.unwrap(), tool.unwrap());
            }
        }
    }

    #[test]
    fn t115_runtime_and_cli_agree_on_boundaries_color_and_ranges() {
        for (w, h, fps, wm, hm) in [
            (1920, 1080, 10, 310, 194),
            (2960, 1848, 90, 314, 195),
            (4095, 2160, 30, 4095, 4095),
            (1, 1080, 60, 255, 256),
            (1024, 4095, 90, 310, 194),
        ] {
            let rust = make_edid_sized(w, h, fps, wm, hm, 0).unwrap();
            let tool = tool_edid(w, h, fps, wm, hm).unwrap();
            assert_eq!(rust, tool, "producer mismatch at {w}x{h}@{fps}");
            assert!(u32::from(rust[113]) <= fps && u32::from(rust[114]) >= fps);
            let pclk = u32::from(u16::from_le_bytes([rust[54], rust[55]])) * 10_000;
            let horizontal = pclk as f64 / f64::from(w + 160);
            let low = u32::from(rust[115]) + if rust[112] & 4 != 0 { 255 } else { 0 };
            let high = u32::from(rust[116]) + if rust[112] & 8 != 0 { 255 } else { 0 };
            assert!(f64::from(low * 1000) <= horizontal && f64::from(high * 1000) >= horizontal);
            // sRGB xy coordinates decoded independently from packed 10-bit values.
            let expected = [0.640, 0.330, 0.300, 0.600, 0.150, 0.060, 0.3127, 0.3290];
            for (index, expected) in expected.into_iter().enumerate() {
                let low_bits = (rust[25 + index / 4] >> (6 - (index % 4) * 2)) & 3;
                let value = (u16::from(rust[27 + index]) * 4 + u16::from(low_bits)) as f64 / 1024.0;
                assert!((value - expected).abs() < 1.0 / 1024.0);
            }
        }
    }

    #[test]
    fn t115_runtime_and_cli_reject_unrepresentable_or_unsupported_values() {
        for (w, h, fps, wm, hm) in [
            (1, 1080, 10, 255, 256),
            (4096, 1080, 60, 310, 194),
            (1920, 4096, 60, 310, 194),
            (0, 1080, 60, 310, 194),
            (1920, 1080, 0, 310, 194),
            (1920, 1080, 9, 310, 194),
            (1920, 1080, 91, 310, 194),
            (4095, 4095, 90, 310, 194),
            (1920, 1080, 60, 4096, 194),
            (1920, 1080, 60, 310, 0),
        ] {
            assert!(
                tool_edid(w, h, fps, wm, hm).is_none(),
                "CLI accepted {w}x{h}@{fps}, {wm}x{hm} mm"
            );
            assert!(
                make_edid_sized(w, h, fps, wm, hm, 0).is_err(),
                "Rust accepted {w}x{h}@{fps}, {wm}x{hm} mm"
            );
        }
    }

    #[test]
    fn t115_t1702_current_cache_repairs_wrong_refresh_range() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("auto-slot0-1920x1080@10-310x194mm.bin");
        let mut wrong = make_edid_sized(1920, 1080, 10, 310, 194, 0).unwrap();
        wrong[113] = 0;
        wrong[114] = 240;
        wrong[127] = 0u8.wrapping_sub(wrong[..127].iter().fold(0u8, |sum, b| sum.wrapping_add(*b)));
        std::fs::write(&current, wrong).unwrap();
        let path = ensure_edid_in(dir.path(), 1920, 1080, 10, 310, 194, 0).unwrap();
        assert_eq!(path, current, "T1702 must repair the current mode identity");
        let actual = std::fs::read(path).unwrap();
        assert_eq!(&actual[113..115], &[10, 90]);
        assert_eq!(actual.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)), 0);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn t061_rejects_unrepresentable_edid_modes() {
        for (w, h, fps) in [
            (4096, 1080, 60),
            (1920, 4096, 60),
            (4095, 4095, 90),
            (0, 1080, 60),
        ] {
            assert!(
                make_edid_sized(w, h, fps, 310, 194, 0).is_err(),
                "{w}x{h}@{fps} must not be truncated"
            );
        }
        assert!(make_edid_sized(4095, 2160, 30, 310, 194, 0).is_ok());
    }

    #[test]
    fn edid_checksum_is_valid() {
        for (w, h) in [(2960u32, 1848u32), (2560, 1600), (1920, 1200), (2000, 1200)] {
            let edid = make_edid(w, h, 60);
            assert_eq!(edid.len(), 128);
            let sum: u32 = edid.iter().map(|&b| b as u32).sum();
            assert_eq!(sum % 256, 0, "checksum for {}x{}", w, h);
            // Decode DTD active size back
            let h_act = edid[56] as u32 | (((edid[58] >> 4) as u32) << 8);
            let v_act = edid[59] as u32 | (((edid[61] >> 4) as u32) << 8);
            assert_eq!((h_act, v_act), (w, h));
        }
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    #[test]
    fn t1496_instance_serials_are_injective_and_reject_overflow() {
        let mut serials = std::collections::BTreeSet::new();
        for instance in (0..1024).chain([u32::MAX - 1]) {
            let edid = make_edid_sized(1280, 800, 60, 310, 194, instance).unwrap();
            let serial = u32::from_le_bytes(edid[12..16].try_into().unwrap());
            assert_eq!(serial, instance + 1);
            assert!(serials.insert(serial));
            assert_eq!(
                edid.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)),
                0
            );
        }
        assert!(make_edid_sized(1280, 800, 60, 310, 194, u32::MAX).is_err());
    }
}

#[cfg(test)]
mod location_tests;
