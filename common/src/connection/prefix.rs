//! Allocation-free connection magic and version validation.
use anyhow::{ensure, Result};

pub(super) fn validate(input: &[u8], expected: &[u8], message: &'static str) -> Result<()> {
    ensure!(input.get(..expected.len()) == Some(expected), "{message}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate;
    use crate::connection::{
        management, registration,
        wire::{Channel, Header, Kind, HEADER_BYTES},
    };

    #[test]
    fn t2277_shared_prefix_check_preserves_codec_errors_and_roundtrips() {
        assert!(validate(b"BL", b"BL", "invalid prefix").is_ok());
        assert!(validate(b"BL", b"BM", "invalid prefix").is_err());
        assert!(validate(b"B", b"BL", "invalid prefix").is_err());

        let header = Header {
            kind: Kind::Close,
            channel: Channel::Control,
            session: 1,
            generation: 1,
            sequence: 0,
            length: 0,
            credit: 0,
        };
        let mut wire = [0; HEADER_BYTES];
        header.encode(&mut wire).unwrap();
        assert_eq!(&wire[..5], b"BLNT\x01");
        assert_eq!(Header::decode(&wire).unwrap(), header);
        assert_eq!(
            Header::decode(&wire[..4]).unwrap_err().to_string(),
            "invalid header length"
        );
        wire[0] = b'X';
        assert_eq!(
            Header::decode(&wire).unwrap_err().to_string(),
            "invalid header prefix"
        );

        let message = management::Message::Capabilities(1);
        let mut management_bytes = [0; management::MAX_RECORD];
        let length = message.encode(&mut management_bytes).unwrap();
        assert_eq!(&management_bytes[..5], b"BLMG\x01");
        assert!(management::Message::decode(&management_bytes[..length]).unwrap() == message);
        assert_eq!(
            management::Message::decode(&[]).err().unwrap().to_string(),
            "truncated management header"
        );
        management_bytes[0] = b'X';
        assert_eq!(
            management::Message::decode(&management_bytes[..length])
                .err()
                .unwrap()
                .to_string(),
            "invalid management prefix"
        );

        let message = registration::Message::Rejected {
            request: 1,
            reason: registration::Rejection::Invalid,
        };
        let mut registration_bytes = message.encode().unwrap();
        assert_eq!(&registration_bytes[..5], b"BLRG\x01");
        assert!(registration::Message::decode(&registration_bytes).unwrap() == message);
        assert_eq!(
            registration::Message::decode(&[])
                .err()
                .unwrap()
                .to_string(),
            "invalid registration packet size"
        );
        registration_bytes[0] = b'X';
        assert_eq!(
            registration::Message::decode(&registration_bytes)
                .err()
                .unwrap()
                .to_string(),
            "invalid registration prefix"
        );
    }
}
