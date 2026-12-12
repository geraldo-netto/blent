/* T1690: bounded samples are not an all-frame latency distribution. */
static void test_t1690_sample_window(void)
{
    capture_stats_begin(&g_capture.stats, 0);
    capture_stats_report(&g_capture.stats, &g_frames, 5000, g_capture.have_mode, g_capture.dpms_on);
    for (int sample = 0; sample < 300; sample++)
        frame_exchange_latency_add(&g_frames, sample * 1000);
    capture_stats_report(&g_capture.stats, &g_frames, 9999, g_capture.have_mode, g_capture.dpms_on);
    assert(g_frames.latency_count == LAT_SAMPLES);
    capture_stats_report(&g_capture.stats, &g_frames, 10000, g_capture.have_mode, g_capture.dpms_on);
    assert(g_frames.latency_count == 0);
    frame_exchange_latency_add(&g_frames, 7000);
    frame_exchange_latency_add(&g_frames, 8000);
    capture_stats_report(&g_capture.stats, &g_frames, 15000, g_capture.have_mode, g_capture.dpms_on);
    assert(g_frames.latency_count == 0);
}

static int t1692_expected_rank(size_t count, unsigned percentile)
{
    if (count == 0 || count > 256 || percentile == 0 || percentile > 100)
        return -1;
    for (size_t rank = 0; rank < count; rank++)
    {
        if ((rank + 1) * 100 >= count * percentile)
            return (int)rank;
    }
    assert(0 && "T1692 invalid independent quantile oracle");
    return -1;
}

static void test_t1692_ranks(void)
{
    for (size_t count = 0; count <= 258; count++)
    {
        int previous = -1;
        for (unsigned percentile = 0; percentile <= 101; percentile++)
        {
            int rank = latency_rank(count, percentile);
            assert(rank == t1692_expected_rank(count, percentile));
            if (rank >= 0)
            {
                assert(rank >= previous && rank < (int)count);
                previous = rank;
            }
        }
    }
    assert(latency_rank(SIZE_MAX, 50) == -1);
    assert(latency_rank(1, UINT_MAX) == -1);
}
