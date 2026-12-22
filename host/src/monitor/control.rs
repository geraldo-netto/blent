//! The monitor retains display intent. Layout jobs drain on control shutdown.
//! Exact display tickets remain with the existing native retirement workflows.
use super::*;
use blent_config::display_control::Assignment;
use blent_config::{
    display_control::{Command, Phase, Reply, Snapshot},
    linux::display_control::{Call, Server},
};

pub(super) struct Control {
    owner: String,
    server: Server,
    layouts: layout::Restores,
}
impl Control {
    pub(super) fn bind() -> Result<Self> {
        let configured = std::env::var_os("BLENT_DISPLAY_CONTROL_CLIENTS");
        let capacity = match configured {
            Some(value) => parse_capacity(
                value
                    .to_str()
                    .context("display control capacity must be UTF-8")?,
            )?,
            None => 8,
        };
        Ok(Self {
            owner: blent_config::credentials::random_token()?,
            server: Server::bind(capacity)?,
            layouts: Default::default(),
        })
    }
    pub(super) async fn close(self) {
        self.layouts.close().await;
        self.server.close().await;
    }
}

fn parse_capacity(value: &str) -> Result<usize> {
    let capacity = value.parse()?;
    anyhow::ensure!(
        (1..=64).contains(&capacity),
        "display control capacity must be 1..64"
    );
    Ok(capacity)
}

pub(super) async fn event(control: &mut Option<Control>) -> Result<Call> {
    let Some(control) = control else {
        return std::future::pending().await;
    };
    throttle(control.server.next().await).await
}

async fn throttle(result: Result<Call>) -> Result<Call> {
    if result.is_err() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    result
}

pub(super) fn snapshot(state: &Monitor, owner: &str) -> Snapshot {
    let mut assignments = state.slots.assignments();
    let sessions = state.sessions();
    for assignment in &mut assignments {
        if assignment.phase != Phase::Starting {
            continue;
        }
        if let Some(phase) = state.pauses.project(assignment.lease) {
            assignment.phase = phase;
        } else if sessions.iter().any(|session| {
            session.instance == assignment.lease.slot && session.identity == assignment.target
        }) {
            assignment.phase = Phase::Assigned;
            if let Some(tablet) = tablet_attachment(state, assignment) {
                assignment.tablet_resolution = tablet.tablet_resolution_view();
                assignment.phase = state.pauses.phase(assignment, tablet);
            }
        }
    }
    Snapshot {
        owner: owner.to_owned(),
        assignments,
    }
}

fn tablet_attachment<'a>(
    state: &'a Monitor,
    assignment: &Assignment,
) -> Option<&'a attachment::Attachment> {
    let ticket = state.slots.ticket(&assignment.target)?;
    if ticket.lease() != assignment.lease || !assignment.phase.assigned() {
        return None;
    }
    match &assignment.target {
        DisplayOwner::Adb(serial)
            if state.current.as_ref() == Some(serial) && state.ready.contains(serial) =>
        {
            Some(&state.config.tablet)
        }
        DisplayOwner::Adb(serial) => state
            .extras
            .get(serial)
            .filter(|session| session.instance == ticket.instance())
            .map(|session| &session.tablet_tx),
        DisplayOwner::UsbPeer(_) => usb_attachment(state, ticket),
    }
}

fn usb_attachment(state: &Monitor, _ticket: DisplayTicket) -> Option<&attachment::Attachment> {
    #[cfg(feature = "accessory-transport")]
    return state.config.usb.as_ref()?.live_attachment(_ticket);
    #[cfg(not(feature = "accessory-transport"))]
    {
        let _ = state;
        None
    }
}

fn request_tablet_resolution(state: &Monitor, scene: &Snapshot, command: &Command) -> Result<()> {
    let Command::TabletResolution {
        owner,
        target,
        expected,
        controller,
        revision,
        resolution,
    } = command
    else {
        anyhow::bail!("Expected tablet resolution request");
    };
    command.validate()?;
    anyhow::ensure!(
        &scene.owner == owner,
        "Display service changed; refresh tablet state"
    );
    let attachment = scene
        .assignments
        .iter()
        .find(|entry| &entry.target == target && &entry.lease == expected)
        .and_then(|entry| tablet_attachment(state, entry))
        .context("Tablet display assignment changed")?;
    attachment.request_tablet_resolution(*controller, *revision, *resolution)?;
    Ok(())
}

pub(super) fn apply(state: &mut Monitor, owner: &str, command: &Command) -> Result<()> {
    command.validate()?;
    if let Command::Pause {
        owner: expected_owner,
        target,
        expected,
        paused,
    } = command
    {
        anyhow::ensure!(
            owner == expected_owner,
            "display service changed; refresh tablet state"
        );
        return pause::apply(state, owner, target, *expected, *paused);
    }
    set_display(state, owner, command)
}

fn set_display(state: &mut Monitor, owner: &str, command: &Command) -> Result<()> {
    let Command::Set {
        owner: expected_owner,
        target,
        enabled,
        expected,
    } = command
    else {
        return Ok(());
    };
    anyhow::ensure!(
        expected_owner == owner,
        "display service changed; refresh tablet state"
    );
    target.validate()?;
    let target = target.clone();
    if *enabled {
        anyhow::ensure!(
            state.slots.ticket(&target).is_none(),
            "original display lease still exists"
        );
        return set_enabled(state, target, true);
    }
    let ticket = state
        .slots
        .ticket(&target)
        .context("display lease retired; refresh tablet state")?;
    anyhow::ensure!(
        Some(ticket.lease()) == *expected,
        "display lease changed; refresh tablet state"
    );
    set_enabled(state, target.clone(), false)?;
    state.slots.close(ticket)?;
    if let DisplayOwner::Adb(serial) = target {
        stop_adb(state, &serial);
    }
    Ok(())
}

fn set_enabled(state: &mut Monitor, target: DisplayOwner, enabled: bool) -> Result<()> {
    match target {
        DisplayOwner::Adb(serial) => {
            let physical = state.identities.get(&serial).map(String::as_str);
            state.slots.set_adb_enabled(serial, physical, enabled)
        }
        DisplayOwner::UsbPeer(_) => state.slots.set_enabled(target, enabled),
    }
}

fn stop_adb(state: &mut Monitor, serial: &str) {
    if state.current.as_deref() == Some(serial) {
        state.change_primary(&None);
    } else {
        state.remove_assignment(serial);
    }
}

pub(super) fn handle(state: &mut Monitor, call: Result<Call>) {
    let call = match call {
        Ok(call) => call,
        Err(error) => {
            warn!("Display control transport: {error:#}");
            return;
        }
    };
    let Some(owner) = state.control.as_ref().map(|control| control.owner.clone()) else {
        return;
    };
    if matches!(call.command, Command::Layout { .. }) {
        let scene = snapshot(state, &owner);
        let work = layout::prepare(&call.command, scene);
        state
            .control
            .as_mut()
            .unwrap()
            .server
            .respond_after(call, work);
        return;
    }
    let error = if matches!(call.command, Command::TabletResolution { .. }) {
        request_tablet_resolution(state, &snapshot(state, &owner), &call.command)
    } else {
        apply(state, &owner, &call.command)
    }
    .err()
    .map(|error| format!("{error:#}"));
    let reply = Reply {
        layout: None,
        snapshot: snapshot(state, &owner),
        error,
    };
    state.control.as_mut().unwrap().server.respond(call, reply);
}

mod layout;
mod pause;
pub(super) use pause::Pauses;
pub(super) fn restore(state: &mut Monitor) {
    if let Some(control) = state.control.as_ref() {
        let scene = snapshot(state, &control.owner);
        state.control.as_mut().unwrap().layouts.poll(scene);
    }
}

#[cfg(test)]
mod tests;
