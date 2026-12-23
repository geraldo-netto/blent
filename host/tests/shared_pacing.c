/* T2911: shared-ring publication follows the absolute dirty-read phase.
 * An injected clock drives the production capture tick. A frame grabbed by a
 * read tick must be published by that tick, however the tick's lateness
 * compares with the previous one, while pointer-rate updates and idle or late
 * periods can neither exceed the configured rate nor publish back to back. */
enum { T2911_TICKS = 600 };
static const long long t2911_start_ns = 5000000000LL;

typedef struct
{
    raw_ring_t ring;
    int peer;
    long long period;
    long long last_ns;
    long long min_gap_ns;
    int published;
} t2911_fixture;

static void t2911_begin(t2911_fixture *f, int fps)
{
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK, 0, pair) == 0);
    *f = (t2911_fixture){.ring = RAW_RING_INITIALIZER, .peer = pair[1], .period = capture_period_ns(fps),
                         .last_ns = t2911_start_ns, .min_gap_ns = LLONG_MAX};
    assert(raw_ring_init(&f->ring, pair[0]));
    g_frames = (frame_exchange_t)FRAME_EXCHANGE_INITIALIZER;
    g_capture = (capture_context_t)CAPTURE_INITIALIZER(&g_frames, &g_conversion, &g_running);
    frame_exchange_init(&g_frames);
    g_capture.raw_ring = &f->ring;
    g_capture.fps = fps;
    g_running = 1;
    mock_monotonic_ns = t2911_start_ns;
    on_mode_changed((struct evdi_mode){64, 64, 60, 32, 0x34325258}, &g_capture);
    raw_ring_t hello = f->ring;
    hello.nonce = 2911;
    t418_control(&hello, f->peer, 4);
    /* The mode frame is published at the start instant. */
    assert(service_shared_capture(&g_capture, POLLIN) && f->ring.sequence == 1);
    t418_drain(f->peer);
    t752_grabs = 1;
    t752_count = 1;
    t752_rects[0] = (struct evdi_rect){0, 0, 8, 8};
}

static void t2911_end(t2911_fixture *f)
{
    t752_grabs = 0;
    mock_monotonic_ns = -1;
    g_capture.raw_ring = NULL;
    raw_ring_close(&f->ring);
    close(f->peer);
    free(g_capture.framebuffer);
    g_capture.framebuffer = NULL;
    frame_exchange_free(&g_frames);
    pthread_mutex_destroy(&g_frames.mutex);
}

static void t2911_slots(t2911_fixture *f, uint32_t state)
{
    for (uint32_t slot = 0; slot < RAW_SLOTS; slot++)
        atomic_store_explicit(fixture_slot_state(&f->ring, slot), state, memory_order_release);
}

/* One event-loop iteration at an injected instant; the consumer has released
 * every slot. Returns the publications made by this iteration. */
static int t2911_wake(t2911_fixture *f, long long now_ns)
{
    t2911_slots(f, RAW_FREE);
    mock_monotonic_ns = now_ns;
    uint64_t before = f->ring.sequence;
    assert(capture_tick(&g_capture, f->period, 0));
    t418_drain(f->peer);
    int count = (int)(f->ring.sequence - before);
    assert(count <= 1 && "T2911: one iteration publishes at most once");
    if (count)
    {
        if (now_ns - f->last_ns < f->min_gap_ns)
            f->min_gap_ns = now_ns - f->last_ns;
        f->last_ns = now_ns;
        f->published++;
    }
    return count;
}

static long long t2911_wait_ns(void)
{
    return shared_poll_timeout(&g_capture, 1000) * 1000000LL;
}

/* Sub-millisecond lateness, alternately earlier and later than the previous
 * tick, followed by a bounded pseudo-random sequence. */
static long long t2911_jitter(int tick, unsigned *seed)
{
    static const long long pattern[] = {900000, 20000, 950000, 0, 400000, 399999, 1, 949999};
    if (tick < 8)
        return pattern[tick];
    *seed = *seed * 1103515245u + 12345u;
    return (*seed >> 8) % 950001;
}

static void t2911_jittered(int fps)
{
    t2911_fixture f;
    t2911_begin(&f, fps);
    long long base = t2911_start_ns + f.period;
    g_capture.cadence.next_request_ns = base;
    unsigned seed = 2911u + (unsigned)fps;
    int earlier = 0;
    long long previous = 0;
    for (int tick = 0; tick < T2911_TICKS; tick++)
    {
        long long jitter = t2911_jitter(tick, &seed);
        earlier += jitter < previous;
        previous = jitter;
        int count = t2911_wake(&f, base + tick * f.period + jitter);
        assert(count == 1 && "T2911: a damaged read tick must publish in that tick");
        assert(!g_capture.publication.pending);
    }
    fprintf(stderr, "T2911 fps=%d ticks=%d earlier=%d published=%d min_gap_ns=%lld\n", fps, T2911_TICKS,
            earlier, f.published, f.min_gap_ns);
    assert(earlier > T2911_TICKS / 4 && f.published == T2911_TICKS);
    assert(f.min_gap_ns >= f.period - f.period / 4 && "T2911: publications closer than 3/4 period");
    t2911_end(&f);
}

/* Publish a frame the tick could not, on the publication deadline alone. */
static void t2911_second_wake(t2911_fixture *f, long long next_tick_ns)
{
    long long wait = t2911_wait_ns();
    assert(wait > 0 && mock_monotonic_ns + wait < next_tick_ns && "T2911: frame merged into the next read");
    assert(t2911_wake(f, mock_monotonic_ns + wait) == 1);
}

/* One read arrives most of a period late. Later frames may not stay displaced. */
static void t2911_late_tick(int fps)
{
    enum { TICKS = 40, LATE = 10 };
    t2911_fixture f;
    t2911_begin(&f, fps);
    long long base = t2911_start_ns + f.period;
    g_capture.cadence.next_request_ns = base;
    int last_second_wake = -1;
    for (int tick = 0; tick <= TICKS; tick++)
    {
        long long grid = base + tick * f.period;
        long long late = tick == LATE ? f.period * 6 / 10 : 200000;
        if (t2911_wake(&f, grid + late))
            continue;
        last_second_wake = tick;
        t2911_second_wake(&f, grid + f.period);
    }
    fprintf(stderr, "T2911 fps=%d late tick=%d last_second_wake=%d min_gap_ns=%lld\n", fps, LATE,
            last_second_wake, f.min_gap_ns);
    assert(f.published == TICKS + 1 && "T2911: every damaged read is published once");
    assert(last_second_wake <= LATE + 3 && "T2911: publication stayed displaced from the read phase");
    assert(f.min_gap_ns >= f.period - f.period / 4);
    t2911_end(&f);
}

static long long t2911_grab_ns;
static void t2911_slow_grab(evdi_handle handle, struct evdi_rect *rects, int *count)
{
    (void)handle;
    mock_monotonic_ns += t2911_grab_ns;
    t2911_grab_ns = 0;
    rects[0] = (struct evdi_rect){0, 0, 8, 8};
    *count = 1;
}

/* A grab that ends after the following read deadline publishes in that
 * deadline's slot. The overdue read then waits for the next slot, where one
 * publication carries both grabs; the phase is not displaced afterwards. */
static void t2911_spill(int fps)
{
    enum { TICKS = 20, SLOW = 5 };
    t2911_fixture f;
    t2911_begin(&f, fps);
    long long base = t2911_start_ns + f.period;
    g_capture.cadence.next_request_ns = base;
    t1185_grab_observer = t2911_slow_grab;
    for (int tick = 0; tick < SLOW; tick++)
        assert(t2911_wake(&f, base + tick * f.period + 200000) == 1);
    t2911_slots(&f, RAW_FREE);
    mock_monotonic_ns = base + SLOW * f.period + f.period * 9 / 10;
    t2911_grab_ns = f.period * 2 / 10;
    assert(capture_tick(&g_capture, f.period, 0) && f.ring.sequence == SLOW + 2);
    long long spilled = mock_monotonic_ns;
    assert(spilled > base + (SLOW + 1) * f.period);
    /* The read of the used slot is overdue and grabs, but cannot publish. */
    assert(t2911_wake(&f, spilled + 1000) == 0 && g_capture.publication.pending);
    assert(g_capture.stats.grab_count == SLOW + 2);
    for (int tick = SLOW + 2; tick < TICKS; tick++)
        assert(t2911_wake(&f, base + tick * f.period + 200000) == 1 && "T2911: phase displaced after a spill");
    assert(f.ring.sequence == TICKS && g_capture.stats.grab_count == TICKS);
    t1185_grab_observer = NULL;
    t2911_end(&f);
}

/* Updates pending at pointer rate after a one-second gap: the gap banks no
 * burst, the rate stays at one publication per read period and none starve. */
static void t2911_pointer_rate(int fps)
{
    const long long step = 250000, window = 2000000000LL;
    t2911_fixture f;
    t2911_begin(&f, fps);
    t752_count = 0;
    long long begin = t2911_start_ns + 1000000000LL + 123457;
    for (long long elapsed = 0; elapsed < window; elapsed += step)
    {
        mock_monotonic_ns = begin + elapsed;
        publish_frame(&g_capture);
        int count = t2911_wake(&f, begin + elapsed);
        assert((elapsed || count == 1) && "T2911: first update after a gap is immediate");
    }
    fprintf(stderr, "T2911 fps=%d pointer-rate published=%d window_ns=%lld min_gap_ns=%lld\n", fps,
            f.published, window, f.min_gap_ns);
    assert(f.published <= window / f.period + 1 && "T2911: publication rate above the configured FPS");
    assert(f.published >= window / f.period - 1 && "T2911: pending updates starved");
    assert(f.min_gap_ns >= f.period - f.period / 4);
    t2911_end(&f);
}

static void t2911_keepalive(void)
{
    t2911_fixture f;
    t2911_begin(&f, 60);
    t752_count = 0;
    assert(shared_poll_timeout(&g_capture, 1000) == 200);
    for (int elapsed = 1; elapsed <= 1000; elapsed++)
    {
        int count = t2911_wake(&f, t2911_start_ns + elapsed * 1000000LL);
        assert(count == (elapsed % 200 == 0) && "T2911: idle keepalive every 200 ms");
    }
    assert(f.published == 5 && f.min_gap_ns == 200000000);
    t2911_end(&f);
}

/* A failed slot acquisition retries after 100 ms unless the ring socket
 * becomes readable; that retry outranks the pending-frame deadline. */
static void t2911_retry(void)
{
    t2911_fixture f;
    t2911_begin(&f, 60);
    long long now = t2911_start_ns + 50000000;
    mock_monotonic_ns = now;
    t2911_slots(&f, RAW_READING);
    publish_frame(&g_capture);
    assert(publish_shared_capture(&g_capture) && g_capture.publication.pending && f.ring.sequence == 1);
    assert(shared_poll_timeout(&g_capture, 1000) == 100);
    /* A lost release hint costs the whole retry interval. */
    t2911_slots(&f, RAW_FREE);
    mock_monotonic_ns = now + 99999999;
    assert(publish_shared_capture(&g_capture) && f.ring.sequence == 1);
    mock_monotonic_ns = now + 100000000;
    assert(publish_shared_capture(&g_capture) && f.ring.sequence == 2);
    assert(!g_capture.publication.pending);
    /* Ring-socket readiness clears the retry at once. */
    now += 150000000;
    mock_monotonic_ns = now;
    t2911_slots(&f, RAW_READING);
    publish_frame(&g_capture);
    assert(publish_shared_capture(&g_capture) && g_capture.publication.pending && f.ring.sequence == 2);
    t2911_slots(&f, RAW_FREE);
    t418_control(&f.ring, f.peer, 3);
    mock_monotonic_ns = now + 1000;
    assert(service_shared_capture(&g_capture, POLLIN) && f.ring.sequence == 3);
    t418_drain(f.peer);
    t2911_end(&f);
}

/* Resume publishes its full frame at once, then paces from that frame. */
static void t2911_resume(void)
{
    t2911_fixture f;
    t2911_begin(&f, 60);
    long long base = t2911_start_ns + f.period;
    g_capture.cadence.next_request_ns = base;
    assert(t2911_wake(&f, base + 300000) == 1);
    long long resumed = base + 301000;
    mock_monotonic_ns = resumed;
    t2911_slots(&f, RAW_FREE);
    resume_capture(&g_capture);
    assert(g_capture.publication.pending);
    assert(publish_shared_capture(&g_capture) && f.ring.sequence == 3 && "T2911: resume frame is immediate");
    publish_frame(&g_capture);
    assert(publish_shared_capture(&g_capture) && f.ring.sequence == 3 && g_capture.publication.pending);
    f.last_ns = resumed;
    assert(t2911_wake(&f, resumed + f.period + 100000) == 1);
    assert(f.min_gap_ns >= f.period);
    t2911_end(&f);
}

static const int t2911_rates[] = {10, 50, 60, 90};

static void test_t2911_jitter(void)
{
    for (unsigned i = 0; i < sizeof(t2911_rates) / sizeof(t2911_rates[0]); i++)
        t2911_jittered(t2911_rates[i]);
}

static void test_t2911_late(void)
{
    for (unsigned i = 0; i < sizeof(t2911_rates) / sizeof(t2911_rates[0]); i++)
    {
        t2911_late_tick(t2911_rates[i]);
        t2911_spill(t2911_rates[i]);
    }
}

static void test_t2911_rate(void)
{
    for (unsigned i = 0; i < sizeof(t2911_rates) / sizeof(t2911_rates[0]); i++)
        t2911_pointer_rate(t2911_rates[i]);
}

static void test_t2911_deadlines(void)
{
    t2911_keepalive();
    t2911_retry();
    t2911_resume();
}
