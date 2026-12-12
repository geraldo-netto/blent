#ifndef BLENT_CAPTURE_STATS_H
#define BLENT_CAPTURE_STATS_H

#include "frame_exchange.h"

/* Owned by the capture event loop. Reports copy and drain a bounded snapshot
 * from the exchange without retaining a reference to its sample storage. */
typedef struct
{
    long long last_report_ms;
    long long reported_grab_count;
    long long grab_count;
    long long grab_sum_us;
    int grab_n;
    int empty_n;
} capture_stats_t;

void capture_stats_begin(capture_stats_t *stats, long long now_ms);
void capture_stats_record(capture_stats_t *stats, long long grab_us, int has_damage);
void capture_stats_report(capture_stats_t *stats, frame_exchange_t *frames, long long now_ms,
                          int have_mode, int dpms_on);

#endif
