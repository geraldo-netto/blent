/* T497: callback contracts and bounded parser fuzzing using fake EVDI only.
 * Included by the existing helper harness; no libevdi or host device access. */
static void t497_dispatch(struct evdi_event_context *context) {
    assert(context->user_data == &g_capture);
    if (t497_event_count == 0) {
        struct evdi_mode mode = {8, 8, 60, 32, 0x34325258};
        context->mode_changed_handler(mode, context->user_data);
    }
    context->dpms_handler(t497_event_count % 2, context->user_data);
    context->crtc_state_handler(t497_event_count % 2, context->user_data);
    context->cursor_set_handler((struct evdi_cursor_set){0}, context->user_data);
    context->cursor_move_handler((struct evdi_cursor_move){0}, context->user_data);
    mock_monotonic_ms += 1000;
    context->update_ready_handler(0, context->user_data);
    if (++t497_event_count == 6) g_running = 0;
}

static void t497_free_capture(void) {
    free(g_capture.framebuffer);
    g_capture.framebuffer = NULL;
    frame_exchange_free(&g_frames);
    conv_pool_destroy(&g_conversion);
    pthread_cond_destroy(&g_frames.ready);
}

static void test_t497_callbacks(void) {
    frame_exchange_init(&g_frames);
    t497_capture_events = 1;
    mock_monotonic_ms = 0;
    g_running = 1;
    int channel[2];
    assert(pipe(channel) == 0 && write(channel[1], "x", 1) == 1);
    struct evdi_device_context handle = {.fd = channel[0]};
    g_capture.handle = &handle;
    t497_immediate = 1;
    t497_rectangles = 1;
    g_frames.latency_count = 3;
    g_frames.latency[0] = 3000; g_frames.latency[1] = 1000; g_frames.latency[2] = 2000;
    assert(capture_run(&g_capture, &handle) == 0);
    assert(g_capture.have_mode && g_frames.latest_valid && g_capture.grab_count > 0);
    assert(g_frames.latency_count == 0 && t497_event_count == 6);
    t497_rectangles = 128; /* Report overflow without writing past the driver buffer. */
    grab_now(&g_capture);
    assert(g_frames.latest_valid);
    g_capture.update_pending = 0;
    t497_immediate = 0;
    request_capture_if_due(&g_capture, &handle, (10000) * 1000000LL, 16000000);
    assert(g_capture.update_pending);
    long long fallback = 0;
    recover_capture_if_stalled(&g_capture, 11000, &fallback);
    assert(!g_capture.update_pending && fallback == 11000);
    writer_state_t state = {.last_write_ms = 6000};
    g_frames.writer_busy = 1;
    assert(!writer_frame_due(&g_writer, &state, 0));
    assert(!g_frames.writer_busy);
    mock_monotonic_ms += IDLE_KEEPALIVE_MS;
    assert(writer_frame_due(&g_writer, &state, 0));
    close(channel[0]); close(channel[1]);
    t497_free_capture();
}

static void test_t497_main(void) {
    char root[] = "/tmp/blent-t497-main-XXXXXX", edid[4096];
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    make_test_card(root, 17);
    snprintf(edid, sizeof(edid), "%s/edid", root);
    FILE *file = fopen(edid, "wb"); assert(file);
    unsigned char block[128] = {0};
    assert(fwrite(block, 1, sizeof(block), file) == sizeof(block));
    assert(fclose(file) == 0);
    t497_capture_events = 1; t497_immediate = 0; t497_rectangles = 0;
    mock_monotonic_ms = 0;
    g_running = 1;
    int found = -1;
    evdi_handle available = wait_for_available_device(root, 1, &found);
    assert(available != EVDI_INVALID_HANDLE && found == 17);
    evdi_close(available);
    long size = 0;
    allocation_countdown = 1;
    assert(read_edid_file(edid, &size) == NULL && size == 0);
    allocation_countdown = 0;
    char *args[] = {"helper", "--edid", edid, "--conversion-threads", "128"};
    assert(evdi_helper_main(5, args) == 0);
    assert(mock_disconnect_calls == 1 && t497_event_count == 6);
    assert(g_conversion_threads == 128);
    unlink(edid);
    char path[4096];
    snprintf(path, sizeof(path), "%s/card17", root); unlink(path);
    snprintf(path, sizeof(path), "%s/evdi.17/drm/card17", root); rmdir(path);
    snprintf(path, sizeof(path), "%s/evdi.17/drm", root); rmdir(path);
    snprintf(path, sizeof(path), "%s/evdi.17", root); rmdir(path);
    add_result = 1;
    assert(acquire_capture_device_in(root, &found) == EVDI_INVALID_HANDLE);
    assert(mock_add_calls == 1);
    g_running = 1;
    assert(wait_for_available_device(root, 1, &found) == EVDI_INVALID_HANDLE);
    rmdir(root);
}

static void test_t1915_writer_failure_retires_display(void)
{
    char root[] = "/tmp/blent-t1915-XXXXXX", edid[4096], path[4096];
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    make_test_card(root, 17);
    snprintf(edid, sizeof(edid), "%s/edid", root);
    FILE *file = fopen(edid, "wb");
    assert(file);
    unsigned char block[128] = {0};
    assert(fwrite(block, 1, sizeof(block), file) == sizeof(block));
    assert(fclose(file) == 0);
    t497_capture_events = 1;
    t497_fail_writer = 1;
    char *args[] = {"helper", "--edid", edid, "--capture-fifo", "/unused-t1915-fifo"};
    assert(evdi_helper_main(5, args) == 1);
    assert(mock_disconnect_calls == 1 && g_capture.handle == EVDI_INVALID_HANDLE);
    assert(t497_event_count == 0 && !g_running);
    unlink(edid);
    snprintf(path, sizeof(path), "%s/card17", root); unlink(path);
    snprintf(path, sizeof(path), "%s/evdi.17/drm/card17", root); rmdir(path);
    snprintf(path, sizeof(path), "%s/evdi.17/drm", root); rmdir(path);
    snprintf(path, sizeof(path), "%s/evdi.17", root); rmdir(path);
    assert(rmdir(root) == 0);
}

static void test_t1915_invalid_startup_stays_disconnected(void)
{
    char *args[] = {"helper", "--invalid"};
    assert(setenv("BLENT_CAPTURE_FORMAT", "invalid", 1) == 0);
    assert(evdi_helper_main(1, args) == 2);
    assert(unsetenv("BLENT_CAPTURE_FORMAT") == 0);
    assert(setenv("BLENT_CONVERSION_SIMD", "invalid", 1) == 0);
    assert(evdi_helper_main(1, args) == 2);
    assert(unsetenv("BLENT_CONVERSION_SIMD") == 0);
    assert(evdi_helper_main(2, args) == 2);
    assert(evdi_helper_main(1, args) == 1);
    assert(mock_discovery_calls == 0 && mock_disconnect_calls == 0);
}

static void test_t1936_capture_channels_reject_aliases(void)
{
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
    int duplicate = dup(pair[0]);
    assert(duplicate >= 3);
    char raw[32], control[32];
    snprintf(raw, sizeof(raw), "%d", pair[0]);
    int aliases[] = {pair[0], duplicate};
    for (size_t index = 0; index < sizeof(aliases) / sizeof(aliases[0]); index++)
    {
        snprintf(control, sizeof(control), "%03d", aliases[index]);
        char *args[] = {"helper", "--edid", "/unused", "--capture-socket-fd", raw,
                        "--capture-activity-fd", control};
        assert(evdi_helper_main(7, args) == 1);
        assert(!g_capture.raw_ring && !g_capture.control);
    }
    assert(mock_discovery_calls == 0 && mock_open_calls == 0);
    assert(fcntl(pair[0], F_GETFL) >= 0 && fcntl(duplicate, F_GETFL) >= 0);
    close(duplicate);
    close(pair[0]);
    close(pair[1]);
}

static void test_t1936_distinct_capture_channels_retire(void)
{
    int raw[2], control[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, raw) == 0);
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, control) == 0);
    char raw_text[32], control_text[32];
    snprintf(raw_text, sizeof(raw_text), "%d", raw[0]);
    snprintf(control_text, sizeof(control_text), "%d", control[0]);
    helper_options_t options = {.socket_fd = raw_text, .activity_fd = control_text};
    assert(configure_capture_channels(&options));
    int placeholder = open("/dev/null", O_RDONLY);
    assert(placeholder >= 0);
    evdi_handle handle = malloc(sizeof(*handle));
    assert(handle);
    handle->fd = placeholder;
    shutdown_capture(handle, 0);
    assert(fcntl(raw[0], F_GETFD) == -1 && errno == EBADF);
    assert(fcntl(control[0], F_GETFD) == -1 && errno == EBADF);
    close(raw[1]);
    close(control[1]);
}

static void test_t1936_failed_control_retires_raw_endpoint(void)
{
    int raw[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, raw) == 0);
    int bad = open("/dev/null", O_RDONLY);
    assert(bad >= 3);
    char raw_text[32], control_text[32];
    snprintf(raw_text, sizeof(raw_text), "%d", raw[0]);
    snprintf(control_text, sizeof(control_text), "%d", bad);
    helper_options_t options = {.socket_fd = raw_text, .activity_fd = control_text};
    assert(!configure_capture_channels(&options));
    assert(!g_capture.raw_ring && !g_capture.control);
    assert(fcntl(raw[0], F_GETFD) == -1 && errno == EBADF);
    assert(fcntl(bad, F_GETFD) >= 0);
    close(raw[1]);
    close(bad);
}

static void test_t1947_reads_complete_extended_edid(void)
{
    char path[] = "/tmp/blent-t1947-edid-XXXXXX";
    int fd = mkstemp(path);
    assert(fd >= 0);
    unsigned char bytes[32768] = {0, 255, 255, 255, 255, 255, 255, 0};
    const unsigned char extensions[] = {3, 4, 255};
    for (size_t index = 0; index < sizeof(extensions); index++)
    {
        bytes[126] = extensions[index];
        bytes[127] = (unsigned char)(6 - extensions[index]);
        long length = 128L * (extensions[index] + 1);
        assert(pwrite(fd, bytes, (size_t)length, 0) == length);
        long received = 0;
        unsigned char *copy = read_edid_file(path, &received);
        assert(copy && received == length && memcmp(copy, bytes, (size_t)received) == 0);
        free(copy);
    }
    assert(ftruncate(fd, 32769) == 0);
    long ignored;
    assert(!read_edid_file(path, &ignored));
    assert(close(fd) == 0);
    assert(unlink(path) == 0);
}

static void t497_mutate_capacities(void)
{
    unsigned seed = 497;
    for (int i = 0; i < 2048; i++)
    {
        char text[65];
        for (unsigned j = 0; j < sizeof(text) - 1; j++)
        {
            seed = seed * 1664525u + 1013904223u;
            text[j] = (char)(33 + seed % 94);
        }
        text[64] = 0;
        int value = conversion_capacity(text);
        assert(value >= -1 && value <= MAX_CONV_THREADS);
    }
}

static void t497_writer_startup(void) {
    frame_exchange_init(&g_frames);
    g_running = 0; /* Real thread exits immediately; never opens the sentinel path. */
    g_conversion_threads = 2;
    pthread_t writer = 0;
    t497_fail_writer = 1;
    assert(!start_capture_writer("/unopened-t497-fifo", &writer));
    assert(!writer && g_fifo.fd == -1);
    conv_pool_destroy(&g_conversion);
    t497_fail_writer = 0;
    memset(&g_conversion, 0, sizeof(g_conversion));
    g_conversion.count = g_conversion.last_jobs = 1;
    assert(pthread_mutex_init(&g_conversion.mutex, NULL) == 0);
    assert(pthread_cond_init(&g_conversion.done, NULL) == 0);
    assert(!g_conversion.shutdown && "T763: each startup owns a fresh conversion pool");
    assert(start_capture_writer("/unopened-t497-fifo", &writer));
    assert(pthread_join(writer, NULL) == 0 && g_fifo.fd == -1);
    conv_pool_destroy(&g_conversion);
    frame_exchange_free(&g_frames);
    pthread_cond_destroy(&g_frames.ready);
}

static void t497_pacing_and_poll_errors(void) {
    struct timespec deadline = {.tv_sec = 5, .tv_nsec = 999999999};
    add_period(&deadline, 1000000002L);
    assert(deadline.tv_sec == 7 && deadline.tv_nsec == 1);
    struct pollfd fd = {.fd = -1};
    struct evdi_event_context context = {0};
    t497_poll_error = EINTR;
    assert(poll_capture_events(EVDI_INVALID_HANDLE, &context, &fd, 0) == 0);
    t497_poll_error = EIO;
    assert(poll_capture_events(EVDI_INVALID_HANDLE, &context, &fd, 0) == -1);
    t497_poll_error = 0;
}

static void test_t497_bounds(void)
{
    g_running = 1;
    g_fifo.fd = -1;
    retire_partial_fifo(&g_fifo);
    assert(!g_running && !g_fifo.retired && g_fifo.fd == -1);
    /* Numeric capacities never wrap into an accepted worker count. */
    const char *invalid[] = {"", "-1", "129", "1junk", "128\n", "9999999999999999999999999999999999"};
    for (unsigned i = 0; i < sizeof(invalid) / sizeof(invalid[0]); i++)
        assert(conversion_capacity(invalid[i]) == -1);
    for (int n = -1024; n < 1024; n++)
    {
        char text[32]; snprintf(text, sizeof(text), "%d", n);
        int expected = n >= 0 && n <= MAX_CONV_THREADS ? n : -1;
        assert(conversion_capacity(text) == expected);
    }
    t497_mutate_capacities();
    t497_writer_startup();
    t497_pacing_and_poll_errors();
}
