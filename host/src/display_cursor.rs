//! Linux X11 cursor presentation for one active EVDI capture generation.
use anyhow::{Context, Result};
use blent_config::commands::OwnedChild;
use std::{
    ffi::{OsStr, OsString},
    process::Stdio,
};
use tokio::process::Command;
use x11rb::rust_connection::RustConnection as X;
mod selection;
mod sprite;
mod target;
mod worker;

const FLAG: &str = "--blent-display-cursor";

pub(crate) fn dispatch(mut args: impl Iterator<Item = OsString>) -> Option<Result<()>> {
    if args.next()?.to_str() != Some(FLAG) {
        return None;
    }
    Some(parse(args).and_then(|edid| {
        let mode = Mode::from_setting(std::env::var_os("BLENT_X11_CURSOR").as_deref())
            .context("display cursor worker disabled")?;
        worker::run(&edid, mode)
    }))
}
fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Vec<u8>> {
    let arg = args
        .next()
        .and_then(|v| v.into_string().ok())
        .context("missing display cursor EDID")?;
    anyhow::ensure!(
        args.next().is_none()
            && arg.len() <= 2 * blent_config::edid::MAX_EDID_BYTES
            && arg.len().is_multiple_of(2),
        "invalid cursor worker arguments"
    );
    let edid = arg
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| Ok(u8::from_str_radix(std::str::from_utf8(p)?, 16)?))
        .collect::<Result<Vec<_>>>()?;
    anyhow::ensure!(
        crate::vdisplay::valid_edid(&edid),
        "invalid cursor output identity"
    );
    Ok(edid)
}

fn owned_edid(card: u32, connectors: Vec<crate::vdisplay::EvdiConnector>) -> Option<Vec<u8>> {
    let mut active = connectors
        .into_iter()
        .filter(|o| o.card == card && o.connected);
    let edid = active.next()?.edid;
    (active.next().is_none() && crate::vdisplay::valid_edid(&edid)).then_some(edid)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Surface,
    Continuous,
}

impl Mode {
    fn from_setting(setting: Option<&OsStr>) -> Option<Self> {
        match setting.map(OsStr::to_str) {
            None | Some(Some("continuous")) => Some(Self::Continuous),
            Some(Some("surface")) => Some(Self::Surface),
            Some(Some("native")) => None,
            _ => {
                tracing::warn!("Unknown BLENT_X11_CURSOR; using native pointer");
                None
            }
        }
    }
}

pub(crate) fn enabled(session: Option<&OsStr>, setting: Option<&OsStr>) -> bool {
    session == Some(OsStr::new("x11")) && Mode::from_setting(setting).is_some()
}
pub(crate) fn start(
    card: Option<u32>,
    connectors: impl FnOnce() -> Vec<crate::vdisplay::EvdiConnector>,
) -> Option<OwnedChild> {
    let edid = owned_edid(card?, connectors())?;
    match spawn(&edid) {
        Ok(child) => Some(child),
        Err(e) => {
            tracing::warn!(%e,"Cursor worker unavailable; using native pointer");
            None
        }
    }
}
fn spawn(edid: &[u8]) -> Result<OwnedChild> {
    let mut cmd = Command::new(std::env::current_exe()?);
    let hex = edid.iter().map(|b| format!("{b:02x}")).collect::<String>();
    cmd.args([FLAG, &hex])
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    Ok(OwnedChild::spawn(&mut cmd)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vdisplay::EvdiConnector;

    fn connector(card: u32) -> EvdiConnector {
        let mut edid = vec![0; 128];
        edid[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        edid[127] = 6;
        EvdiConnector {
            name: "owned".into(),
            card,
            connected: true,
            edid,
        }
    }

    #[test]
    fn t2124_cursor_policy_and_identity() {
        let x = Some(OsStr::new("x11"));
        assert!(enabled(x, None));
        assert!(enabled(x, Some(OsStr::new("continuous"))));
        assert!(enabled(x, Some(OsStr::new("surface"))));
        assert!(!enabled(x, Some(OsStr::new("native"))));
        assert!(!enabled(x, Some(OsStr::new("unknown"))));
        assert!(!enabled(Some(OsStr::new("wayland")), None));
        assert!(owned_edid(0, vec![connector(0), connector(0)]).is_none());
        assert!(owned_edid(1, vec![connector(0)]).is_none());
        assert!(owned_edid(0, vec![connector(0)]).is_some());
    }

    #[test]
    fn t2128_unset_cursor_scope_draws_continuously() {
        let mode = |text: &str| Mode::from_setting(Some(OsStr::new(text)));
        assert!(Mode::from_setting(None) == Some(Mode::Continuous));
        assert!(mode("continuous") == Some(Mode::Continuous));
        assert!(mode("surface") == Some(Mode::Surface));
        for rejected in ["native", "", "Continuous", "surface ", "unknown"] {
            assert!(mode(rejected).is_none(), "{rejected:?}");
        }
        use std::os::unix::ffi::OsStrExt;
        assert!(Mode::from_setting(Some(OsStr::from_bytes(b"\xff"))).is_none());
    }

    #[test]
    fn t2124_rejects_malformed_display_identities() {
        for text in [
            "",
            "00",
            "x",
            "zz",
            "é",
            "000",
            &"12".repeat(blent_config::edid::MAX_EDID_BYTES + 1),
        ] {
            assert!(parse([OsString::from(text)].into_iter()).is_err());
        }
        assert!(parse([OsString::from("00"), OsString::from("extra")].into_iter()).is_err());
        assert!(parse([].into_iter()).is_err());
        assert!(dispatch([OsString::from("unrelated")].into_iter()).is_none());
    }

    #[tokio::test]
    async fn t2124_capture_owns_original_cursor_child_until_reaped() {
        assert!(start(None, || panic!("no card")).is_none());
        assert!(start(Some(0), Vec::new).is_none());
        let child = start(Some(0), || vec![connector(0)]).unwrap();
        let original = child.completion();
        child.retire(std::time::Duration::ZERO).await;
        assert!(original.is_complete());
    }
}
