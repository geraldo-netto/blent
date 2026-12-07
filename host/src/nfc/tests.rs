//! T1668: host one-shot NFC session, protocol bounds and invitation safety.
use super::*;
use blent_config::connection::media::{Invitation, InvitationResult};
use blent_config::nfc::{
    control::NfcStatus, wire, Record, Status, Tag, Tnf, ACK, MAX_NDEF_BYTES, NDEF_TECHNOLOGY,
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn token() -> String {
    "ab".repeat(32)
}

fn tag(payload: usize) -> Tag {
    let record = Record::new(Tnf::External, b"a:b".to_vec(), vec![], vec![7; payload]).unwrap();
    Tag::new(vec![4, 1, 2, 3], NDEF_TECHNOLOGY | 1, vec![record]).unwrap()
}

fn report() -> Report {
    Report::new(watch::channel(NfcStatus::default()).0)
}

/// Connection fixture: invitation outcome, then monitor result after `lost` ms.
struct Fixture {
    invited: AtomicUsize,
    accept: bool,
    lost: Option<Result<(), &'static str>>,
}

impl Fixture {
    fn new(accept: bool, lost: Option<Result<(), &'static str>>) -> Self {
        Self {
            invited: AtomicUsize::new(0),
            accept,
            lost,
        }
    }
}

impl Invitation<NfcProfile> for Fixture {
    fn invite<'a>(&'a self, _: &'a str, _: &'a NfcProfile) -> InvitationResult<'a> {
        self.invited.fetch_add(1, Ordering::SeqCst);
        let accept = self.accept;
        Box::pin(async move {
            anyhow::ensure!(accept, "Tablet did not accept the NFC request");
            Ok(())
        })
    }
}

impl Connection<NfcProfile> for Fixture {
    fn monitor(&self) -> InvitationResult<'_> {
        let lost = self.lost;
        Box::pin(async move {
            match lost {
                None => std::future::pending().await,
                Some(result) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    result.map_err(anyhow::Error::msg)
                }
            }
        })
    }
    fn close(&self) -> InvitationResult<'_> {
        Box::pin(async { Ok(()) })
    }
}

async fn tablet(port: u16, greeting: [u8; 72], frame: Vec<u8>) -> Vec<u8> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // One write: a rejected peer may be closed before a second write.
    socket
        .write_all(&[&greeting[..], &frame].concat())
        .await
        .unwrap();
    let mut reply = Vec::new();
    let _ = socket.read_to_end(&mut reply).await;
    reply
}

async fn serve(
    connection: &Fixture,
    stop: &mut watch::Receiver<bool>,
    listener: &TcpListener,
) -> Result<Option<Outcome>> {
    let token = token();
    let profile = NfcProfile::default();
    let session = Session {
        listener,
        connection,
        profile: &profile,
        token: &token,
    };
    session.serve(&report(), stop).await
}

#[tokio::test]
async fn t1668_authenticated_read_is_acknowledged_and_returned_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let expected = Outcome::Read(tag(MAX_NDEF_BYTES - 3));
    let frame = wire::encode(&expected);
    let tablet = tokio::spawn(tablet(port, wire::greeting(&token()).unwrap(), frame));
    let connection = Fixture::new(true, None);
    let (_stop, mut stop) = watch::channel(false);
    let outcome = serve(&connection, &mut stop, &listener).await.unwrap();
    assert_eq!(outcome, Some(expected));
    assert_eq!(tablet.await.unwrap(), [ACK]);
    assert_eq!(connection.invited.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn t1668_stale_and_unauthenticated_connections_cannot_feed_the_session() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let read = wire::encode(&Outcome::Read(tag(1)));
    let stale = tablet(
        port,
        wire::greeting(&"cd".repeat(32)).unwrap(),
        read.clone(),
    );
    let mut wrong_magic = wire::greeting(&token()).unwrap();
    wrong_magic[0] = b'X';
    let forged = tablet(port, wrong_magic, read);
    let refused = Outcome::refused(Status::Unauthorized).unwrap();
    let actual = wire::encode(&refused);
    let tablets = async {
        let stale = stale.await;
        let forged = forged.await;
        let original = tablet(port, wire::greeting(&token()).unwrap(), actual).await;
        (stale, forged, original)
    };
    let connection = Fixture::new(true, None);
    let (_stop, mut stop) = watch::channel(false);
    let (outcome, (stale, forged, original)) =
        tokio::join!(serve(&connection, &mut stop, &listener), tablets);
    assert_eq!(
        outcome.unwrap(),
        Some(refused),
        "T1668 stale data reached the session"
    );
    assert!(
        stale.is_empty() && forged.is_empty(),
        "T1668 acknowledged a stale peer"
    );
    assert_eq!(original, [ACK]);
}

#[tokio::test]
async fn t1668_payload_limits_and_invalid_frames_fail_without_acknowledgement() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../../../testdata/nfc-v1.json")).unwrap();
    let hex = |text: &str| -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    };
    for case in vectors["invalid_frames"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let (mut host, mut tablet) = tokio::io::duplex(1 << 20);
        tablet
            .write_all(&hex(case["hex"].as_str().unwrap()))
            .await
            .unwrap();
        tablet.shutdown().await.unwrap();
        assert!(
            protocol::outcome(&mut host).await.is_err(),
            "T1668 accepted {name}"
        );
        drop(host);
        let mut reply = Vec::new();
        tablet.read_to_end(&mut reply).await.unwrap();
        assert!(reply.is_empty(), "T1668 acknowledged {name}");
    }
    for status in 1..=10 {
        let refused = Outcome::refused(Status::try_from(status).unwrap()).unwrap();
        let (mut host, mut tablet) = tokio::io::duplex(64);
        tablet.write_all(&wire::encode(&refused)).await.unwrap();
        assert_eq!(protocol::outcome(&mut host).await.unwrap(), refused);
        let mut ack = [0];
        tablet.read_exact(&mut ack).await.unwrap();
        assert_eq!(ack, [ACK]);
    }
}

#[tokio::test(start_paused = true)]
async fn t1668_silent_peer_cannot_hold_authentication() {
    let (mut host, _tablet) = tokio::io::duplex(64);
    let result = tokio::time::timeout(
        protocol::GREETING_DEADLINE,
        protocol::authenticate(&mut host, &token()),
    )
    .await;
    assert!(
        result.is_err(),
        "T1668 silent peer completed authentication"
    );
}

#[tokio::test]
async fn t1668_missing_tablet_answer_fails_at_the_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(50);
    let error = protocol::receive(&listener, &token(), deadline, Target::Adb(None))
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("did not answer"));
    let port = listener.local_addr().unwrap().port();
    let partial = tokio::spawn(async move {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        socket
            .write_all(&wire::greeting(&token()).unwrap())
            .await
            .unwrap();
        socket.write_all(&[0, 0, 0, 0]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    });
    let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    let error = protocol::receive(&listener, &token(), deadline, Target::Adb(None))
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("did not finish"));
    partial.await.unwrap();
}

#[tokio::test]
async fn t1668_stop_and_lost_connection_end_the_original_attempt() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (sender, mut stop) = watch::channel(false);
    let connection = Fixture::new(true, None);
    let stopping = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        sender.send_replace(true);
    };
    let (outcome, ()) = tokio::join!(serve(&connection, &mut stop, &listener), stopping);
    assert_eq!(outcome.unwrap(), None);
    for (lost, message) in [(Err("adb ended"), "adb ended"), (Ok(()), "ended before")] {
        let connection = Fixture::new(true, Some(lost));
        let (_stop, mut stop) = watch::channel(false);
        let error = serve(&connection, &mut stop, &listener).await.unwrap_err();
        assert!(format!("{error:#}").contains(message));
    }
    let connection = Fixture::new(false, None);
    let (_stop, mut stop) = watch::channel(false);
    let error = serve(&connection, &mut stop, &listener).await.unwrap_err();
    assert!(format!("{error:#}").contains("did not accept"));
}

#[tokio::test]
async fn t1668_stopped_usb_and_invalid_requests_never_start_native_work() {
    let (_stop, stopped) = watch::channel(true);
    let report = report();
    assert_eq!(
        run_attempt(NfcProfile::default(), stopped, &report)
            .await
            .unwrap(),
        None
    );
    let (_stop, stop) = watch::channel(false);
    let usb = NfcProfile {
        usb_peer: Some("a".repeat(64)),
        ..NfcProfile::default()
    };
    let (_sender, stopped) = watch::channel(true);
    assert_eq!(
        run_attempt(usb.clone(), stopped, &report).await.unwrap(),
        None
    );
    #[cfg(not(feature = "accessory-transport"))]
    {
        let error = run_attempt(usb, stop.clone(), &report).await.unwrap_err();
        assert!(format!("{error:#}").contains("requires accessory-transport"));
    }
    let invalid = NfcProfile {
        wait_seconds: 4,
        ..NfcProfile::default()
    };
    assert!(run_attempt(invalid, stop, &report).await.is_err());
    assert_eq!(
        transport_capabilities(),
        Transports {
            adb: true,
            usb: cfg!(feature = "accessory-transport")
        }
    );
    assert!(report.native_retired());
}

#[tokio::test]
async fn t1668_run_waits_for_retained_native_cleanup() {
    let native = blent_config::retirement::Pool::new(1).unwrap();
    let owner = native.reserve().unwrap();
    let report = report();
    report.reserve_native().unwrap().bind(owner.completion());
    let (_stop, stopped) = watch::channel(true);
    let released = Arc::new(AtomicUsize::new(0));
    let observed = released.clone();
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        observed.store(1, Ordering::SeqCst);
        drop(owner);
    });
    assert_eq!(
        run(NfcProfile::default(), stopped, report.clone())
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        released.load(Ordering::SeqCst),
        1,
        "T1668 returned before cleanup"
    );
    release.await.unwrap();
}

fn target(adb: PathBuf) -> crate::adb_mapping::Target {
    crate::adb_mapping::Target {
        adb,
        serial: "private-test".into(),
        remote: "tcp:34567".into(),
        local: "tcp:12345".into(),
    }
}

#[test]
fn t1668_invitation_names_only_validated_values() {
    let target = target("/missing-adb".into());
    let profile = NfcProfile::default();
    assert_eq!(
        adb::invitation(&target, &token(), &profile).unwrap(),
        format!("am broadcast -n io.github.geraldo_netto.blent/com.blent.NfcReceiver --es token {} --ei port 34567 --ei wait_seconds 30\n", token())
    );
    for value in ["short", "$(touch ignored)", "é", &"AB".repeat(32)] {
        assert!(adb::invitation(&target, value, &profile).is_err());
    }
    for wait in [0, 4, 121, u16::MAX] {
        let profile = NfcProfile {
            wait_seconds: wait,
            ..NfcProfile::default()
        };
        assert!(adb::invitation(&target, &token(), &profile).is_err());
    }
}

#[tokio::test]
async fn t1668_invitation_requires_one_current_broadcast_acknowledgement() {
    let root = tempfile::tempdir().unwrap();
    for (stdout, expected) in crate::adb_command::broadcast_tests::cases() {
        let adb = crate::adb_command::broadcast_tests::fixture(root.path(), &stdout, true);
        let target = target(adb);
        let command = adb::invitation(&target, &token(), &NfcProfile::default()).unwrap();
        let accepted = target.test_shell(command, "NFC").await.is_ok();
        assert_eq!(accepted, expected, "T1668 acknowledgement {stdout:?}");
    }
}

fn fake_adb(root: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join("adb");
    std::fs::write(
        &path,
        r#"#!/usr/bin/python3
import json,pathlib,shlex,sys
root=pathlib.Path(__file__).parent
args=sys.argv[1:]
if args==['devices']: print('List of devices attached\noriginal-tablet\tdevice')
elif args==['get-serialno']: print('original-tablet')
elif '--no-rebind' in args:
    (root/'port').write_text(args[-1].split(':')[1])
    (root/'remote').write_text(args[-2])
    (root/'mapping').write_text(args[-2] + ' ' + args[-1])
elif '--list' in args:
    if (root/'mapping').exists(): print('original-tablet '+(root/'mapping').read_text())
elif '--remove' in args:
    (root/'removed').write_text(args[-1]); (root/'mapping').unlink()
elif 'shell' in args:
    words=shlex.split(sys.stdin.read())
    (root/'invitation.tmp').write_text(json.dumps(words)); (root/'invitation.tmp').replace(root/'invitation'); print('Broadcast completed: result=1')
else: raise RuntimeError(args)
"#,
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

async fn invited(root: &std::path::Path) -> (String, u16, Vec<String>) {
    while !root.join("invitation").is_file() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let words: Vec<String> =
        serde_json::from_slice(&std::fs::read(root.join("invitation")).unwrap()).unwrap();
    let value = |name: &str| words[words.iter().position(|word| word == name).unwrap() + 1].clone();
    let port = std::fs::read_to_string(root.join("port")).unwrap();
    (value("token"), port.trim().parse().unwrap(), words)
}

async fn adb_attempt(root: &std::path::Path, stop_first: bool) {
    for name in ["invitation", "removed"] {
        let _ = std::fs::remove_file(root.join(name));
    }
    let (stop, stopped) = watch::channel(false);
    let profile = NfcProfile {
        serial: Some("original-tablet".into()),
        ..NfcProfile::default()
    };
    let expected = Outcome::Read(tag(3));
    let peer = async {
        let (token, port, words) = invited(root).await;
        assert!(words.contains(&"io.github.geraldo_netto.blent/com.blent.NfcReceiver".into()));
        if stop_first {
            stop.send_replace(true);
            return Vec::new();
        }
        let greeting = wire::greeting(&token).unwrap();
        tablet(port, greeting, wire::encode(&expected)).await
    };
    let (result, reply) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(run(profile, stopped, report()), peer)
    })
    .await
    .unwrap();
    let outcome = result.unwrap();
    if stop_first {
        assert_eq!(outcome, None);
    } else {
        assert_eq!((outcome, reply), (Some(expected), vec![ACK]));
    }
    assert_eq!(
        std::fs::read_to_string(root.join("removed")).unwrap(),
        std::fs::read_to_string(root.join("remote")).unwrap(),
        "T1668 original mapping was not removed"
    );
}

#[test]
fn t1668_adb_read_uses_its_own_mapping_and_cleans_it_up() {
    if let Some(root) = std::env::var_os("BLENT_T1668_ADB_CHILD") {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let root = PathBuf::from(root);
        runtime.block_on(async {
            adb_attempt(&root, false).await;
            adb_attempt(&root, true).await;
        });
        return;
    }
    let root = tempfile::tempdir().unwrap();
    fake_adb(root.path());
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "nfc::tests::t1668_adb_read_uses_its_own_mapping_and_cleans_it_up",
            "--nocapture",
        ])
        .env("BLENT_T1668_ADB_CHILD", root.path())
        .env("PATH", root.path())
        .env("XDG_RUNTIME_DIR", root.path().join("runtime"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
mod usb;
