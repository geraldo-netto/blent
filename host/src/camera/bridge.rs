//! Camera-specific arguments for the shared native ADB invitation.
use crate::adb_mapping::invitation::AdbInvitation;
use crate::adb_mapping::Target;
use anyhow::{ensure, Result};
#[cfg(test)]
use blent_config::camera::connection::{Invitation, InvitationResult};
use blent_config::{
    android::Component,
    camera::{connection::validate_credential, CameraProfile},
};

impl AdbInvitation for CameraProfile {
    const FAILURE: &'static str = "ADB camera invitation failed";

    fn command(&self, target: &Target, token: &str) -> Result<String> {
        // Only hex and typed numbers enter the remote shell command. The serial
        // stays a distinct local argv element, including spaces/metacharacters.
        validate_credential(token)?;
        let capture = self.invitation_profile()?;
        ensure!(
            self.usb_peer.is_none(),
            "ADB camera invitation cannot target USB"
        );
        let port = target.port()?;
        let lens = capture.lens;
        Ok(format!(
            "{} --es token {token} --ei port {port} --ei width {} --ei height {} --ei fps {} --ei lens {lens} --ez background {} --ei bitrate {} --ei freshness_ms {} --ez adaptive_bitrate {} --ei min_bitrate {}\n",
            Component::CameraReceiver.command(), capture.width, capture.height, capture.fps, capture.background, capture.bitrate, capture.freshness_ms, capture.adaptive, capture.min_bitrate,
        ))
    }
}

impl Target {
    #[cfg(test)]
    pub async fn invite(&self, token: &str, options: &CameraProfile) -> Result<()> {
        self.test_shell(
            options.command(self, token)?,
            "ADB camera invitation failed",
        )
        .await
    }
}

// Borrowed native-command fixtures exercise invitation encoding/ACK behavior.
// They do not create a mapping; production Connections always own a Lease.
#[cfg(test)]
impl Invitation<CameraProfile> for Target {
    fn invite<'a>(
        &'a self,
        credential: &'a str,
        profile: &'a CameraProfile,
    ) -> InvitationResult<'a> {
        Box::pin(Target::invite(self, credential, profile))
    }
}

#[cfg(test)]
impl blent_config::camera::connection::Connection<CameraProfile> for Target {
    fn monitor(&self) -> InvitationResult<'_> {
        Box::pin(std::future::pending())
    }
    fn close(&self) -> InvitationResult<'_> {
        Box::pin(std::future::ready(Ok(())))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn t539_cleanup_preserves_other_reverse_mappings() {
        use blent_config::adb_reverse::temporary::{route, Route};
        assert_eq!(
            route(
                "Usb tcp:9999 tcp:1234\nUsb tcp:8890 tcp:8890",
                "tcp:9999",
                "tcp:1234"
            )
            .unwrap(),
            Route::Owned
        );
        assert_eq!(
            route("Usb tcp:9999 tcp:1235", "tcp:9999", "tcp:1234").unwrap(),
            Route::Foreign
        );
        for line in ["", "tcp:9999 tcp:1234", "Usb tcp:9999 tcp:1234 extra"] {
            assert_ne!(route(line, "tcp:9999", "tcp:1234").ok(), Some(Route::Owned));
        }
    }
}
