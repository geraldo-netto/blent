/* T2920: a writer that cannot identify its damaged FIFO stops capture, and the
 * helper must then report a failure instead of a clean exit. fstat is failed
 * only for the damaged descriptor, after a real partial frame write.
 * Mocked EVDI only; private temporary FIFO. */
#define _GNU_SOURCE
#define BLENT_C_FUZZ_DRIVER
#include "evdi_helper_test.c"

enum { DAMAGED_SIDE = 64 };

typedef struct
{
    char directory[64], path[128];
    int reader, events[2];
    evdi_handle handle;
    pthread_t writer;
} damaged_fixture_t;

static struct
{
    atomic_int stalled, fail, failures;
} damaged;

int __real_fstat(int, struct stat *);
int __wrap_fstat(int fd, struct stat *info)
{
    if (atomic_load(&damaged.fail) && fd == g_fifo.fd)
    {
        atomic_fetch_add(&damaged.failures, 1);
        errno = EIO;
        return -1;
    }
    return __real_fstat(fd, info);
}

static int damaged_poll(struct pollfd *fds, nfds_t count, int timeout)
{
    if (fds[0].events & POLLOUT)
        atomic_store(&damaged.stalled, 1);
    return poll(fds, count, timeout);
}

static void damaged_until(atomic_int *flag, const char *failure)
{
    long long deadline = now_ms() + 5000;
    while (!atomic_load(flag) && now_ms() < deadline)
        usleep(1000);
    if (!atomic_load(flag))
    {
        fprintf(stderr, "%s\n", failure);
        abort();
    }
}

/* A connected reader that never drains one page of pipe: the 64x64 frame is
 * written partially and the writer waits for space while holding its lease. */
static void damaged_begin(damaged_fixture_t *fixture, int fail)
{
    g_frames = (frame_exchange_t)FRAME_EXCHANGE_INITIALIZER;
    g_conversion = (conv_pool_t)CONV_POOL_INITIALIZER;
    g_capture = (capture_context_t)CAPTURE_INITIALIZER(&g_frames, &g_conversion, &g_running);
    g_fifo = (fifo_writer_t)FIFO_WRITER_INITIALIZER(&g_running, &g_frames.generation);
    g_running = 1;
    damaged.stalled = damaged.fail = damaged.failures = 0;
    initialize_helper_runtime();
    strcpy(fixture->directory, "/tmp/blent-t2920-XXXXXX");
    assert(mkdtemp(fixture->directory));
    snprintf(fixture->path, sizeof(fixture->path), "%s/frames", fixture->directory);
    assert(mkfifo(fixture->path, 0600) == 0 && pipe(fixture->events) == 0);
    fixture->reader = open(fixture->path, O_RDONLY | O_NONBLOCK);
    fixture->handle = malloc(sizeof(*fixture->handle));
    assert(fixture->reader >= 0 && fixture->handle);
    fixture->handle->fd = fixture->events[0];
    g_capture.handle = fixture->handle;
    mock_grab_calls = t623_request_calls = 0;
    pipe_divisor = 256;
    t1185_poll_observer = damaged_poll;
    on_mode_changed((struct evdi_mode){DAMAGED_SIDE, DAMAGED_SIDE, 60, 32, 0x34325258}, &g_capture);
    assert(start_capture_writer(fixture->path, 1, &fixture->writer));
    t580_wait_reader(1);
    atomic_store(&damaged.fail, fail); /* After the open-time identity checks. */
    t580_poll_capture();
    damaged_until(&damaged.stalled, "T2920 fixture: the writer never reached its POLLOUT wait");
    close(fixture->reader); /* The reader dies mid-frame. */
}

static int damaged_finish(damaged_fixture_t *fixture)
{
    int status = run_capture(fixture->handle, fixture->writer);
    pthread_cond_destroy(&g_frames.ready);
    t1185_poll_observer = NULL;
    pipe_divisor = 1;
    close(fixture->events[1]);
    assert(unlink(fixture->path) == 0 && rmdir(fixture->directory) == 0);
    return status;
}

static int damaged_stopped(void)
{
    return !g_running;
}

static void damaged_unidentified(void)
{
    damaged_fixture_t fixture;
    damaged_begin(&fixture, 1);
    long long deadline = now_ms() + 5000;
    while (!damaged_stopped() && now_ms() < deadline)
        usleep(1000);
    assert(damaged_stopped() && atomic_load(&damaged.failures) == 1 &&
           "T2920 fixture: the injected fstat failure must stop capture");
    int status = damaged_finish(&fixture);
    assert(status != 0 && "T2920: an unidentifiable damaged FIFO must fail the helper exit status");
    assert(!g_fifo.retired && "T2920: no quarantine identity exists without fstat");
}

/* The ordinary partial-frame quarantine is not a helper failure. */
static void damaged_identified(void)
{
    damaged_fixture_t fixture;
    damaged_begin(&fixture, 0);
    t580_wait_reader(0);
    assert(g_running && g_fifo.retired && g_fifo.fd == -1);
    handle_signal(SIGTERM);
    int status = damaged_finish(&fixture);
    assert(status == 0 && atomic_load(&damaged.failures) == 0 &&
           "T2920: an identified FIFO reset still ends in a clean signal exit");
}

int main(void)
{
    alarm(30);
    damaged_unidentified();
    damaged_identified();
    fprintf(stderr, "T2920 exit status ok\n");
    return 0;
}
