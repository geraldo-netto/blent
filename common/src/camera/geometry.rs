//! Capture and encoded dimensions reported by the admitted tablet camera.
use super::bounds;
use anyhow::{ensure, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub capture: (u16, u16),
    pub output: (u16, u16),
}

impl Geometry {
    pub fn decode(bytes: [u8; 8]) -> Result<Self> {
        let [a, b, c, d, e, f, g, h] = bytes;
        let capture = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
        let output = (u16::from_be_bytes([e, f]), u16::from_be_bytes([g, h]));
        for (w, h) in [capture, output] {
            validate_dimensions(w.into(), h.into())?;
        }
        ensure!(
            u32::from(capture.0) * u32::from(output.1)
                == u32::from(capture.1) * u32::from(output.0),
            "camera scaling changed the aspect ratio"
        );
        Ok(Self { capture, output })
    }
}

pub(super) fn validate_dimensions(width: u32, height: u32) -> Result<()> {
    ensure!(
        bounds::WIDTH.contains(&width),
        "camera width must be 160–1920"
    );
    ensure!(
        bounds::HEIGHT.contains(&height),
        "camera height must be 120–1080"
    );
    ensure!(
        bounds::even_dimension(width) && bounds::even_dimension(height),
        "camera dimensions must be even"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(values: [u16; 4]) -> [u8; 8] {
        let mut bytes = [0; 8];
        let (chunks, _) = bytes.as_chunks_mut::<2>();
        for (out, value) in chunks.iter_mut().zip(values) {
            *out = value.to_be_bytes();
        }
        bytes
    }

    #[test]
    fn t1830_capture_and_output_have_independent_bounds_and_shared_aspect() {
        for (source, output) in [
            ((640, 360), (320, 180)),
            ((640, 360), (960, 540)),
            ((640, 480), (640, 480)),
        ] {
            let geometry =
                Geometry::decode(wire([source.0, source.1, output.0, output.1])).unwrap();
            assert_eq!(
                geometry,
                Geometry {
                    capture: source,
                    output
                }
            );
        }
        for i in 0..4 {
            for invalid in [0, 119, 161, 1921, u16::MAX] {
                let mut dimensions = [640, 360, 800, 450];
                dimensions[i] = invalid;
                assert!(Geometry::decode(wire(dimensions)).is_err());
            }
        }
        assert!(Geometry::decode(wire([640, 480, 800, 450])).is_err());
    }
}
