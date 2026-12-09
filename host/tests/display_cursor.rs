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
    if std::env::var_os("BLENT_CURSOR_FIXTURE").is_none() {
        let status = Command::new("xvfb-run")
            .args(["-a", "-s", "-screen 0 320x240x24 -nolisten tcp"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "t2124_display_cursor", "--nocapture"])
            .env("BLENT_CURSOR_FIXTURE", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    native_case();
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "T2124 cursor presentation transition missing"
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
    c.query_tree(root)
        .unwrap()
        .reply()
        .unwrap()
        .children
        .into_iter()
        .find(|&id| {
            c.get_property(false, id, name, AtomEnum::CARDINAL, 0, 1)
                .unwrap()
                .reply()
                .ok()
                .is_some_and(|p| p.value32().and_then(|mut v| v.next()) == Some(1))
        })
}

fn position(
    c: &x11rb::rust_connection::RustConnection,
    root: u32,
    name: u32,
) -> Option<GetGeometryReply> {
    overlay(c, root, name).and_then(|id| {
        let mapped =
            c.get_window_attributes(id).unwrap().reply().ok()?.map_state == MapState::VIEWABLE;
        mapped.then(|| c.get_geometry(id).unwrap().reply().unwrap())
    })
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
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Command::new(env!("CARGO_BIN_EXE_blent"))
        .args(["--blent-display-cursor", &hex])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap()
}

fn check_crash(c: &x11rb::rust_connection::RustConnection, root: u32, name: u32, bytes: &[u8]) {
    let mut crashed = worker_for(bytes);
    wait_for(|| position(c, root, name).is_some());
    crashed.kill().unwrap();
    crashed.wait().unwrap();
    wait_for(|| overlay(c, root, name).is_none());
}
