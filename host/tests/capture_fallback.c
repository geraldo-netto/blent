/* T1688: activity at each frame deadline cannot cause an extra read. */
static void test_t1688_regular_grabs(void)
{
    g_capture.have_mode = 1;
    mock_grab_calls = 0;
    for (int step = 1; step <= 240; step++)
    {
        mock_monotonic_ms = 1000 + step * 17;
        long long now = mock_monotonic_ms * 1000000;
        capture_cadence_wake(&g_capture.cadence);
        capture_if_due(&g_capture, now, 17000000);
        capture_if_due(&g_capture, now, 17000000);
        assert(mock_grab_calls == step);
        assert(g_capture.cadence.last_fallback_grab_ms == mock_monotonic_ms);
    }
    mock_monotonic_ms += 1000;
    capture_if_due(&g_capture, mock_monotonic_ms * 1000000, 17000000);
    assert(mock_grab_calls == 241);
}
