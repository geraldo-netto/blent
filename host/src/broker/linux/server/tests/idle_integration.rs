//! Hosted integration: actual private IPC, an owned inventory child and optional TLS link.
use super::*;

async fn inspection(remote: &AsyncSocket, request: u64, command: Command) -> (usize, u64) {
    remote
        .send(&Message::Control { request, command }, &[])
        .await
        .unwrap();
    for count in 1..=1602 {
        let packet = response(remote).await;
        let Message::Report {
            request: original,
            notice,
        } = packet
        else {
            panic!("unexpected inspection reply");
        };
        assert_eq!(original, request);
        if let Notice::End { revision } = notice {
            return (count, revision);
        }
    }
    panic!("inspection exceeded capacity")
}

async fn sample(remote: &AsyncSocket) -> usize {
    let (full, revision) = inspection(remote, 1, Command::Inspect).await;
    assert!(full >= 3);
    for id in 2..=5 {
        assert_eq!(
            inspection(remote, id, Command::Refresh { revision }).await,
            (1, revision)
        );
    }
    full
}

async fn measure(fixture: &mut Fixture, remote: &AsyncSocket) {
    let server = &mut fixture.server;
    let links = server.links.len();
    idle_inventory::count_helper_calls(&server.settings.helper);
    server.inventory_observed = false;
    server.next_inventory = Instant::now();
    server.settings.polling = crate::broker::polling::ServerIntervals::new(60_000, 100).unwrap();
    let full = tokio::select! {
        result = server.run() => panic!("unexpected dispatcher exit: {result:?}"),
        full = bounded(sample(remote)) => full,
    };
    // Settle the first helper before observing quiescence.
    bounded(async {
        while server.inventory.is_some() {
            server.scan().unwrap();
            tokio::task::yield_now().await;
        }
    })
    .await;
    let wakes = idle_wake::observe_wakes(server, Duration::from_millis(600)).await;
    let calls = std::fs::read_to_string(server.settings.helper.with_extension("calls")).unwrap();
    assert_eq!(calls.lines().count(), 1);
    assert_eq!(wakes, 0);
    assert_eq!(server.link_pool.active(), links);
    println!("T1605 {links} links: 1 inventory spawn, {full} initial reply records, 4 records for 4 unchanged refreshes, {wakes} dispatcher wakes in 600 ms");
}

#[tokio::test]
async fn t1605_connected_client_without_link_observes_only_due_work() {
    let mut fixture = Fixture::new().await;
    let (_id, remote) = fixture.client().await;
    measure(&mut fixture, &remote).await;
    fixture
        .server
        .shutdown(Duration::from_secs(5))
        .await
        .unwrap();
    fixture.finish().await;
}

#[tokio::test]
async fn t1605_authenticated_link_stays_owned_across_snapshot_and_idle_observation() {
    let mut fixture = tls::authenticated().await;
    let original = fixture.fixture.server.links[&fixture.id].completion.clone();
    measure(&mut fixture.fixture, &fixture.remote).await;
    assert!(!original.is_complete());
    fixture
        .fixture
        .server
        .shutdown(Duration::from_secs(5))
        .await
        .unwrap();
    assert!(original.is_complete());
    assert_eq!(fixture.fixture.server.link_pool.active(), 0);
    drop(fixture.tablet);
    fixture.fixture.finish().await;
}
