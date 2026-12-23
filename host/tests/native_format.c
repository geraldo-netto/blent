/* T783: native channel order avoids a second registered-size framebuffer. */
static void t783_red_frame(void) {
    for (int y = 0; y < g_capture.mode_h; y++) for (int x = 0; x < g_capture.mode_w; x++) {
        unsigned char *p = g_capture.framebuffer + y * g_capture.mode_stride + x * 4;
        p[0] = 255; p[1] = 0; p[2] = 0; p[3] = 255;
    }
}

static void t783_single_buffer(void) {
    assert(t752_registered.buffer == g_capture.framebuffer && !g_capture.native_framebuffer
        && "T783: native conversion must retain only one source framebuffer");
}

static void test_t783_native_mode(void) {
    frame_exchange_init(&g_frames); g_running = 1;
    on_mode_changed((struct evdi_mode){8,8,60,32,0x34324258}, &g_capture);
    assert(g_capture.have_mode);
    t783_single_buffer();
    t783_red_frame();
    t752_grabs = 1; t752_count = 16;
    for (int i = 0; i < t752_count; i++) t752_rects[i] = (struct evdi_rect){0,0,1,1};
    t779_normalized_pixels = 0; grab_now(&g_capture);
    unsigned char output[96]; capture_to_nv12(&g_capture, g_capture.framebuffer, output, NULL, NULL);
    assert(output[0] == 63 && output[63] == 63 && output[64] == 102 && output[65] == 240);
    assert(t779_normalized_pixels == 0 && "T783: native path must not run the framebuffer swizzle");
    unsigned char *registered = t752_registered.buffer;
    on_mode_changed((struct evdi_mode){8,8,60,32,0x34324241}, &g_capture);
    assert(t752_registered.buffer == registered);
    on_mode_changed((struct evdi_mode){10,10,60,32,0x34324258}, &g_capture);
    assert(g_capture.mode_w == 10 && !g_capture.native_framebuffer);
    on_mode_changed((struct evdi_mode){8,8,60,32,0x34325258}, &g_capture);
    assert(!g_capture.swap_rb && !g_capture.native_framebuffer);
    free(g_capture.framebuffer); frame_exchange_free(&g_frames); pthread_cond_destroy(&g_frames.ready);
}

static void test_t783_native_cursor(void) {
    frame_exchange_init(&g_frames); g_running = 1;
    on_mode_changed((struct evdi_mode){8,8,60,32,0x34324258}, &g_capture);
    t783_single_buffer(); t783_red_frame();
    struct evdi_cursor_set event = {.enabled=1, .width=2, .height=2, .stride=12,
        .buffer_length=24, .pixel_format=0x34325241};
    event.buffer = calloc(1,24); assert(event.buffer);
    for (int y=0;y<2;y++) for (int x=0;x<2;x++) event.buffer[y*3+x] = 0x80000064;
    on_cursor_set(event, &g_capture);
    assert(*(uint32_t *)g_capture.framebuffer == 0xff64007f && "T783: blend BGRA cursor into RGBA surface");
    on_cursor_move((struct evdi_cursor_move){.x=-1,.y=-1}, &g_capture);
    assert(*(uint32_t *)g_capture.framebuffer == 0xff64007f);
    on_cursor_set((struct evdi_cursor_set){0}, &g_capture);
    assert(*(uint32_t *)g_capture.framebuffer == 0xff0000ff && "T783: restore original native byte order");
    unsigned char output[96]; capture_to_nv12(&g_capture, g_capture.framebuffer, output, NULL, NULL);
    assert(output[0] == 63 && output[64] == 102 && output[65] == 240);
    free(g_capture.framebuffer); frame_exchange_free(&g_frames); pthread_cond_destroy(&g_frames.ready);
}

static void test_t783_format_options(void) {
    int normalize_rgba;
    assert(parse_helper_format(NULL, &normalize_rgba) && !normalize_rgba);
    assert(parse_helper_format("canonical", &normalize_rgba) && normalize_rgba);
    assert(parse_helper_format("native", &normalize_rgba) && !normalize_rgba);
    const char *invalid[] = {"", "junk", "NATIVE", "canonical-tail", "-1", " native"};
    for (unsigned i=0;i<sizeof(invalid)/sizeof(invalid[0]);i++) {
        assert(!setenv("BLENT_CAPTURE_FORMAT", invalid[i], 1));
        char *argv[] = {"helper", "--edid", "/must-not-open"};
        assert(evdi_helper_main(3,argv) == 2);
        assert(!mock_discovery_calls && !mock_add_calls);
    }
    assert(!unsetenv("BLENT_CAPTURE_FORMAT"));
}

static void t2519_moves(struct evdi_event_context *events)
{
    for (int x = 1; x <= 6; x++)
    {
        mock_monotonic_ms = 1000 + x;
        events->cursor_move_handler((struct evdi_cursor_move){.x = x, .y = 4}, events->user_data);
    }
}

static void t2519_check_write(void)
{
    int ends[2];
    assert(pipe(ends) == 0);
    g_fifo.fd = ends[1];
    writer_state_t state = {0};
    int size, fresh;
    assert(claim_writer_frame(&g_writer, &state, &size, &fresh) == 1);
    assert(fresh && size == 96 && state.lease.grabbed_us == monotonic_us());
    write_writer_frame(&g_writer, &state, size, fresh);
    assert(!g_frames.latest_valid && !g_frames.writer_busy);
    assert(close(ends[1]) == 0);
    g_fifo.fd = -1;
    unsigned char frame[96];
    assert(read(ends[0], frame, sizeof(frame)) == sizeof(frame));
    assert(frame[0] == 16 && frame[4 * 8 + 6] == 235);
    assert(read(ends[0], frame, sizeof(frame)) == 0);
    assert(close(ends[0]) == 0);
}

static void test_t2519_cursor_batch(void)
{
    frame_exchange_init(&g_frames);
    g_running = 1;
    /* T2913: the mode and cursor-image frames precede the batch by a period. */
    mock_monotonic_ms = 900;
    on_mode_changed((struct evdi_mode){8, 8, 60, 32, 0x34325258}, &g_capture);
    assert(g_frames.latest_valid);
    memset(g_capture.framebuffer, 0, (size_t)g_capture.fb_size);
    mark_all_dirty(&g_capture);
    struct evdi_cursor_set event = {.enabled = 1, .width = 1, .height = 1, .stride = 4,
                                    .buffer_length = 4, .pixel_format = 0x34325241};
    event.buffer = malloc(4);
    assert(event.buffer);
    *event.buffer = 0xffffffff;
    on_cursor_set(event, &g_capture);
    struct evdi_event_context events = {.user_data = &g_capture, .cursor_move_handler = on_cursor_move};
    struct pollfd fds[2] = {{.revents = POLLIN}, {.fd = -1}};
    dispatch_fixture = t2519_moves;
    t2519_conversions = 0;
    dispatch_capture_events(g_capture.handle, &events, fds, 1);
    /* T2913: the batch records one request; its deadline has already passed. */
    assert(t2519_conversions == 0 && g_capture.publication.pending);
    publish_fifo_cursor(&g_capture);
    assert(t2519_conversions == 1);
    assert(g_frames.latest_valid && g_frames.latest.grabbed_us == 1006000);
    assert(g_frames.latest.data[0] == 16 && g_frames.latest.data[4 * 8 + 6] == 235);
    assert(g_frames.latest.data[4 * 8 + 5] == 16);
    t2519_check_write();
    dispatch_fixture = NULL;
    mock_monotonic_ms = -1;
    on_cursor_set((struct evdi_cursor_set){0}, &g_capture);
    free(g_capture.framebuffer);
    frame_exchange_free(&g_frames);
    assert(pthread_cond_destroy(&g_frames.ready) == 0);
}
