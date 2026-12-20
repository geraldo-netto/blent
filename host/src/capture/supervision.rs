//! One guarded pipeline attempt at a time, with retained monitor pause.
use super::{activity::Sources, CaptureManager, CaptureRun};
use anyhow::Result;
use blent::capture_contract::{Signal, VideoOutput};

impl CaptureManager {
    pub(super) async fn follow_capture(
        &mut self,
        output: &VideoOutput,
        run: &mut CaptureRun,
    ) -> Result<()> {
        let sources = Sources::new(self.display_work.clone(), self.profile.clone());
        // Workflow phase only; acquisitions still require exact native proofs.
        let mut quiescent = false;
        loop {
            if run.stopped() {
                self.shutdown().await;
                return Ok(());
            }
            if self
                .capture_step(output, run, &sources, &mut quiescent)
                .await?
            {
                return Ok(());
            }
        }
    }
    async fn capture_step(
        &mut self,
        output: &VideoOutput,
        run: &mut CaptureRun,
        sources: &Sources,
        quiescent: &mut bool,
    ) -> Result<bool> {
        let notice = sources.changed();
        // A route change clears negotiated geometry before the next report.
        // Leave the connector parked only while the screen is still requested
        // and the helper can acknowledge suspension of capture.
        let pending = !run.settings_rx.borrow().geometry_ready;
        if run.must_disconnect(pending, self.display_work.is_some()) {
            self.apply_stream_settings(run).await;
            *quiescent = false;
            return self.idle_until_screen_change(run, notice).await;
        }
        let authority = if pending {
            None
        } else {
            sources.begin(&run.display_rx, &run.shutdown_rx)
        };
        if let Some(authority) = authority {
            let needs_pause = !*quiescent;
            *quiescent = false;
            return match authority
                .guarded(self.capture_attempt(output, run, needs_pause))
                .await
            {
                Some(result) => result.map(|()| false),
                None => {
                    *quiescent = self.pause_capture(run).await?;
                    Ok(false)
                }
            };
        }
        if !*quiescent {
            *quiescent = self.pause_capture(run).await?;
        } else {
            self.acknowledge_quiescent();
        }
        self.wait_demand(run, notice).await;
        Ok(false)
    }
    async fn capture_attempt(
        &mut self,
        output: &VideoOutput,
        run: &mut CaptureRun,
        needs_pause: bool,
    ) -> Result<()> {
        self.await_replacement(needs_pause).await?;
        self.apply_stream_settings(run).await;
        if run.inactive() || !self.prepare_capture_pipeline(run).await {
            return Ok(());
        }
        let changes = self.run_encoder_session(output, run).await?;
        self.recover_encoder_session(changes, run).await?;
        Ok(())
    }
    async fn recover_encoder_session(
        &mut self,
        changes: super::SessionChanges,
        run: &mut CaptureRun,
    ) -> Result<()> {
        self.finish_encoder_session(changes, run).await?;
        run.reset_backoff_if_stable();
        if changes.crashed() {
            run.back_off().await;
        }
        Ok(())
    }
    async fn await_replacement(&mut self, needs_pause: bool) -> Result<()> {
        if needs_pause && self.display_work.is_some() && self.helper.is_running() {
            self.quiesce_recovering().await;
        } else {
            self.encoder.stop();
            while self.encoder.ensure_retired().is_err() {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }
        if !self.helper.is_running() {
            while self.helper.restart_ready().is_err() {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }
        self.reset_codec();
        Ok(())
    }
    async fn pause_capture(&mut self, run: &mut CaptureRun) -> Result<bool> {
        let result = Self::while_active(
            &mut run.display_rx,
            &mut run.shutdown_rx,
            self.quiesce_and_publish(),
        )
        .await;
        match result {
            Some(result) => result.map(|_| true),
            None => Ok(false),
        }
    }
    pub(super) async fn resume_capture(&mut self, run: &mut CaptureRun) -> bool {
        if self.display_work.is_none() {
            return true;
        }
        let result = Self::while_settings_current(
            &mut run.settings_rx,
            &mut run.display_rx,
            &mut run.shutdown_rx,
            self.helper.set_capture_active(true),
            false,
        )
        .await;
        match result {
            Some(Ok(_)) => true,
            Some(Err(error)) => {
                tracing::warn!(%error, "Capture activity resume failed; retiring the original helper");
                self.helper.terminate().await;
                self.encoder.shutdown().await;
                run.back_off().await;
                false
            }
            None => false,
        }
    }
    async fn wait_demand(&mut self, run: &mut CaptureRun, notice: Signal<'static>) {
        tokio::select! {
            _ = run.settings_rx.changed() => {},
            _ = run.display_rx.changed() => {},
            _ = run.shutdown_rx.changed() => {},
            _ = notice => {},
            status = self.helper.wait() => {
                tracing::warn!(?status, "Capture helper stopped while paused; retiring original work");
                self.helper.terminate().await;
                self.quiesce_recovering().await;
                run.encoder_mode = None;
            },
        }
    }
}
impl CaptureRun {
    fn must_disconnect(&self, pending: bool, can_park: bool) -> bool {
        !*self.display_rx.borrow() || (pending && !can_park)
    }
    fn inactive(&self) -> bool {
        !*self.display_rx.borrow() || !self.settings_rx.borrow().geometry_ready
    }
}
#[cfg(test)]
mod parked_tests;
#[cfg(test)]
mod tests;
