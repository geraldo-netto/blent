//! T1666: shared NFC vectors and bounded construction/decoding properties.
use super::wire::{check_greeting, decode_frame, encode, greeting, header};
use super::*;
use serde_json::Value;

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../testdata/nfc-v1.json")).unwrap()
}

fn status(name: &str) -> Status {
    let names = [
        "read",
        "unsupported",
        "disabled",
        "unauthorized",
        "timed_out",
        "tag_lost",
        "not_ndef",
        "empty",
        "malformed",
        "too_large",
        "cancelled",
    ];
    let index = names.iter().position(|value| *value == name).unwrap();
    Status::try_from(index as u8).unwrap()
}

fn record(value: &Value) -> Result<Record> {
    let field = |name: &str| hex(value[name].as_str().unwrap());
    let tnf = Tnf::try_from(value["tnf"].as_u64().unwrap() as u8)?;
    Record::new(tnf, field("type"), field("id"), field("payload"))
}

/// Builds the described outcome through the public constructors only.
fn outcome(value: &Value) -> Result<Outcome> {
    let status = status(value["status"].as_str().unwrap());
    if status != Status::Read {
        return Outcome::refused(status);
    }
    let tag = &value["tag"];
    let technologies = tag["technologies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| TECHNOLOGIES.iter().position(|known| known == name).unwrap())
        .fold(0u16, |bits, bit| bits | (1 << bit));
    let records = tag["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(record)
        .collect::<Result<Vec<_>>>()?;
    Ok(Outcome::Read(Tag::new(
        hex(tag["id"].as_str().unwrap()),
        technologies,
        records,
    )?))
}

#[test]
fn t1666_shared_vectors_round_trip_between_producer_and_consumer_types() {
    let vectors = vectors();
    for case in vectors["valid"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let expected = outcome(&case["outcome"]).unwrap();
        let frame = hex(case["hex"].as_str().unwrap());
        assert_eq!(encode(&expected), frame, "T1666 encode {name}");
        assert_eq!(
            decode_frame(&frame).unwrap(),
            expected,
            "T1666 decode {name}"
        );
    }
    let names: Vec<_> = vectors["valid"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| status(case["outcome"]["status"].as_str().unwrap()))
        .collect();
    for code in 0..=10 {
        assert!(
            names.contains(&Status::try_from(code).unwrap()),
            "T1666 vector for {code}"
        );
    }
}

#[test]
fn t1666_invalid_fields_and_frames_never_become_outcomes() {
    let vectors = vectors();
    for case in vectors["invalid_fields"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        assert!(outcome(&case["outcome"]).is_err(), "T1666 field {name}");
    }
    for case in vectors["invalid_frames"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let frame = hex(case["hex"].as_str().unwrap());
        assert!(decode_frame(&frame).is_err(), "T1666 frame {name}");
    }
}

#[test]
fn t1666_unavailable_disabled_and_unauthorized_cannot_carry_reads() {
    for code in 1..=10u8 {
        let status = Status::try_from(code).unwrap();
        let refused = Outcome::refused(status).unwrap();
        assert_eq!(encode(&refused), [code, 0, 0, 0, 0]);
        for length in [1u32, 2, MAX_BODY as u32, u32::MAX] {
            let mut bytes = [code, 0, 0, 0, 0];
            bytes[1..].copy_from_slice(&length.to_be_bytes());
            assert!(
                header(&bytes).is_err(),
                "T1666 {status:?} with {length} bytes"
            );
        }
        assert!(wire::decode(status, &[0]).is_err());
    }
    assert!(Outcome::refused(Status::Read).is_err());
    for code in 11..=u8::MAX {
        assert!(Status::try_from(code).is_err());
        assert!(header(&[code, 0, 0, 0, 0]).is_err());
    }
}

#[test]
fn t1666_greeting_requires_magic_and_exact_invitation_credential() {
    let vectors = vectors();
    let token = vectors["greeting"]["token"].as_str().unwrap();
    let bytes = greeting(token).unwrap();
    assert_eq!(
        bytes.to_vec(),
        hex(vectors["greeting"]["hex"].as_str().unwrap())
    );
    assert_eq!(vectors["ack"].as_str().unwrap(), format!("{ACK:02x}"));
    check_greeting(&bytes, token).unwrap();
    assert!(check_greeting(&bytes, &"ab".repeat(32)).is_err());
    for index in 0..GREETING_BYTES {
        let mut changed = bytes;
        changed[index] ^= 0x01;
        assert!(
            check_greeting(&changed, token).is_err(),
            "T1666 byte {index}"
        );
    }
    let mut invalid = bytes;
    invalid[8] = 0xff;
    assert!(check_greeting(&invalid, token).is_err());
    for value in [
        "",
        "short",
        "$(touch ignored)",
        &"AB".repeat(32),
        &"é".repeat(32),
    ] {
        assert!(greeting(value).is_err());
    }
}

#[test]
fn t1666_tag_and_record_bounds_reject_one_past_each_limit() {
    let ndef = NDEF_TECHNOLOGY;
    let empty = || Record::new(Tnf::Empty, vec![], vec![], vec![]).unwrap();
    for length in 0..=MAX_TAG_ID + 1 {
        let tag = Tag::new(vec![7; length], ndef, vec![empty()]);
        assert_eq!(tag.is_ok(), length <= MAX_TAG_ID);
    }
    for count in [0, 1, MAX_RECORDS, MAX_RECORDS + 1] {
        let tag = Tag::new(vec![], ndef, vec![empty(); count]);
        assert_eq!(tag.is_ok(), (1..=MAX_RECORDS).contains(&count));
    }
    for bit in 0..16 {
        let tag = Tag::new(vec![], ndef | (1 << bit), vec![empty()]);
        assert_eq!(
            tag.is_ok(),
            bit < TECHNOLOGIES.len(),
            "T1666 technology bit {bit}"
        );
    }
    assert!(Tag::new(vec![], 1, vec![empty()]).is_err());
    let large = |payload| Record::new(Tnf::External, b"a:b".to_vec(), vec![], vec![0; payload]);
    let at_limit = large(MAX_NDEF_BYTES - 3).unwrap();
    let tag = Tag::new(vec![], ndef, vec![at_limit.clone()]).unwrap();
    let frame = encode(&Outcome::Read(tag.clone()));
    assert_eq!(decode_frame(&frame).unwrap(), Outcome::Read(tag));
    assert!(Tag::new(vec![], ndef, vec![large(MAX_NDEF_BYTES - 2).unwrap()]).is_err());
    assert!(Tag::new(vec![], ndef, vec![at_limit, empty(), large(1).unwrap()]).is_err());
    assert!(large(MAX_NDEF_BYTES + 1).is_err());
    for length in [255usize, 256] {
        let record = Record::new(Tnf::Media, vec![b'a'; length], vec![b'i'; 1], vec![]);
        assert_eq!(record.is_ok(), length == 255);
        let record = Record::new(Tnf::Media, vec![b'a'], vec![b'i'; length], vec![]);
        assert_eq!(record.is_ok(), length == 255);
    }
}

#[test]
fn t1666_every_truncation_of_a_valid_read_is_rejected() {
    let vectors = vectors();
    for case in vectors["valid"].as_array().unwrap() {
        let frame = hex(case["hex"].as_str().unwrap());
        for length in 0..frame.len() {
            assert!(decode_frame(&frame[..length]).is_err());
            if length > FRAME_HEADER_BYTES {
                let body = &frame[FRAME_HEADER_BYTES..length];
                assert!(wire::decode(Status::Read, body).is_err());
            }
        }
    }
}

#[test]
fn t1666_profile_requires_bounded_wait_and_one_explicit_target() {
    let mut profile = NfcProfile::default();
    profile.validate().unwrap();
    for wait in [0, 4, 5, 30, 120, 121, u16::MAX] {
        profile.wait_seconds = wait;
        assert_eq!(profile.validate().is_ok(), (5..=120).contains(&wait));
    }
    profile.wait_seconds = DEFAULT_WAIT_SECONDS;
    profile.serial = Some("private-test".into());
    profile.validate().unwrap();
    for invalid in ["", "line\nbreak"] {
        profile.serial = Some(invalid.into());
        assert!(profile.validate().is_err());
    }
    profile.serial = Some("private-test".into());
    profile.usb_peer = Some("a".repeat(64));
    assert!(profile.validate().is_err());
}

#[test]
fn t1666_technology_names_follow_the_independent_bit_order() {
    let tag = Tag::new(
        vec![],
        NDEF_TECHNOLOGY | 1 | (1 << 9),
        vec![Record::new(Tnf::Empty, vec![], vec![], vec![]).unwrap()],
    )
    .unwrap();
    let names: Vec<_> = tag.technology_names().collect();
    assert_eq!(names, ["nfc_a", "ndef", "nfc_barcode"]);
    for code in 0..=u8::MAX {
        assert_eq!(Tnf::try_from(code).is_ok(), code <= 5);
    }
}
