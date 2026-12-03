//! T1668: Linux host one-shot NFC read over its own invited connection.
//! The session never selects another tablet, reconnects or replays a request.
use crate::{camera_control::cancelled, nfc_control::Report};
use anyhow::{ensure, Context, Result};
use blent_config::connection::media::{Connection, Target, Transports};
use blent_config::nfc::{control::NfcState, NfcProfile, Outcome};
use std::{path::PathBuf, time::Duration};
use tokio::{net::TcpListener, sync::watch};

mod adb;
mod protocol;

/// The tablet may need time to show the request before its own wait starts.
const LAUNCH_MARGIN: Duration = Duration::from_secs(30);

/// Implemented adapters only. Direct USB remains unsupported until T2022.
pub const fn transport_capabilities() -> Transports {
    Transports {
        adb: true,
        usb: false,
    }
}

/// Returns the tablet's outcome, or `None` when Stop ended the attempt first.
pub async fn run(
    profile: NfcProfile,
    stop: watch::Receiver<bool>,
    report: Report,
) -> Result<Option<Outcome>> {
    let result = run_attempt(profile, stop, &report).await;
    report.wait_native().await;
    result
}

async fn run_attempt(
    profile: NfcProfile,
    mut stop: watch::Receiver<bool>,
    report: &Report,
) -> Result<Option<Outcome>> {
    profile.validate()?;
    if *stop.borrow() {
        return Ok(None);
    }
    let target = profile.target()?;
    ensure!(
        transport_capabilities().supports(&target),
        "Direct-USB NFC reading is not implemented"
    );
    let Target::Adb(serial) = target else {
        unreachable!("USB NFC transport is reported unsupported")
    };
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let token = blent_config::credentials::random_token()?;
    let bridge =
        adb::Bridge::create(adb()?, serial, &listener, &|proof| report.retain(proof)).await?;
    let session = Session {
        listener: &listener,
        connection: &bridge,
        profile: &profile,
        token: &token,
    };
    let result = session.serve(report, &mut stop).await;
    let cleanup = bridge.close().await;
    drop(bridge);
    let outcome = result?;
    cleanup?;
    Ok(outcome)
}

fn adb() -> Result<PathBuf> {
    blent_config::linux::programs::find_in("adb", &std::env::var_os("PATH").unwrap_or_default())
        .context("NFC reading requires adb")
}

struct Session<'a> {
    listener: &'a TcpListener,
    connection: &'a dyn Connection<NfcProfile>,
    profile: &'a NfcProfile,
    token: &'a str,
}

impl Session<'_> {
    async fn serve(
        &self,
        report: &Report,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Option<Outcome>> {
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(self.profile.wait_seconds.into())
            + LAUNCH_MARGIN;
        let exchange = async {
            self.connection.invite(self.token, self.profile).await?;
            report.update(
                NfcState::Waiting,
                "Hold an NFC tag to the back of the tablet.",
            );
            protocol::receive(self.listener, self.token, deadline).await
        };
        tokio::select! {
            biased;
            _ = cancelled(stop) => Ok(None),
            result = self.connection.monitor() => {
                result?;
                anyhow::bail!("NFC connection ended before a result")
            }
            result = exchange => result.map(Some),
        }
    }
}

#[cfg(test)]
mod tests;
