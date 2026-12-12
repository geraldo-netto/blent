//! Linux media transport dispatch and native dependency lookup.
use crate::adb_mapping::Lease;
#[cfg(feature = "accessory-transport")]
use crate::broker::linux::client::Launch;
use anyhow::{Context, Result};
use blent_config::{
    connection::media::{Connection, Transports},
    retirement::observations::Reservation,
    tablets::Identity,
};
use std::path::PathBuf;
use tokio::net::TcpListener;

pub(crate) const TRANSPORTS: Transports = Transports {
    adb: true,
    usb: cfg!(feature = "accessory-transport"),
};

pub(crate) async fn connect<P, Observer>(
    target: Option<Identity>,
    listener: &TcpListener,
    observer: &Observer,
    adb: impl FnOnce(&Observer) -> Result<(PathBuf, Reservation)>,
    #[cfg(feature = "accessory-transport")] usb: impl FnOnce(
        &Observer,
        Launch,
    ) -> Result<Box<dyn Connection<P>>>,
    #[cfg(not(feature = "accessory-transport"))] usb_unavailable: &str,
) -> Result<Box<dyn Connection<P>>>
where
    Lease: Connection<P>,
{
    match target {
        target @ (None | Some(Identity::Adb(_))) => {
            let (program, original) = adb(observer)?;
            let serial = target.as_ref().and_then(Identity::adb_serial);
            Ok(Box::new(
                Lease::create(program, serial, listener, original).await?,
            ))
        }
        #[cfg(feature = "accessory-transport")]
        Some(Identity::UsbPeer(_)) => usb(observer, Launch::from_environment()?),
        #[cfg(not(feature = "accessory-transport"))]
        Some(Identity::UsbPeer(_)) => anyhow::bail!("{usb_unavailable}"),
    }
}

pub(crate) fn executable(name: &str, sharing: &str) -> Result<PathBuf> {
    blent_config::platform::programs::find_in(name, &std::env::var_os("PATH").unwrap_or_default())
        .with_context(|| format!("{sharing} requires {name}"))
}

#[cfg(feature = "accessory-transport")]
pub(crate) fn clone_listener(listener: &TcpListener) -> std::io::Result<std::net::TcpListener> {
    use std::os::fd::AsFd;
    listener.as_fd().try_clone_to_owned().map(Into::into)
}
