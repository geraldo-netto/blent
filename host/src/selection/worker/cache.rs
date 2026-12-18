//! Durable environment tuning; current compatibility and render receipts remain mandatory.
use super::{Candidate, EncoderSettings};
use crate::selection::trial::Observation;
use blent_config::encoding::RENDER_TRIAL_SAMPLE_LIMIT;
use blent_config::negotiation::DecoderChoice;
use serde::{Deserialize, Serialize};
use std::{io::Read, path::PathBuf};

mod context;
mod quarantine;
mod retention;
#[cfg(test)]
pub(super) mod tests;
const MAX_BYTES: u64 = 65536;

pub(super) struct Cache {
    scope: blent::native_scope::Scope,
    path: PathBuf,
    // At most one opened winner per selection. Keep the inode alive through
    // invalidation so an evicted file cannot be confused with a reused inode.
    winner: std::sync::Mutex<Option<Publication>>,
    fingerprint: String,
    lease: Option<Box<dyn blent::capture_contract::ProfileLease>>,
}

struct Publication {
    file: std::fs::File,
    rejected: bool,
    fingerprint: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: u32,
    workers: u32,
    fingerprint: String,
    saved_at: u64,
    encoder: String,
    decoder: DecoderChoice,
    observation: Observation,
    quality_db: f64,
    measurement: super::Measurement,
}

impl Cache {
    pub async fn lookup(
        self: &std::sync::Arc<Self>,
        snapshot: &EncoderSettings,
    ) -> Option<Candidate> {
        let cache = self.clone();
        let snapshot = snapshot.clone();
        self.scope
            .blocking(move |_| cache.load(now(), &snapshot))
            .await
            .ok()
            .flatten()
    }

    pub async fn discard(self: &std::sync::Arc<Self>) {
        let cache = self.clone();
        if self
            .scope
            .blocking(move |_| cache.invalidate())
            .await
            .is_err()
        {
            tracing::debug!("Failed tuning record could not be retired");
        }
    }

    pub async fn remember(self: &std::sync::Arc<Self>, candidate: &Candidate) {
        let cache = self.clone();
        let candidate = candidate.clone();
        let result = self
            .scope
            .blocking(move |_| cache.save(now(), &candidate))
            .await;
        if !matches!(result, Ok(Ok(()))) {
            tracing::debug!("Measured profile could not be persisted");
        }
    }

    pub fn active(&self) -> bool {
        self.lease.as_ref().is_none_or(|lease| lease.active())
    }

    fn read(&self) -> Option<(Record, std::fs::File)> {
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        let mut data = Vec::new();
        (&file).take(MAX_BYTES + 1).read_to_end(&mut data).ok()?;
        if data.len() as u64 > MAX_BYTES {
            return None;
        }
        Some((serde_json::from_slice(&data).ok()?, file))
    }

    pub fn load(&self, now: u64, snapshot: &EncoderSettings) -> Option<Candidate> {
        if !self.active() {
            return None;
        }
        let (record, file) = self.read()?;
        if record.fingerprint != self.fingerprint || !record.valid(now) {
            return None;
        }
        let candidate = compatible(&record, snapshot)?;
        self.pin(file).ok()?;
        Some(candidate)
    }

    pub fn save(&self, now: u64, candidate: &Candidate) -> anyhow::Result<()> {
        anyhow::ensure!(self.active(), "retired cache context");
        let record = Record {
            schema: 3,
            workers: candidate.measurement.workers_requested,
            fingerprint: self.fingerprint.clone(),
            saved_at: now,
            encoder: candidate.measurement.encoder.clone(),
            decoder: candidate
                .decoder
                .clone()
                .ok_or_else(|| anyhow::anyhow!("missing decoder"))?,
            observation: candidate
                .observation
                .clone()
                .ok_or_else(|| anyhow::anyhow!("missing measurement"))?,
            quality_db: candidate.measurement.quality_db.unwrap_or(f64::NAN),
            measurement: candidate.measurement.clone(),
        };
        anyhow::ensure!(
            !candidate.cached && record.valid(now),
            "invalid measured profile"
        );
        self.write(&record)
    }

    fn write(&self, record: &Record) -> anyhow::Result<()> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("missing cache parent"))?;
        std::fs::create_dir_all(parent)?;
        let data = serde_json::to_vec(record)?;
        anyhow::ensure!(data.len() as u64 <= MAX_BYTES, "profile cache too large");
        let transaction = retention::Transaction::open(parent)?;
        let capacity = blent_config::storage::ConfigStore::default()
            .load()
            .tuning_cache_entries;
        let file = transaction.publish(
            self.path
                .file_name()
                .ok_or_else(|| anyhow::anyhow!("missing cache name"))?,
            &data,
            capacity,
        )?;
        self.pin(file)
    }

    fn pin(&self, file: std::fs::File) -> anyhow::Result<()> {
        let mut current = self.winner.lock().unwrap();
        anyhow::ensure!(
            !current.as_ref().is_some_and(|p| p.rejected),
            "unsettled cache rejection"
        );
        anyhow::ensure!(quarantine::eligible(&file), "cache record unavailable");
        *current = Some(Publication {
            file,
            rejected: false,
            fingerprint: self.fingerprint.clone(),
        });
        Ok(())
    }

    fn remove_winner(&self, file: &std::fs::File) -> anyhow::Result<()> {
        let (parent, name) = self
            .path
            .parent()
            .zip(self.path.file_name())
            .ok_or_else(|| anyhow::anyhow!("missing cache location"))?;
        retention::Transaction::open(parent)?.invalidate(name, file)
    }

    pub fn invalidate(&self) {
        let mut current = self.winner.lock().unwrap();
        let Some(winner) = current.as_mut() else {
            return;
        };
        if winner.fingerprint != self.fingerprint {
            return;
        }
        winner.rejected = true;
        if let Err(remove) = self.remove_winner(&winner.file) {
            if let Err(mark) = quarantine::reject(&winner.file) {
                tracing::warn!(%remove, %mark, "Cannot persist tuning rejection, retaining failed publication");
                return;
            }
        }
        *current = None;
    }

    pub async fn retired(&self) {
        if let Some(lease) = &self.lease {
            lease.retired().await;
        } else {
            std::future::pending::<()>().await;
        }
    }
}

impl Record {
    fn worker_evidence_valid(&self) -> bool {
        self.workers <= blent_config::encoder_workers::MAX_WORKERS
            && self
                .observation
                .resources
                .as_ref()
                .is_none_or(|value| value.valid())
            && (self.workers <= 1 || self.observation.resources.is_some())
    }

    fn measurement_valid(&self) -> bool {
        let m = &self.measurement;
        m.encoder == self.encoder
            && blent_config::encoding::ENCODERS
                .iter()
                .any(|e| e.name == self.encoder)
            && m.workers_requested == self.workers
            && m.stream.as_ref() == Some(&self.decoder.stream)
            && m.quality_db == Some(self.quality_db)
            && self.measurement_bounds_valid()
    }

    fn measurement_bounds_valid(&self) -> bool {
        let m = &self.measurement;
        m.fps.is_finite()
            && m.fps > 0.0
            && m.fps <= 100_000.0
            && m.first_us <= 8_000_000
            && m.p95_us <= 8_000_000
            && m.workers_effective.is_none_or(|n| (1..=128).contains(&n))
            && crate::media::Codec::from_encoder(&m.encoder).wire_name()
                == self.decoder.stream.codec
    }

    fn valid(&self, now: u64) -> bool {
        self.schema == 3
            && self.worker_evidence_valid()
            && now >= self.saved_at
            && self.measurement_valid()
            && self.decoder.stream.valid()
            && self.quality_db.is_finite()
            && (0.0..=200.0).contains(&self.quality_db)
            && observation_valid(&self.observation)
    }
}

fn observation_valid(value: &Observation) -> bool {
    let times =
        value.p50_us <= value.p95_us && value.p95_us <= value.p99_us && value.p99_us <= 6_000_000;
    times
        && (12..=RENDER_TRIAL_SAMPLE_LIMIT).contains(&value.samples)
        && (900..=1000).contains(&value.delivery_permille)
        && value.ack_fps.is_finite()
        && (0.0..=1000.0).contains(&value.ack_fps)
        && value.ack_fps > 0.0
        && value.startup_us <= 6_000_000
}

fn compatible(record: &Record, snapshot: &EncoderSettings) -> Option<Candidate> {
    if snapshot.encoder != "auto" || !snapshot.geometry_ready {
        return None;
    }
    let caps = snapshot.decoders.as_ref()?;
    if !supports_choice(caps, &record.decoder)
        || record.measurement.fps < f64::from(snapshot.geometry.fps)
    {
        return None;
    }
    Some(Candidate {
        cached: true,
        measurement: record.measurement.clone(),
        hardware: false, // Historical activation is not a fresh decoder ranking.
        decoder: Some(record.decoder.clone()),
        observation: Some(record.observation.clone()),
    })
}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn supports_choice(
    caps: &blent_config::negotiation::DecoderCapabilities,
    expected: &DecoderChoice,
) -> bool {
    caps.choices(&expected.stream, true)
        .into_iter()
        .any(|choice| choice == *expected || choice.unhinted() == *expected)
}

#[cfg(test)]
pub(super) use context::test_gate::Gate as PreparationGate;
