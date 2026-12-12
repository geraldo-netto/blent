#include "capture_stats.h"
#include <stdio.h>
#include <stdlib.h>

static int compare_latency(const void *a, const void *b)
{
    long long x = *(const long long *)a, y = *(const long long *)b;
    return (x > y) - (x < y);
}

/* Empirical inverse-CDF rank: first sorted sample whose cumulative fraction
 * reaches the requested percentage. Input bounds fund the integer arithmetic. */
static int latency_rank(size_t count, unsigned percentile)
{
    if (count == 0 || count > LAT_SAMPLES || percentile == 0 || percentile > 100)
        return -1;
    return (int)((count * percentile + 99) / 100) - 1;
}

/* Capture-side latency: grab → convert → into the encoder's FIFO. */
static void report_latency(frame_exchange_t *frames)
{
    long long snapshot[LAT_SAMPLES];
    size_t omitted = 0;
    int n = (int)frame_exchange_latency_take(frames, snapshot, LAT_SAMPLES, &omitted);
    /* Make the snapshot contract explicit before quantile indexing, including
     * non-LTO builds where the producer's capacity bound is not visible. */
    if (n > 0 && n <= LAT_SAMPLES)
    {
        qsort(snapshot, (size_t)n, sizeof(*snapshot), compare_latency);
        fprintf(stderr,
                "[evdi-helper] capture→fifo p50 %.1fms p95 %.1fms (first %d samples; cap %d per report) omitted=%zu\n",
                snapshot[latency_rank((size_t)n, 50)] / 1000.0,
                snapshot[latency_rank((size_t)n, 95)] / 1000.0, n, LAT_SAMPLES, omitted);
    }
}

void capture_stats_begin(capture_stats_t *stats, long long now_ms)
{
    stats->last_report_ms = now_ms;
    stats->reported_grab_count = 0;
}

void capture_stats_record(capture_stats_t *stats, long long grab_us, int has_damage)
{
    stats->grab_sum_us += grab_us;
    stats->grab_n++;
    if (has_damage)
        stats->grab_count++;
    else
        stats->empty_n++;
}

void capture_stats_report(capture_stats_t *stats, frame_exchange_t *frames, long long now_ms,
                          int have_mode, int dpms_on)
{
    if (now_ms - stats->last_report_ms < 5000)
        return;
    double elapsed = (now_ms - stats->last_report_ms) / 1000.0;
    long long grabs = stats->grab_count - stats->reported_grab_count;
    fprintf(stderr, "[evdi-helper] %.1f grabs/s (total %lld), mode:%d dpms:%d\n",
            grabs / elapsed, stats->grab_count, have_mode, dpms_on);
    fprintf(stderr, "[evdi-helper] cycle: grab avg %.1fms (%d reads, %d empty)\n",
            stats->grab_n ? stats->grab_sum_us / 1000.0 / stats->grab_n : 0.0,
            stats->grab_n, stats->empty_n);
    stats->grab_sum_us = 0;
    stats->grab_n = 0;
    stats->empty_n = 0;

    report_latency(frames);
    stats->reported_grab_count = stats->grab_count;
    stats->last_report_ms = now_ms;
}
