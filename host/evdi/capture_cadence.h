#ifndef BLENT_CAPTURE_CADENCE_H
#define BLENT_CAPTURE_CADENCE_H

/* Pure EVDI timing policy, composed by one capture event-loop owner. No native
 * resources, clocks, callbacks or retained borrows. Zero initializes an unstarted
 * phase. Clock inputs are nonnegative monotonic observations; request scheduling
 * is called only once due, with a positive period and representable next deadline.
 * Publication uses the admitted positive FPS. Native readiness and pause
 * acknowledgements remain the capture adapter's responsibility. */
typedef struct
{
    long long idle_threshold_ns;
    long long idle_until_ns;
    long long next_request_ns;
    int idle_delay_ms;
    int idle_max_ms; /* zero uses the 1000 ms default */
    long long last_fallback_grab_ms;
} capture_cadence_t;

typedef struct
{
    int pending;
    long long sent_us;
    long long retry_us; /* 0 unless setup or a free slot was unavailable. */
} capture_publication_t;

long long capture_period_ns(int fps);
void capture_cadence_schedule(capture_cadence_t *cadence, long long now_ns, long long period_ns);
int capture_request_wait_ms(const capture_cadence_t *cadence, long long now_ns);
/* Active dirty reads run at the configured FPS. After 250 ms without damage,
 * idle reads back off to one per idle_max_ms. Activity restores the frame clock. */
void capture_cadence_wake(capture_cadence_t *cadence);
void capture_cadence_empty(capture_cadence_t *cadence, long long now_ns);
long long capture_publication_interval_us(const capture_publication_t *publication, int fps);
int capture_publication_wait_ms(const capture_publication_t *publication, int fps, long long now_us);

#endif
