//! Saved preferences for media opened from a device window. Transport identity
//! belongs to the record and is injected into the request when sharing starts.
use crate::{
    audio::{AudioOptions, AudioSettings},
    camera::CameraProfile,
    file_storage::{self, PublishOptions},
    model::FileConfig,
    storage::ConfigStore,
    tablets::Identity,
    workspace::Catalog,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io, path::Path};

const LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    pub camera: CameraProfile,
    pub audio: AudioSettings,
}

impl Preferences {
    pub fn from_host(config: &FileConfig) -> Self {
        let mut camera = config.camera.options.clone();
        camera.serial = None;
        camera.usb_peer = None;
        Self {
            camera,
            audio: AudioSettings {
                microphone: without_target(&config.audio.microphone),
                speakers: without_target(&config.audio.speakers),
            },
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.camera.validate()?;
        self.audio.validate()?;
        ensure!(
            self.camera.target()?.is_none()
                && self.audio.microphone.target()?.is_none()
                && self.audio.speakers.target()?.is_none(),
            "Media preferences must use the tablet record's identity"
        );
        Ok(())
    }
}

fn without_target(options: &AudioOptions) -> AudioOptions {
    AudioOptions {
        profile: options.profile,
        serial: None,
        usb_peer: None,
    }
}

fn records(path: &Path) -> Result<Vec<(Identity, Preferences)>> {
    let bytes = match file_storage::read_regular_file_no_follow(path, LIMIT) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let records: Vec<(Identity, Preferences)> = serde_json::from_slice(&bytes)?;
    ensure!(
        records.len() <= Catalog::MAX_DEVICES,
        "Too many saved media profiles"
    );
    let mut keys = HashSet::new();
    for (identity, preferences) in &records {
        ensure!(keys.insert(identity), "Duplicate tablet media profile");
        preferences.validate()?;
    }
    Ok(records)
}

pub fn load(store: &ConfigStore, identity: &Identity) -> Result<Option<Preferences>> {
    identity.validate()?;
    Ok(records(&store.path()?.with_file_name("tablet-media.json"))?
        .into_iter()
        .find(|(target, _)| target == identity)
        .map(|(_, options)| options))
}

pub fn save(store: &ConfigStore, identity: &Identity, preferences: &Preferences) -> Result<()> {
    identity.validate()?;
    preferences.validate()?;
    let path = store.path()?.with_file_name("tablet-media.json");
    store.read_locked(|_| {
        let mut records = records(&path)?;
        records.retain(|(target, _)| target != identity);
        ensure!(
            records.len() < Catalog::MAX_DEVICES,
            "Too many saved media profiles"
        );
        records.push((identity.clone(), preferences.clone()));
        let bytes = serde_json::to_vec(&records)?;
        ensure!(
            bytes.len() as u64 <= LIMIT,
            "Saved tablet media profiles are too large"
        );
        std::fs::create_dir_all(path.parent().context("Missing settings directory")?)?;
        Ok(file_storage::publish(
            &path,
            &bytes,
            PublishOptions::REPLACE_SYNC_PARENT,
        )?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2900_media_profiles_round_trip_by_exact_identity() {
        let directory = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(directory.path().join("config.toml"));
        let first = Identity::Adb("one".into());
        let second = Identity::Adb("two".into());
        let host = FileConfig::default();
        let mut a = Preferences::from_host(&host);
        let mut b = a.clone();
        a.camera.fps = 25;
        b.audio.speakers.profile.buffer_ms = 80;
        assert_eq!(
            b.audio.speakers.profile.direction,
            crate::audio::Direction::Speakers
        );
        assert!(load(&store, &first).unwrap().is_none());
        save(&store, &first, &a).unwrap();
        save(&store, &second, &b).unwrap();
        assert_eq!(load(&store, &first).unwrap(), Some(a.clone()));
        assert_eq!(load(&store, &second).unwrap(), Some(b.clone()));
        b.camera.serial = Some("one".into());
        assert!(save(&store, &second, &b).is_err());
        assert_eq!(load(&store, &first).unwrap(), Some(a));
        assert_eq!(store.load(), host);
    }

    #[test]
    fn t2900_invalid_media_documents_are_rejected_without_overwriting_them() {
        let directory = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(directory.path().join("config.toml"));
        let path = directory.path().join("tablet-media.json");
        let tablet = Identity::Adb("tablet".into());
        let profile = Preferences::from_host(&FileConfig::default());
        let duplicate = serde_json::to_vec(&[(&tablet, &profile), (&tablet, &profile)]).unwrap();
        for invalid in [
            b"not a table".to_vec(),
            duplicate,
            vec![b' '; LIMIT as usize + 1],
        ] {
            std::fs::write(&path, &invalid).unwrap();
            assert!(load(&store, &tablet).is_err());
            assert!(save(&store, &tablet, &profile).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), invalid);
        }
    }
}
