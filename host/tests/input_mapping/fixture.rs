use std::path::{Path, PathBuf};

fn compile(root: &Path, sources: &[&str], target: &str, shared: bool) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut compiler = std::process::Command::new("cc");
    compiler.args(["-Wall", "-Wextra", "-Werror"]);
    if shared {
        compiler.args(["-shared", "-fPIC"]);
    }
    for file in sources {
        compiler.arg(source.join(file));
    }
    let result = compiler.arg("-o").arg(root.join(target)).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

pub fn run(test: &str, status: &str) {
    run_with_options(test, status, false, None);
}
pub fn run_registration(test: &str) {
    run_with_options(test, "0", true, None);
}
pub fn run_reassignment(test: &str, mode: &str) {
    run_with_options(test, "0", false, Some(mode));
}
struct XServer(std::process::Child, PathBuf);

impl Drop for XServer {
    fn drop(&mut self) {
        let _ = std::fs::write(self.1.join("release"), "release");
        // The unreaped direct child retains its PID through this signal.
        unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) };
        let _ = self.0.wait();
    }
}

fn xserver(root: &Path, status: &str, delayed: bool, mode: Option<&str>) -> (XServer, String) {
    use std::io::{BufRead, BufReader};
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/input_mapping/xserver.py");
    let child = std::process::Command::new("python3")
        .arg(script)
        .arg(root)
        .args([status, mode.unwrap_or("ordinary"), &delayed.to_string()])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut server = XServer(child, root.into());
    let mut display = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut display)
        .unwrap();
    assert!(display.starts_with("127.0.0.1:"));
    (server, display.trim().to_owned())
}

fn run_with_options(test: &str, status: &str, delayed: bool, reassignment: Option<&str>) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    compile(root, &["input_mapping/command.c"], "xinput", false);
    for tool in ["xrandr", "busctl"] {
        std::fs::hard_link(root.join("xinput"), root.join(tool)).unwrap();
    }
    compile(
        root,
        &[
            "uinput_mock.c",
            "input_mapping/sysfs.c",
        ],
        "shim.so",
        true,
    );
    std::fs::create_dir(root.join("sysfs")).unwrap();
    std::fs::write(root.join("device"), "").unwrap();
    std::fs::write(root.join("calls"), "").unwrap();
    let (_server, display) = xserver(root, status, delayed, reassignment);
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", test, "--nocapture"])
        .env("DISPLAY", display)
        .env("XAUTHORITY", root.join("no-auth"))
        .env("LD_PRELOAD", root.join("shim.so"))
        .env("BLENT_T497_UINPUT_FILE", root.join("device"))
        .env("BLENT_T497_UINPUT_LOG", root.join("ioctl"))
        .env("BLENT_T1433_CHILD", root.join("child"))
        .env("BLENT_T1439_CALLS", root.join("calls"))
        .env("BLENT_T1439_RELEASE", root.join("release"))
        .env("BLENT_T1439_SYSFS", root.join("sysfs"))
        .env("PATH", root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root)
        .env("XDG_RUNTIME_DIR", root)
        .env("XDG_SESSION_TYPE", "x11")
        .env("XDG_CURRENT_DESKTOP", "test")
        .env_remove("DBUS_SESSION_BUS_ADDRESS");
    if delayed {
        command.env("BLENT_T1445_REGISTRATION", root.join("registration"));
    }
    if let Some(mode) = reassignment {
        command.env("BLENT_T1446_REASSIGN", mode);
    }
    let result = super::input_bus::run(root, command);
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
pub fn intercepted() {
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"blent_test_uinput_active".as_ptr()) };
    assert!(!symbol.is_null(), "T1439 refuses real device access");
    let probe: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(symbol) };
    assert_eq!(unsafe { probe() }, 497);
    assert_eq!(
        std::fs::read_dir("/sys/devices/platform").unwrap().count(),
        0
    );
}
pub fn calls() -> String {
    std::fs::read_to_string(std::env::var_os("BLENT_T1439_CALLS").unwrap()).unwrap()
}
pub fn counts() -> (usize, usize) {
    let text = std::fs::read_to_string(std::env::var_os("BLENT_T497_UINPUT_LOG").unwrap())
        .unwrap_or_default();
    (
        text.matches("request 21761\n").count(),
        text.matches("request 21762\n").count(),
    )
}
pub fn child() -> PathBuf {
    std::env::var_os("BLENT_T1433_CHILD").unwrap().into()
}
pub struct Release(PathBuf);
impl Release {
    pub fn new() -> Self {
        Self(std::env::var_os("BLENT_T1439_RELEASE").unwrap().into())
    }
}
impl Drop for Release {
    fn drop(&mut self) {
        std::fs::write(&self.0, "release").unwrap();
    }
}
