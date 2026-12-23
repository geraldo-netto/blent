/* T2927: an enabled cursor event whose image cannot be used hides the overlay
 * and leaves capture running. The pixels under a drawn cursor are restored and
 * damaged, the transferred buffer is released once (the sanitizer build checks
 * that), and a later valid image is drawn again. The Rust caller counts the
 * one log line per episode. */
enum { T2927_FRAME = 8 * 8 * 3 / 2 };

static struct evdi_cursor_set t2927_image(uint32_t width, uint32_t height)
{
    struct evdi_cursor_set event = {.enabled = 1, .width = width, .height = height, .stride = width * 4,
                                    .buffer_length = width * height * 4, .pixel_format = 0x34325241};
    event.buffer = malloc(16);
    assert(event.buffer);
    memset(event.buffer, 0xff, 16);
    return event;
}

/* The published frame equals a full conversion of the current framebuffer,
 * so every pixel the cursor change touched was damaged. */
static void t2927_published(void)
{
    unsigned char expected[T2927_FRAME];
    assert(g_frames.latest_valid && g_frames.size == T2927_FRAME);
    capture_to_nv12(&g_capture, g_capture.framebuffer, expected, NULL, NULL);
    assert(!memcmp(g_frames.latest.data, expected, sizeof(expected)) &&
           "T2927: the cursor area was not damaged");
}

static int t2927_inside(int x, int y)
{
    return x >= g_capture.cursor.x && x < g_capture.cursor.x + 2 && y >= g_capture.cursor.y &&
           y < g_capture.cursor.y + 2;
}

/* A white 2x2 cursor at the overlay position, or none. */
static void t2927_pixels(int drawn)
{
    for (int y = 0; y < 8; y++)
        for (int x = 0; x < 8; x++)
        {
            unsigned char expected = drawn && t2927_inside(x, y) ? 0xff : 0x18;
            assert(g_capture.framebuffer[y * g_capture.mode_stride + x * 4] == expected);
        }
}

static void t2927_running(void)
{
    assert(g_running && !g_capture.capture_failed && "T2927: an unusable cursor image must not stop capture");
}

static void t2927_hidden(void)
{
    t2927_running();
    assert(g_capture.have_mode && !g_capture.cursor.storage && g_capture.cursor.drawn.x2 == 0);
    t2927_pixels(0);
    t2927_published();
}

static void t2927_valid(void)
{
    on_cursor_set(t2927_image(2, 2), &g_capture);
    t2927_running();
    assert(g_capture.cursor.storage && g_capture.cursor.drawn.x2 == g_capture.cursor.x + 2);
    t2927_pixels(1);
    t2927_published();
}

static struct evdi_cursor_set t2927_unusable(int kind)
{
    struct evdi_cursor_set event = t2927_image(2, 2);
    if (kind == 0)
    {
        free(event.buffer);
        event.buffer = NULL;
    }
    if (kind == 1)
        event.width = 0;
    if (kind == 2)
        event.height = 0;
    if (kind == 3)
        event.pixel_format = 0x30335241;
    if (kind == 4)
        event.stride = 4;
    if (kind == 5)
        allocation_countdown = 1;
    return event;
}

static void t2927_fail(int kind)
{
    on_cursor_set(t2927_unusable(kind), &g_capture);
    allocation_countdown = 0;
    t2927_hidden();
}

static void test_t2927_cursor_failure(void)
{
    frame_exchange_init(&g_frames);
    g_running = 1;
    /* Before any mode there is no surface; the failure is still not fatal. */
    on_cursor_set(t2927_unusable(3), &g_capture);
    t2927_running();
    on_mode_changed((struct evdi_mode){8, 8, 60, 32, 0x34325258}, &g_capture);
    on_cursor_move((struct evdi_cursor_move){.x = 2, .y = 3}, &g_capture);
    t2927_hidden();
    /* Null buffer, zero width, zero height, format, stride and allocation. */
    for (int kind = 0; kind <= 5; kind++)
    {
        t2927_valid();
        fprintf(stderr, "T2927 kind=%d\n", kind);
        t2927_fail(kind);
    }
    /* Repeated failures of one episode stay hidden; moves and a disable too. */
    t2927_valid();
    fprintf(stderr, "T2927 repeated\n");
    for (int kind = 3; kind <= 5; kind++)
        t2927_fail(kind);
    t2927_fail(0);
    on_cursor_move((struct evdi_cursor_move){.x = 4, .y = 5}, &g_capture);
    t2927_hidden();
    on_cursor_set((struct evdi_cursor_set){0}, &g_capture);
    t2927_hidden();
    t2927_valid();
    assert(g_capture.cursor.x == 4 && g_capture.cursor.y == 5);
    on_cursor_set((struct evdi_cursor_set){0}, &g_capture);
    assert(retire_mode_buffers(&g_capture));
    t497_free_capture();
}
