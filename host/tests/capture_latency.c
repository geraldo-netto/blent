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

static int t2316_reader;
static unsigned char *t2316_drain;
static int t2316_capacity;

static int t2316_writable(struct pollfd *fds, nfds_t count, int timeout)
{
    assert(count == 1 && timeout > 0);
    assert(read(t2316_reader, t2316_drain, t2316_capacity) == t2316_capacity);
    mock_monotonic_ms += 550;
    fds->revents = POLLOUT;
    return 1;
}

static void test_t2316_long_writes(void)
{
    int channel[2];
    assert(pipe2(channel, O_NONBLOCK) == 0);
    t2316_reader = channel[0];
    g_fifo.fd = channel[1];
    t2316_capacity = fcntl(channel[1], F_GETPIPE_SZ);
    assert(t2316_capacity > 0 && t2316_capacity <= INT_MAX / 3);
    int size = 3 * t2316_capacity;
    unsigned char *pixels = calloc(1, size);
    t2316_drain = malloc(t2316_capacity);
    assert(pixels && t2316_drain);
    frame_exchange_init(&g_frames);
    writer_state_t state = {.lease = {.data = pixels, .generation = g_frames.generation, .grabbed_us = 1000000}};
    mock_monotonic_ms = 1000;
    t1185_poll_observer = t2316_writable;
    write_writer_frame(&g_writer, &state, size, 1);
    assert(g_frames.latency_count == 1 && g_frames.latency[0] == 1100000);
    write_writer_frame(&g_writer, &state, size, 0);
    assert(g_frames.latency_count == 1);
    t1185_poll_observer = NULL;
    close(channel[0]);
    close(channel[1]);
    free(t2316_drain);
    free(pixels);
    frame_exchange_latency_add(&g_frames, -1);
    frame_exchange_latency_add(&g_frames, 999999);
    frame_exchange_latency_add(&g_frames, 1000000);
    frame_exchange_latency_add(&g_frames, LLONG_MAX);
    assert(g_frames.latency_count == 4);
    assert(g_frames.latency[1] == 999999);
    assert(g_frames.latency[2] == 1000000);
    assert(g_frames.latency[3] == LLONG_MAX);
    report_latency(&g_frames);
    pthread_cond_destroy(&g_frames.ready);
}
