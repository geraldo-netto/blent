/* T1709/T1689: independent cadence contract, linked without a native adapter. */
#include "capture_cadence.h"
#include <assert.h>
#include <limits.h>

static void t1689_late_phase(int fps)
{
    capture_cadence_t cadence = {0};
    long long period = capture_period_ns(fps);
    long long now = 1000000000;
    capture_cadence_schedule(&cadence, now, period);
    for (int step = 0; step < 100; step++)
    {
        now = cadence.next_request_ns + step * 1234567LL;
        capture_cadence_schedule(&cadence, now, period);
        assert(cadence.next_request_ns > now);
        assert(cadence.next_request_ns <= now + period);
        assert((cadence.next_request_ns - 1000000000) % period == 0);
    }
}

static void t1689_poll_rounding(void)
{
    const long long now_ns = 1000000000;
    capture_cadence_t cadence = {0};
    const long long offsets[] = {
        -1, 0, 1, 999999, 1000000, 1000001, (long long)INT_MAX * 1000000, ((long long)INT_MAX + 1) * 1000000};
    const int expected[] = {0, 0, 1, 1, 1, 2, INT_MAX, INT_MAX};
    for (unsigned i = 0; i < sizeof(offsets) / sizeof(offsets[0]); i++)
    {
        cadence.next_request_ns = now_ns + offsets[i];
        assert(capture_request_wait_ms(&cadence, now_ns) == expected[i]);
    }
}

static void periods(void)
{
    for (int fps = 1; fps <= 240; fps++)
    {
        long long period = capture_period_ns(fps);
        assert(period * fps >= 1000000000);
        assert((period - 1) * fps < 1000000000);
        t1689_late_phase(fps);
    }
    const int invalid[] = {INT_MIN, -1, 0};
    for (unsigned i = 0; i < sizeof(invalid) / sizeof(invalid[0]); i++)
        assert(capture_period_ns(invalid[i]) == 16666667);
    assert(capture_period_ns(INT_MAX) == 1);
}

static void idle_deadlines(void)
{
    capture_cadence_t cadence = {0};
    capture_cadence_empty(&cadence, 1000000000);
    capture_cadence_empty(&cadence, 1249999999);
    assert(cadence.idle_until_ns == 0);
    capture_cadence_empty(&cadence, 1250000000);
    assert(capture_request_wait_ms(&cadence, 1250000000) == 250);
    capture_cadence_empty(&cadence, 1500000000);
    assert(capture_request_wait_ms(&cadence, 1500000000) == 500);
    capture_cadence_empty(&cadence, 2000000000);
    assert(capture_request_wait_ms(&cadence, 2000000000) == 1000);
    capture_cadence_empty(&cadence, 3000000000);
    assert(capture_request_wait_ms(&cadence, 3000000000) == 1000);
    cadence.next_request_ns = 4010000000;
    capture_cadence_wake(&cadence);
    assert(capture_request_wait_ms(&cadence, 4000000000) == 10);
}

static void idle_bounds(void)
{
    const int values[] = {INT_MIN, -1, 0, 249, 250, 499, 500, 999, 1000, INT_MAX};
    const int expected[] = {250, 250, 250, 250, 500, 500, 1000, 1000, 1000, 1000};
    for (unsigned i = 0; i < sizeof(values) / sizeof(values[0]); i++)
    {
        capture_cadence_t cadence = {.idle_delay_ms = values[i]};
        capture_cadence_empty(&cadence, 0);
        capture_cadence_empty(&cadence, 250000000);
        assert(capture_request_wait_ms(&cadence, 250000000) == expected[i]);
    }
}

/* T2917: every backoff step is capped at the configured maximum. */
static void idle_maximum(void)
{
    static const struct { int maximum; int waits[5]; } cases[] = {
        {100, {100, 100, 100, 100, 100}}, {250, {250, 250, 250, 250, 250}},
        {300, {250, 300, 300, 300, 300}}, {500, {250, 500, 500, 500, 500}},
        {1000, {250, 500, 1000, 1000, 1000}},
    };
    for (unsigned i = 0; i < sizeof(cases) / sizeof(cases[0]); i++)
    {
        capture_cadence_t cadence = {.idle_max_ms = cases[i].maximum};
        for (int phase = 0; phase < 2; phase++)
        {
            long long now = 1000000000;
            capture_cadence_empty(&cadence, now);
            assert(cadence.idle_until_ns == 0);
            now += 250000000;
            for (unsigned step = 0; step < 5; step++)
            {
                capture_cadence_empty(&cadence, now);
                assert(capture_request_wait_ms(&cadence, now) == cases[i].waits[step] &&
                       "T2917: idle backoff ignored the configured maximum");
                now += cases[i].waits[step] * 1000000LL;
            }
            capture_cadence_wake(&cadence);
            assert(cadence.idle_max_ms == cases[i].maximum);
        }
    }
}

static void publication(void)
{
    capture_publication_t publication = {.sent_us = 1000000};
    assert(capture_publication_interval_us(&publication, 60) == 200000);
    assert(capture_publication_wait_ms(&publication, 60, 1000000) == 200);
    assert(capture_publication_wait_ms(&publication, 60, 1199999) == 1);
    assert(capture_publication_wait_ms(&publication, 60, 1200000) == 1);
    publication.pending = 1;
    for (int fps = 1; fps <= 240; fps++)
    {
        long long interval = 1000000 / fps;
        assert(capture_publication_interval_us(&publication, fps) == interval);
        assert(capture_publication_wait_ms(&publication, fps, 1000000) == (interval + 999) / 1000);
        assert(capture_publication_wait_ms(&publication, fps, 1000000 + interval) == 1);
        assert(capture_publication_wait_ms(&publication, fps, 2000000) == 1);
    }
}

int main(void)
{
    periods();
    t1689_poll_rounding();
    idle_deadlines();
    idle_bounds();
    idle_maximum();
    publication();
    return 0;
}
