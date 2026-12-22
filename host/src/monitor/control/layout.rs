use super::*;
use crate::layout_session::Binding;
use blent_config::display_layout::Request;

fn bind(command: &Command, scene: &Snapshot) -> Result<(Binding, Option<Request>)> {
    command.validate()?;
    let Command::Layout {
        owner,
        target,
        expected,
        request,
    } = command
    else {
        anyhow::bail!("Expected layout command")
    };
    anyhow::ensure!(
        &scene.owner == owner,
        "Display service changed. Refresh monitors."
    );
    let session = scene
        .assignments
        .iter()
        .find(|e| &e.target == target && &e.lease == expected)
        .and_then(Binding::resolve)
        .context("Wait for the selected tablet display, then refresh monitors.")?;
    Ok((session, request.clone()))
}

pub(super) fn prepare(command: &Command, snapshot: Snapshot) -> impl FnOnce() -> Reply {
    let binding = bind(command, &snapshot);
    move || {
        let result = binding.and_then(|(session, request)| match request {
            Some(request) => session.apply(&request),
            None => session.inspect(),
        });
        let (layout, error) = match result {
            Ok(view) => (Some(view), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        Reply {
            snapshot,
            error,
            layout,
        }
    }
}

/// No native calls on the monitor event loop. Each new helper/attachment
/// generation gets one restore attempt. A later manual Apply takes precedence.
#[derive(Default)]
pub(super) struct Restores {
    seen: [u64; 4],
    jobs: JoinSet<()>,
}
impl Restores {
    pub(super) fn poll(&mut self, scene: Snapshot) {
        while self.jobs.try_join_next().is_some() {}
        if !self.jobs.is_empty() {
            return;
        }
        for entry in scene.assignments {
            if !matches!(entry.phase, Phase::Assigned | Phase::PauseReady) {
                continue;
            }
            let Some(session) = Binding::resolve(&entry) else {
                continue;
            };
            let index = entry.lease.slot as usize;
            if self.seen[index] == session.generation() {
                continue;
            }
            self.seen[index] = session.generation();
            self.jobs.spawn_blocking(move || {
                if let Err(error) = session.restore() {
                    warn!(%error,"Saved tablet layout not applied");
                }
            });
            break;
        }
    }
    pub(super) async fn close(mut self) {
        while self.jobs.join_next().await.is_some() {}
    }
}
