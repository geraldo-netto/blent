/* T380: link public module interfaces as separate translation units. */
#define _GNU_SOURCE
#include "conversion_private.h"
#include "frame_exchange_private.h"
#include "fifo_writer.h"
#include "capture.h"
#include "writer.h"
#include <assert.h>
#include <limits.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <fcntl.h>
#include <limits.h>
#include <sys/wait.h>

static void conversion_case(conv_pool_t *pool, int scale) {
    unsigned char source[40 * 8], actual[96], reference[96];
    for (size_t i = 0; i < sizeof(source); i++) source[i] = (unsigned char)(i * 37);
    memset(actual, 0xDA, sizeof(actual));
    memset(reference, 0xDA, sizeof(reference));
    int width = 8 / scale;
    unsigned char dirty = 0x05;
    conv_job_t job = {source, actual, actual + width * width,
        40, width, width, scale, 0, width / 2, &dirty, NULL, PIXEL_BGRA};
    conv_pool_convert(pool, &job);
    conv_pool_t serial = CONV_POOL_INITIALIZER;
    job.ydst = reference;
    job.uvdst = reference + width * width;
    conv_pool_convert(&serial, &job);
    assert(memcmp(actual, reference, sizeof(actual)) == 0);
    conv_pool_destroy(&serial);
}

static void *convert_independently(void *context) {
    conv_pool_t *pool = context;
    for (int i = 0; i < 20; i++) {
        conversion_case(pool, 1);
        conversion_case(pool, 2);
        conversion_case(pool, 4);
    }
    return NULL;
}

static void independent_pools(void) {
    conv_pool_t first = CONV_POOL_INITIALIZER, second = CONV_POOL_INITIALIZER;
    conv_pool_start(&first, 4);
    conv_pool_start(&second, 2);
    pthread_t a, b;
    assert(pthread_create(&a, NULL, convert_independently, &first) == 0);
    assert(pthread_create(&b, NULL, convert_independently, &second) == 0);
    pthread_join(a, NULL);
    pthread_join(b, NULL);
    conv_pool_destroy(&first);
    conv_pool_destroy(&second);
}

static void destroy_exchange(frame_exchange_t *frames) {
    frame_exchange_free(frames);
    pthread_cond_destroy(&frames->ready);
    pthread_mutex_destroy(&frames->mutex);
}

static void leased_frame_history(void) {
    frame_exchange_t frames = FRAME_EXCHANGE_INITIALIZER;
    frame_exchange_init(&frames);
    frame_exchange_resize(&frames, 8, 8);
    assert(frame_exchange_allocated(&frames));
    frames.buffers_ready = 1;
    atomic_int running = 1;
    const struct timespec deadline = {0};
    frame_cursor_t cursor = {.generation = UINT_MAX};
    frame_lease_t lease;
    memset(frames.fill.data, 0x71, frames.size);
    unsigned char *published = frames.fill.data, *history = frames.fill.dirty;
    frame_exchange_publish(&frames, 123, frames.generation);
    assert(frame_exchange_claim(&frames, &cursor, &running, &deadline, &lease) == 1);
    assert(lease.data == published && frames.write.dirty == history);
    assert(lease.size == 96 && lease.fresh && lease.grabbed_us == 123);
    assert(frames.writer_busy && history[0] == 0);
    frame_exchange_damage_rect(&frames, 0, 2, 8, 4, 1);
    assert(history[0] == 2 && (frames.fill.dirty[0] & 2));
    memset(frames.fill.data, 0x22, frames.size);
    frame_exchange_publish(&frames, 456, frames.generation);
    assert(lease.data[0] == 0x71 && "T380: publication overwrote writer lease");
    frame_exchange_release(&frames);
    assert(frame_exchange_claim(&frames, &cursor, &running, &deadline, &lease) == 1);
    assert(lease.data[0] == 0x22 && lease.grabbed_us == 456);
    /* Retirement fails closed while an outstanding lease may read old data. */
    const unsigned char *held = lease.data;
    assert(!frame_exchange_retire(&frames));
    assert(held[0] == 0x22 && !frames.buffers_ready);
    frame_exchange_release(&frames);
    assert(frame_exchange_retire(&frames));
    frame_exchange_resize(&frames, 4, 4);
    frames.buffers_ready = 1;
    assert(frame_exchange_claim(&frames, &cursor, &running, &deadline, &lease) == 0);
    running = 0;
    assert(frame_exchange_claim(&frames, &cursor, &running, &deadline, &lease) == -1);
    destroy_exchange(&frames);
}

static void independent_fifo_epochs(void) {
    atomic_int running = 1;
    atomic_uint generation = 7;
    fifo_writer_t a = FIFO_WRITER_INITIALIZER(&running, &generation);
    fifo_writer_t b = FIFO_WRITER_INITIALIZER(&running, &generation);
    int first[2], second[2];
    assert(pipe2(first, O_NONBLOCK) == 0 && pipe2(second, O_NONBLOCK) == 0);
    a.fd = first[1]; b.fd = second[1];
    const unsigned char data[] = {1, 2, 3};
    assert(fifo_writer_write(&a, data, sizeof(data), 7) == 0);
    generation++;
    assert(fifo_writer_write(&b, data, sizeof(data), 7) == sizeof(data));
    unsigned char readback[3];
    assert(read(first[0], readback, 3) == 3 && memcmp(data, readback, 3) == 0);
    assert(read(second[0], readback, 3) == -1);
    assert(fifo_writer_write(&b, data, sizeof(data), 8) == 0);
    fifo_writer_close(&a); fifo_writer_close(&b);
    assert(a.fd == -1 && b.fd == -1);
    close(first[0]); close(second[0]);
}

/* A fake EVDI source dispatches one mode into the supplied capture context. */
struct evdi_device_context { int fd; capture_context_t *capture; };
evdi_selectable evdi_get_event_ready(evdi_handle handle) { return handle->fd; }
void evdi_register_buffer(evdi_handle handle, struct evdi_buffer buffer) {
    assert(buffer.buffer == handle->capture->framebuffer);
    assert(buffer.width == 8 && buffer.height == 8);
}
void evdi_unregister_buffer(evdi_handle handle, int id) { (void)handle; assert(id == 0); }
bool evdi_request_update(evdi_handle handle, int id) { (void)handle; (void)id; return false; }
void evdi_grab_pixels(evdi_handle handle, struct evdi_rect *rects, int *count) {
    (void)handle; (void)rects; *count = 0;
}
void evdi_handle_events(evdi_handle handle, struct evdi_event_context *events) {
    assert(events->user_data == handle->capture);
    struct evdi_mode mode = {.width = 8, .height = 8, .refresh_rate = 60,
        .bits_per_pixel = 32, .pixel_format = 0x34325258};
    events->mode_changed_handler(mode, events->user_data);
    *handle->capture->running = 0;
}

static void callback_context(void) {
    frame_exchange_t frames = FRAME_EXCHANGE_INITIALIZER;
    frame_exchange_init(&frames);
    conv_pool_t pool = CONV_POOL_INITIALIZER;
    atomic_int running = 1;
    capture_context_t capture = CAPTURE_INITIALIZER(&frames, &pool, &running);
    int channel[2];
    assert(pipe(channel) == 0 && write(channel[1], "x", 1) == 1);
    struct evdi_device_context handle = {channel[0], &capture};
    capture.handle = &handle;
    assert(capture_run(&capture, &handle) == 0);
    assert(capture.have_mode && capture.buffer_registered && frames.latest_valid);
    assert(frames.width == 8 && frames.height == 8);
    free(capture.framebuffer);
    conv_pool_destroy(&pool);
    destroy_exchange(&frames);
    close(channel[0]); close(channel[1]);
}

/* T823: consumers use borrowed values and atomic operations, not lock layout. */
static void t823_damage(frame_damage_t *damage, void *context) {
    int scale = *(int *)context;
    frame_damage_rect(damage, INT_MIN, INT_MIN, INT_MAX, INT_MAX, scale);
}
static void t823_exchange_contract(void) {
    frame_exchange_t frames = FRAME_EXCHANGE_INITIALIZER;
    frame_exchange_init(&frames);
    assert(frame_exchange_wakeup_fd(&frames) == -1);
    frame_exchange_dimensions(&frames, 8, 8);
    frame_exchange_resize(&frames, 8, 8);
    assert(frame_exchange_allocated(&frames));
    frame_target_t target = frame_exchange_target(&frames);
    assert(target.width == 8 && target.height == 8 && target.data == frames.fill.data);
    assert(target.dirty == frames.fill.dirty && target.spans == frames.fill.spans);
    frame_exchange_update(&frames, NULL, NULL);
    for (int scale = -2; scale <= 6; scale++) {
        memset(frames.fill.dirty, 0, (size_t)frames.dirty_bytes);
        frame_exchange_update(&frames, t823_damage, &scale);
        assert(!!frames.fill.dirty[0] == (scale >= 1 && scale <= 4));
    }
    frame_exchange_invalidate(&frames);
    assert(frames.fill.dirty[0] == 255);
    assert(!frame_exchange_is_ready(&frames));
    frame_exchange_set_ready(&frames, 1);
    assert(frame_exchange_is_ready(&frames));
    frame_exchange_set_ready(&frames, 0);
    frame_exchange_wake(&frames);
    for (int n = -2; n < LAT_SAMPLES + 10; n++) frame_exchange_latency_add(&frames, n);
    frame_exchange_latency_add(&frames, 1000000);
    frame_exchange_latency_add(&frames, LLONG_MAX);
    long long samples[LAT_SAMPLES];
    size_t omitted = 0;
    assert(frame_exchange_latency_take(&frames, NULL, SIZE_MAX, &omitted) == 0);
    assert(frame_exchange_latency_take(&frames, samples, 0, &omitted) == 0);
    assert(frame_exchange_latency_take(&frames, samples, 7, NULL) == 0);
    assert(frame_exchange_latency_take(&frames, samples, 7, &omitted) == 7);
    assert(omitted == 12);
    for (int n = 0; n < 7; n++)
        assert(samples[n] == n);
    assert(frame_exchange_latency_take(&frames, samples, SIZE_MAX, &omitted) == LAT_SAMPLES - 7);
    assert(omitted == 0);
    for (int n = 0; n < LAT_SAMPLES - 7; n++)
        assert(samples[n] == n + 7);
    assert(frame_exchange_latency_take(&frames, samples, LAT_SAMPLES, &omitted) == 0);
    destroy_exchange(&frames);
}

/* T2947: an exchange is initialized once. frame_exchange_free returns both
 * descriptors and permits one more initialization. Initializing an exchange
 * that still owns a descriptor, or one built without
 * FRAME_EXCHANGE_INITIALIZER, ends the process instead of leaking them. */
static int t2947_open_descriptors(void) {
    int count = 0;
    for (int fd = 0; fd < 1024; fd++) count += fcntl(fd, F_GETFD) != -1;
    return count;
}

static int t2947_initialization_status(frame_exchange_t *frames) {
    pid_t child = fork();
    assert(child >= 0);
    if (child == 0) {
        frame_exchange_init(frames);
        _exit(0);
    }
    int status = 0;
    assert(waitpid(child, &status, 0) == child && WIFEXITED(status));
    return WEXITSTATUS(status);
}

static void t2947_single_initialization(void) {
    frame_exchange_t frames = FRAME_EXCHANGE_INITIALIZER;
    int before = t2947_open_descriptors();
    for (int cycle = 0; cycle < 4; cycle++) {
        frame_exchange_init(&frames);
        assert(frame_exchange_enable_demand(&frames) && frame_exchange_writer_wake_fd(&frames) >= 0);
        assert(t2947_open_descriptors() == before + 2);
        frame_exchange_free(&frames);
        assert(pthread_cond_destroy(&frames.ready) == 0);
        assert(t2947_open_descriptors() == before && "T2947: free must return both descriptors");
    }
    assert(t2947_initialization_status(&frames) == 0 && "T2947: a freed exchange may be initialized again");
    frame_exchange_init(&frames);
    assert(frame_exchange_enable_demand(&frames));
    assert(t2947_initialization_status(&frames) == EXIT_FAILURE &&
           "T2947: a second initialization must not drop a live demand descriptor");
    frame_exchange_free(&frames);
    assert(pthread_cond_destroy(&frames.ready) == 0);
    frame_exchange_init(&frames);
    assert(frame_exchange_writer_wake_fd(&frames) >= 0);
    assert(t2947_initialization_status(&frames) == EXIT_FAILURE &&
           "T2947: a second initialization must not drop a live wake descriptor");
    destroy_exchange(&frames);
    frame_exchange_t zeroed;
    memset(&zeroed, 0, sizeof(zeroed));
    assert(t2947_initialization_status(&zeroed) == EXIT_FAILURE &&
           "T2947: an exchange must be built with FRAME_EXCHANGE_INITIALIZER");
}

int main(void) {
    alarm(15);
    t2947_single_initialization();
    t823_exchange_contract();
    independent_pools();
    leased_frame_history();
    independent_fifo_epochs();
    callback_context();
    return 0;
}
