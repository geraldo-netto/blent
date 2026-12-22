//! Independent media transport contracts. Selection grants no connection authority,
//! remote consent, native-device ownership or physical qualification.
use crate::tablets::Identity;
use anyhow::Result;
use std::{future::Future, pin::Pin};

/// Implemented connection adapters, independent of OS/device types. Availability
/// grants no permission or physical qualification; callers disclose validation
/// separately. Default means no implemented backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transports {
    pub adb: bool,
    pub usb: bool,
}

impl Transports {
    pub fn available(self) -> bool {
        self.adb || self.usb
    }

    pub fn supports(self, target: &Option<Identity>) -> bool {
        match target {
            None | Some(Identity::Adb(_)) => self.adb,
            Some(Identity::UsbPeer(_)) => self.usb,
        }
    }
}

pub type InvitationResult<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

/// Requesting an invitation is independent of capture and OS output devices.
/// Success means the transport accepted the request, not permission or media delivery.
/// Concrete adapters retain their own authority and cleanup ownership separately.
pub trait Invitation<P>: Send + Sync {
    fn invite<'a>(&'a self, credential: &'a str, profile: &'a P) -> InvitationResult<'a>;
}

/// Pipeline supervision is separate from invitation acceptance. Monitoring stays
/// pending while this original connection is usable; loss returns an error.
/// Close revokes promptly and waits boundedly for cleanup. An error does not
/// prove retirement: adapters retain uncertain native ownership independently.
pub trait Connection<P>: Invitation<P> {
    fn monitor(&self) -> InvitationResult<'_>;
    fn close(&self) -> InvitationResult<'_>;
    /// True only when the original route explicitly reported a current request.
    fn permission_required(&self) -> bool {
        false
    }
}

/// Fixed lowercase-hex media credentials, separate from profile/selection data.
/// Check bytes before any decoder slices a UTF-8 string at protocol offsets.
pub fn valid_credential(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Original target binding is independent of native lookup and media permission.
pub mod original;
