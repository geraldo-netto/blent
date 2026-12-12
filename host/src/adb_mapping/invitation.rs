//! A media profile encodes its own invitation. The lease owns every native command.
use super::{Lease, Target};
use anyhow::{Context, Result};
use blent_config::connection::media::{Connection, Invitation, InvitationResult};

pub(crate) trait AdbInvitation: Sync {
    const FAILURE: &'static str;
    fn command(&self, target: &Target, token: &str) -> Result<String>;
}

impl<P: AdbInvitation> Invitation<P> for Lease {
    fn invite<'a>(&'a self, token: &'a str, profile: &'a P) -> InvitationResult<'a> {
        Box::pin(async move {
            let command = profile.command(self.target(), token)?;
            self.shell(command).await.context(P::FAILURE)
        })
    }
}

impl<P: AdbInvitation> Connection<P> for Lease {
    fn monitor(&self) -> InvitationResult<'_> {
        Box::pin(std::future::pending())
    }

    fn close(&self) -> InvitationResult<'_> {
        Box::pin(Lease::close(self))
    }
}
