// Own the exact producer child through errors and panics before settlement.
struct BenchmarkProducer(std::process::Child);
impl Drop for BenchmarkProducer {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn benchmark_encoder(
    input: &shared::Input,
    width: u32,
    height: u32,
    fps: u32,
    workers: u32,
) -> anyhow::Result<Encoder> {
    let backing = match input {
        shared::Input::Fifo { .. } => Backing::Private,
        shared::Input::Shared(_) => Backing::Shared,
    };
    Encoder::with_device(
        "libx264",
        (width, height),
        backing,
        fps,
        60000,
        18,
        workers,
        "/dev/dri/renderD128",
    )
}

// Keep packet ownership through the optional write. The timed interval ends
// once production submission and draining yield the single replay packet.
fn benchmark_packet(
    encoder: &mut Encoder,
    input: &shared::Input,
    force: bool,
) -> anyhow::Result<ffmpeg_next::Packet> {
    encoder.submit_input(input, force)?;
    let mut packet = None;
    encoder.drain(|next| {
        anyhow::ensure!(packet.is_none(), "multiple replay packets per frame");
        packet = Some(next);
        Ok(())
    })?;
    packet.context("missing synchronous replay packet")
}

// Appended inside an exact copy of encoder.rs, so private production entry
// points can be measured without widening the production API.
pub fn benchmark(args: &[String]) -> anyhow::Result<()> {
    use std::io::Write;
    use std::io::{BufRead, BufReader};
    use std::os::fd::FromRawFd;
    use std::process::Stdio;
    anyhow::ensure!(
        (8..=9).contains(&args.len()),
        "invalid shared encoder replay arguments"
    );
    let (width, height, frames, conversion_workers, encoder_workers): (u32, u32, usize, u32, u32) = (
        args[2].parse()?,
        args[3].parse()?,
        args[4].parse()?,
        args[5].parse()?,
        args[6].parse()?,
    );
    validate_replay_workers(conversion_workers, encoder_workers)?;
    let fps = 60;
    let warmup = 60;
    let cooldown = 60;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("capture.fifo");
    let native = std::ffi::CString::new(path.to_str().unwrap())?;
    assert_eq!(unsafe { libc::mkfifo(native.as_ptr(), 0o600) }, 0);
    let (parent, child) = crate::raw_socket::Socket::pair()?;
    let mut command = tokio::process::Command::new(&args[0]);
    command.arg(&args[1]).arg(&path).args([
        width.to_string(),
        height.to_string(),
        (frames + warmup + cooldown).to_string(),
        fps.to_string(),
        conversion_workers.to_string(),
    ]);
    child.attach(&mut command)?;
    command.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut producer = BenchmarkProducer(command.as_std_mut().spawn()?);
    // Drop the command too: its pre_exec closure owns the child endpoint.
    drop(command);
    drop(child);
    let socket = (args[1] == "shared").then_some(parent);
    // Each replay creates a private socket pair and a single producer.
    let mut input = shared::Input::open_with_nonce(&path, socket, (width, height), 4, 1)?;
    let stop = StopSignal::new()?;
    let mut encoder = benchmark_encoder(&input, width, height, fps, encoder_workers)?;
    let mut rows = Vec::new();
    let mut encoded = Vec::new();
    let mut usb = args
        .get(8)
        .map(|fd| unsafe { std::net::TcpStream::from_raw_fd(fd.parse().unwrap()) });
    for line in BufReader::new(producer.0.stdout.take().unwrap()).lines() {
        let line = line?;
        let fields: Vec<u64> = line
            .split_whitespace()
            .map(|v| v.parse().unwrap())
            .collect();
        assert!(input.read(&mut encoder.frame, &stop)?);
        let input_ready = crate::native_measurement::clock_ns(libc::CLOCK_MONOTONIC);
        let packet = benchmark_packet(&mut encoder, &input, fields[0] % fps as u64 == 0)?;
        let packet_ready = crate::native_measurement::clock_ns(libc::CLOCK_MONOTONIC);
        let payload = packet
            .data()
            .filter(|data| !data.is_empty())
            .context("empty replay packet")?;
        if let Some(connection) = usb.as_mut() {
            benchmark_send(connection, fields[0] as u32 + 1, payload)?;
        }
        encoded.extend_from_slice(payload);
        if (warmup as u64..(warmup + frames) as u64).contains(&fields[0]) {
            rows.push(serde_json::json!({"sequence": fields[0], "capture_ns": fields[1],
                "converted_ns": fields[2], "input_ready_ns": input_ready, "packet_ready_ns": packet_ready,
                "bytes": payload.len()}));
        }
    }
    // The producer closes its timestamp pipe, then waits for these owners to
    // release the socket; this keeps the last queued shared frame readable.
    drop(encoder);
    drop(input);
    assert!(producer.0.wait()?.success());
    assert_eq!(rows.len(), frames);
    if let Some(connection) = usb.as_mut() {
        connection.write_all(&2u32.to_be_bytes())?;
    }
    let prefix = &encoded[..encoded.len().min(64 * 1024)];
    let effective = blent_config::encoder_workers::effective_x264(prefix);
    std::fs::write(&args[7], encoded)?;
    println!(
        "{}",
        serde_json::json!({"frames": rows, "codec_version": ffmpeg_next::codec::version(),
        "configuration": ffmpeg_next::codec::configuration(), "mode":args[1], "width":width,
        "height":height,"fps":fps,"conversion_workers_requested":conversion_workers,
        "encoder_workers_requested":encoder_workers,"encoder_workers_effective":effective})
    );
    Ok(())
}

fn validate_replay_workers(conversion: u32, encoder: u32) -> anyhow::Result<()> {
    anyhow::ensure!(
        (1..=128).contains(&conversion),
        "invalid conversion worker count"
    );
    anyhow::ensure!(
        encoder > 0,
        "replay requires an explicit positive encoder worker count"
    );
    blent_config::encoder_workers::validate(encoder)?;
    Ok(())
}

fn benchmark_send(
    connection: &mut std::net::TcpStream,
    sequence: u32,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::io::{IoSlice, Write};
    let mut header = [0u8; 12];
    header[4..8].copy_from_slice(&sequence.to_be_bytes());
    header[8..12].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
    let mut slices = [IoSlice::new(&header), IoSlice::new(bytes)];
    let mut remaining = &mut slices[..];
    // Match production's vectored frame write while retaining replay framing.
    while !remaining.is_empty() {
        let count = connection.write_vectored(remaining)?;
        if count == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        IoSlice::advance_slices(&mut remaining, count);
    }
    Ok(())
}
