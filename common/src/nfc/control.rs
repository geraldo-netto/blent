//! T1668: UI-facing one-shot NFC read control, independent of transports.
//! A status carries an outcome only after the original attempt finished.
use super::{NfcProfile, Outcome, Status};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NfcState {
    #[default]
    Idle,
    Starting,
    /// The tablet accepted the request; the host waits for its one outcome.
    Waiting,
    Stopping,
    /// The attempt delivered one explicit outcome, possibly a refusal.
    Finished,
    Failed,
}

impl NfcState {
    /// Controls retain Stop until the original attempt actually ends.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Waiting | Self::Stopping)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NfcStatus {
    pub state: NfcState,
    pub detail: String,
    /// Present only in `Finished`. Shared so status snapshots never copy tag data.
    pub outcome: Option<Arc<Outcome>>,
    /// Increments once per finished attempt so a consumer handles each outcome once.
    pub completion: u64,
}

/// One manual read at a time. Native construction belongs to a platform factory.
pub trait NfcController {
    fn close(self: Box<Self>) -> crate::retirement::Fence;
    fn start(&self, profile: NfcProfile) -> anyhow::Result<crate::media_start::Start>;
    fn stop(&self);
    fn status(&self) -> NfcStatus;
}

/// User-facing explanation of one outcome; never includes tag contents.
pub fn describe(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Read(tag) => match tag.records().len() {
            1 => "Read 1 record.".into(),
            count => format!("Read {count} records."),
        },
        Outcome::Refused(status) => refusal(*status).into(),
    }
}

/// Indexed by the shared wire status code.
const REFUSALS: [&str; 11] = [
    "Read.",
    "This tablet has no NFC reader.",
    "NFC is off on the tablet. Turn it on in Android settings.",
    "The tablet did not allow NFC sharing with this computer.",
    "No tag was presented to the tablet in time.",
    "The tag moved away during reading. Try again.",
    "The tag has no NDEF data that Blent can read.",
    "The tag has no NDEF records.",
    "The tag data is malformed.",
    "The tag data exceeds the 64 KiB limit.",
    "Reading was cancelled on the tablet.",
];

fn refusal(status: Status) -> &'static str {
    REFUSALS[status as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nfc::{Record, Tag, Tnf, NDEF_TECHNOLOGY};

    #[test]
    fn t1668_every_outcome_has_a_distinct_explanation_without_tag_data() {
        let mut seen = std::collections::BTreeSet::new();
        for code in 1..=10 {
            let status = Status::try_from(code).unwrap();
            let text = describe(&Outcome::refused(status).unwrap());
            assert!(
                seen.insert(text),
                "T1668 duplicate explanation for {status:?}"
            );
        }
        assert_eq!(refusal(Status::Read), "Read.");
        let record = |payload: &[u8]| {
            Record::new(Tnf::WellKnown, b"T".to_vec(), vec![], payload.to_vec()).unwrap()
        };
        let one = Tag::new(vec![1], NDEF_TECHNOLOGY, vec![record(b"\x02ensecret")]).unwrap();
        let text = describe(&Outcome::Read(one));
        assert_eq!(text, "Read 1 record.");
        let two = Tag::new(vec![], NDEF_TECHNOLOGY, vec![record(b"a"), record(b"b")]).unwrap();
        assert_eq!(describe(&Outcome::Read(two)), "Read 2 records.");
    }

    #[test]
    fn t1668_only_unfinished_attempts_are_active() {
        use NfcState::*;
        for (state, active) in [
            (Idle, false),
            (Starting, true),
            (Waiting, true),
            (Stopping, true),
            (Finished, false),
            (Failed, false),
        ] {
            assert_eq!(state.is_active(), active, "{state:?}");
        }
        assert_eq!(NfcStatus::default().state, Idle);
    }
}
