//! A manual hold belongs to one display lease and the original attached output.
use super::*;
use crate::layout_session::Binding;
use blent_config::display_control::Lease;

struct Parked {
    lease: Lease,
    output: Binding,
    hold: attachment::DisplayPause,
}

impl Parked {
    fn current(&self, expected: Lease) -> bool {
        self.lease == expected && self.hold.current()
    }

    fn phase(&self) -> Phase {
        if !self.output.retained() {
            return Phase::PauseFailed;
        }
        if self.hold.complete() {
            Phase::Paused
        } else {
            Phase::Pausing
        }
    }
}

#[derive(Default)]
pub(in crate::monitor) struct Pauses([Option<Parked>; 4]);

impl Pauses {
    pub(super) fn phase(&self, display: &Assignment, tablet: &attachment::Attachment) -> Phase {
        if tablet.supports_display_pause() && Binding::resolve(display).is_some() {
            return Phase::PauseReady;
        }
        display.phase
    }

    pub(super) fn project(&self, lease: Lease) -> Option<Phase> {
        self.parked(lease).map(Parked::phase)
    }

    fn parked(&self, lease: Lease) -> Option<&Parked> {
        self.0
            .get(lease.slot as usize)?
            .as_ref()
            .filter(|parked| parked.current(lease))
    }

    fn resume(&mut self, lease: Lease) -> Result<()> {
        let parked = self
            .parked(lease)
            .context("The original display is no longer paused")?;
        anyhow::ensure!(
            parked.hold.resume(),
            "Wait for the original display to finish pausing"
        );
        self.0[lease.slot as usize] = None;
        Ok(())
    }
}

pub(super) fn apply(
    state: &mut Monitor,
    owner: &str,
    target: &DisplayOwner,
    expected: Lease,
    paused: bool,
) -> Result<()> {
    let scene = snapshot(state, owner);
    let display = scene
        .assignments
        .iter()
        .find(|entry| &entry.target == target && entry.lease == expected && entry.phase.assigned())
        .context("The selected display assignment changed")?;
    if !paused {
        return state.pauses.resume(expected);
    }
    if state.pauses.parked(expected).is_some() {
        return Ok(());
    }
    let output =
        Binding::resolve(display).context("Wait for the selected tablet output to connect")?;
    let tablet = tablet_attachment(state, display)
        .context("The selected tablet attachment changed")?
        .lease();
    let hold = tablet
        .pause_display()
        .context("Retained display pause is unavailable for this attachment")?;
    state.pauses.0[expected.slot as usize] = Some(Parked {
        lease: expected,
        output,
        hold,
    });
    Ok(())
}
