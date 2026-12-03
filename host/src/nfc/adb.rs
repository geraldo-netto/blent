//! Typed NFC invitation over the owned temporary ADB reverse-map adapter.
use anyhow::{ensure, Context, Result};
use blent_config::connection::media::{Connection, Invitation, InvitationResult};
use blent_config::nfc::NfcProfile;
use std::path::PathBuf;

pub(super) struct Bridge(crate::adb_mapping::Lease);

impl Bridge {
    pub(super) async fn create(
        adb: PathBuf,
        serial: Option<&str>,
        listener: &tokio::net::TcpListener,
        observe: &(dyn Fn(blent_config::retirement::Completion) -> Result<()> + Send + Sync),
    ) -> Result<Self> {
        Ok(Self(
            crate::adb_mapping::Lease::create(adb, serial, listener, observe).await?,
        ))
    }
    async fn broadcast(&self, token: &str, profile: &NfcProfile) -> Result<()> {
        self.0
            .shell(invitation(self.0.target(), token, profile)?)
            .await
            .context("Tablet did not accept the NFC request. Install updated Blent and open it.")
    }
}

/// Validates every interpolated value before any native command runs.
pub(super) fn invitation(
    target: &crate::adb_mapping::Target,
    token: &str,
    profile: &NfcProfile,
) -> Result<String> {
    profile.validate()?;
    ensure!(
        blent_config::connection::media::valid_credential(token),
        "invalid NFC invitation credential"
    );
    let port = target.port()?;
    let wait = profile.wait_seconds;
    Ok(format!("am broadcast -n io.github.geraldo_netto.blent/com.blent.NfcReceiver --es token {token} --ei port {port} --ei wait_seconds {wait}\n"))
}

impl Invitation<NfcProfile> for Bridge {
    fn invite<'a>(&'a self, token: &'a str, profile: &'a NfcProfile) -> InvitationResult<'a> {
        Box::pin(self.broadcast(token, profile))
    }
}

impl Connection<NfcProfile> for Bridge {
    fn monitor(&self) -> InvitationResult<'_> {
        Box::pin(std::future::pending())
    }
    fn close(&self) -> InvitationResult<'_> {
        Box::pin(self.0.close())
    }
}
