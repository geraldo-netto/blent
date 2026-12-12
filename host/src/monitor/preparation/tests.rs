use super::*;

#[tokio::test]
async fn t144_primary_and_extra_wait_for_both_reverse_mappings_and_retry() {
    use std::os::unix::fs::PermissionsExt;
    if crate::monitor::tests::isolated(
        "monitor::preparation::tests::t144_primary_and_extra_wait_for_both_reverse_mappings_and_retry",
    ) {
        return;
    }
    let runtime = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", runtime.path());
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(
            &adb,
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$0.log"
if [ "$1" = devices ]; then printf 'List of devices attached\nPRIMARY\tdevice\nEXTRA\tdevice\n'; exit 0; fi
if [ "$4" = getprop ]; then echo "$2"; exit 0; fi
if [ "$3" = reverse ]; then
    routes="$0.$2.routes"
    touch "$routes"
    case "$4" in
        --list) cat "$routes"; exit 0 ;;
        --remove) awk -v remote="$5" '$2 != remote' "$routes" > "$routes.next"; mv "$routes.next" "$routes"; exit 0 ;;
        --no-rebind) printf 'UsbFfs %s %s\n' "$5" "$6" >> "$routes" ;;
    esac
    # Lost acknowledgement after an observable original effect.
    case "$2:$4:$5" in PRIMARY:--no-rebind:tcp:8890|EXTRA:--no-rebind:tcp:8891)
        if [ ! -e "$0.$2.failed" ]; then touch "$0.$2.failed"; exit 1; fi;;
    esac
else
    cat >> "$0.$2.shell"
fi
"#,
        )
        .unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let now = std::time::Instant::now();
    for (serial, port) in [("PRIMARY", 19000), ("EXTRA", 19002)] {
        let request = TabletConnection {
            routes: Default::default(),
            serial,
            video_port: port,
            input_port: port + 1,
            token: None,
            adb: adb.to_str().unwrap(),
        };
        let mut retry = RelaunchBackoff::default();
        let launches = launch_policy::Launches::default();
        let ticket = launches.observe(serial, Some(serial)).unwrap();
        let mut ready = prepare_route(&request, &mut retry, now, Some(&ticket)).await;
        assert!(!ready, "T144 {serial} became ready after a failed reverse");
        let log = adb.with_extension("log");
        let failed = std::fs::read_to_string(&log).unwrap();
        assert!(!failed
            .lines()
            .any(|line| line == format!("-s {serial} shell -T")));
        if !ready {
            ready = prepare_route(
                &request,
                &mut retry,
                now + Duration::from_secs(1),
                Some(&ticket),
            )
            .await;
        }
        assert!(!ready);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            failed,
            "retry must back off"
        );
        // T1480: a failed creator replies before its original cleanup joins.
        request.routes.retire(adb.to_str().unwrap()).await.unwrap();
        if !ready {
            ready = prepare_route(
                &request,
                &mut retry,
                now + Duration::from_secs(5),
                Some(&ticket),
            )
            .await;
        }
        assert!(ready, "unchanged serial never recovered");
        let passed = std::fs::read_to_string(&log).unwrap();
        assert!(passed.contains(&format!(
            "-s {serial} reverse --no-rebind tcp:8890 tcp:{port}"
        )));
        assert!(passed.contains(&format!(
            "-s {serial} reverse --no-rebind tcp:8891 tcp:{}",
            port + 1
        )));
        assert_eq!(
            passed
                .lines()
                .filter(|line| *line == format!("-s {serial} shell -T"))
                .count(),
            2 // credential delivery and one ticket-authorized Activity launch
        );
        let script =
            std::fs::read_to_string(adb.with_extension(format!("{serial}.shell"))).unwrap();
        assert_eq!(script.matches("am start").count(), 1);
        assert!(!ticket.take());
        request.routes.retire(adb.to_str().unwrap()).await.unwrap();
    }
}
