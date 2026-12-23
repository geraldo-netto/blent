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

/* Time left until an absolute deadline: zero once reached, saturating. */
static long long remaining_ns(long long deadline_ns, long long now_ns)
{
    if (deadline_ns <= now_ns)
        return 0;
    if (now_ns < 0 && deadline_ns > LLONG_MAX + now_ns)
        return LLONG_MAX;
    return deadline_ns - now_ns;
}

long long capture_request_wait_ns(const capture_cadence_t *cadence, long long now_ns)
{
    long long deadline = cadence->next_request_ns;
    if (cadence->idle_until_ns > deadline)
        deadline = cadence->idle_until_ns;
    return remaining_ns(deadline, now_ns);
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

/* First dirty-read deadline strictly after an instant, on the cadence phase. */
static long long next_read_slot_ns(const capture_cadence_t *cadence, long long instant_ns, long long period_ns)
{
    long long offset = (instant_ns - cadence->next_request_ns) % period_ns;
    if (offset < 0)
        offset += period_ns;
    return instant_ns + period_ns - offset;
}

long long capture_publication_deadline_ns(const capture_publication_t *publication,
                                          const capture_cadence_t *cadence, long long period_ns)
{
    long long deadline = publication->sent_ns + 200000000;
    if (publication->pending)
    {
        /* The read phase is absolute, so a jittered tick stays eligible in its
           own slot and no idle or late period banks a second publication. */
        deadline = next_read_slot_ns(cadence, publication->sent_ns, period_ns);
        long long spaced = publication->sent_ns + period_ns - period_ns / 4;
        if (spaced > deadline)
            deadline = spaced;
    }
    return publication->retry_ns > deadline ? publication->retry_ns : deadline;
}

long long capture_publication_wait_ns(const capture_publication_t *publication,
                                      const capture_cadence_t *cadence, long long period_ns, long long now_ns)
{
    long long remaining = remaining_ns(capture_publication_deadline_ns(publication, cadence, period_ns), now_ns);
    /* A frame that is due but could not be published is rechecked after 1 ms. */
    return remaining ? remaining : 1000000;
}
