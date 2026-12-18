//! Cursor scope is anchored to a unique active RandR output with the owned EVDI EDID.
use super::X;
use anyhow::Result;
use x11rb::protocol::{
    ErrorKind,
    randr::{Connection, ConnectionExt as _, GetCrtcInfoReply, GetOutputPropertyReply, SetConfig},
    xproto::{AtomEnum, Rectangle},
};
use x11rb::{
    cookie::Cookie,
    errors::{ConnectionError, ReplyError},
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
            let Some((rect, owned)) =
                read_output(c, output, info.crtc, config.config_timestamp, atom, edid)?
            else {
                return Ok(None);
            };
            if target.record(rect, owned) {
                return Ok(Some(Self::default()));
            }
        }
        Ok(Some(target))
    }

    /// Returns true if two outputs claim the same owned identity.
    fn record(&mut self, rect: Rectangle, owned: bool) -> bool {
        if owned {
            self.owned.replace(rect).is_some()
        } else {
            self.other.push(rect);
            false
        }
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

fn read_output(
    c: &X,
    output: u32,
    crtc: u32,
    timestamp: u32,
    atom: u32,
    edid: &[u8],
) -> Result<Option<(Rectangle, bool)>> {
    let crtc = c.randr_get_crtc_info(crtc, timestamp)?;
    // Both requests refer to this output in the current snapshot. Issue the
    // independent EDID read before waiting, with at most two cookies in flight.
    let property = c.randr_get_output_property(
        output,
        atom,
        AtomEnum::INTEGER,
        0,
        edid.len().div_ceil(4) as u32,
        false,
        false,
    );
    resolve_output(crtc.reply(), property, edid)
}

fn resolve_output(
    crtc: Result<GetCrtcInfoReply, ReplyError>,
    property: Result<Cookie<'_, X, GetOutputPropertyReply>, ConnectionError>,
    edid: &[u8],
) -> Result<Option<(Rectangle, bool)>> {
    let crtc = match crtc.map_err(anyhow::Error::from).and_then(current_crtc) {
        Ok(Some(crtc)) => crtc,
        other => {
            if let Ok(cookie) = property {
                // A stale or vanished CRTC makes the speculative read irrelevant.
                // Retire its response and error so neither escapes as an event.
                cookie.discard_reply_and_errors();
            }
            return other.map(|_| None);
        }
    };
    let p = property?.reply()?;
    let rect = Rectangle {
        x: crtc.x,
        y: crtc.y,
        width: crtc.width,
        height: crtc.height,
    };
    let owned = p.format == 8 && p.bytes_after == 0 && p.data == edid;
    Ok(Some((rect, owned)))
}

fn current_crtc(reply: GetCrtcInfoReply) -> Result<Option<GetCrtcInfoReply>> {
    Ok(current(reply.status)?.then_some(reply))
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
        let (c, screen) = X::connect(None).unwrap();
        // XID zero can never identify a live RandR output or CRTC.
        let missing_output = c.randr_get_output_info(0, 0).unwrap().reply().unwrap_err();
        let missing_crtc = c.randr_get_crtc_info(0, 0).unwrap().reply().unwrap_err();
        for error in [missing_output, missing_crtc] {
            check_retry(Err(error.into()));
        }
        use x11rb::protocol::xproto::ConnectionExt as _;
        let bad_window = c.query_pointer(0u32).unwrap().reply().unwrap_err();
        assert!(Target::default().refresh(Err(bad_window.into())).is_err());
        check_discarded_property(&c);
        check_disabled_output(&c, screen);
    }

    fn check_disabled_output(c: &X, screen: usize) {
        use x11rb::{
            connection::Connection as _,
            protocol::{randr::Rotation, xproto::ConnectionExt as _},
        };
        let root = c.setup().roots[screen].root;
        let atom = c.intern_atom(false, b"EDID").unwrap().reply().unwrap().atom;
        let topology = c
            .randr_get_screen_resources_current(root)
            .unwrap()
            .reply()
            .unwrap();
        let output = topology.outputs[0];
        let active = c
            .randr_get_output_info(output, topology.config_timestamp)
            .unwrap()
            .reply()
            .unwrap();
        assert_ne!(active.crtc, 0);
        let retired = c
            .randr_set_crtc_config(
                active.crtc,
                x11rb::CURRENT_TIME,
                topology.config_timestamp,
                0,
                0,
                0,
                Rotation::ROTATE0,
                &[],
            )
            .unwrap()
            .reply()
            .unwrap();
        assert_eq!(u8::from(retired.status), u8::from(SetConfig::SUCCESS));
        let target = Target::read(c, root, atom, b"BLNT")
            .unwrap()
            .expect("disabled output is stable");
        assert!(!target.identified());
        assert!(target.other.is_empty());
    }

    fn check_discarded_property(c: &X) {
        use x11rb::{connection::Connection as _, protocol::xproto::ConnectionExt as _};
        let property = || {
            c.randr_get_output_property(0u32, 0u32, AtomEnum::INTEGER, 0, 1, false, false)
                .unwrap()
        };
        assert!(vanished(&property().reply().unwrap_err().into()));
        let stale = GetCrtcInfoReply {
            status: SetConfig::INVALID_CONFIG_TIME,
            ..Default::default()
        };
        assert!(
            resolve_output(Ok(stale), Ok(property()), b"BLNT")
                .unwrap()
                .is_none()
        );
        let missing_crtc = c.randr_get_crtc_info(0, 0).unwrap().reply().unwrap_err();
        assert!(vanished(
            &resolve_output(Err(missing_crtc), Ok(property()), b"BLNT").unwrap_err()
        ));
        c.get_input_focus().unwrap().reply().unwrap();
        assert!(
            c.poll_for_event().unwrap().is_none(),
            "T2582: unused property error leaked as an event"
        );
    }

    #[test]
    fn t2582_duplicate_identity_is_rejected_even_on_separate_outputs() {
        let left = Rectangle {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let right = Rectangle { x: 100, ..left };
        let mut target = Target::default();
        assert!(!target.record(left, true));
        assert!(!target.record(right, false));
        assert!(target.contains(0, 0));
        assert!(!target.contains(100, 0));
        assert!(target.record(right, true));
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
        assert!(
            !target
                .refresh(snapshot)
                .expect("T2126: stale RandR snapshot terminated cursor worker")
        );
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
