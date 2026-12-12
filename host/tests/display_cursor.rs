//! T2124: exercise pointer input and cursor ownership on a private X server.
#![cfg(target_os = "linux")]
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{randr::ConnectionExt as _, shape, xproto::*},
    CURRENT_TIME,
};

#[test]
fn t2124_display_cursor() {
    if private_server("t2124_display_cursor") {
        native_case();
    }
}

fn private_server(test: &str) -> bool {
    if std::env::var_os("BLENT_CURSOR_FIXTURE").is_none() {
        let status = Command::new("xvfb-run")
            .args(["-a", "-s", "-screen 0 320x240x24 -nolisten tcp"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env("BLENT_CURSOR_FIXTURE", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return false;
    }
    true
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "cursor presentation transition missing"
        );
        std::thread::sleep(Duration::from_millis(12));
    }
}

fn native_case() {
    let (c, screen) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[screen].root;
    let (edid, display, name) = setup(&c, root);
    let mut bytes = [0u8; 128];
    bytes[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
    bytes[127] = 6;
    let set = |bytes: &[u8]| set_property(&c, display, edid, bytes);
    set(&bytes);
    let pos = || position(&c, root, name);
    let baseline = c.query_pointer(root).unwrap().reply().unwrap().child;
    let mut worker = worker_for(&bytes);
    wait_for(|| pos().is_some());
    check_motion(&c, root, name);
    check_input(&c, root, name, baseline);
    check_shape(&c, root, name);
    set(&[0; 128]);
    wait_for(|| pos().is_none());
    set(&bytes);
    wait_for(|| pos().is_some());
    drop(worker.stdin.take());
    assert!(worker.wait().unwrap().success());
    wait_for(|| overlay(&c, root, name).is_none());
    check_crash(&c, root, name, &bytes);
}

fn overlay(c: &x11rb::rust_connection::RustConnection, root: u32, name: u32) -> Option<u32> {
    cursor_windows(c, root, name).into_iter().next()
}

fn cursor_windows(c: &x11rb::rust_connection::RustConnection, root: u32, name: u32) -> Vec<u32> {
    c.query_tree(root)
        .unwrap()
        .reply()
        .unwrap()
        .children
        .into_iter()
        .filter(|&id| {
            c.get_property(false, id, name, AtomEnum::CARDINAL, 0, 1)
                .unwrap()
                .reply()
                .ok()
                .is_some_and(|p| p.value32().and_then(|mut v| v.next()) == Some(1))
        })
        .collect()
}

fn position(
    c: &x11rb::rust_connection::RustConnection,
    root: u32,
    name: u32,
) -> Option<GetGeometryReply> {
    overlay(c, root, name)
        .and_then(|id| viewable(c, id).then(|| c.get_geometry(id).unwrap().reply().unwrap()))
}

fn check_motion(c: &x11rb::rust_connection::RustConnection, root: u32, name: u32) {
    let pos = || position(c, root, name);
    let first = pos().unwrap();
    c.warp_pointer(0u32, root, 0, 0, 0, 0, 190, 135)
        .unwrap()
        .check()
        .unwrap();
    wait_for(|| pos().is_some_and(|g| g.x != first.x || g.y != first.y));
}

fn check_input(c: &x11rb::rust_connection::RustConnection, root: u32, name: u32, baseline: u32) {
    let id = overlay(c, root, name).unwrap();
    assert!(shape::get_rectangles(c, id, shape::SK::INPUT)
        .unwrap()
        .reply()
        .unwrap()
        .rectangles
        .is_empty());
    assert_eq!(
        baseline,
        c.query_pointer(root).unwrap().reply().unwrap().child
    );
}

fn check_shape(c: &x11rb::rust_connection::RustConnection, root: u32, name: u32) {
    let font = c.generate_id().unwrap();
    c.open_font(font, b"cursor").unwrap().check().unwrap();
    let cursor = c.generate_id().unwrap();
    c.create_glyph_cursor(cursor, font, font, 34, 35, 0, 0, 0, 65535, 65535, 65535)
        .unwrap()
        .check()
        .unwrap();
    c.change_window_attributes(root, &ChangeWindowAttributesAux::new().cursor(cursor))
        .unwrap()
        .check()
        .unwrap();
    let image = x11rb::protocol::xfixes::get_cursor_image(c)
        .unwrap()
        .reply()
        .unwrap();
    wait_for(|| {
        position(c, root, name)
            .is_some_and(|g| g.x == 190 - image.xhot as i16 && g.width == image.width)
    });
}

fn setup(c: &x11rb::rust_connection::RustConnection, root: u32) -> (u32, u32, u32) {
    let atom = |name| c.intern_atom(false, name).unwrap().reply().unwrap().atom;
    x11rb::protocol::xfixes::query_version(c, 5, 0)
        .unwrap()
        .reply()
        .unwrap();
    let cm = atom(b"_NET_WM_CM_S0");
    c.set_selection_owner(root, cm, CURRENT_TIME)
        .unwrap()
        .check()
        .unwrap();
    let edid = atom(b"EDID");
    let display = c
        .randr_get_screen_resources_current(root)
        .unwrap()
        .reply()
        .unwrap()
        .outputs[0];
    (edid, display, atom(b"_BLENT_DISPLAY_CURSOR"))
}

fn set_property(c: &x11rb::rust_connection::RustConnection, display: u32, edid: u32, value: &[u8]) {
    c.randr_change_output_property(
        display,
        edid,
        AtomEnum::INTEGER.into(),
        8,
        PropMode::REPLACE,
        value.len() as u32,
        value,
    )
    .unwrap()
    .check()
    .unwrap()
}

fn worker_for(bytes: &[u8]) -> std::process::Child {
    worker_with_mode(bytes, "surface")
}

fn worker_with_mode(bytes: &[u8], mode: &str) -> std::process::Child {
    worker_command(bytes, mode).spawn().unwrap()
}

/// T2129: the scope is the daemon's saved setting, passed as an argument.
/// The retired environment variable must not select or disable the worker.
fn worker_ignoring_environment(bytes: &[u8]) -> std::process::Child {
    worker_command(bytes, "continuous")
        .env("BLENT_X11_CURSOR", "native")
        .spawn()
        .unwrap()
}

fn worker_command(bytes: &[u8], mode: &str) -> Command {
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut command = Command::new(env!("CARGO_BIN_EXE_blent"));
    command
        .args(["--blent-display-cursor", mode, &hex])
        .stdin(Stdio::piped());
    command
}

fn check_crash(c: &x11rb::rust_connection::RustConnection, root: u32, name: u32, bytes: &[u8]) {
    let mut crashed = worker_for(bytes);
    wait_for(|| position(c, root, name).is_some());
    crashed.kill().unwrap();
    crashed.wait().unwrap();
    wait_for(|| overlay(c, root, name).is_none());
}

#[test]
fn t2123_display_cursor_continuous_has_one_owner_and_recovers() {
    if !private_server("t2123_display_cursor_continuous_has_one_owner_and_recovers") {
        return;
    }
    let (c, screen) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[screen].root;
    let (edid, output, marker) = setup(&c, root);
    let mut bytes = [0; 128];
    bytes[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
    bytes[127] = 6;
    set_property(&c, output, edid, &bytes);
    let selection = c
        .intern_atom(false, b"_BLENT_CONTINUOUS_CURSOR_S0")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let observed = CursorOwnership {
        c: &c,
        root,
        marker,
        selection,
    };
    let mut surface = worker_with_mode(&bytes, "surface");
    wait_for(|| position(&c, root, marker).is_some());
    let surface_window = overlay(&c, root, marker).unwrap();
    let mut successor = check_failover(&observed, &bytes);
    let winner = observed.owner();
    set_property(&c, output, edid, &[0; 128]);
    observed.expect(0, &[]);
    set_property(&c, output, edid, &bytes);
    observed.expect(winner, &[winner]);
    check_compositor_loss(&observed, winner);
    drop(successor.stdin.take());
    assert!(successor.wait().unwrap().success());
    observed.expect(0, &[surface_window]);
    drop(surface.stdin.take());
    assert!(surface.wait().unwrap().success());
    wait_for(|| cursor_windows(&c, root, marker).is_empty());
}

struct CursorOwnership<'a> {
    c: &'a x11rb::rust_connection::RustConnection,
    root: u32,
    marker: u32,
    selection: u32,
}

impl CursorOwnership<'_> {
    fn owner(&self) -> u32 {
        self.c
            .get_selection_owner(self.selection)
            .unwrap()
            .reply()
            .unwrap()
            .owner
    }

    fn expect(&self, owner: u32, visible: &[u32]) {
        wait_for(|| {
            let mapped: Vec<_> = cursor_windows(self.c, self.root, self.marker)
                .into_iter()
                .filter(|&w| viewable(self.c, w))
                .collect();
            mapped == visible && self.owner() == owner
        });
    }
}

fn check_failover(observed: &CursorOwnership<'_>, bytes: &[u8]) -> std::process::Child {
    let mut first = worker_with_mode(bytes, "continuous");
    wait_for(|| observed.owner() != 0);
    let original = observed.owner();
    observed.expect(original, &[original]);
    // T2129: the standby that inherits the desktop ignores the old variable.
    let second = worker_ignoring_environment(bytes);
    wait_for(|| cursor_windows(observed.c, observed.root, observed.marker).len() == 3);
    observed.expect(original, &[original]);
    first.kill().unwrap();
    first.wait().unwrap();
    wait_for(|| observed.owner() != 0 && observed.owner() != original);
    let successor = observed.owner();
    observed.expect(successor, &[successor]);
    second
}

fn check_compositor_loss(observed: &CursorOwnership<'_>, winner: u32) {
    let c = observed.c;
    let cm = c
        .intern_atom(true, b"_NET_WM_CM_S0")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    c.set_selection_owner(0u32, cm, CURRENT_TIME)
        .unwrap()
        .check()
        .unwrap();
    observed.expect(0, &[]);
    c.set_selection_owner(observed.root, cm, CURRENT_TIME)
        .unwrap()
        .check()
        .unwrap();
    observed.expect(winner, &[winner]);
}

fn viewable(c: &x11rb::rust_connection::RustConnection, window: u32) -> bool {
    c.get_window_attributes(window)
        .unwrap()
        .reply()
        .is_ok_and(|r| r.map_state == MapState::VIEWABLE)
}
