/* T2914: writer catch-up is limited to one frame period. The helper clock is
 * injected, so every case is an exact schedule computation without sleeping. */
#define _GNU_SOURCE
#define BLENT_C_FUZZ_DRIVER
#include "evdi_helper_test.c"

enum { PACE_START = 100 }; /* seconds */

static long long pace_period(int fps)
{
    return 1000000000L / fps;
}

/* One write at `now` of the frame whose slot was `slot`; returns the next slot. */
static long long pace_step(long long slot, long long now, long long period)
{
    writer_state_t state = {.period_ns = (long)period};
    state.frame.not_before =
        (struct timespec){.tv_sec = slot / 1000000000, .tv_nsec = slot % 1000000000};
    mock_monotonic_ns = now;
    pace_writer(&state);
    return (long long)state.frame.not_before.tv_sec * 1000000000 + state.frame.not_before.tv_nsec;
}

/* A frame is always waiting: each write happens as soon as its slot allows. */
static long long pace_asap(long long *slot, long long previous, long long period)
{
    long long now = previous > *slot ? previous : *slot;
    *slot = pace_step(*slot, now, period);
    return now;
}

static void pace_lateness(long long period, long long late)
{
    long long slot = PACE_START * 1000000000LL + 999999999, first = slot + late;
    long long expected = late > period ? first + period : slot + period;
    long long next = pace_step(slot, first, period);
    if (next != expected)
    {
        fprintf(stderr, "T2914: %lld ns late (period %lld): next slot %+lld ns from the write, "
                        "expected %+lld\n", late, period, next - first, expected - first);
        abort();
    }
    long long second = pace_asap(&next, first, period);
    long long third = pace_asap(&next, second, period);
    long long spacing = late > period ? period : period - late;
    assert(second - first == spacing && "T2914: one frame may catch up, by at most a period");
    assert(third - second == period && "T2914: the frame after a catch-up keeps a full period");
}

static void pace_boundaries(int fps)
{
    long long period = pace_period(fps);
    const long long late[] = {-period, -1, 0, 1, period - 1, period, period + 1, 2 * period,
                              3 * period, 4 * period, 4 * period + 1, 5 * period, 1000 * period};
    for (size_t index = 0; index < sizeof(late) / sizeof(late[0]); index++)
        pace_lateness(period, late[index]);
}

/* Lateness that stays within one period never moves the absolute schedule. */
static void pace_steady_jitter(int fps)
{
    long long period = pace_period(fps), start = PACE_START * 1000000000LL, slot = start;
    unsigned seed = 2914;
    for (int frame = 0; frame < 6000; frame++)
    {
        seed = seed * 1664525u + 1013904223u;
        long long jitter = frame % 97 == 0 ? period : (long long)(seed >> 8) % period;
        slot = pace_step(slot, slot + jitter, period);
    }
    assert(slot == start + 6000 * period && "T2914: bounded jitter must not slow the stream");
}

/* Bounded property run over arbitrary gaps, including ones far past a period. */
static void pace_property(int fps)
{
    long long period = pace_period(fps), slot = PACE_START * 1000000000LL;
    long long before = slot - period, last = slot - period;
    unsigned seed = (unsigned)fps * 2914u;
    for (int frame = 0; frame < 20000; frame++)
    {
        seed = seed * 1664525u + 1013904223u;
        long long gap = (seed >> 28) == 0 ? (long long)(seed >> 8) % (8 * period) : 0;
        long long now = (last > slot ? last : slot) + gap;
        long long next = pace_step(slot, now, period);
        assert(now - before >= period && "T2914: three consecutive frames span at least a period");
        assert(next >= now && next <= now + period && "T2914: the next slot is within one period");
        before = last;
        last = now;
        slot = next;
    }
}

int main(void)
{
    const int rates[] = {60, 1, 24, 30, 90, 120, 144, 240};
    for (size_t index = 0; index < sizeof(rates) / sizeof(rates[0]); index++)
    {
        pace_boundaries(rates[index]);
        pace_steady_jitter(rates[index]);
        pace_property(rates[index]);
    }
    mock_monotonic_ns = -1;
    fprintf(stderr, "T2914 pacing ok\n");
    return 0;
}
