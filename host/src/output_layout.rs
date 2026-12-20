//! Linux placement boundary. All operations run on a blocking worker and the
//! original tablet owner is consulted each time we read the display state.
use anyhow::{bail, ensure, Context, Result};
use blent_config::{
    commands::{SyncCommandExt, COMMAND_TIMEOUT},
    desktop::{Desktop, KSCREEN_DOCTOR},
    display_layout::{Assignment, Output, Rect, Request, Snapshot},
    input_mapping::Rotation,
    tablets::Identity,
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    process::Command,
    sync::Mutex,
};

mod inventory;
pub(crate) mod property;
mod randr;
#[cfg(test)]
mod tests;
mod wayland;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Owner {
    pub tablet: Identity,
    pub generation: u64,
    pub card: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Adapter {
    Randr,
    Kscreen,
}

impl Adapter {
    fn current() -> Result<Self> {
        match Desktop::current() {
            Desktop::X11 | Desktop::CinnamonX11 => Ok(Self::Randr),
            Desktop::Wayland => Ok(Self::Kscreen),
            Desktop::Other => bail!("Monitor layout unavailable for this desktop"),
        }
    }

    fn program(self) -> &'static str {
        match self {
            Self::Randr => "xrandr",
            Self::Kscreen => KSCREEN_DOCTOR,
        }
    }

    fn read(self, owner: &impl Fn() -> Option<Owner>) -> Result<Snapshot> {
        let start = owner();
        let args: &[&str] = match self {
            Self::Randr => &["--current", "--verbose"],
            Self::Kscreen => &["-j"],
        };
        let result = Command::new(self.program())
            .env("LC_ALL", "C")
            .args(args)
            .output_bounded()
            .with_context(|| format!("Monitor discovery unavailable via {}", self.program()))?;
        ensure!(
            result.status.success(),
            "{} could not read this desktop",
            self.program()
        );
        let connectors = crate::vdisplay::evdi_connectors();
        let screens = match self {
            Self::Randr => randr::parse(std::str::from_utf8(&result.stdout)?)?,
            Self::Kscreen => {
                wayland::parse(&result.stdout, std::path::Path::new("/sys/class/drm"))?
            }
        };
        ensure!(owner() == start, "Tablet changed during monitor discovery");
        inventory::snapshot(screens, start, &connectors)
    }

    fn arguments(self, before: &Snapshot, target: &Snapshot) -> Result<Vec<String>> {
        let mut args = Vec::new();
        for screen in &target.outputs {
            let id = screen.key;
            let Rect { x, y, .. } = screen.bounds;
            if before.output(id).context("Monitor disappeared")?.bounds == screen.bounds {
                continue;
            }
            ensure!(
                i32::try_from(x).is_ok() && i32::try_from(y).is_ok(),
                "Position out of range"
            );
            match self {
                Self::Randr => args.extend([
                    "--output".to_owned(),
                    format!("0x{id:x}"),
                    "--pos".into(),
                    format!("{x}x{y}"),
                ]),
                Self::Kscreen => args.push(format!("output.{id}.position.{x},{y}")),
            }
        }
        Ok(args)
    }

    fn write(self, before: &Snapshot, target: &Snapshot) -> Result<bool> {
        let args = self.arguments(before, target)?;
        ensure!(!args.is_empty(), "No monitor changes");
        Ok(run(Command::new(self.program()).args(args))
            .context("Layout command did not complete. Check desktop settings before retrying")?
            .status
            .success())
    }
}

pub(crate) fn run(command: &mut Command) -> std::io::Result<std::process::Output> {
    let proofs = Mutex::new(Vec::new());
    let result = command
        .output_timeout_observed(COMMAND_TIMEOUT, &|proof| proofs.lock().unwrap().push(proof));
    // Keep the cross-process lease through actual native retirement.
    for proof in proofs.into_inner().unwrap() {
        while !proof.is_complete() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    result
}

/// Read-only. An absent owner still permits a monitor preview.
pub fn snapshot(owner: impl Fn() -> Option<Owner>) -> Result<Snapshot> {
    Adapter::current()?.read(&owner)
}

/// Apply only a relative placement to the original live assignment.
pub fn apply(owner: impl Fn() -> Option<Owner>, request: &Request) -> Result<Snapshot> {
    let _lease = lease()?;
    let adapter = Adapter::current()?;
    transact(request, || adapter.read(&owner), |a, b| adapter.write(a, b))
}

/// All Linux layout writers retain this gate from discovery through native retirement.
pub struct Lease {
    _file: std::fs::File,
}
pub fn lease() -> Result<Lease> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = blent_config::platform::runtime::runtime_dir()?.join("monitor-layout.lock");
    let lease = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(path)?;
    lease
        .try_lock()
        .context("Another layout change is in progress")?;
    Ok(Lease { _file: lease })
}

fn desired(before: &Snapshot, key: u32, bounds: Rect) -> Result<Snapshot> {
    let mut next = before.clone();
    let item = next
        .outputs
        .iter_mut()
        .find(|o| o.key == key)
        .context("Unknown output")?;
    item.bounds = bounds;
    let x = next
        .outputs
        .iter()
        .map(|o| o.bounds.x)
        .min()
        .context("No monitors")?;
    let y = next
        .outputs
        .iter()
        .map(|o| o.bounds.y)
        .min()
        .context("No monitors")?;
    for screen in &mut next.outputs {
        screen.bounds.x = screen.bounds.x.checked_sub(x).context("X overflow")?;
        screen.bounds.y = screen.bounds.y.checked_sub(y).context("Y overflow")?;
    }
    next.validate().map_err(anyhow::Error::msg)?;
    next.revision ^= inventory::layout_hash(before) ^ inventory::layout_hash(&next);
    Ok(next)
}

fn transact(
    request: &Request,
    read: impl Fn() -> Result<Snapshot>,
    write: impl Fn(&Snapshot, &Snapshot) -> Result<bool>,
) -> Result<Snapshot> {
    let before = read()?;
    let plan = before.plan(request).map_err(anyhow::Error::msg)?;
    if plan.unchanged {
        return Ok(before);
    }
    let next = desired(&before, request.assignment.output, plan.bounds)?;
    ensure!(read()? == before, "Monitor layout changed before Apply");
    let success = write(&before, &next)?;
    let observed = read().context("Could not verify layout. Check display settings")?;
    if success && observed == next {
        return Ok(observed);
    }
    ensure!(
        observed != before,
        "Placement rejected. Original layout unchanged"
    );
    ensure!(
        can_restore(&before, &next, &observed) && read()? == observed,
        "Display state changed independently. Review display settings"
    );
    write(&observed, &before)?;
    ensure!(
        read()? == before,
        "Rollback could not be verified. Review display settings"
    );
    bail!("Placement failed. Original layout restored")
}

fn can_restore(before: &Snapshot, next: &Snapshot, observed: &Snapshot) -> bool {
    if before.assignment != observed.assignment || before.outputs.len() != observed.outputs.len() {
        return false;
    }
    if before.revision ^ inventory::layout_hash(before)
        != observed.revision ^ inventory::layout_hash(observed)
    {
        return false;
    }
    // Never overwrite an unexpected position, mode, primary or identity change.
    observed
        .outputs
        .iter()
        .all(|o| before.output(o.key) == Some(o) || next.output(o.key) == Some(o))
}
