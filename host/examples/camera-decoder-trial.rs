//! T2809 benchmark: run the production webcam decoder trials on this host and
//! print each measurement plus the Auto and Hardware choices. No camera devices.
//! Usage: camera-decoder-trial [WIDTH HEIGHT FPS]
#[cfg(target_os = "linux")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    use blent::camera::probe;
    use blent_config::camera::{
        decoding::{self, DecoderCapabilities, DecoderPreference},
        CameraProfile,
    };
    let numbers: Vec<u32> = std::env::args()
        .skip(1)
        .map(|value| value.parse())
        .collect::<Result<_, _>>()?;
    let mut profile = CameraProfile::default();
    if let [width, height, fps] = numbers[..] {
        (profile.width, profile.height, profile.fps) = (width, height, fps);
    }
    profile.validate()?;
    let hardware = probe::Vaapi.hardware().unwrap_or_default();
    let ffmpeg = std::path::Path::new("ffmpeg");
    let trials = probe::decoder_trials(ffmpeg, &profile, &hardware).await?;
    let fps = blent_config::camera::rates::offer(profile.fps);
    let software = trials[0]
        .result
        .as_ref()
        .ok()
        .map(|(_, output)| output.clone());
    for trial in &trials {
        match &trial.result {
            Ok((measurement, output)) => println!(
                "{} | {:?} | matches software: {}",
                trial.decoder.label(),
                measurement,
                software.as_ref() == Some(output)
            ),
            Err(error) => println!("{} | failed: {error}", trial.decoder.label()),
        }
    }
    for preference in [DecoderPreference::Auto, DecoderPreference::Hardware] {
        println!("{}", decoding::choose(preference, fps, &trials).summary());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("camera-decoder-trial requires the Linux camera backend");
    std::process::exit(2);
}
