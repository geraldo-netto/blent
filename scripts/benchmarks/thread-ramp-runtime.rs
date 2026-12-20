//! T600: production queue/storage with a paced synthetic loopback consumer.
//! Excludes full daemon, capture, encoder, Android, and control-plane tasks.
mod native_measurement;
use blent::{media, video_queue};
use native_measurement::{elapsed_ns, resource_usage, timeval_us};
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

fn receiver(listener: std::net::TcpListener, start: Instant) -> Vec<u64> {
    let (mut socket, _) = listener.accept().unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut bytes = vec![0; 65536];
    let mut rows = Vec::new();
    for index in 0u32..360 {
        socket.read_exact(&mut bytes).unwrap();
        assert_eq!(u32::from_be_bytes(bytes[..4].try_into().unwrap()), index);
        assert!(bytes[12..].iter().all(|byte| *byte == 0x5a));
        let sent = u64::from_be_bytes(bytes[4..12].try_into().unwrap());
        if (60..300).contains(&index) { rows.push(elapsed_ns(start) - sent); }
    }
    rows
}

fn producer(sender: video_queue::VideoSender, start: Instant) {
    let generation = Arc::new(std::sync::atomic::AtomicBool::new(true));
    for index in 0u32..360 {
        let target = start + Duration::from_nanos(index as u64 * 1_000_000_000 / 60);
        std::thread::sleep(target.saturating_duration_since(Instant::now()));
        let mut bytes = vec![0x5a; 65536];
        bytes[..4].copy_from_slice(&index.to_be_bytes());
        bytes[4..12].copy_from_slice(&(elapsed_ns(start)).to_be_bytes());
        let packet = media::VideoPacket { data: bytes.into(), seq:index, is_idr:true,
            codec_config:None, generation:generation.clone() };
        assert!(sender.send(packet).is_ok());
    }
}

async fn transfer(address: std::net::SocketAddr, mut rx: video_queue::VideoReceiver) {
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket.set_nodelay(true).unwrap();
    for _ in 0..360 {
        let packet = rx.recv().await.unwrap();
        socket.write_all(&packet.data).await.unwrap();
    }
}

fn main() {
    let workers: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    assert!((1..=32).contains(&workers));
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(workers).enable_all().build().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, rx) = video_queue::channel(video_queue::QUEUE_PACKETS, Default::default(), Duration::ZERO);
    let before = resource_usage(libc::RUSAGE_SELF);
    let start = Instant::now() + Duration::from_millis(50);
    let reader = std::thread::spawn(move || receiver(listener, start));
    let producer = std::thread::spawn(move || producer(sender, start));
    runtime.block_on(async { tokio::spawn(transfer(address, rx)).await.unwrap(); });
    producer.join().unwrap();
    let rows = reader.join().unwrap();
    let after = resource_usage(libc::RUSAGE_SELF);
    println!("{}", serde_json::json!({"workers":workers, "latency_ns":rows,
        "cpu_us":timeval_us(after.ru_utime)+timeval_us(after.ru_stime)-timeval_us(before.ru_utime)-timeval_us(before.ru_stime),
        "voluntary_switches":after.ru_nvcsw-before.ru_nvcsw,
        "involuntary_switches":after.ru_nivcsw-before.ru_nivcsw,
        "rss_peak_kib":after.ru_maxrss,"frames":360,"measured_frames":240}));
}
