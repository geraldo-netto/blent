//! Shared Wi-Fi policy: all persistence is asynchronous through explicit ports.
use super::address::valid_address;
use crate::{
    persistence_port::{AsyncPersistence, AsyncSnapshots, AsyncTransactions},
    usb::{args, Adb, Commands},
};
use anyhow::{Context, Result};
use blent_config::adb::{transport_of, Transport};

pub async fn reconnect<C: Commands + Clone + 'static>(
    adb: &Adb<C>,
    store: &impl AsyncSnapshots,
) -> Option<String> {
    let address = store.snapshot().await.ok()?.wifi_address;
    if !valid_address(&address) {
        return None;
    }
    let attempt = super::attempt::Attempt::start(adb, &address, true)
        .await
        .ok()?;
    let current = store
        .snapshot()
        .await
        .is_ok_and(|config| config.wifi_address == address);
    attempt.finish(current).await.ok()?;
    current.then_some(address)
}
pub async fn setup<C: Commands + Clone + 'static>(
    adb: &Adb<C>,
    store: &impl AsyncPersistence,
    off: bool,
) -> Result<super::Setup> {
    if off {
        return disable(adb, store).await;
    }
    let devices = adb.inventory().await.context("ADB inventory unavailable")?;
    let serial = usb_tablet(adb, &devices)
        .await
        .context("No authorized USB tablet with Blent installed")?;
    // tcpip restarts adbd and can interrupt the current USB display.
    tablet_endpoint(adb, &serial)
        .await
        .context("No usable tablet address. Connect the tablet to the same trusted network as this computer, then retry blent wifi")?;
    adb.checked(args(&serial, &["tcpip", "5555"]), None).await?;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let address = tablet_endpoint(adb, &serial)
        .await
        .context("Tablet address unavailable after enabling network ADB")?;
    let attempt = super::attempt::Attempt::start(adb, &address, true).await?;
    let saved = address.clone();
    if let Err(error) = store
        .transact(Box::new(move |config| {
            config.wifi_address = saved;
            Ok(())
        }))
        .await
    {
        let _ = attempt.finish(false).await;
        return Err(error);
    }
    attempt.finish(true).await?;
    Ok(super::Setup::Connected(address))
}

async fn disable<C: Commands + Clone + 'static>(
    adb: &Adb<C>,
    store: &impl AsyncTransactions,
) -> Result<super::Setup> {
    let old = take_address(store).await?;
    if !valid_address(&old) {
        return Ok(super::Setup::NoSavedAddress);
    }
    if !adb.0.is_configured() {
        return Ok(super::Setup::AdbUnavailable);
    }
    let attempt = match super::attempt::Attempt::start(adb, &old, false).await {
        Ok(attempt) => attempt,
        Err(error) if error.is::<super::attempt::Unavailable>() => {
            return Ok(super::Setup::AdbUnavailable)
        }
        Err(error) => {
            return Err(error)
                .context("Saved Wi-Fi address forgotten; transport disconnect unconfirmed")
        }
    };
    attempt
        .finish(true)
        .await
        .context("Saved Wi-Fi address forgotten; transport disconnect unconfirmed")?;
    Ok(super::Setup::Disconnected)
}

/// The edit owns one removed address; no native route is admitted before commit.
/// A failed/cancelled transaction drops its bounded handoff without ADB effects.
async fn take_address(store: &impl AsyncTransactions) -> Result<String> {
    let (send, receive) = tokio::sync::oneshot::channel();
    store
        .transact(Box::new(move |config| {
            send.send(std::mem::take(&mut config.wifi_address))
                .map_err(|_| anyhow::anyhow!("Wi-Fi off request cancelled"))
        }))
        .await?;
    receive
        .await
        .context("Wi-Fi off transaction did not remove an address")
}
async fn usb_tablet<C: Commands + Clone + 'static>(
    adb: &Adb<C>,
    devices: &[String],
) -> Option<String> {
    for serial in devices {
        if transport_of(serial) == Transport::Usb && adb.installed(serial).await == Some(true) {
            return Some(serial.clone());
        }
    }
    None
}
async fn tablet_endpoint<C: Commands + Clone + 'static>(
    adb: &Adb<C>,
    serial: &str,
) -> Option<String> {
    for command in [
        vec!["shell", "ip", "-f", "inet", "addr", "show", "wlan0"],
        vec!["shell", "ip", "route", "get", "1.1.1.1"],
        vec!["shell", "ip", "-f", "inet", "addr"],
    ] {
        if let Ok(output) = adb.checked(args(serial, &command), None).await {
            if let Some(ip) = crate::transport::parse_tablet_ip(&String::from_utf8_lossy(&output)) {
                let address = format!("{ip}:5555");
                if valid_address(&address) {
                    return Some(address);
                }
            }
        }
    }
    None
}

#[cfg(all(test, unix))]
mod selection_tests;
