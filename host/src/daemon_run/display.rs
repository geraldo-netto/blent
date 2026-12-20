//! Optional administrator-installed capacity operation. Never change boot
//! configuration, unload a driver or consume a card on behalf of a session.
use blent_config::{
    commands::AsyncCommandExt, display_capacity::Assessment, linux::display_capacity::observe_evdi,
};
use std::path::Path;
use tokio::process::Command;

pub(super) async fn prepare(config: &crate::config::FileConfig, helper: &Path) {
    if config.pen_only {
        return;
    }
    let capacity = Assessment::new(config.max_tablets, observe_evdi(Path::new("/")));
    if let Err(error) = provision(capacity, helper, "/usr/bin/pgrep", "/usr/bin/pkexec").await {
        tracing::warn!(%error, "Display capacity deferred. Preserve existing devices and check evdi initial_device_count={} before reboot", capacity.requested());
    }
}

async fn provision(
    capacity: Assessment,
    helper: &Path,
    inventory: &str,
    authorize: &str,
) -> anyhow::Result<()> {
    if !matches!(
        capacity,
        Assessment::Short { .. } | Assessment::NotLoaded { .. }
    ) || !helper.is_file()
    {
        return Ok(());
    }
    // Avoid a password prompt on a known unsafe seat. Guarded setup repeats
    // the global inventory before load and while holding the capacity lock.
    let servers = Command::new(inventory)
        .args(["-x", "Xorg|Xorg[.]wrap|X|Xwayland"])
        .output_bounded()
        .await?;
    anyhow::ensure!(
        servers.status.code() == Some(1),
        "Xorg, Xwayland or unknown server status"
    );
    let result = Command::new(authorize)
        .arg(helper)
        .arg(capacity.requested().to_string())
        .output_input_retained_observed(None, &|_| {})
        .await?;
    anyhow::ensure!(
        result.status.success(),
        "EVDI activation declined or failed ({})",
        result.status
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use blent_config::display_capacity::Observation;

    #[tokio::test]
    async fn t2749_only_confirmed_missing_capacity_can_request_activation() {
        let root = tempfile::tempdir().unwrap();
        let helper = root.path().join("helper");
        let request =
            |state, inventory| provision(Assessment::new(4, state), &helper, inventory, "/bin/sh");
        request(Observation::NotLoaded, "/missing").await.unwrap();
        std::fs::write(&helper, "test \"$#\" = 1 && test \"$1\" = 4").unwrap();
        for state in [
            Observation::Pending,
            Observation::Unavailable,
            Observation::Devices(4),
        ] {
            request(state, "/missing").await.unwrap();
        }
        for state in [
            Observation::NotLoaded,
            Observation::Devices(0),
            Observation::Devices(3),
        ] {
            assert!(request(state, "/missing").await.is_err());
            assert!(request(state, "/bin/true").await.is_err());
            request(state, "/bin/false").await.unwrap();
        }
        std::fs::write(&helper, "exit 126").unwrap();
        assert!(request(Observation::NotLoaded, "/bin/false").await.is_err());
    }

    #[tokio::test]
    async fn t2749_existing_capacity_and_input_only_start_without_growth() {
        for pen_only in [true, false] {
            let config = crate::config::FileConfig {
                pen_only,
                ..Default::default()
            };
            prepare(&config, Path::new("/")).await;
        }
    }
}
