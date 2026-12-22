//! T390: independently progressing discovery, per-device mutations and teardown.
use crate::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
mod admission;
mod control;
mod credentials;
mod failure;
mod forwarding;
mod launch_policy;
mod offline;
mod preparation;
mod relaunches;
pub(crate) use relaunches::Relaunches;
mod retirement;
mod routes;
mod token_redelivery;
pub(crate) use token_redelivery::RelaunchBackoff;
#[cfg(feature = "accessory-transport")]
mod usb_display;
use blent::display_slots::{Plan as DisplayPlan, Slots, Ticket as DisplayTicket};
use blent_config::tablets::{Identity as DisplayOwner, IdentityView, TabletSessionView};
type RetiredDisplay = (String, u32, DisplayTicket);
pub(crate) use routes::RouteOwner;

pub(crate) struct Config {
    pub ports: (u16, u16),
    pub auto_launch: bool,
    pub tablet: attachment::Attachment,
    pub token_dir: Option<PathBuf>,
    pub relaunch: Arc<tokio::sync::Notify>,
    pub extra: ExtraSessionTemplate,
    pub adb: String,
    pub package_interval: Duration,
    /// T2499: seconds an offline USB transport waits before a reset; 0 disables.
    pub offline_reset_seconds: u32,
    pub usb_reset: fn(&str) -> anyhow::Result<()>,
    #[cfg(feature = "accessory-transport")]
    pub usb: Option<usb_display::Native>,
}

struct Pending {
    instance: u32,
    session: Option<ExtraSession>,
}

enum Mutation {
    Prepared { ready: bool, retry: RelaunchBackoff },
    Token,
    Forwarding,
}

enum Inventory {
    Devices {
        devices: Option<Vec<String>>,
        /// T2498: offline transports from the same confirmed listing.
        offline: Option<Vec<String>>,
        synthetic: Vec<String>,
        reconnect: Option<WifiReconnect>,
    },
    Reconnected(Option<String>),
    /// T2499: one USB link reset finished in the global ADB job.
    Reset {
        serial: String,
        attempt: u32,
        result: std::result::Result<(), String>,
    },
}

enum Event {
    Control(Result<blent_config::linux::display_control::Call>),
    Stop,
    Tick,
    Probe(Option<(String, Option<String>)>),
    Mutation(
        String,
        std::result::Result<Mutation, tokio::task::JoinError>,
    ),
    Inventory(Option<std::result::Result<Inventory, tokio::task::JoinError>>),
    Retired(Option<std::result::Result<RetiredDisplay, tokio::task::JoinError>>),
    PrimaryToken,
    ExtraToken(String),
    #[cfg(feature = "accessory-transport")]
    UsbTick,
    #[cfg(feature = "accessory-transport")]
    UsbStartup(
        Option<
            std::result::Result<
                (
                    blent::display_connections::Admission,
                    Result<blent::registered_session::Bindings>,
                ),
                tokio::task::JoinError,
            >,
        >,
    ),
}

async fn report_missing_adb(adb: &str) {
    if tokio::process::Command::new(adb)
        .arg("version")
        .output_bounded()
        .await
        .is_ok()
    {
        return;
    }
    #[cfg(feature = "accessory-transport")]
    warn!("ADB unavailable; automatic ADB connections cannot be discovered. Direct USB does not require ADB.");
    #[cfg(not(feature = "accessory-transport"))]
    error!("adb is not installed; install android-tools (or adb) and restart");
}

struct Monitor {
    control: Option<control::Control>,
    config: Config,
    current: Option<String>,
    ready: HashSet<String>,
    attachments: HashMap<String, attachment::Attachment>,
    identities: HashMap<String, String>,
    forwarding: HashMap<String, RelaunchBackoff>,
    tokens: token_redelivery::TokenRedelivery,
    launches: launch_policy::Launches,
    extras: HashMap<String, ExtraSession>,
    relaunches: Relaunches,
    pending: HashMap<String, Pending>,
    waiting: HashMap<String, admission::Gate>,
    retiring_slots: HashSet<u32>,
    retiring: JoinSet<RetiredDisplay>,
    slots: Slots,
    pauses: control::Pauses,
    retiring_routes: HashMap<String, (tokio::task::Id, DisplayTicket)>,
    retirement_failure: Option<blent::session_state::Failure>,
    routes: HashMap<String, RouteOwner>,
    discovery: discovery::Discovery,
    mutations: device_tasks::DeviceTasks<Mutation>,
    inventory: JoinSet<Inventory>,
    offline: offline::OfflineTransports,
    recovery: blent_config::adb_offline::Recovery,
    checked_adb: bool,
    last_reconnect: Instant,
    last_forwarding: Instant,
    wifi_announced: bool,
}

impl Monitor {
    fn new(config: Config) -> Self {
        let now = Instant::now();
        Self {
            control: None,
            slots: Slots::new(config.extra.max_tablets).expect("validated display capacity"),
            pauses: Default::default(),
            discovery: discovery::Discovery::new(config.package_interval),
            recovery: blent_config::adb_offline::Recovery::new(config.offline_reset_seconds),
            config,
            current: None,
            ready: HashSet::new(),
            attachments: HashMap::new(),
            identities: HashMap::new(),
            forwarding: HashMap::new(),
            tokens: Default::default(),
            launches: Default::default(),
            extras: HashMap::new(),
            relaunches: Default::default(),
            pending: HashMap::new(),
            waiting: HashMap::new(),
            retiring_slots: HashSet::new(),
            retiring: JoinSet::new(),
            retiring_routes: HashMap::new(),
            retirement_failure: None,
            routes: HashMap::new(),
            mutations: device_tasks::DeviceTasks::new(4),
            inventory: JoinSet::new(),
            offline: Default::default(),
            checked_adb: false,
            last_reconnect: now,
            last_forwarding: now,
            wifi_announced: false,
        }
    }

    async fn event(
        &mut self,
        interval: &mut tokio::time::Interval,
        usb_interval: &mut tokio::time::Interval,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Event {
        self.relaunches.update(
            self.extras
                .iter()
                .map(|(serial, session)| (serial, &session.relaunch)),
        );
        #[cfg(feature = "accessory-transport")]
        let usb_event = usb_display::event(&mut self.config.usb, usb_interval);
        #[cfg(not(feature = "accessory-transport"))]
        let usb_event = {
            let _ = usb_interval;
            std::future::pending::<Event>()
        };
        tokio::select! {
            call = control::event(&mut self.control) => Event::Control(call),
            _ = shutdown.changed() => Event::Stop,
            _ = interval.tick() => Event::Tick,
            event = usb_event => event,
            result = self.discovery.next() => Event::Probe(result),
            (serial, result) = self.mutations.next() => Event::Mutation(serial, result),
            result = self.inventory.join_next(), if !self.inventory.is_empty() => Event::Inventory(result),
            result = self.retiring.join_next(), if !self.retiring.is_empty() => Event::Retired(result),
            _ = self.config.relaunch.notified() => Event::PrimaryToken,
            serial = self.relaunches.next() => Event::ExtraToken(serial),
        }
    }

    fn tick(&mut self) {
        control::restore(self);
        let recover = self.last_reconnect.elapsed() >= Duration::from_secs(10);
        self.queue_inventory(recover);
        if self.last_forwarding.elapsed() >= Duration::from_secs(10) {
            self.last_forwarding = Instant::now();
            self.check_forwarding();
        }
    }

    fn queue_inventory(&mut self, recover: bool) {
        if !self.inventory.is_empty() {
            return;
        }
        if recover {
            self.last_reconnect = Instant::now();
        }
        let adb = self.config.adb.clone();
        let check_version = !self.checked_adb;
        self.checked_adb = true;
        let reconnect = recover
            && self
                .current
                .as_ref()
                .is_none_or(|serial| !self.ready.contains(serial));
        let path = config::config_path();
        // One global ADB job: list/connect/disconnect never overlap each other.
        self.inventory.spawn(async move {
            if check_version {
                report_missing_adb(&adb).await;
            }
            let (devices, offline) = adb_inventory::snapshot(&adb)
                .await
                .map(|listing| (listing.ready, listing.offline))
                .unzip();
            let mut synthetic = Vec::new();
            add_fake_tablets(&mut synthetic);
            Inventory::Devices {
                devices,
                offline,
                synthetic,
                reconnect: path
                    .ok()
                    .filter(|_| reconnect)
                    .map(|path| WifiReconnect::new(path, adb)),
            }
        });
    }

    fn inventory_finished(
        &mut self,
        result: std::result::Result<Inventory, tokio::task::JoinError>,
    ) {
        match result {
            Ok(inventory) => self.inventory_ready(inventory),
            Err(error) => warn!(task = %error.id(), cancelled = error.is_cancelled(),
                "ADB inventory task failed, retaining last observation until next poll"),
        }
    }

    fn inventory_ready(&mut self, result: Inventory) {
        match result {
            Inventory::Devices {
                devices,
                offline,
                synthetic,
                reconnect,
            } => {
                self.observe_offline(offline);
                self.refresh_devices(devices, synthetic);
                if let Some(job) = reconnect {
                    // The completed list just vacated the sole global ADB job.
                    self.inventory
                        .spawn(async move { Inventory::Reconnected(job.connect().await) });
                } else {
                    self.queue_offline_reset();
                }
            }
            Inventory::Reconnected(Some(address)) if !self.wifi_announced => {
                info!("Reconnected to the tablet over Wi-Fi ({address})");
                self.wifi_announced = true;
            }
            Inventory::Reconnected(_) => {}
            Inventory::Reset {
                serial,
                attempt,
                result,
            } => offline::reset_finished(&serial, attempt, result),
        }
    }

    fn refresh_devices(&mut self, devices: Option<Vec<String>>, synthetic: Vec<String>) {
        if let Some(confirmed) = &devices {
            self.wake_returned_routes(confirmed);
        }
        let Some(devices) =
            adb_inventory::with_synthetic(devices, self.discovery.inventory(), synthetic)
        else {
            return;
        };
        self.launches.refresh(&devices);
        self.identities
            .retain(|serial, _| devices.contains(serial) || self.current.as_ref() == Some(serial));
        self.discovery.refresh(devices, &self.config.adb);
    }

    fn probe_ready(&mut self, serial: String, identity: Option<String>) {
        self.launches.observe(&serial, identity.as_deref());
        let changed = self.identities.get(&serial) != identity.as_ref();
        if let Some(identity) = identity {
            self.identities.insert(serial.clone(), identity);
        } else {
            self.identities.remove(&serial);
        }
        if changed {
            self.revalidate_identity(&serial);
        }
    }

    fn revalidate_identity(&mut self, serial: &str) {
        if !self.attachments.contains_key(serial) {
            return;
        }
        if self.current.as_deref() == Some(serial) {
            self.config.tablet.begin_with_transport(
                Some(attachment_identity(serial, &self.identities)),
                Some(blent_config::adb::transport_of(serial)),
            );
        }
        self.remove_assignment(serial);
    }

    fn change_primary(&mut self, found: &Option<String>) {
        if self.current == *found || (found.is_some() && !self.slots.adb_allowed(0)) {
            return;
        }
        // Invalidate before a forwarding operation can deliver new metadata.
        self.config.tablet.begin_with_transport(
            found
                .as_ref()
                .map(|serial| attachment_identity(serial, &self.identities)),
            found.as_deref().map(blent_config::adb::transport_of),
        );
        let old = self.current.clone();
        disconnected_primary(&mut self.current, &mut self.wifi_announced);
        if let Some(old) = old {
            self.remove_assignment(&old);
        }
        // A surviving extra may become primary. Retire its previous slot before
        // reusing the serial's forwarding owner; ready state belongs to a slot.
        if let Some(serial) = found {
            self.remove_assignment(serial);
        }
        self.current = found.clone();
    }

    fn prepare(&mut self, serial: String, pending: Pending, ports: (u16, u16)) {
        let tablet = pending
            .session
            .as_ref()
            .map_or(&self.config.tablet, |session| &session.tablet_tx);
        self.attachments.insert(serial.clone(), tablet.clone());
        let work = preparation::Preparation {
            routes: self.routes.entry(serial.clone()).or_default().clone(),
            serial: serial.clone(),
            ports,
            token: tablet.token(),
            token_dir: self.config.token_dir.clone(),
            instance: pending.instance,
            adb: self.config.adb.clone(),
            ticket: self
                .launches
                .observe(&serial, self.identities.get(&serial).map(String::as_str))
                .filter(|_| self.config.auto_launch),
            retry: self.forwarding.remove(&serial).unwrap_or_default(),
        };
        self.pending.insert(serial.clone(), pending);
        self.mutations.schedule(serial, work.run());
    }

    fn prepare_primary(&mut self) {
        if self.retiring_slots.contains(&0) {
            return;
        }
        let Some(serial) = self
            .current
            .clone()
            .filter(|serial| self.can_prepare(serial))
        else {
            return;
        };
        if self
            .slots
            .reserve(DisplayOwner::Adb(serial.clone()), 0)
            .is_err()
        {
            return;
        }
        self.config.tablet.begin_with_transport(
            Some(attachment_identity(&serial, &self.identities)),
            Some(blent_config::adb::transport_of(&serial)),
        );
        self.prepare(
            serial,
            Pending {
                instance: 0,
                session: None,
            },
            self.config.ports,
        );
    }

    fn available_slot(&self) -> Option<u32> {
        self.slots.next_adb_extra()
    }

    async fn prepare_extra(&mut self, serial: String) {
        if !self.can_prepare(&serial) {
            return;
        }
        let Some(instance) = self.available_slot() else {
            return;
        };
        let Ok(ticket) = self
            .slots
            .reserve(DisplayOwner::Adb(serial.clone()), instance)
        else {
            return;
        };
        // Only local listener binding awaits here. Device commands run in the
        // owned mutation job, while this owner retains the unactivated runtime.
        let session = match spawn_extra_session(&self.config.extra, instance).await {
            Ok(session) => session,
            Err(error) => {
                self.slots.close(ticket).expect("owned startup ticket");
                self.slots
                    .retired(ticket)
                    .expect("unpublished startup failed");
                warn!("Could not start tablet {}: {error}", instance + 1);
                self.forwarding
                    .entry(serial)
                    .or_default()
                    .allow(Instant::now());
                return;
            }
        };
        session.tablet_tx.begin_with_transport(
            Some(attachment_identity(&serial, &self.identities)),
            Some(blent_config::adb::transport_of(&serial)),
        );
        let ports = (session.video_port, session.input_port);
        self.prepare(
            serial,
            Pending {
                instance,
                session: Some(session),
            },
            ports,
        );
    }

    async fn reconcile(&mut self) {
        self.preempt_for_usb();
        if self.discovery.initial_probes_finished() {
            self.launches.retain(self.discovery.inventory());
        }
        let eligible: Vec<_> = self
            .discovery
            .eligible()
            .into_iter()
            .filter(|serial| {
                self.slots
                    .adb_enabled(serial, self.identities.get(serial).map(String::as_str))
            })
            .collect();
        let devices =
            select_device_transports(&eligible, self.current.as_deref(), &self.identities);
        // A working extra keeps its original lease; stopping the primary must
        // not promote/restart another tablet merely to fill slot zero.
        let primary: Vec<_> = devices
            .iter()
            .filter(|serial| !self.extras.contains_key(*serial))
            .cloned()
            .collect();
        let preferred = current_transport(&primary, self.current.as_deref(), &self.identities);
        let found =
            select_tablet(&primary, preferred.as_deref()).filter(|_| self.slots.adb_allowed(0));
        self.change_primary(&found);
        let others = extra_devices(&devices, found.as_deref());
        self.remove_gone(&others);
        self.forwarding
            .retain(|serial, _| self.discovery.present(serial));
        self.prepare_primary();
        for serial in others {
            self.prepare_extra(serial).await;
        }
        self.report_admission(&eligible, &devices);
    }

    fn remove_gone(&mut self, others: &[String]) {
        let gone: Vec<_> = self
            .extras
            .keys()
            .chain(self.pending.keys())
            .filter(|serial| self.current.as_ref() != Some(*serial) && !others.contains(*serial))
            .cloned()
            .collect();
        for serial in gone {
            self.remove_assignment(&serial);
        }
    }

    fn prepared(&mut self, serial: String, ready: bool, retry: RelaunchBackoff) {
        let Some(pending) = self.pending.remove(&serial) else {
            return;
        };
        self.forwarding.insert(serial.clone(), retry);
        if !ready {
            self.retire(serial, pending.instance, pending.session, None);
            return;
        }
        if let Some(session) = pending.session {
            let _ = session.tablet_tx.send(true);
            self.extras.insert(serial.clone(), session);
        } else {
            let _ = self.config.tablet.send(true);
            self.tokens.reset_primary();
        }
        announce_transport(&serial);
        info!(
            "Tablet {} connected over {} ({serial})",
            pending.instance + 1,
            transport_of(&serial).label()
        );
        self.ready.insert(serial.clone());
        self.tokens.prepared(serial);
    }

    fn mutation_ready(
        &mut self,
        serial: String,
        result: std::result::Result<Mutation, tokio::task::JoinError>,
    ) {
        match result {
            Ok(Mutation::Prepared { ready, retry }) => self.prepared(serial, ready, retry),
            Ok(_) => {}
            Err(error) => {
                if !error.is_cancelled() {
                    warn!("Device operation failed for {serial}: {error}");
                }
                if let Some(pending) = self.pending.remove(&serial) {
                    self.retire(serial, pending.instance, pending.session, None);
                }
            }
        }
    }

    fn publish(&self, ledger: &mut Option<runtime::SessionLedger>) {
        let Some(ledger) = ledger else {
            return;
        };
        if let Err(error) = ledger.update_views(self.session_views()) {
            warn!("Could not update tablet sessions: {error}");
        }
    }

    fn sessions(&self) -> Vec<runtime::TabletSession> {
        self.session_views()
            .map(TabletSessionView::into_owned)
            .collect()
    }

    fn session_views(&self) -> impl Iterator<Item = TabletSessionView<'_>> {
        let primary = self
            .current
            .iter()
            .filter(|serial| self.ready.contains(*serial))
            .map(|serial| TabletSessionView {
                identity: IdentityView::Adb(serial),
                instance: 0,
                video_port: self.config.ports.0,
                input_port: self.config.ports.1,
            });
        let extras = self
            .extras
            .iter()
            .map(|(serial, session)| TabletSessionView {
                identity: IdentityView::Adb(serial),
                instance: session.instance,
                video_port: session.video_port,
                input_port: session.input_port,
            });
        let sessions = primary.chain(extras);
        #[cfg(feature = "accessory-transport")]
        let sessions = sessions.chain(self.config.usb.iter().flat_map(usb_display::Native::status));
        sessions
    }

    async fn stop(mut self) {
        if let Some(control) = self.control.take() {
            control.close().await;
        }
        let _ = self.config.tablet.send(false);
        self.inventory.abort_all();
        while self.inventory.join_next().await.is_some() {}
        self.discovery.stop().await;
        self.mutations.stop().await;
        let serials: HashSet<_> = self
            .current
            .iter()
            .chain(self.pending.keys())
            .chain(self.extras.keys())
            .cloned()
            .collect();
        for serial in serials {
            self.remove_assignment(&serial);
        }
        #[cfg(feature = "accessory-transport")]
        if let Some(usb) = &mut self.config.usb {
            usb.stop(&mut self.slots).await;
        }
        while let Some(result) = self.retiring.join_next().await {
            self.retirement_finished(result);
        }
    }
}

impl Monitor {
    async fn step(&mut self, event: Event, ledger: &mut Option<runtime::SessionLedger>) -> bool {
        if matches!(event, Event::Stop) {
            return false;
        }
        #[cfg(feature = "accessory-transport")]
        let native_only = matches!(event, Event::UsbTick | Event::UsbStartup(_));
        #[cfg(not(feature = "accessory-transport"))]
        let native_only = false;
        #[cfg(feature = "accessory-transport")]
        let event = self.usb_event(event);
        #[cfg(not(feature = "accessory-transport"))]
        let event = Some(event);
        if let Some(event) = event {
            apply_event(self, event).await;
        }
        #[cfg(feature = "accessory-transport")]
        self.usb_progress();
        if !native_only {
            self.reconcile().await;
        }
        self.publish(ledger);
        true
    }
}

async fn apply_event(state: &mut Monitor, event: Event) {
    match event {
        Event::Control(call) => control::handle(state, call),
        Event::Tick => state.tick(),
        Event::Probe(Some((serial, identity))) => state.probe_ready(serial, identity),
        Event::Mutation(serial, result) => state.mutation_ready(serial, result),
        Event::Inventory(Some(result)) => state.inventory_finished(result),
        Event::Retired(Some(result)) => state.retirement_finished(result),
        Event::PrimaryToken => state.primary_token(Instant::now()),
        Event::ExtraToken(serial) => state.extra_token(serial, Instant::now()),

        _ => {}
    }
}

pub(crate) fn with_usb(
    mut config: Config,
    runtime: &ExtraSession,
    listeners: blent::session_network::RetainedListeners,
) -> Config {
    #[cfg(feature = "accessory-transport")]
    {
        let native = blent::broker::linux::client::Launch::from_environment()
            .and_then(|launch| usb_display::Native::new(&config, runtime, listeners, launch));
        match native {
            Ok(native) => config.usb = Some(native),
            Err(error) => warn!("Native USB display unavailable: {error}"),
        }
    }
    #[cfg(not(feature = "accessory-transport"))]
    let _ = (runtime, listeners, &mut config);
    config
}

fn usb_poll_interval() -> tokio::time::Interval {
    let mut interval = tokio::time::interval(Duration::from_millis(100));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

pub(crate) async fn run(
    config: Config,
    failure: watch::Sender<Option<blent::session_state::Failure>>,
) {
    let mut shutdown = config.extra.shutdown_rx.clone();
    let mut state = Monitor::new(config);
    match control::Control::bind() {
        Ok(control) => state.control = Some(control),
        Err(error) => warn!("Per-tablet display controls unavailable: {error:#}"),
    }
    let mut ledger = session_ledger();
    let mut interval = tokio::time::interval(Duration::from_secs(2));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut usb_interval = usb_poll_interval();
    while !*shutdown.borrow() {
        if state.report_failure(&failure) {
            break;
        }
        let event = state
            .event(&mut interval, &mut usb_interval, &mut shutdown)
            .await;
        if !state.step(event, &mut ledger).await {
            break;
        }
    }
    state.stop().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn t2466_usb_poll_coalesces_overdue_ticks_and_keeps_cadence() {
        use tokio::time::{advance, Instant};

        let started = Instant::now();
        let mut polls = usb_poll_interval();
        assert_eq!(polls.tick().await, started);

        advance(Duration::from_millis(350)).await;
        assert_eq!(polls.tick().await, started + Duration::from_millis(100));
        assert_eq!(Instant::now(), started + Duration::from_millis(350));
        assert_eq!(polls.tick().await, started + Duration::from_millis(400));
        assert_eq!(Instant::now(), started + Duration::from_millis(400));
        assert_eq!(polls.tick().await, started + Duration::from_millis(500));
    }

    #[tokio::test]
    async fn t2466_monitor_drops_private_publication_after_shutdown() {
        if isolated("monitor::tests::t2466_monitor_drops_private_publication_after_shutdown") {
            return;
        }
        let mut config = fixture().config;
        let (stop, shutdown) = watch::channel(false);
        config.extra.shutdown_rx = shutdown;
        let (failure, _failed) = watch::channel(None);
        let ledger = runtime::sessions_path().unwrap();
        let monitor = tokio::spawn(run(config, failure));
        tokio::time::timeout(Duration::from_secs(3), async {
            while !ledger.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(3), monitor)
            .await
            .unwrap()
            .unwrap();
        assert!(!ledger.exists());
    }

    #[test]
    fn t2712_unchanged_monitor_assignments_do_not_allocate_a_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sessions.json");
        let mut ledger = Some(runtime::SessionLedger::new(path.clone()).unwrap());
        let mut state = fixture();
        state.current = Some("first-tablet".into());
        state.ready.insert("first-tablet".into());
        state.publish(&mut ledger);
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("first-tablet"));
        assert_no_snapshot_allocation(&state, &mut ledger);

        state.current = Some("second-tablet".into());
        state.ready.insert("second-tablet".into());
        state.publish(&mut ledger);
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("second-tablet"));
        state.ready.clear();
        state.publish(&mut ledger);
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("second-tablet"));
    }

    pub(super) fn assert_no_snapshot_allocation(
        state: &Monitor,
        ledger: &mut Option<runtime::SessionLedger>,
    ) {
        let ((), counts) = crate::allocation_probe::measure(|| {
            for _ in 0..128 {
                state.publish(ledger);
            }
        });
        assert_eq!(
            counts.allocations + counts.reallocations,
            0,
            "{} requested bytes",
            counts.requested_bytes
        );
    }

    #[tokio::test]
    async fn t388_route_follows_adb_transport_not_physical_identity() {
        let mut state = fixture();
        let mut previous = None;
        for (serial, expected) in [
            ("8002RH1010011900", "usb"),
            ("[::1]:5555", "network"),
            ("tablet._adb-tls-connect._tcp.local.", "network"),
            ("8002RH1010011900", "usb"),
        ] {
            state
                .identities
                .insert(serial.into(), "same-physical-tablet".into());
            state.change_primary(&Some(serial.into()));
            if let Some(lease) = previous.take() {
                let lease: attachment::Lease = lease;
                assert!(!lease.apply(|| panic!("T388: retired route used")));
            }
            let lease = state.config.tablet.lease();
            assert_eq!(lease.transport(), Some(expected));
            previous = Some(lease);
            state.prepare_primary();
            assert_eq!(state.config.tablet.lease().transport(), Some(expected));
        }
        state.change_primary(&None);
        assert_eq!(state.config.tablet.lease().transport(), None);
        state.stop().await;
    }

    // T1482: native route locks belong to a private fixture namespace.
    pub(super) fn isolated(name: &str) -> bool {
        if std::env::var_os("BLENT_T1482_MONITOR").is_some() {
            return false;
        }
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("BLENT_T1482_MONITOR", "1")
            .env("XDG_RUNTIME_DIR", root.path())
            .env("XDG_CONFIG_HOME", root.path())
            .env("HOME", root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "T1482: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        true
    }

    pub(super) fn fixture() -> Monitor {
        let (tablet, extra, _stop) = crate::discovery_tests::monitor_inputs(2, (18000, 18001));
        Monitor::new(Config {
            ports: (18000, 18001),
            auto_launch: false,
            tablet,
            token_dir: None,
            relaunch: Default::default(),
            extra,
            adb: "/missing-test-adb".into(),
            package_interval: Duration::ZERO,
            offline_reset_seconds: 0,
            usb_reset: |_| anyhow::bail!("T2499: no USB reset in the monitor fixture"),
            #[cfg(feature = "accessory-transport")]
            usb: None,
        })
    }

    #[tokio::test]
    async fn t390_promoting_an_extra_retires_its_previous_slot() {
        let mut state = fixture();
        let runtime = session::Spec {
            capture: capture::CaptureConfig {
                instance: 1,
                helper_path: "/missing-t390-helper".into(),
                ..Default::default()
            },
            ports: (0, 0),
            token: None,
            devices: blent_config::InputDevices::NONE,
        }
        .prepare(state.config.extra.mode_tx.clone())
        .unwrap()
        .start(state.config.extra.shutdown_rx.clone())
        .await
        .unwrap();
        let report = runtime::TabletSession {
            identity: DisplayOwner::Adb("SURVIVOR".into()),
            instance: 1,
            video_port: runtime.video_port,
            input_port: runtime.input_port,
        };
        state.current = Some("OLD".into());
        state.ready.insert("SURVIVOR".into());
        state.extras.insert("SURVIVOR".into(), runtime);
        assert_eq!(state.sessions(), [report]);
        state
            .slots
            .reserve(DisplayOwner::Adb("SURVIVOR".into()), 1)
            .unwrap();
        state.change_primary(&Some("SURVIVOR".into()));
        assert!(
            !state.extras.contains_key("SURVIVOR"),
            "T390: promoted tablet still owns its old extra slot"
        );
        assert!(
            !state.ready.contains("SURVIVOR"),
            "T390: old slot readiness leaked into primary"
        );
        assert!(state.retiring_slots.contains(&1));
        assert_eq!(
            state.available_slot(),
            None,
            "T390: reused ports before prior owner joined"
        );
        let retired = state.retiring.join_next().await.unwrap().unwrap();
        state.retired(retired);
        assert_eq!(state.available_slot(), Some(1));
        state.stop().await;
    }
}

#[cfg(test)]
#[path = "monitor_test_support.rs"]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "monitor/probe_tests.rs"]
mod probe_tests;

#[cfg(test)]
#[path = "monitor/inventory_tests.rs"]
mod inventory_tests;

#[cfg(test)]
#[path = "monitor/launch_tests.rs"]
mod launch_tests;

#[cfg(test)]
mod credential_tests;

#[cfg(test)]
mod coverage_tests;

#[cfg(test)]
mod route_tests;

#[cfg(test)]
mod diagnostic_tests;

#[cfg(test)]
mod identity_tests;
