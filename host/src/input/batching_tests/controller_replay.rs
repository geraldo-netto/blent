//! T1504: replay two contacts plus render acknowledgements through the real
//! WebSocket controller and T406 byte-recording input device on one test thread.
use super::{recorded_touch, touch_devices, ControllerTouch};
use crate::allocation_probe::{cpu_ns, measure_async};
use crate::input::*;
use blent_config::host_activity::Publication;

fn frames() -> Vec<Message> {
    let mut frames = Vec::new();
    for seq in 0..128 {
        for action in [0, 2, 1] {
            for slot in 0..2 {
                frames.push(Message::text(format!(r#"{{"type":"touch","x":10,"y":20,"pressure":30,"action":{action},"slot":{slot}}}"#)));
            }
        }
        for seq in [seq * 2, seq * 2 + 1] {
            frames.push(Message::text(format!(
                r#"{{"type":"rendered","seq":{seq},"decode_us":10,"decoder":"fixture"}}"#
            )));
        }
    }
    frames
}

#[tokio::test]
async fn t1504_two_contact_and_render_ack_replay_preserves_every_input_frame() {
    let sink = Arc::new(ControllerTouch(std::sync::Mutex::new(touch_devices())));
    let controllers = Arc::new(Controllers::new(sink.clone()));
    let (published, source) = watch::channel(Publication::Pending);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut pending = PendingInput::new(socket);
        pending.activity = Some(source);
        handle_connection(
            pending,
            InputConfig::default(),
            None,
            watch::channel(false).0,
            crate::input::feedback::Feedback::default(),
            controllers,
            Arc::new(tokio::sync::Notify::new()),
        )
        .await
        .unwrap();
    });
    let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
        .await
        .unwrap();
    assert!(client.next().await.unwrap().unwrap().is_text());
    let frames = frames();
    let count = frames.len();
    let start = cpu_ns();
    let (_, cost) = measure_async(async {
        for frame in frames {
            client.feed(frame).await.unwrap();
        }
        client.send(Message::Ping(vec![42].into())).await.unwrap();
        assert!(client.next().await.unwrap().unwrap().is_pong());
    })
    .await;
    let cpu = cpu_ns() - start;
    client.close(None).await.unwrap();
    server.await.unwrap();
    drop(published);
    let frames = recorded_touch(&sink.0.lock().unwrap());
    let syncs = frames.iter().filter(|e| **e == (0, 0, 0)).count();
    println!("T1504 {count} messages, {syncs} touch commits, {} allocations, {} reallocations, {cpu} thread CPU ns", cost.allocations, cost.reallocations);
    assert_eq!(syncs, 768);
    assert!(
        cost.allocations <= 3 * count as u64,
        "redundant controller allocations"
    );
}
