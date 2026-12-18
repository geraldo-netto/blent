/* T1119: native request validation and bounded rechecks; no EVDI device. */
static void t1119_request(const char *path, int source, long long expiry, int interval)
{
    struct stat identity;
    assert(fstat(source, &identity) == 0);
    char text[160];
    int count = snprintf(text, sizeof(text), "%ju %ju 1 %lld %d\n", (uintmax_t)identity.st_dev,
                         (uintmax_t)identity.st_ino, expiry, interval);
    assert(count > 0);
    assert((size_t)count < sizeof(text));
    t492_publish(path, text, (size_t)count);
}

static void test_t1119_interval(void)
{
    char path[] = "/tmp/blent-t1119-value-XXXXXX";
    int file = mkstemp(path);
    assert(file >= 0);
    assert(close(file) == 0);
    int ends[2];
    assert(pipe(ends) == 0);
    g_fifo.fd = ends[1];
    g_writer.idle_control = path;
    mock_monotonic_ms = 1000;
    frame_exchange_init(&g_frames);
    writer_state_t state = {.idle = IDLE_CONTROL_READER_INITIALIZER};
    assert(idle_control_begin(&state.idle, path));
    const int intervals[] = {500, 1000};
    for (unsigned index = 0; index < sizeof(intervals) / sizeof(intervals[0]); index++)
    {
        int interval = intervals[index];
        t1119_request(path, ends[1], 2500, interval);
        mock_monotonic_ms = 1000;
        assert(writer_idle_ms(&g_writer, &state.idle) == interval &&
               "T1119: sparse advice rejected");
        state.last_write_ms = 1000;
        mock_monotonic_ms = 1000 + interval - 1;
        assert(!writer_frame_due(&g_writer, &state, 0));
        mock_monotonic_ms++;
        assert(writer_frame_due(&g_writer, &state, 0));
        assert(writer_frame_due(&g_writer, &state, 1));
    }
    assert(pthread_cond_destroy(&g_frames.ready) == 0);
    mock_monotonic_ms = 2500;
    assert(writer_idle_ms(&g_writer, &state.idle) == 200);
    assert(unlink(path) == 0);
    assert(writer_idle_ms(&g_writer, &state.idle) == 200);
    assert(close(ends[0]) == 0);
    assert(close(ends[1]) == 0);
    g_fifo.fd = -1;
    g_writer.idle_control = NULL;
    idle_control_end(&state.idle);
    mock_monotonic_ms = -1;
}

static void t1119_recheck(int interval)
{
    char path[] = "/tmp/blent-t1119-wait-XXXXXX";
    int file = mkstemp(path);
    assert(file >= 0);
    assert(close(file) == 0);
    int ends[2];
    assert(pipe(ends) == 0);
    g_fifo.fd = ends[1];
    g_writer.idle_control = path;
    writer_state_t state = {.frame = {.generation = UINT_MAX},
                            .idle = IDLE_CONTROL_READER_INITIALIZER};
    assert(idle_control_begin(&state.idle, path));
    t1119_request(path, ends[1], 2500, interval);
    frame_exchange_init(&g_frames);
    frame_exchange_resize(&g_frames, 4, 4);
    assert(frame_exchange_allocated(&g_frames));
    memset(g_frames.fill.data, 42, (size_t)g_frames.size);
    g_frames.buffers_ready = 1;
    frame_exchange_publish(&g_frames, 0, g_frames.generation);
    g_running = 1;
    mock_monotonic_ms = 1000;
    assert(writer_idle_ms(&g_writer, &state.idle) == interval);
    int size, fresh;
    assert(claim_writer_frame(&g_writer, &state, &size, &fresh) == 1);
    assert(fresh);
    assert(writer_frame_due(&g_writer, &state, fresh));
    write_writer_frame(&g_writer, &state, size, fresh);
    /* Exercise accepted sparse advice after this original reader's admission.
     * The independent observer requires the same 1200 ms check and stops it. */
    t405_check_idle_wait = 1;
    assert(claim_writer_frame(&g_writer, &state, &size, &fresh) == -1);
    idle_control_end(&state.idle);
    assert(t405_idle_wait_seen == 1);
    assert(!g_frames.writer_busy);
    unsigned char data[24];
    assert(read(ends[0], data, sizeof(data)) == sizeof(data));
    assert(data[0] == 42 && data[23] == 42);
    frame_exchange_free(&g_frames);
    assert(pthread_cond_destroy(&g_frames.ready) == 0);
    mock_monotonic_ms = -1;
    assert(unlink(path) == 0);
    assert(close(ends[0]) == 0);
    assert(close(ends[1]) == 0);
    g_fifo.fd = -1;
    g_writer.idle_control = NULL;
}

/* T2520: model a publication during the timed condition wait, when its
 * mutex is released. The publisher must find no lease to retire. */
static int t2520_publish(const struct timespec *deadline)
{
    long long due = (long long)deadline->tv_sec * 1000 + deadline->tv_nsec / 1000000;
    assert(due == mock_monotonic_ms + 16);
    assert(!g_frames.writer_busy);
    pthread_mutex_unlock(&g_frames.mutex);
    for (int i = 1; i <= 3; i++)
    {
        memset(g_frames.fill.data, 19 + i, (size_t)g_frames.size);
        frame_exchange_publish(&g_frames, (mock_monotonic_ms + 5 * i) * 1000, g_frames.generation);
    }
    mock_monotonic_ms = due;
    pthread_mutex_lock(&g_frames.mutex);
    return ETIMEDOUT;
}

static void test_t2520_deadline(void)
{
    frame_exchange_init(&g_frames);
    frame_exchange_resize(&g_frames, 4, 4);
    assert(frame_exchange_allocated(&g_frames));
    frame_exchange_set_ready(&g_frames, 1);
    writer_state_t state = {.period_ns = 16000000};
    g_running = 1;
    mock_monotonic_ms = 1000;
    t1120_wait_observer = t2520_publish;
    for (int burst = 0; burst < 32; burst++)
    {
        memset(g_frames.fill.data, 11, (size_t)g_frames.size);
        frame_exchange_publish(&g_frames, monotonic_us(), g_frames.generation);
        pace_writer(&state);
        int size, fresh;
        assert(claim_writer_frame(&g_writer, &state, &size, &fresh) == 1);
        assert(fresh && size == 24 && state.lease.data[0] == 22);
        assert(monotonic_us() - state.lease.grabbed_us == 1000);
        frame_exchange_release(&g_frames);
    }
    t1120_wait_observer = NULL;
    mock_monotonic_ms = -1;
    frame_exchange_free(&g_frames);
    assert(pthread_cond_destroy(&g_frames.ready) == 0);
}

static void test_t1119_recheck(void)
{
    t1119_recheck(500);
}

static void test_t1119_one_second_recheck(void)
{
    t1119_recheck(1000);
}
