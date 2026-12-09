//! Only a unique active RandR output with the owned EVDI EDID may replace the pointer.
use super::X;
use anyhow::Result;
use x11rb::protocol::{
    randr::{Connection, ConnectionExt as _, SetConfig},
    xproto::{AtomEnum, Rectangle},
};

#[derive(Default)]
pub(super) struct Target {
    owned: Option<Rectangle>,
    other: Vec<Rectangle>,
}

fn contains(r: Rectangle, x: i16, y: i16) -> bool {
    let dx = i32::from(x) - i32::from(r.x);
    let dy = i32::from(y) - i32::from(r.y);
    (0..i32::from(r.width)).contains(&dx) && (0..i32::from(r.height)).contains(&dy)
}

impl Target {
    pub(super) fn contains(&self, x: i16, y: i16) -> bool {
        self.owned.is_some_and(|r| contains(r, x, y))
            && !self.other.iter().any(|&r| contains(r, x, y))
    }

    pub(super) fn read(c: &X, root: u32, atom: u32, edid: &[u8]) -> Result<Self> {
        let config = c.randr_get_screen_resources_current(root)?.reply()?;
        let mut target = Self::default();
        for output in config.outputs {
            let info = c
                .randr_get_output_info(output, config.config_timestamp)?
                .reply()?;
            anyhow::ensure!(info.status == SetConfig::SUCCESS, "RandR topology changed");
            if info.crtc == 0 || info.connection != Connection::CONNECTED {
                continue;
            }
            let crtc = c
                .randr_get_crtc_info(info.crtc, config.config_timestamp)?
                .reply()?;
            anyhow::ensure!(crtc.status == SetConfig::SUCCESS, "RandR geometry changed");
            let rect = Rectangle {
                x: crtc.x,
                y: crtc.y,
                width: crtc.width,
                height: crtc.height,
            };
            if matches_output(c, output, atom, edid)? {
                if target.owned.replace(rect).is_some() {
                    return Ok(Self::default());
                }
            } else {
                target.other.push(rect);
            }
        }
        Ok(target)
    }
}
fn matches_output(c: &X, output: u32, atom: u32, edid: &[u8]) -> Result<bool> {
    let p = c
        .randr_get_output_property(
            output,
            atom,
            AtomEnum::INTEGER,
            0,
            edid.len().div_ceil(4) as u32,
            false,
            false,
        )?
        .reply()?;
    Ok(p.format == 8 && p.bytes_after == 0 && p.data == edid)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t2124_excludes_unowned_overlapping_outputs_and_outside_edges() {
        let rect = Rectangle {
            x: -200,
            y: 40,
            width: 300,
            height: 200,
        };
        let owned = Target {
            owned: Some(rect),
            other: vec![Rectangle {
                x: 0,
                y: 0,
                width: 500,
                height: 300,
            }],
        };
        for x in [-201, -200, -1, 0, 99, 100, i16::MIN, i16::MAX] {
            for y in [39, 40, 239, 240, i16::MIN, i16::MAX] {
                assert_eq!(
                    owned.contains(x, y),
                    (-200..0).contains(&x) && (40..240).contains(&y)
                );
                assert!(!Target::default().contains(x, y));
            }
        }
    }
}
