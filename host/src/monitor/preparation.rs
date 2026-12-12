//! Prepare one route with its slot's credential, independently of other devices.
use super::*;

pub(super) struct Preparation {
    pub routes: RouteOwner,
    pub serial: String,
    pub ports: (u16, u16),
    pub token: Result<Option<String>>,
    pub token_dir: Option<PathBuf>,
    pub instance: u32,
    pub adb: String,
    pub ticket: Option<launch_policy::Ticket>,
    pub retry: RelaunchBackoff,
}
impl Preparation {
    pub async fn run(mut self) -> Mutation {
        let token = self.token.and_then(|token| {
            credentials::publish(self.token_dir.as_deref(), self.instance, token.as_deref())?;
            Ok(token)
        });
        let ready = match token {
            Ok(token) => {
                let request = TabletConnection {
                    routes: self.routes,
                    serial: &self.serial,
                    video_port: self.ports.0,
                    input_port: self.ports.1,
                    token: token.as_deref(),
                    adb: &self.adb,
                };
                prepare_route(
                    &request,
                    &mut self.retry,
                    Instant::now(),
                    self.ticket.as_ref(),
                )
                .await
            }
            Err(error) => {
                warn!("Attachment credential preparation failed: {error}");
                self.retry.allow(Instant::now());
                false
            }
        };
        Mutation::Prepared {
            ready,
            retry: self.retry,
        }
    }
}

async fn prepare_route(
    request: &TabletConnection<'_>,
    retry: &mut RelaunchBackoff,
    now: Instant,
    ticket: Option<&launch_policy::Ticket>,
) -> bool {
    if is_fake_serial(request.serial) {
        return true;
    }
    if !request.prepare(retry, now).await {
        return false;
    }
    let delivered = redeliver_token_using(request.serial, request.token, request.adb).await;
    if request.token.is_some() && !delivered {
        retry.allow(Instant::now());
        return false;
    }
    if ticket.is_some_and(launch_policy::Ticket::take) {
        launch_app_using(request.serial, request.token, request.adb).await;
    }
    true
}

struct TabletConnection<'a> {
    routes: RouteOwner,
    serial: &'a str,
    video_port: u16,
    input_port: u16,
    token: Option<&'a str>,
    adb: &'a str,
}

impl TabletConnection<'_> {
    async fn prepare(&self, retry: &mut RelaunchBackoff, now: Instant) -> bool {
        if !retry.allow(now) {
            return false;
        }
        match self
            .routes
            .prepare(self.serial, (self.video_port, self.input_port), self.adb)
            .await
        {
            Ok(()) => {
                *retry = RelaunchBackoff::default();
                info!(
                    "ADB forwarding ready for {} ({}, {})",
                    self.serial, self.video_port, self.input_port
                );
                true
            }
            Err(error) => {
                warn!(
                    "ADB forwarding failed for {}: {error}; retry scheduled",
                    self.serial
                );
                false
            }
        }
    }
}

#[cfg(test)]
mod tests;
