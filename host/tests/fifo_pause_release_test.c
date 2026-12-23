/* T2975: the host retires the FIFO reader and replaces the FIFO inode on every
 * pause and on every kept-helper encoder replacement. The writer must give up
 * the retired pipe while it is idle, so the first frame after a resume is
 * converted once and written to the new reader. Mocked EVDI only; the FIFO
 * lives in a private temporary directory and the event loop is driven here. */
#define _GNU_SOURCE
#define BLENT_C_FUZZ_DRIVER
#include "evdi_helper_test.c"

enum { RELEASE_SIDE = 64, RELEASE_FRAME = RELEASE_SIDE * RELEASE_SIDE * 3 / 2 };

typedef struct
{
    char directory[64], path[128], advice[128];
    int reader, peer;
    uint64_t sequence;
    capture_control_t control;
    evdi_handle handle;
    pthread_t writer;
} release_fixture_t;

static void release_prepare(release_fixture_t *fixture, int advice)
{
    g_frames = (frame_exchange_t)FRAME_EXCHANGE_INITIALIZER;
    g_conversion = (conv_pool_t)CONV_POOL_INITIALIZER;
    g_capture = (capture_context_t)CAPTURE_INITIALIZER(&g_frames, &g_conversion, &g_running);
    g_fifo = (fifo_writer_t)FIFO_WRITER_INITIALIZER(&g_running, &g_frames.generation);
    g_running = 1;
    initialize_helper_runtime();
    strcpy(fixture->directory, "/tmp/blent-t2975-XXXXXX");
    assert(mkdtemp(fixture->directory));
    snprintf(fixture->path, sizeof(fixture->path), "%s/frames", fixture->directory);
    snprintf(fixture->advice, sizeof(fixture->advice), "%s/idle", fixture->directory);
    assert(mkfifo(fixture->path, 0600) == 0);
    fixture->reader = open(fixture->path, O_RDONLY | O_NONBLOCK);
    fixture->peer = t1021_pair(&fixture->control);
    fixture->sequence = 0;
    g_capture.control = &fixture->control;
    g_writer.idle_control = advice ? fixture->advice : NULL;
    fixture->handle = malloc(sizeof(*fixture->handle));
    assert(fixture->reader >= 0 && fixture->handle);
    fixture->handle->fd = open("/dev/null", O_RDONLY);
    g_capture.handle = fixture->handle;
    mock_grab_calls = t623_request_calls = 0;
}

/* One iteration of the capture owner's event loop. */
static void release_spin(int timeout_ms)
{
    struct evdi_event_context events = {.user_data = &g_capture};
    struct pollfd fds[3] = {{.fd = -1}, {.fd = capture_wakeup_fd(&g_capture), .events = POLLIN}};
    assert(poll_capture_events(EVDI_INVALID_HANDLE, &events, fds, timeout_ms * 1000000LL) >= 0);
}

/* Send one activity request and serve the loop until it is acknowledged. */
static void release_activity(release_fixture_t *fixture, int active)
{
    t1021_send(fixture->peer, ++fixture->sequence, active);
    long long deadline = now_ms() + 3000;
    while (fixture->control.acknowledged != fixture->sequence)
    {
        assert(now_ms() < deadline && "T2975 fixture: the activity request was never acknowledged");
        release_spin(5);
    }
    t1021_ack(fixture->peer, fixture->sequence, active);
}

/* Returns how long the complete frame took to arrive. */
static long long release_read_frame(int reader, unsigned char *frame, int budget_ms)
{
    size_t received = 0;
    long long start = now_ms();
    while (received < RELEASE_FRAME)
    {
        assert(now_ms() - start < budget_ms && "T2975: the reader never received a complete frame");
        release_spin(2);
        ssize_t count = read(reader, frame + received, RELEASE_FRAME - received);
        assert(count >= 0 || errno == EAGAIN);
        if (count > 0)
            received += (size_t)count;
    }
    return now_ms() - start;
}

static void release_check_frame(const unsigned char *actual)
{
    static unsigned char expected[RELEASE_FRAME];
    capture_to_nv12(&g_capture, g_capture.framebuffer, expected, NULL, NULL);
    assert(memcmp(expected, actual, RELEASE_FRAME) == 0 &&
           "T2975: the replacement reader must receive a complete current frame");
}

static void release_start(release_fixture_t *fixture)
{
    on_mode_changed((struct evdi_mode){RELEASE_SIDE, RELEASE_SIDE, 60, 32, 0x34325258}, &g_capture);
    memset(g_capture.framebuffer, 0x5a, g_capture.fb_size);
    assert(start_capture_writer(fixture->path, 1, &fixture->writer));
    t580_wait_reader(1);
    release_activity(fixture, 1);
    static unsigned char frame[RELEASE_FRAME];
    release_read_frame(fixture->reader, frame, 3000);
}

static void release_end(release_fixture_t *fixture)
{
    shutdown_capture(fixture->handle, fixture->writer);
    pthread_cond_destroy(&g_frames.ready);
    g_writer.idle_control = NULL;
    close(fixture->reader);
    close(fixture->peer);
    unlink(fixture->advice);
    assert(unlink(fixture->path) == 0 && rmdir(fixture->directory) == 0);
}

/* What the host does once the old reader is retired: a new inode replaces the
 * FIFO under the same name. The reader of that inode is opened by the caller. */
static void release_rotate(release_fixture_t *fixture)
{
    char staging[160];
    snprintf(staging, sizeof(staging), "%s/staging", fixture->directory);
    struct stat before, after;
    assert(stat(fixture->path, &before) == 0);
    close(fixture->reader);
    assert(mkfifo(staging, 0600) == 0 && rename(staging, fixture->path) == 0);
    assert(stat(fixture->path, &after) == 0 && after.st_ino != before.st_ino);
    fixture->reader = -1;
}

static void release_attach(release_fixture_t *fixture)
{
    fixture->reader = open(fixture->path, O_RDONLY | O_NONBLOCK);
    assert(fixture->reader >= 0);
}

/* The old reader observes end of file only when no writer holds the pipe. */
static void release_expect_closed(const release_fixture_t *fixture)
{
    struct pollfd old = {.fd = fixture->reader, .events = POLLIN};
    unsigned char byte;
    int hung_up = poll(&old, 1, 2000) == 1 && (old.revents & POLLHUP);
    assert(hung_up && read(fixture->reader, &byte, 1) == 0 &&
           "T2975: a paused writer must close the retired FIFO");
    t580_wait_reader(0);
    assert(g_fifo.fd == -1 && !g_fifo.retired);
}

static void release_stderr(int *saved, char *path)
{
    strcpy(path, "/tmp/blent-t2975-log-XXXXXX");
    int file = mkstemp(path);
    fflush(stderr);
    *saved = dup(STDERR_FILENO);
    assert(file >= 0 && *saved >= 0 && dup2(file, STDERR_FILENO) == STDERR_FILENO);
    close(file);
}

static void release_restore(int saved, const char *path, char *text, size_t size)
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

/* Pause, rotation, resume. The resume itself has no reader and converts
 * nothing; the replacement reader then costs exactly one conversion. */
static void release_cycle(release_fixture_t *fixture)
{
    release_activity(fixture, 0);
    release_expect_closed(fixture);
    release_rotate(fixture);
    char log[64], text[4096];
    int saved;
    release_stderr(&saved, log);
    t2519_conversions = 0;
    release_activity(fixture, 1);
    unsigned resumed = t2519_conversions;
    release_attach(fixture);
    static unsigned char frame[RELEASE_FRAME];
    release_read_frame(fixture->reader, frame, 3000);
    unsigned delivered = t2519_conversions;
    release_restore(saved, log, text, sizeof(text));
    assert(!strstr(text, "Incomplete frame") && "T2975: resume must not write to the retired FIFO");
    assert(resumed == 0 && "T2975: resume without a reader must not convert a frame");
    assert(delivered == 1 && "T2975: the first frame after resume is converted exactly once");
    release_check_frame(frame);
}

static void release_pause(void)
{
    release_fixture_t fixture;
    release_prepare(&fixture, 0);
    release_start(&fixture);
    release_cycle(&fixture);
    release_end(&fixture);
}

static int release_descriptors(void)
{
    DIR *directory = opendir("/proc/self/fd");
    assert(directory);
    int count = 0;
    while (readdir(directory))
        count++;
    closedir(directory);
    return count;
}

static void release_repeated(void)
{
    release_fixture_t fixture;
    release_prepare(&fixture, 0);
    release_start(&fixture);
    release_cycle(&fixture);
    int before = release_descriptors();
    for (int cycle = 0; cycle < 8; cycle++)
        release_cycle(&fixture);
    assert(release_descriptors() == before &&
           "T2975: repeated pause, rotation and resume must not accumulate descriptors");
    release_end(&fixture);
}

/* No pause: the encoder is replaced on a static screen while idle advice holds
 * keepalives back for a second. The writer must notice the lost reader at its
 * next 200 ms recheck instead of at the next keepalive write. */
static void release_static(void)
{
    release_fixture_t fixture;
    release_prepare(&fixture, 1);
    release_start(&fixture);
    t1119_request(fixture.advice, fixture.reader, now_ms() + 1900, 1000);
    release_rotate(&fixture);
    release_attach(&fixture);
    char log[64], text[4096];
    int saved;
    release_stderr(&saved, log);
    t2519_conversions = 0;
    static unsigned char frame[RELEASE_FRAME];
    long long elapsed = release_read_frame(fixture.reader, frame, 3000);
    unsigned delivered = t2519_conversions;
    release_restore(saved, log, text, sizeof(text));
    fprintf(stderr, "T2975 static reattach_ms=%lld conversions=%u\n", elapsed, delivered);
    assert(!strstr(text, "Incomplete frame") &&
           "T2975: an idle writer must not write a keepalive into a reader-less FIFO");
    assert(elapsed < 700 && "T2975: reader loss must be noticed at the 200 ms recheck");
    assert(delivered == 1);
    release_check_frame(frame);
    release_end(&fixture);
}

/* A resume can overtake the writer. The frame published for that resume must
 * still not be leased while the writer holds the retired reader. */
static void release_raced(void)
{
    frame_exchange_t frames = FRAME_EXCHANGE_INITIALIZER;
    atomic_int running = 1;
    frame_exchange_init(&frames);
    assert(frame_exchange_enable_demand(&frames));
    frame_exchange_resize(&frames, 4, 4);
    assert(frame_exchange_allocated(&frames));
    frame_exchange_set_ready(&frames, 1);
    frame_exchange_reader(&frames, 1);
    frame_exchange_suspend(&frames);
    frame_exchange_set_ready(&frames, 1);
    unsigned generation;
    assert(frame_exchange_begin(&frames, &generation));
    frame_exchange_publish(&frames, 0, generation);
    frame_cursor_t cursor = {.generation = UINT_MAX};
    frame_lease_t lease;
    assert(frame_exchange_claim(&frames, &cursor, &running, NULL, &lease) == 0 && !frames.writer_busy &&
           "T2975: no frame may be leased for a reader retired by a pause");
    assert(frame_exchange_take_release(&frames) == 1 && frame_exchange_take_release(&frames) == 0);
    frame_exchange_reader(&frames, 0);
    assert(frame_exchange_await_resume(&frames, &running) == 1);
    /* A stopped writer leaves a suspension instead of waiting for a resume. */
    frame_exchange_suspend(&frames);
    running = 0;
    assert(frame_exchange_await_resume(&frames, &running) == 0);
    fifo_writer_t closed = FIFO_WRITER_INITIALIZER(&running, &frames.generation);
    fifo_writer_release(&closed);
    assert(closed.fd == -1 && !fifo_writer_reader_gone(&closed));
    frame_exchange_free(&frames);
    pthread_cond_destroy(&frames.ready);
}

int main(int argc, char **argv)
{
    static const struct
    {
        const char *id;
        void (*run)(void);
    } cases[] = {
        {"pause", release_pause},
        {"repeated", release_repeated},
        {"static", release_static},
        {"raced", release_raced},
    };
    for (size_t index = 0; index < sizeof(cases) / sizeof(cases[0]); index++)
    {
        if (argc == 2 && strcmp(argv[1], cases[index].id) != 0)
            continue;
        alarm(60);
        cases[index].run();
        fprintf(stderr, "T2975 %s ok\n", cases[index].id);
    }
    return 0;
}
