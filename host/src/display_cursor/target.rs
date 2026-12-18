//! Cursor scope is anchored to a unique active RandR output with the owned EVDI EDID.
use super::X;
use anyhow::Result;
use x11rb::errors::ReplyError;
use x11rb::protocol::{
    randr::{Connection, ConnectionExt as _, SetConfig},
    xproto::{AtomEnum, Rectangle},
    ErrorKind,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Area {
    Tablet,
    Desktop,
    Standby,
}

impl Area {
    pub(super) fn may_show(self, target: &Target) -> bool {
        self != Self::Standby && target.identified()
    }

    pub(super) fn includes(self, target: &Target, x: i16, y: i16) -> bool {
        self.may_show(target) && (self == Self::Desktop || target.contains(x, y))
    }
}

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
    pub(super) fn identified(&self) -> bool {
        self.owned.is_some()
    }

    /// Returns true when the snapshot has settled.
    pub(super) fn refresh(&mut self, snapshot: Result<Option<Self>>) -> Result<bool> {
        let next = match snapshot {
            Err(error) if vanished(&error) => None,
            result => result?,
        };
        let settled = next.is_some();
        *self = next.unwrap_or_default();
        Ok(settled)
    }

    pub(super) fn contains(&self, x: i16, y: i16) -> bool {
        self.owned.is_some_and(|r| contains(r, x, y))
            && !self.other.iter().any(|&r| contains(r, x, y))
    }

    /// An incomplete layout returns None. A stable layout with no match is an empty target.
    pub(super) fn read(c: &X, root: u32, atom: u32, edid: &[u8]) -> Result<Option<Self>> {
        let config = c.randr_get_screen_resources_current(root)?.reply()?;
        let mut target = Self::default();
        for output in config.outputs {
            let info = c
                .randr_get_output_info(output, config.config_timestamp)?
                .reply()?;
            if !current(info.status)? {
                return Ok(None);
            }
            if info.crtc == 0 || info.connection != Connection::CONNECTED {
                continue;
            }
            let crtc = c
                .randr_get_crtc_info(info.crtc, config.config_timestamp)?
                .reply()?;
            if !current(crtc.status)? {
                return Ok(None);
            }
            let rect = Rectangle {
                x: crtc.x,
                y: crtc.y,
                width: crtc.width,
                height: crtc.height,
            };
            if matches_output(c, output, atom, edid)? {
                if target.owned.replace(rect).is_some() {
                    return Ok(Some(Self::default()));
                }
            } else {
                target.other.push(rect);
            }
        }
        Ok(Some(target))
    }
}
fn current(status: SetConfig) -> Result<bool> {
    match status {
        SetConfig::SUCCESS => Ok(true),
        SetConfig::INVALID_CONFIG_TIME | SetConfig::INVALID_TIME => Ok(false),
        _ => anyhow::bail!("RandR rejected cursor topology query: {status:?}"),
    }
}

fn vanished(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref::<ReplyError>(), Some(ReplyError::X11Error(reply))
        if matches!(reply.error_kind, ErrorKind::RandrBadOutput | ErrorKind::RandrBadCrtc))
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
    fn t2126_vanished_randr_resources_revoke_and_retry_cursor_target() {
        const FIXTURE: &str = "BLENT_CURSOR_RANDR_FIXTURE";
        if std::env::var_os(FIXTURE).is_none() {
            let status = std::process::Command::new("xvfb-run")
                .arg("-a")
                .arg(std::env::current_exe().unwrap())
                .args(["--exact", "display_cursor::target::tests::t2126_vanished_randr_resources_revoke_and_retry_cursor_target"])
                .env(FIXTURE, "1")
                .status().unwrap();
            assert!(status.success());
            return;
        }
        let (c, _) = X::connect(None).unwrap();
        // XID zero can never identify a live RandR output or CRTC.
        let missing_output = c.randr_get_output_info(0, 0).unwrap().reply().unwrap_err();
        let missing_crtc = c.randr_get_crtc_info(0, 0).unwrap().reply().unwrap_err();
        for error in [missing_output, missing_crtc] {
            check_retry(Err(error.into()));
        }
        use x11rb::protocol::xproto::ConnectionExt as _;
        let bad_window = c.query_pointer(0u32).unwrap().reply().unwrap_err();
        assert!(Target::default().refresh(Err(bad_window.into())).is_err());
    }

    #[test]
    fn t2126_only_stale_timestamps_request_another_snapshot() {
        for raw in u8::MIN..=u8::MAX {
            let status = SetConfig::from(raw);
            match status {
                SetConfig::SUCCESS => assert!(current(status).unwrap()),
                SetConfig::INVALID_CONFIG_TIME | SetConfig::INVALID_TIME => {
                    assert!(!current(status).unwrap());
                    check_retry(Ok(None));
                }
                _ => assert!(current(status).is_err()),
            }
        }
    }

    fn check_retry(snapshot: Result<Option<Target>>) {
        let at = |x| Target {
            owned: Some(Rectangle {
                x,
                y: 0,
                width: 100,
                height: 100,
            }),
            other: vec![],
        };
        let mut target = at(0);
        assert!(!target
            .refresh(snapshot)
            .expect("T2126: stale RandR snapshot terminated cursor worker"));
        assert!(!target.contains(0, 0), "old output geometry still active");
        assert!(target.refresh(Ok(Some(at(200)))).unwrap());
        assert!(!target.contains(0, 0));
        assert!(
            target.contains(200, 0),
            "fresh output did not resume cursor"
        );
    }

    #[test]
    fn t2123_continuous_cursor_crosses_both_ways_without_releasing() {
        let tablet = Rectangle {
            x: 0,
            y: 120,
            width: 1280,
            height: 800,
        };
        let monitor = Rectangle {
            x: 1280,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let layout = Target {
            owned: Some(tablet),
            other: vec![monitor],
        };
        for x in [1278, 1279, 1280, 1281, 1280, 1279] {
            assert!(Area::Desktop.includes(&layout, x, 500));
            assert_eq!(Area::Tablet.includes(&layout, x, 500), x < 1280);
            assert!(!Area::Standby.includes(&layout, x, 500));
            assert!(!Area::Desktop.includes(&Target::default(), x, 500));
        }
    }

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
