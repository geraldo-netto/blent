/* T1689: independently count native requests over a half-open ten-second window. */
static void t1689_window(int fps)
{
    g_capture.fps = fps;
    frame_exchange_init(&g_frames);
    on_mode_changed((struct evdi_mode){8, 8, 60, 32, 0x34325258}, &g_capture);
    t752_grabs = 1;
    t752_count = 1;
    t752_rects[0] = (struct evdi_rect){0, 0, 8, 8};
    g_capture.cadence.next_request_ns = 0;
    mock_grab_calls = 0;
    t623_request_calls = 0;
    long long period = capture_period_ns(g_capture.fps);
    for (int elapsed = 0; elapsed < 10000; elapsed++)
    {
        mock_monotonic_ms = 1000 + elapsed;
        capture_if_due(&g_capture, mock_monotonic_ms * 1000000, period);
    }
    fprintf(stderr, "T1689 fps=%d requests=%d window_ms=10000\n", fps, g_capture.stats.grab_n);
    assert(g_capture.stats.grab_n == fps * 10 && "T1689 request cadence drifted below configured FPS");
    assert(t623_request_calls == 0);
    mock_grab_calls = -1;
    t623_request_calls = -1;
    mock_monotonic_ms = -1;
    assert(retire_mode_buffers(&g_capture));
    t497_free_capture();
}

static void test_t1689_sixty(void)
{
    t1689_window(60);
}

static void test_t1689_ninety(void)
{
    t1689_window(90);
}

static void t1689_no_catchup_burst(void)
{
    g_capture.have_mode = 1;
    g_capture.cadence.next_request_ns = 1000000000;
    mock_monotonic_ns = 100000000000;
    mock_grab_calls = 0;
    t623_request_calls = 0;
    for (int retry = 0; retry < 100; retry++)
        capture_if_due(&g_capture, mock_monotonic_ns, 16666667);
    assert(t623_request_calls == 0 && mock_grab_calls == 1);
    mock_monotonic_ns = -1;
    mock_grab_calls = -1;
    t623_request_calls = -1;
}

static void test_t1689_boundaries(void)
{
    t1689_no_catchup_burst();
}
