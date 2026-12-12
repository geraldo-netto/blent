//! Native media construction and transport availability for the desktop panels.
use blent_config::{audio::AudioController, camera::CameraBackend};

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    pub(crate) fn camera() -> Result<Box<dyn CameraBackend>, String> {
        blent::camera_control::Controller::new(blent::camera::run_controlled)
            .map(|controller| Box::new(controller) as Box<dyn CameraBackend>)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn audio() -> Result<Box<dyn AudioController>, String> {
        blent::audio_control::Controller::new(blent::audio::run)
            .map(|controller| Box::new(controller) as Box<dyn AudioController>)
            .map_err(|error| error.to_string())
    }

    pub(crate) use blent::audio::transport_capabilities as audio_transports;
    pub(crate) use blent::camera::transport_capabilities as camera_transports;
}

#[cfg(any(test, not(target_os = "linux")))]
mod unsupported {
    use super::*;
    use blent_config::{audio::Direction, connection::media::Transports};

    pub(crate) fn camera() -> Result<Box<dyn CameraBackend>, String> {
        Err("Camera backend is not implemented on this operating system".into())
    }

    pub(crate) fn audio() -> Result<Box<dyn AudioController>, String> {
        Err("Audio backend unavailable".into())
    }

    pub(crate) fn camera_transports() -> Transports {
        Transports::default()
    }

    pub(crate) fn audio_transports(_: Direction) -> Transports {
        Transports::default()
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::{audio, audio_transports, camera, camera_transports};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{audio, audio_transports, camera, camera_transports};

#[cfg(test)]
mod tests {
    use super::unsupported;
    use blent_config::audio::Direction;
    use blent_config::connection::media::Transports;

    #[test]
    fn t2142_unavailable_adapter_reports_no_media_transports_or_controllers() {
        assert_eq!(unsupported::camera_transports(), Transports::default());
        for direction in [Direction::Microphone, Direction::Speakers] {
            assert_eq!(
                unsupported::audio_transports(direction),
                Transports::default()
            );
        }
        assert_eq!(
            unsupported::camera().err().as_deref(),
            Some("Camera backend is not implemented on this operating system")
        );
        assert_eq!(
            unsupported::audio().err().as_deref(),
            Some("Audio backend unavailable")
        );
    }
}
