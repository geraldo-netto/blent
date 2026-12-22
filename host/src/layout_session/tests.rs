use super::*;
use blent::capture_contract::Signal;
use blent_config::{
    display_control::{Lease, Phase},
    display_layout::{Output, Placement, Rect},
    input_mapping::Rotation,
    tablets::Identity,
    Position,
};

struct Source;
impl ProfileSource for Source {
    fn profile(&self) -> Box<dyn ProfileLease> {
        Box::new(Self)
    }
    fn changed(&self) -> Signal<'static> {
        Box::pin(std::future::pending())
    }
}
impl ProfileLease for Source {
    fn active(&self) -> bool {
        true
    }
    fn identity(&self) -> Option<(String, &'static str)> {
        Some(("tablet".into(), "usb"))
    }
    fn retired(&self) -> Signal<'_> {
        Box::pin(std::future::pending())
    }
}
fn entry() -> Assignment {
    Assignment {
        target: Identity::Adb("tablet".into()),
        lease: Lease {
            slot: 3,
            generation: 1,
        },
        phase: Phase::Assigned,
        tablet_resolution: None,
    }
}
fn output(key: u32, x: i64) -> Output {
    Output {
        key,
        stable: Some(key.to_string()),
        label: format!("Screen {key}"),
        bounds: Rect {
            x,
            y: 0,
            width: 1280,
            height: 800,
        },
        pixels: (1280, 800),
        scale: (1, 1),
        rotation: Rotation::Identity,
        primary: key == 1,
        mirror: None,
    }
}
static WRITES: AtomicU64 = AtomicU64::new(0);
fn simulated(binding: &Binding, request: Option<&Request>) -> Result<Snapshot> {
    let owner = binding.current().context("stale")?;
    let mut scene = Snapshot {
        revision: 42,
        outputs: vec![output(1, 0), output(2, 1280)],
        assignment: Some(blent_config::display_layout::Assignment {
            tablet: owner.tablet,
            generation: owner.generation,
            output: 2,
        }),
        unavailable: None,
    };
    if let Some(request) = request {
        scene.outputs[1].bounds = scene.plan(request).map_err(anyhow::Error::msg)?.bounds;
        WRITES.fetch_add(1, Ordering::Relaxed);
    }
    Ok(scene)
}

fn isolated() -> bool {
    if std::env::var_os("BLENT_T2818_ISOLATED").is_some() {
        return false;
    }
    let root = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "layout_session::tests::t2818_reconnect_and_ownership",
            "--nocapture",
        ])
        .env("BLENT_T2818_ISOLATED", "1")
        .env("XDG_CONFIG_HOME", root.path())
        .env("XDG_RUNTIME_DIR", root.path())
        .env("XDG_SESSION_TYPE", "unsupported")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    true
}

#[test]
fn t2818_reconnect_and_ownership() {
    if isolated() {
        return;
    }
    let (card, rx) = watch::channel(Some(7));
    let (display, active) = watch::channel(true);
    let (_stop, shutdown) = watch::channel(false);
    for invalid in [4, 5, u32::MAX] {
        assert!(Session::publish(invalid, &Source, rx.clone(), &active, &shutdown).is_none());
    }
    let publish = || Session::publish(3, &Source, card.subscribe(), &active, &shutdown).unwrap();
    let session = publish();
    let mut first = Binding::resolve(&entry()).unwrap();
    assert!(first.inspect().is_err());
    first.backend = simulated;
    first.restore().unwrap();
    let request = first
        .inspect()
        .unwrap()
        .request(Placement {
            anchor: 1,
            edge: Position::Left,
            offset: 10,
        })
        .unwrap();
    assert_eq!(first.apply(&request).unwrap().outputs[1].bounds.x, -1280);
    card.send_replace(None);
    card.send_replace(Some(7));
    assert!(!session.current());
    assert!(first.apply(&request).is_err());
    let _next = publish();
    let mut second = Binding::resolve(&entry()).unwrap();
    second.backend = simulated;
    assert_ne!(second.generation(), first.generation());
    assert!(second.apply(&request).is_err());
    second.restore().unwrap();
    assert_eq!(WRITES.load(Ordering::Relaxed), 2);
    display.send(false).unwrap();
    assert!(Binding::resolve(&entry()).is_none());
}
