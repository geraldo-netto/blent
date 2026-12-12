pub(crate) use blent::command_signals::Listener;

/// The entry owns these guards outside runtime_owner::run, including its drain.
#[derive(Default)]
pub(crate) struct Lifetime {
    pub(crate) publication: Option<crate::daemon_pid::Publication>,
    pub(crate) signals: Option<Listener>,
}

impl Lifetime {
    pub(crate) async fn camera(
        &mut self,
        options: &blent_config::camera::CameraOptions,
    ) -> anyhow::Result<()> {
        self.signals
            .insert(Listener::new()?)
            .stop_on_signal(|stop| blent::camera::run(options, stop))
            .await
    }

    pub(crate) async fn audio(
        &mut self,
        options: blent_config::audio::AudioOptions,
    ) -> anyhow::Result<()> {
        self.signals
            .insert(Listener::new()?)
            .stop_on_signal(|stop| blent::audio::run_cli(options, stop))
            .await
    }
}
