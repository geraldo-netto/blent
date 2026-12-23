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

/* T1689/T2912: the wait is the unrounded remainder of the absolute deadline. */
static void t2912_request_wait(void)
{
    const long long now_ns = 1000000000;
    capture_cadence_t cadence = {0};
    const long long offsets[] = {
        LLONG_MIN + now_ns, -1, 0, 1, 999999, 1000000, 1000001, (long long)INT_MAX * 1000000,
        ((long long)INT_MAX + 1) * 1000000, LLONG_MAX - now_ns};
    for (unsigned i = 0; i < sizeof(offsets) / sizeof(offsets[0]); i++)
    {
        long long expected = offsets[i] > 0 ? offsets[i] : 0;
        cadence.next_request_ns = now_ns + offsets[i];
        assert(capture_request_wait_ns(&cadence, now_ns) == expected && "T2912: read wait was rounded");
        /* A later idle deadline replaces an overdue read deadline exactly. */
        cadence.next_request_ns = 0;
        cadence.idle_until_ns = now_ns + offsets[i];
        assert(capture_request_wait_ns(&cadence, now_ns) == expected);
        cadence.idle_until_ns = 0;
    }
}

/* T2912: remainders outside the clock contract saturate instead of wrapping. */
static void t2912_saturation(void)
{
    capture_cadence_t cadence = {.next_request_ns = LLONG_MAX};
    assert(capture_request_wait_ns(&cadence, 0) == LLONG_MAX);
    assert(capture_request_wait_ns(&cadence, -1) == LLONG_MAX);
    assert(capture_request_wait_ns(&cadence, LLONG_MIN) == LLONG_MAX);
    assert(capture_request_wait_ns(&cadence, LLONG_MAX) == 0);
    cadence.next_request_ns = 0;
    assert(capture_request_wait_ns(&cadence, LLONG_MIN) == LLONG_MAX);
    assert(capture_request_wait_ns(&cadence, -LLONG_MAX) == LLONG_MAX);
    assert(capture_request_wait_ns(&cadence, -5) == 5);
    cadence.next_request_ns = cadence.idle_until_ns = LLONG_MIN;
    assert(capture_request_wait_ns(&cadence, LLONG_MIN) == 0);
    assert(capture_request_wait_ns(&cadence, LLONG_MAX) == 0);
    cadence.idle_until_ns = 0;
    capture_publication_t publication = {.retry_ns = LLONG_MAX};
    assert(capture_publication_wait_ns(&publication, &cadence, 16666667, 0) == LLONG_MAX);
    assert(capture_publication_wait_ns(&publication, &cadence, 16666667, -1) == LLONG_MAX);
    assert(capture_publication_wait_ns(&publication, &cadence, 16666667, LLONG_MAX) == 1000000);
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
    assert(capture_request_wait_ns(&cadence, 1250000000) == 250000000);
    capture_cadence_empty(&cadence, 1500000000);
    assert(capture_request_wait_ns(&cadence, 1500000000) == 500000000);
    capture_cadence_empty(&cadence, 2000000000);
    assert(capture_request_wait_ns(&cadence, 2000000000) == 1000000000);
    capture_cadence_empty(&cadence, 3000000000);
    assert(capture_request_wait_ns(&cadence, 3000000000) == 1000000000);
    cadence.next_request_ns = 4010000000;
    capture_cadence_wake(&cadence);
    assert(capture_request_wait_ns(&cadence, 4000000000) == 10000000);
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
        assert(capture_request_wait_ns(&cadence, 250000000) == expected[i] * 1000000LL);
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
                assert(capture_request_wait_ns(&cadence, now) == cases[i].waits[step] * 1000000LL &&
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
    const long long sent = 1000000000;
    capture_publication_t publication = {.sent_ns = sent};
    capture_cadence_t cadence = {0};
    long long period = capture_period_ns(60);
    assert(capture_publication_deadline_ns(&publication, &cadence, period) == sent + 200000000);
    assert(capture_publication_wait_ns(&publication, &cadence, period, sent) == 200000000);
    assert(capture_publication_wait_ns(&publication, &cadence, period, sent + 199999999) == 1);
    /* T2912: only an overdue deadline keeps the 1 ms recheck. */
    assert(capture_publication_wait_ns(&publication, &cadence, period, sent + 200000000) == 1000000);
    assert(capture_publication_wait_ns(&publication, &cadence, period, sent + 200000001) == 1000000);
    publication.pending = 1;
    for (int fps = 1; fps <= 240; fps++)
    {
        /* A frame published on a read deadline waits for the next one. */
        period = capture_period_ns(fps);
        cadence.next_request_ns = sent + period;
        assert(capture_publication_deadline_ns(&publication, &cadence, period) == sent + period);
        assert(capture_publication_wait_ns(&publication, &cadence, period, sent) == period);
        assert(capture_publication_wait_ns(&publication, &cadence, period, sent + 1) == period - 1);
        assert(capture_publication_wait_ns(&publication, &cadence, period, sent + period) == 1000000);
        assert(capture_publication_wait_ns(&publication, &cadence, period, 2 * sent) == 1000000);
    }
}

/* T2911: a pending frame waits for the first read deadline after the previous
 * publication and for three quarters of a period, whichever is later. The
 * result depends on the read phase only, not on which deadline is recorded. */
static void t2911_slot(int fps)
{
    const long long grid = 7000000123;
    long long period = capture_period_ns(fps);
    long long spacing = period - period / 4;
    const long long offsets[] = {0, 1, period / 4 - 1, period / 4, period / 4 + 1, period / 2, period - 1};
    const long long phases[] = {-3, -1, 0, 1, 5};
    for (unsigned i = 0; i < sizeof(offsets) / sizeof(offsets[0]); i++)
    {
        capture_publication_t publication = {.pending = 1, .sent_ns = grid + offsets[i]};
        long long expected = grid + period;
        if (publication.sent_ns + spacing > expected)
            expected = publication.sent_ns + spacing;
        for (unsigned j = 0; j < sizeof(phases) / sizeof(phases[0]); j++)
        {
            capture_cadence_t cadence = {.next_request_ns = grid + phases[j] * period};
            long long deadline = capture_publication_deadline_ns(&publication, &cadence, period);
            assert(deadline == expected && "T2911: publication left the read phase");
            assert(deadline - publication.sent_ns >= spacing && deadline - publication.sent_ns <= period);
        }
    }
}

/* T2911: the retry instant outranks both deadlines only while it is later. */
static void t2911_retry(void)
{
    const long long sent = 3000000000, period = capture_period_ns(60);
    capture_cadence_t cadence = {.next_request_ns = sent};
    for (int pending = 0; pending <= 1; pending++)
    {
        capture_publication_t publication = {.pending = pending, .sent_ns = sent};
        long long deadline = capture_publication_deadline_ns(&publication, &cadence, period);
        assert(deadline == sent + (pending ? period : 200000000));
        const long long retries[] = {-1, 0, 1, deadline - 1, deadline, deadline + 1, deadline + 100000000};
        for (unsigned i = 0; i < sizeof(retries) / sizeof(retries[0]); i++)
        {
            publication.retry_ns = retries[i];
            long long expected = retries[i] > deadline ? retries[i] : deadline;
            assert(capture_publication_deadline_ns(&publication, &cadence, period) == expected);
        }
    }
}

/* T2911: a zero publication instant (startup, resume) admits a frame at once,
 * for every admitted period and for the default used by invalid rates. */
static void t2911_unstarted(void)
{
    const int rates[] = {INT_MIN, -1, 0, 1, 10, 50, 60, 90, 240, INT_MAX};
    for (unsigned i = 0; i < sizeof(rates) / sizeof(rates[0]); i++)
    {
        long long period = capture_period_ns(rates[i]);
        capture_publication_t publication = {.pending = 1};
        capture_cadence_t cadence = {.next_request_ns = 9000000007};
        long long deadline = capture_publication_deadline_ns(&publication, &cadence, period);
        assert(deadline > 0 && deadline <= period);
        assert(capture_publication_wait_ns(&publication, &cadence, period, period) == 1000000);
    }
}

static void t2911_policy(void)
{
    for (int fps = 1; fps <= 240; fps++)
        t2911_slot(fps);
    t2911_retry();
    t2911_unstarted();
}

int main(void)
{
    periods();
    t2912_request_wait();
    t2912_saturation();
    idle_deadlines();
    idle_bounds();
    idle_maximum();
    publication();
    t2911_policy();
    return 0;
}
