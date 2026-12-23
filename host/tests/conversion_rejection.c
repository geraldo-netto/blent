/* T2945: a rejected conversion never reaches a reader as a published frame.
 * The invalid scale is injected after mode validation; no product path does so. */
static void t2945_start_mode(raw_ring_t *ring)
{
    frame_exchange_init(&g_frames);
    g_capture.raw_ring = ring;
    g_capture.scale = 1;
    g_running = 1;
    on_mode_changed((struct evdi_mode){.width = 64, .height = 64, .refresh_rate = 60,
        .bits_per_pixel = 32, .pixel_format = 0x34325258}, &g_capture);
    assert(g_capture.have_mode && !g_capture.capture_failed);
}

static void t2945_finish(void)
{
    assert(g_capture.capture_failed && !g_capture.have_mode && !g_running);
    free(g_capture.framebuffer);
    g_capture.framebuffer = NULL;
    g_capture.raw_ring = NULL;
    g_capture.capture_failed = 0;
    g_capture.buffer_registered = 0;
    g_capture.scale = 1;
    /* A FIFO frame records its send time; the next scenario starts unpaced. */
    g_capture.publication = (capture_publication_t){0};
    frame_exchange_free(&g_frames);
}

static void t2945_fifo_rejection(void)
{
    t2945_start_mode(NULL);
    assert(g_frames.latest_valid);
    g_frames.latest_valid = 0;
    mark_all_dirty(&g_capture);
    unsigned char before = g_frames.fill.data[0];
    g_capture.scale = 0;
    publish_frame(&g_capture);
    assert(!g_frames.latest_valid && "T2945: rejected FIFO conversion must not be published");
    assert(g_frames.fill.data[0] == before && g_frames.fill.dirty[0]);
    t2945_finish();
}

static void t2945_shared_rejection(void)
{
    raw_ring_t ring = RAW_RING_INITIALIZER;
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK, 0, pair) == 0);
    assert(raw_ring_init(&ring, pair[0]));
    mock_monotonic_ms = 1000;
    t2945_start_mode(&ring);
    raw_ring_t hello = ring;
    hello.nonce = 29;
    t418_control(&hello, pair[1], 4);
    assert(raw_ring_service(&ring) && ring.memory);
    g_capture.publication.retry_ns = 0;
    g_capture.scale = 0;
    assert(!publish_shared_capture(&g_capture) && "T2945: rejected shared conversion must stop capture");
    assert(ring.sequence == 0 && ring.dirty[0][0] == 0xFF);
    t2945_finish();
    raw_ring_close(&ring);
    close(pair[1]);
}

static void test_t2945_rejected_conversion(void)
{
    t2945_fifo_rejection();
    t2945_shared_rejection();
}
