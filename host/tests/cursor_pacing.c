/* T2913: FIFO cursor frames are converted at the publication deadline, not
 * once per dispatched cursor batch. Damage is recorded by every batch; the
 * conversion that follows a burst carries the last position. An injected clock
 * drives the production dispatch and capture tick. */
static const long long t2913_start_ns = 3000000000LL;
static int t2913_x;
static long long t2913_period;

static void t2913_move(struct evdi_event_context *events)
{
    events->cursor_move_handler((struct evdi_cursor_move){.x = t2913_x, .y = 4}, events->user_data);
}

/* One event-loop iteration woken by one cursor batch. */
static void t2913_batch(long long now_ns, int x)
{
    struct evdi_event_context events = {.user_data = &g_capture, .cursor_move_handler = on_cursor_move};
    struct pollfd fds[2] = {{.revents = POLLIN}, {.fd = -1}};
    mock_monotonic_ns = now_ns;
    t2913_x = x;
    dispatch_capture_events(g_capture.handle, &events, fds, 1);
    assert(capture_tick(&g_capture, t2913_period, 0));
}

/* One iteration woken by a deadline alone. */
static void t2913_timeout(long long now_ns)
{
    mock_monotonic_ns = now_ns;
    assert(capture_tick(&g_capture, t2913_period, 0));
}

static long long t2913_wait(void)
{
    long long now = monotonic_ns();
    return publication_wait_ns(&g_capture, now, capture_wait_ns(&g_capture, now));
}

static void t2913_begin(void)
{
    g_frames = (frame_exchange_t)FRAME_EXCHANGE_INITIALIZER;
    g_capture = (capture_context_t)CAPTURE_INITIALIZER(&g_frames, &g_conversion, &g_running);
    frame_exchange_init(&g_frames);
    g_running = 1;
    t2913_period = capture_period_ns(g_capture.fps);
    mock_monotonic_ns = t2913_start_ns;
    mock_grab_calls = 0;
    dispatch_fixture = t2913_move;
    on_mode_changed((struct evdi_mode){8, 8, 60, 32, 0x34325258}, &g_capture);
    memset(g_capture.framebuffer, 0, (size_t)g_capture.fb_size);
    mark_all_dirty(&g_capture);
    struct evdi_cursor_set event = {.enabled = 1, .width = 1, .height = 1, .stride = 4,
                                    .buffer_length = 4, .pixel_format = 0x34325241};
    event.buffer = malloc(4);
    assert(event.buffer);
    *event.buffer = 0xffffffff;
    /* A direct cursor callback publishes at the start instant. */
    on_cursor_set(event, &g_capture);
    assert(g_frames.latest_valid);
    g_capture.cadence.next_request_ns = t2913_start_ns + t2913_period;
    t2519_conversions = 0;
}

static void t2913_end(void)
{
    dispatch_fixture = NULL;
    on_cursor_set((struct evdi_cursor_set){0}, &g_capture);
    mock_monotonic_ns = -1;
    mock_grab_calls = -1;
    assert(retire_mode_buffers(&g_capture));
    t497_free_capture();
}

/* The latest frame shows the white cursor at one position on a black row. */
static void t2913_delivered(int x, long long moved_ns)
{
    assert(g_frames.latest_valid && g_frames.latest.grabbed_us == moved_ns / 1000);
    for (int column = 0; column < 8; column++)
        assert(g_frames.latest.data[4 * 8 + column] == (column == x ? 235 : 16) &&
               "T2913: the delivered frame must show the last cursor position");
}

/* Sixteen batches inside the frame period of the previous publication. */
static void t2913_burst(void)
{
    enum { BATCHES = 16 };
    t2913_begin();
    long long moved = 0;
    for (int batch = 0; batch < BATCHES; batch++)
    {
        moved = t2913_start_ns + 1000000 + batch * 500000LL;
        t2913_batch(moved, (batch * 3 + 1) % 8);
        assert(g_capture.cursor.x == (batch * 3 + 1) % 8);
    }
    fprintf(stderr, "T2913 burst batches=%d conversions=%u\n", BATCHES, t2519_conversions);
    assert(t2519_conversions == 0 && "T2913: a cursor batch was converted before the publication deadline");
    assert(g_capture.publication.pending);
    long long deadline = t2913_start_ns + t2913_period;
    assert(t2913_wait() == deadline - moved && deadline - moved <= t2913_period);
    t2913_timeout(deadline - 1);
    assert(t2519_conversions == 0);
    t2913_timeout(deadline);
    assert(t2519_conversions == 1 && !g_capture.publication.pending);
    t2913_delivered(6, moved);
    /* Nothing is pending: later deadlines convert nothing and add no wake. */
    assert(t2913_wait() == t2913_period);
    t2913_timeout(deadline + t2913_period);
    assert(t2519_conversions == 1);
    /* A move after an idle period is converted by its own iteration. */
    moved = deadline + 4 * t2913_period + 3000000;
    t2913_batch(moved, 2);
    assert(t2519_conversions == 2 && !g_capture.publication.pending);
    t2913_delivered(2, moved);
    t2913_end();
}

/* One batch per millisecond for a second: one conversion per read period. */
static void t2913_pointer_rate(void)
{
    enum { BATCHES = 1000 };
    t2913_begin();
    long long begin = t2913_start_ns + 10 * t2913_period + 250000, moved = 0;
    for (int batch = 0; batch < BATCHES; batch++)
    {
        moved = begin + batch * 1000000LL;
        t2913_batch(moved, batch % 8);
    }
    long long window = BATCHES * 1000000LL;
    fprintf(stderr, "T2913 pointer-rate batches=%d conversions=%u window_ns=%lld\n", BATCHES,
            t2519_conversions, window);
    assert(t2519_conversions <= window / t2913_period + 1 && "T2913: more conversions than frame periods");
    assert(t2519_conversions >= window / t2913_period - 1 && "T2913: cursor frames starved");
    /* The last position follows within one period of its batch. */
    unsigned before = t2519_conversions;
    long long wait = t2913_wait();
    assert(g_capture.publication.pending && wait > 0 && wait <= t2913_period);
    t2913_timeout(moved + wait);
    assert(t2519_conversions == before + 1);
    t2913_delivered((BATCHES - 1) % 8, moved);
    t2913_end();
}

/* Without a FIFO reader the deferred frame is dropped once; nothing spins. */
static void t2913_no_reader(void)
{
    t2913_begin();
    assert(frame_exchange_enable_demand(&g_frames));
    long long moved = t2913_start_ns + 1000000;
    t2913_batch(moved, 5);
    assert(g_capture.publication.pending && t2519_conversions == 0);
    t2913_timeout(t2913_start_ns + t2913_period);
    assert(!g_capture.publication.pending && t2519_conversions == 0);
    assert(t2913_wait() == t2913_period);
    t2913_end();
}

static void test_t2913_cursor_pacing(void)
{
    t2913_burst();
    t2913_pointer_rate();
    t2913_no_reader();
}
