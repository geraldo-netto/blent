//! One exclusively owned endpoint and one mutation at a time. Unknown removal
//! is observed, never retried; absence settles it only after native fences.
use super::*;
use blent_config::adb_reverse::temporary::{Cleanup, Creation, Route};

pub(super) async fn retire<C: Commands>(adb: &Adb<C>, address: &str, mut state: Creation) {
    let mut reported = false;
    crate::cleanup_retry::settle(
        &mut state,
        async |state| once(adb, address, state).await,
        |_, error| {
            if let Some(error) = error.filter(|_| !reported) {
                tracing::warn!("Wi-Fi cleanup retained: {error:#}");
                reported = true;
            }
        },
    )
    .await;
}

async fn once<C: Commands>(adb: &Adb<C>, address: &str, state: &mut Creation) -> Result<bool> {
    let present = observe(adb, address).await?.is_some();
    let route = if present {
        Route::Owned
    } else {
        Route::Missing
    };
    match state.cleanup(route) {
        Cleanup::Complete => Ok(true),
        Cleanup::Wait => Ok(false),
        Cleanup::Remove => {
            remove(adb, address, state).await?;
            Ok(false)
        }
    }
}

pub(super) async fn remove<C: Commands>(
    adb: &Adb<C>,
    address: &str,
    state: &mut Creation,
) -> Result<()> {
    *state = Creation::RemovalPending;
    let command = adb
        .0
        .execute_route(vec!["disconnect".into(), address.into()])
        .await;
    let confirmed = command
        .output
        .as_ref()
        .is_ok_and(|output| output.status.success());
    state.remover_returned(
        command.started,
        confirmed,
        blent_config::adb_reverse::temporary::Removal::Disconnect,
    );
    command.output?;
    ensure!(confirmed, "ADB disconnect outcome unconfirmed");
    Ok(())
}

/// None means confirmed absent; Some(false) means present but not ready.
pub(super) async fn observe<C: Commands>(adb: &Adb<C>, address: &str) -> Result<Option<bool>> {
    let command = adb.0.execute_route(vec!["devices".into()]).await;
    observed(command.output?, address)
}

pub(super) fn observed(output: std::process::Output, address: &str) -> Result<Option<bool>> {
    ensure!(
        output.status.success() && output.stdout.len() <= 65536,
        "ADB transport inventory unavailable"
    );
    let entries = crate::adb_inventory::entries(std::str::from_utf8(&output.stdout)?)
        .context("Invalid ADB transport inventory")?;
    let key = crate::wifi::endpoint_key(address);
    Ok(entries
        .iter()
        .find(|(serial, _)| crate::wifi::endpoint_key(serial) == key)
        .map(|(_, state)| *state == "device"))
}

#[cfg(test)]
mod tests;
