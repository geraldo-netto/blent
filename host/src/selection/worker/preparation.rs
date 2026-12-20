use super::*;
use blent::capture_contract::ProfileSource;

enum Prepared {
    Cached(Box<Candidate>),
    Measured(Vec<Candidate>),
}

pub(super) async fn optimize(
    base: &CaptureConfig,
    settings: &watch::Sender<EncoderSettings>,
    snapshot: &EncoderSettings,
    feedback: &Feedback,
    attachment: &dyn ProfileSource,
    scope: &blent::native_scope::Scope,
) {
    retry_running(settings, snapshot, &feedback.rendered).await;
    let cache = cache::Cache::open(base, snapshot, attachment, scope).await;
    optimize_with(
        &HostProbes(base, scope),
        settings,
        snapshot,
        feedback,
        cache,
    )
    .await;
}

async fn retry_running(
    settings: &watch::Sender<EncoderSettings>,
    snapshot: &EncoderSettings,
    latency: &LatencyTracker,
) {
    let Some(e) = latency.encoder_evidence().filter(|e| e.retry_avc(snapshot)) else {
        return;
    };
    let key = snapshot.selection_key();
    if !snapshot.decoder_supports(crate::media::Codec::H264)
        || !publish_choice(
            settings,
            &key,
            &e.name,
            "Returning viewer; awaiting fresh render ACKs",
            e.decoder.clone(),
            e.workers,
            Phase::Trial,
        )
    {
        return;
    }
    if rendered(latency, &key, &e.name, e.decoder.as_ref(), e.workers).await
        && publish_choice(
            settings,
            &key,
            &e.name,
            "Running encoder reverified after reconnect",
            e.decoder.clone(),
            e.workers,
            Phase::Verified,
        )
    {
        super::super::health::failed(latency, &key, &e.name, e.decoder.as_ref()).await;
    }
    publish(
        settings,
        &key,
        fallback_encoder(snapshot),
        "Reconnect verification lost; restoring fallback",
    );
}

trait Probes {
    fn requested_workers(&self) -> u32;
    fn scope(&self) -> blent::native_scope::Scope;
    async fn candidates(
        &self,
        snapshot: &EncoderSettings,
        scope: &blent::native_scope::Scope,
    ) -> Vec<Candidate>;
}
struct HostProbes<'a>(&'a CaptureConfig, &'a blent::native_scope::Scope);
impl Probes for HostProbes<'_> {
    fn requested_workers(&self) -> u32 {
        self.0.encoder_workers
    }
    fn scope(&self) -> blent::native_scope::Scope {
        self.1.clone()
    }
    async fn candidates(
        &self,
        snapshot: &EncoderSettings,
        scope: &blent::native_scope::Scope,
    ) -> Vec<Candidate> {
        calibrate(self.0, snapshot, scope).await
    }
}

async fn optimize_with(
    probes: &impl Probes,
    settings: &watch::Sender<EncoderSettings>,
    snapshot: &EncoderSettings,
    feedback: &Feedback,
    cache: Option<Arc<cache::Cache>>,
) {
    let mut reuse = cache.as_ref();
    loop {
        let Some(prepared) = prepare(probes, settings, snapshot, feedback, reuse).await else {
            publish(
                settings,
                &snapshot.selection_key(),
                fallback_encoder(snapshot),
                "Calibration interrupted; restored fallback",
            );
            return;
        };
        match prepared {
            Prepared::Measured(candidates) => {
                supervise(
                    settings,
                    snapshot,
                    &feedback.rendered,
                    candidates,
                    cache.clone(),
                )
                .await;
                return;
            }
            Prepared::Cached(candidate) => {
                watch_cached(
                    reuse.unwrap(),
                    &feedback.rendered,
                    &snapshot.selection_key(),
                    &candidate,
                )
                .await;
                publish(
                    settings,
                    &snapshot.selection_key(),
                    fallback_encoder(snapshot),
                    "Historical profile failed; measuring current candidates",
                );
                reuse = None;
            }
        }
    }
}

async fn prepare(
    probes: &impl Probes,
    settings: &watch::Sender<EncoderSettings>,
    snapshot: &EncoderSettings,
    feedback: &Feedback,
    cache: Option<&Arc<cache::Cache>>,
) -> Option<Prepared> {
    if !snapshot.decoders.as_ref()?.valid() {
        return None;
    }
    // T714: verify the saved winner before idle admission or expensive probes.
    if let Some(candidate) = cached(settings, snapshot, &feedback.rendered, cache).await {
        return Some(Prepared::Cached(Box::new(candidate)));
    }
    let mut input = feedback.interactions.subscribe();
    if !super::super::trial::quiet(&mut input).await {
        return None;
    }
    super::super::trial::uninterrupted(&mut input, async {
        let admission = admission::begin(&probes.scope()).await?;
        let candidates = probes.candidates(snapshot, admission.scope()).await;
        let candidates = measured::benchmark(
            settings,
            snapshot,
            &feedback.rendered,
            probes.requested_workers(),
            candidates,
        )
        .await;
        Some(Prepared::Measured(candidates))
    })
    .await
    .flatten()
}

async fn cached(
    settings: &watch::Sender<EncoderSettings>,
    snapshot: &EncoderSettings,
    latency: &LatencyTracker,
    cache: Option<&Arc<cache::Cache>>,
) -> Option<Candidate> {
    let cache = cache?;
    let candidate = cache.lookup(snapshot).await?;
    let key = snapshot.selection_key();
    let choice = candidate.decoder.clone();
    let workers = candidate.measurement.workers_requested;
    let mut retirement = Box::pin(cache.retired());
    let result = tokio::select! {
        _ = &mut retirement => return None,
        result = choose(settings, &key, fallback_encoder(snapshot), vec![candidate], |name| {
            let key = &key; let choice = choice.as_ref();
            async move { rendered(latency, key, &name, choice, workers).await }
        }) => result,
    };
    if let Some((candidate, _)) = result {
        return Some(candidate);
    }
    cache.discard().await;
    None
}

async fn watch_cached(
    cache: &Arc<cache::Cache>,
    latency: &LatencyTracker,
    key: &Key,
    candidate: &Candidate,
) {
    tokio::select! {
        _ = cache.retired() => {},
        _ = super::super::health::failed(latency, key, &candidate.measurement.encoder, candidate.decoder.as_ref()) => cache.discard().await,
    }
}

#[cfg(test)]
mod tests;
