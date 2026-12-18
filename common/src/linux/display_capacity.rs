//! T2112: Linux EVDI observation for the shared display-capacity assessment.
use crate::display_capacity::Observation;
use std::path::Path;

/// A missing count means the module is absent only when the module inventory
/// is available and does not include EVDI.
pub fn observe_evdi(root: &Path) -> Observation {
    match std::fs::read_to_string(root.join("sys/devices/evdi/count")) {
        Ok(text) => text
            .trim()
            .parse()
            .map_or(Observation::Unavailable, Observation::Devices),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing_count(root),
        Err(_) => Observation::Unavailable,
    }
}

fn missing_count(root: &Path) -> Observation {
    let modules = root.join("sys/module");
    if modules.is_dir() && matches!(modules.join("evdi").try_exists(), Ok(false)) {
        Observation::NotLoaded
    } else {
        Observation::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2112_evdi_observation_rejects_missing_and_invalid_counts() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(observe_evdi(root.path()), Observation::Unavailable);
        let module = root.path().join("sys/module/evdi");
        std::fs::create_dir_all(module.parent().unwrap()).unwrap();
        assert_eq!(observe_evdi(root.path()), Observation::NotLoaded);
        std::fs::create_dir(&module).unwrap();
        assert_eq!(observe_evdi(root.path()), Observation::Unavailable);
        let count = root.path().join("sys/devices/evdi/count");
        std::fs::create_dir_all(count.parent().unwrap()).unwrap();
        for (text, expected) in [
            ("0\n", Observation::Devices(0)),
            ("1", Observation::Devices(1)),
            (" 2 \n", Observation::Devices(2)),
            ("4294967295", Observation::Devices(u32::MAX)),
            ("4294967296", Observation::Unavailable),
            ("-1", Observation::Unavailable),
            ("invalid", Observation::Unavailable),
            ("", Observation::Unavailable),
        ] {
            std::fs::write(&count, text).unwrap();
            assert_eq!(observe_evdi(root.path()), expected, "{text:?}");
        }
        std::fs::remove_file(&count).unwrap();
        std::fs::create_dir(&count).unwrap();
        assert_eq!(observe_evdi(root.path()), Observation::Unavailable);
    }
}
