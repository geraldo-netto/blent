//! T1666 byte framing for the one-shot NFC connection. Decoding validates
//! every bound before allocation and never interprets record contents.
use super::{
    Outcome, Record, Status, Tag, Tnf, FRAME_HEADER_BYTES, GREETING_BYTES, GREETING_MAGIC, MAX_BODY,
};
use anyhow::{ensure, Context, Result};

pub fn greeting(token: &str) -> Result<[u8; GREETING_BYTES]> {
    ensure!(
        crate::connection::media::valid_credential(token),
        "invalid NFC credential"
    );
    let mut bytes = [0; GREETING_BYTES];
    bytes[..8].copy_from_slice(GREETING_MAGIC);
    bytes[8..].copy_from_slice(token.as_bytes());
    Ok(bytes)
}

/// Authenticates the tablet before any result frame is read.
pub fn check_greeting(bytes: &[u8; GREETING_BYTES], token: &str) -> Result<()> {
    ensure!(&bytes[..8] == GREETING_MAGIC, "unknown NFC greeting");
    let presented = std::str::from_utf8(&bytes[8..]).context("invalid NFC greeting")?;
    ensure!(
        crate::credentials::token_matches(token, presented),
        "NFC greeting authentication failed"
    );
    Ok(())
}

/// Returns the status and the exact body length the caller may then read.
pub fn header(bytes: &[u8; FRAME_HEADER_BYTES]) -> Result<(Status, usize)> {
    let status = Status::try_from(bytes[0])?;
    let length = u32::from_be_bytes(bytes[1..].try_into()?) as usize;
    if status == Status::Read {
        ensure!((1..=MAX_BODY).contains(&length), "invalid NFC read length");
    } else {
        ensure!(length == 0, "NFC refusal carries data");
    }
    Ok((status, length))
}

/// Decodes one complete frame whose declared length must match exactly.
pub fn decode_frame(frame: &[u8]) -> Result<Outcome> {
    ensure!(frame.len() >= FRAME_HEADER_BYTES, "truncated NFC frame");
    let (head, body) = frame.split_at(FRAME_HEADER_BYTES);
    let (status, length) = header(head.try_into()?)?;
    ensure!(body.len() == length, "NFC frame length mismatch");
    decode(status, body)
}

pub fn decode(status: Status, body: &[u8]) -> Result<Outcome> {
    if status != Status::Read {
        ensure!(body.is_empty(), "NFC refusal carries data");
        return Outcome::refused(status);
    }
    let mut reader = Reader(body);
    let tag = read_tag(&mut reader)?;
    ensure!(reader.0.is_empty(), "NFC read has trailing bytes");
    Ok(Outcome::Read(tag))
}

pub fn encode(outcome: &Outcome) -> Vec<u8> {
    let body = match outcome {
        Outcome::Read(tag) => encode_tag(tag),
        Outcome::Refused(_) => Vec::new(),
    };
    let mut frame = Vec::with_capacity(FRAME_HEADER_BYTES + body.len());
    frame.push(outcome.status() as u8);
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    frame
}

fn encode_tag(tag: &Tag) -> Vec<u8> {
    let mut body = vec![tag.id().len() as u8];
    body.extend_from_slice(tag.id());
    body.extend_from_slice(&tag.technologies().to_be_bytes());
    body.push(tag.records().len() as u8);
    for record in tag.records() {
        body.extend_from_slice(&[
            record.tnf() as u8,
            record.kind().len() as u8,
            record.id().len() as u8,
        ]);
        body.extend_from_slice(&(record.payload().len() as u32).to_be_bytes());
        body.extend_from_slice(record.kind());
        body.extend_from_slice(record.id());
        body.extend_from_slice(record.payload());
    }
    body
}

fn read_tag(reader: &mut Reader<'_>) -> Result<Tag> {
    let id_length = reader.byte()?;
    let id = reader.take(usize::from(id_length))?.to_vec();
    let technologies = u16::from_be_bytes(reader.take(2)?.try_into()?);
    let count = usize::from(reader.byte()?);
    ensure!(
        (1..=super::MAX_RECORDS).contains(&count),
        "NFC record count is outside the supported range"
    );
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        records.push(read_record(reader)?);
    }
    Tag::new(id, technologies, records)
}

fn read_record(reader: &mut Reader<'_>) -> Result<Record> {
    let tnf = Tnf::try_from(reader.byte()?)?;
    let kind = usize::from(reader.byte()?);
    let id = usize::from(reader.byte()?);
    let payload = u32::from_be_bytes(reader.take(4)?.try_into()?) as usize;
    ensure!(
        payload <= super::MAX_NDEF_BYTES,
        "NDEF payload is too large"
    );
    Record::new(
        tnf,
        reader.take(kind)?.to_vec(),
        reader.take(id)?.to_vec(),
        reader.take(payload)?.to_vec(),
    )
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        ensure!(length <= self.0.len(), "truncated NFC read");
        let (taken, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(taken)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
}
