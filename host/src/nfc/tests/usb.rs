use super::*;

async fn usb_exchange(delay: Duration, receipt: Option<u8>) -> Result<Option<Outcome>> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let expected = Outcome::refused(Status::Unauthorized).unwrap();
    let peer = async {
        let mut socket = TcpStream::connect(address).await.unwrap();
        tokio::time::sleep(delay).await;
        socket
            .write_all(&wire::greeting(&token()).unwrap())
            .await
            .unwrap();
        socket.write_all(&wire::encode(&expected)).await.unwrap();
        assert_eq!(socket.read_u8().await.unwrap(), ACK);
        if let Some(value) = receipt {
            socket.write_u8(value).await.unwrap();
        }
    };
    let connection = Fixture::new(true, None);
    let credential = token();
    let profile = NfcProfile {
        usb_peer: Some("ab".repeat(32)),
        ..NfcProfile::default()
    };
    let session = Session {
        listener: &listener,
        connection: &connection,
        profile: &profile,
        token: &credential,
    };
    let (_sender, mut stop) = watch::channel(false);
    let report = report();
    let (result, ()) = tokio::join!(session.serve(&report, &mut stop), peer);
    result
}

#[tokio::test]
async fn t2066_usb_requires_the_tablet_receipt_before_publishing() {
    for receipt in [None, Some(0), Some(255)] {
        assert!(usb_exchange(Duration::ZERO, receipt).await.is_err());
    }
}

#[tokio::test]
async fn t2066_eager_usb_bridge_can_wait_for_a_tag_before_greeting() {
    let outcome = usb_exchange(
        protocol::GREETING_DEADLINE + Duration::from_millis(100),
        Some(ACK),
    )
    .await
    .unwrap();
    assert_eq!(
        outcome,
        Some(Outcome::refused(Status::Unauthorized).unwrap())
    );
}

#[cfg(feature = "accessory-transport")]
#[tokio::test]
async fn t2066_native_usb_observes_only_its_original_registration() {
    let root = tempfile::tempdir().unwrap();
    let launch = crate::broker::linux::client::Launch {
        executable: "/bin/false".into(),
        runtime: root.path().join("runtime"),
        state: root.path().join("state"),
        helper: root.path().join("missing"),
    };
    let report = report();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let profile = NfcProfile {
        usb_peer: Some("12".repeat(32)),
        ..NfcProfile::default()
    };
    let create = |profile: &NfcProfile, token: &str| {
        usb_connection(profile, &listener, token, launch.clone(), &report)
    };
    assert!(create(&profile, "short").is_err());
    assert!(create(&NfcProfile::default(), &token()).is_err());
    let original = report.reserve_native().unwrap();
    assert!(create(&profile, &token()).is_err());
    drop(original);
    let bridge = create(&profile, &token()).unwrap();
    assert!(!report.native_retired());
    drop(bridge);
    tokio::time::timeout(Duration::from_secs(3), report.wait_native())
        .await
        .unwrap();
}

#[tokio::test]
async fn t2066_idle_loopback_candidate_cannot_block_the_invited_tablet() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let _idle = TcpStream::connect(address).await.unwrap();
    let partial = async {
        let mut closed = TcpStream::connect(address).await.unwrap();
        closed.write_u8(0).await.unwrap();
        closed.shutdown().await.unwrap();
    };
    let peer = async {
        let mut socket = TcpStream::connect(address).await.unwrap();
        socket
            .write_all(&wire::greeting(&token()).unwrap())
            .await
            .unwrap();
        let outcome = Outcome::refused(Status::Unauthorized).unwrap();
        socket.write_all(&wire::encode(&outcome)).await.unwrap();
        assert_eq!(socket.read_u8().await.unwrap(), ACK);
        socket.write_u8(ACK).await.unwrap();
    };
    let token = token();
    let profile = NfcProfile {
        usb_peer: Some("12".repeat(32)),
        ..NfcProfile::default()
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let reading = protocol::receive(&listener, &token, deadline, profile.target().unwrap());
    let (result, (), ()) = tokio::join!(reading, partial, peer);
    assert_eq!(
        result.unwrap(),
        Outcome::refused(Status::Unauthorized).unwrap()
    );
}

#[cfg(feature = "accessory-transport")]
#[test]
fn t2066_selected_usb_adapter_uses_private_runtime_without_adb() {
    const CHILD: &str = "BLENT_T2066_USB_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(private_usb_connection());
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "nfc::tests::usb::t2066_selected_usb_adapter_uses_private_runtime_without_adb",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("PATH", root.path())
        .env("XDG_RUNTIME_DIR", root.path().join("runtime"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(feature = "accessory-transport")]
async fn private_usb_connection() {
    let report = report();
    let profile = NfcProfile {
        usb_peer: Some("12".repeat(32)),
        ..NfcProfile::default()
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bridge = connection(&profile, &listener, &token(), &report)
        .await
        .unwrap();
    assert!(!report.native_retired());
    bridge.close().await.unwrap();
    drop(bridge);
    tokio::time::timeout(Duration::from_secs(3), report.wait_native())
        .await
        .unwrap();
}

#[tokio::test]
async fn t2066_stop_while_the_usb_bridge_waits_for_a_tag_releases_the_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (sender, mut stop) = watch::channel(false);
    let credential = token();
    let profile = NfcProfile {
        usb_peer: Some("12".repeat(32)),
        ..NfcProfile::default()
    };
    let connection = Fixture::new(true, None);
    let session = Session {
        listener: &listener,
        connection: &connection,
        profile: &profile,
        token: &credential,
    };
    let stopping = async {
        let mut tablet = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        // A partial greeting keeps the accepted socket waiting for this original peer.
        tablet.write_u8(b'B').await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        sender.send_replace(true);
        assert!(tablet.read_u8().await.is_err());
    };
    let report = report();
    let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(session.serve(&report, &mut stop), stopping)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap(), None);
}
