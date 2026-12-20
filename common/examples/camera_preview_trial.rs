//! T2761 synthetic 720p benchmark. Reply only after the actual RGBA conversion.
use blent_config::camera::{CameraPreview, Lens};
use std::io::{Read, Write};

fn main() -> anyhow::Result<()> {
    let mut frame = vec![0; 1280 * 720 * 3 / 2];
    let mut input = std::io::stdin().lock();
    let mut reply = std::io::stdout().lock();
    while input.read(&mut frame[..1])? == 1 {
        input.read_exact(&mut frame[1..])?;
        let preview =
            CameraPreview::from_yuv420(Lens::Front, 1280, 720, &frame, std::time::Instant::now())?;
        let rgba = std::hint::black_box(preview.rgba());
        reply.write_all(&rgba[..4])?;
        reply.flush()?;
    }
    Ok(())
}
