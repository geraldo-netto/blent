//! Count wakes of the authenticated media future on an isolated Tokio clock.
use super::*;
use futures_util::task::{waker_ref, ArcWake};

#[derive(Default)]
struct Wakes(AtomicUsize);

impl ArcWake for Wakes {
    fn wake_by_ref(me: &Arc<Self>) {
        me.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[tokio::test]
async fn t1773_idle_media_only_wakes_for_work() {
    let (mut connection, link) = verified().await.prepared();
    let native = connection.completion();
    let mut bridges = Bridges::new(4096, Duration::from_secs(5)).unwrap();
    let (commands, mut input) = mpsc::channel(1);
    let (output, _events) = mpsc::channel(4);
    tokio::time::pause();
    let wakes = Arc::new(Wakes::default());
    let waker = waker_ref(&wakes);
    let mut cx = PollContext::from_waker(&waker);
    {
        let mut running = Box::pin(media(
            &mut connection,
            &mut bridges,
            &mut input,
            &output,
            Instant::now(),
            AdmissionTimeout::default(),
        ));
        assert!(running.as_mut().poll(&mut cx).is_pending());
        let mut observed = 0;
        for _ in 0..30 {
            tokio::time::advance(Duration::from_millis(20)).await;
            tokio::task::yield_now().await;
            let count = wakes.0.swap(0, Ordering::Relaxed);
            observed += count;
            if count > 0 {
                assert!(running.as_mut().poll(&mut cx).is_pending());
            }
        }
        assert_eq!(observed, 0, "T1773 idle media wakes over 600 ms");
        drop(commands);
        assert!(wakes.0.load(Ordering::Relaxed) > 0);
        assert!(matches!(
            running.as_mut().poll(&mut cx),
            Poll::Ready(Err(_))
        ));
    }
    assert!(!native.is_complete());
    connection.retire().await.unwrap();
    assert!(native.is_complete());
    drop(link);
}

#[tokio::test]
async fn t1773_offer_wakes_idle_link_then_expires_on_its_own_deadline() {
    let (mut connection, _link) = verified().await.prepared();
    let mut bridges = Bridges::new(4096, Duration::from_secs(5)).unwrap();
    let (commands, mut input) = mpsc::channel(1);
    let (output, mut events) = mpsc::channel(4);
    tokio::time::pause();
    let origin = Instant::now();
    let running = media(
        &mut connection,
        &mut bridges,
        &mut input,
        &output,
        origin,
        AdmissionTimeout::new(7).unwrap(),
    );
    let observe = async {
        tokio::time::sleep(Duration::from_millis(52)).await;
        let sent = Instant::now();
        commands
            .send(display(Box::pin(std::future::pending())))
            .await
            .ok()
            .unwrap();
        let Event::Registered { result, .. } = events.recv().await.unwrap() else {
            panic!("missing registration");
        };
        let lease = result.unwrap();
        let Event::State(closing, State::Closing) = events.recv().await.unwrap() else {
            panic!("missing expiry");
        };
        assert_eq!(closing, lease);
        assert!((7..=8).contains(&sent.elapsed().as_millis()));
    };
    tokio::select! {
        result = running => panic!("unexpected media exit {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(1), observe) => result.unwrap(),
    }
    bridges.disconnect(connection.session()).unwrap();
    connection.retire().await.unwrap();
}
