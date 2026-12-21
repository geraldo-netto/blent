//! Android window-mode observations. These pixels are independent of stream geometry.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

const MAX_AXIS: u32 = 16_384;
const MAX_CHOICES: usize = 32;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
}

impl Pixels {
    pub fn validate(self) -> Result<()> {
        ensure!(
            (1..=MAX_AXIS).contains(&self.width) && (1..=MAX_AXIS).contains(&self.height),
            "Invalid tablet resolution"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pending,
    Applied,
    Unapplied,
    Rejected,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub revision: u64,
    pub current: Pixels,
    pub choices: Vec<Pixels>,
    pub available: bool,
    pub selected: Option<Pixels>,
    pub id: Option<u64>,
    pub result: Option<Outcome>,
}

impl Report {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.revision > 0, "Invalid tablet display revision");
        ensure!(
            self.id != Some(0) && self.id.is_some() == self.result.is_some(),
            "Invalid tablet display result"
        );
        ensure!(
            self.choices.len() <= MAX_CHOICES && self.choices.windows(2).all(|p| p[0] < p[1]),
            "Invalid tablet resolution inventory"
        );
        self.current.validate()?;
        self.choices.iter().try_for_each(|mode| mode.validate())?;
        self.selected.map_or(Ok(()), Pixels::validate)
    }

    pub fn accepts(&self, resolution: Option<Pixels>) -> bool {
        self.available && resolution.is_none_or(|pixels| self.choices.contains(&pixels))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: u64,
    pub revision: u64,
    pub resolution: Option<Pixels>,
}

impl Request {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.id != 0 && self.revision != 0,
            "Invalid tablet display request"
        );
        self.resolution.map_or(Ok(()), Pixels::validate)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub controller: u64,
    pub report: Report,
    pub pending: Option<Request>,
}

impl View {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.controller != 0, "Invalid tablet display controller");
        self.report.validate()?;
        self.pending.map_or(Ok(()), Request::validate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2847_bounded_mode_reports_reject_invalid_geometry_inventory_and_results() {
        let valid = Pixels {
            width: 1280,
            height: 800,
        };
        let report = Report {
            revision: 1,
            current: valid,
            choices: vec![valid],
            available: true,
            selected: None,
            id: None,
            result: None,
        };
        assert!(report.validate().is_ok());
        for width in [0, 1, 16_384, 16_385, u32::MAX] {
            let pixels = Pixels { width, ..valid };
            assert_eq!(pixels.validate().is_ok(), (1..=16_384).contains(&width));
            assert_eq!(report.accepts(Some(pixels)), pixels == valid);
        }
        let mut bad = report;
        bad.choices.push(valid);
        assert!(bad.validate().is_err());
        bad.choices.clear();
        bad.result = Some(Outcome::Applied);
        assert!(bad.validate().is_err());
    }
}
