/* T2923: a FIFO reader that is open but not draining must not hold the capture
 * owner behind the writer's POLLOUT wait. The fixture replaces that wait's
 * timeout, the rest of the one-second stall limit (T2939), by a longer one, so
 * only the wake descriptor (or FIFO readiness) can end it: the assertions prove
 * the wake path instead of a wall-clock bound.
 * Mocked EVDI only; the FIFO lives in a private temporary directory. */
#define _GNU_SOURCE
#define BLENT_C_FUZZ_DRIVER
#include "evdi_helper_test.c"

enum { WAKE_SIDE = 64, WAKE_FRAME = WAKE_SIDE * WAKE_SIDE * 3 / 2, WAKE_WAIT_MS = 8000 };

typedef struct
{
    char directory[64], path[128];
    int reader, peer;
    capture_control_t control;
    evdi_handle handle;
    pthread_t writer;
} wake_fixture_t;

static struct
{
    pthread_t owner;
    atomic_int entries, listed, woken, hold, count_owner, owner_waits;
    atomic_uintptr_t leased;
} probe;

static int eventfd_calls, eventfd_failure = -1;
int __real_eventfd(unsigned int, int);
int __wrap_eventfd(unsigned int initial, int flags)
{
    if (eventfd_calls++ == eventfd_failure)
    {
        errno = EMFILE;
        return -1;
    }
    return __real_eventfd(initial, flags);
}

int __real_pthread_cond_timedwait(pthread_cond_t *, pthread_mutex_t *, const struct timespec *);
int __wrap_pthread_cond_timedwait(pthread_cond_t *condition, pthread_mutex_t *mutex,
                                  const struct timespec *deadline)
{
    if (atomic_load(&probe.count_owner) && pthread_equal(pthread_self(), probe.owner))
        atomic_fetch_add(&probe.owner_waits, 1);
    return __real_pthread_cond_timedwait(condition, mutex, deadline);
}

/* Writer thread, lease still held: the storage it borrowed must be the same
 * live allocation. The delay gives a premature free the chance to happen;
 * AddressSanitizer rejects the read of a freed or replaced buffer. */
static void wake_check_lease(void)
{
    const unsigned char *leased = (const unsigned char *)atomic_load(&probe.leased);
    if (!leased)
        return;
    usleep(20000);
    pthread_mutex_lock(&g_frames.mutex);
    assert(g_frames.writer_busy && g_frames.write.data == leased &&
           "T2923: leased storage must stay in place until the writer releases it");
    pthread_mutex_unlock(&g_frames.mutex);
    volatile unsigned sum = 0;
    for (int index = 0; index < WAKE_FRAME; index++)
        sum += leased[index];
}

static int wake_probe_poll(struct pollfd *fds, nfds_t count, int timeout)
{
    if (!(fds[0].events & POLLOUT))
        return poll(fds, count, timeout);
    assert(timeout > 0 && timeout <= 1000);
    int listed = count == 2 && fds[1].fd >= 0 && fds[1].events == POLLIN;
    atomic_store(&probe.listed, listed);
    atomic_fetch_add(&probe.entries, 1);
    int ready = poll(fds, count, WAKE_WAIT_MS);
    if (ready > 0 && listed && (fds[1].revents & POLLIN))
        atomic_fetch_add(&probe.woken, 1);
    while (atomic_load(&probe.hold))
        usleep(1000);
    wake_check_lease();
    return ready;
}

static void wake_until(atomic_int *value, int expected, const char *failure)
{
    long long deadline = now_ms() + 5000;
    while (atomic_load(value) < expected && now_ms() < deadline)
        usleep(1000);
    if (atomic_load(value) < expected)
    {
        fprintf(stderr, "%s\n", failure);
        abort();
    }
}

static void wake_prepare(wake_fixture_t *fixture)
{
    g_frames = (frame_exchange_t)FRAME_EXCHANGE_INITIALIZER;
    g_conversion = (conv_pool_t)CONV_POOL_INITIALIZER;
    g_capture = (capture_context_t)CAPTURE_INITIALIZER(&g_frames, &g_conversion, &g_running);
    g_fifo = (fifo_writer_t)FIFO_WRITER_INITIALIZER(&g_running, &g_frames.generation);
    g_running = 1;
    probe.owner = pthread_self();
    probe.entries = probe.listed = probe.woken = probe.hold = 0;
    probe.count_owner = probe.owner_waits = 0;
    probe.leased = 0;
    eventfd_calls = 0;
    eventfd_failure = -1;
    pause_writer = writer_paused = 0;
    initialize_helper_runtime();
    strcpy(fixture->directory, "/tmp/blent-t2923-XXXXXX");
    assert(mkdtemp(fixture->directory));
    snprintf(fixture->path, sizeof(fixture->path), "%s/frames", fixture->directory);
    assert(mkfifo(fixture->path, 0600) == 0);
    fixture->reader = open(fixture->path, O_RDONLY | O_NONBLOCK);
    fixture->peer = t1021_pair(&fixture->control);
    g_capture.control = &fixture->control;
    fixture->handle = malloc(sizeof(*fixture->handle));
    assert(fixture->reader >= 0 && fixture->handle);
    fixture->handle->fd = open("/dev/null", O_RDONLY);
    g_capture.handle = fixture->handle;
    mock_grab_calls = t623_request_calls = 0;
    pipe_divisor = 256; /* One page of pipe: a 64x64 NV12 frame cannot fit. */
    t1185_poll_observer = wake_probe_poll;
}

static short wake_poll(int timeout)
{
    struct evdi_event_context events = {.user_data = &g_capture};
    struct pollfd fds[3] = {{.fd = -1}, {.fd = capture_wakeup_fd(&g_capture), .events = POLLIN}};
    assert(poll_capture_events(EVDI_INVALID_HANDLE, &events, fds, timeout * 1000000LL) == 1);
    return fds[1].revents;
}

/* The initial mode precedes the writer, so its retirement leaves no wake
 * token behind. The first publication follows the reader: the writer owns a
 * lease on a frame larger than the pipe before any scenario acts. */
static void wake_start(wake_fixture_t *fixture)
{
    on_mode_changed((struct evdi_mode){WAKE_SIDE, WAKE_SIDE, 60, 32, 0x34325258}, &g_capture);
    assert(start_capture_writer(fixture->path, 1, &fixture->writer));
    t580_wait_reader(1);
    t1021_send(fixture->peer, 1, 1);
    wake_poll(0);
    t1021_ack(fixture->peer, 1, 1);
}

static const unsigned char *wake_stalled(void)
{
    wake_until(&probe.entries, 1, "T2923 fixture: the writer never reached its POLLOUT wait");
    pthread_mutex_lock(&g_frames.mutex);
    const unsigned char *leased = g_frames.write.data;
    assert(g_frames.writer_busy && leased && !atomic_load(&probe.woken));
    pthread_mutex_unlock(&g_frames.mutex);
    atomic_store(&probe.leased, (uintptr_t)leased);
    return leased;
}

static void wake_end(wake_fixture_t *fixture)
{
    shutdown_capture(fixture->handle, fixture->writer);
    pthread_cond_destroy(&g_frames.ready);
    t1185_poll_observer = NULL;
    pipe_divisor = 1;
    close(fixture->reader);
    close(fixture->peer);
    assert(unlink(fixture->path) == 0 && rmdir(fixture->directory) == 0);
}

static void wake_withheld(const wake_fixture_t *fixture, const unsigned char *leased,
                          const unsigned char *native)
{
    unsigned char bytes[CAPTURE_ACTIVITY_BYTES];
    wake_poll(0); /* A later event-loop iteration still cannot acknowledge. */
    assert(fixture->control.acknowledged == 1 && !frame_exchange_quiescent(&g_frames));
    assert(recv(fixture->peer, bytes, sizeof(bytes), MSG_DONTWAIT) < 0 && errno == EAGAIN);
    pthread_mutex_lock(&g_frames.mutex);
    assert(g_frames.writer_busy && g_frames.write.data == leased);
    pthread_mutex_unlock(&g_frames.mutex);
    assert(g_capture.framebuffer == native && g_capture.buffer_registered && g_running);
}

static void wake_pause(void)
{
    wake_fixture_t fixture;
    wake_prepare(&fixture);
    wake_start(&fixture);
    const unsigned char *leased = wake_stalled();
    const unsigned char *native = g_capture.framebuffer;
    atomic_store(&probe.hold, 1);
    atomic_store(&probe.count_owner, 1);
    t1021_send(fixture.peer, 2, 0);
    wake_poll(0);
    atomic_store(&probe.count_owner, 0);
    assert(atomic_load(&probe.owner_waits) == 0 &&
           "T2923: pause must invalidate without waiting for the writer lease");
    assert(atomic_load(&probe.listed) && "T2923: the POLLOUT wait must list a wake descriptor");
    wake_until(&probe.woken, 1, "T2923: pause must wake the writer's POLLOUT wait");
    wake_withheld(&fixture, leased, native);
    atomic_store(&probe.hold, 0);
    assert((wake_poll(WAKE_WAIT_MS) & POLLIN) && "T2923: release must wake the paused event loop");
    t1021_ack(fixture.peer, 2, 0);
    atomic_store(&probe.leased, 0);
    assert(frame_exchange_quiescent(&g_frames) && g_fifo.retired && g_fifo.fd == -1 &&
           "T2923: an abandoned partial frame still quarantines its FIFO");
    wake_end(&fixture);
}

/* A lease claimed before the pause, whose frame is discarded without I/O,
 * never reaches the FIFO: only the release itself can wake the paused loop.
 * Nothing was cut short, so the pipe is not quarantined; the pause then
 * releases it because the host retires its reader (T2975). */
static void wake_release(void)
{
    wake_fixture_t fixture;
    wake_prepare(&fixture);
    pause_writer = 1;
    wake_start(&fixture);
    while (!writer_paused)
        usleep(1000);
    t1021_send(fixture.peer, 2, 0);
    wake_poll(0);
    assert(fixture.control.acknowledged == 1 && !frame_exchange_quiescent(&g_frames));
    pause_writer = 0;
    assert((wake_poll(WAKE_WAIT_MS) & POLLIN) && "T2923: release must wake the paused event loop");
    t1021_ack(fixture.peer, 2, 0);
    assert(!g_fifo.retired && atomic_load(&probe.entries) == 0);
    t580_wait_reader(0);
    assert(!g_fifo.retired && g_fifo.fd == -1 && atomic_load(&probe.entries) == 0);
    wake_end(&fixture);
}

static void wake_mode_change(void)
{
    wake_fixture_t fixture;
    wake_prepare(&fixture);
    wake_start(&fixture);
    wake_stalled();
    on_mode_changed((struct evdi_mode){WAKE_SIDE + 2, WAKE_SIDE, 60, 32, 0x34325258}, &g_capture);
    assert(atomic_load(&probe.woken) == 1 &&
           "T2923: mode retirement must wake the writer's POLLOUT wait");
    atomic_store(&probe.leased, 0);
    assert(g_running && !g_capture.capture_failed && g_capture.have_mode);
    assert(g_capture.mode_w == WAKE_SIDE + 2 && frame_exchange_allocated(&g_frames));
    assert(g_fifo.retired && g_fifo.fd == -1);
    wake_end(&fixture);
}

static void wake_shutdown(void)
{
    wake_fixture_t fixture;
    wake_prepare(&fixture);
    wake_start(&fixture);
    wake_stalled();
    wake_end(&fixture);
    assert(atomic_load(&probe.woken) == 1 &&
           "T2923: shutdown must end the POLLOUT wait through the wake descriptor");
}

static void wake_read_frame(int reader, unsigned char *frame)
{
    size_t received = 0;
    while (received < WAKE_FRAME)
    {
        struct pollfd fd = {.fd = reader, .events = POLLIN};
        assert(poll(&fd, 1, 5000) == 1);
        ssize_t count = read(reader, frame + received, WAKE_FRAME - received);
        assert(count > 0);
        received += (size_t)count;
    }
}

/* A wake that invalidated nothing must cost one recheck, never the frame. */
static void wake_stale_token(void)
{
    wake_fixture_t fixture;
    wake_prepare(&fixture);
    wake_start(&fixture);
    wake_stalled();
    frame_exchange_wake(&g_frames);
    wake_until(&probe.woken, 1, "T2923: an exchange wake must reach the POLLOUT wait");
    wake_until(&probe.entries, 2, "T2923: a wake without invalidation must resume the wait");
    atomic_store(&probe.leased, 0);
    static unsigned char expected[WAKE_FRAME], actual[WAKE_FRAME];
    capture_to_nv12(&g_capture, g_capture.framebuffer, expected, NULL, NULL);
    wake_read_frame(fixture.reader, actual);
    assert(memcmp(expected, actual, WAKE_FRAME) == 0 && !g_fifo.retired &&
           "T2923: a stale wake must deliver the same complete frame");
    wake_end(&fixture);
}

static void wake_stderr(int *saved, char *path)
{
    strcpy(path, "/tmp/blent-t2923-log-XXXXXX");
    int file = mkstemp(path);
    fflush(stderr);
    *saved = dup(STDERR_FILENO);
    assert(file >= 0 && *saved >= 0 && dup2(file, STDERR_FILENO) == STDERR_FILENO);
    close(file);
}

static void wake_restore(int saved, const char *path, char *text, size_t size)
{
    fflush(stderr);
    assert(dup2(saved, STDERR_FILENO) == STDERR_FILENO);
    close(saved);
    int file = open(path, O_RDONLY);
    ssize_t count = read(file, text, size - 1);
    assert(file >= 0 && count >= 0 && unlink(path) == 0);
    text[count] = 0;
    close(file);
    fputs(text, stderr);
}

/* Without the descriptor nothing could interrupt the wait: refuse to start. */
static void wake_unavailable(void)
{
    wake_fixture_t fixture;
    wake_prepare(&fixture);
    eventfd_failure = 1; /* The demand hint is created first, the wake second. */
    fixture.writer = 0;
    char log[64], text[1024];
    int saved;
    wake_stderr(&saved, log);
    int started = start_capture_writer(fixture.path, 1, &fixture.writer);
    wake_restore(saved, log, text, sizeof(text));
    assert(!started && !fixture.writer &&
           "T2923: the FIFO writer must not start without its wake descriptor");
    assert(strstr(text, "wake descriptor unavailable") && !strstr(text, "opened on demand"));
    wake_end(&fixture);
}

int main(int argc, char **argv)
{
    static const struct
    {
        const char *id;
        void (*run)(void);
    } cases[] = {
        {"pause", wake_pause},
        {"release", wake_release},
        {"mode", wake_mode_change},
        {"shutdown", wake_shutdown},
        {"stale", wake_stale_token},
        {"unavailable", wake_unavailable},
    };
    for (size_t index = 0; index < sizeof(cases) / sizeof(cases[0]); index++)
    {
        if (argc == 2 && strcmp(argv[1], cases[index].id) != 0)
            continue;
        alarm(30);
        cases[index].run();
        fprintf(stderr, "T2923 %s ok\n", cases[index].id);
    }
    return 0;
}
