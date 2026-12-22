//! T2825. Exercise the actual egui cards, media supervisors and display IPC.
//! Substitute only the device sessions and a process-local display owner.
use super::*;
use blent::{audio_control, camera_control};
use blent_config::{
    audio::{AudioState, Direction},
    connection::pairing::PeerId,
    display_control::{Command, Reply},
    linux::display_control::Server,
};
use std::time::{Duration, Instant};

const CARDS: [Resource; 4] = [
    Resource::Display,
    Resource::Camera,
    Resource::Microphone,
    Resource::Speakers,
];

// Factories are plain function pointers. Only this test writes the event log.
static EVENTS: Mutex<Vec<(Resource, Identity, bool)>> = Mutex::new(Vec::new());

async fn session(
    resource: Resource,
    serial: Option<String>,
    peer: Option<String>,
    mut stop: tokio::sync::watch::Receiver<bool>,
    streaming: impl FnOnce(),
) {
    let target = Identity::selection(serial.as_deref(), peer.as_deref())
        .unwrap()
        .unwrap();
    EVENTS
        .lock()
        .unwrap()
        .push((resource, target.clone(), true));
    streaming();
    camera_control::cancelled(&mut stop).await;
    EVENTS.lock().unwrap().push((resource, target, false));
}

fn camera() -> Result<Box<dyn CameraBackend>, String> {
    let controller = camera_control::Controller::new(|options, stop, report| async move {
        session(
            Resource::Camera,
            options.serial,
            options.usb_peer,
            stop,
            || report.update(CameraState::Streaming),
        )
        .await;
        Ok(())
    })
    .unwrap();
    Ok(Box::new(controller))
}

fn audio() -> Result<Box<dyn AudioController>, String> {
    let controller = audio_control::Controller::new(|options, stop, report| async move {
        let resource = match options.profile.direction {
            Direction::Microphone => Resource::Microphone,
            Direction::Speakers => Resource::Speakers,
        };
        session(resource, options.serial, options.usb_peer, stop, || {
            report.update(AudioState::Streaming, "Streaming")
        })
        .await;
        Ok(())
    })
    .unwrap();
    Ok(Box::new(controller))
}

fn snapshot(target: &Identity, generation: Option<u64>) -> Snapshot {
    let mut snapshot = display();
    if let Some(generation) = generation {
        snapshot.assignments[0].target = target.clone();
        snapshot.assignments[0].lease.generation = generation;
    } else {
        snapshot.assignments.clear();
    }
    snapshot
}

struct Workspace {
    app: App,
    context: egui::Context,
    target: Identity,
    active: Vec<Resource>,
    generation: u64,
}

impl Workspace {
    fn new(mut app: App, target: Identity) -> Self {
        app.camera.create = camera;
        app.microphone.create = audio;
        app.speakers.create = audio;
        let device =
            Device::new(target.clone(), "Tablet".into(), Presence::Connected, false).unwrap();
        {
            let mut status = app.status.lock().unwrap();
            let status = Arc::make_mut(&mut status);
            status.daemon_pid = std::process::id();
            status.display = Some(Arc::new(snapshot(&target, None)));
            status.tablets = vec![device].into();
        }
        Self {
            app,
            context: Default::default(),
            target,
            active: Vec::new(),
            generation: 0,
        }
    }

    fn click(&mut self, resource: Resource, enabled: bool) {
        let verb = match (enabled, resource) {
            (true, _) => "Start",
            (false, Resource::Display) => "Disconnect",
            (false, _) => "Stop",
        };
        let label = format!("{verb} {}", title(resource).to_lowercase());
        click_settings_text(&mut self.app, &self.context, &label, window_test_frame);
    }

    async fn display_change(&mut self, enabled: bool) {
        let mut server = Server::bind(1).unwrap();
        self.click(Resource::Display, enabled);
        let call = tokio::time::timeout(Duration::from_secs(3), server.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            call.command,
            Command::Set {
                owner: display().owner,
                target: self.target.clone(),
                enabled,
                expected: (!enabled).then_some(Lease {
                    slot: 0,
                    generation: self.generation
                }),
            }
        );
        self.generation += u64::from(enabled);
        let snapshot = snapshot(&self.target, enabled.then_some(self.generation));
        server.respond(
            call,
            Reply {
                snapshot: snapshot.clone(),
                layout: None,
                error: None,
            },
        );
        server.close().await;
        crate::tests::wait_for_work(&mut self.app);
        assert!(
            self.app.message.contains("Display request accepted"),
            "{}",
            self.app.message
        );
        Arc::make_mut(&mut self.app.status.lock().unwrap()).display = Some(Arc::new(snapshot));
    }

    fn views(&mut self) -> [ResourceView; 4] {
        let status = self.app.status.lock().unwrap().clone();
        CARDS.map(|resource| self.app.resource_view(&status, &self.target, resource).0)
    }

    fn settle(&mut self) {
        let expected = CARDS.map(|card| {
            if self.active.contains(&card) {
                ResourceView::Here(Activity::InUse)
            } else {
                ResourceView::NotStarted
            }
        });
        let start = Instant::now();
        while self.views() != expected {
            window_test_frame(&mut self.app, &self.context, vec![]);
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "wanted {expected:?}, saw {:?}",
                self.views()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn toggle(&mut self, resource: Resource) {
        let enabled = !self.active.contains(&resource);
        if enabled {
            self.active.push(resource)
        } else {
            self.active.retain(|&card| card != resource)
        }
        if resource == Resource::Display {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(self.display_change(enabled));
        } else {
            self.click(resource, enabled);
        }
        self.settle();
        let events = std::mem::take(&mut *EVENTS.lock().unwrap());
        if resource == Resource::Display {
            assert!(events.is_empty());
        } else {
            assert_eq!(events, vec![(resource, self.target.clone(), enabled)]);
        }
    }
}

#[test]
fn t2825_all_cards_start_stop_and_restart_on_both_transports() {
    if crate::tests::isolated_display_owner() {
        return;
    }
    let peer = PeerId::parse("b".repeat(64)).unwrap();
    for target in [Identity::Adb("tablet".into()), Identity::UsbPeer(peer)] {
        let (_root, app) = settings_test_app(Tab::Overview);
        let mut workspace = Workspace::new(app, target);
        for card in CARDS {
            workspace.toggle(card);
            workspace.toggle(card);
        }
        for card in CARDS {
            workspace.toggle(card);
        }
        for card in CARDS {
            workspace.toggle(card);
            workspace.toggle(card);
        }
        for card in CARDS.into_iter().rev() {
            workspace.toggle(card);
        }
        assert!(workspace.active.is_empty());
    }
}
