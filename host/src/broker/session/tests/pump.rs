use super::*;
use crate::broker::pump::Pump;
use blent_config::connection::endpoint::Endpoint as Contract;

#[tokio::test]
async fn t878_large_requested_block_adapts_to_small_negotiated_window() {
    let mut rig = Rig::new();
    let lease = rig.admit(Resource::Camera);
    let io = Arc::new(Mutex::new(Io {
        input: VecDeque::from(*b"x"),
        quantum: 7,
        ..Default::default()
    }));
    let mut pump = Pump::new(
        Script(io.clone()),
        lease.clone(),
        Channel::Camera,
        65536,
        Duration::from_secs(1),
    )
    .unwrap();
    let mut endpoint = rig.host.endpoint(&lease, Channel::Camera);
    assert_eq!(endpoint.identity(), (&lease, Channel::Camera));
    assert!(
        matches!(
            pump.poll(
                &mut Context::from_waker(std::task::Waker::noop()),
                &mut endpoint
            ),
            Poll::Ready(Ok(()))
        ),
        "T878 one byte cannot enter small negotiated window when block allocation is larger"
    );
    assert!(io.lock().unwrap().input.is_empty());
    let frame = rig
        .host
        .transport()
        .unwrap()
        .multiplexer()
        .next_frame()
        .unwrap()
        .unwrap();
    assert_eq!(frame.bytes, b"x");
    rig.host
        .transport()
        .unwrap()
        .multiplexer()
        .finish(true)
        .unwrap();
}

#[tokio::test]
async fn t878_session_adapter_keeps_exact_consumer_and_channel_authority() {
    let mut rig = Rig::new();
    let lease = rig.admit(Resource::Camera);
    assert!(!rig.host.endpoint(&lease, Channel::Control).active());
    assert!(!rig.host.endpoint(&lease, Channel::Management).active());
    rig.peer.offer(Channel::Camera, b"input".to_vec()).unwrap();
    rig.pump(1).unwrap();
    let mut endpoint = rig.host.endpoint(&lease, Channel::Camera);
    let read = endpoint.read(16).unwrap().unwrap();
    assert_eq!(endpoint.segment(read, 0).unwrap(), b"input");
    endpoint.consumed(read).unwrap();
    assert!(endpoint.consumed(read).is_err());
    rig.host.cancel(&lease, Reason::Requested).unwrap();
    assert!(!rig.host.endpoint(&lease, Channel::Camera).active());
}

#[tokio::test]
async fn t1606_display_pump_transfers_both_directions_across_repeated_window_turnover() {
    let mut rig = Rig::new();
    rig.io.lock().unwrap().quantum = 4096;
    let lease = rig.admit(Resource::DisplaySession);
    let io = Arc::new(Mutex::new(Io {
        quantum: 1024,
        ..Default::default()
    }));
    let mut pump = Pump::new(
        Script(io.clone()),
        lease.clone(),
        Channel::Display,
        65536,
        Duration::from_secs(1),
    )
    .unwrap();
    for value in 0..16 {
        let remote = vec![value; 1024];
        let local = vec![value + 16; 1024];
        rig.peer.offer(Channel::Display, remote.clone()).unwrap();
        rig.pump(3).unwrap();
        io.lock().unwrap().input.extend(&local);
        let mut endpoint = rig.host.endpoint(&lease, Channel::Display);
        let mut cx = Context::from_waker(std::task::Waker::noop());
        assert!(
            matches!(pump.poll(&mut cx, &mut endpoint), Poll::Ready(Ok(()))),
            "T2721 the complete write and flush settle in the first ready poll"
        );
        assert_eq!(std::mem::take(&mut io.lock().unwrap().output), remote);
        assert!(
            pump.poll(&mut cx, &mut endpoint).is_pending(),
            "T2721 the idle follow-up has no work to report"
        );
        assert!(io.lock().unwrap().output.is_empty());
        rig.pump(3).unwrap();
        let mut decoded = Vec::new();
        for (channel, frame) in rig.received.drain(..) {
            assert_eq!(channel, Channel::Display);
            decoded.extend(frame);
        }
        assert_eq!(decoded, local);
    }
    assert!(rig.host.current(&lease));
}
