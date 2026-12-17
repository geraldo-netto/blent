use super::*;
use crate::attachment::Attachment;

/// A failed preparation remains owned until its partial routes are retired.
/// Invalidation precedes every awaited cleanup, so old clients cannot survive it.
pub struct Connection {
    pub attachment: Attachment,
    ports: (u16, u16),
    launch: bool,
    routes: Option<Routes>,
    ready: bool,
    launch_ticket: Option<crate::launch_policy::Ticket>,
    native: Option<blent_config::retirement::Completion>,
}
impl Connection {
    pub fn new(attachment: Attachment, ports: (u16, u16), launch: bool) -> Result<Self> {
        blent_config::slot_ports(ports.0, ports.1, 1)?;
        Ok(Self {
            attachment,
            ports,
            launch,
            routes: None,
            ready: false,
            launch_ticket: None,
            native: None,
        })
    }
    pub(crate) fn with_native_retirement(
        mut self,
        proof: blent_config::retirement::Completion,
    ) -> Result<Self> {
        ensure!(
            self.routes.is_none() && self.native.is_none(),
            "Native connection lifetime already bound"
        );
        self.native = Some(proof);
        Ok(self)
    }
    pub fn selected(&self) -> Option<String> {
        self.routes.as_ref().map(Routes::serial)
    }
    pub fn serial(&self) -> Option<String> {
        self.ready
            .then(|| self.routes.as_ref().map(Routes::serial))
            .flatten()
    }
    pub async fn connect<C: Commands + Clone + 'static>(
        &mut self,
        adb: &Adb<C>,
        serial: &str,
    ) -> Result<()> {
        ensure!(
            self.routes.is_none(),
            "Previous attachment still needs cleanup"
        );
        let routes = Routes::new(serial, self.ports)?;
        self.connect_routes(adb, routes, format!("usb:{serial}"), Transport::Usb)
            .await
    }
    pub(crate) async fn connect_network<C: Commands + Clone + 'static>(
        &mut self,
        adb: &Adb<C>,
        serial: &str,
        identity: String,
        ticket: Option<crate::launch_policy::Ticket>,
    ) -> Result<()> {
        ensure!(
            self.routes.is_none(),
            "Previous attachment still needs cleanup"
        );
        let routes = Routes::for_transport(serial, self.ports, None)?;
        self.launch_ticket = ticket;
        self.connect_routes(adb, routes, identity, transport_of(serial))
            .await
    }
    async fn connect_routes<C: Commands + Clone + 'static>(
        &mut self,
        adb: &Adb<C>,
        mut routes: Routes,
        identity: String,
        transport: Transport,
    ) -> Result<()> {
        if let Some(proof) = &self.native {
            routes.retain_native(proof.clone())?;
        }
        self.attachment
            .begin_with_transport(Some(identity), Some(transport));
        self.routes = Some(routes);
        if let Err(error) = self.prepare(adb).await {
            let cleanup = self.disconnect(adb).await;
            return Err(error.context(format!("USB preparation failed; cleanup: {cleanup:?}")));
        }
        self.ready = true;
        let _ = self.attachment.send(true);
        Ok(())
    }
    async fn prepare<C: Commands + Clone + 'static>(&mut self, adb: &Adb<C>) -> Result<()> {
        let routes = self.routes.as_mut().context("No attachment selected")?;
        ensure!(
            adb.installed(&routes.serial()).await == Some(true),
            "Matching Android app is unavailable"
        );
        routes.prepare(adb).await?;
        let token = self
            .attachment
            .token()?
            .context("USB preview requires authentication")?;
        let launch = self.launch
            && self
                .launch_ticket
                .as_ref()
                .is_none_or(|ticket| ticket.take());
        adb.deliver(&routes.serial(), &token, launch).await
    }
    pub async fn refresh<C: Commands + Clone + 'static>(&mut self, adb: &Adb<C>) -> Result<()> {
        ensure!(self.ready, "Attachment is not prepared");
        self.routes
            .as_mut()
            .context("No attachment selected")?
            .prepare(adb)
            .await
    }
    pub async fn redeliver<C: Commands + Clone + 'static>(&self, adb: &Adb<C>) -> Result<()> {
        let serial = self.serial().context("No prepared attachment")?;
        let token = self
            .attachment
            .token()?
            .context("Attachment credential unavailable")?;
        adb.deliver(&serial, &token, false).await
    }
    pub async fn disconnect<C: Commands + Clone + 'static>(&mut self, adb: &Adb<C>) -> Result<()> {
        self.ready = false;
        let _ = self.attachment.send(false);
        ensure!(
            self.native
                .as_ref()
                .is_none_or(blent_config::retirement::Completion::is_complete),
            "Stop original native session before retiring display routes"
        );
        if let Some(routes) = self.routes.as_mut() {
            routes.retire(adb).await?;
        }
        self.routes = None;
        Ok(())
    }

    /// Retire authentication immediately; route debt needs no live session.
    pub fn release_routes(&mut self) -> Option<Routes> {
        self.ready = false;
        let _ = self.attachment.send(false);
        self.routes.take()
    }
}
