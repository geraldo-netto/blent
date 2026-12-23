/* T2916: the FIFO writer keeps its bounded 50 ms open retry because a reader
 * blocked in a blocking open, as the stock FFmpeg CLI does, only returns once
 * a writer opens the FIFO. The fixture parks the writer inside that retry
 * sleep, so the attach is proven to happen at the first retry instead of
 * within a wall-clock allowance. Mocked EVDI only; private temporary FIFO. */
#define _GNU_SOURCE
#define BLENT_C_FUZZ_DRIVER
#include "evdi_helper_test.c"

static struct
{
    pthread_t owner;
    atomic_int sleeps, permits, entering, opened;
    pid_t reader;
    char path[128];
} blocked;

int __real_nanosleep(const struct timespec *, struct timespec *);
int __wrap_nanosleep(const struct timespec *request, struct timespec *remaining)
{
    if (pthread_equal(pthread_self(), blocked.owner))
        return __real_nanosleep(request, remaining);
    assert(request->tv_sec == 0 && request->tv_nsec == 50000000L &&
           "T2916: the writer's open retry interval is 50 ms");
    atomic_fetch_add(&blocked.sleeps, 1);
    while (atomic_load(&blocked.permits) == 0 && g_running)
        usleep(1000);
    atomic_fetch_sub(&blocked.permits, 1);
    return 0;
}

static void *blocked_reader(void *unused)
{
    (void)unused;
    blocked.reader = gettid();
    atomic_store(&blocked.entering, 1);
    int fd = open(blocked.path, O_RDONLY); /* Blocks like `ffmpeg -i <fifo>`. */
    atomic_store(&blocked.opened, 1);
    return (void *)(intptr_t)fd;
}

static int blocked_sleeping(void)
{
    char path[64], text[256];
    if (!atomic_load(&blocked.entering))
        return 0;
    snprintf(path, sizeof(path), "/proc/self/task/%d/stat", blocked.reader);
    FILE *file = fopen(path, "r");
    assert(file && fgets(text, sizeof(text), file));
    fclose(file);
    const char *state = strrchr(text, ')');
    return state && state[2] == 'S';
}

static void blocked_until(int (*ready)(void), const char *failure)
{
    long long deadline = now_ms() + 5000;
    while (!ready() && now_ms() < deadline)
        usleep(1000);
    if (!ready())
    {
        fprintf(stderr, "%s\n", failure);
        abort();
    }
}

static int blocked_parked(void)
{
    return atomic_load(&blocked.sleeps) >= 1;
}

int main(void)
{
    alarm(30);
    blocked.owner = pthread_self();
    g_running = 1;
    initialize_helper_runtime();
    char directory[] = "/tmp/blent-t2916-XXXXXX";
    assert(mkdtemp(directory));
    snprintf(blocked.path, sizeof(blocked.path), "%s/frames", directory);
    assert(mkfifo(blocked.path, 0600) == 0);
    evdi_handle handle = malloc(sizeof(*handle));
    assert(handle);
    handle->fd = open("/dev/null", O_RDONLY);
    g_capture.handle = handle;
    pthread_t writer, reader;
    assert(start_capture_writer(blocked.path, 1, &writer));
    blocked_until(blocked_parked, "T2916 fixture: the writer never retried its open");
    assert(!t580_connected());
    assert(pthread_create(&reader, NULL, blocked_reader, NULL) == 0);
    blocked_until(blocked_sleeping, "T2916 fixture: the reader never blocked in open");
    assert(!atomic_load(&blocked.opened) && !t580_connected() &&
           "T2916: a blocked reader stays blocked until the writer opens the FIFO");
    atomic_store(&blocked.permits, 1);
    void *result;
    assert(pthread_join(reader, &result) == 0 && (intptr_t)result >= 0);
    t580_wait_reader(1);
    assert(atomic_load(&blocked.sleeps) == 1 &&
           "T2916: the first retry after a reader blocks must attach it");
    shutdown_capture(handle, writer);
    pthread_cond_destroy(&g_frames.ready);
    close((int)(intptr_t)result);
    assert(unlink(blocked.path) == 0 && rmdir(directory) == 0);
    fprintf(stderr, "T2916 blocking reader attached at the first 50 ms retry\n");
    return 0;
}
