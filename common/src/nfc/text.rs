//! T1904: plain-text rendering of one read for the desktop clipboard. It
//! decodes standard Text and URI records and shows everything else as hex;
//! it never opens, resolves or executes record contents.
use super::{Record, Tag, Tnf};

/// NFC Forum URI record identifier codes 0x00–0x23.
const URI_PREFIXES: [&str; 36] = [
    "",
    "http://www.",
    "https://www.",
    "http://",
    "https://",
    "tel:",
    "mailto:",
    "ftp://anonymous:anonymous@",
    "ftp://ftp.",
    "ftps://",
    "sftp://",
    "smb://",
    "nfs://",
    "ftp://",
    "dav://",
    "news:",
    "telnet://",
    "imap:",
    "rtsp://",
    "urn:",
    "pop:",
    "sip:",
    "sips:",
    "tftp:",
    "btspp://",
    "btl2cap://",
    "btgoep://",
    "tcpobex://",
    "irdaobex://",
    "file://",
    "urn:epc:id:",
    "urn:epc:tag:",
    "urn:epc:pat:",
    "urn:epc:raw:",
    "urn:epc:",
    "urn:nfc:",
];

/// One line per non-empty record, in tag order.
pub fn clipboard_text(tag: &Tag) -> String {
    tag.records()
        .iter()
        .filter(|record| record.tnf() != Tnf::Empty)
        .map(record_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn record_text(record: &Record) -> String {
    match (record.tnf(), record.kind()) {
        (Tnf::WellKnown, b"T") => text(record.payload()),
        (Tnf::WellKnown, b"U") => uri(record.payload()),
        (Tnf::AbsoluteUri, kind) => String::from_utf8(kind.to_vec()).ok(),
        (Tnf::Media, kind) if kind.starts_with(b"text/") => {
            String::from_utf8(record.payload().to_vec()).ok()
        }
        _ => None,
    }
    .unwrap_or_else(|| raw(record))
}

/// Text record: status byte (bit 7 UTF-16, bits 0–5 language length).
fn text(payload: &[u8]) -> Option<String> {
    let (&status, rest) = payload.split_first()?;
    let body = rest.get(usize::from(status & 0x3f)..)?;
    if status & 0x80 == 0 {
        return String::from_utf8(body.to_vec()).ok();
    }
    utf16(body)
}

/// UTF-16 defaults to big-endian; a byte-order mark selects the order.
fn utf16(body: &[u8]) -> Option<String> {
    if !body.len().is_multiple_of(2) {
        return None;
    }
    let little = body.starts_with(&[0xff, 0xfe]);
    let skip = usize::from(little || body.starts_with(&[0xfe, 0xff])) * 2;
    let units = body[skip..].as_chunks::<2>().0.iter().map(|&pair| {
        if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .ok()
}

fn uri(payload: &[u8]) -> Option<String> {
    let (&code, rest) = payload.split_first()?;
    let prefix = URI_PREFIXES.get(usize::from(code))?;
    Some(format!("{prefix}{}", std::str::from_utf8(rest).ok()?))
}

fn raw(record: &Record) -> String {
    let kind = String::from_utf8_lossy(record.kind());
    format!("{:?} {kind}: {}", record.tnf(), hex(record.payload()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nfc::NDEF_TECHNOLOGY;

    fn tag(records: Vec<Record>) -> Tag {
        Tag::new(vec![1], NDEF_TECHNOLOGY, records).unwrap()
    }
    fn record(tnf: Tnf, kind: &[u8], payload: &[u8]) -> Record {
        Record::new(tnf, kind.to_vec(), vec![], payload.to_vec()).unwrap()
    }

    #[test]
    fn t1904_text_uri_and_media_records_decode_without_interpretation() {
        let records = vec![
            record(Tnf::WellKnown, b"T", b"\x02enHello"),
            record(Tnf::Empty, b"", b""),
            record(Tnf::WellKnown, b"T", b"\x82en\x00H\x00i"),
            record(Tnf::WellKnown, b"T", b"\x80\xff\xfeH\x00"),
            record(Tnf::WellKnown, b"T", b"\x80\xfe\xff\x00H"),
            record(Tnf::WellKnown, b"U", b"\x04example.com/$(reboot)"),
            record(Tnf::AbsoluteUri, b"urn:x", b""),
            record(Tnf::Media, b"text/plain", b"line"),
            record(Tnf::Media, b"image/png", b"\x89P"),
            record(Tnf::External, b"a:b", b"\x00\xff"),
            record(Tnf::Unknown, b"", b"\x01"),
        ];
        assert_eq!(
            clipboard_text(&tag(records)),
            "Hello\nHi\nH\nH\nhttps://example.com/$(reboot)\nurn:x\nline\nMedia image/png: 8950\nExternal a:b: 00ff\nUnknown : 01"
        );
        assert_eq!(clipboard_text(&tag(vec![record(Tnf::Empty, b"", b"")])), "");
    }

    #[test]
    fn t1904_malformed_text_and_uri_fall_back_to_bounded_hex() {
        let cases: [(&[u8], &[u8], &str); 8] = [
            (b"T", b"", "WellKnown T: "),
            (b"T", b"\x05en", "WellKnown T: 05656e"),
            (b"T", b"\x00\xff", "WellKnown T: 00ff"),
            (b"T", b"\x80\x00", "WellKnown T: 8000"),
            (b"T", b"\x80\xd8\x00", "WellKnown T: 80d800"),
            (b"U", b"", "WellKnown U: "),
            (b"U", b"\x24x", "WellKnown U: 2478"),
            (b"U", b"\x01\xff", "WellKnown U: 01ff"),
        ];
        for (kind, payload, expected) in cases {
            let text = clipboard_text(&tag(vec![record(Tnf::WellKnown, kind, payload)]));
            assert_eq!(text, expected, "T1904 {payload:?}");
        }
        for code in 0..=255u8 {
            let text = clipboard_text(&tag(vec![record(Tnf::WellKnown, b"U", &[code, b'a'])]));
            assert_eq!(text.ends_with('a'), code <= 0x23, "T1904 URI code {code}");
        }
        let media = clipboard_text(&tag(vec![record(Tnf::Media, b"text/plain", b"\xff")]));
        assert_eq!(media, "Media text/plain: ff");
        let uri = clipboard_text(&tag(vec![record(Tnf::AbsoluteUri, b"\xff", b"")]));
        assert_eq!(uri, "AbsoluteUri \u{fffd}: ");
    }
}
