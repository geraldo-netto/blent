//! T2809 portable webcam decoder choice. Native adapters own devices, decoder
//! processes and CPU counters; this module only compares their measurements.
use serde::{Deserialize, Serialize};
use std::{sync::Mutex, time::Duration};

/// Saved user preference. Software is the default; Auto and Hardware run a
/// trial on equivalent input before any hardware decoder is used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "platform", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum DecoderPreference {
    #[default]
    Software,
    Hardware,
    Auto,
}

impl DecoderPreference {
    pub fn label(self) -> &'static str {
        match self {
            Self::Software => "Software",
            Self::Hardware => "Hardware",
            Self::Auto => "Auto",
        }
    }
}

/// Native hardware decoding interface named by the adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareApi {
    Vaapi,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareDecoder {
    pub api: HardwareApi,
    /// Adapter-owned device identity, such as a Linux render node.
    pub device: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decoder {
    Software,
    Hardware(HardwareDecoder),
}

impl Decoder {
    pub fn label(&self) -> &str {
        match self {
            Self::Software => "Software",
            Self::Hardware(hardware) => &hardware.label,
        }
    }
}

/// Explicit native capability: an error reports why hardware decoding is
/// unavailable on this system, distinct from an empty device list.
pub trait DecoderCapabilities {
    fn hardware(&self) -> Result<Vec<HardwareDecoder>, String>;
}

/// One paced trial. CPU is the decoder process total, including hardware
/// frame transfer and conversion; unknown CPU never decides a selection.
#[derive(Clone, Debug, PartialEq)]
pub struct Measurement {
    pub expected: u32,
    pub distinct: u32,
    /// Distinct frames per second between the first and last distinct frame.
    pub fps: f64,
    pub p95: Duration,
    pub cpu: Option<Duration>,
}

impl Measurement {
    pub fn drops(&self) -> u32 {
        self.expected.saturating_sub(self.distinct)
    }

    fn sustains(&self, target: u32) -> bool {
        self.fps.is_finite() && self.fps >= f64::from(target) * 0.95
    }

    fn summary(&self) -> String {
        let cpu = self.cpu.map_or_else(
            || "CPU unknown".into(),
            |cpu| format!("CPU {} ms", cpu.as_millis()),
        );
        format!(
            "{:.1} FPS · {} dropped · p95 {:.1} ms · {cpu}",
            self.fps,
            self.drops(),
            self.p95.as_secs_f64() * 1000.0
        )
    }
}

/// A trial result plus per-frame output fingerprints for exact comparison.
#[derive(Clone, Debug)]
pub struct Trial {
    pub decoder: Decoder,
    pub result: Result<(Measurement, Vec<u64>), String>,
}

/// Lexicographic preference with noise margins. Ties keep the incumbent, so
/// Software remains selected unless hardware is measurably better.
pub fn better(candidate: &Measurement, incumbent: &Measurement, target: u32) -> bool {
    if candidate.drops() != incumbent.drops() {
        return candidate.drops() < incumbent.drops();
    }
    if candidate.sustains(target) != incumbent.sustains(target) {
        return candidate.sustains(target);
    }
    let margin = incumbent.p95.mul_f64(0.10).max(Duration::from_millis(2));
    if candidate.p95 + margin < incumbent.p95 {
        return true;
    }
    if incumbent.p95 + margin < candidate.p95 {
        return false;
    }
    match (candidate.cpu, incumbent.cpu) {
        (Some(candidate), Some(incumbent)) => candidate.mul_f64(1.10) < incumbent,
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub preference: DecoderPreference,
    pub decoder: Decoder,
    pub measurement: Option<Measurement>,
    /// Explicit reasons why hardware paths were not used.
    pub unavailable: Vec<String>,
    /// Set after a hardware decoder failed while in use.
    pub recovered: Option<String>,
}

impl Selection {
    pub fn software(preference: DecoderPreference) -> Self {
        Self {
            preference,
            decoder: Decoder::Software,
            measurement: None,
            unavailable: Vec::new(),
            recovered: None,
        }
    }

    pub fn summary(&self) -> String {
        let mut text = format!("{} · {}", self.preference.label(), self.decoder.label());
        if let Some(measurement) = &self.measurement {
            text.push_str(&format!(" · {}", measurement.summary()));
        }
        if let Some(error) = &self.recovered {
            text.push_str(&format!(" · hardware failed, using software: {error}"));
        }
        for reason in &self.unavailable {
            text.push_str(&format!(" · unavailable: {reason}"));
        }
        text
    }
}

/// Trials that need no measurement: Software uses none.
pub fn needs_trial(preference: DecoderPreference) -> bool {
    preference != DecoderPreference::Software
}

/// Choose from trials on equivalent input. Software output is the oracle:
/// hardware is admitted only with identical fingerprints for every frame.
pub fn choose(preference: DecoderPreference, target: u32, trials: &[Trial]) -> Selection {
    let mut selection = Selection::software(preference);
    if !needs_trial(preference) {
        return selection;
    }
    let (software, oracle) = match reference(trials) {
        Ok(reference) => reference,
        Err(reason) => {
            selection.unavailable = vec![reason];
            return selection;
        }
    };
    let admitted = admit(trials, oracle, &mut selection.unavailable);
    let incumbent =
        (preference == DecoderPreference::Auto).then_some((&Decoder::Software, software));
    let best = admitted
        .into_iter()
        .fold(incumbent, |best, (decoder, measurement)| match best {
            Some((_, incumbent)) if !better(measurement, incumbent, target) => best,
            _ => Some((decoder, measurement)),
        });
    let (decoder, measurement) = best.unwrap_or((&Decoder::Software, software));
    selection.decoder = decoder.clone();
    selection.measurement = Some(measurement.clone());
    if best.is_none() && selection.unavailable.is_empty() {
        selection
            .unavailable
            .push("no hardware decoder found".into());
    }
    selection
}

fn reference(trials: &[Trial]) -> Result<(&Measurement, &[u64]), String> {
    let trial = trials
        .iter()
        .find(|trial| trial.decoder == Decoder::Software)
        .ok_or("software reference missing")?;
    match &trial.result {
        Ok((measurement, output)) => Ok((measurement, output)),
        Err(error) => Err(format!("software reference failed: {error}")),
    }
}

fn admit<'a>(
    trials: &'a [Trial],
    oracle: &[u64],
    unavailable: &mut Vec<String>,
) -> Vec<(&'a Decoder, &'a Measurement)> {
    let mut admitted = Vec::new();
    for trial in trials {
        if trial.decoder == Decoder::Software {
            continue;
        }
        let label = trial.decoder.label();
        match &trial.result {
            Err(error) => unavailable.push(format!("{label}: {error}")),
            Ok((_, output)) if output.as_slice() != oracle => {
                unavailable.push(format!("{label}: output differs from software"))
            }
            Ok((measurement, _)) => admitted.push((&trial.decoder, measurement)),
        }
    }
    admitted
}

/// Current decoder for one camera start. A failing hardware decoder switches
/// every later connection of that start to software and records the reason.
#[derive(Debug)]
pub struct Choice(Mutex<Selection>);

impl Default for Choice {
    fn default() -> Self {
        Self::new(Selection::software(DecoderPreference::Software))
    }
}

impl Choice {
    pub fn new(selection: Selection) -> Self {
        Self(Mutex::new(selection))
    }

    pub fn current(&self) -> Decoder {
        self.lock().decoder.clone()
    }

    pub fn status(&self) -> Selection {
        self.lock().clone()
    }

    /// Returns true when the failed decoder was hardware and is now replaced.
    pub fn failed(&self, decoder: &Decoder, error: &str) -> bool {
        let mut selection = self.lock();
        if *decoder == Decoder::Software || selection.decoder != *decoder {
            return false;
        }
        selection.decoder = Decoder::Software;
        selection.measurement = None;
        selection.recovered = Some(format!("{}: {error}", decoder.label()));
        true
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Selection> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
