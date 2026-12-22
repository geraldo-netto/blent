//! T2826: real session listeners and camera writers with private native endpoints.
use super::*;
use crate::{
    capture_contract::{CaptureBackend, CaptureContext, CaptureWorkers},
    session::Runtime,
    session_state::State as DisplayState,
    session_work::tests::prepared,
};
use tokio::sync::oneshot;

struct Capture(oneshot::Receiver<()>);

impl CaptureBackend for Capture {
    fn start(self: Box<Self>, mut context: CaptureContext) -> CaptureWorkers {
        CaptureWorkers {
            auxiliary: vec![],
            capture: Box::pin(async move {
                tokio::select! {
                    _ = self.0 => anyhow::bail!("T2826 capture interrupted"),
                    _ = context.stop.wait_for(|stop| *stop) => Ok(()),
                }
            }),
        }
    }
}

async fn display(ports: (u16, u16), stop: watch::Receiver<bool>) -> (Runtime, oneshot::Sender<()>) {
    let (interrupt, fault) = oneshot::channel();
    let setup = prepared(Box::new(Capture(fault)), ports);
    setup.tablet.begin(Some("device:T2826".into()));
    (setup.start(stop).await.unwrap(), interrupt)
}

async fn retire(runtime: Runtime) {
    let completion = runtime.stop().await;
    blent_config::retirement::wait_for_settlement(|| completion.is_complete()).await;
}

async fn frame(readers: &[tokio::net::UnixDatagram; 2], bytes: usize) {
    let mut buffer = vec![0; bytes + 1];
    for reader in readers {
        assert_eq!(reader.recv(&mut buffer).await.unwrap(), bytes);
    }
}

async fn cycle<T>(during: impl std::future::Future<Output = T>, fail_camera: bool) -> T {
    let (front, a) = endpoint();
    let (rear, b) = endpoint();
    let readers = [a, b];
    let devices = [front, rear];
    let options = tests::options();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let session = Session {
        listener: &listener,
        invitation: &Pending,
        token: "unused-no-tablet",
        ffmpeg: std::path::Path::new("/unused-decoder"),
        options: &options,
        decoder: &Default::default(),
    };
    let (stop, mut stopped) = watch::channel(false);
    let report = tests::new_report();
    let bytes = options.frame_bytes().unwrap();
    let observe = async move {
        frame(&readers, bytes).await;
        let result = during.await;
        if fail_camera {
            // Let the writer detect peer loss without a concurrent Stop request.
            drop(readers);
            return (result, None, stop);
        }
        frame(&readers, bytes).await;
        stop.send_replace(true);
        // Keep both readers alive through the final write on a normal stop.
        (result, Some(readers), stop)
    };
    let (outcome, (result, _held, _stop)) = tokio::join!(
        serve_with(session, &mut stopped, &report, &devices, start),
        observe
    );
    report.wait_native().await;
    assert_eq!(outcome.is_err(), fail_camera, "{outcome:?}");
    for file in devices {
        assert_eq!(Arc::strong_count(&file), 1);
    }
    result
}

#[tokio::test]
async fn t2826_display_and_camera_recover_independently() {
    tokio::time::timeout(std::time::Duration::from_secs(12), async {
        let (_daemon, stop) = watch::channel(false);
        let (mut original, trigger) = display((0, 0), stop.clone()).await;
        let ports = (original.video_port, original.input_port);
        let stale = original.tablet_tx.lease();
        let (next, _held) = cycle(
            async move {
                trigger.send(()).unwrap();
                original
                    .status
                    .wait_for(|s| matches!(s, DisplayState::Failed(_)))
                    .await
                    .unwrap();
                retire(original).await;
                display(ports, stop).await
            },
            false,
        )
        .await;
        let current = next.tablet_tx.lease();
        for fault in [true, false] {
            cycle(async { assert!(current.apply(|| ())) }, fault).await;
            assert_eq!(*next.status.borrow(), DisplayState::Running);
            assert!(current.apply(|| ()));
            assert!(!stale.apply(|| ()));
        }
        retire(next).await;
        assert!(!current.apply(|| ()));
    })
    .await
    .unwrap();
}
