//! T2826: exercise both retained ADB adapters against one private route table.
use super::*;
use adb_mapping::Lease;
use blent_config::{
    audio::{AudioProfile, Direction},
    camera::CameraProfile,
};
use std::collections::BTreeMap;
use usb::{Adb, NativeCommands, Routes};

type Table = BTreeMap<String, String>;

fn table(root: &Fixture) -> Table {
    serde_json::from_slice(&std::fs::read(root.path().join("routes.json")).unwrap()).unwrap()
}

async fn display(adb: &Adb<NativeCommands>) -> Routes {
    let mut routes = Routes::new("original", (9110, 9111)).unwrap();
    routes.prepare(adb).await.unwrap();
    routes
}

struct Media {
    proof: Observations<1>,
    lease: Lease,
}

impl Media {
    async fn start(root: &Fixture, direction: Option<Direction>, generation: u8) -> Self {
        let mut proof = Observations::default();
        let lease = Lease::create(
            root.path().join("adb"),
            Some("original"),
            &listener().await,
            proof.reserve().unwrap(),
        )
        .await
        .unwrap();
        let token = format!("{generation:02x}").repeat(32);
        match direction {
            None => lease.invite(&token, &CameraProfile::default()).await,
            Some(d) => lease.invite(&token, &AudioProfile::new(d)).await,
        }
        .unwrap();
        Self { proof, lease }
    }

    fn assert_live(&self, expected: &Table) {
        let target = self.lease.target();
        assert_eq!(expected.get(&target.remote), Some(&target.local));
        assert!(!self.proof.complete());
    }

    async fn interrupt(self, root: &Fixture, expected: &mut Table) {
        expected.remove(&self.lease.target().remote).unwrap();
        drop(self.lease);
        until(|| self.proof.complete()).await;
        assert_eq!(&table(root), expected);
    }
}

async fn cycle_display(root: &Fixture, adb: &Adb<NativeCommands>, routes: Routes) -> Routes {
    let original = table(root);
    let mut survivors = original.clone();
    for port in ["tcp:8890", "tcp:8891"] {
        survivors.remove(port).unwrap();
    }
    let proof = routes.completion().unwrap();
    drop(routes);
    until(|| proof.is_complete()).await;
    assert_eq!(table(root), survivors);
    let replacement = display(adb).await;
    assert_eq!(table(root), original);
    assert!(!replacement.completion().unwrap().is_complete());
    replacement
}

async fn exercise() {
    let root = fixture();
    let adb = Adb(NativeCommands::new(root.path().join("adb")));
    std::fs::write(root.path().join("identity"), "original").unwrap();
    std::fs::write(
        root.path().join("routes.json"),
        r#"{"tcp:9999":"tcp:9998"}"#,
    )
    .unwrap();
    let external = table(&root);
    let routes = display(&adb).await;
    let mut media = Vec::new();
    let profiles = [None, Some(Direction::Microphone), Some(Direction::Speakers)];
    for (i, profile) in profiles.into_iter().enumerate() {
        media.push(Media::start(&root, profile, i as u8 + 1).await);
    }
    let mut routes = cycle_display(&root, &adb, routes).await;
    let mut expected = table(&root);
    assert_eq!(expected.len(), 6);
    for (i, profile) in profiles.into_iter().enumerate() {
        media.remove(i).interrupt(&root, &mut expected).await;
        for peer in &media {
            peer.assert_live(&expected);
        }
        assert!(!routes.completion().unwrap().is_complete());
        let next = Media::start(&root, profile, i as u8 + 4).await;
        let target = next.lease.target();
        assert!(expected
            .insert(target.remote.clone(), target.local.clone())
            .is_none());
        next.assert_live(&expected);
        media.insert(i, next);
        assert_eq!(table(&root), expected);
    }
    for owner in media {
        owner.lease.close().await.unwrap();
        assert!(owner.proof.complete());
    }
    routes.retire(&adb).await.unwrap();
    assert_eq!(table(&root), external);
}

#[tokio::test]
async fn t2826_independent_adb_recovery() {
    // Scope display namespace locks and admission capacity to a private child.
    if std::env::var_os("BLENT_T2826_CHILD").is_some() {
        tokio::time::timeout(Duration::from_secs(30), exercise())
            .await
            .unwrap();
        return;
    }
    let runtime = tempfile::tempdir().unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "recovery::t2826_independent_adb_recovery"])
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env("BLENT_T2826_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(runtime.path().join("blent").exists());
}
