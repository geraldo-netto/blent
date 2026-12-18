//! T2111: explain display capacity beside the Tablets setting and the system
//! setup action. The shared T2112 assessment supplies live capacity; platform
//! adapters translate their setup result into [`SetupOutcome`].
use blent_config::display_capacity::Assessment;

/// Outcome of a completed privileged setup run.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "only the Linux adapter supports system setup")
)]
pub(crate) enum SetupOutcome {
    Complete,
    /// Boot configuration provides the requested slots; activation was
    /// explicitly deferred until the next boot.
    RebootRequired {
        boot_capacity: u32,
    },
    /// The preserved boot configuration provides fewer slots than requested,
    /// or its count is unreadable.
    BootCapacityShort {
        boot_capacity: Option<u32>,
        requested: u32,
    },
}

const BOOT_FILE: &str = "/etc/modprobe.d/blent-evdi.conf";

pub(crate) fn setup_message(outcome: &SetupOutcome) -> String {
    match outcome {
        SetupOutcome::Complete => "System setup complete".into(),
        SetupOutcome::RebootRequired { boot_capacity } => format!(
            "Setup saved {boot_capacity} display device(s) for the next boot and deferred \
             activation. Restart the computer, then check Tablets or run blent doctor."
        ),
        SetupOutcome::BootCapacityShort {
            boot_capacity,
            requested,
        } => {
            let current = boot_capacity
                .map_or("no readable initial_device_count".into(), |count| {
                    format!("initial_device_count={count}")
                });
            format!(
                "Setup kept the existing {BOOT_FILE} ({current}), which provides fewer than the \
                 {requested} selected tablet(s). Set initial_device_count={requested} there, \
                 rebuild the initramfs if evdi loads early, then restart."
            )
        }
    }
}

/// One-line live capacity explanation for the Tablets setting.
pub(crate) fn tablets_note(assessment: Assessment) -> String {
    let live = match assessment {
        Assessment::Ready { requested, devices } => {
            format!("{devices} EVDI device(s) ready for {requested} tablet(s).")
        }
        Assessment::Short { requested, devices } => format!(
            "{devices} of {requested} EVDI devices exist. Use Set up display and input in \
             General, then restart if setup defers activation."
        ),
        Assessment::Pending { .. }
        | Assessment::NotLoaded { .. }
        | Assessment::Unavailable { .. } => setup_reason(assessment).into(),
    };
    format!("Each tablet needs its own EVDI device. Linux setup prepares one by default and asks for more when you select them. {live}")
}

/// Why the setup action is shown.
pub(crate) fn setup_reason(assessment: Assessment) -> &'static str {
    match assessment {
        Assessment::Pending { .. } => "Checking EVDI device capacity.",
        Assessment::NotLoaded { .. } => {
            "The EVDI kernel module is not loaded (install evdi/evdi-dkms)."
        }
        Assessment::Unavailable { .. } => "EVDI device capacity could not be read.",
        Assessment::Short { .. } => {
            "More virtual display devices are needed for the configured tablet count."
        }
        Assessment::Ready { .. } => "Touch and pen input need permission to access /dev/uinput.",
    }
}

/// Guidance beside the setup action when live capacity is short.
pub(crate) fn setup_note(assessment: Assessment) -> Option<String> {
    let Assessment::Short { requested, .. } = assessment else {
        return None;
    };
    Some(format!(
        "Setup saves initial_device_count={requested} for the next boot. While Xorg runs it \
         cannot add devices, so restart afterwards. Setup keeps an existing {BOOT_FILE}; if \
         it sets a lower count, edit it, rebuild the initramfs if evdi loads early, then restart."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use blent_config::display_capacity::Observation;

    #[test]
    fn t2111_setup_messages_name_restart_and_preserved_boot_options() {
        assert_eq!(
            setup_message(&SetupOutcome::Complete),
            "System setup complete"
        );
        let reboot = setup_message(&SetupOutcome::RebootRequired { boot_capacity: 3 });
        assert!(reboot.contains("3 display device(s)") && reboot.contains("Restart"));
        for (boot_capacity, shown) in [
            (Some(1), "initial_device_count=1"),
            (None, "no readable initial_device_count"),
        ] {
            let short = setup_message(&SetupOutcome::BootCapacityShort {
                boot_capacity,
                requested: 2,
            });
            for expected in [
                shown,
                BOOT_FILE,
                "initial_device_count=2",
                "initramfs",
                "restart",
            ] {
                assert!(short.contains(expected), "{expected}: {short}");
            }
        }
    }

    #[test]
    fn t2111_tablet_and_setup_notes_follow_the_shared_assessment() {
        let ready = tablets_note(Assessment::new(1, Observation::Devices(1)));
        assert!(
            ready.contains("1 EVDI device(s) ready for 1 tablet(s)"),
            "{ready}"
        );
        assert!(ready.contains("prepares one by default"), "{ready}");
        let short = Assessment::new(2, Observation::Devices(1));
        assert!(tablets_note(short).contains("1 of 2 EVDI devices exist"));
        let note = setup_note(short).unwrap();
        assert!(note.contains("initial_device_count=2") && note.contains("Xorg"));
        let missing = Assessment::new(1, Observation::Unavailable);
        assert!(tablets_note(missing).contains("could not be read"));
        assert_eq!(setup_note(missing), None);
        assert_eq!(
            setup_note(Assessment::new(1, Observation::Devices(1))),
            None
        );
    }
}
