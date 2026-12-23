#ifndef BLENT_CAPTURE_CADENCE_H
#define BLENT_CAPTURE_CADENCE_H

/* Pure EVDI timing policy, composed by one capture event-loop owner. No native
 * resources, clocks, callbacks or retained borrows. Zero initializes an unstarted
 * phase. Clock inputs are nonnegative monotonic observations; request scheduling
 * is called only once due, with a positive period and representable next deadline.
 * Publication uses the same positive read period. Native readiness and pause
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
    long long sent_ns;  /* last publication; 0 admits the next frame at once */
    long long retry_ns; /* 0 unless setup or a free slot was unavailable. */
} capture_publication_t;

long long capture_period_ns(int fps);
void capture_cadence_schedule(capture_cadence_t *cadence, long long now_ns, long long period_ns);
/* Unrounded time until the next dirty read (T2912): zero once due. */
long long capture_request_wait_ns(const capture_cadence_t *cadence, long long now_ns);
/* Active dirty reads run at the configured FPS. After 250 ms without damage,
 * idle reads back off to one per idle_max_ms. Activity restores the frame clock. */
void capture_cadence_wake(capture_cadence_t *cadence);
void capture_cadence_empty(capture_cadence_t *cadence, long long now_ns);
/* Shared-ring publication (T2911). A pending frame is admitted once per
 * dirty-read slot of the cadence's absolute phase and no sooner than three
 * quarters of a period after the previous publication: a read tick publishes
 * its own frame however its lateness compares with the previous tick, a tick
 * that arrives late is followed by at most three displaced frames, and the
 * rate never exceeds one publication per read period. Without a pending frame
 * the deadline is the 200 ms keepalive. A later retry instant outranks both. */
long long capture_publication_deadline_ns(const capture_publication_t *publication,
                                          const capture_cadence_t *cadence, long long period_ns);
long long capture_publication_wait_ns(const capture_publication_t *publication,
                                      const capture_cadence_t *cadence, long long period_ns, long long now_ns);

#endif
