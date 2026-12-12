use super::{native, Control, Invocation};
use crate::usb::args;
use anyhow::{ensure, Result};
use blent_config::adb_reverse::temporary::{self, Cleanup, Creation, Route};
use std::sync::{atomic::Ordering, Arc};
use tokio::sync::{mpsc, oneshot, watch};

pub(super) async fn run(
    control: Arc<Control>,
    mut requests: mpsc::Receiver<Invocation>,
    mut stop: watch::Receiver<bool>,
    ready: oneshot::Sender<Result<(), String>>,
    failure: watch::Sender<Option<String>>,
) {
    let mut creation = Creation::NotStarted;
    let created = create(&control, &mut creation).await;
    let active = created.is_ok();
    let _ = ready.send(created.map_err(|error| error.to_string()));
    if active {
        serve(&control, &mut requests, &mut stop).await;
    }
    requests.close();
    cleanup(&control, creation, &failure).await;
    drop(control.endpoints.lock().unwrap().take());
    control.settled.store(true, Ordering::Release);
}

async fn create(control: &Control, creation: &mut Creation) -> Result<()> {
    let target = &control.target;
    let listing = control.adb.fenced_routes(&target.serial).await?;
    ensure!(
        temporary::route(&listing, &target.remote, &target.local)? == Route::Missing,
        "ADB temporary endpoint already exists"
    );
    *creation = Creation::Uncertain;
    let attempt = control
        .adb
        .execute_route(
            args(
                &target.serial,
                &["reverse", "--no-rebind", &target.remote, &target.local],
            ),
            None,
        )
        .await;
    let confirmed = attempt
        .output
        .as_ref()
        .is_ok_and(|output| output.status.success());
    creation.creator_returned(attempt.started, confirmed);
    attempt.output?;
    ensure!(confirmed, "ADB temporary mapping creation failed");
    Ok(())
}

async fn serve(
    control: &Control,
    requests: &mut mpsc::Receiver<Invocation>,
    stop: &mut watch::Receiver<bool>,
) {
    while !*stop.borrow() {
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            request = requests.recv() => {
                let Some(request) = request else { break };
                let result = native::shell(control, &request.input).await;
                let _ = request.result.send(result.map_err(|error| error.to_string()));
            }
        }
    }
}

async fn cleanup(
    control: &Control,
    mut creation: Creation,
    failure: &watch::Sender<Option<String>>,
) {
    crate::cleanup_retry::settle(
        &mut creation,
        async |state| cleanup_once(control, state).await,
        |state, error| {
            if let Some(error) = error {
                failure.send_replace(Some(error.to_string()));
            } else if *state == Creation::Uncertain {
                failure.send_replace(Some("ADB creation outcome remains unknown".into()));
            }
        },
    )
    .await;
}

async fn cleanup_once(control: &Control, creation: &mut Creation) -> Result<bool> {
    if *creation == Creation::NotStarted {
        return Ok(true);
    }
    native::present(control).await?;
    let target = &control.target;
    let listing = control.adb.fenced_routes(&target.serial).await?;
    let route = temporary::route(&listing, &target.remote, &target.local)?;
    match creation.cleanup(route) {
        Cleanup::Complete => Ok(true),
        Cleanup::Wait => Ok(false),
        Cleanup::Remove => {
            *creation = Creation::RemovalPending;
            let attempt = control
                .adb
                .execute_route(
                    args(&target.serial, &["reverse", "--remove", &target.remote]),
                    None,
                )
                .await;
            let confirmed = attempt
                .output
                .as_ref()
                .is_ok_and(|output| output.status.success());
            creation.remover_returned(
                attempt.started,
                confirmed,
                blent_config::adb_reverse::temporary::Removal::Reverse,
            );
            attempt.output?;
            ensure!(confirmed, "ADB mapping removal failed");
            Ok(false)
        }
    }
}
