use super::{
    native::{self, Tablet},
    Control, Invocation,
};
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
    match Tablet::bind(&control).await {
        Ok(tablet) => {
            let mut creation = Creation::NotStarted;
            let created = create(&tablet, &mut creation).await;
            let active = created.is_ok();
            let _ = ready.send(created.map_err(|error| error.to_string()));
            if active {
                serve(&tablet, &mut requests, &mut stop).await;
            }
            requests.close();
            cleanup(&tablet, creation, &failure).await;
        }
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
        }
    }
    drop(control.endpoints.lock().unwrap().take());
    control.settled.store(true, Ordering::Release);
}

async fn create(tablet: &Tablet<'_>, creation: &mut Creation) -> Result<()> {
    let control = tablet.control;
    let target = &control.target;
    let listing = control.adb.fenced_routes(&target.serial).await?;
    ensure!(
        temporary::route(&listing, &target.remote, &target.local)? == Route::Missing,
        "ADB temporary endpoint already exists"
    );
    tablet.check().await?;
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
    tablet: &Tablet<'_>,
    requests: &mut mpsc::Receiver<Invocation>,
    stop: &mut watch::Receiver<bool>,
) {
    while !*stop.borrow() {
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            request = requests.recv() => {
                let Some(request) = request else { break };
                let result = tablet.shell(&request.input).await;
                let _ = request.result.send(result.map_err(|error| error.to_string()));
            }
        }
    }
}

async fn cleanup(
    tablet: &Tablet<'_>,
    mut creation: Creation,
    failure: &watch::Sender<Option<String>>,
) {
    crate::cleanup_retry::settle(
        &mut creation,
        None,
        async |state| cleanup_once(tablet, state).await,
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

async fn cleanup_once(tablet: &Tablet<'_>, creation: &mut Creation) -> Result<bool> {
    if *creation == Creation::NotStarted {
        return Ok(true);
    }
    native::present(tablet.control).await?;
    tablet.check().await?;
    let control = tablet.control;
    let target = &control.target;
    let listing = control.adb.fenced_routes(&target.serial).await?;
    tablet.check().await?;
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
