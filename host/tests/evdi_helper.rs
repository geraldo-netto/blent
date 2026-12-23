#![cfg(target_os = "linux")]
//! Hardware-independent regressions for the C capture helper.
//! Run by the normal `cargo test` suite; only a C compiler is required.

use blent_config::commands::SyncCommandExt;
use std::{
    path::PathBuf,
    process::{Command, Output},
    time::Duration,
};

// Each fixture owns a unique directory until its compiler and native child
// have returned. A case label identifies behavior, never filesystem ownership.
struct Harness(tempfile::TempDir);

// T2506: each finite native fixture must either return or fail by name.
const CASE_DEADLINE: Duration = Duration::from_secs(30);

#[test]
fn t2736_release_latency_translation_unit_compiles_with_strict_bounds() {
    let output = tempfile::tempdir().unwrap();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evdi/capture_stats.c");
    let build = Command::new("cc")
        .args(["-std=c11", "-O3", "-Wall", "-Wextra", "-Werror", "-c"])
        .arg(source)
        .arg("-o")
        .arg(output.path().join("capture_stats.o"))
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "T2736 strict latency build: {}",
        String::from_utf8_lossy(&build.stderr)
    );
}

#[test]
fn t2025_static_capture_avoids_premature_grabs_and_duplicate_requests() {
    Harness::build("T1607").run("T2025");
}

#[test]
fn t1688_regular_grabs_suppress_redundant_fallbacks() {
    Harness::build("T1688").run("T1688");
}

#[test]
fn t1607_empty_reads_back_off_to_one_per_second() {
    Harness::build("T1607").run("T1607");
}

#[test]
fn t1284_shutdown_retires_registered_storage() {
    Harness::build("T1284").run("T1284");
}

#[test]
fn t1186_trace_preserves_request_ack_and_native_progress_order() {
    let harness = Harness::build("T1021");
    let output = harness.output("T1186-trace");
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    for expected in [
        "capture-activity request sequence=1 active=1",
        "capture-activity ack sequence=1 active=1",
        "capture-activity request sequence=2 active=0",
        "capture-activity ack sequence=2 active=0",
    ] {
        assert_eq!(log.matches(expected).count(), 1, "T1186: {expected}\n{log}");
    }
    let request = log.find("capture-activity request sequence=2").unwrap();
    let begin = log.find("display-progress begin sequence=2").unwrap();
    let native = log.find("T1186_NATIVE_RETURN").unwrap();
    let end = log
        .find("display-progress end sequence=2 elapsed_us=5000")
        .unwrap();
    let released = log.find("T1186_WRITER_RELEASE").unwrap();
    let ack = log.find("capture-activity ack sequence=2").unwrap();
    assert!(request < begin && begin < native && native < end);
    assert!(end < released && released < ack);
    assert_eq!(log.matches("display-progress begin").count(), 3, "{log}");
    assert_eq!(log.matches("display-progress end").count(), 3, "{log}");
    assert!(log.contains("display-progress begin sequence=4"), "{log}");
}

#[test]
fn t1186_paused_native_admission_and_pacing_boundaries() {
    Harness::build("T1021").run("T1186-admission");
}

#[test]
#[should_panic(expected = "helper regression 5: command timed out")]
fn t2506_stalled_helper_fails_by_case_name() {
    let harness = Harness(tempfile::tempdir().unwrap());
    // T2780: multicall coreutils rejects a different executable basename.
    use std::os::unix::fs::PermissionsExt;
    let helper = harness.0.path().join("helper-test");
    std::fs::write(&helper, "#!/bin/sh\nexec /bin/sleep \"$@\"\n").unwrap();
    std::fs::set_permissions(helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    harness.run_with_deadline("5", Duration::from_millis(100));
}

#[test]
fn t1185_paused_monitor_completes_native_flips_without_media_work() {
    Harness::build("T1021").run("T1185-progress");
}

#[test]
fn t1185_resume_normalizes_the_latest_native_snapshot() {
    Harness::build("T1021").run("T1185-resume");
}

#[test]
fn t1025_resume_snapshot_satisfies_fallback_deadline() {
    Harness::build("T1021").run("T1025");
}

#[test]
fn t1021_pause_retains_monitor_and_waits_for_original_writer() {
    let harness = Harness::build("T1021");
    for case in [
        "T1021-wire",
        "T1021-control",
        "T1021-pause",
        "T1021-modeset",
        "T1021-raw",
        "T1021-boundaries",
        "T1021-rights",
    ] {
        harness.run(case);
    }
}

#[test]
fn t789_owned_cursor_retains_native_pixels() {
    Harness::build("T753").run("T789");
}

#[test]
fn t775_timeout_guidance_uses_guarded_setup() {
    let harness = Harness::build("T775");
    let output = harness.output("T497-main");
    assert!(output.status.success());
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("scripts/setup-evdi.sh"));
    assert!(!text.contains("sudo tee"));
    assert!(!text.contains("echo 1"));
    assert!(text.contains("Keep the live module loaded"));
}

#[test]
fn t1610_helper_numeric_options_reject_out_of_range_without_clamping() {
    Harness::build("T1610").run("T1610-numeric");
}

#[test]
fn t1610_helper_descriptor_options_reserve_standard_streams() {
    Harness::build("T1610").run("T1610-descriptors");
}

#[test]
fn t2925_helper_numbers_are_plain_decimal_digits() {
    Harness::build("T2925").run("T2925-grammar");
}

#[test]
fn t2925_helper_rejects_repeated_options() {
    Harness::build("T2925").run("T2925-repeated");
}

#[test]
fn t1610_helper_usage_matches_shared_product_limits() {
    let harness = Harness::build("T1610");
    let output = harness.output("T1610-usage");
    assert!(output.status.success());
    let text = String::from_utf8(output.stderr).unwrap();
    for option in ["--card", "--preferred-card", "--idle-control-file"] {
        assert!(
            text.contains(option),
            "T1610 usage omitted {option}: {text}"
        );
    }
    assert!(text.contains(&format!(
        "[--fps <{}-{}>]",
        blent_config::MIN_FPS,
        blent_config::MAX_FPS
    )));
    assert!(text.contains(&format!(
        "[--conversion-threads <0-{}>]",
        blent_config::MAX_CONVERSION_THREADS
    )));
}

#[test]
fn t762_helper_rejects_malformed_arguments_before_device_access() {
    Harness::build("T762").run("T762");
}

#[test]
fn t760_failed_mode_retains_geometry_and_ignores_queued_callbacks() {
    Harness::build("T760").run("T760");
}

#[test]
fn t580_no_fifo_reader_skips_conversion_but_keeps_evdi_acknowledgement() {
    let harness = Harness::build("T580");
    for case in [
        "T580",
        "T580-reconnect",
        "T580-generation",
        "T580-unavailable",
        "T580-early",
        "T580-transitions",
    ] {
        harness.run(case);
    }
}

#[test]
fn t580_fifo_reader_transitions_are_race_free() {
    Harness::build("T580-tsan").run("T580-tsan");
}

#[test]
fn t570_shared_slots_retain_damage_and_skip_idle_conversion() {
    let harness = Harness::build("T570");
    harness.run("T570");
    harness.run("T570-history");
}

#[test]
fn t492_sparse_capture_lease_preserves_fresh_frame_wakeup() {
    Harness::build("T492").run("T492");
}

#[test]
fn t1122_native_fixture_owners_do_not_share_or_delete_each_others_binary() {
    let first = Harness::build("T492");
    let second = Harness::build("T492");
    let first_path: &std::path::Path = first.0.as_ref();
    let second_path: &std::path::Path = second.0.as_ref();
    assert_ne!(
        first_path, second_path,
        "T1122: distinct fixture owners share one directory"
    );
    drop(second);
    first.run("T492");
}

#[test]
fn t1119_one_second_request_preserves_expiry_and_removal() {
    Harness::build("T1119-value").run("T1119-value");
}

#[test]
fn t1121_native_idle_record_rejects_hidden_bytes_and_truncation() {
    Harness::build("T492").run("T1121");
}

#[test]
fn t2921_idle_record_requires_single_spaces_and_one_final_newline() {
    Harness::build("T492").run("T2921");
}

#[test]
fn t1120_original_writer_rejects_preexisting_advice_and_accepts_new_publication() {
    let harness = Harness::build("T492");
    for case in [
        "T1120-stale",
        "T1120-current",
        "T1120-lifetime",
        "T1120-boundaries",
        "T1120-exhaustion",
        "T1120-unsafe",
    ] {
        let output = harness.output(case);
        assert!(
            output.status.success(),
            "T1120 {case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if case == "T1120-unsafe" {
            assert!(String::from_utf8_lossy(&output.stderr)
                .contains("Idle admission unavailable; using compatible cadence"));
        }
    }
}

#[test]
fn t1119_sparse_writer_rechecks_advice_within_compatible_cadence() {
    let harness = Harness::build("T1119-wait");
    for case in ["T1119-wait", "T1119-second"] {
        harness.run(case);
    }
}

impl Harness {
    fn build(case: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("blent-evdi-test-{}-{case}-", std::process::id()))
            .tempdir()
            .unwrap();
        let harness = Self(dir);
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/evdi_helper_test.c");
        let mut compiler = Command::new("cc");
        if matches!(case, "T083" | "T580-tsan") {
            compiler.args(["-fsanitize=thread", "-fno-pie", "-no-pie"]);
        } else if matches!(case, "T254" | "T750-period") {
            compiler.args(["-fsanitize=undefined", "-fno-sanitize-recover=undefined"]);
        } else if matches!(
            case,
            "T1021"
                | "T1607"
                | "T1688"
                | "T1689"
                | "T1692"
                | "T752"
                | "T753"
                | "T760"
                | "T762"
                | "T767"
                | "T780"
                | "T779"
                | "T778"
                | "T783"
                | "T2944"
                | "T2945"
                | "T750-async"
                | "T750-snapshot"
                | "T082"
                | "T274"
                | "T340"
                | "T497"
                | "T2451"
                | "T554"
                | "T492"
                | "T1119-value"
                | "T1119-wait"
                | "T570"
                | "T580"
        ) {
            compiler.args(["-fsanitize=address,undefined", "-fno-pie", "-no-pie"]);
        }
        let output = compiler
            .args([
                "-std=c11",
                "-O1",
                "-g",
                "-ffunction-sections",
                "-fdata-sections",
                "-Wl,--gc-sections",
                "-pthread",
            ])
            .arg(source)
            .arg("-o")
            .arg(harness.0.path().join("helper-test"))
            .output()
            .expect("the EVDI regression suite requires a C compiler (cc)");
        assert!(
            output.status.success(),
            "compile helper regression {case}: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        harness
    }

    fn output(&self, case: &str) -> Output {
        self.run_with_deadline(case, CASE_DEADLINE)
    }

    fn run_with_deadline(&self, case: &str, deadline: Duration) -> Output {
        let binary = self.0.path().join("helper-test");
        let tsan = matches!(case, "T083" | "T580-tsan");
        if tsan {
            // New kernels can place libraries inside GCC TSan's fixed shadow
            // range. Disable ASLR for this child only when permitted.
            let isolated = Command::new("setarch")
                .arg(std::env::consts::ARCH)
                .arg("-R")
                .arg(&binary)
                .arg(case)
                .env("TSAN_OPTIONS", "halt_on_error=1")
                .output_timeout(deadline);
            match isolated {
                Ok(output)
                    if !String::from_utf8_lossy(&output.stderr)
                        .contains("Operation not permitted") =>
                {
                    return output
                }
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    panic!("helper regression {case}: {error}")
                }
                _ => {}
            }
        }
        let mut command = Command::new(&binary);
        command.arg(case);
        if tsan {
            command.env("TSAN_OPTIONS", "halt_on_error=1");
        }
        if case.starts_with("T1120-") {
            command.env("BLENT_T1120_ROOT", self.0.path());
        }
        command
            .output_timeout(deadline)
            .unwrap_or_else(|error| panic!("helper regression {case}: {error}"))
    }

    fn run(&self, case: &str) -> String {
        let output = self.output(case);
        assert!(
            output.status.success(),
            "helper regression {case}: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

#[test]
fn t554_capture_converts_only_chroma_blocks_intersecting_damage() {
    let harness = Harness::build("T554");
    harness.run("T554");
    harness.run("T2725");
}

#[test]
fn t474_manual_conversion_capacity_ignores_affinity_and_handles_partial_creation() {
    Harness::build("T474").run("T474");
}

#[test]
fn t343_capture_destination_must_be_a_fifo() {
    Harness::build("T343").run("T343");
}

#[test]
fn t012_nv12_crops_odd_dimensions_without_overwriting_buffers() {
    Harness::build("T012").run("T012");
}

#[test]
fn t013_mode_changes_announce_actual_stream_dimensions() {
    let output = Harness::build("T013").run("T013");
    let sizes: Vec<_> = output
        .lines()
        .filter(|line| line.starts_with("STREAM_SIZE "))
        .collect();
    assert_eq!(sizes, ["STREAM_SIZE 6 4", "STREAM_SIZE 10 6"], "{output}");
}

#[test]
fn t047_failed_worker_creation_keeps_conversion_live() {
    Harness::build("T047").run("T047");
}

#[test]
fn t048_rejects_unsupported_framebuffer_formats() {
    Harness::build("T048").run("T048");
}

#[test]
fn t049_poll_timeout_preserves_frame_for_a_live_reader() {
    Harness::build("T049").run("T049");
}

#[test]
fn t050_latency_samples_are_synchronized_with_statistics() {
    Harness::build("T050").run("T050");
}

#[test]
fn t051_picks_lowest_card_including_card_zero() {
    Harness::build("T051").run("T051");
}

#[test]
fn t052_zero_bytes_written_means_device_creation_failed() {
    Harness::build("T052").run("T052");
}

#[test]
fn t081_idle_writer_releases_buffers_before_mode_changes() {
    let output = Harness::build("T081").run("T081");
    assert_eq!(
        output
            .lines()
            .filter(|line| line.starts_with("STREAM_SIZE "))
            .count(),
        4
    );
}

#[test]
fn t083_mode_changes_and_signal_shutdown_are_race_free() {
    Harness::build("T083").run("T083");
}

#[test]
fn t113_stalled_fifo_obeys_deadline_mode_change_and_shutdown() {
    Harness::build("T113").run("T113");
}

#[test]
fn t082_small_modes_never_exceed_scaled_source_bounds() {
    Harness::build("T082").run("T082");
}

#[test]
fn t108_helpers_reserve_distinct_cards_and_find_new_devices() {
    Harness::build("T108").run("T108");
}

#[test]
fn t170_helper_options_preserve_bounds_and_missing_values() {
    Harness::build("T170").run("T170");
}

#[test]
fn t254_successive_parallel_conversions_settle_before_buffer_reuse() {
    Harness::build("T254").run("T254");
}

#[test]
fn t272_failed_event_channel_exits_without_spinning() {
    Harness::build("T272").run("T272");
}

#[test]
fn t315_fatal_errors_fail_after_cleanup_and_signals_succeed() {
    let harness = Harness::build("T315");
    for case in ["T315-signal", "T315-channel", "T315-mode"] {
        harness.run(case);
    }
}

#[test]
fn t274_delayed_writer_cannot_read_replaced_mode_buffers() {
    Harness::build("T274").run("T274");
}

#[test]
fn t279_failed_mode_allocations_retire_capture() {
    Harness::build("T279").run("T279");
}

#[test]
fn t290_capture_poll_deadlines_survive_long_uptimes() {
    Harness::build("T290").run("T290");
}

#[test]
fn t293_nv12_preserves_neutral_gray_and_bt709_colors() {
    Harness::build("T293").run("T293");
}

#[test]
fn t294_capture_services_expired_deadline_once() {
    Harness::build("T294").run("T294");
}

#[test]
fn t324_mode_retirement_before_io_discards_claimed_frame() {
    Harness::build("T324").run("T324");
}

#[test]
fn t340_unreadable_edid_never_acquires_a_display_device() {
    let harness = Harness::build("T340");
    for case in ["missing", "directory", "empty", "oversized", "readable"] {
        harness.run(&format!("T340-{case}"));
    }
}

#[test]
fn t341_fifo_edid_fails_without_waiting_for_a_writer() {
    Harness::build("T341").run("T341");
}

#[test]
fn t1960_malformed_custom_edids_stop_before_drm_and_readiness() {
    let stdout = Harness::build("T497").run("T1960");
    assert!(!stdout.contains("EVDI_CONNECTED"));
}

#[test]
fn t226_partial_fifo_requires_a_replacement_inode() {
    Harness::build("T226").run("T226");
}

#[test]
fn t383_conversion_workers_respect_affinity_and_fallback() {
    Harness::build("T383-affinity").run("T383-affinity");
}

#[test]
fn t2451_failed_joins_end_the_helper_before_resource_release() {
    let harness = Harness::build("T2451");
    harness.run("T2451-writer");
    harness.run("T2451-conversion");
}

#[test]
fn t405_capture_waits_for_exact_deadline() {
    Harness::build("T405-capture").run("T405-capture");
}

#[test]
fn t405_idle_writer_waits_for_keepalive_deadline() {
    Harness::build("T405-writer").run("T405-writer");
}

#[test]
fn t405_writable_fifo_avoids_redundant_poll() {
    Harness::build("T405-fifo").run("T405-fifo");
}

#[test]
fn t415_requested_pipe_sizes_survive_reopen_and_refusal() {
    Harness::build("T415-open").run("T415-open");
}

#[test]
fn t415_live_resize_keeps_queued_frames_and_retries_busy_or_denied_requests() {
    Harness::build("T415-live").run("T415-live");
}

#[test]
fn t415_report_uses_actual_rounded_kernel_capacity() {
    Harness::build("T415-rounding").run("T415-rounding");
}

#[test]
fn t2685_capture_reports_each_startup_stage_separately() {
    let harness = Harness::build("T497");
    let output = harness.output("T497-main");
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    for stage in ["discovery", "open", "lease", "connect"] {
        let marker = format!("startup card17 {stage}_us=0");
        assert!(log.contains(&marker), "T2685 missing {marker} in {log}");
    }
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .matches("EVDI_CONNECTED card17")
            .count(),
        1
    );
}

#[test]
fn t497_capture_callbacks_startup_and_numeric_fuzz() {
    let harness = Harness::build("T497");
    for case in ["T497-callbacks", "T497-main", "T497-bounds"] {
        harness.run(case);
    }
}

#[test]
fn t1915_fifo_writer_start_failure_retires_capture_before_announcing_readiness() {
    let harness = Harness::build("T497");
    for case in ["T1915", "T1915-invalid"] {
        assert!(!harness.run(case).contains("EVDI_CONNECTED"));
    }
}

#[test]
fn t1936_capture_protocol_channels_require_distinct_sockets() {
    let harness = Harness::build("T497");
    for case in ["T1936-alias", "T1936-distinct", "T1936-bad-control"] {
        harness.run(case);
    }
}

#[test]
fn t1947_reads_complete_extended_edid_before_rejecting_oversized_input() {
    Harness::build("T497").run("T1947");
}

#[test]
fn t2911_shared_publication_follows_the_read_phase_under_jitter() {
    let harness = Harness::build("T570");
    for case in [
        "T2911-jitter",
        "T2911-late",
        "T2911-rate",
        "T2911-deadlines",
    ] {
        harness.run(case);
    }
}

#[test]
fn t2912_capture_loop_waits_for_nanosecond_deadlines() {
    Harness::build("T570").run("T2912");
}

#[test]
fn t2918_cursor_events_are_enabled_once_before_connect() {
    Harness::build("T497").run("T2918");
}

#[test]
fn t418_shared_capture_ownership_pacing_and_control_fuzz() {
    let harness = Harness::build("T418");
    for case in ["T418-ring", "T418-capture", "T418-startup"] {
        harness.run(case);
    }
}

#[test]
fn t623_capture_recovers_dirty_pixels_without_ready_events() {
    Harness::build("T623").run("T623");
}

#[test]
fn t751_xorg_capacity_exhaustion_preserves_existing_devices() {
    Harness::build("T751").run("T751");
}

#[test]
fn t753_cursor_removal_restores_static_background() {
    let harness = Harness::build("T753");
    harness.run("T753");
    harness.run("T753-bounds");
    harness.run("T753-shared");
    harness.run("T2569");
}

#[test]
fn t752_mutter_cpu_copy_preserves_channel_order_and_damage() {
    let harness = Harness::build("T752");
    for case in [
        "T752",
        "T752-bounds",
        "T752-allocation",
        "T752-cursor",
        "T752-shared",
    ] {
        harness.run(case);
    }
}

#[test]
fn t750_periodic_requests_never_round_above_configured_fps() {
    Harness::build("T750-period").run("T750-period");
}

#[test]
fn t780_exact_damage_capacity_normalizes_the_full_frame() {
    Harness::build("T780").run("T780");
}

#[test]
fn t767_c_boundaries_reject_bounded_invalid_mutations() {
    Harness::build("T767").run("T767");
}

#[test]
fn t779_overlapping_normalization_has_bounded_work_and_exact_pixels() {
    Harness::build("T779").run("T779");
}

#[test]
fn t778_invalid_simd_environment_is_rejected_before_capture_resources() {
    Harness::build("T778").run("T778");
}

#[test]
fn t2944_dispatch_uses_ssse3_only_for_supported_scale_two() {
    Harness::build("T2944").run("T2944");
}

#[test]
fn t2945_rejected_conversion_stops_capture_without_publication() {
    Harness::build("T2945").run("T2945");
}

#[test]
fn t783_native_framebuffer_avoids_swizzle_and_preserves_mode_lifetime() {
    let harness = Harness::build("T783");
    for case in ["T783", "T783-cursor", "T783-shared", "T783-options"] {
        harness.run(case);
    }
}

#[test]
fn t750_asynchronous_wakes_respect_frame_deadlines() {
    Harness::build("T750-async").run("T750-async");
}

#[test]
fn t750_coalesced_snapshots_preserve_pixels_order_and_retained_leases() {
    Harness::build("T750-snapshot").run("T750-snapshot");
}

#[test]
fn t2316_latency_keeps_long_partial_writes_and_discloses_capacity_loss() {
    let harness = Harness::build("T2316");
    harness.run("T2316");
    let output = harness.output("T1690");
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    assert!(log.contains("omitted=44"), "{log}");
    assert!(log.contains("omitted=0"), "{log}");
}

#[test]
fn t1690_latency_log_discloses_bounded_first_sample_window() {
    let harness = Harness::build("T1690");
    let output = harness.output("T1690");
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    assert_eq!(log.matches("capture→fifo").count(), 2);
    assert!(
        log.contains("(first 256 samples; cap 256 per report)"),
        "T1690: {log}"
    );
    assert!(
        log.contains("(first 2 samples; cap 256 per report)"),
        "T1690: {log}"
    );
}

#[test]
fn t1692_capture_percentiles_use_one_empirical_rank_convention() {
    let harness = Harness::build("T1692");
    let output = harness.output("T1690");
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    assert!(
        log.contains("capture→fifo p50 7.0ms p95 8.0ms"),
        "T1692: {log}"
    );
    assert!(
        log.contains("capture→fifo p50 127.0ms p95 243.0ms"),
        "T1692: {log}"
    );
}

#[test]
fn t1692_capture_percentile_ranks_bound_invalid_inputs() {
    Harness::build("T1692").run("T1692");
}

#[test]
fn t1689_sixty_fps_does_not_drift_at_poll_boundaries() {
    Harness::build("T1689").run("T1689-60");
}

#[test]
fn t1689_ninety_fps_does_not_drift_at_poll_boundaries() {
    Harness::build("T1689").run("T1689-90");
}

#[test]
fn t1689_absolute_phase_skips_missed_requests_and_bounds_poll_waits() {
    Harness::build("T1689").run("T1689-boundaries");
}

#[test]
fn t2520_pacing_selects_the_latest_publication_without_holding_a_lease() {
    Harness::build("T1119-wait").run("T2520");
}

#[test]
fn t2927_unusable_cursor_images_hide_the_overlay_and_keep_capturing() {
    let harness = Harness::build("T753");
    let output = harness.output("T2927");
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    // One line when an episode begins, naming its first reason, and one when
    // a valid image ends it: the pre-mode failure, six kinds and one repeat.
    for (line, count) in [
        ("Cursor image unusable (", 8),
        ("Cursor image unusable (empty image)", 3),
        ("Cursor image unusable (format)", 3),
        ("Cursor image unusable (storage)", 2),
        ("Cursor image usable again", 8),
    ] {
        assert_eq!(log.matches(line).count(), count, "T2927: {line}\n{log}");
    }
    let repeated = log.split("T2927 repeated").nth(1).unwrap();
    assert_eq!(
        repeated.matches("Cursor image unusable (").count(),
        1,
        "{log}"
    );
}

#[test]
fn t2913_fifo_cursor_bursts_convert_once_per_frame_period() {
    Harness::build("T783").run("T2913");
}

#[test]
fn t2519_fifo_converts_final_cursor_position_once_per_event_dispatch() {
    Harness::build("T783").run("T2519");
}

#[test]
fn t2518_automatic_workers_follow_mode_geometry() {
    Harness::build("T474").run("T2518");
}

#[test]
fn t2749_refuse_hot_add_when_xwayland_is_live_or_inventory_unavailable() {
    Harness::build("T2749").run("T2749");
}

#[test]
fn t2941_process_exit_during_inventory_does_not_block_hot_add() {
    Harness::build("T2941").run("T2941");
}

#[test]
fn t2942_device_wait_ends_at_its_elapsed_time_deadline() {
    Harness::build("T2942").run("T2942");
}

#[test]
fn t2926_startup_reports_a_different_libevdi_once_and_continues() {
    let harness = Harness::build("T2926");
    for (case, version) in [
        ("equal", None),
        ("older-minor", Some("1.14.15")),
        ("older-major", Some("0.15.0")),
        ("newer-patch", Some("1.15.1")),
        ("newer-minor", Some("1.16.0")),
        ("newer-major", Some("2147483647.0.0")),
    ] {
        let output = harness.output(&format!("T2926-{case}"));
        let log = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "T2926 {case}: {log}");
        let connected = String::from_utf8(output.stdout).unwrap();
        assert!(connected.contains("EVDI_CONNECTED card17"), "{case}: {log}");
        let warnings: Vec<_> = log
            .lines()
            .filter(|line| line.contains("libevdi"))
            .collect();
        let expected: Vec<_> = version
            .map(|version| {
                format!("[evdi-helper] Loaded libevdi {version} differs from the 1.15.0 this helper was built for; continuing")
            })
            .into_iter()
            .collect();
        assert_eq!(warnings, expected, "T2926 {case}: {log}");
    }
}

#[test]
fn t2917_idle_read_interval_is_bounded_and_reaches_the_cadence() {
    let harness = Harness::build("T2917");
    for case in ["T2917-option", "T2917-applied"] {
        harness.run(case);
    }
}

#[test]
fn t2917_helper_usage_matches_the_shared_idle_read_limits() {
    let output = Harness::build("T1610").output("T1610-usage");
    assert!(output.status.success());
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(
        text.contains(&format!(
            "[--idle-read-max-ms <{}-{}>]",
            blent_config::model::IDLE_READ_MAX_MS.start(),
            blent_config::model::IDLE_READ_MAX_MS.end()
        )),
        "T2917: {text}"
    );
}
