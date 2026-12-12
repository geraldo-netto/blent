//! Private KWin peer. A Set reply follows completion of the fixture's original worker.
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

struct Bus(Child);

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Keyboard {
    command: PathBuf,
    root: PathBuf,
}

#[zbus::interface(name = "org.kde.kwin.VirtualKeyboard")]
impl Keyboard {
    #[zbus(property, name = "mode")]
    fn mode(&self) -> i32 {
        1
    }

    #[zbus(property, name = "mode")]
    fn set_mode(&mut self, value: i32) -> zbus::fdo::Result<()> {
        let mut work = Command::new(&self.command);
        work.stdout(Stdio::null());
        work.args(["mode", "i", &value.to_string()]);
        for (key, file) in [
            ("BLENT_T1433_CALLS", "calls"),
            ("BLENT_T1439_CALLS", "calls"),
            ("BLENT_T1433_CHILD", "child"),
            ("BLENT_T1433_RELEASE", "release"),
        ] {
            work.env(key, self.root.join(file));
        }
        let status = work
            .status()
            .map_err(|error| zbus::fdo::Error::IOError(error.to_string()))?;
        if status.success() {
            Ok(())
        } else {
            Err(zbus::fdo::Error::Failed(format!(
                "keyboard worker {status}"
            )))
        }
    }
}

pub fn run(root: &Path, mut command: Command) -> Output {
    let mut bus = Bus(Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap());
    let mut address = String::new();
    BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let service = zbus::connection::Builder::address(address)
            .unwrap()
            .name("org.kde.KWin")
            .unwrap()
            .serve_at(
                "/VirtualKeyboard",
                Keyboard {
                    command: root.join("busctl"),
                    root: root.into(),
                },
            )
            .unwrap()
            .build()
            .await
            .unwrap();
        command.env("DBUS_SESSION_BUS_ADDRESS", address);
        let result = tokio::process::Command::from(command)
            .output()
            .await
            .unwrap();
        service.close().await.unwrap();
        result
    })
}
