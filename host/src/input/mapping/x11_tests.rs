//! T577: Xorg provider names are not DRM connector identities.
use super::x11::{x11_active_outputs, x11_target_output, Target};
use super::xinput::{
    incomplete_mapping_report, map_x11_devices, map_x11_list, report_missing_x11_target,
    x11_list_entry, x11_unsupported_inventory, Observed,
};
use super::*;
use crate::vdisplay::EvdiConnector;

pub(crate) fn edid(width: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; 128];
    bytes[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
    bytes[12..16].copy_from_slice(&width.to_le_bytes());
    bytes[127] = 0u8.wrapping_sub(
        bytes[..127]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte)),
    );
    bytes
}

pub(crate) fn output(name: &str, primary: bool, bytes: &[u8]) -> String {
    let mut text = format!(
        "{name} connected {}1280x800+0+0\n\tEDID:\n",
        if primary { "primary " } else { "" }
    );
    for row in bytes.chunks(16) {
        text.push_str("\t\t");
        for byte in row {
            text.push_str(&format!("{byte:02x}"));
        }
        text.push('\n');
    }
    text
}

fn connector(card: u32, name: &str, width: u32) -> EvdiConnector {
    EvdiConnector {
        card,
        name: name.into(),
        connected: true,
        edid: edid(width),
    }
}

#[test]
fn t2593_randr_property_rows_do_not_allocate_field_lists() {
    let identity = edid(1280);
    let connectors = [connector(1, "DVI-I-1", 1280)];
    let fixture = |rows| {
        "Screen 0: minimum 8 x 8, current 1280 x 800
"
        .to_owned()
            + "DP-8 disconnected primary 1280x800+0+0
" + "DP-3 connected (normal left inverted right x axis y axis)
" + &output("DVI-I-2-1", false, &identity)
            + &"	link-status: Good
"
            .repeat(rows)
            + "DP-2 connected 1280x800-1280+0
END unknown
" + &output("HDMI-A-1", true, &edid(1920))
    };
    let small = fixture(1);
    let large = fixture(4096);
    let (a, low) = crate::allocation_probe::measure(|| x11_active_outputs(&small));
    let (b, high) = crate::allocation_probe::measure(|| x11_active_outputs(&large));
    for active in [&a, &b] {
        let names: Vec<_> = active.iter().map(|output| output.name).collect();
        assert_eq!(names, ["DVI-I-2-1", "DP-2", "HDMI-A-1"]);
        assert_eq!(
            x11_target_output(false, active, &connectors, None),
            Some("DVI-I-2-1")
        );
        assert_eq!(
            x11_target_output(true, active, &connectors, None),
            Some("HDMI-A-1")
        );
    }
    assert_eq!(
        high.allocations, low.allocations,
        "property rows allocated fields"
    );
    assert_eq!(high.reallocations, low.reallocations);
    assert_eq!(high.requested_bytes, low.requested_bytes);
    println!(
        "T2593 property rows 1/4096: {} allocations, {} reallocations, {} requested bytes each",
        high.allocations, high.reallocations, high.requested_bytes
    );
}

#[test]
fn t2595_unique_target_selection_is_allocation_free_and_rejects_all_owners_before_card_filter() {
    let identity = edid(1280);
    let primary = output("DVI-I-2-1", true, &identity);
    let duplicate = primary.clone() + &output("DVI-I-3-1", false, &identity);
    let active = x11_active_outputs(&primary);
    let multiple = x11_active_outputs(&duplicate);
    let owners = [connector(1, "DVI-I-1", 1280), connector(2, "DVI-I-2", 1280)];
    let (selected, costs) = crate::allocation_probe::measure(|| {
        x11_target_output(false, &active, &owners[..1], Some(1))
    });
    assert_eq!(selected, Some("DVI-I-2-1"));
    assert_eq!(costs.allocations, 0);
    assert_eq!(costs.reallocations, 0);
    let (owner_rejection, costs) =
        crate::allocation_probe::measure(|| x11_target_output(false, &active, &owners, Some(1)));
    assert_eq!(owner_rejection, None);
    assert_eq!(costs.allocations, 0);
    let (target_rejection, costs) = crate::allocation_probe::measure(|| {
        x11_target_output(false, &multiple, &owners[..1], Some(1))
    });
    assert_eq!(target_rejection, None);
    assert_eq!(costs.allocations, 0);
}

#[test]
fn t577_provider_renaming_cannot_assign_another_tablets_output() {
    let connectors = [connector(1, "DVI-I-1", 1280), connector(2, "DVI-I-2", 1200)];
    let text = output("DVI-I-2-1", false, &connectors[0].edid)
        + &output("DVI-I-3-2", false, &connectors[1].edid);
    let active = x11_active_outputs(&text);
    assert_eq!(
        x11_target_output(false, &active, &connectors, Some(1)),
        Some("DVI-I-2-1")
    );
    assert_eq!(
        x11_target_output(false, &active, &connectors, Some(2)),
        Some("DVI-I-3-2")
    );
}

#[test]
fn t577_missing_invalid_and_ambiguous_identity_never_falls_back_to_names() {
    let connectors = [connector(1, "DVI-I-1", 1280)];
    for text in [
        "DVI-I-1 connected 1280x800+0+0\n".to_owned(),
        output("DVI-I-1", false, &[0; 128]),
        output("DVI-I-1", false, &edid(1200)),
        "DVI-I-1 disconnected\n".into(),
        "DVI-I-1 connected\n".into(),
    ] {
        assert!(
            x11_target_output(false, &x11_active_outputs(&text), &connectors, Some(1)).is_none()
        );
    }
    let text = output("DVI-I-2-1", false, &edid(1280));
    let active = x11_active_outputs(&text);
    assert!(x11_target_output(false, &active, &connectors, Some(2)).is_none());
    assert_eq!(
        x11_target_output(false, &active, &connectors, None),
        Some("DVI-I-2-1")
    );
    let same = [connector(1, "DVI-I-1", 1280), connector(2, "DVI-I-2", 1280)];
    assert!(x11_target_output(false, &active, &same, Some(1)).is_none());
    let duplicates = text.clone() + &output("DVI-I-3-2", false, &edid(1280));
    assert!(x11_target_output(
        false,
        &x11_active_outputs(&duplicates),
        &connectors,
        Some(1)
    )
    .is_none());
    let mut disconnected = connectors;
    disconnected[0].connected = false;
    assert!(x11_target_output(false, &active, &disconnected, Some(1)).is_none());
}

#[test]
fn t577_physical_mode_excludes_renamed_virtual_outputs_and_unknown_owners() {
    let mut connectors = [connector(1, "DVI-I-1", 1280)];
    let text = output("DVI-I-2-1", true, &edid(1280))
        + &output("HDMI-A-1", false, &edid(1920))
        + &output("eDP-1", true, &edid(1600));
    let active = x11_active_outputs(&text);
    assert_eq!(
        x11_target_output(true, &active, &connectors, None),
        Some("eDP-1")
    );
    connectors[0].edid.clear();
    assert!(x11_target_output(true, &active, &connectors, None).is_none());
    assert!(x11_target_output(true, &[], &[], None).is_none());
}

#[test]
fn t577_edid_parser_rejects_bounded_invalid_lengths_and_checksums() {
    let connectors = [connector(1, "DVI-I-1", 1280)];
    for length in 0..=640 {
        let bytes = vec![0xff; length];
        let text = output("DVI-I-2-1", false, &bytes);
        assert!(
            x11_target_output(false, &x11_active_outputs(&text), &connectors, Some(1)).is_none()
        );
    }
    for offset in 0..128 {
        let mut bytes = edid(1280);
        bytes[offset] ^= 1;
        let text = output("DVI-I-2-1", false, &bytes);
        assert!(
            x11_target_output(false, &x11_active_outputs(&text), &connectors, Some(1)).is_none()
        );
    }
    for marker in [
        "EDID:\n\t\tzzzz",
        "EDID:\n\t\t🦀",
        "OTHER:\n\t\t00000000000000000000000000000000",
    ] {
        let text = format!("DVI-I-2-1 connected 1280x800+0+0\n\t{marker}\n");
        assert!(
            x11_target_output(false, &x11_active_outputs(&text), &connectors, Some(1)).is_none()
        );
    }
}

#[test]
fn t2594_randr_decodes_bounded_edid_without_a_text_staging_allocation() {
    for identity in [edid(1280), extended_edid(255)] {
        let text = output("DVI-I-2-1", false, &identity);
        let (active, costs) = crate::allocation_probe::measure(|| x11_active_outputs(&text));
        let owners = [EvdiConnector {
            card: 1,
            name: "DVI-I-1".into(),
            connected: true,
            edid: identity,
        }];
        assert_eq!(
            x11_target_output(false, &active, &owners, None),
            Some("DVI-I-2-1")
        );
        assert_eq!(
            costs.allocations, 2,
            "one output vector and one decoded EDID"
        );
        assert_eq!(costs.reallocations, 0);
        println!(
            "T2594 {} EDID bytes: {} requested bytes",
            owners[0].edid.len(),
            costs.requested_bytes
        );
    }
    let bytes = extended_edid(255);
    let oversize = output("DVI-I-2-1", false, &bytes) + "\t\t00000000000000000000000000000000\n";
    let owners = [EvdiConnector {
        card: 1,
        name: "DVI-I-1".into(),
        connected: true,
        edid: bytes,
    }];
    assert!(x11_target_output(false, &x11_active_outputs(&oversize), &owners, None).is_none());
}

fn extended_edid(blocks: u8) -> Vec<u8> {
    let mut bytes = edid(1280);
    bytes[126] = blocks;
    bytes[127] = bytes[127].wrapping_sub(blocks);
    bytes.resize(128 * (usize::from(blocks) + 1), 0);
    bytes
}

#[test]
fn t1947_randr_matches_extended_connector_identity_without_truncation() {
    let mut connector = connector(1, "DVI-I-1", 1280);
    for extensions in [3, 4, u8::MAX] {
        connector.edid = extended_edid(extensions);
        let text = output("DVI-I-2-1", false, &connector.edid);
        let owner = std::slice::from_ref(&connector);
        assert_eq!(
            x11_target_output(false, &x11_active_outputs(&text), owner, Some(1)),
            Some("DVI-I-2-1")
        );
        let mut corrupted = connector.edid.clone();
        corrupted[129] ^= 1;
        let invalid = [
            output("DVI-I-2-1", false, &corrupted),
            text.clone() + "\t\t00000000000000000000000000000000\n",
        ];
        for property in invalid {
            assert!(
                x11_target_output(false, &x11_active_outputs(&property), owner, Some(1)).is_none()
            );
        }
        let ambiguous = text + &output("DVI-I-2-2", false, &connector.edid);
        assert!(
            x11_target_output(false, &x11_active_outputs(&ambiguous), owner, Some(1)).is_none()
        );
    }
}

fn tool(root: &std::path::Path, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join(name);
    std::fs::write(
        &path,
        format!("#!/usr/bin/python3\nimport pathlib, sys\nroot=pathlib.Path({root:?})\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path.to_str().unwrap().into()
}

fn input_tool(root: &std::path::Path, delay: usize) -> String {
    tool(
        root,
        "xinput",
        &format!(
            r#"
if sys.argv[1] == 'list':
 p=root/'lists'; n=int(p.read_text())+1 if p.exists() else 1; p.write_text(str(n))
 if n >= {delay}:
  print('Blent Touch id=10 [slave pointer]')
  print('Blent Touch 2 id=20 [slave pointer]')
elif sys.argv[1] != 'list-props':
 with (root/'mapped').open('a') as f: f.write(' '.join(sys.argv[1:])+'\n')
"#
        ),
    )
}

#[tokio::test]
async fn t730_missing_kwin_does_not_override_x11_mapping_results() {
    const NAME: &str =
        "input::mapping::x11_tests::t730_missing_kwin_does_not_override_x11_mapping_results";
    if crate::test_logging::isolated(NAME) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    std::env::set_var("PATH", root.path());
    assert!(crate::kwin::backend().await.is_none());
    let owned = connector(1, "DVI-I-1", 1280);
    std::fs::write(
        root.path().join("outputs"),
        output("DVI-I-2-1", false, &owned.edid),
    )
    .unwrap();
    let randr = tool(root.path(), "xrandr", "print((root/'outputs').read_text())");
    map_devices_using(
        &crate::native_commands::AcknowledgedCommands.x11(&input_tool(root.path(), 1)),
        false,
        &DeviceIdentity::for_instance(0).unwrap(),
        Some(1),
        1,
        blent_config::desktop::Desktop::X11,
        &input_tool(root.path(), 1),
        &randr,
        Some(&[owned]),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(root.path().join("mapped")).unwrap(),
        "map-to-output Blent Touch DVI-I-2-1\n"
    );
    let log = crate::test_logging::text();
    assert!(log.contains("Mapped 'Blent Touch'"), "{log}");
    assert!(
        !log.contains("will address the whole desktop"),
        "T730: {log}"
    );
    assert!(
        log.contains("KWin input mapping and keyboard suppression are unavailable"),
        "{log}"
    );
}

#[tokio::test]
async fn t730_unavailable_x11_mapper_reports_its_own_failure() {
    const NAME: &str =
        "input::mapping::x11_tests::t730_unavailable_x11_mapper_reports_its_own_failure";
    if crate::test_logging::isolated(NAME) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    std::env::set_var("PATH", root.path());
    assert!(crate::kwin::backend().await.is_none());
    map_devices_using(
        &crate::native_commands::AcknowledgedCommands.x11("xinput"),
        false,
        &DeviceIdentity::for_instance(0).unwrap(),
        Some(1),
        1,
        blent_config::desktop::Desktop::X11,
        "xinput",
        "xrandr",
        Some(&[]),
    )
    .await;
    let log = crate::test_logging::text();
    assert!(log.contains("xrandr"), "T730: {log}");
    assert!(!log.contains("Mapped '"), "{log}");
    assert!(
        !log.contains("will address the whole desktop"),
        "T730: {log}"
    );
}

#[tokio::test]
async fn t622_late_input_does_not_force_stable_output_probes() {
    let root = tempfile::tempdir().unwrap();
    let owned = connector(1, "DVI-I-1", 1280);
    std::fs::write(
        root.path().join("outputs"),
        output("DVI-I-2-1", false, &owned.edid),
    )
    .unwrap();
    let randr = tool(
        root.path(),
        "xrandr",
        r#"
with (root/'queries').open('a') as f: f.write(' '.join(sys.argv[1:])+'\n')
print((root/'outputs').read_text())
"#,
    );
    map_x11_devices(
        &crate::native_commands::AcknowledgedCommands.x11(&input_tool(root.path(), 3)),
        false,
        &DeviceIdentity::for_instance(0).unwrap(),
        Some(1),
        1,
        &input_tool(root.path(), 3),
        &randr,
        Some(&[owned]),
    )
    .await;
    let queries = std::fs::read_to_string(root.path().join("queries")).unwrap();
    assert_eq!(
        queries.lines().collect::<Vec<_>>(),
        vec!["--current --prop"; 3],
        "T622 waiting for input must not re-probe stable connectors"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("mapped")).unwrap(),
        "map-to-output Blent Touch DVI-I-2-1\n"
    );
}

#[tokio::test]
async fn t622_stale_topology_refreshes_until_owned_edid_appears() {
    let root = tempfile::tempdir().unwrap();
    let owned = connector(1, "DVI-I-1", 1280);
    std::fs::write(
        root.path().join("wanted"),
        output("DVI-I-2-1", false, &owned.edid),
    )
    .unwrap();
    std::fs::write(
        root.path().join("foreign"),
        output("DVI-I-3-1", false, &edid(1920)),
    )
    .unwrap();
    let randr = tool(
        root.path(),
        "xrandr",
        r#"
with (root/'queries').open('a') as f: f.write(' '.join(sys.argv[1:])+'\n')
p=root/'refreshes'; n=int(p.read_text()) if p.exists() else 0
if '--current' not in sys.argv:
 n+=1; p.write_text(str(n))
print((root/('wanted' if n >= 2 else 'foreign')).read_text())
"#,
    );
    map_x11_devices(
        &crate::native_commands::AcknowledgedCommands.x11(&input_tool(root.path(), 1)),
        false,
        &DeviceIdentity::for_instance(0).unwrap(),
        Some(1),
        1,
        &input_tool(root.path(), 1),
        &randr,
        Some(&[owned]),
    )
    .await;
    let queries = std::fs::read_to_string(root.path().join("queries")).unwrap();
    assert_eq!(queries.lines().filter(|q| *q == "--prop").count(), 2);
    assert_eq!(
        queries.lines().filter(|q| *q == "--current --prop").count(),
        5,
        "T622 retry cached resources between explicit stale-topology refreshes"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("mapped")).unwrap(),
        "map-to-output Blent Touch DVI-I-2-1\n"
    );
}

#[tokio::test]
async fn t625_late_pen_does_not_remap_verified_touch_and_pointer() {
    let root = tempfile::tempdir().unwrap();
    let owned = connector(1, "DVI-I-1", 1280);
    std::fs::write(
        root.path().join("outputs"),
        output("DVI-I-2-1", false, &owned.edid),
    )
    .unwrap();
    let randr = tool(root.path(), "xrandr", "print((root/'outputs').read_text())");
    let input = tool(
        root.path(),
        "xinput",
        r#"
if sys.argv[1] == 'list':
 p=root/'lists'; n=int(p.read_text())+1 if p.exists() else 1; p.write_text(str(n))
 print('Blent Touch id=10 [slave pointer]')
 print('Blent Pointer id=11 [slave pointer]')
 print('Blent Pen id=12 [slave pointer]')
 print('Blent Touch 2 id=20 [slave pointer]')
elif sys.argv[1] == 'list-props':
 print('Device Node (123): "/dev/input/event'+sys.argv[2]+'"')
 print('Coordinate Transformation Matrix (124): 1, 0, 0, 0, 1, 0, 0, 0, 1')
else:
 with (root/'mapped').open('a') as f: f.write(' '.join(sys.argv[1:])+'\n')
 if sys.argv[2]=='Blent Pen' and int((root/'lists').read_text()) < 3: sys.exit(1)
"#,
    );
    map_x11_devices(
        &crate::native_commands::AcknowledgedCommands.x11(&input),
        false,
        &DeviceIdentity::for_instance(0).unwrap(),
        Some(1),
        3,
        &input,
        &randr,
        Some(&[owned]),
    )
    .await;
    let mapped = std::fs::read_to_string(root.path().join("mapped")).unwrap();
    assert_eq!(
        mapped.matches("map-to-output Blent Touch ").count(),
        1,
        "T625: stable touch was remapped while waiting for pen"
    );
    assert_eq!(mapped.matches("map-to-output Blent Pointer ").count(), 1);
    assert_eq!(mapped.matches("map-to-output Blent Pen ").count(), 3);
    assert!(!mapped.contains("map-to-output Blent Touch 2 "));
}

#[tokio::test]
async fn t2485_mixed_inventory_retries_failed_pointer_before_settling() {
    let root = tempfile::tempdir().unwrap();
    let owned = connector(1, "DVI-I-1", 1280);
    std::fs::write(
        root.path().join("outputs"),
        output("tablet", false, &owned.edid),
    )
    .unwrap();
    let randr = tool(root.path(), "xrandr", "print((root/'outputs').read_text())");
    let input = tool(
        root.path(),
        "xinput",
        r#"
if sys.argv[1] == 'list':
 with (root/'lists').open('a') as f: f.write('listed\n')
 print('Blent Pen id=21 [slave keyboard (3)]')
 print('Blent Pointer id=22 [slave pointer (2)]')
elif sys.argv[1] == 'map-to-output':
 with (root/'mapped').open('a') as f: f.write(sys.argv[2]+'\n')
 if (root/'lists').read_text() == 'listed\n': sys.exit(1)
"#,
    );
    map_x11_devices(
        &crate::native_commands::AcknowledgedCommands.x11(&input),
        false,
        &DeviceIdentity::for_instance(0).unwrap(),
        Some(1),
        2,
        &input,
        &randr,
        Some(&[owned]),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(root.path().join("mapped")).unwrap(),
        "Blent Pointer\nBlent Pointer\n",
        "T2485 retry only the supported pointer"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("lists")).unwrap(),
        "listed\nlisted\n"
    );
}

#[test]
fn t1464_keyboard_and_unknown_classes_cannot_admit_pointer_mapping() {
    let ident = DeviceIdentity::for_instance(0).unwrap();
    for class in [
        "slave keyboard (3)",
        "master pointer (3)",
        "floating slave",
        "bogus",
        "",
    ] {
        let line = format!("    ↳ {} id=21 [{class}]", ident.pen);
        assert!(
            x11_list_entry(&line, &ident).is_none(),
            "T1464 unsupported mapping admitted: {class}"
        );
    }
    let line = format!("    ↳ {} id=20 [slave  pointer  (2)]", ident.touch);
    assert_eq!(
        x11_list_entry(&line, &ident),
        Some(("20", ident.touch.as_str(), ident.touch.as_str()))
    );
}

#[tokio::test]
async fn t1464_keyboard_rejection_does_not_quarantine_input_retirement() {
    let root = tempfile::tempdir().unwrap();
    let program = tool(
        root.path(),
        "xinput",
        r#"
if sys.argv[1] == 'map-to-output':
 with (root/'mapped').open('a') as f: f.write(sys.argv[2]+'\n')
 if sys.argv[2] == 'Blent Pen':
  print('unable to find device Blent Pen',file=sys.stderr); sys.exit(1)
"#,
    );
    let commands = crate::native_commands::ObservedCommands::default();
    let devices="Blent Touch id=20 [slave pointer (2)]\nBlent Pointer id=22 [slave pointer (2)]\nBlent Pen id=21 [slave keyboard (3)]";
    let mut cache = x11_cache::Mappings::default();
    let ident = DeviceIdentity::for_instance(0).unwrap();
    let output = Target {
        name: "screen".into(),
        topology: "same".into(),
    };
    let scripted = crate::native_commands::ScriptedX11 {
        commands: &commands,
        program: &program,
    };
    assert_eq!(
        map_x11_list(&scripted, devices, &ident, &program, &output, &mut cache).await,
        Some(2)
    );
    let invoked = std::fs::read_to_string(root.path().join("mapped")).unwrap();
    assert_eq!(
        invoked, "Blent Touch\nBlent Pointer\n",
        "T1464 keyboard call creates permanent unknown mutation debt"
    );
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !commands.complete() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("T1464 original command ownership did not retire");
}

#[test]
fn t1464_incomplete_inventory_keeps_discovery_pending() {
    let ident = DeviceIdentity::for_instance(0).unwrap();
    let keyboard = "Blent Pen id=21 [slave keyboard (3)]";
    assert!(!x11_unsupported_inventory(keyboard, &ident, 3));
    assert!(x11_unsupported_inventory(keyboard, &ident, 1));
    for line in [
        "foreign id=20 [slave pointer]",
        "Blent Touch id=20 [slave pointer]",
        "Blent Pen id=bogus [slave keyboard]",
    ] {
        assert!(!x11_unsupported_inventory(line, &ident, 1));
    }
    for line in [
        "Blent Touch id=20",
        "Blent Touch id=20 [slave pointer",
        "Blent Touch id=overflow [slave pointer]",
    ] {
        assert!(x11_list_entry(line, &ident).is_none());
    }
}

#[tokio::test]
async fn t1464_unsupported_class_ends_discovery_without_mapping_success() {
    let root = tempfile::tempdir().unwrap();
    let owned = connector(1, "DVI-I-1", 1280);
    std::fs::write(
        root.path().join("outputs"),
        output("DVI-I-2-1", false, &owned.edid),
    )
    .unwrap();
    let randr = tool(root.path(), "xrandr", "print((root/'outputs').read_text())");
    let input = tool(
        root.path(),
        "xinput",
        r#"
if sys.argv[1] == 'list':
 with (root/'lists').open('a') as f: f.write('listed\n')
 print('Blent Pen id=21 [slave keyboard (3)]')
else:
 raise Exception('T1464 keyboard must never admit a pointer command')
"#,
    );
    map_x11_devices(
        &crate::native_commands::ObservedCommands::default(),
        false,
        &DeviceIdentity::for_instance(0).unwrap(),
        Some(1),
        1,
        &input,
        &randr,
        Some(&[owned]),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(root.path().join("lists")).unwrap(),
        "listed\n"
    );
}

#[test]
fn t1496_equal_geometry_with_distinct_serials_maps_to_its_own_connector() {
    // Both output declarations have 1280x800 geometry. Only EDID serial differs.
    let connectors = [connector(4, "DVI-I-1", 1), connector(5, "DVI-I-2", 2)];
    let text = output("DVI-I-2-1", false, &connectors[0].edid)
        + &output("DVI-I-3-2", false, &connectors[1].edid);
    let active = x11_active_outputs(&text);
    assert_eq!(
        x11_target_output(false, &active, &connectors, Some(4)),
        Some("DVI-I-2-1")
    );
    assert_eq!(
        x11_target_output(false, &active, &connectors, Some(5)),
        Some("DVI-I-3-2")
    );
}

#[tokio::test]
async fn t2133_pending_evdi_connector_reports_wait_before_input_discovery() {
    const NAME: &str =
        "input::mapping::x11_tests::t2133_pending_evdi_connector_reports_wait_before_input_discovery";
    if crate::test_logging::isolated(NAME) {
        return;
    }
    map_x11_devices(
        &crate::native_commands::SystemCommands,
        false,
        &DeviceIdentity::for_instance(0).unwrap(),
        Some(1),
        1,
        "/unavailable/xinput",
        "/bin/true",
        Some(&[]),
    )
    .await;
    let log = crate::test_logging::text();
    assert!(log.contains("waiting for the EVDI connector"), "{log}");
    assert!(!log.contains("xinput"), "{log}");
}

#[test]
fn t2133_connected_target_and_pen_mode_keep_output_diagnostics() {
    const NAME: &str =
        "input::mapping::x11_tests::t2133_connected_target_and_pen_mode_keep_output_diagnostics";
    if crate::test_logging::isolated(NAME) {
        return;
    }
    let devices = [connector(1, "DVI-I-1", 1280)];
    report_missing_x11_target(false, Some(2), &devices);
    report_missing_x11_target(false, Some(1), &devices);
    report_missing_x11_target(true, None, &[]);
    let log = crate::test_logging::text();
    assert_eq!(log.matches("waiting for the EVDI connector").count(), 1);
    assert_eq!(log.matches("check xrandr providers").count(), 2);
}

/// T2845: Cinnamon Xorg inventory observed 2026-12-21, with libinput pen suffixes.
const T2845_INVENTORY: &str = "\
⎜   ↳ Blent Touch id=20\t[slave  pointer  (2)]
⎜   ↳ Blent Pen stylus id=21\t[slave  pointer  (2)]
⎜   ↳ Blent Pen eraser id=22\t[slave  pointer  (2)]
⎜   ↳ Blent Pointer id=23\t[slave  pointer  (2)]
⎜   ↳ Blent Touch 2 id=30\t[slave  pointer  (2)]
⎜   ↳ Blent Pen 2 stylus id=31\t[slave  pointer  (2)]
";

#[test]
fn t2845_incomplete_mapping_names_mapped_unresolved_and_unrecognised_devices() {
    let ident = DeviceIdentity::for_instance(0).unwrap();
    let observed = Observed {
        inventory: T2845_INVENTORY.into(),
        mapping_failed: false,
    };
    let report = incomplete_mapping_report(Some(&observed), &ident);
    assert!(
        report.contains("Mapped: Blent Pointer, Blent Touch."),
        "{report}"
    );
    assert!(report.contains("Not mapped: Blent Pen."), "{report}");
    assert!(
        report.contains(
            "Unrecognised owned XInput devices: \"Blent Pen eraser\", \"Blent Pen stylus\"."
        ),
        "{report}"
    );
    assert!(
        !report.contains("Touch 2") && !report.contains("Pen 2"),
        "{report}"
    );
    assert!(!report.contains("command failed"), "{report}");
    let failed = Observed {
        inventory: T2845_INVENTORY.into(),
        mapping_failed: true,
    };
    let report = incomplete_mapping_report(Some(&failed), &ident);
    assert!(report.contains("Mapped: none."), "{report}");
    assert!(
        report.contains("an xinput mapping command failed"),
        "{report}"
    );
    let report = incomplete_mapping_report(None, &ident);
    assert!(report.contains("no XInput inventory"), "{report}");
    let empty = Observed {
        inventory: "⎜   ↳ Virtual core XTEST pointer id=4\t[slave  pointer  (2)]\n".into(),
        mapping_failed: false,
    };
    let report = incomplete_mapping_report(Some(&empty), &ident);
    assert!(
        report.contains("Not mapped: Blent Touch, Blent Pen, Blent Pointer."),
        "{report}"
    );
    assert!(!report.contains("Unrecognised"), "{report}");
}
