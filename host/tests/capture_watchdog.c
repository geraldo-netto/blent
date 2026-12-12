/* Lost or absent notifications must not prevent a later dirty frame. */
static void test_t623(void)
{
    frame_exchange_init(&g_frames);
    mock_monotonic_ms = 1000;
    on_mode_changed((struct evdi_mode){8, 8, 60, 32, 0x34325258}, &g_capture);
    t752_grabs = 1;
    capture_if_due(&g_capture, 1000000000, 16000000);
    capture_if_due(&g_capture, 1250000000, 16000000);
    assert(g_capture.stats.grab_n == 2 && g_capture.stats.grab_count == 0);
    t752_rects[0] = (struct evdi_rect){0, 0, 8, 8};
    t752_count = 1;
    capture_if_due(&g_capture, 1499000000, 16000000);
    assert(g_capture.stats.grab_n == 2);
    capture_if_due(&g_capture, 1500000000, 16000000);
    capture_if_due(&g_capture, 1500000000, 16000000);
    assert(g_capture.stats.grab_n == 3 && g_capture.stats.grab_count == 1);
    assert(!g_capture.cadence.idle_until_ns);
    assert(retire_mode_buffers(&g_capture));
    t497_free_capture();
}

/* T1607: consecutive empty reads back off. Recovery uses no ready callback. */
static void test_t1607_empty_watchdog(void)
{
    g_capture.have_mode = 1;
    mock_grab_calls = 0;
    capture_if_due(&g_capture, 1000000000, 16000000);
    capture_if_due(&g_capture, 1250000000, 16000000);
    assert(g_capture.cadence.idle_delay_ms == 250);
    capture_if_due(&g_capture, 1500000000, 16000000);
    assert(g_capture.cadence.idle_delay_ms == 500);
    capture_if_due(&g_capture, 2000000000, 16000000);
    assert(mock_grab_calls == 4 && g_capture.cadence.idle_delay_ms == 1000);
    for (int step = 0; step < 60; step++)
    {
        long long due = (3LL + step) * 1000000000;
        capture_if_due(&g_capture, due - 1, 16000000);
        assert(mock_grab_calls == 4 + step);
        capture_if_due(&g_capture, due, 16000000);
        assert(mock_grab_calls == 5 + step);
    }
}

/* T2025: no timers may grab or rearm an outstanding native request. */
static void test_t2025_quiet_capture(void)
{
    capture_stats_begin(&g_capture.stats, 1000);
    g_capture.have_mode = 1;
    t623_request_calls = 0;
    mock_grab_calls = 0;
    for (mock_monotonic_ms = 1000; mock_monotonic_ms <= 4100; mock_monotonic_ms++)
    {
        assert(capture_tick(&g_capture, 16666667, 0));
        if (t623_request_calls)
        {
            assert(mock_grab_calls == 0 && "T2025: GRABPIX before native readiness");
            assert(t623_request_calls == 1 && "T2025: duplicate native request");
        }
    }
    assert(t623_request_calls == 0 && mock_grab_calls > 0);
}
