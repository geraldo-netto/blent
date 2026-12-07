//! T1666: one-shot tablet NFC read contract, independent of Android and host
//! adapters. Only a supported, enabled and authorized tablet reader produces
//! `Outcome::Read`; every other outcome is explicit and carries no tag data.
//! Parsing grants no connection authority and never interprets record content.
use anyhow::{ensure, Result};

pub mod control;
pub mod text;
pub mod wire;

/// Tablet-to-host greeting: magic followed by the 64-character invitation token.
pub const GREETING_MAGIC: &[u8; 8] = b"BLNFC001";
pub const GREETING_BYTES: usize = 72;
/// Result frame header: status byte and big-endian body length.
pub const FRAME_HEADER_BYTES: usize = 5;
/// Host acknowledgement after it validated and accepted one complete result.
pub const ACK: u8 = 1;
/// Android tag identifiers are 4–10 bytes in practice; some readers report none.
pub const MAX_TAG_ID: usize = 16;
pub const MAX_RECORDS: usize = 64;
/// Sum of record type, identifier and payload bytes in one NDEF message.
pub const MAX_NDEF_BYTES: usize = 65_536;
const RECORD_HEADER_BYTES: usize = 7;
/// Largest read body: tag identity, technologies, count and record headers.
pub const MAX_BODY: usize =
    1 + MAX_TAG_ID + 2 + 1 + MAX_RECORDS * RECORD_HEADER_BYTES + MAX_NDEF_BYTES;
/// Seconds the tablet waits for a tag after the request becomes visible.
pub const MIN_WAIT_SECONDS: u16 = 5;
pub const MAX_WAIT_SECONDS: u16 = 120;
pub const DEFAULT_WAIT_SECONDS: u16 = 30;

pub fn validate_wait(wait_seconds: u16) -> Result<()> {
    ensure!(
        (MIN_WAIT_SECONDS..=MAX_WAIT_SECONDS).contains(&wait_seconds),
        "NFC wait must be 5–120 seconds"
    );
    Ok(())
}

/// Explicit one-shot outcomes. Codes are wire values shared with Android.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Read = 0,
    Unsupported = 1,
    Disabled = 2,
    Unauthorized = 3,
    TimedOut = 4,
    TagLost = 5,
    NotNdef = 6,
    Empty = 7,
    Malformed = 8,
    TooLarge = 9,
    Cancelled = 10,
}

impl TryFrom<u8> for Status {
    type Error = anyhow::Error;
    fn try_from(value: u8) -> Result<Self> {
        const ALL: [Status; 11] = [
            Status::Read,
            Status::Unsupported,
            Status::Disabled,
            Status::Unauthorized,
            Status::TimedOut,
            Status::TagLost,
            Status::NotNdef,
            Status::Empty,
            Status::Malformed,
            Status::TooLarge,
            Status::Cancelled,
        ];
        ALL.get(usize::from(value))
            .copied()
            .ok_or_else(|| anyhow::anyhow!("unknown NFC status"))
    }
}

/// NDEF type name formats accepted after Android record normalization.
/// `Unchanged` and reserved values belong only to chunked raw tag memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Tnf {
    Empty = 0,
    WellKnown = 1,
    Media = 2,
    AbsoluteUri = 3,
    External = 4,
    Unknown = 5,
}

impl TryFrom<u8> for Tnf {
    type Error = anyhow::Error;
    fn try_from(value: u8) -> Result<Self> {
        Ok(match value {
            0 => Self::Empty,
            1 => Self::WellKnown,
            2 => Self::Media,
            3 => Self::AbsoluteUri,
            4 => Self::External,
            5 => Self::Unknown,
            _ => anyhow::bail!("unsupported NDEF type name format"),
        })
    }
}

/// Android tag technology classes, as an independent bit set.
pub const TECHNOLOGIES: [&str; 10] = [
    "nfc_a",
    "nfc_b",
    "nfc_f",
    "nfc_v",
    "iso_dep",
    "mifare_classic",
    "mifare_ultralight",
    "ndef",
    "ndef_formatable",
    "nfc_barcode",
];
pub const NDEF_TECHNOLOGY: u16 = 1 << 7;
const KNOWN_TECHNOLOGIES: u16 = (1 << TECHNOLOGIES.len()) - 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    tnf: Tnf,
    kind: Vec<u8>,
    id: Vec<u8>,
    payload: Vec<u8>,
}

impl Record {
    /// Applies the NFC Forum type-name rules that Android also enforces.
    pub fn new(tnf: Tnf, kind: Vec<u8>, id: Vec<u8>, payload: Vec<u8>) -> Result<Self> {
        ensure!(
            kind.len() <= 255 && id.len() <= 255,
            "NDEF record type or identifier is too long"
        );
        ensure!(payload.len() <= MAX_NDEF_BYTES, "NDEF payload is too large");
        match tnf {
            Tnf::Empty => ensure!(
                kind.is_empty() && id.is_empty() && payload.is_empty(),
                "empty NDEF record has content"
            ),
            Tnf::Unknown => ensure!(kind.is_empty(), "unknown NDEF record has a type"),
            _ => ensure!(!kind.is_empty(), "NDEF record type is missing"),
        }
        Ok(Self {
            tnf,
            kind,
            id,
            payload,
        })
    }
    pub fn tnf(&self) -> Tnf {
        self.tnf
    }
    pub fn kind(&self) -> &[u8] {
        &self.kind
    }
    pub fn id(&self) -> &[u8] {
        &self.id
    }
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
    fn ndef_bytes(&self) -> usize {
        self.kind.len() + self.id.len() + self.payload.len()
    }
}

/// One complete bounded NDEF read from one physical tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    id: Vec<u8>,
    technologies: u16,
    records: Vec<Record>,
}

impl Tag {
    pub fn new(id: Vec<u8>, technologies: u16, records: Vec<Record>) -> Result<Self> {
        ensure!(id.len() <= MAX_TAG_ID, "NFC tag identifier is too long");
        ensure!(
            technologies & !KNOWN_TECHNOLOGIES == 0,
            "unknown NFC tag technology"
        );
        ensure!(
            technologies & NDEF_TECHNOLOGY != 0,
            "NFC read did not use the NDEF technology"
        );
        ensure!(
            (1..=MAX_RECORDS).contains(&records.len()),
            "NFC record count is outside the supported range"
        );
        let total: usize = records.iter().map(Record::ndef_bytes).sum();
        ensure!(total <= MAX_NDEF_BYTES, "NFC message is too large");
        Ok(Self {
            id,
            technologies,
            records,
        })
    }
    pub fn id(&self) -> &[u8] {
        &self.id
    }
    pub fn technologies(&self) -> u16 {
        self.technologies
    }
    pub fn technology_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        TECHNOLOGIES
            .iter()
            .enumerate()
            .filter(|(bit, _)| self.technologies & (1 << bit) != 0)
            .map(|(_, name)| *name)
    }
    pub fn records(&self) -> &[Record] {
        &self.records
    }
}

/// Only `Read` carries tag data; the type makes data-bearing refusals unrepresentable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Read(Tag),
    Refused(Status),
}

impl Outcome {
    pub fn refused(status: Status) -> Result<Self> {
        ensure!(status != Status::Read, "a read outcome requires tag data");
        Ok(Self::Refused(status))
    }
    pub fn status(&self) -> Status {
        match self {
            Self::Read(_) => Status::Read,
            Self::Refused(status) => *status,
        }
    }
}

/// One invitation to the explicitly selected tablet. Credentials stay outside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NfcProfile {
    pub serial: Option<String>,
    pub usb_peer: Option<String>,
    pub wait_seconds: u16,
}

impl Default for NfcProfile {
    fn default() -> Self {
        Self {
            serial: None,
            usb_peer: None,
            wait_seconds: DEFAULT_WAIT_SECONDS,
        }
    }
}

impl NfcProfile {
    pub fn target(&self) -> Result<crate::connection::media::Target<'_>> {
        crate::connection::media::Target::parse(self.serial.as_deref(), self.usb_peer.as_deref())
    }
    pub fn validate(&self) -> Result<()> {
        validate_wait(self.wait_seconds)?;
        self.target()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
