//! A single retained worker serializes commands and joins every reported child
//! and collector before interpreting a snapshot or starting another operation.
use super::Control;
use crate::usb::args;
use anyhow::{ensure, Result};
use blent_config::adb::{transport_of, Transport};

/// The retained worker owns this binding through the final cleanup observation.
/// Only a stable USB serial can stand in for the physical identity.
pub(super) struct Tablet<'a> {
    pub control: &'a Control,
    physical: Option<String>,
}

impl<'a> Tablet<'a> {
    pub async fn bind(control: &'a Control) -> Result<Self> {
        let serial = &control.target.serial;
        let physical = match transport_of(serial) {
            Transport::Usb => None,
            Transport::Network => Some(control.adb.fenced_identity(serial).await?),
        };
        Ok(Self { control, physical })
    }

    pub async fn check(&self) -> Result<()> {
        if let Some(expected) = &self.physical {
            let current = self
                .control
                .adb
                .fenced_identity(&self.control.target.serial)
                .await?;
            ensure!(&current == expected, "ADB media tablet identity changed");
        }
        Ok(())
    }

    pub async fn shell(&self, input: &str) -> Result<()> {
        self.check().await?;
        let control = self.control;
        let attempt = control
            .adb
            .execute_route(
                args(&control.target.serial, &["shell"]),
                Some(input.as_bytes().to_vec()),
            )
            .await;
        let output = attempt.output?;
        ensure!(output.status.success(), "ADB media invitation failed");
        ensure!(
            crate::adb_command::broadcast_accepted(&output.stdout),
            "tablet did not accept media invitation"
        );
        Ok(())
    }
}

/// Absence suppresses device queries; it never settles an original mapping.
pub(super) async fn present(control: &Control) -> Result<()> {
    let observed = control
        .adb
        .transport_state(|serial| serial == control.target.serial)
        .await;
    ensure!(
        observed.state? == Some(true),
        "ADB media tablet absent or unready; original cleanup retained"
    );
    Ok(())
}
