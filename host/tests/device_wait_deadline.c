/* T2942: the device wait is an elapsed-time bound, however slow each failing
 * open is. The clock is simulated, so no case really waits. */
static void t2942_wait(const char *root, int open_ms, int timeout_ms)
{
    const long long start = 5000;
    int index = -1;
    mock_monotonic_ms = start;
    mock_open_ms = open_ms;
    mock_open_calls = 0;
    assert(wait_for_available_device(root, timeout_ms, &g_running, &index) == EVDI_INVALID_HANDLE);
    long long elapsed = mock_monotonic_ms - start;
    fprintf(stderr, "T2942 open_ms=%d timeout_ms=%d elapsed_ms=%lld\n", open_ms, timeout_ms, elapsed);
    assert(elapsed >= timeout_ms);
    assert(elapsed <= timeout_ms + open_ms && "T2942: device wait exceeded its deadline and one attempt");
    int period = open_ms + 100;
    assert(mock_open_calls == (timeout_ms + period - 1) / period && "T2942: attempts lost their 100 ms spacing");
}

static void t2942_stop(void)
{
    g_running = 0;
}

static void test_t2942(void)
{
    char root[] = "/tmp/blent-t2942-XXXXXX", path[4096];
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    make_test_card(root, 17);
    /* Discovery still finds the card; opening it fails like a held lease. */
    snprintf(path, sizeof(path), "%s/card17", root);
    assert(unlink(path) == 0);
    g_running = 1;
    const int opens[] = {1000, 12000, 0, 1, 99, 100};
    const int timeouts[] = {5000, 0, 1, 99, 100, 101, 250};
    for (size_t open = 0; open < sizeof(opens) / sizeof(opens[0]); open++)
        for (size_t timeout = 0; timeout < sizeof(timeouts) / sizeof(timeouts[0]); timeout++)
            t2942_wait(root, opens[open], timeouts[timeout]);

    /* A stop ends the wait after the attempt that observed it, or before any. */
    int index = -1;
    mock_monotonic_ms = 5000;
    mock_open_ms = 1000;
    mock_open_calls = 0;
    before_open_failure = t2942_stop;
    assert(wait_for_available_device(root, 5000, &g_running, &index) == EVDI_INVALID_HANDLE);
    assert(mock_open_calls == 1 && mock_monotonic_ms <= 6100);
    before_open_failure = NULL;
    assert(wait_for_available_device(root, 5000, &g_running, &index) == EVDI_INVALID_HANDLE);
    assert(mock_open_calls == 1 && mock_monotonic_ms <= 6100);
    mock_monotonic_ms = -1;
    mock_open_ms = 0;

    snprintf(path, sizeof(path), "%s/evdi.17/drm/card17", root); assert(rmdir(path) == 0);
    snprintf(path, sizeof(path), "%s/evdi.17/drm", root); assert(rmdir(path) == 0);
    snprintf(path, sizeof(path), "%s/evdi.17", root); assert(rmdir(path) == 0);
    assert(rmdir(root) == 0);
}
