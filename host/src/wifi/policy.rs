//! Shared Wi-Fi policy: all persistence is asynchronous through explicit ports.
use crate::{
    persistence_port::{AsyncPersistence, AsyncSnapshots, AsyncTransactions},
    usb::{args, Adb, Commands},
};
use anyhow::{Context, Result};
use blent_config::adb::{transport_of, Transport};

pub fn valid_address(address: &str) -> bool {
    if address.len() > 253 || address.chars().any(char::is_whitespace) {
        return false;
    }
    if let Ok(endpoint) = address.parse::<std::net::SocketAddr>() {
        return endpoint.port() != 0
            && !endpoint.ip().is_unspecified()
            && !endpoint.ip().is_multicast();
    }
    let Some((host, port)) = address.rsplit_once(':') else {
        return false;
    };
    valid_host(host) && valid_port(port)
}
/// Identity used by in-process reservations, native locks and transport observations.
pub(crate) fn endpoint_key(address: &str) -> String {
    if let Ok(endpoint) = address.parse::<std::net::SocketAddr>() {
        return endpoint.to_string();
    }
    match address.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) => format!("{}:{port}", host.to_ascii_lowercase()),
            Err(_) => address.to_owned(),
        },
        None => address.to_owned(),
    }
}

fn valid_port(port: &str) -> bool {
    port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port > 0)
}

fn valid_host(host: &str) -> bool {
    host.bytes().any(|b| b.is_ascii_alphabetic()) && host.split('.').all(valid_label)
}
fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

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
pub(super) fn connected(bytes: &[u8], address: &str) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    // Exact ADB success prefixes; "failed to connect" cannot authorize a route.
    let Some(target) = text
        .trim()
        .strip_prefix("connected to ")
        .or_else(|| text.trim().strip_prefix("already connected to "))
    else {
        return false;
    };
    valid_address(address) && valid_address(target) && endpoint_key(address) == endpoint_key(target)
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
