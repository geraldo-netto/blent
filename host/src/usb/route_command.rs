//! Route mutations retain original native command fences before policy observes
//! effects. A completed child is not proof of a delegated ADB-server outcome.
use super::*;
use blent_config::retirement::Completion;
use std::sync::Mutex;

pub struct RouteCommand {
    pub output: Result<Output>,
    /// False proves that no native creator was started, not merely no reply.
    pub started: bool,
}
pub type RouteFuture<'a> = Pin<Box<dyn Future<Output = RouteCommand> + Send + 'a>>;

#[derive(Default)]
pub(super) struct Proofs {
    gate: tokio::sync::Mutex<()>,
    reports: Mutex<Reports>,
}

#[derive(Default)]
struct Reports {
    completions: [Option<Completion>; 2],
    quarantined: bool,
}

impl Proofs {
    fn retain(&self, proof: Completion) {
        let mut reports = self.reports.lock().unwrap();
        let vacancy = reports.completions.iter_mut().find(|entry| entry.is_none());
        *vacancy.expect("one route command child and collector") = Some(proof);
    }

    fn started(&self) -> bool {
        self.reports.lock().unwrap().completions[1].is_some()
    }

    /// The caller holds the gate across admission, native execution and its fence.
    fn reap(&self) -> bool {
        let mut reports = self.reports.lock().unwrap();
        if reports.quarantined
            || !reports
                .completions
                .iter()
                .flatten()
                .all(Completion::is_complete)
        {
            return false;
        }
        reports.completions = [None, None];
        true
    }

    async fn fence(&self) {
        while !self.reap() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

pub(super) async fn native(
    program: &std::path::Path,
    arguments: Vec<String>,
    input: Option<Vec<u8>>,
    retained: Option<&Proofs>,
) -> RouteCommand {
    let local = Proofs::default();
    let proofs = retained.unwrap_or(&local);
    let lock = proofs.gate.try_lock();
    if lock.is_err() || !proofs.reap() {
        return RouteCommand {
            output: Err(anyhow::anyhow!("Original ADB command still retained")),
            started: false,
        };
    }
    let observer = |proof| proofs.retain(proof);
    let output = tokio::process::Command::new(program)
        .args(arguments)
        .output_input_timeout_observed(input.as_deref(), Duration::from_secs(5), &observer)
        .await
        .map_err(Into::into);
    let started = proofs.started();
    // The common adapter only certifies pre-spawn errors on Linux. Elsewhere,
    // a failed platform job attachment may already own an unreported child.
    #[cfg(not(target_os = "linux"))]
    if !started {
        proofs.reports.lock().unwrap().quarantined = true;
        std::future::pending::<()>().await;
    }
    proofs.fence().await;
    RouteCommand { output, started }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn t1363_native_route_commands_preserve_spawn_and_exit_evidence() {
        let root = tempfile::tempdir().unwrap();
        let failed = native(&root.path().join("missing-adb"), vec![], None, None).await;
        assert!(!failed.started);
        assert!(failed.output.is_err());
        for code in [0, 7] {
            let result = native(
                std::path::Path::new("/bin/sh"),
                vec!["-c".into(), format!("exit {code}")],
                None,
                None,
            )
            .await;
            assert!(result.started);
            assert_eq!(result.output.unwrap().status.code(), Some(code));
        }
        let some = Some(NativeCommands::new("/bin/true".into()));
        assert!(some
            .execute_route(vec![], None)
            .await
            .output
            .unwrap()
            .status
            .success());
        let none = None::<NativeCommands>;
        let failed = none.execute_route(vec![], None).await;
        assert!(!failed.started);
        assert!(failed.output.is_err());
    }

    #[tokio::test]
    async fn t2157_retained_command_preserves_original_proofs_on_cancellation() {
        let adapter = NativeCommands::retained("/bin/sleep".into());
        let mut original = adapter.execute_route(vec!["5".into()], None);
        assert!(futures_util::poll!(&mut original).is_pending());
        assert_refused(adapter.execute_route(vec!["0".into()], None).await);
        drop(original);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let command = adapter.execute_route(vec!["0".into()], None).await;
                if command.started {
                    assert!(command.output.unwrap().status.success());
                    break;
                }
                assert_refused(command);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("T2157 exact native settlement should allow adapter reuse");
    }

    fn assert_refused(command: RouteCommand) {
        assert!(!command.started);
        assert!(command.output.is_err());
    }

    #[tokio::test]
    async fn t2157_retained_route_command_delivers_stdin() {
        let adb = Adb(NativeCommands::retained("/bin/cat".into()));
        let input = b"private input\n".to_vec();
        let reply = adb.execute_route(vec![], Some(input.clone())).await;
        assert!(reply.started);
        let output = reply.output.unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, input);
    }
}
