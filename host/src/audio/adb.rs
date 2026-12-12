//! Audio-specific arguments for the shared native ADB invitation.
use crate::adb_mapping::{invitation::AdbInvitation, Target};
use anyhow::{ensure, Result};
use blent_config::{android::Component, audio::AudioProfile};

impl AdbInvitation for AudioProfile {
    const FAILURE: &'static str =
        "Tablet did not accept audio request. Install updated Blent and open it.";

    fn command(&self, target: &Target, token: &str) -> Result<String> {
        self.validate()?;
        ensure!(
            blent_config::connection::media::valid_credential(token),
            "invalid audio invitation credential"
        );
        let port = target.port()?;
        Ok(format!("{} --es token {token} --ei port {port} --ei direction {} --ei processing {} --ei buffer_ms {} --ez background {}\n", Component::AudioReceiver.command(), self.direction as u8, self.processing as u8, self.buffer_ms, self.background))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use std::time::Duration;

    struct Fixture(crate::adb_mapping::Target);
    impl Fixture {
        async fn invite(&self, token: &str, profile: &AudioProfile) -> Result<()> {
            self.0
                .test_shell(
                    profile.command(&self.0, token)?,
                    "Tablet did not accept audio request",
                )
                .await
                .context("Tablet did not accept audio request")
        }
        async fn monitor(&self) -> Result<()> {
            std::future::pending().await
        }
    }
    #[tokio::test]
    async fn t992_audio_adb_invitation_rejects_raw_shell_values_before_native_work() {
        let root = tempfile::tempdir().unwrap();
        let bridge = Fixture(crate::adb_mapping::Target {
            adb: root.path().join("missing-adb"),
            serial: "original".into(),
            remote: "tcp:1234".into(),
            local: "tcp:4321".into(),
        });
        let mut profile = AudioProfile::new(blent_config::audio::Direction::Speakers);
        for token in ["short", "$(touch ignored)", "é"] {
            assert!(bridge
                .invite(token, &profile)
                .await
                .unwrap_err()
                .to_string()
                .contains("credential"));
        }
        profile.buffer_ms = 21;
        assert!(bridge.invite(&"ab".repeat(32), &profile).await.is_err());
        let monitor = bridge.monitor();
        assert!(tokio::time::timeout(Duration::from_millis(1), monitor)
            .await
            .is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
    #[tokio::test]
    async fn t1205_audio_requires_exact_single_current_broadcast_acknowledgement() {
        let root = tempfile::tempdir().unwrap();
        for (stdout, expected) in crate::adb_command::broadcast_tests::cases() {
            let bridge = Fixture(crate::adb_mapping::Target {
                adb: crate::adb_command::broadcast_tests::fixture(root.path(), &stdout, true),
                serial: "private-test".into(),
                remote: "tcp:34567".into(),
                local: "tcp:12345".into(),
            });
            let profile = AudioProfile::new(blent_config::audio::Direction::Speakers);
            let accepted = bridge.invite(&"ab".repeat(32), &profile).await.is_ok();
            assert_eq!(accepted, expected, "T1205 audio acknowledgement {stdout:?}");
        }
    }
    #[tokio::test]
    async fn t1205_audio_command_failure_cannot_grant_acceptance_or_leak_credential() {
        let root = tempfile::tempdir().unwrap();
        let bridge = Fixture(crate::adb_mapping::Target {
            adb: crate::adb_command::broadcast_tests::fixture(
                root.path(),
                b"Broadcast completed: result=1\n",
                false,
            ),
            serial: "private-test".into(),
            remote: "tcp:34567".into(),
            local: "tcp:12345".into(),
        });
        let credential = "ab".repeat(32);
        let profile = AudioProfile::new(blent_config::audio::Direction::Microphone);
        let error = bridge
            .invite(&credential, &profile)
            .await
            .unwrap_err()
            .to_string();
        assert!(!error.contains(&credential));
        assert!(error.contains("did not accept audio"));
    }
}
