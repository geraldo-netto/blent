/* T554: exercise the real EVDI rectangle adapter and conversion path without
 * attaching a display. Sentinel pixels expose writes outside reported damage. */
static void t554_assert_plane(const unsigned char *plane, int width, int height,
                              int first_y, int end_y, int value) {
    for (int y = 0; y < height; y++) {
        for (int x = 0; x < width; x++) {
            int inside = x >= 4 && x < 8 && y >= first_y && y < end_y;
            assert(plane[y * width + x] == (inside ? value : 0xA5)
                && "T554: conversion overwrote pixels outside horizontal damage");
        }
    }
}

static void t554_capture_rectangle(int scale) {
    enum { W = 16, H = 8 };
    frame_exchange_t frames = FRAME_EXCHANGE_INITIALIZER;
    conv_pool_t pool = CONV_POOL_INITIALIZER;
    atomic_int running = 1;
    capture_context_t capture = CAPTURE_INITIALIZER(&frames, &pool, &running);
    frame_exchange_init(&frames);
    frame_exchange_resize(&frames, W, H);
    assert(frame_exchange_allocated(&frames));
    frames.buffers_ready = 1;
    capture.scale = scale;
    capture.mode_w = W * scale + 1;
    capture.mode_h = H * scale + 1;
    capture.mode_stride = capture.mode_w * 4 + 32;
    capture.framebuffer = calloc(capture.mode_stride, capture.mode_h);
    assert(capture.framebuffer);
    /* Populate/clear every history before submitting one narrow rectangle. */
    frame_cursor_t cursor = {0};
    frame_lease_t lease;
    for (int i = 0; i < 3; i++) {
        publish_frame(&capture);
        assert(frame_exchange_claim(&frames, &cursor, &running, &(struct timespec){0}, &lease) == 1);
        frame_exchange_release(&frames);
    }
    memset(frames.fill.data, 0xA5, frames.size);
    struct evdi_rect rect = {.x1 = 5 * scale, .x2 = 7 * scale, .y1 = 3 * scale, .y2 = 5 * scale};
    mark_damage(&capture, &rect, 1);
    publish_frame(&capture);
    t554_assert_plane(frames.latest.data, W, H, 2, 6, 16);
    t554_assert_plane(frames.latest.data + W * H, W, H / 2, 1, 3, 128);
    free(capture.framebuffer);
    frame_exchange_free(&frames);
    pthread_cond_destroy(&frames.ready);
    pthread_mutex_destroy(&frames.mutex);
    conv_pool_destroy(&pool);
}

static void test_t554_regions(void) {
    for (int scale = 1; scale <= 4; scale++) t554_capture_rectangle(scale);
}

/* T2725: both history owners receive the same independent pixel projection. */
enum { T2725_W = 18, T2725_H = 18, T2725_ROWS = T2725_H / 2, T2725_MASK = 2 };
typedef struct
{
    unsigned char dirty[T2725_MASK];
    pixel_row_t spans[T2725_ROWS];
} t2725_history;

static int t2725_pixel_inside(int point, int first, int last)
{
    return (point >= first && point < last) || (point >= last && point < first);
}

static int t2725_cell_touched(int cell, int scale, int first, int last)
{
    for (int delta = 0; delta < 2 * scale; delta++)
    {
        if (t2725_pixel_inside(cell * 2 * scale + delta, first, last))
            return 1;
    }
    return 0;
}

static pixel_span_t t2725_columns(const struct evdi_rect *rect, int scale)
{
    pixel_span_t columns = {0};
    for (int cell = 0; cell < T2725_W / 2; cell++)
    {
        if (!t2725_cell_touched(cell, scale, rect->x1, rect->x2))
            continue;
        if (columns.end == 0)
            columns.begin = 2 * cell;
        columns.end = 2 * (cell + 1);
    }
    return columns;
}

static void t2725_verify(const t2725_history *history, const struct evdi_rect *rect, int scale)
{
    pixel_span_t columns = t2725_columns(rect, scale);
    for (int row = 0; row < T2725_ROWS; row++)
    {
        int dirty = (history->dirty[row / 8] >> (row % 8)) & 1u;
        int expected = columns.end > 0 && t2725_cell_touched(row, scale, rect->y1, rect->y2);
        assert(dirty == expected);
        const pixel_row_t *span = &history->spans[row];
        assert(span->begin == (expected ? columns.begin : 0));
        assert(span->end == (expected ? columns.end : 0));
        assert(pixel_width(span->gap) == 0 && pixel_width(span->second) == 0);
    }
    assert((history->dirty[T2725_MASK - 1] & 0xFEu) == 0);
}

static void t2725_exercise(struct evdi_rect rect, int scale)
{
    t2725_history histories[5] = {0};
    frame_exchange_t fifo = FRAME_EXCHANGE_INITIALIZER;
    fifo.width = T2725_W;
    fifo.height = T2725_H;
    fifo.chroma_rows = T2725_ROWS;
    fifo.fill = (frame_slot_t){.dirty = histories[0].dirty, .spans = histories[0].spans};
    fifo.latest = (frame_slot_t){.dirty = histories[1].dirty, .spans = histories[1].spans};
    fifo.write = (frame_slot_t){.dirty = histories[2].dirty, .spans = histories[2].spans};
    raw_ring_t shared = {.width = T2725_W, .height = T2725_H, .slots = 2,
                         .dirty = {histories[3].dirty, histories[4].dirty},
                         .spans = {histories[3].spans, histories[4].spans}};
    frame_exchange_damage_rect(&fifo, rect.x1, rect.y1, rect.x2, rect.y2, scale);
    raw_ring_damage(&shared, rect.x1, rect.y1, rect.x2, rect.y2, scale);
    int admitted_scale = scale >= 1 && scale <= 4 ? scale : 0;
    for (size_t owner = 0; owner < sizeof(histories) / sizeof(*histories); owner++)
        t2725_verify(&histories[owner], &rect, admitted_scale);
}

static void test_t2725_projection(void)
{
    const int scales[] = {INT_MIN, -1, 0, 1, 2, 3, 4, 5, INT_MAX};
    const struct evdi_rect regions[] = {
        {.x1 = 1, .x2 = 9, .y1 = 3, .y2 = 17},
        {.x1 = 12, .x2 = 1, .y1 = 42, .y2 = 1},
        {.x1 = 17, .x2 = 90, .y1 = 17, .y2 = 91},
        {.x1 = -8, .x2 = 90, .y1 = -42, .y2 = 120},
        {.x1 = INT_MIN, .x2 = INT_MAX, .y1 = INT_MAX, .y2 = INT_MIN},
        {.x1 = INT_MIN, .x2 = -1, .y1 = INT_MIN, .y2 = INT_MAX},
        {.x1 = INT_MAX, .x2 = INT_MAX - 1, .y1 = 1, .y2 = 10},
        {.x1 = 5, .x2 = 5, .y1 = 0, .y2 = 2},
        {.x1 = 3, .x2 = 17, .y1 = 4, .y2 = 4},
        {.x1 = 1, .x2 = 9, .y1 = INT_MIN, .y2 = -1},
        {.x1 = 0, .x2 = 3, .y1 = 90, .y2 = INT_MAX},
        {.x1 = 1, .x2 = 2, .y1 = 1, .y2 = 2},
    };
    for (size_t i = 0; i < sizeof(scales) / sizeof(*scales); i++)
        for (size_t j = 0; j < sizeof(regions) / sizeof(*regions); j++)
            t2725_exercise(regions[j], scales[i]);
}
