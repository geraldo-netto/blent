#define _GNU_SOURCE
#include "writer.h"
#include "idle_control.h"
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "monotonic.h"
#include <unistd.h>

/* Keep idle input for decoder watchdogs and CLI wall-clock IDR scheduling. */
#define IDLE_KEEPALIVE_MS 200
static int writer_idle_ms(writer_context_t *writer, const idle_control_reader_t *reader)
{
    int interval = idle_control_reader_interval(reader, writer->idle_control, writer->fifo->fd,
                                                monotonic_ms());
    return interval ? interval : IDLE_KEEPALIVE_MS;
}

static void record_latency(writer_context_t *writer, long long grab_us)
{
    if (grab_us <= 0)
        return;
    long long d = monotonic_us() - grab_us;
    frame_exchange_latency_add(writer->frames, d);
}

typedef struct
{
    long period_ns;
    long long last_write_ms;
    /* Next idle decision; each actual decision revalidates original advice. */
    long long idle_due_ms;
    frame_cursor_t frame;
    frame_lease_t lease;
    idle_control_reader_t idle;
} writer_state_t;

static void add_period(struct timespec *time, long period_ns)
{
    time->tv_nsec += period_ns;
    while (time->tv_nsec >= 1000000000L)
    {
        time->tv_nsec -= 1000000000L;
        time->tv_sec += 1;
    }
}

/* T2975: the host retires the reader and replaces the FIFO inode on every
 * pause and on every encoder replacement that keeps this helper. Give up a
 * retired pipe while idle, so the next frame is converted once, for the new
 * reader, and the old pipe and its queued bytes are freed. */
static void drop_reader(writer_context_t *writer)
{
    fifo_writer_release(writer->fifo);
    frame_exchange_reader(writer->frames, 0);
}

static void release_suspended_reader(writer_context_t *writer)
{
    if (frame_exchange_take_release(writer->frames))
        drop_reader(writer);
}

static int ensure_writer_fifo(writer_context_t *writer)
{
    if (writer->fifo->fd < 0)
    {
        /* The path still names the retired FIFO until the host replaces it:
           reopen only once capture has resumed. */
        if (!frame_exchange_await_resume(writer->frames, writer->running))
            return 0;
        writer->fifo->fd = fifo_writer_open(writer->fifo);
        if (writer->fifo->fd < 0)
        {
            /* No reader yet: poll slowly instead of spinning. The bounded retry
               stays (T2916): a reader blocked in a blocking open of the FIFO,
               as the stock FFmpeg CLI is, raises no inotify IN_OPEN event
               until a writer opens it, so an event wait would never attach it
               (measured on Linux 7.0.0-48-generic, 2026-12-23). */
            struct timespec idle = {.tv_sec = 0, .tv_nsec = 50000000L};
            nanosleep(&idle, NULL);
            return 0;
        }
        frame_exchange_reader(writer->frames, 1);
    }
    return 1;
}

/* The exchange owns locking and publishes a generation-tagged lease. */
static int claim_writer_frame(writer_context_t *writer, writer_state_t *state, int *size, int *fresh)
{
    long long due = state->idle_due_ms;
    if (due == 0)
        due = state->last_write_ms + IDLE_KEEPALIVE_MS;
    /* Fresh publication needs no advice read. Once idle, revalidate advice
     * within the normal keepalive cadence; a poll is not a raw-frame write. */
    long long recheck = monotonic_ms() + IDLE_KEEPALIVE_MS;
    if (due > recheck)
        due = recheck;
    struct timespec keepalive = {.tv_sec = due / 1000, .tv_nsec = (due % 1000) * 1000000L};
    const struct timespec *deadline = state->frame.have_frame ? &keepalive : NULL;
    int result =
        frame_exchange_claim(writer->frames, &state->frame, writer->running, deadline, &state->lease);
    if (result > 0)
    {
        *size = (int)state->lease.size;
        *fresh = state->lease.fresh;
    }
    return result;
}

static int writer_frame_due(writer_context_t *writer, writer_state_t *state, int fresh)
{
    /* Nothing changed on screen: don't re-send the identical frame.
       A motionless desktop was still pushing 60 full NV12 frames a second
       through the FIFO — 8.2MB each, roughly half a gigabyte per second of
       pure memory traffic, plus an encode for every one of them, all to
       transmit no new information. The occasional keepalive keeps the
       encoder and the client's read timeout alive. */
    long long now_ms_write = monotonic_ms();
    if (!fresh)
    {
        /* Every idle decision first checks that the reader is still there;
           without a pause this is the only notice of a replaced encoder
           before the next keepalive write, up to a second away (T2975). */
        if (fifo_writer_reader_gone(writer->fifo))
        {
            frame_exchange_release(writer->frames);
            drop_reader(writer);
            return 0;
        }
        state->idle_due_ms = state->last_write_ms + writer_idle_ms(writer, &state->idle);
        if (now_ms_write < state->idle_due_ms)
        {
            frame_exchange_release(writer->frames);
            return 0;
        }
    }
    state->last_write_ms = now_ms_write;
    state->idle_due_ms = now_ms_write + IDLE_KEEPALIVE_MS;

    return 1;
}

static void pace_writer(writer_state_t *state)
{
    /* Rate limit against an absolute schedule, never against "now".
       Rebasing on now would add the wait and write time to every period,
       so the stream drifts slower than the target — measured as 58fps
       against a 60fps target, with ffmpeg reporting speed=0.97x.
       Catch-up is limited to one period (T2914). A write up to one period
       late keeps its slot, so only the next frame may follow it early. A
       later write restarts the schedule from now. Any three consecutive
       frames therefore span at least one period. */
    struct timespec now = monotonic_now();
    struct timespec *next = &state->frame.not_before;
    long long late_ns = (now.tv_sec - next->tv_sec) * 1000000000LL + now.tv_nsec - next->tv_nsec;
    if (late_ns > (long long)state->period_ns)
        *next = now;
    add_period(next, state->period_ns);
}

static void write_writer_frame(writer_context_t *writer, const writer_state_t *state, int size,
                               int fresh)
{
    size_t remaining =
        fifo_writer_write(writer->fifo, state->lease.data, (size_t)size, state->lease.generation);
    frame_exchange_release(writer->frames);
    if (writer->fifo->fd < 0)
        frame_exchange_reader(writer->frames, 0);
    /* Repeated keepalives measure stale frame age, not capture latency. */
    if (fresh && remaining == 0)
        record_latency(writer, state->lease.grabbed_us);
}

void *writer_run(void *arg)
{
    writer_context_t *writer = arg;
    writer_state_t state = {
        .period_ns = 1000000000L / (writer->fps > 0 ? writer->fps : 60),
        .frame = {.generation = UINT_MAX},
        .idle = IDLE_CONTROL_READER_INITIALIZER,
    };
    /* Snapshot before opening/accessing this reader's first source. Keep the
     * original advice object pinned until the last native writer access. */
    if (!idle_control_begin(&state.idle, writer->idle_control))
        fprintf(stderr, "[evdi-helper] Idle admission unavailable; using compatible cadence\n");
    state.frame.not_before = monotonic_now();
    while ((*writer->running))
    {
        if (!ensure_writer_fifo(writer))
            continue;
        int size, fresh;
        int claimed = claim_writer_frame(writer, &state, &size, &fresh);
        if (claimed < 0)
            break;
        if (claimed == 0)
        {
            release_suspended_reader(writer);
            continue;
        }
        if (!writer_frame_due(writer, &state, fresh))
            continue;
        pace_writer(&state);
        write_writer_frame(writer, &state, size, fresh);
    }
    idle_control_end(&state.idle);
    return NULL;
}
