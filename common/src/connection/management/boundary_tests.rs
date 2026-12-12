//! T981: bounded shared wire/schema inputs, including every unknown byte tag.
use super::*;

#[test]
fn t2226_streaming_decoder_handles_split_records_and_truncation() {
    let message = Message::Capabilities(Resource::CAPABILITY_MASK);
    let mut bytes = [0; MAX_RECORD];
    let length = message.encode(&mut bytes).unwrap();
    assert!(Message::decode(&bytes[..length]).unwrap() == message);

    let mut decoder = Decoder::new();
    for byte in &bytes[..length - 1] {
        let (consumed, record) = decoder.feed(std::slice::from_ref(byte)).unwrap();
        assert_eq!(consumed, 1);
        assert!(record.is_none());
    }
    let (consumed, record) = decoder.feed(&bytes[length - 1..length]).unwrap();
    assert_eq!(consumed, 1);
    assert!(record.is_some_and(|record| record == message));
    decoder.end().unwrap();

    let mut truncated = Decoder::new();
    let (consumed, record) = truncated.feed(&bytes[..length - 1]).unwrap();
    assert_eq!(consumed, length - 1);
    assert!(record.is_none());
    assert!(truncated.end().is_err());
}

#[test]
fn t981_every_resource_byte_accepts_only_the_fixed_wire_mapping() {
    let known = [
        (1, Resource::DisplaySession),
        (2, Resource::Camera),
        (3, Resource::Microphone),
        (4, Resource::Speakers),
        (5, Resource::Nfc),
    ];
    for raw in 0..=u8::MAX {
        let expected = known
            .iter()
            .find(|(tag, _)| *tag == raw)
            .map(|(_, value)| *value);
        assert_eq!(
            Resource::try_from(raw).ok(),
            expected,
            "T981 resource tag {raw}"
        );
        if let Some(value) = expected {
            assert_eq!(value as u8, raw);
        }
    }
}

#[test]
fn t981_every_outcome_byte_accepts_only_the_fixed_wire_mapping() {
    let known = [
        (0, Outcome::Admitted),
        (1, Outcome::Unavailable),
        (2, Outcome::PermissionRequired),
        (3, Outcome::PermissionDenied),
        (4, Outcome::Busy),
        (5, Outcome::Revoked),
        (6, Outcome::Failed),
    ];
    for raw in 0..=u8::MAX {
        let expected = known
            .iter()
            .find(|(tag, _)| *tag == raw)
            .map(|(_, value)| *value);
        assert_eq!(
            Outcome::try_from(raw).ok(),
            expected,
            "T981 outcome tag {raw}"
        );
        if let Some(value) = expected {
            assert_eq!(value as u8, raw);
        }
    }
}

#[test]
fn t981_every_reason_byte_accepts_only_the_fixed_wire_mapping() {
    let known = [
        (0, Reason::Requested),
        (1, Reason::ConnectionLost),
        (2, Reason::WorkerFailed),
        (3, Reason::TimedOut),
        (4, Reason::PermissionRevoked),
    ];
    for raw in 0..=u8::MAX {
        let expected = known
            .iter()
            .find(|(tag, _)| *tag == raw)
            .map(|(_, value)| *value);
        assert_eq!(
            Reason::try_from(raw).ok(),
            expected,
            "T981 reason tag {raw}"
        );
        if let Some(value) = expected {
            assert_eq!(value as u8, raw);
        }
    }
}

#[test]
fn t981_audio_profile_boundaries_reject_invalid_values_and_other_resource_kinds() {
    for processing in 0..=u8::MAX {
        for buffer_ms in [0, 1, 19, 20, 21, 40, 199, 200, 201, u16::MAX] {
            for background in [false, true] {
                let audio = Audio {
                    processing,
                    buffer_ms,
                    background,
                };
                let valid = matches!(processing, 1 | 2) && matches!(buffer_ms, 20 | 40 | 200);
                assert_eq!(audio.validate().is_ok(), valid);
                assert_eq!(
                    Profile::Audio(audio).validate(Resource::Microphone).is_ok(),
                    valid
                );
                assert_eq!(
                    Profile::Audio(audio).validate(Resource::Speakers).is_ok(),
                    valid
                );
                assert!(Profile::Audio(audio).validate(Resource::Camera).is_err());
                assert!(Profile::Audio(audio)
                    .validate(Resource::DisplaySession)
                    .is_err());
            }
        }
    }
    for buffer_ms in 20..=200 {
        let audio = Audio {
            processing: 1,
            buffer_ms,
            background: false,
        };
        assert_eq!(audio.validate().is_ok(), buffer_ms % 10 == 0);
    }
}
