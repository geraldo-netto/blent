use super::*;
use std::task::{Wake, Waker};
use tokio::sync::Notify;

#[derive(Default)]
struct ObservedWake(Notify);
impl Wake for ObservedWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.notify_one();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn t2514_original_unix_socket_wakes_idle_pump_without_wire_input() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (native, mut peer) = tokio::net::UnixStream::pair().unwrap();
    let connect: Connect = Box::pin(async move { Ok(vec![Box::new(native) as Box<dyn Stream>]) });
    let mut rig = Rig::new();
    let mut bridges = Bridges::new(16, Duration::from_secs(1)).unwrap();
    let lease = register(&mut bridges, &mut rig, Resource::Camera, connect);
    admit(&mut bridges, &mut rig, &lease);

    let observed = Arc::new(ObservedWake::default());
    let owner = Waker::from(observed.clone());
    let mut cx = Context::from_waker(&owner);
    assert!(bridges.poll(&mut rig.host, &mut cx).is_pending());
    peer.write_all(&[41, 42, 43]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), observed.0.notified())
        .await
        .expect("original native source wake reaches the link");
    assert!(matches!(
        bridges.poll(&mut rig.host, &mut cx),
        Poll::Ready(Ok(()))
    ));
    dispatch(&mut bridges, &mut rig, 3);
    assert_eq!(rig.received, vec![(Channel::Camera, vec![41, 42, 43])]);
    bridges.disconnect(&mut rig.host).unwrap();
    let eof = tokio::time::timeout(Duration::from_secs(1), peer.read(&mut [0]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(eof, 0);
}

#[tokio::test(start_paused = true)]
async fn t2514_idle_consumer_wakes_for_its_original_deadline() {
    let (connect, probe) = connector(1, false, false);
    probe.sockets[0].lock().unwrap().blocked = true;
    let mut rig = Rig::new();
    let mut bridges = Bridges::new(16, Duration::from_secs(1)).unwrap();
    let lease = register(&mut bridges, &mut rig, Resource::Camera, connect);
    admit(&mut bridges, &mut rig, &lease);
    rig.peer.offer(Channel::Camera, vec![1, 2, 3]).unwrap();
    dispatch(&mut bridges, &mut rig, 3);

    let observed = Arc::new(ObservedWake::default());
    let owner = Waker::from(observed.clone());
    let mut cx = Context::from_waker(&owner);
    assert!(bridges.poll(&mut rig.host, &mut cx).is_pending());
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::timeout(Duration::from_secs(1), observed.0.notified())
        .await
        .expect("original consumer deadline wakes its owner");
    assert!(matches!(
        bridges.poll(&mut rig.host, &mut cx),
        Poll::Ready(Ok(()))
    ));
    assert!(!rig.host.current(&lease));
    assert_eq!(probe.socket_drops.load(Ordering::SeqCst), 1);
    assert!(probe.sockets[0].lock().unwrap().output.is_empty());
}

#[tokio::test]
async fn t2514_original_pending_source_is_retried_after_queue_retirement() {
    let (connect, probe) = connector(1, false, false);
    let mut rig = Rig::new();
    let mut bridges = Bridges::new(16, Duration::from_secs(1)).unwrap();
    let lease = register(&mut bridges, &mut rig, Resource::Camera, connect);
    admit(&mut bridges, &mut rig, &lease);
    rig.host
        .offer(&lease, Channel::Camera, vec![7; 4096].into())
        .unwrap();
    supply(&probe.sockets[0], [31, 32]);

    assert!(poll(&mut bridges, &mut rig).is_pending());
    assert!(probe.sockets[0].lock().unwrap().input.is_empty());
    assert!(poll(&mut bridges, &mut rig).is_pending());
    dispatch(&mut bridges, &mut rig, 3);
    dispatch(&mut bridges, &mut rig, 4);
    assert!(matches!(poll(&mut bridges, &mut rig), Poll::Ready(Ok(()))));
    dispatch(&mut bridges, &mut rig, 5);
    let bytes: Vec<_> = rig
        .received
        .into_iter()
        .flat_map(|(channel, bytes)| {
            assert_eq!(channel, Channel::Camera);
            bytes
        })
        .collect();
    assert_eq!(bytes, [vec![7; 4096], vec![31, 32]].concat());
}

#[tokio::test]
async fn t2632_full_producer_read_reuses_allocation_after_final_wire_flush() {
    let (connect, probe) = connector(1, false, false);
    let mut rig = Rig::new();
    let mut bridges = Bridges::new(3, Duration::from_secs(1)).unwrap();
    let lease = register(&mut bridges, &mut rig, Resource::Camera, connect);
    admit(&mut bridges, &mut rig, &lease);

    supply(&probe.sockets[0], [1, 2, 3]);
    assert!(matches!(poll(&mut bridges, &mut rig), Poll::Ready(Ok(()))));
    dispatch(&mut bridges, &mut rig, 3);
    assert_eq!(rig.received, vec![(Channel::Camera, vec![1, 2, 3])]);

    supply(&probe.sockets[0], [4, 5, 6]);
    let (result, observed) = crate::allocation_probe::measure(|| poll(&mut bridges, &mut rig));
    assert!(matches!(result, Poll::Ready(Ok(()))));
    assert_eq!(
        observed.allocations, 0,
        "T2632 full scratch should return after final flush"
    );
    dispatch(&mut bridges, &mut rig, 4);
    assert_eq!(
        rig.received,
        vec![
            (Channel::Camera, vec![1, 2, 3]),
            (Channel::Camera, vec![4, 5, 6])
        ]
    );
}
