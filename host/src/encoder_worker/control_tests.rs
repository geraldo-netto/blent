use super::*;
use std::future::Future;

#[tokio::test(start_paused = true)]
async fn t1494_idle_worker_has_no_timer_wakeups() {
    let mut echo = tokio::process::Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (output, _receiver) = output();
    let reader = receive(
        job(),
        echo.stdin.take().unwrap(),
        echo.stdout.take().unwrap(),
        output,
    );
    let polls = Arc::new(AtomicU64::new(0));
    let seen = polls.clone();
    let task = tokio::spawn(async move {
        let mut reader = std::pin::pin!(reader);
        std::future::poll_fn(|cx| {
            seen.fetch_add(1, Ordering::Relaxed);
            reader.as_mut().poll(cx)
        })
        .await
    });
    tokio::task::yield_now().await;
    let before = polls.load(Ordering::Relaxed);
    for _ in 0..100 {
        tokio::time::advance(Duration::from_millis(6)).await;
        tokio::task::yield_now().await;
    }
    let extra = polls.load(Ordering::Relaxed) - before;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    echo.wait().await.unwrap();
    assert_eq!(extra, 0, "idle reader polls over 600 ms");
}

async fn next_frame(
    producer: &mut crate::encoder::raw_tests::Producer,
    receiver: &mut crate::video_queue::VideoReceiver,
) -> crate::media::VideoPacket {
    assert_eq!(producer.command("frame 96"), 1);
    tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn t1494_requests_yield_real_keyframes_before_the_next_periodic_idr() {
    let mut producer = crate::encoder::raw_tests::Producer::new();
    let previous = producer.command("generation");
    let (output, mut receiver) = output();
    let refresh = output.refresh.clone();
    let (child, mut work) = spawn(
        job(),
        Path::new("/unused"),
        Some(producer.socket.clone()),
        output,
        (),
    )
    .unwrap();
    handshake(&mut producer, previous).await;
    assert!(next_frame(&mut producer, &mut receiver).await.is_idr);
    let mut timings = Vec::new();
    for _ in 0..7 {
        assert!(!next_frame(&mut producer, &mut receiver).await.is_idr);
        let start = std::time::Instant::now();
        refresh.request();
        let mut frames = 0;
        loop {
            frames += 1;
            if next_frame(&mut producer, &mut receiver).await.is_idr {
                break;
            }
            assert!(frames < 30, "keyframe request was lost");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        timings.push(start.elapsed().as_micros());
    }
    work.abort();
    let _ = (&mut work).await;
    assert!(child
        .retire(Duration::from_secs(1))
        .await
        .completion
        .is_complete());
    timings.sort_unstable();
    eprintln!("T1494 seven request-to-keyframe intervals (microseconds): {timings:?}");
}

#[tokio::test(start_paused = true)]
async fn t1494_control_wait_coalesces_early_requests_and_preserves_write_errors() {
    let requests = crate::media::KeyframeRequests::default();
    requests.request();
    requests.request();
    let (writer, mut sink) = tokio::io::duplex(1);
    let mut work = std::pin::pin!(write_controls(writer, &requests));
    let mut byte = [0];
    tokio::select! {
        result = &mut work => panic!("early control exit {result:?}"),
        result = sink.read_exact(&mut byte) => { result.unwrap(); },
    }
    assert_eq!(&byte, b"I");
    assert!(!requests.take());
    drop(sink);
    requests.request();
    assert!(work.await.is_err());
}
