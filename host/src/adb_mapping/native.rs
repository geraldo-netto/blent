//! A single retained worker serializes commands and joins every reported child
//! and collector before interpreting a snapshot or starting another operation.
use super::Control;
use crate::usb::args;
use anyhow::{ensure, Result};

pub(super) async fn shell(control: &Control, input: &str) -> Result<()> {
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
