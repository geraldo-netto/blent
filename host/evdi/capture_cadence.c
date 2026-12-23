#include "capture_cadence.h"
#include <limits.h>

long long capture_period_ns(int fps)
{
    long long rate = fps > 0 ? fps : 60;
    return (1000000000 + rate - 1) / rate;
}

void capture_cadence_schedule(capture_cadence_t *cadence, long long now_ns, long long period_ns)
{
    /* Skip missed deadlines; never issue catch-up requests at one observation. */
    long long remaining = period_ns;
    if (cadence->next_request_ns > 0)
        remaining -= (now_ns - cadence->next_request_ns) % period_ns;
    cadence->next_request_ns = now_ns + remaining;
}

int capture_request_wait_ms(const capture_cadence_t *cadence, long long now_ns)
{
    long long deadline = cadence->next_request_ns;
    if (cadence->idle_until_ns > deadline)
        deadline = cadence->idle_until_ns;
    long long remaining = deadline - now_ns;
    if (remaining <= 0)
        return 0;
    if (remaining >= (long long)INT_MAX * 1000000)
        return INT_MAX;
    /* Only the OS wait rounds up; the absolute request phase never drifts. */
    return (int)((remaining + 999999) / 1000000);
}

void capture_cadence_wake(capture_cadence_t *cadence)
{
    cadence->idle_threshold_ns = 0;
    cadence->idle_until_ns = 0;
    cadence->idle_delay_ms = 0;
}

void capture_cadence_empty(capture_cadence_t *cadence, long long now_ns)
{
    if (!cadence->idle_threshold_ns)
        cadence->idle_threshold_ns = now_ns + 250000000;
    if (now_ns < cadence->idle_threshold_ns)
        return;

    int delay = cadence->idle_delay_ms;
    if (delay < 250)
        delay = 250;
    else if (delay < 500)
        delay = 500;
    else
        delay = 1000;
    if (cadence->idle_max_ms > 0 && delay > cadence->idle_max_ms)
        delay = cadence->idle_max_ms;
    cadence->idle_delay_ms = delay;
    cadence->idle_until_ns = now_ns + (long long)delay * 1000000;
}

long long capture_publication_interval_us(const capture_publication_t *publication, int fps)
{
    return publication->pending ? 1000000 / fps : 200000;
}

int capture_publication_wait_ms(const capture_publication_t *publication, int fps, long long now_us)
{
    long long interval = capture_publication_interval_us(publication, fps);
    long long remaining = publication->sent_us + interval - now_us;
    if (publication->retry_us - now_us > remaining)
        remaining = publication->retry_us - now_us;
    return remaining <= 0 ? 1 : (int)((remaining + 999) / 1000);
}
