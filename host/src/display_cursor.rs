//! Linux X11 cursor presentation for one active EVDI capture generation.
use anyhow::{Context, Result};
use blent_config::{commands::OwnedChild, cursor::Scope, desktop::Desktop};
use std::{ffi::OsString, process::Stdio};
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
    Some(parse(args).and_then(|(mode, edid)| worker::run(&edid, mode)))
}
/// T2129: the daemon passes its saved scope; the worker reads no environment.
fn parse(mut args: impl Iterator<Item = OsString>) -> Result<(Mode, Vec<u8>)> {
    let mode = args
        .next()
        .and_then(|v| v.into_string().ok())
        .and_then(|v| Scope::parse(&v))
        .and_then(Mode::for_scope)
        .context("invalid display cursor scope")?;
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
        blent_config::edid::valid_edid(&edid),
        "invalid cursor output identity"
    );
    Ok((mode, edid))
}

fn owned_edid(card: u32, connectors: Vec<crate::vdisplay::EvdiConnector>) -> Option<Vec<u8>> {
    let mut active = connectors
        .into_iter()
        .filter(|o| o.card == card && o.connected);
    let edid = active.next()?.edid;
    (active.next().is_none() && blent_config::edid::valid_edid(&edid)).then_some(edid)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Surface,
    Continuous,
}

impl Mode {
    /// Native leaves the pointer to the display server: no worker exists.
    fn for_scope(scope: Scope) -> Option<Self> {
        match scope {
            Scope::Continuous => Some(Self::Continuous),
            Scope::Surface => Some(Self::Surface),
            Scope::Native => None,
        }
    }
}

pub(crate) fn enabled(desktop: Desktop, scope: Scope) -> bool {
    desktop.draws_cursor() && Mode::for_scope(scope).is_some()
}
pub(crate) fn start(
    card: Option<u32>,
    scope: Scope,
    connectors: impl FnOnce() -> Vec<crate::vdisplay::EvdiConnector>,
) -> Option<OwnedChild> {
    let edid = owned_edid(card?, connectors())?;
    match spawn(scope, &edid) {
        Ok(child) => Some(child),
        Err(e) => {
            tracing::warn!(%e,"Cursor worker unavailable; using native pointer");
            None
        }
    }
}
fn spawn(scope: Scope, edid: &[u8]) -> Result<OwnedChild> {
    // Re-exec the running Linux image even after an atomic installation update.
    let mut cmd = Command::new("/proc/self/exe");
    let hex = edid.iter().map(|b| format!("{b:02x}")).collect::<String>();
    cmd.args([FLAG, scope.name(), &hex])
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    Ok(OwnedChild::spawn(&mut cmd)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vdisplay::EvdiConnector;

    #[tokio::test]
    async fn t2804_cursor_reexec_survives_binary_replacement() {
        let exe = std::env::current_exe().unwrap();
        if std::env::var_os("BLENT_T2804_COPY").as_deref() == Some(exe.as_os_str()) {
            std::fs::remove_file(exe).unwrap();
            // The test harness rejects the worker flag after a successful exec.
            let child = spawn(Scope::Continuous, &[0; 128]).unwrap();
            child
                .finish(std::time::Duration::from_secs(5))
                .await
                .unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("worker");
        std::fs::copy(exe, &copy).unwrap();
        let result = std::process::Command::new(&copy)
            .env("BLENT_T2804_COPY", &copy)
            .arg("t2804_cursor_reexec")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }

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
        let x = Desktop::X11;
        assert!(enabled(x, Scope::Continuous));
        assert!(enabled(x, Scope::Surface));
        assert!(!enabled(x, Scope::Native));
        for other in [Desktop::Wayland, Desktop::Other] {
            for scope in Scope::ALL {
                assert!(!enabled(other, scope), "{other:?} {scope:?}");
            }
        }
        assert!(owned_edid(0, vec![connector(0), connector(0)]).is_none());
        assert!(owned_edid(1, vec![connector(0)]).is_none());
        assert!(owned_edid(0, vec![connector(0)]).is_some());
    }

    fn arguments(scope: &str, identity: &str) -> std::vec::IntoIter<OsString> {
        vec![OsString::from(scope), OsString::from(identity)].into_iter()
    }

    fn identity() -> String {
        connector(0)
            .edid
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// T2128 made continuous the stock behavior; T2129 moved the choice from
    /// the daemon environment to the saved setting passed as an argument.
    #[test]
    fn t2128_default_cursor_scope_draws_continuously() {
        assert_eq!(Mode::for_scope(Scope::default()), Some(Mode::Continuous));
        assert_eq!(Mode::for_scope(Scope::Surface), Some(Mode::Surface));
        assert_eq!(Mode::for_scope(Scope::Native), None);
    }

    #[test]
    fn t2129_worker_takes_its_scope_from_arguments_and_rejects_other_text() {
        let edid = identity();
        for (text, mode) in [("continuous", Mode::Continuous), ("surface", Mode::Surface)] {
            let (parsed, bytes) = parse(arguments(text, &edid)).unwrap();
            assert_eq!(parsed, mode, "{text}");
            assert_eq!(bytes, connector(0).edid);
        }
        for rejected in ["native", "", "Continuous", "surface ", "unknown"] {
            let error = parse(arguments(rejected, &edid)).unwrap_err();
            assert!(error.to_string().contains("scope"), "{rejected:?}: {error}");
        }
        // The former one-argument form carried the scope in the environment.
        assert!(parse([OsString::from(&edid)].into_iter()).is_err());
        use std::os::unix::ffi::OsStringExt;
        let invalid = OsString::from_vec(vec![0xff]);
        assert!(parse([invalid, OsString::from(&edid)].into_iter()).is_err());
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
            assert!(parse(arguments("surface", text)).is_err(), "{text:.8}");
        }
        let extra = [
            OsString::from("surface"),
            OsString::from(identity()),
            OsString::from("extra"),
        ];
        assert!(parse(extra.into_iter()).is_err());
        assert!(parse([OsString::from("surface")].into_iter()).is_err());
        assert!(parse([].into_iter()).is_err());
        assert!(dispatch([OsString::from("unrelated")].into_iter()).is_none());
    }

    #[tokio::test]
    async fn t2124_capture_owns_original_cursor_child_until_reaped() {
        let scope = Scope::Continuous;
        assert!(start(None, scope, || panic!("no card")).is_none());
        assert!(start(Some(0), scope, Vec::new).is_none());
        let child = start(Some(0), scope, || vec![connector(0)]).unwrap();
        let original = child.completion();
        child.retire(std::time::Duration::ZERO).await;
        assert!(original.is_complete());
    }
}
