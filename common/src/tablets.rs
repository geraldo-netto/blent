//! Descriptive display assignment status, independent of native APIs. A live
//! daemon report is not TLS proof or permission to open a resource.
use crate::connection::pairing::PeerId;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[cfg(all(target_os = "linux", feature = "platform"))]
pub(crate) mod batch;

/// Maximum number of simultaneous display assignments (slots 0 through 3).
pub const MAX_SESSIONS: usize = 4;
const USB_LABEL_PREFIX: &str = "USB tablet (";
const USB_LABEL_END: char = ')';

/// Explicit ADB identities contain 1..=1024 UTF-8 bytes, without control or
/// directional-formatting characters forbidden by the shared display policy.
/// Borrowed validation admits no native work and retains no input storage.
pub fn validate_adb_serial(serial: &str) -> Result<()> {
    ensure!(
        crate::connection::control::names::valid_identity(serial),
        "invalid ADB identity"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Identity {
    #[serde(rename = "serial")]
    Adb(#[serde(deserialize_with = "read_serial", serialize_with = "write_serial")] String),
    #[serde(rename = "peer")]
    UsbPeer(PeerId),
}

fn write_serial<S: serde::Serializer>(
    serial: &str,
    output: S,
) -> std::result::Result<S::Ok, S::Error> {
    validate_adb_serial(serial).map_err(serde::ser::Error::custom)?;
    output.serialize_str(serial)
}

fn read_serial<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<String, D::Error> {
    let serial = String::deserialize(input)?;
    validate_adb_serial(&serial).map_err(serde::de::Error::custom)?;
    Ok(serial)
}

impl Identity {
    /// An absent selection requests automatic ADB discovery. Peers must be explicit.
    pub fn selection(serial: Option<&str>, peer: Option<&str>) -> Result<Option<Self>> {
        match (serial, peer) {
            (None, None) => Ok(None),
            (Some(serial), None) => {
                validate_adb_serial(serial)?;
                Ok(Some(Self::Adb(serial.to_owned())))
            }
            (None, Some(peer)) => Ok(Some(Self::UsbPeer(PeerId::parse(peer.to_owned())?))),
            (Some(_), Some(_)) => anyhow::bail!("serial and USB peer are mutually exclusive"),
        }
    }

    pub fn adb_serial(&self) -> Option<&str> {
        match self {
            Self::Adb(serial) => Some(serial),
            Self::UsbPeer(_) => None,
        }
    }
    pub fn peer(&self) -> Option<&PeerId> {
        match self {
            Self::UsbPeer(peer) => Some(peer),
            Self::Adb(_) => None,
        }
    }
    pub fn label(&self) -> String {
        match self {
            Self::Adb(serial) => serial.clone(),
            Self::UsbPeer(peer) => {
                let id = usb_label_id(peer);
                let mut label = String::with_capacity(
                    USB_LABEL_PREFIX.len() + id.len() + USB_LABEL_END.len_utf8(),
                );
                label.push_str(USB_LABEL_PREFIX);
                label.push_str(id);
                label.push(USB_LABEL_END);
                label
            }
        }
    }

    pub(crate) fn matches_label(&self, label: &str) -> bool {
        match self {
            Self::Adb(serial) => label == serial,
            Self::UsbPeer(peer) => label
                .strip_prefix(USB_LABEL_PREFIX)
                .and_then(|label| label.strip_suffix(USB_LABEL_END))
                .is_some_and(|label| label == usb_label_id(peer)),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if let Self::Adb(serial) = self {
            validate_adb_serial(serial)?;
        }
        Ok(())
    }
}

fn usb_label_id(peer: &PeerId) -> &str {
    &peer.as_str()[..12]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabletSession {
    pub identity: Identity,
    pub instance: u32,
    pub video_port: u16,
    pub input_port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityView<'a> {
    Adb(&'a str),
    UsbPeer(&'a PeerId),
}

/// A session assignment borrowed from its current owner during publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabletSessionView<'a> {
    pub identity: IdentityView<'a>,
    pub instance: u32,
    pub video_port: u16,
    pub input_port: u16,
}

impl TabletSessionView<'_> {
    pub fn into_owned(self) -> TabletSession {
        let identity = match self.identity {
            IdentityView::Adb(serial) => Identity::Adb(serial.to_owned()),
            IdentityView::UsbPeer(peer) => Identity::UsbPeer(peer.clone()),
        };
        TabletSession {
            identity,
            instance: self.instance,
            video_port: self.video_port,
            input_port: self.input_port,
        }
    }
}

impl TabletSession {
    pub fn view(&self) -> TabletSessionView<'_> {
        let identity = match &self.identity {
            Identity::Adb(serial) => IdentityView::Adb(serial),
            Identity::UsbPeer(peer) => IdentityView::UsbPeer(peer),
        };
        TabletSessionView {
            identity,
            instance: self.instance,
            video_port: self.video_port,
            input_port: self.input_port,
        }
    }

    fn validate(&self) -> Result<()> {
        self.identity.validate()?;
        ensure!(
            self.instance < MAX_SESSIONS as u32,
            "invalid display instance"
        );
        ensure!(
            self.video_port != 0 && self.input_port != 0 && self.video_port != self.input_port,
            "invalid display ports"
        );
        Ok(())
    }
}
// Existing ADB JSON keeps its exact field shape. Native records have peer
// instead of serial; never encode a certificate as a made-up ADB device alias.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    #[serde(flatten)]
    identity: Identity,
    instance: u32,
    video_port: u16,
    input_port: u16,
}
#[derive(Serialize)]
struct Output<'a> {
    #[serde(flatten)]
    identity: &'a Identity,
    instance: u32,
    video_port: u16,
    input_port: u16,
}
impl TryFrom<Record> for TabletSession {
    type Error = anyhow::Error;
    fn try_from(record: Record) -> Result<Self> {
        let session = Self {
            identity: record.identity,
            instance: record.instance,
            video_port: record.video_port,
            input_port: record.input_port,
        };
        session.validate()?;
        Ok(session)
    }
}
impl Serialize for TabletSession {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.validate().map_err(serde::ser::Error::custom)?;
        Output {
            identity: &self.identity,
            instance: self.instance,
            video_port: self.video_port,
            input_port: self.input_port,
        }
        .serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for TabletSession {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Self::try_from(Record::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}
#[cfg(test)]
mod tests;
