//! Linux-only raw-video buffer controls; privileged host policy stays explicit.
use crate::Status;
use blent_config::model::PIPE_CAPACITIES_MIB;
use eframe::egui;

const TEMPORARY: &str = "sudo sysctl -w fs.pipe-max-size=8388608";
const PERSISTENT: &str = r#"sudo sh -ec '
file=/etc/sysctl.d/90-blent-pipe.conf
tmp=$(mktemp "$file.XXXXXX")
trap "rm -f -- $tmp" EXIT
printf "%s\n" "fs.pipe-max-size = 8388608" > "$tmp"
chmod 0644 "$tmp"
ln -T -- "$tmp" "$file"
echo "Created $file"
sysctl -p "$file"
'"#;

pub(super) fn show(ui: &mut egui::Ui, requested: &mut u32, status: &Status) {
    let label = ui.label("Capture pipe buffer").id;
    ui.vertical(|ui| {
        crate::accessibility::choice(ui, label, "pipe-capacity", &format!("{requested} MiB"), |ui| {
                for mib in PIPE_CAPACITIES_MIB {
                    ui.selectable_value(requested, mib, format!("{mib} MiB"));
                }
            });
        ui.label(egui::RichText::new("1 MiB is the default. Larger buffers may reduce transfer work but can queue older video. Applies to each tablet without restarting the display.").weak().size(11.0));
        show_effective(ui, status);
        show_limit_help(ui, status.pipe_ceiling);
    });
    ui.end_row();
}

fn show_effective(ui: &mut egui::Ui, status: &Status) {
    if status.pipe_capacities.is_empty() {
        ui.label("Effective capacity: available while capturing");
    }
    for (instance, bytes) in &status.pipe_capacities {
        let value = bytes
            .map(size_label)
            .unwrap_or_else(|| "waiting for capture".into());
        ui.label(format!(
            "Tablet {} effective capacity: {value}",
            instance + 1
        ));
    }
    ui.label(egui::RichText::new("A smaller effective value means the request is pending or limited by Linux. A full pipe may postpone shrinking.").weak().size(11.0));
}

pub(super) fn effective_label(status: &Status, slot: u32) -> String {
    status
        .pipe_capacities
        .iter()
        .find(|(instance, _)| *instance == slot)
        .and_then(|(_, bytes)| *bytes)
        .map_or_else(|| "Awaiting measurement".into(), size_label)
}

fn size_label(bytes: u32) -> String {
    if bytes.is_multiple_of(1048576) {
        format!("{} MiB", bytes / 1048576)
    } else {
        format!("{} KiB", bytes / 1024)
    }
}

fn command(ui: &mut egui::Ui, text: &str) {
    ui.monospace(text);
    if ui.button("Copy command").clicked() {
        ui.ctx().copy_text(text.into());
    }
}

fn show_limit_help(ui: &mut egui::Ui, ceiling: Option<u32>) {
    ui.collapsing("Linux pipe limits", |ui| {
        let value = ceiling.map(size_label).unwrap_or_else(|| "unknown".into());
        ui.label(format!("Current per-pipe ceiling: {value}. These commands affect all unprivileged applications, not just Blent. Record the old value first; only raise it if below 8 MiB."));
        ui.monospace("cat /proc/sys/fs/pipe-max-size");
        ui.label("Choose a buffer size and Save. No display restart is needed. Per-user pipe-memory limits can still refuse an increase. Check effective capacity.");
        ui.label("Until reboot (run in a terminal):");
        command(ui, TEMPORARY);
        ui.label("Persist on systems that load /etc/sysctl.d. If the file exists, this stops without applying changes. Inspect the existing policy.");
        command(ui, PERSISTENT);
        ui.label("To undo, remove /etc/sysctl.d/90-blent-pipe.conf only if you saw the Created message and the file is unchanged. If you changed the ceiling, restore it with sudo sysctl -w fs.pipe-max-size=OLD_VALUE. Existing pipes are not automatically shrunk.");
    });
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::PERSISTENT;
    use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

    fn run_in(root: &Path) -> bool {
        let command = PERSISTENT.replace("/etc/sysctl.d/", "./");
        assert!(!command.contains("/etc/"));
        Command::new("/bin/sh")
            .args(["-c", &command])
            .current_dir(root)
            .env_clear()
            .env("PATH", root)
            .output()
            .unwrap()
            .status
            .success()
    }

    fn fixture() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        for tool in ["sh", "tee", "mktemp", "ln", "chmod", "rm"] {
            symlink(format!("/usr/bin/{tool}"), root.path().join(tool)).unwrap();
        }
        for (name, script) in [
            ("sudo", "#!/bin/sh\nexec \"$@\"\n"),
            (
                "sysctl",
                "#!/bin/sh\n[ \"$1\" = -p ] && [ -f \"$2\" ] && printf '%s' \"$2\" >> applied\n",
            ),
        ] {
            let path = root.path().join(name);
            fs::write(&path, script).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        root
    }

    #[test]
    fn t2468_preserve_existing_configuration_without_applying_it() {
        let dir = fixture();
        let root = dir.path();
        let path = root.join("90-blent-pipe.conf");
        fs::write(&path, "administrator policy\n").unwrap();
        assert!(!run_in(root));
        assert_eq!(fs::read_to_string(&path).unwrap(), "administrator policy\n");
        fs::remove_file(&path).unwrap();
        symlink("untouched", &path).unwrap();
        assert!(!run_in(root));
        assert!(!root.join("untouched").exists());
        assert!(!root.join("applied").exists());
    }

    #[test]
    fn t2468_failed_setup_neither_publishes_nor_applies() {
        let dir = fixture();
        let root = dir.path();
        fs::remove_file(root.join("chmod")).unwrap();
        let before = fs::read_dir(root).unwrap().count();
        assert!(!run_in(root));
        assert!(!root.join("90-blent-pipe.conf").exists());
        assert!(!root.join("applied").exists());
        assert_eq!(fs::read_dir(root).unwrap().count(), before);
    }

    #[test]
    fn t2468_create_once_and_apply_only_the_new_file() {
        let dir = fixture();
        let root = dir.path();
        let before = fs::read_dir(root).unwrap().count();
        assert!(run_in(root));
        let path = root.join("90-blent-pipe.conf");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "fs.pipe-max-size = 8388608\n"
        );
        assert!(!run_in(root));
        assert_eq!(
            fs::read_to_string(root.join("applied")).unwrap(),
            "./90-blent-pipe.conf"
        );
        assert_eq!(fs::read_dir(root).unwrap().count(), before + 2);
        let guide = include_str!("../../docs/pipe-buffer.md");
        assert!(guide.contains(PERSISTENT));
        assert!(!guide.contains("sudo rm /etc/sysctl.d/90-blent-pipe.conf"));
    }
}
