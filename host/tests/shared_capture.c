/* T418: production conversion, control validation and capture pacing. */
static void t418_control(raw_ring_t *ring, int peer, uint32_t kind) {
    raw_ring_t sender = *ring;
    sender.socket = peer;
    assert(raw_send(&sender, kind, 0, 0) == 1);
}

static void t418_drain(int socket) {
    unsigned char bytes[RAW_MESSAGE_BYTES];
    struct iovec vector = {bytes, sizeof(bytes)};
    union { struct cmsghdr aligned; char bytes[CMSG_SPACE(8 * sizeof(int))]; } control;
    for (;;) {
        struct msghdr message = {.msg_iov = &vector, .msg_iovlen = 1,
            .msg_control = control.bytes, .msg_controllen = sizeof(control)};
        ssize_t count = recvmsg(socket, &message, MSG_DONTWAIT | MSG_CMSG_CLOEXEC);
        if (count < 0) break;
        raw_close_rights(&message);
        assert(count == RAW_MESSAGE_BYTES);
    }
}

static void t2296_mapping_alignment(int socket)
{
    const long sizes[] = {-1, 3, 4096, 16384, 65536, 131072};
    for (size_t i = 0; i < sizeof(sizes) / sizeof(*sizes); i++)
    {
        raw_ring_t ring = RAW_RING_INITIALIZER;
        mock_page_size = sizes[i];
        int supported = sizes[i] >= 4096 && sizes[i] <= 65536;
        assert(raw_ring_init(&ring, socket) == supported);
        if (supported)
            assert(RAW_CONTROL_BYTES % sizes[i] == 0);
        else
            assert(ring.socket == -1);
    }
    mock_page_size = 0;
}

static _Atomic uint32_t *fixture_slot_state(raw_ring_t *ring, uint32_t slot)
{
    return (_Atomic uint32_t *)(ring->memory + slot * RAW_SLOT_CONTROL_BYTES);
}

static void t2566_first_available_and_late_release(raw_ring_t *ring)
{
    uint32_t slot;
    assert(ring->slots >= 3);
    atomic_store_explicit(fixture_slot_state(ring, 0), RAW_READING, memory_order_relaxed);
    atomic_store_explicit(fixture_slot_state(ring, 1), RAW_WRITING, memory_order_relaxed);
    assert(!raw_ring_acquire(ring, &slot));
    atomic_store_explicit(fixture_slot_state(ring, 2), RAW_FREE, memory_order_release);
    assert(raw_ring_acquire(ring, &slot) == ring->memory + RAW_CONTROL_BYTES + 2 * ring->slot_bytes);
    assert(slot == 2);
    assert(atomic_load_explicit(fixture_slot_state(ring, 0), memory_order_relaxed) == RAW_READING);
    assert(atomic_load_explicit(fixture_slot_state(ring, 1), memory_order_relaxed) == RAW_WRITING);
    assert(raw_ring_publish(ring, slot, 0) == 1);
}

static void t2567_full_span(const pixel_row_t *span, int width)
{
    assert(span->begin == 0);
    assert(span->end == width);
    assert(span->gap.begin == span->gap.end);
    assert(span->second.begin == span->second.end);
}

static void t2567_invalidates_only_private_histories(void)
{
    enum { ROWS = 11, WIDTH = 640 };
    unsigned char pixels[] = {17, 81, 103};
    unsigned char dirty[] = {0x55, 0xa0, 0x7f};
    pixel_row_t spans[ROWS + 1];
    for (int row = 0; row <= ROWS; row++)
        spans[row] = (pixel_row_t){.begin = 4, .end = 630, .gap = {120, 420}, .second = {16, 110}};
    raw_ring_t ring = {
        .memory = pixels, .slots = 2, .width = WIDTH, .height = 2 * ROWS,
        .dirty = {dirty}, .spans = {spans},
    };
    raw_ring_mark_all(&ring);
    raw_ring_mark_all(&ring); /* Already saturated histories remain exact. */
    for (int row = 0; row < ROWS; row++)
        t2567_full_span(&spans[row], WIDTH);
    assert(memcmp(dirty, (unsigned char[]){0xff, 0xa7, 0x7f}, sizeof(dirty)) == 0);
    assert(spans[ROWS].begin == 4);
    assert(spans[ROWS].end == 630);
    assert(memcmp(pixels, (unsigned char[]){17, 81, 103}, sizeof(pixels)) == 0);
}

static void test_t418_ring(void)
{
    t2567_invalidates_only_private_histories();
    raw_ring_t ring = RAW_RING_INITIALIZER;
    int pair[2]; assert(socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK, 0, pair) == 0);
    t2296_mapping_alignment(pair[0]);
    assert(!raw_ring_init(&ring, -1));
    int unconnected = socket(AF_UNIX, SOCK_SEQPACKET, 0);
    assert(unconnected >= 0 && !raw_ring_init(&ring, unconnected));
    close(unconnected);
    assert(raw_ring_init(&ring, pair[0]));
    assert(raw_ring_resize(&ring, 64, 64));
    uint32_t slot;
    assert(!raw_ring_acquire(&ring, &slot)); /* No consumer handshake yet. */
    raw_ring_t hello = ring; hello.nonce = 7;
    t418_control(&hello, pair[1], 4);
    assert(raw_ring_service(&ring) && ring.memory);
    t418_drain(pair[1]);
    for (unsigned i = 0; i < RAW_SLOTS; i++) {
        assert(raw_ring_acquire(&ring, &slot));
        assert(slot == i);
        assert(raw_ring_publish(&ring, slot, i * 100) == 1);
    }
    assert(!raw_ring_acquire(&ring, &slot));
    assert(raw_ring_publish(&ring, 0, 0) == -1);
    assert(raw_ring_publish(&ring, UINT32_MAX, 0) == -1);
    t418_control(&ring, pair[1], 3);
    assert(raw_ring_service(&ring));
    assert(!raw_ring_acquire(&ring, &slot)); /* Message alone cannot release a slot. */
    t2566_first_available_and_late_release(&ring);
    atomic_store_explicit((_Atomic uint32_t *)ring.memory, RAW_FREE, memory_order_release);
    assert(raw_ring_acquire(&ring, &slot));
    assert(raw_ring_publish(&ring, slot, 0) == 1);
    t418_drain(pair[1]);
    for (uint32_t dimension = 0; dimension < 100; dimension++) {
        int valid = dimension >= 2 && !(dimension & 1);
        assert(raw_ring_resize(&ring, dimension, 2) == valid);
        t418_drain(pair[1]);
    }
    assert(!raw_ring_resize(&ring, UINT32_MAX, 2));
    unsigned char bytes[RAW_MESSAGE_BYTES];
    raw_message(&ring, bytes, 4, 0, 0);
    for (int index = 0; index < RAW_MESSAGE_BYTES; index++) {
        unsigned char old = bytes[index]; bytes[index] ^= 0x80;
        /* Decode fuzz is bounded; any accepted hello only allocates validated geometry. */
        raw_control(&ring, bytes);
        bytes[index] = old;
        t418_drain(pair[1]);
    }
    /* Ancillary fd on a control message is rejected and closed. */
    t418_control(&ring, pair[1], 1);
    assert(!raw_ring_service(&ring));
    close(pair[1]);
    assert(!raw_ring_service(&ring));
    assert(raw_ring_resize(&ring, 64, 64) == 0);
    raw_ring_close(&ring);
    raw_ring_close(&ring);
}

/* T2314: isolate publication wakes from the independent EVDI read clock. */
static void t2314_blocked_publication(void)
{
    int wakes = 0;
    long long end = mock_monotonic_ms + 1000;
    assert(publish_shared_capture(&g_capture) && g_capture.publication.pending);
    while (mock_monotonic_ms < end)
    {
        long long delay = publication_wait_ns(&g_capture, monotonic_ns(), 1000000000);
        assert(delay > 0 && delay <= 100000000 && delay % 1000000 == 0);
        mock_monotonic_ms += delay / 1000000;
        wakes++;
        assert(publish_shared_capture(&g_capture) && g_capture.publication.pending);
    }
    fprintf(stderr, "T2314 publication wakes per simulated second: %d\n", wakes);
    assert(wakes == 10);
}

static void test_t418_capture(void)
{
    raw_ring_t ring = RAW_RING_INITIALIZER;
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK, 0, pair) == 0);
    assert(raw_ring_init(&ring, pair[0]));
    frame_exchange_init(&g_frames);
    g_capture.raw_ring = &ring;
    g_running = 1;
    assert(service_shared_capture(&g_capture, POLLIN)); /* Partial startup with no mode. */
    on_mode_changed(
        (struct evdi_mode){
            .width = 64, .height = 64, .refresh_rate = 60, .bits_per_pixel = 32, .pixel_format = 0x34325258},
        &g_capture);
    assert(g_capture.have_mode);
    assert(g_capture.publication.pending);
    assert(!g_frames.fill.data);
    mock_monotonic_ms = 1000;
    t2314_blocked_publication();
    raw_ring_t hello = ring;
    hello.nonce = 8;
    t418_control(&hello, pair[1], 4);
    assert(service_shared_capture(&g_capture, POLLIN));
    assert(!g_capture.publication.pending && ring.sequence == 1);
    assert(publication_wait_ns(&g_capture, monotonic_ns(), 250000000) == 200000000);
    assert(publish_shared_capture(&g_capture) && ring.sequence == 1);
    memset(g_capture.framebuffer, 0xff, g_capture.fb_size);
    mark_all_dirty(&g_capture);
    g_capture.publication.pending = 1;
    /* T2911: three quarters of a period after a frame published off the read phase. */
    assert(publication_wait_ns(&g_capture, monotonic_ns(), 250000000) == 12500001);
    mock_monotonic_ms += 17;
    assert(publish_shared_capture(&g_capture));
    assert(ring.sequence == 2);
    unsigned char *pixels = ring.memory + RAW_CONTROL_BYTES + ring.slot_bytes;
    assert(pixels[0] == 235 && pixels[64 * 64] == 128);
    for (int i = 0; i < 2; i++)
    {
        mock_monotonic_ms += 200;
        assert(publish_shared_capture(&g_capture));
    }
    memset(g_capture.framebuffer, 0, g_capture.fb_size);
    mark_all_dirty(&g_capture);
    g_capture.publication.pending = 1;
    mock_monotonic_ms += 200;
    assert(publish_shared_capture(&g_capture) && g_capture.publication.pending);
    t2314_blocked_publication();
    memset(g_capture.framebuffer, 0xff, g_capture.fb_size);
    mark_all_dirty(&g_capture);
    atomic_store_explicit((_Atomic uint32_t *)ring.memory, RAW_FREE, memory_order_release);
    assert(publish_shared_capture(&g_capture) && g_capture.publication.pending);
    t418_control(&ring, pair[1], 3);
    assert(service_shared_capture(&g_capture, POLLIN));
    assert(!g_capture.publication.pending);
    assert(ring.memory[RAW_CONTROL_BYTES] == 235); /* Final fresh update survives a full ring. */
    t418_drain(pair[1]);
    close(pair[1]);
    assert(!service_shared_capture(&g_capture, POLLIN));
    on_mode_changed(
        (struct evdi_mode){
            .width = 66, .height = 64, .refresh_rate = 60, .bits_per_pixel = 32, .pixel_format = 0x34325258},
        &g_capture);
    assert(g_capture.capture_failed && !g_running);
    raw_ring_close(&ring);
    free(g_capture.framebuffer);
    g_capture.framebuffer = NULL;
    frame_exchange_free(&g_frames);
    g_capture.raw_ring = NULL;
}

static void test_t418_startup(void) {
    assert(configure_raw_socket(0));
    const char *invalid[] = {"", "-1", "999999999999999999999999", "3x", "2147483648"};
    for (unsigned i = 0; i < sizeof(invalid)/sizeof(invalid[0]); i++) {
        char *args[] = {"helper", "--capture-socket-fd", (char *)invalid[i]};
        assert(parse_helper_options(3, args).invalid);
    }
    int pair[2]; assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
    assert(configure_raw_socket(pair[0]));
    pthread_t writer = 0;
    assert(start_capture_writer(NULL, 1, &writer) && writer == 0);
    conv_pool_destroy(&g_conversion);
    raw_ring_close(&g_raw_ring); close(pair[1]);
}

/* T570: repeating an already converted slot must do no conversion work. */
static void test_t570_idle(void)
{
    frame_exchange_t frames = FRAME_EXCHANGE_INITIALIZER;
    conv_pool_t pool = CONV_POOL_INITIALIZER;
    atomic_int running = 1;
    capture_context_t capture = CAPTURE_INITIALIZER(&frames, &pool, &running);
    raw_ring_t ring = RAW_RING_INITIALIZER;
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK, 0, pair) == 0);
    assert(raw_ring_init(&ring, pair[0]));
    frame_exchange_init(&frames);
    capture.raw_ring = &ring;
    on_mode_changed(
        (struct evdi_mode){
            .width = 64, .height = 64, .refresh_rate = 60, .bits_per_pixel = 32, .pixel_format = 0x34325258},
        &capture);
    raw_ring_t hello = ring;
    hello.nonce = 57;
    t418_control(&hello, pair[1], 4);
    mock_monotonic_ms = 1000;
    assert(service_shared_capture(&capture, POLLIN));
    t418_drain(pair[1]);
    atomic_store_explicit((_Atomic uint32_t *)ring.memory, RAW_FREE, memory_order_release);
    mock_monotonic_ms += 200;
    assert(publish_shared_capture(&capture) && ring.sequence == 2);
    assert(pool.last_jobs == 0 && "T570: idle repeat must reuse immutable converted pixels");
    raw_ring_close(&ring);
    close(pair[1]);
    free(capture.framebuffer);
    frame_exchange_free(&frames);
    pthread_cond_destroy(&frames.ready);
    pthread_mutex_destroy(&frames.mutex);
    conv_pool_destroy(&pool);
}
