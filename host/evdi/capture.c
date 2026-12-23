#define _GNU_SOURCE
#include "capture.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "monotonic.h"
#include <unistd.h>
#include <poll.h>
#include <errno.h>
#include <limits.h>
#include <inttypes.h>
#include <sys/mman.h>

/* libevdi 1.15.0 requests at most 16 kernel damage rectangles. Its public
 * num_rects parameter is output-only. A saturated report invalidates all pixels. */
enum { EVDI_DAMAGE_CAPACITY = 16 };

/* Every admitted framebuffer format packs four bytes per pixel. Validation,
 * geometry and normalization share this one size. */
enum { CAPTURE_PIXEL_BYTES = 4 };

static void on_dpms(int dpms_mode, void *user_data) {
    capture_context_t *capture = user_data;
    capture_cadence_wake(&capture->cadence);
    capture->dpms_on = (dpms_mode == 0) ? 1 : 0;
    fprintf(stderr, "[evdi-helper] DPMS: %d (%s)\n", dpms_mode, capture->dpms_on ? "ON" : "OFF");
}

static pixel_order_t capture_pixel_order(const capture_context_t *capture) {
    return capture->swap_rb && !capture->normalize_rgba ? PIXEL_RGBA : PIXEL_BGRA;
}

static void reject_mode(capture_context_t *capture);

/* Returns 0 after stopping capture; the caller must not publish dst. */
static int capture_to_nv12(capture_context_t *capture, const unsigned char *src, unsigned char *dst,
                         const unsigned char *dirty, const pixel_row_t *spans) {
    frame_target_t target = frame_exchange_target(capture->frames);
    conv_job_t frame = {src, dst, dst + (size_t)target.width * target.height,
        capture->mode_stride, target.width, target.height,
        capture->scale, 0, target.height / 2, dirty,
        spans, capture_pixel_order(capture)};
    if (conv_pool_convert(capture->conversion, &frame)) return 1;
    fprintf(stderr, "[evdi-helper] Conversion job rejected; stopping capture\n");
    reject_mode(capture);
    return 0;
}

static void mark_all_dirty(capture_context_t *capture) {
    if (capture->raw_ring) raw_ring_mark_all(capture->raw_ring);
    else frame_exchange_invalidate(capture->frames);
}

typedef struct {
    capture_context_t *capture;
    const struct evdi_rect *rects;
    int count;
} capture_damage_t;
static void apply_damage(frame_damage_t *sink, void *context) {
    capture_damage_t *damage = context;
    capture_context_t *capture = damage->capture;
    for (int i = 0; i < damage->count; i++) {
        const struct evdi_rect *rect = &damage->rects[i];
        if (capture->raw_ring)
            raw_ring_damage(capture->raw_ring, rect->x1, rect->y1,
                            rect->x2, rect->y2, capture->scale);
        else frame_damage_rect(sink, rect->x1, rect->y1, rect->x2, rect->y2, capture->scale);
    }
}
static void mark_damage(capture_context_t *capture, const struct evdi_rect *rects, int n) {
    capture_damage_t damage = {capture, rects, n};
    if (capture->raw_ring) apply_damage(NULL, &damage);
    else frame_exchange_update(capture->frames, apply_damage, &damage);
}

static void cursor_damage(capture_context_t *capture, cursor_rect_t rect) {
    if (rect.x1 >= rect.x2 || rect.y1 >= rect.y2) return;
    struct evdi_rect damage = {rect.x1, rect.y1, rect.x2, rect.y2};
    mark_damage(capture, &damage, 1);
}

static void restore_cursor(capture_context_t *capture) {
    cursor_damage(capture, cursor_overlay_restore(&capture->cursor, capture->framebuffer, capture->mode_stride));
}

static cursor_rect_t composite_cursor(capture_context_t *capture)
{
    return cursor_overlay_draw(&capture->cursor, capture->framebuffer,
        capture->mode_w, capture->mode_h, capture->mode_stride);
}

static void draw_cursor(capture_context_t *capture)
{
    cursor_damage(capture, composite_cursor(capture));
}

static int capture_active(const capture_context_t *capture)
{
    if (!capture->control)
        return 1;
    return capture->control->current.active;
}

static void publish_frame(capture_context_t *capture)
{
    /* A mode refresh or pixel grab already includes the current cursor. */
    if (capture->cursor_batch == CURSOR_DIRTY)
        capture->cursor_batch = CURSOR_BATCH;
    if (!capture_active(capture))
        return;
    if (!frame_exchange_is_ready(capture->frames) || !capture->framebuffer)
        return;
    if (capture->raw_ring)
    {
        capture->publication.pending = 1;
        return;
    }

    unsigned generation;
    if (!frame_exchange_begin(capture->frames, &generation))
        return;
    /* Reconnecting FIFO readers need a full refresh, otherwise convert only
     * the chroma-aligned regions this particular buffer is missing. */
    frame_target_t target = frame_exchange_target(capture->frames);
    if (!capture_to_nv12(capture, capture->framebuffer, target.data, target.dirty, target.spans)) return;
    frame_exchange_publish(capture->frames, capture->grab_us, generation);
    /* This frame carries any deferred cursor damage and paces the next one. */
    capture->publication.pending = 0;
    capture->publication.sent_ns = monotonic_ns();
}

static void reject_mode(capture_context_t *capture) {
    capture->have_mode = 0;
    frame_exchange_set_ready(capture->frames, 0);
    capture->capture_failed = 1;
    (*capture->running) = 0;
}

typedef struct
{
    uint32_t fourcc;
    pixel_order_t order;
    int alpha;
} drm_pixel_format_t;

/* Both consumers borrow immutable process-lifetime metadata. Only cursor
 * composition consumes alpha. The framebuffer converter ignores byte four. */
static const drm_pixel_format_t *describe_drm_format(uint32_t fourcc)
{
    static const drm_pixel_format_t formats[] = {
        {0x34325258, PIXEL_BGRA, 0}, /* XR24 */
        {0x34325241, PIXEL_BGRA, 1}, /* AR24 */
        {0x34324258, PIXEL_RGBA, 0}, /* XB24 */
        {0x34324241, PIXEL_RGBA, 1}, /* AB24 */
    };
    for (size_t i = 0; i < sizeof(formats) / sizeof(formats[0]); ++i)
    {
        if (formats[i].fourcc == fourcc)
            return &formats[i];
    }
    return NULL;
}

static const drm_pixel_format_t *validate_frame_format(capture_context_t *capture, struct evdi_mode mode)
{
    const drm_pixel_format_t *format = describe_drm_format(mode.pixel_format);
    if (mode.bits_per_pixel != CAPTURE_PIXEL_BYTES * 8 || !format)
    {
        fprintf(stderr, "[evdi-helper] Unsupported framebuffer format; need XRGB/ARGB/XBGR/ABGR8888\n");
        reject_mode(capture);
        return NULL;
    }
    return format;
}

static int validate_mode_dimensions(capture_context_t *capture, struct evdi_mode mode) {
    /* Each output chroma sample reads a complete 2*scale source block.
       Enlarging a tiny output to 2x2 would read outside the source image. */
    if (capture->scale < 1 || capture->scale > 4 || mode.width < 2 * capture->scale || mode.height < 2 * capture->scale ||
            mode.width > (INT_MAX - 63) / CAPTURE_PIXEL_BYTES ||
            (((long long)mode.width * CAPTURE_PIXEL_BYTES + 63) & ~63LL) * mode.height > INT_MAX) {
        fprintf(stderr, "[evdi-helper] Mode dimensions cannot be safely converted at scale %d\n", capture->scale);
        reject_mode(capture);
        return 0;
    }
    return 1;
}

static int retire_mode_buffers(capture_context_t *capture) {
    if (!frame_exchange_retire(capture->frames)) {
        fprintf(stderr, "[evdi-helper] Writer stuck during mode change — stopping capture\n");
        /* The writer still holds its lease: it claims a frame only after its
           pacing wait, so the one-second retirement can expire only inside a
           FIFO write to a reader that has stopped draining. Keep every buffer
           in place until shutdown joins it; replacing the exchange write
           buffer here would pair that old size with a new allocation. */
        capture->have_mode = 0;
        capture->capture_failed = 1;
        (*capture->running) = 0;
        return 0;
    }

    /* This event-loop callback cannot overlap its synchronous pixel grab.
       Unregister removes libevdi's userspace node borrowing the framebuffer;
       remove that borrow before freeing storage. It is not a kernel fence. */
    if (capture->buffer_registered) {
        evdi_unregister_buffer(capture->handle, 0);
        capture->buffer_registered = 0;
    }
    return 1;
}

static int configure_mode_geometry(capture_context_t *capture, struct evdi_mode mode, pixel_order_t order)
{
    int new_swap_rb = order == PIXEL_RGBA;
    int new_w = mode.width;
    int new_h = mode.height;

    /* Same geometry (KWin re-applying the mode)? Keep everything as-is.
       Re-registering on every event is what crashed libevdi before. */
    if (capture->buffer_registered && new_w == capture->mode_w && new_h == capture->mode_h
            && new_swap_rb == capture->swap_rb) {
        fprintf(stderr, "[evdi-helper] Mode unchanged, keeping buffer\n");
        capture_cadence_wake(&capture->cadence);
        return 0;
    }

    if (!retire_mode_buffers(capture)) return 0;

    capture->swap_rb = new_swap_rb;
    capture->cursor.order = capture_pixel_order(capture);
    capture->mode_w = new_w;
    capture->mode_h = new_h;

    int row_bytes = capture->mode_w * CAPTURE_PIXEL_BYTES;
    int aligned_stride = (row_bytes + 63) & ~63;  /* DRM buffers are 64-byte aligned */
    capture->mode_stride = aligned_stride;
    capture->fb_size = capture->mode_stride * capture->mode_h;

    return 1;
}

/* Page-aligned capture storage. MADV_HUGEPAGE is best-effort. The initial
 * dark frame and zeroed tail prefault each byte once, regardless of backing. */
static unsigned char *initial_framebuffer(size_t size)
{
    size_t huge = 2u << 20;
    size_t len = (size + huge - 1) / huge * huge;
    void *aligned = NULL;
    if (posix_memalign(&aligned, huge, len) == 0 && aligned)
    {
        madvise(aligned, len, MADV_HUGEPAGE);
        memset((unsigned char *)aligned + size, 0, len - size);
        return memset(aligned, 0x18, size);
    }
    void *ordinary = malloc(size);
    return ordinary ? memset(ordinary, 0x18, size) : NULL;
}

static void allocate_framebuffer(capture_context_t *capture)
{
    capture->cursor.drawn = (cursor_rect_t){0};
    free(capture->framebuffer);
    free(capture->native_framebuffer);
    capture->native_framebuffer = NULL;
    if (capture->swap_rb && capture->normalize_rgba)
    {
        capture->native_framebuffer = malloc(capture->fb_size);
        if (capture->native_framebuffer)
            memset(capture->native_framebuffer, 0x18, capture->fb_size);
    }
    capture->framebuffer = initial_framebuffer(capture->fb_size);
}

static void allocate_stream_buffers(capture_context_t *capture)
{
    /* Stream dimensions: source divided by the scale, forced even because
       NV12 chroma covers 2x2 luma samples. */
    int width = (capture->mode_w / capture->scale) & ~1;
    int height = (capture->mode_h / capture->scale) & ~1;
    conv_pool_mode(capture->conversion, width, height, capture->scale);
    frame_exchange_dimensions(capture->frames, width, height);
    printf("STREAM_SIZE %d %d\n", width, height);
    fflush(stdout);

    if (capture->raw_ring) {
        if (!raw_ring_resize(capture->raw_ring, width, height))
            reject_mode(capture);
    } else {
        frame_exchange_resize(capture->frames, width, height);
    }

}

static int mode_buffers_allocated(capture_context_t *capture) {
    if (capture->swap_rb && capture->normalize_rgba && !capture->native_framebuffer) return 0;
    if (capture->raw_ring) return capture->framebuffer && !capture->capture_failed;
    return capture->framebuffer && frame_exchange_allocated(capture->frames);
}

static void on_mode_changed(struct evdi_mode mode, void *user_data)
{
    capture_context_t *capture = user_data;
    if (capture->capture_failed) return;
    fprintf(stderr, "[evdi-helper] Mode: %dx%d@%dHz %dbpp fmt=0x%x\n",
            mode.width, mode.height, mode.refresh_rate,
            mode.bits_per_pixel, mode.pixel_format);
    const drm_pixel_format_t *format = validate_frame_format(capture, mode);
    if (!format || !validate_mode_dimensions(capture, mode)) return;
    printf("MODE_CHANGED %d %d %d\n", mode.width, mode.height, mode.refresh_rate);
    fflush(stdout);

    if (!configure_mode_geometry(capture, mode, format->order)) return;

    allocate_framebuffer(capture);
    allocate_stream_buffers(capture);

    if (!mode_buffers_allocated(capture)) {
        fprintf(stderr, "[evdi-helper] Failed to allocate framebuffers\n");
        reject_mode(capture);
        return;
    }

    struct evdi_buffer buf = {
        .id = 0,
        .buffer = capture->native_framebuffer ? capture->native_framebuffer : capture->framebuffer,
        .width = capture->mode_w,
        .height = capture->mode_h,
        .stride = capture->mode_stride,
        .rects = NULL,
        .rect_count = 0,
    };
    evdi_register_buffer(capture->handle, buf);
    capture->buffer_registered = 1;

    /* Mode retirement cleared writer readiness. While paused, keep the
     * registered buffer for display progress and let resume seed the frame. */
    if (capture_active(capture))
    {
        frame_exchange_set_ready(capture->frames, 1);
        draw_cursor(capture);
        publish_frame(capture);
    }

    capture->publication.retry_ns = 0;
    capture->have_mode = 1;
    capture_cadence_wake(&capture->cadence);
    fprintf(stderr, "[evdi-helper] Buffer 0 registered: %dx%d stride=%d (row_bytes=%d)\n",
            capture->mode_w, capture->mode_h, buf.stride, capture->mode_w * CAPTURE_PIXEL_BYTES);
}

static void normalize_framebuffer_rect(capture_context_t *capture, struct evdi_rect rect) {
    pixel_span_t x = pixel_span_clipped(rect.x1, rect.x2, capture->mode_w);
    pixel_span_t y = pixel_span_clipped(rect.y1, rect.y2, capture->mode_h);
    if (x.begin == x.end) return;
    for (int row = y.begin; row < y.end; row++) {
        size_t offset = (size_t)row * capture->mode_stride + (size_t)x.begin * CAPTURE_PIXEL_BYTES;
        conv_copy_rgba_to_bgra(capture->framebuffer + offset,
            capture->native_framebuffer + offset, (size_t)(x.end - x.begin));
    }
}

/* Bound repeated swizzles by a full-frame pass without allocating a union.
 * The native framebuffer retains unchanged pixels, so conservative copies are safe.
 * Subtract clipped areas from a budget to avoid accumulation overflow. */
static int normalize_full_frame(const capture_context_t *capture, const struct evdi_rect *rects, int count) {
    size_t remaining = (size_t)capture->mode_w * capture->mode_h;
    for (int i = 0; i < count; i++) {
        pixel_span_t x = pixel_span_clipped(rects[i].x1, rects[i].x2, capture->mode_w);
        pixel_span_t y = pixel_span_clipped(rects[i].y1, rects[i].y2, capture->mode_h);
        size_t pixels = (size_t)(x.end - x.begin) * (y.end - y.begin);
        if (pixels >= remaining) return 1;
        remaining -= pixels;
    }
    return 0;
}

static void normalize_framebuffer(capture_context_t *capture, const struct evdi_rect *rects, int count) {
    if (!capture->swap_rb || !capture->normalize_rgba || count <= 0) return;
    if (normalize_full_frame(capture, rects, count)) {
        normalize_framebuffer_rect(capture, (struct evdi_rect){0, 0, capture->mode_w, capture->mode_h});
        return;
    }
    for (int i = 0; i < count; i++) normalize_framebuffer_rect(capture, rects[i]);
}

static void normalize_snapshot(capture_context_t *capture, const struct evdi_rect *rects, int count,
                               int full)
{
    if (full)
    {
        struct evdi_rect area = {0, 0, capture->mode_w, capture->mode_h};
        normalize_framebuffer(capture, &area, 1);
        return;
    }
    normalize_framebuffer(capture, rects, count);
}

static int cursor_rect_matches(cursor_rect_t old, cursor_rect_t current)
{
    return old.x1 == current.x1 && old.x2 == current.x2 &&
        old.y1 == current.y1 && old.y2 == current.y2;
}

static int snapshot_overlaps_cursor(const capture_context_t *capture, cursor_rect_t cursor,
                                    const struct evdi_rect *rects, int count)
{
    if (cursor.x1 >= cursor.x2 || cursor.y1 >= cursor.y2) return 0;
    for (int i = 0; i < count; i++)
    {
        pixel_span_t x = pixel_span_clipped(rects[i].x1, rects[i].x2, capture->mode_w);
        pixel_span_t y = pixel_span_clipped(rects[i].y1, rects[i].y2, capture->mode_h);
        if (x.begin < cursor.x2 && cursor.x1 < x.end && y.begin < cursor.y2 && cursor.y1 < y.end)
            return 1;
    }
    return 0;
}

static void snapshot_cursor_damage(capture_context_t *capture, cursor_rect_t restored,
                                   cursor_rect_t redrawn, const struct evdi_rect *rects,
                                   int count, int conservative)
{
    if (!conservative && cursor_rect_matches(restored, redrawn) &&
        !snapshot_overlaps_cursor(capture, redrawn, rects, count))
        return;
    cursor_damage(capture, restored);
    cursor_damage(capture, redrawn);
}

static void grab_snapshot(capture_context_t *capture, int full)
{
    if (!capture_active(capture))
        return;
    struct evdi_rect rects[EVDI_DAMAGE_CAPACITY];
    int num_rects = 0;
    /* The synchronous grab copies pixels. Cursor events are dispatched
       separately on this capture thread. Keep the actual restore and redraw. */
    const cursor_rect_t restored = cursor_overlay_restore(&capture->cursor,
        capture->framebuffer, capture->mode_stride);
    long long t0 = monotonic_us();
    evdi_grab_pixels(capture->handle, rects, &num_rects);
    long long grabbed_us = monotonic_us();
    capture->cadence.last_fallback_grab_ms = grabbed_us / 1000;
    const int saturated = num_rects >= EVDI_DAMAGE_CAPACITY;
    normalize_snapshot(capture, rects, num_rects, full || saturated);
    const cursor_rect_t redrawn = composite_cursor(capture);
    snapshot_cursor_damage(capture, restored, redrawn, rects, num_rects,
                           full || saturated || num_rects < 0);
    capture_stats_record(&capture->stats, grabbed_us - t0, num_rects > 0);
    if (num_rects > 0)
    {
        capture_cadence_wake(&capture->cadence);
        capture->grab_us = grabbed_us;
        /* Under the swap lock: the writer thread reassigns the mask pointers
           when it takes a frame, so touching them unlocked would race.
           A saturated or out-of-contract report never indexes the native array. */
        if (saturated)
            mark_all_dirty(capture);
        else
            mark_damage(capture, rects, num_rects);
        publish_frame(capture);
    }
}

static void grab_now(capture_context_t *capture)
{
    grab_snapshot(capture, 0);
}

static void on_crtc_state(int state, void *user_data) {
    (void)user_data;
    fprintf(stderr, "[evdi-helper] CRTC state: %d\n", state);
}

static int cursor_event_image(struct evdi_cursor_set event, cursor_image_t *image)
{
    const drm_pixel_format_t *format = describe_drm_format(event.pixel_format);
    if (!format)
        return 0;
    image->alpha = format->alpha;
    image->swap_rb = format->order == PIXEL_RGBA;
    image->pixels = (const unsigned char *)event.buffer;
    image->length = event.buffer_length;
    image->width = event.width; image->height = event.height; image->stride = event.stride;
    return 1;
}

static void publish_cursor(capture_context_t *capture)
{
    capture_cadence_wake(&capture->cadence);
    draw_cursor(capture);
    capture->grab_us = monotonic_us();
    if (capture->cursor_batch == CURSOR_BATCH)
        capture->cursor_batch = CURSOR_DIRTY;
    if (capture->cursor_batch == CURSOR_DIRECT)
        publish_frame(capture);
}

/* Store an enabled event's image. Returns NULL, or why it cannot be drawn.
 * libevdi transfers the allocated image; it is consumed on every path. */
static const char *take_cursor_image(capture_context_t *capture, struct evdi_cursor_set event)
{
    cursor_image_t image = {0};
    const char *reason = NULL;
    if (!event.buffer || !event.width || !event.height)
        reason = "empty image";
    else if (!cursor_event_image(event, &image))
        reason = "format";
    if (reason)
    {
        free(event.buffer);
        return reason;
    }
    return cursor_overlay_take(&capture->cursor, &image) ? NULL : "storage";
}

/* An unusable image hides the overlay and capture continues (T2927). Cursor
 * events arrive at pointer rate, so only the first failure of an episode and
 * the valid image that ends it are reported. */
static void settle_cursor_image(capture_context_t *capture, const char *reason)
{
    int unavailable = reason != NULL;
    if (unavailable)
        cursor_overlay_set(&capture->cursor, NULL);
    if (unavailable && !capture->cursor_unavailable)
        fprintf(stderr, "[evdi-helper] Cursor image unusable (%s); capture continues without a drawn cursor\n",
                reason);
    if (!unavailable && capture->cursor_unavailable)
        fprintf(stderr, "[evdi-helper] Cursor image usable again; drawing the cursor\n");
    capture->cursor_unavailable = unavailable;
}

static void on_cursor_set(struct evdi_cursor_set event, void *user_data) {
    capture_context_t *capture = user_data;
    if (capture->capture_failed) {
        free(event.buffer);
        return;
    }
    restore_cursor(capture);
    if (event.enabled)
        settle_cursor_image(capture, take_cursor_image(capture, event));
    else {
        free(event.buffer);
        cursor_overlay_set(&capture->cursor, NULL);
    }
    publish_cursor(capture);
}

static void on_cursor_move(struct evdi_cursor_move event, void *user_data) {
    capture_context_t *capture = user_data;
    if (capture->capture_failed) return;
    restore_cursor(capture);
    /* EVDI events already report the plane top-left; do not subtract hotspot. */
    capture->cursor.x = event.x; capture->cursor.y = event.y;
    publish_cursor(capture);
}

static long long capture_wait_ns(capture_context_t *capture, long long now_ns)
{
    /* Quiescent or modeless capture waits only for native notifications. */
    if (!capture_active(capture) || !capture->have_mode)
        return 100000000;
    return capture_request_wait_ns(&capture->cadence, now_ns);
}

/* The helper registers only buffer 0. Read its accumulated dirty rectangles
 * directly at the deadline, as for paused flip service and resume. An EVDI
 * one-shot request can survive arbitrarily long without damage and has no
 * query or cancel operation. Mixing it with timed reads violates its contract. */
static void capture_if_due(capture_context_t *capture, long long now_ns, long long period_ns)
{
    if (capture_request_wait_ns(&capture->cadence, now_ns) > 0)
        return;
    capture_cadence_schedule(&capture->cadence, now_ns, period_ns);
    long long previous = capture->stats.grab_count;
    grab_now(capture);
    if (capture->stats.grab_count == previous)
        capture_cadence_empty(&capture->cadence, now_ns);
}

static int capture_wakeup_fd(const capture_context_t *capture) {
    if (!capture) return -1;
    if (capture->raw_ring) return capture->raw_ring->socket;
    return frame_exchange_wakeup_fd(capture->frames);
}

static void resume_capture(capture_context_t *capture)
{
    if (!capture->have_mode || capture->capture_failed)
        return;
    mark_all_dirty(capture);
    frame_exchange_set_ready(capture->frames, 1);
    capture_cadence_wake(&capture->cadence);
    capture->cadence.next_request_ns = monotonic_ns() + capture_period_ns(capture->fps);
    capture->publication.retry_ns = 0;
    capture->publication.sent_ns = 0;
    long long previous = capture->stats.grab_count;
    /* A queued flip must be acknowledged before any new update request (T599).
     * Even an unchanged image must seed the new encoder's first full frame. */
    grab_snapshot(capture, 1);
    capture->cadence.last_fallback_grab_ms = monotonic_ms();
    if (capture->stats.grab_count == previous)
        publish_frame(capture);
}

static void apply_capture_activity(capture_context_t *capture)
{
    if (capture_active(capture))
        resume_capture(capture);
    else
    {
        capture->cadence.last_fallback_grab_ms = monotonic_ms();
        capture->display_progress_trace.reported = 0;
        /* Invalidate exactly once and wake the writer, without waiting for it
         * (T2923). Its lease and all original buffers stay owned; later
         * iterations observe completion without manufacturing a lease. */
        frame_exchange_suspend(capture->frames);
        capture->publication.pending = 0;
    }
}

static int acknowledge_capture_activity(capture_context_t *capture)
{
    if (!capture || !capture->control)
        return 1;
    if (!capture_active(capture) && !frame_exchange_quiescent(capture->frames))
        return 1;
    return capture_control_ack(capture->control) >= 0;
}

static int service_capture_control(capture_context_t *capture)
{
    if (!capture || !capture->control)
        return 1;
    int changed = capture_control_poll(capture->control);
    if (changed < 0)
        return 0;
    if (changed)
        apply_capture_activity(capture);
    return acknowledge_capture_activity(capture);
}

static int capture_event_count(capture_context_t *capture, struct pollfd *fds)
{
    if (capture && capture->control)
    {
        capture_control_t *control = capture->control;
        fds[2] = (struct pollfd){.fd = -1, .events = POLLIN};
        if (control->current.sequence == control->acknowledged)
            fds[2].fd = control->fd;
        return 3;
    }
    return capture_wakeup_fd(capture) >= 0 ? 2 : 1;
}

static void finish_fifo_events(capture_context_t *capture, const struct pollfd *fds)
{
    int cursor = capture->cursor_batch == CURSOR_DIRTY;
    capture->cursor_batch = CURSOR_DIRECT;
    int refresh = capture_wakeup_fd(capture) >= 0 && (fds[1].revents & POLLIN) &&
                  frame_exchange_take_request(capture->frames);
    /* Cursor damage is already recorded. Its conversion waits for the
     * publication deadline, so a burst of batches converts once (T2913). */
    if (cursor)
        capture->publication.pending = 1;
    if (refresh)
        publish_frame(capture);
}

static void dispatch_capture_events(evdi_handle handle, struct evdi_event_context *events, struct pollfd *fds,
                                    int ready)
{
    if (ready <= 0)
        return;
    capture_context_t *capture = events->user_data;
    int fifo = capture && !capture->raw_ring;
    if (fifo)
        capture->cursor_batch = CURSOR_BATCH;
    if (fds->revents & POLLIN)
        evdi_handle_events(handle, events);
    if (!fifo)
        return;
    finish_fifo_events(capture, fds);
}

/* ppoll delivers a blocked signal only when it finds no ready descriptor, so
 * back-to-back events could hold a stop signal pending indefinitely. Open the
 * mask once after a ready return: a pending signal runs its handler here. */
static void deliver_pending_signals(const sigset_t *wait_mask, int ready)
{
    if (ready <= 0 || !wait_mask)
        return;
    sigset_t blocked;
    pthread_sigmask(SIG_SETMASK, wait_mask, &blocked);
    pthread_sigmask(SIG_SETMASK, &blocked, NULL);
}

static int poll_capture_events(evdi_handle handle, struct evdi_event_context *evtctx, struct pollfd *fd,
                               long long wait_ns)
{
    capture_context_t *capture = evtctx->user_data;
    /* Retry only an already admitted transition before waiting. New requests
     * are read after poll, including arrivals after its readiness snapshot. */
    if (!acknowledge_capture_activity(capture))
        return -1;
    int count = capture_event_count(capture, fd);
    /* The kernel receives the nanosecond remainder, not whole milliseconds. */
    struct timespec timeout = {.tv_sec = wait_ns / 1000000000, .tv_nsec = wait_ns % 1000000000};
    const sigset_t *wait_mask = capture ? capture->wait_mask : NULL;
    int ret = ppoll(fd, count, &timeout, wait_mask);
    deliver_pending_signals(wait_mask, ret);
    if (ret < 0)
    {
        if (errno == EINTR)
            return 0;
        fprintf(stderr, "[evdi-helper] ppoll() error: %s\n", strerror(errno));
        return -1;
    }
    if (fd->revents & (POLLHUP | POLLERR | POLLNVAL))
    {
        fprintf(stderr, "[evdi-helper] Event channel failed (poll flags 0x%x)\n", fd->revents);
        return -1;
    }
    /* Apply pause before dispatching a simultaneously queued pixel callback. */
    if (!service_capture_control(capture))
        return -1;
    dispatch_capture_events(handle, evtctx, fd, ret);
    return 1;
}

static int shared_capture_ready(capture_context_t *capture, long long now_ns)
{
    if (!capture_active(capture))
        return 0;
    if (!capture->have_mode || !frame_exchange_is_ready(capture->frames))
        return 0;
    return now_ns >= capture_publication_deadline_ns(&capture->publication, &capture->cadence,
                                                     capture_period_ns(capture->fps));
}

static int publish_shared_capture(capture_context_t *capture)
{
    long long now = monotonic_ns();
    if (!capture->raw_ring || !shared_capture_ready(capture, now))
        return 1;
    /* Setup/release hints cancel this deadline. A lost hint or full socket
     * costs at most 100 ms before another attempt. Keep the latest damage. */
    capture->publication.retry_ns = now + 100000000;
    uint32_t slot;
    unsigned char *pixels = raw_ring_acquire(capture->raw_ring, &slot);
    if (!pixels)
        return 1; /* Keep latest unencoded update pending while all slots are leased. */
    raw_ring_t *ring = capture->raw_ring;
    if (!capture_to_nv12(capture, capture->framebuffer, pixels, ring->dirty[slot], ring->spans[slot]))
        return 0;
    raw_ring_converted(ring, slot);
    int result = raw_ring_publish(capture->raw_ring, slot, capture->grab_us);
    if (result < 0)
        return 0;
    if (result > 0)
    {
        capture->publication.retry_ns = 0;
        capture->publication.sent_ns = now;
        capture->publication.pending = 0;
    }
    return 1;
}

static int service_shared_capture(capture_context_t *capture, short readiness)
{
    if (!capture->raw_ring)
        return 1;
    if (readiness & (POLLIN | POLLHUP | POLLERR | POLLNVAL))
    {
        if (!raw_ring_service(capture->raw_ring))
            return 0;
        capture->publication.retry_ns = 0;
    }
    return publish_shared_capture(capture);
}

/* The FIFO path converts a deferred cursor frame once its deadline arrives:
 * immediately after an idle period, otherwise at most one read period after
 * the cursor moved. One attempt retires the request; without a reader or a
 * ready exchange the recorded damage waits for the next published frame. */
static void publish_fifo_cursor(capture_context_t *capture)
{
    capture_publication_t *publication = &capture->publication;
    if (capture->raw_ring || !publication->pending)
        return;
    long long deadline =
        capture_publication_deadline_ns(publication, &capture->cadence, capture_period_ns(capture->fps));
    if (monotonic_ns() < deadline)
        return;
    publication->pending = 0;
    publish_frame(capture);
}

/* Shared capture always has a publication deadline; FIFO capture only while
 * a cursor frame is deferred. */
static long long publication_wait_ns(capture_context_t *capture, long long now_ns, long long wait_ns)
{
    if (!capture_active(capture) || !capture->have_mode)
        return wait_ns;
    if (!capture->raw_ring && !capture->publication.pending)
        return wait_ns;
    long long due = capture_publication_wait_ns(&capture->publication, &capture->cadence,
                                                capture_period_ns(capture->fps), now_ns);
    return due < wait_ns ? due : wait_ns;
}

static int capture_tick(capture_context_t *capture, long long request_period_ns, short readiness)
{
    if (capture_active(capture) && capture->have_mode)
    {
        long long now = monotonic_ms();
        capture_if_due(capture, monotonic_ns(), request_period_ns);
        capture_stats_report(&capture->stats, capture->frames, now, capture->have_mode, capture->dpms_on);
    }
    /* Publish once, after any simultaneous fresh grab. */
    publish_fifo_cursor(capture);
    return service_shared_capture(capture, readiness);
}

/* A begin record precedes the native call; its matching end only reports
 * synchronous return, not imported-buffer safety or DRM event identity. The
 * original control sequence is scoped by this helper process in the journal.
 * At most one pair per five seconds, plus the first grab of each pause. */
static int trace_display_progress(capture_context_t *capture, long long now)
{
    capture_progress_trace_t *trace = &capture->display_progress_trace;
    if (trace->reported && now - trace->report_ms < 5000)
        return 0;
    trace->reported = 1;
    trace->report_ms = now;
    fprintf(stderr, "[evdi-helper] display-progress begin sequence=%" PRIu64 "\n",
            capture->control->current.sequence);
    return 1;
}

/* The connected DRM output remains owned while media work is paused. Stock
 * EVDI acknowledges its deferred flips from GRABPIX, so continue only that
 * minimum backend service, at most 10Hz. The event-loop-owned registered native
 * buffer is distinct from leased FIFO/NV12 slots. No conversion, publication,
 * new update request, disconnect or allocation belongs to this operation.
 * Resume takes a full snapshot because these grabs consumed native damage. */
static void service_display_progress(capture_context_t *capture, evdi_handle handle)
{
    if (capture_active(capture) || !capture->have_mode || capture->capture_failed ||
        !capture->buffer_registered || !*capture->running)
        return;
    long long now = monotonic_ms();
    if (now - capture->cadence.last_fallback_grab_ms < 100)
        return;
    capture->cadence.last_fallback_grab_ms = now;
    restore_cursor(capture);
    struct evdi_rect rects[EVDI_DAMAGE_CAPACITY];
    int count = 0;
    long long started = monotonic_us();
    int traced = trace_display_progress(capture, now);
    evdi_grab_pixels(handle, rects, &count);
    if (traced)
        fprintf(stderr, "[evdi-helper] display-progress end sequence=%" PRIu64 " elapsed_us=%lld\n",
                capture->control->current.sequence, monotonic_us() - started);
}

int capture_run(capture_context_t *capture, evdi_handle handle)
{
    struct evdi_event_context evtctx = {
        .dpms_handler = on_dpms,
        .mode_changed_handler = on_mode_changed,
        .crtc_state_handler = on_crtc_state,
        .cursor_set_handler = on_cursor_set,
        .cursor_move_handler = on_cursor_move,
        .user_data = capture,
    };

    struct pollfd fds[3] = {0};
    fds[0].fd = evdi_get_event_ready(handle);
    fds[0].events = POLLIN;
    fds[1].fd = capture_wakeup_fd(capture);
    fds[1].events = POLLIN;

    long long started_ms = monotonic_ms();
    capture_stats_begin(&capture->stats, started_ms);
    if (!capture_active(capture))
    {
        capture->cadence.last_fallback_grab_ms = started_ms;
        capture->display_progress_trace.reported = 0;
    }
    long long request_period_ns = capture_period_ns(capture->fps);

    while ((*capture->running))
    {
        /* One clock observation serves the read and publication deadlines. */
        long long now_ns = monotonic_ns();
        long long wait_ns = publication_wait_ns(capture, now_ns, capture_wait_ns(capture, now_ns));

        int ret = poll_capture_events(handle, &evtctx, fds, wait_ns);
        if (ret < 0)
            return 1;
        if (ret == 0)
            continue;
        service_display_progress(capture, handle);
        if (!capture_tick(capture, request_period_ns, fds[1].revents))
            return 1;
    }
    return capture->capture_failed;
}
