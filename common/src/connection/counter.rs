//! Shared nonzero counter range for connection identifiers and counters.
use super::wire::MAX_COUNTER;
use anyhow::{ensure, Result};

pub(super) fn validate(value: u64, message: &'static str) -> Result<()> {
    ensure!((1..=MAX_COUNTER).contains(&value), "{message}");
    Ok(())
}
