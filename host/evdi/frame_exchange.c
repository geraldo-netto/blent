#define _GNU_SOURCE
#include "frame_exchange_private.h"
#include "pixel_damage.h"
#include "monotonic.h"
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <errno.h>
#include <stdint.h>
#include <unistd.h>
#include <sys/eventfd.h>

/* Timed waits use absolute CLOCK_MONOTONIC deadlines. */
static int init_monotonic_condition(pthread_cond_t *condition)
{
    pthread_condattr_t attributes;
    if (pthread_condattr_init(&attributes) != 0)
        return 0;
    int status = pthread_condattr_setclock(&attributes, CLOCK_MONOTONIC);
    if (status == 0)
        status = pthread_cond_init(condition, &attributes);
    return pthread_condattr_destroy(&attributes) == 0 && status == 0;
}

void frame_exchange_init(frame_exchange_t *frames)
{
    /* Single initialization (T2947). A descriptor other than -1 is owned by an
       initialization that was never freed, or the exchange was not built with
       FRAME_EXCHANGE_INITIALIZER; neither may be overwritten. */
    int owned = frames->demand_fd != -1 || frames->wake_fd != -1;
    frames->reader_connected = frames->refresh_needed = 0;
    if (owned || !init_monotonic_condition(&frames->ready))
        _Exit(EXIT_FAILURE);
}

int frame_exchange_enable_demand(frame_exchange_t *frames) {
    if (frames->demand_fd >= 0) return 1;
    frames->demand_fd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
    return frames->demand_fd >= 0;
}

int frame_exchange_writer_wake_fd(frame_exchange_t *frames) {
    if (frames->wake_fd < 0) frames->wake_fd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
    return frames->wake_fd;
}

/* EAGAIN means an unread token already exists. The mutex protects state; an
 * eventfd is only a wakeup, never the authority on demand or generation. */
static void signal_eventfd(int fd) {
    if (fd < 0) return;
    uint64_t token = 1;
    while (write(fd, &token, sizeof(token)) < 0 && errno == EINTR) {}
}

void frame_exchange_reader(frame_exchange_t *frames, int connected) {
    if (frames->demand_fd < 0) return;
    pthread_mutex_lock(&frames->mutex);
    if (frames->reader_connected != connected) {
        frames->reader_connected = connected;
        frames->refresh_needed = connected;
        frames->latest_valid = 0;
        frames->generation++;
        signal_eventfd(frames->demand_fd);
    }
    pthread_mutex_unlock(&frames->mutex);
}

int frame_exchange_take_request(frame_exchange_t *frames) {
    if (frames->demand_fd < 0) return 0;
    uint64_t hint;
    while (read(frames->demand_fd, &hint, sizeof(hint)) < 0 && errno == EINTR) {}
    pthread_mutex_lock(&frames->mutex);
    int refresh = frames->reader_connected && frames->refresh_needed;
    pthread_mutex_unlock(&frames->mutex);
    return refresh;
}

int frame_exchange_begin(frame_exchange_t *frames, unsigned *generation) {
    pthread_mutex_lock(&frames->mutex);
    int wanted = frames->demand_fd < 0 || frames->reader_connected;
    if (wanted && frames->refresh_needed) frame_exchange_mark_all(frames);
    *generation = frames->generation;
    pthread_mutex_unlock(&frames->mutex);
    return wanted;
}

static void mark_slot_all(frame_slot_t *slot, const frame_exchange_t *frames)
{
    memset(slot->dirty, 0xFF, (size_t)frames->dirty_bytes);
    pixel_damage_full_spans(slot->spans, frames->chroma_rows, frames->width);
}

static int slot_has_history(const frame_slot_t *slot)
{
    return slot->dirty && slot->spans;
}

static int histories_allocated(const frame_exchange_t *frames)
{
    return slot_has_history(&frames->fill) && slot_has_history(&frames->latest)
        && slot_has_history(&frames->write);
}

void frame_exchange_mark_all(frame_exchange_t *frames)
{
    if (!frames->fill.dirty) return;
    mark_slot_all(&frames->fill, frames);
    mark_slot_all(&frames->latest, frames);
    mark_slot_all(&frames->write, frames);
}

static void mark_region(frame_exchange_t *frames, pixel_span_t rows, pixel_span_t x)
{
    pixel_damage_region(frames->fill.dirty, frames->fill.spans, rows, x);
    pixel_damage_region(frames->latest.dirty, frames->latest.spans, rows, x);
    pixel_damage_region(frames->write.dirty, frames->write.spans, rows, x);
}

void frame_exchange_damage_rect(frame_exchange_t *frames, int x0, int y0, int x1, int y1, int scale)
{
    if (!frames->fill.dirty)
        return;
    pixel_damage_rect_t source = {.columns = {x0, x1}, .rows = {y0, y1}}, region;
    if (pixel_project_damage(source, scale, frames->width, frames->chroma_rows, &region))
        mark_region(frames, region.rows, region.columns);
}

static void free_slot(frame_slot_t *slot)
{
    free(slot->data);
    free(slot->dirty);
    free(slot->spans);
    *slot = (frame_slot_t){0};
}

static void resize_slot(frame_slot_t *slot, const frame_exchange_t *frames)
{
    free_slot(slot);
    slot->data = malloc((size_t)frames->size);
    slot->dirty = malloc((size_t)frames->dirty_bytes);
    slot->spans = malloc((size_t)frames->chroma_rows * sizeof(*slot->spans));
}

void frame_exchange_resize(frame_exchange_t *frames, int width, int height)
{
    frames->width = width;
    frames->height = height;
    /* Packed buffers hold NV12 (Y plane + half-size interleaved CbCr). */
    frames->size = width * height * 3 / 2;
    frames->chroma_rows = height / 2;
    frames->dirty_bytes = (frames->chroma_rows + 7) / 8;

    resize_slot(&frames->fill, frames);
    resize_slot(&frames->latest, frames);
    resize_slot(&frames->write, frames);
    /* Fresh buffers hold nothing, so every row is stale in all of them. */
    if (histories_allocated(frames)) frame_exchange_mark_all(frames);
}

int frame_exchange_allocated(const frame_exchange_t *frames)
{
    return frames->fill.data && frames->latest.data && frames->write.data && histories_allocated(frames);
}

int frame_exchange_quiescent(frame_exchange_t *frames)
{
    pthread_mutex_lock(&frames->mutex);
    int quiescent = !frames->buffers_ready && !frames->writer_busy;
    pthread_mutex_unlock(&frames->mutex);
    return quiescent;
}

/* Mutex held. The generation changes before the token is written, so a writer
 * that drains the token always observes the invalidation (T2923). */
static void invalidate_generation(frame_exchange_t *frames)
{
    frames->latest_valid = 0;
    frames->buffers_ready = 0;
    frames->generation++;
    signal_eventfd(frames->wake_fd);
}

/* The host retires the reader and replaces the FIFO on every pause. Wake a
 * writer waiting for a frame so it gives up that reader now (T2975). */
void frame_exchange_suspend(frame_exchange_t *frames)
{
    pthread_mutex_lock(&frames->mutex);
    invalidate_generation(frames);
    frames->suspended = frames->reader_release = 1;
    pthread_cond_broadcast(&frames->ready);
    pthread_mutex_unlock(&frames->mutex);
}

int frame_exchange_take_release(frame_exchange_t *frames)
{
    pthread_mutex_lock(&frames->mutex);
    int due = frames->reader_release;
    frames->reader_release = 0;
    pthread_mutex_unlock(&frames->mutex);
    return due;
}

int frame_exchange_await_resume(frame_exchange_t *frames, const atomic_int *running)
{
    pthread_mutex_lock(&frames->mutex);
    while (atomic_load(running) && frames->suspended)
    {
        if (pthread_cond_wait(&frames->ready, &frames->mutex) != 0)
            _Exit(EXIT_FAILURE);
    }
    /* The caller holds no reader, so an earlier suspension is settled. */
    frames->reader_release = 0;
    int resumed = atomic_load(running) != 0;
    pthread_mutex_unlock(&frames->mutex);
    return resumed;
}

int frame_exchange_retire(frame_exchange_t *frames)
{
    struct timespec deadline;
    if (clock_gettime(CLOCK_MONOTONIC, &deadline) != 0)
        _Exit(EXIT_FAILURE);
    deadline.tv_sec++;
    pthread_mutex_lock(&frames->mutex);
    invalidate_generation(frames);
    while (frames->writer_busy)
    {
        int result = pthread_cond_timedwait(&frames->ready, &frames->mutex, &deadline);
        if (result == ETIMEDOUT)
            break;
        if (result != 0)
            _Exit(EXIT_FAILURE);
    }
    int released = !frames->writer_busy;
    pthread_mutex_unlock(&frames->mutex);
    return released;
}

static void swap_slots(frame_slot_t *first, frame_slot_t *second)
{
    frame_slot_t saved = *first;
    *first = *second;
    *second = saved;
}

void frame_exchange_publish(frame_exchange_t *frames, long long grabbed_us, unsigned generation)
{
    pthread_mutex_lock(&frames->mutex);
    if (frames->generation != generation)
    {
        pthread_mutex_unlock(&frames->mutex);
        return;
    }
    memset(frames->fill.dirty, 0, (size_t)frames->dirty_bytes);
    frames->fill.grabbed_us = grabbed_us;
    swap_slots(&frames->latest, &frames->fill);
    frames->latest_valid = 1;
    frames->refresh_needed = 0;
    pthread_cond_signal(&frames->ready);
    pthread_mutex_unlock(&frames->mutex);
}

/* Mutex held. A suspension the writer has not served ends every wait: its
 * reader is retired, so no frame may be leased for it (T2975). */
static int frame_awaited(const frame_exchange_t *frames)
{
    return !frames->reader_release && (!frames->buffers_ready || !frames->latest_valid);
}

static void wait_for_frame(frame_exchange_t *frames, const atomic_int *running,
                           const struct timespec *deadline)
{
    while (atomic_load(running) && frame_awaited(frames))
    {
        /* Spurious wakes keep the same absolute deadline. With no cached frame
           only publication or shutdown can make progress: wait on the event. */
        int result = deadline ? pthread_cond_timedwait(&frames->ready, &frames->mutex, deadline)
                              : pthread_cond_wait(&frames->ready, &frames->mutex);
        if (deadline && result == ETIMEDOUT)
            break;
        if (result != 0)
            _Exit(EXIT_FAILURE);
    }
}

static int before_send_time(struct timespec deadline)
{
    struct timespec now = monotonic_now();
    if (now.tv_sec != deadline.tv_sec)
        return now.tv_sec < deadline.tv_sec;
    return now.tv_nsec < deadline.tv_nsec;
}

/* The latest slot stays replaceable. Publication wakes us to recheck stop,
 * mode and time without advancing the absolute schedule. */
static int pacing_awaited(const frame_exchange_t *frames, const struct timespec *deadline)
{
    return frames->buffers_ready && !frames->reader_release && before_send_time(*deadline);
}

static void wait_for_pacing(frame_exchange_t *frames, const atomic_int *running,
                            const struct timespec *deadline)
{
    while (atomic_load(running) && pacing_awaited(frames, deadline))
    {
        int result = pthread_cond_timedwait(&frames->ready, &frames->mutex, deadline);
        if (result == ETIMEDOUT)
            break;
        if (result != 0)
            _Exit(EXIT_FAILURE);
    }
}

int frame_exchange_claim(frame_exchange_t *frames, frame_cursor_t *cursor,
                         const atomic_int *running, const struct timespec *deadline, frame_lease_t *lease)
{
    pthread_mutex_lock(&frames->mutex);
    wait_for_frame(frames, running, deadline);
    wait_for_pacing(frames, running, &cursor->not_before);
    if (!atomic_load(running))
    {
        pthread_mutex_unlock(&frames->mutex);
        return -1;
    }
    if (cursor->generation != frames->generation)
    {
        /* Buffers were reallocated; previous frames->write content is gone */
        cursor->generation = frames->generation;
        cursor->have_frame = 0;
    }
    if (!frames->buffers_ready || frames->reader_release)
    {
        pthread_mutex_unlock(&frames->mutex);
        return 0;
    }
    lease->fresh = 0;
    if (frames->latest_valid)
    {
        swap_slots(&frames->write, &frames->latest);
        frames->latest_valid = 0;
        cursor->have_frame = 1;
        lease->fresh = 1;
    }
    lease->data = frames->write.data;
    lease->size = (size_t)frames->size;
    lease->generation = cursor->generation;
    lease->grabbed_us = frames->write.grabbed_us;
    frames->writer_busy = cursor->have_frame;
    pthread_mutex_unlock(&frames->mutex);

    return cursor->have_frame;
}

void frame_exchange_release(frame_exchange_t *frames) {
    pthread_mutex_lock(&frames->mutex);
    frames->writer_busy = 0;
    /* A writer can also be waiting on this condition during retirement. Wake
       every predicate owner so publication/shutdown cannot consume a release. */
    pthread_cond_broadcast(&frames->ready);
    /* A suspended capture owner does not wait on the condition: wake its event
       loop so the withheld pause acknowledgement follows this release (T2923). */
    if (!frames->buffers_ready) signal_eventfd(frames->demand_fd);
    pthread_mutex_unlock(&frames->mutex);
}

void frame_exchange_free(frame_exchange_t *frames)
{
    if (frames->demand_fd >= 0) close(frames->demand_fd);
    if (frames->wake_fd >= 0) close(frames->wake_fd);
    frames->demand_fd = frames->wake_fd = -1;
    free_slot(&frames->fill);
    free_slot(&frames->latest);
    free_slot(&frames->write);
}

frame_target_t frame_exchange_target(const frame_exchange_t *frames)
{
    return (frame_target_t){frames->fill.data, frames->fill.dirty, frames->fill.spans,
                            frames->width, frames->height};
}
void frame_exchange_dimensions(frame_exchange_t *frames, int width, int height) {
    frames->width = width; frames->height = height;
}
int frame_exchange_is_ready(const frame_exchange_t *frames) { return frames->buffers_ready; }
int frame_exchange_wakeup_fd(const frame_exchange_t *frames) { return frames->demand_fd; }
void frame_exchange_set_ready(frame_exchange_t *frames, int ready) {
    pthread_mutex_lock(&frames->mutex);
    frames->buffers_ready = !!ready;
    if (ready) frames->suspended = 0;
    pthread_cond_signal(&frames->ready);
    pthread_mutex_unlock(&frames->mutex);
}
void frame_exchange_wake(frame_exchange_t *frames) {
    pthread_mutex_lock(&frames->mutex);
    pthread_cond_broadcast(&frames->ready);
    signal_eventfd(frames->wake_fd);
    pthread_mutex_unlock(&frames->mutex);
}
void frame_exchange_update(frame_exchange_t *frames, frame_damage_update_t update, void *context) {
    if (!update) return;
    frame_damage_t damage = {frames};
    pthread_mutex_lock(&frames->mutex);
    update(&damage, context);
    pthread_mutex_unlock(&frames->mutex);
}
void frame_damage_rect(frame_damage_t *damage, int x0, int y0, int x1, int y1, int scale) {
    frame_exchange_damage_rect(damage->frames, x0, y0, x1, y1, scale);
}
void frame_exchange_invalidate(frame_exchange_t *frames) {
    pthread_mutex_lock(&frames->mutex);
    frame_exchange_mark_all(frames);
    pthread_mutex_unlock(&frames->mutex);
}

void frame_exchange_latency_add(frame_exchange_t *frames, long long micros)
{
    if (micros < 0)
        return;
    pthread_mutex_lock(&frames->mutex);
    if (frames->latency_count < LAT_SAMPLES)
        frames->latency[frames->latency_count++] = micros;
    else if (frames->latency_omitted < SIZE_MAX)
        frames->latency_omitted++;
    pthread_mutex_unlock(&frames->mutex);
}

size_t frame_exchange_latency_take(frame_exchange_t *frames, long long *samples, size_t capacity,
                                   size_t *omitted)
{
    if (!samples || !capacity || !omitted)
        return 0;
    pthread_mutex_lock(&frames->mutex);
    size_t count = frames->latency_count;
    if (count > capacity)
        count = capacity;
    memcpy(samples, frames->latency, count * sizeof(*samples));
    frames->latency_count -= count;
    memmove(frames->latency, frames->latency + count, frames->latency_count * sizeof(*samples));
    *omitted = frames->latency_omitted;
    frames->latency_omitted = 0;
    pthread_mutex_unlock(&frames->mutex);
    return count;
}
