//! Selection for one invitation. Rebuild from fresh endpoint capabilities on
//! each connection. Live invitations remain capped until both probes qualify.
use super::{bounds, Lens};
use anyhow::{ensure, Context, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mode {
    pub lens: Lens,
    pub size: (u32, u32),
    pub fps: u32,
}

impl Mode {
    fn validate(self) -> Result<()> {
        let (w, h) = self.size;
        ensure!(
            bounds::WIDTH.contains(&w)
                && bounds::HEIGHT.contains(&h)
                && bounds::even_dimension(w)
                && bounds::even_dimension(h),
            "Invalid camera size"
        );
        ensure!(
            (5..=60).contains(&self.fps),
            "Invalid requested camera rate"
        );
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Evidence {
    pub lens_qualified: bool,
    pub encoder_qualified: bool,
}

impl Evidence {
    fn ceiling(self) -> u32 {
        if self.lens_qualified && self.encoder_qualified {
            60
        } else {
            *bounds::FPS.end()
        }
    }
}

/// Each end advertises modes for this invitation. A missing offer is rejected.
/// An encoder refusal requires a fresh selection with the failed mode removed.
pub fn agree(request: Mode, offers: [&[Mode]; 3], evidence: Evidence) -> Result<Mode> {
    request.validate()?;
    for offer in offers {
        ensure!(
            (1..=256).contains(&offer.len()),
            "Missing or excessive camera capabilities"
        );
        for mode in offer {
            mode.validate()?;
        }
    }
    (5..=request.fps.min(evidence.ceiling()))
        .rev()
        .map(|fps| Mode { fps, ..request })
        .find(|mode| offers.iter().all(|offer| offer.contains(mode)))
        .context("No common camera rate for this lens and size")
}

#[cfg(test)]
mod tests {
    use super::*;
    const FAST: Mode = Mode {
        lens: Lens::Front,
        size: (1280, 720),
        fps: 60,
    };
    const NORMAL: Mode = Mode { fps: 30, ..FAST };
    const BOTH: &[Mode] = &[FAST, NORMAL];
    const PROVEN: Evidence = Evidence {
        lens_qualified: true,
        encoder_qualified: true,
    };

    #[test]
    fn t2760_fresh_intersection_on_reconnect_and_encoder_refusal() {
        assert_eq!(agree(FAST, [BOTH; 3], PROVEN).unwrap(), FAST);
        for endpoint in 0..3 {
            let mut offers = [BOTH; 3];
            offers[endpoint] = &[NORMAL];
            assert_eq!(agree(FAST, offers, PROVEN).unwrap(), NORMAL);
            offers[endpoint] = &[];
            assert!(agree(FAST, offers, PROVEN).is_err());
        }
        assert_eq!(agree(NORMAL, [BOTH; 3], PROVEN).unwrap(), NORMAL);
        assert!(agree(
            Mode {
                lens: Lens::Rear,
                ..FAST
            },
            [BOTH; 3],
            PROVEN
        )
        .is_err());
        assert!(agree(
            Mode {
                size: (640, 480),
                ..FAST
            },
            [BOTH; 3],
            PROVEN
        )
        .is_err());
    }

    #[test]
    fn t2760_invalid_offers_and_missing_lens_or_encoder_evidence() {
        for fps in (0..=128).chain([u32::MAX]) {
            let mode = Mode { fps, ..FAST };
            assert_eq!(
                agree(mode, [&[mode]; 3], PROVEN).is_ok(),
                (5..=60).contains(&fps)
            );
        }
        for size in [(0, 0), (1921, 1080), (320, 241), (u32::MAX, 720)] {
            assert!(agree(Mode { size, ..FAST }, [BOTH; 3], PROVEN).is_err());
        }
        assert!(agree(FAST, [&[FAST; 257]; 3], PROVEN).is_err());
        for lens in [true, false] {
            let gated = Evidence {
                lens_qualified: lens,
                encoder_qualified: !lens,
            };
            assert_eq!(agree(FAST, [BOTH; 3], gated).unwrap(), NORMAL);
        }
    }
}
