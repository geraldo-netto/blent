/* T2912: the capture loop hands the kernel its nanosecond deadline instead of
 * a timeout rounded up to whole milliseconds. Each case runs one iteration of
 * the production loop against the injected clock and wait. */
static int t2912_stop(struct pollfd *fds, nfds_t count, int timeout_ms)
{
    (void)timeout_ms;
    for (nfds_t index = 0; index < count; index++)
        fds[index].revents = 0;
    g_running = 0;
    return 0;
}

static long long t2912_iteration(void)
{
    struct evdi_device_context device = {.fd = -1};
    g_running = 1;
    mock_ppoll_calls = 0;
    mock_ppoll_ns = -1;
    t1185_poll_observer = t2912_stop;
    assert(capture_run(&g_capture, &device) == 0);
    t1185_poll_observer = NULL;
    assert(mock_ppoll_calls == 1 && "T2912: the capture wait lost its nanosecond deadline");
    return mock_ppoll_ns;
}

static void t2912_read_deadlines(void)
{
    const long long now = 7000000000LL;
    frame_exchange_init(&g_frames);
    on_mode_changed((struct evdi_mode){8, 8, 60, 32, 0x34325258}, &g_capture);
    mock_monotonic_ns = now;
    mock_grab_calls = 0;
    t623_request_calls = 0;
    const long long remainders[] = {1, 300000, 999999, 1000001, 16666667, 999999999, 1000000001};
    for (unsigned i = 0; i < sizeof(remainders) / sizeof(remainders[0]); i++)
    {
        g_capture.cadence = (capture_cadence_t){.next_request_ns = now + remainders[i]};
        assert(t2912_iteration() == remainders[i] && "T2912: read deadline was rounded");
        g_capture.cadence = (capture_cadence_t){.next_request_ns = now - 1, .idle_until_ns = now + remainders[i]};
        assert(t2912_iteration() == remainders[i] && "T2912: idle deadline was rounded");
    }
    assert(mock_grab_calls == 0);
    const long long overdue[] = {0, 1, 1000000, now};
    for (unsigned i = 0; i < sizeof(overdue) / sizeof(overdue[0]); i++)
    {
        g_capture.cadence = (capture_cadence_t){.next_request_ns = now - overdue[i]};
        assert(t2912_iteration() == 0 && "T2912: an overdue read must not wait");
    }
    assert(mock_grab_calls == 4);
    /* Capture without a mode keeps its 100 ms notification fallback. */
    g_capture.have_mode = 0;
    assert(t2912_iteration() == 100000000);
    g_capture.have_mode = 1;
    mock_grab_calls = -1;
    t623_request_calls = -1;
    mock_monotonic_ns = -1;
    assert(retire_mode_buffers(&g_capture));
    t497_free_capture();
}

static void t2912_publication_deadlines(void)
{
    t2911_fixture f;
    t2911_begin(&f, 60);
    t752_count = 0;
    long long now = t2911_start_ns + 12000000;
    mock_monotonic_ns = now;
    /* The read is three periods away; the pending frame is due at the first. */
    g_capture.cadence.next_request_ns = t2911_start_ns + 3 * f.period;
    g_capture.publication.pending = 1;
    assert(t2912_iteration() == f.period - 12000000 && "T2912: publication deadline was rounded");
    assert(f.ring.sequence == 1);
    /* Without a pending frame the nearer read deadline bounds the wait. */
    g_capture.publication.pending = 0;
    assert(t2912_iteration() == 3 * f.period - 12000000);
    g_capture.cadence.next_request_ns = t2911_start_ns + 30 * f.period;
    assert(t2912_iteration() == 188000000);
    /* An overdue frame keeps the 1 ms recheck and is published by this iteration. */
    g_capture.publication.pending = 1;
    mock_monotonic_ns = t2911_start_ns + 20000000;
    assert(t2912_iteration() == 1000000 && f.ring.sequence == 2);
    t2911_end(&f);
}

static void test_t2912_nanosecond_wait(void)
{
    t2912_read_deadlines();
    t2912_publication_deadlines();
}
