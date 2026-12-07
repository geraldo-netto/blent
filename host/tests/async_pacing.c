/* T750: asynchronous activity can wake idle capture but cannot bypass its FPS cap. */
static void t750_async_case(int fps, int delay)
{
    g_capture.fps = fps;
    g_capture.have_mode = 1;
    g_capture.cadence = (capture_cadence_t){0};
    mock_monotonic_ms = 1000;
    mock_grab_calls = 0;
    long long period = capture_period_ns(fps);
    capture_if_due(&g_capture, 1000000000, period);
    mock_monotonic_ms += delay;
    long long now = mock_monotonic_ms * 1000000;
    capture_cadence_wake(&g_capture.cadence);
    long long left = period - (long long)delay * 1000000;
    int wait = left > 0 ? (int)((left + 999999) / 1000000) : 0;
    assert(capture_poll_timeout(&g_capture) == wait);
    capture_if_due(&g_capture, now, period);
    assert(mock_grab_calls == (wait ? 1 : 2));
    capture_if_due(&g_capture, now + wait * 1000000LL, period);
    assert(mock_grab_calls == 2);
}

static void test_t750_async(void)
{
    for (int fps = 1; fps <= 240; fps++)
    {
        g_capture.fps = fps;
        int period = (int)((capture_period_ns(g_capture.fps) + 999999) / 1000000);
        const int delays[] = {0, 1, period - 1, period, period + 1, 250};
        for (unsigned i = 0; i < sizeof(delays) / sizeof(delays[0]); i++)
            t750_async_case(fps, delays[i]);
    }
    mock_monotonic_ms = -1;
    mock_grab_calls = -1;
    t623_request_calls = -1;
}
