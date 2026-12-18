//! All overlay state belongs to this single X11 client. Closing its connection
//! destroys its window and balances its XFixes hide even on abrupt process loss.
use super::{
    selection::Selection,
    sprite::Sprite,
    target::{Area, Target},
    Mode, X,
};
use anyhow::Result;
use std::time::{Duration, Instant};
use x11rb::{
    connection::Connection,
    protocol::{
        randr::{self, ConnectionExt as _},
        shape,
        xfixes::{self, ConnectionExt as _},
        xproto::ConnectionExt as _,
        Event,
    },
};

struct Display {
    mode: Mode,
    selection: Selection,
    area: Area,
    root: u32,
    edid_atom: u32,
    compositor: u32,
    target: Target,
    sprite: Sprite,
    topology_dirty: bool,
    image_dirty: bool,
    usable: bool,
    visible: bool,
}
impl Display {
    fn new(c: &X, screen: usize, mode: Mode) -> Result<Self> {
        let root = c.setup().roots[screen].root;
        let version = c.xfixes_query_version(5, 0)?.reply()?;
        anyhow::ensure!(version.major_version >= 4, "cursor visibility unavailable");
        let shape = shape::query_version(c)?.reply()?;
        anyhow::ensure!(
            (shape.major_version, shape.minor_version) >= (1, 1),
            "click-through windows unavailable"
        );
        c.randr_query_version(1, 3)?.reply()?;
        let compositor = c
            .intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes())?
            .reply()?
            .atom;
        let edid_atom = c.intern_atom(false, b"EDID")?.reply()?.atom;
        let sprite = Sprite::new(c, screen)?;
        let selection = Selection::new(c, screen, sprite.win)?;
        subscribe(c, root, compositor, selection.atom)?;
        Ok(Self {
            root,
            edid_atom,
            compositor,
            target: Target::default(),
            sprite,
            mode,
            selection,
            area: Area::Standby,
            topology_dirty: true,
            image_dirty: true,
            usable: false,
            visible: false,
        })
    }

    fn observe(&mut self, c: &X) -> Result<()> {
        for _ in 0..128 {
            match c.poll_for_event()? {
                None => break,
                Some(Event::XfixesCursorNotify(_)) => self.image_dirty = true,
                Some(
                    Event::RandrNotify(_)
                    | Event::RandrScreenChangeNotify(_)
                    | Event::XfixesSelectionNotify(_),
                ) => self.topology_dirty = true,
                Some(Event::Error(e)) => anyhow::bail!("X11 cursor error: {e:?}"),
                _ => {}
            }
        }
        Ok(())
    }

    fn refresh_target(&mut self, c: &X, edid: &[u8]) -> Result<()> {
        if self.topology_dirty {
            let snapshot = if c.get_selection_owner(self.compositor)?.reply()?.owner != 0 {
                Target::read(c, self.root, self.edid_atom, edid)
            } else {
                Ok(Some(Target::default()))
            };
            self.topology_dirty = !self.target.refresh(snapshot)?;
            self.refresh_area(c)?;
        }
        Ok(())
    }

    fn refresh_area(&mut self, c: &X) -> Result<()> {
        let claim = self.mode == Mode::Continuous && self.target.identified();
        if self.area == Area::Desktop && !claim {
            self.visible(c, false)?;
        }
        self.area = match self.selection.reconcile(c, claim)? {
            x11rb::NONE => Area::Tablet,
            owner if owner == self.sprite.win => Area::Desktop,
            _ => Area::Standby,
        };
        Ok(())
    }

    fn tick(&mut self, c: &X, edid: &[u8]) -> Result<()> {
        self.observe(c)?;
        self.refresh_target(c, edid)?;
        if !self.area.may_show(&self.target) {
            return self.visible(c, false);
        }
        let p = c.query_pointer(self.root)?.reply()?;
        if !p.same_screen || !self.area.includes(&self.target, p.root_x, p.root_y) {
            return self.visible(c, false);
        }
        if self.image_dirty {
            self.usable = self.sprite.refresh(c)?;
            self.image_dirty = false;
        }
        if self.usable {
            self.sprite.place(c, p.root_x, p.root_y)?;
        }
        self.visible(c, self.usable)
    }

    fn visible(&mut self, c: &X, show: bool) -> Result<()> {
        if self.visible != show {
            if show {
                self.sprite.show(c, self.root)?;
            } else {
                self.sprite.hide(c, self.root)?;
            }
            self.visible = show;
        }
        Ok(())
    }
}
fn subscribe(c: &X, root: u32, cm: u32, desktop: u32) -> Result<()> {
    use randr::NotifyMask as R;
    c.randr_select_input(
        root,
        R::SCREEN_CHANGE | R::CRTC_CHANGE | R::OUTPUT_CHANGE | R::OUTPUT_PROPERTY,
    )?
    .check()?;
    c.xfixes_select_cursor_input(root, xfixes::CursorNotifyMask::DISPLAY_CURSOR)?
        .check()?;
    use xfixes::SelectionEventMask as S;
    let mask = S::SET_SELECTION_OWNER | S::SELECTION_CLIENT_CLOSE | S::SELECTION_WINDOW_DESTROY;
    for selection in [cm, desktop] {
        c.xfixes_select_selection_input(root, selection, mask)?
            .check()?;
    }
    Ok(())
}
// The daemon owns the only writing end. Readability (including EOF) is cutoff.
fn owner_present(wait: Duration) -> std::io::Result<bool> {
    let mut pipe = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    let result = unsafe { libc::poll(&mut pipe, 1, wait.as_nanos().div_ceil(1_000_000) as i32) };
    if result >= 0 {
        return Ok(result == 0);
    }
    let e = std::io::Error::last_os_error();
    if e.kind() == std::io::ErrorKind::Interrupted {
        Ok(true)
    } else {
        Err(e)
    }
}
pub(super) fn run(edid: &[u8], mode: Mode) -> Result<()> {
    // Arm before checking the pipe: death during startup either closes the
    // sole writer first or signals this worker, even during a blocked X request.
    blent_config::linux::processes::kill_on_parent_exit()?;
    if !owner_present(Duration::ZERO)? {
        return Ok(());
    }
    let (c, screen) = X::connect(None)?;
    let mut display = Display::new(&c, screen, mode)?;
    let mut wait = Duration::ZERO;
    while owner_present(wait)? {
        let start = Instant::now();
        display.tick(&c, edid)?;
        // While X is reconfiguring, the native pointer is visible and the
        // overlay has no valid geometry. Give the layout time to settle.
        wait = if display.topology_dirty {
            Duration::from_millis(100)
        } else {
            Duration::from_secs_f64(1.0 / 60.0).saturating_sub(start.elapsed())
        };
    }
    display.visible(&c, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn t2579_ineligible_ticks_skip_pointer_requests_on_an_owned_x_server() {
        const CHILD: &str = "BLENT_CURSOR_IDLE_REQUEST_FIXTURE";
        if std::env::var_os(CHILD).is_none() {
            let status = Command::new("xvfb-run")
                .arg("-a")
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    std::thread::current().name().unwrap(),
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let (c, screen) = X::connect(None).unwrap();
        let mut display = Display::new(&c, screen, Mode::Continuous).unwrap();
        let edid = b"BLNT";
        display.tick(&c, edid).unwrap();
        assert!(!display.target.identified());
        let requests = [Area::Tablet, Area::Desktop, Area::Standby].map(|area| {
            display.area = area;
            idle_requests(&mut display, &c, edid)
        });
        check_cursor_recovery(&mut display, &c, screen, edid);
        assert_eq!(requests, [0, 0, 0]);
    }

    fn idle_requests(display: &mut Display, c: &X, edid: &[u8]) -> u64 {
        let before = c.get_input_focus().unwrap();
        let first = before.sequence_number();
        before.reply().unwrap();
        for _ in 0..12 {
            display.tick(c, edid).unwrap();
        }
        let after = c.get_input_focus().unwrap();
        let last = after.sequence_number();
        after.reply().unwrap();
        last - first - 1
    }

    fn check_cursor_recovery(display: &mut Display, c: &X, screen: usize, edid: &[u8]) {
        use x11rb::protocol::xproto::{AtomEnum, PropMode};
        let resources = c
            .randr_get_screen_resources_current(display.root)
            .unwrap()
            .reply()
            .unwrap();
        c.randr_change_output_property(
            resources.outputs[0],
            display.edid_atom,
            AtomEnum::INTEGER.into(),
            8,
            PropMode::REPLACE,
            edid.len() as u32,
            edid,
        )
        .unwrap()
        .check()
        .unwrap();
        c.set_selection_owner(display.sprite.win, display.compositor, x11rb::CURRENT_TIME)
            .unwrap()
            .check()
            .unwrap();
        display.tick(c, edid).unwrap();
        assert!(display.target.identified());
        assert!(display.area == Area::Desktop && display.visible);

        let successor = Sprite::new(c, screen).unwrap();
        c.set_selection_owner(successor.win, display.selection.atom, x11rb::CURRENT_TIME)
            .unwrap()
            .check()
            .unwrap();
        display.image_dirty = true;
        display.tick(c, edid).unwrap();
        assert!(display.area == Area::Standby && !display.visible);
        assert!(display.image_dirty);
        c.destroy_window(successor.win).unwrap().check().unwrap();
        display.tick(c, edid).unwrap();
        assert!(display.area == Area::Desktop && display.visible);
        assert!(!display.image_dirty);
        display.visible(c, false).unwrap();
    }

    #[test]
    fn t2123_invalid_cursor_resources_report_errors_and_leave_selection_free() {
        const CHILD: &str = "BLENT_CURSOR_INVALID_X11_FIXTURE";
        if std::env::var_os(CHILD).is_none() {
            let status = Command::new("xvfb-run")
                .arg("-a")
                .arg(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let (c, screen) = X::connect(None).unwrap();
        let root = c.setup().roots[screen].root;
        c.randr_query_version(1, 3).unwrap().reply().unwrap();
        c.xfixes_query_version(5, 0).unwrap().reply().unwrap();
        let never_created = c.generate_id().unwrap();
        let selection = Selection::new(&c, screen, never_created).unwrap();
        assert!(selection.reconcile(&c, true).is_err());
        assert_eq!(
            c.get_selection_owner(selection.atom)
                .unwrap()
                .reply()
                .unwrap()
                .owner,
            0
        );
        assert!(subscribe(&c, never_created, selection.atom, selection.atom).is_err());
        subscribe(&c, root, selection.atom, selection.atom).unwrap();
    }

    extern "C" fn wake(_: libc::c_int) {}

    #[test]
    fn t2124_interrupted_owner_wait_preserves_live_pipe() {
        const CHILD: &str = "BLENT_CURSOR_SIGNAL_FIXTURE";
        if std::env::var_os(CHILD).is_some() {
            interrupted();
            return;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "display_cursor::worker::tests::t2124_interrupted_owner_wait_preserves_live_pipe",
            ])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let writer = child.stdin.take().unwrap();
        assert!(child.wait().unwrap().success());
        drop(writer);
    }

    fn interrupted() {
        // This subprocess owns its signal disposition. Target only the test thread.
        let target = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = wake as *const () as usize;
            libc::sigemptyset(&mut action.sa_mask);
            assert_eq!(
                libc::sigaction(libc::SIGUSR1, &action, std::ptr::null_mut()),
                0
            );
            libc::pthread_self()
        };
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(40));
                assert_eq!(unsafe { libc::pthread_kill(target, libc::SIGUSR1) }, 0);
            });
            let start = Instant::now();
            assert!(owner_present(Duration::from_secs(2)).unwrap());
            assert!(start.elapsed() < Duration::from_secs(2));
        });
    }
}
