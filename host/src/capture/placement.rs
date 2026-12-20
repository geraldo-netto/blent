/// Enable the EVDI output at the configured edge of the existing desktop.
///
/// The output is identified by the DRM connector names sysfs reports for
/// EVDI cards, not by whether the name happens to contain "DVI": a real DVI
/// monitor on a dock produces exactly the same name pattern, and acting on
/// it would enable and move the user's physical screen instead of ours.
///
/// The position is derived at runtime from the existing display geometry so
/// it works regardless of the laptop's screen resolution or scaling factor.
pub(super) async fn enable_evdi_display(card: Option<u32>, position: crate::config::Position) {
    let evdi_names: Vec<String> = crate::vdisplay::evdi_connectors()
        .into_iter()
        .filter(|c| card.is_none_or(|want| c.card == want))
        .map(|c| c.name)
        .collect();
    enable_named_evdi_display(
        &evdi_names,
        position,
        blent_config::desktop::Desktop::current(),
        std::ffi::OsStr::new(blent_config::desktop::KSCREEN_DOCTOR),
    )
    .await;
}

async fn enable_named_evdi_display(
    evdi_names: &[String],
    position: crate::config::Position,
    desktop: blent_config::desktop::Desktop,
    program: &std::ffi::OsStr,
) {
    crate::display_desktop::DisplayAdapter::from(desktop)
        .place(evdi_names, position, program)
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t224_placement_fixture(
        inventory: &str,
    ) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("kscreen-fixture");
        let trace = dir.path().join("trace");
        std::fs::write(dir.path().join("inventory"), inventory).unwrap();
        std::fs::write(
            &program,
            r#"#!/bin/sh
printf '%s\n' "$*" >> "${0%/*}/trace"
if [ "$1" = -j ]; then /bin/cat "${0%/*}/inventory"; fi
"#,
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        (dir, program, trace)
    }
    #[tokio::test]
    async fn t224_ineligible_sessions_skip_placement_commands_and_retries() {
        for (desktop, session) in [
            ("X-Cinnamon", "x11"),
            ("GNOME", "tty"),
            ("sway", "unknown"),
            ("KDE", "x11"),
            ("", ""),
        ] {
            let (_dir, program, trace) = t224_placement_fixture(r#"{"outputs":[]}"#);
            let kind = blent_config::desktop::Desktop::detect(desktop, session);
            let names = ["DVI-I-1".into()];
            let started = std::time::Instant::now();
            enable_named_evdi_display(
                &names,
                crate::config::Position::Right,
                kind,
                program.as_os_str(),
            )
            .await;
            assert!(
                started.elapsed() < std::time::Duration::from_millis(200),
                "T224: {desktop}/{session} incurred retry delay"
            );
            assert!(!trace.exists(), "T224: {desktop}/{session} invoked KScreen");
        }
    }
    #[tokio::test]
    async fn t224_kde_wayland_enables_and_positions_output() {
        check_placement("Plasma:KDE").await;
    }

    #[tokio::test]
    async fn t2295_unbranded_wayland_uses_working_kscreen() {
        for desktop in ["", "GNOME", "sway"] {
            check_placement(desktop).await;
            let kind = blent_config::desktop::Desktop::detect(desktop, "wayland");
            let started = std::time::Instant::now();
            enable_named_evdi_display(
                &["DVI-I-1".into()],
                crate::config::Position::Right,
                kind,
                std::ffi::OsStr::new("/absent/kscreen-doctor"),
            )
            .await;
            assert!(started.elapsed() < std::time::Duration::from_millis(200));
        }
    }

    async fn check_placement(desktop: &str) {
        let (_dir, program, trace) = t224_placement_fixture(
            r#"{"outputs":[
            {"id":1,"name":"eDP-1","enabled":true,"pos":{"x":0,"y":0},"size":{"width":1000,"height":500}},
            {"id":2,"name":"DVI-I-1","enabled":true,"pos":{"x":0,"y":0},"size":{"width":1280,"height":800}}]}"#,
        );
        let kind = blent_config::desktop::Desktop::detect(desktop, "wayland");
        let names = ["DVI-I-1".into()];
        enable_named_evdi_display(
            &names,
            crate::config::Position::Right,
            kind,
            program.as_os_str(),
        )
        .await;
        assert_eq!(
            std::fs::read_to_string(trace).unwrap(),
            "-j\noutput.2.enable output.2.position.1000,0\n"
        );
        // T1683: teardown belongs to original helper retirement (T1015),
        // whose native disconnect/close invariant is independently checked by T315.
    }

    const T497_TEST: &str =
        "capture::placement::tests::t497_placement_handles_absence_retries_and_failed_commands";

    fn isolated_placement() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", T497_TEST, "--nocapture"])
            .env("BLENT_T497_PLACEMENT", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    async fn missing_outputs() {
        let kind = blent_config::desktop::Desktop::Wayland;
        let position = crate::config::Position::Left;
        let names = ["fixture-evdi".into()];
        let (_dir, program, trace) = t224_placement_fixture("invalid");
        enable_named_evdi_display(&[], position, kind, program.as_os_str()).await;
        assert!(!trace.exists());
        for inventory in ["invalid", r#"{"outputs":[]}"#] {
            std::fs::write(_dir.path().join("inventory"), inventory).unwrap();
            enable_named_evdi_display(&names, position, kind, program.as_os_str()).await;
        }
        assert_eq!(std::fs::read_to_string(trace).unwrap(), "-j\n".repeat(30));
        let logs = crate::test_logging::text();
        assert!(logs.contains("No EVDI connector found"));
        assert!(logs.contains("did not appear in kscreen-doctor"));
    }

    async fn failed_placement_commands() {
        let inventory = r#"{"outputs":[
            {"id":1,"name":"physical","enabled":true,"pos":{"x":0,"y":0},"size":{"width":1000,"height":500}},
            {"id":2,"name":"fixture-evdi","enabled":true,"pos":{"x":0,"y":0},"size":{"width":1280,"height":800}}]}"#;
        let (_dir, program, trace) = t224_placement_fixture(inventory);
        let names = ["fixture-evdi".into()];
        let position = crate::config::Position::Left;
        let outputs = blent::kscreen::parse(inventory.as_bytes()).unwrap();
        let plan = blent::kscreen::placement(&outputs, &names, position).unwrap();
        blent::kscreen::apply_display_placement(
            &plan,
            position,
            program.as_os_str(),
            blent::output_layout::lease().unwrap(),
        )
        .await;
        std::fs::write(
            &program,
            "#!/bin/sh\nprintf 'fixture refused' >&2\nexit 17\n",
        )
        .unwrap();
        blent::kscreen::apply_display_placement(
            &plan,
            position,
            program.as_os_str(),
            blent::output_layout::lease().unwrap(),
        )
        .await;
        std::fs::remove_file(&program).unwrap();
        blent::kscreen::apply_display_placement(
            &plan,
            position,
            program.as_os_str(),
            blent::output_layout::lease().unwrap(),
        )
        .await;
        let logs = crate::test_logging::text();
        assert!(logs.contains("Shifting the other screens by (1280, 0)"));
        assert!(logs.contains("kscreen-doctor enable+position: ok"));
        assert!(logs.contains("kscreen-doctor failed: fixture refused"));
        assert!(logs.contains("kscreen-doctor error:"));
        assert_eq!(
            std::fs::read_to_string(trace).unwrap(),
            "output.2.enable output.2.position.0,0 output.1.position.1280,0\n"
        );
    }

    async fn already_placed() {
        let (_dir, program, trace) = t224_placement_fixture(
            r#"{"outputs":[
            {"id":1,"name":"physical","enabled":true,"pos":{"x":0,"y":0},"size":{"width":1000,"height":500}},
            {"id":2,"name":"fixture-evdi","enabled":true,"pos":{"x":1000,"y":0},"size":{"width":1280,"height":800}}]}"#,
        );
        enable_named_evdi_display(
            &["fixture-evdi".into()],
            crate::config::Position::Right,
            blent_config::desktop::Desktop::Wayland,
            program.as_os_str(),
        )
        .await;
        assert_eq!(std::fs::read_to_string(trace).unwrap(), "-j\n");
    }

    #[tokio::test]
    async fn t497_placement_handles_absence_retries_and_failed_commands() {
        if std::env::var_os("BLENT_T497_PLACEMENT").is_none() {
            isolated_placement();
            return;
        }
        crate::test_logging::enable();
        missing_outputs().await;
        failed_placement_commands().await;
        already_placed().await;
    }
}
