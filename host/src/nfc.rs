//! T1668: Linux host one-shot NFC read over its own invited connection.
//! The session never selects another tablet, reconnects or replays a request.
use crate::{camera_control::cancelled, nfc_control::Report};
use anyhow::{Context, Result};
use blent_config::connection::media::{Connection, Transports};
use blent_config::nfc::{control::NfcState, NfcProfile, Outcome};
use blent_config::tablets::Identity;
use std::{path::PathBuf, time::Duration};
use tokio::{net::TcpListener, sync::watch};

mod adb;
mod protocol;

/// The tablet may need time to show the request before its own wait starts.
const LAUNCH_MARGIN: Duration = Duration::from_secs(30);

/// Linux connection adapters compiled into this build.
pub const fn transport_capabilities() -> Transports {
    Transports {
        adb: true,
        usb: cfg!(feature = "accessory-transport"),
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
    anyhow::ensure!(
        transport_capabilities().supports(&profile.target()?),
        "Direct-USB NFC requires accessory-transport support"
    );
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let token = blent_config::credentials::random_token()?;
    let bridge = connection(&profile, &listener, &token, report).await?;
    let session = Session {
        listener: &listener,
        connection: bridge.as_ref(),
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

async fn connection(
    profile: &NfcProfile,
    listener: &TcpListener,
    _token: &str,
    report: &Report,
) -> Result<Box<dyn Connection<NfcProfile>>> {
    match profile.target()? {
        target @ (None | Some(Identity::Adb(_))) => {
            let original = std::sync::Mutex::new(Some(report.reserve_native()?));
            let observe = |proof| {
                original.lock().unwrap().take().unwrap().bind(proof);
                Ok(())
            };
            Ok(Box::new(
                adb::Bridge::create(
                    adb()?,
                    target.as_ref().and_then(Identity::adb_serial),
                    listener,
                    &observe,
                )
                .await?,
            ))
        }
        #[cfg(feature = "accessory-transport")]
        Some(Identity::UsbPeer(_)) => {
            use crate::broker::linux::client::Launch;
            Ok(Box::new(usb_connection(
                profile,
                listener,
                _token,
                Launch::from_environment()?,
                report,
            )?))
        }
        #[cfg(not(feature = "accessory-transport"))]
        Some(Identity::UsbPeer(_)) => {
            anyhow::bail!("Direct-USB NFC requires accessory-transport support")
        }
    }
}

#[cfg(feature = "accessory-transport")]
fn usb_connection(
    profile: &NfcProfile,
    listener: &TcpListener,
    token: &str,
    launch: crate::broker::linux::client::Launch,
    report: &Report,
) -> Result<crate::media_connection::Bridge<NfcProfile>> {
    use blent_config::connection::management::{Profile, Resource};
    use std::os::fd::AsFd;
    let request = crate::media_request::request(
        profile.target()?,
        Resource::Nfc,
        Profile::Nfc {
            wait_seconds: profile.wait_seconds,
        },
        token,
    )?;
    let original = report.reserve_native()?;
    let endpoint = std::net::TcpListener::from(listener.as_fd().try_clone_to_owned()?);
    let bridge = crate::media_connection::linux::native(profile, token, request, endpoint, launch)?;
    original.bind(bridge.completion());
    Ok(bridge)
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
            tokio::time::timeout_at(deadline, self.connection.invite(self.token, self.profile))
                .await
                .context("The tablet did not accept the NFC invitation in time")??;
            report.update(
                NfcState::Waiting,
                "Hold an NFC tag to the back of the tablet.",
            );
            protocol::receive(self.listener, self.token, deadline, self.profile.target()?).await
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
