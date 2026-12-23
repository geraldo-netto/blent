#ifndef BLENT_CAPTURE_H
#define BLENT_CAPTURE_H
#include <signal.h>
#include "evdi_lib.h"
#include "frame_exchange.h"
#include "conversion.h"
#include "raw_ring.h"
#include "cursor_overlay.h"
#include "capture_control.h"
#include "capture_cadence.h"
#include "capture_stats.h"

/* Event-loop-owned diagnostic cadence. Reset on media pause; no resource,
 * callback or pixel borrow survives a synchronous diagnostic operation. */
typedef struct
{
    long long report_ms;
    int reported;
} capture_progress_trace_t;

/* Event-loop-owned mode, registered framebuffer and capture statistics.
 * EVDI callbacks borrow this context via user_data and never outlive run().
 * The exchange/pool/stop flag must outlive it; conversion completes before
 * publishing, and mode retirement waits for the writer before reallocating. */
typedef struct {
    cursor_overlay_t cursor;
    int cursor_unavailable; /* an unusable image hid the overlay; reported once per episode */
    /* The synchronous FIFO event dispatch coalesces its cursor callbacks into
     * one request, converted at the publication deadline (T2913). */
    enum { CURSOR_DIRECT, CURSOR_BATCH, CURSOR_DIRTY } cursor_batch;
    frame_exchange_t *frames;
    conv_pool_t *conversion;
    atomic_int *running;
    /* Borrowed signal mask, installed only while the loop waits. NULL leaves
     * the thread's mask alone. The caller blocks the stop signals in every
     * thread, so one can neither precede the wait unseen nor run elsewhere. */
    const sigset_t *wait_mask;
    evdi_handle handle;
    int device_index;
    int capture_failed; /* Written and read only by the event-loop thread. */
    capture_control_t *control; /* optional, borrowed for the whole capture loop */
    unsigned char * framebuffer; /* native pixels, or canonical BGRA fallback, with local cursor */
    unsigned char *native_framebuffer; /* owned only for canonical RGBA fallback */
    int swap_rb;
    int normalize_rgba; /* explicit canonical fallback; default uses native order */
    int fb_size;
    int mode_w;
    int mode_h;
    int mode_stride;
    int have_mode;
    int dpms_on;
    int scale;
    int fps;
    long long grab_us;
    capture_stats_t stats;
    capture_cadence_t cadence;
    capture_progress_trace_t display_progress_trace;
    int buffer_registered;
    raw_ring_t *raw_ring;
    capture_publication_t publication; /* shared-ring frames and deferred FIFO cursor frames */
} capture_context_t;
#define CAPTURE_INITIALIZER(exchange, pool, stop) { .frames = (exchange), \
    .conversion = (pool), .running = (stop), .handle = EVDI_INVALID_HANDLE, \
    .device_index = -1, .scale = 1, .fps = 60 }

int capture_run(capture_context_t *capture, evdi_handle handle);
#endif
