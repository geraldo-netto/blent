/* Exercise the production helper without an EVDI module or libevdi.
 * Unused hardware paths are removed by --gc-sections. */
#define _GNU_SOURCE
#include <pthread.h>
#include <poll.h>
#include <unistd.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <dirent.h>
#include <sched.h>
#include <fcntl.h>
#include <stdarg.h>
#include <sys/eventfd.h>
static int t580_eventfd_failure;
static int mock_eventfd(unsigned int initial, int flags);
#define eventfd mock_eventfd
static int mock_fcntl(int, int, ...);
#define fcntl mock_fcntl
static DIR *mock_opendir(const char *);
static int mock_pthread_create(pthread_t *, const pthread_attr_t *, void *(*)(void *), void *);
static int mock_pthread_join(pthread_t, void **);
static int mock_pthread_cond_destroy(pthread_cond_t *);
static long mock_sysconf(int);
static int mock_sched_getaffinity(pid_t, size_t, cpu_set_t *);
static int mock_poll(struct pollfd *, nfds_t, int);
static int mock_ppoll(struct pollfd *, nfds_t, const struct timespec *, const sigset_t *);
static void *mock_malloc(size_t);
static int mock_posix_memalign(void **, size_t, size_t);
static int mock_clock_gettime(clockid_t, struct timespec *);
static int mock_pthread_cond_timedwait(pthread_cond_t *, pthread_mutex_t *, const struct timespec *);
#define pthread_create mock_pthread_create
#define pthread_join mock_pthread_join
#define pthread_cond_destroy mock_pthread_cond_destroy
#define sysconf mock_sysconf
#define sched_getaffinity mock_sched_getaffinity
#define poll mock_poll
#define ppoll mock_ppoll
#define malloc mock_malloc
#define posix_memalign mock_posix_memalign
#define clock_gettime mock_clock_gettime
#define pthread_cond_timedwait mock_pthread_cond_timedwait
#define opendir mock_opendir
#define main evdi_helper_main
#include "../evdi/conversion.c"
#define add_period frame_test_add_period
#include "../evdi/frame_exchange.c"
#include "../evdi/fifo_writer.c"
#include "../evdi/raw_ring.c"
#include "../evdi/cursor_overlay.c"
#include "../evdi/capture_activity.c"
#include "../evdi/capture_control.c"
static size_t t779_normalized_pixels;
static void t779_counted_copy(unsigned char *destination, const unsigned char *source, size_t pixels) {
    t779_normalized_pixels += pixels;
    conv_copy_rgba_to_bgra(destination, source, pixels);
}
#define conv_copy_rgba_to_bgra t779_counted_copy
#include "../evdi/capture_cadence.c"
#include "../evdi/capture_stats.c"
static size_t t2315_initialized;
static void *t2315_count_fill(void *destination, int value, size_t count)
{
    t2315_initialized += count;
    return memset(destination, value, count);
}
#define memset t2315_count_fill
static unsigned t2519_conversions;
static int t2519_convert(conv_pool_t *pool, const conv_job_t *job)
{
    t2519_conversions++;
    return conv_pool_convert(pool, job);
}
#define conv_pool_convert t2519_convert
#include "../evdi/capture.c"
#undef conv_pool_convert
#undef memset
#undef conv_copy_rgba_to_bgra
#undef add_period
#include "../evdi/idle_control.c"
/* Delay a real in-flight lease at the last boundary before FIFO I/O. */
static atomic_int pause_writer = 0;
static atomic_int writer_paused = 0;
static size_t test_fifo_write(fifo_writer_t *fifo, const unsigned char *data,
                              size_t size, unsigned generation)
{
    if (pause_writer)
    {
        writer_paused = 1;
        while (pause_writer)
            usleep(1000);
    }
    return fifo_writer_write(fifo, data, size, generation);
}
#define fifo_writer_write test_fifo_write
#include "../evdi/writer.c"
#undef fifo_writer_write
/* T2941: act between the open and the read of a process name. */
static void (*before_comm_read)(void);
static char *mock_fgets(char *text, int size, FILE *file)
{
    if (before_comm_read) before_comm_read();
    return fgets(text, size, file);
}
#define fgets mock_fgets
static int mock_usleep(useconds_t);
#define usleep mock_usleep
#include "../evdi/device.c"
#undef usleep
#undef fgets
#include "../evdi/edid.c"
#include "../evdi/options.c"
#include "../evdi/evdi_helper.c"
#undef main
#undef pthread_create
#undef pthread_join
#undef pthread_cond_destroy
#undef sysconf
#undef sched_getaffinity
#undef poll
#undef ppoll
#undef malloc
#undef posix_memalign
#undef clock_gettime
#undef pthread_cond_timedwait
#undef opendir
#undef fcntl
#undef eventfd
#include <assert.h>
#include <sys/wait.h>

/* T2451: lose the join acknowledgement only after reaping the real fixture
 * thread. Even the unfixed helper must not race a live worker in this test. */
static int t2451_fail_join, t2451_joins, t2451_unconfirmed;
static int mock_pthread_join(pthread_t thread, void **result)
{
    assert(!t2451_unconfirmed);
    int status = pthread_join(thread, result);
    if (t2451_fail_join && ++t2451_joins == t2451_fail_join)
    {
        assert(status == 0);
        t2451_unconfirmed = 1;
        return EINVAL;
    }
    return status;
}

static int mock_pthread_cond_destroy(pthread_cond_t *condition)
{
    assert(!t2451_unconfirmed && "T2451: synchronization destroyed without a join");
    return pthread_cond_destroy(condition);
}

/* Fails that many creations. The FIFO startup creates the demand hint first,
 * then the writer wake, which the writer cannot start without (T2923). */
static int mock_eventfd(unsigned int initial, int flags) {
    if (t580_eventfd_failure) { t580_eventfd_failure--; errno = EMFILE; return -1; }
    return eventfd(initial, flags);
}

static int pipe_request_seen, pipe_divisor = 1, pipe_deny, pipe_default_attempt;
static int mock_fcntl(int fd, int command, ...) {
    if (command == F_GETPIPE_SZ || command == F_GETFL || command == F_GETFD)
        return fcntl(fd, command);
    va_list args;
    va_start(args, command);
    int value = va_arg(args, int);
    va_end(args);
    if (command == F_SETPIPE_SZ) {
        pipe_request_seen = value;
        if (value == 1048576) pipe_default_attempt++;
        if (pipe_deny) { errno = EPERM; return -1; }
        value /= pipe_divisor;
    }
    return fcntl(fd, command, value);
}

static long long now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (long long)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static int fail_worker = 0;
static int t497_fail_writer;
static int t497_poll_error;
static int stall_once = 0;
static int mock_poll_calls;
static int (*t1185_poll_observer)(struct pollfd *, nfds_t, int);
static void (*t1185_grab_observer)(evdi_handle, struct evdi_rect *, int *);
static int add_result = 0;
static int mock_add_calls;
static int t751_xorg_running;
bool Xorg_running(void) { return t751_xorg_running; }
static int mock_discovery_calls;
static int allocation_countdown = 0;
static long long mock_monotonic_ms = -1;
static long long mock_monotonic_ns = -1;
static int mock_grab_calls = -1;
static int t623_request_calls = -1;
/* T2976: act once on this thread, after skipping the given number of clock reads. */
static __thread void (*t2976_clock_hook)(void);
static __thread int t2976_clock_skip;
static void t2976_observe_clock(void)
{
    if (!t2976_clock_hook || t2976_clock_skip-- > 0)
        return;
    void (*hook)(void) = t2976_clock_hook;
    t2976_clock_hook = NULL;
    hook();
}
static int mock_clock_gettime(clockid_t clock, struct timespec *value)
{
    t2976_observe_clock();
    if (clock == CLOCK_MONOTONIC && mock_monotonic_ns >= 0)
    {
        value->tv_sec = mock_monotonic_ns / 1000000000;
        value->tv_nsec = mock_monotonic_ns % 1000000000;
        return 0;
    }
    if (clock == CLOCK_MONOTONIC && mock_monotonic_ms >= 0) {
        value->tv_sec = mock_monotonic_ms / 1000;
        value->tv_nsec = (mock_monotonic_ms % 1000) * 1000000;
        return 0;
    }
    return clock_gettime(clock, value);
}
/* T2942: a simulated clock must also pass the time that device.c sleeps. */
static int mock_usleep(useconds_t period)
{
    if (mock_monotonic_ms < 0) return usleep(period);
    mock_monotonic_ms += period / 1000;
    return 0;
}
static int t405_idle_wait_seen;
static int t405_check_idle_wait;
static int (*t1120_wait_observer)(const struct timespec *deadline);
static int mock_pthread_cond_timedwait(pthread_cond_t *condition, pthread_mutex_t *mutex,
                                      const struct timespec *deadline)
{
    if (t1120_wait_observer) return t1120_wait_observer(deadline);
    if (!t405_check_idle_wait) return pthread_cond_timedwait(condition, mutex, deadline);
    t405_idle_wait_seen++;
    assert(deadline->tv_sec == 1 && deadline->tv_nsec == 200000000L &&
           "T405: idle writer must wait until the 200ms keepalive, not one frame period");
    g_running = 0;
    return ETIMEDOUT;
}

static void *mock_malloc(size_t size) {
    if (allocation_countdown > 0 && --allocation_countdown == 0) return NULL;
    return malloc(size);
}
static int mock_posix_memalign(void **pointer, size_t alignment, size_t size) {
    /* Exercise the ordinary-allocation fallback, including its failure. */
    if (allocation_countdown > 0) return ENOMEM;
    return posix_memalign(pointer, alignment, size);
}
static int mock_pthread_create(pthread_t *thread, const pthread_attr_t *attrs,
                               void *(*start)(void *), void *arg) {
    if (t497_fail_writer && start == writer_run) return EAGAIN;
    if (fail_worker && start == conv_worker && ((conv_worker_arg_t *)arg)->id == fail_worker) return EAGAIN;
    return pthread_create(thread, attrs, start, arg);
}
static int permitted_cpus = 8;
static int mock_sched_getaffinity(pid_t pid, size_t size, cpu_set_t *set) {
    (void)pid; (void)size;
    if (permitted_cpus == -2) {
        if (size < CPU_ALLOC_SIZE(4096)) { errno = EINVAL; return -1; }
        CPU_ZERO_S(size, set);
        CPU_SET_S(4095, size, set);
        return 0;
    }
    if (permitted_cpus < 0) { errno = ENOSYS; return -1; }
    CPU_ZERO_S(size, set);
    for (int cpu = 0; cpu < permitted_cpus; cpu++) CPU_SET_S(cpu, size, set);
    return 0;
}

static long mock_page_size;

static long mock_sysconf(int name)
{
    if (name == _SC_PAGESIZE && mock_page_size)
        return mock_page_size;
    return name == _SC_NPROCESSORS_ONLN ? 8 : sysconf(name);
}
static int mock_poll(struct pollfd *fds, nfds_t n, int timeout)
{
    mock_poll_calls++;
    if (t1185_poll_observer)
        return t1185_poll_observer(fds, n, timeout);
    if (t497_poll_error)
    {
        errno = t497_poll_error;
        return -1;
    }
    if (stall_once)
    {
        stall_once = 0;
        return 0;
    }
    return poll(fds, n, timeout);
}
static struct evdi_lib_version mock_library = {LIBEVDI_VERSION_MAJOR, LIBEVDI_VERSION_MINOR, LIBEVDI_VERSION_PATCH};
static int mock_library_calls;
void evdi_get_lib_version(struct evdi_lib_version *version) { mock_library_calls++; *version = mock_library; }
/* T2912: the capture loop waits with a nanosecond timeout. Record it, then
 * share the injected poll outcomes and observers, which see whole milliseconds. */
static int mock_ppoll_calls;
static long long mock_ppoll_ns = -1;
static int mock_ppoll(struct pollfd *fds, nfds_t n, const struct timespec *timeout, const sigset_t *mask)
{
    assert(timeout && timeout->tv_sec >= 0 && timeout->tv_nsec >= 0 && timeout->tv_nsec < 1000000000);
    mock_ppoll_calls++;
    mock_ppoll_ns = (long long)timeout->tv_sec * 1000000000 + timeout->tv_nsec;
    if (mask)
        return ppoll(fds, n, timeout, mask); /* only the kernel swaps the mask atomically */
    long long rounded = (mock_ppoll_ns + 999999) / 1000000;
    return mock_poll(fds, n, rounded > INT_MAX ? INT_MAX : (int)rounded);
}
int evdi_add_device(void) { mock_add_calls++; return add_result; }

static char mock_card_root[4096];
static DIR *mock_opendir(const char *path) {
    // T2781. Default simulations have no X server. T2749 supplies an
    // explicit fixture directory to exercise process inventory decisions.
    if (!strcmp(path, "/proc")) {
        char root[] = "/tmp/blent-processes-XXXXXX";
        assert(mkdtemp(root));
        DIR *empty = opendir(root);
        assert(empty && !rmdir(root));
        return empty;
    }
    const char *base = "/sys/devices/platform";
    size_t prefix = strlen(base);
    if (strncmp(path, base, prefix) == 0 && (path[prefix] == '/' || path[prefix] == 0)) {
        assert(mock_card_root[0] && "test must never inspect host DRM devices");
        if (!path[prefix]) mock_discovery_calls++;
        char mapped[8192];
        int length = snprintf(mapped, sizeof(mapped), "%s%s", mock_card_root, path + prefix);
        assert(length > 0 && (size_t)length < sizeof(mapped));
        return opendir(mapped);
    }
    return opendir(path);
}
struct evdi_device_context { int fd; };
static int mock_open_calls, mock_open_ms;
static void (*before_open_failure)(void);
static int t1284_tracking;
static struct evdi_buffer *t1284_registration;
evdi_handle evdi_open(int card) {
    mock_open_calls++;
    if (mock_open_ms) mock_monotonic_ms += mock_open_ms;
    char path[4096];
    snprintf(path, sizeof(path), "%s/card%d", mock_card_root, card);
    int fd = open(path, O_RDWR);
    if (fd < 0)
    {
        if (before_open_failure) before_open_failure();
        return EVDI_INVALID_HANDLE;
    }
    evdi_handle handle = malloc(sizeof(*handle));
    assert(handle);
    handle->fd = fd;
    return handle;
}
void evdi_close(evdi_handle handle)
{
    if (t1284_tracking)
        assert(!t1284_registration && "T1284: closing with a live registration");
    close(handle->fd);
    free(handle);
}
static int mock_disconnect_calls;
static int t497_capture_events, t497_event_count, t497_rectangles;
static void t497_dispatch(struct evdi_event_context *context);
void evdi_disconnect(evdi_handle handle) { (void)handle; mock_disconnect_calls++; }
/* T2918: count cursor-event enables and those issued before the connect. */
static int mock_cursor_enables, mock_connect_enables = -1;
void evdi_connect(evdi_handle handle, const unsigned char *edid, unsigned int length, uint32_t limit) {
    (void)handle;
    mock_connect_enables = mock_cursor_enables;
    if (t497_capture_events) { assert(edid && length == 128 && limit == 0); return; }
    assert(0 && "startup validation must not connect a display");
}
void evdi_enable_cursor_events(evdi_handle handle, bool enable)
{
    (void)handle;
    assert(enable);
    mock_cursor_enables++;
}
evdi_selectable evdi_get_event_ready(evdi_handle handle) { return handle->fd; }

static void (*dispatch_fixture)(struct evdi_event_context *);
void evdi_handle_events(evdi_handle handle, struct evdi_event_context *context)
{
    if (dispatch_fixture)
    {
        dispatch_fixture(context);
        return;
    }
    (void)handle;
    if (t497_capture_events) { t497_dispatch(context); return; }
    assert(0 && "failed event channel must not dispatch EVDI events");
}
/* Independent EVDI oracle: a quiet display would leave this request armed. */
bool evdi_request_update(evdi_handle handle, int buffer)
{
    (void)handle;
    assert(buffer == 0 && t623_request_calls >= 0);
    t623_request_calls++;
    return false;
}

static struct evdi_buffer t752_registered;
static int t752_grabs, t752_count;
static struct evdi_rect t752_rects[16];
void evdi_grab_pixels(evdi_handle handle, struct evdi_rect *rects, int *count)
{
    (void)handle;
    if (t1185_grab_observer)
    {
        t1185_grab_observer(handle, rects, count);
        return;
    }
    if (t752_grabs)
    {
        memcpy(rects, t752_rects, sizeof(t752_rects));
        *count = t752_count;
        return;
    }
    if (t497_capture_events)
    {
        rects[0] = (struct evdi_rect){.x1 = 0, .x2 = 8, .y1 = INT_MIN, .y2 = INT_MAX};
        *count = t497_rectangles;
        return;
    }
    if (mock_grab_calls >= 0)
    {
        mock_grab_calls++;
        *count = 0;
        return;
    }
    assert(0 && "failed event channel must not grab pixels");
}

static void make_test_card(const char *root, int card) {
    char path[4096];
    snprintf(path, sizeof(path), "%s/evdi.%d", root, card); assert(mkdir(path, 0700) == 0);
    snprintf(path, sizeof(path), "%s/evdi.%d/drm", root, card); assert(mkdir(path, 0700) == 0);
    snprintf(path, sizeof(path), "%s/evdi.%d/drm/card%d", root, card, card); assert(mkdir(path, 0700) == 0);
    snprintf(path, sizeof(path), "%s/card%d", root, card);
    int fd = open(path, O_CREAT | O_RDWR, 0600); assert(fd >= 0); close(fd);
}

static atomic_int sample_started = 0;
static atomic_int sample_finished = 0;
static void *sample_latency(void *arg) {
    (void)arg;
    atomic_store(&sample_started, 1);
    record_latency(&g_writer, monotonic_us() - 1000);
    atomic_store(&sample_finished, 1);
    return NULL;
}

void evdi_register_buffer(evdi_handle handle, struct evdi_buffer buffer)
{
    (void)handle;
    t752_registered = buffer;
    if (t1284_tracking)
    {
        assert(!t1284_registration);
        t1284_registration = calloc(1, sizeof(*t1284_registration));
        assert(t1284_registration);
        *t1284_registration = buffer;
    }
    assert(buffer.buffer != NULL);
    assert(buffer.stride >= buffer.width * 4);
}

void evdi_unregister_buffer(evdi_handle handle, int id)
{
    (void)handle;
    assert(id == 0);
    if (t1284_tracking)
    {
        assert(t1284_registration && "T1284: duplicate or unowned unregister");
        /* ASan rejects unregistration after its borrowed storage was freed. */
        volatile unsigned char live = *(unsigned char *)t1284_registration->buffer;
        (void)live;
        free(t1284_registration);
        t1284_registration = NULL;
    }
}

/* Regression T012: odd source dimensions must be cropped to the packed NV12 size.
 * Guard bytes detect writes past the allocation; plane contents detect a
 * wrong destination stride, even when the write stays inside the buffer. */
static void test_conversion(int width, int height, int scale) {
    g_capture.mode_w = width;
    g_capture.mode_h = height;
    g_capture.mode_stride = (width * 4 + 63) & ~63;
    g_capture.scale = scale;
    g_frames.width = (width / scale) & ~1;
    g_frames.height = (height / scale) & ~1;
    const size_t pixels = (size_t)g_frames.width * g_frames.height;
    const size_t size = pixels * 3 / 2;
    unsigned char *source = calloc((size_t)g_capture.mode_stride, height);
    unsigned char *dest = malloc(size + 64);
    assert(source && dest);
    memset(dest, 0xa5, size + 64);
    capture_to_nv12(&g_capture, source, dest, NULL, NULL);
    for (size_t i = size; i < size + 64; i++)
        assert(dest[i] == 0xa5 && "T012: conversion wrote beyond packed NV12 buffer");
    for (size_t i = 0; i < pixels; i++)
        assert(dest[i] == 16 && "T012: wrong luma row stride");
    for (size_t i = pixels; i < size; i++)
        assert(dest[i] == 128 && "T012: wrong chroma row stride");
    free(source);
    free(dest);
}

static pthread_t start_test_writer(int pipefd[2]) {
    pthread_condattr_t attr;
    pthread_condattr_init(&attr);
    pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
    pthread_cond_init(&g_frames.ready, &attr);
    pthread_condattr_destroy(&attr);
    assert(pipe2(pipefd, O_NONBLOCK) == 0);
    g_fifo.fd = pipefd[1];
    g_writer.fps = g_capture.fps = 100;
    struct evdi_mode mode = {8, 8, 60, 32, 0x34325258};
    on_mode_changed(mode, &g_capture);
    pthread_t writer;
    assert(pthread_create(&writer, NULL, writer_run, &g_writer) == 0);
    return writer;
}

static void read_test_frame(int fd, int width, int height) {
    unsigned char data[1024];
    size_t remaining = (size_t)width * height * 3 / 2;
    long long deadline = now_ms() + 1000;
    while (remaining && now_ms() < deadline) {
        ssize_t n = read(fd, data, remaining < sizeof(data) ? remaining : sizeof(data));
        if (n > 0) remaining -= (size_t)n;
        else usleep(1000);
    }
    assert(remaining == 0 && "test writer did not deliver its frame");
}

static void stop_test_writer(pthread_t writer, int pipefd[2]) {
    g_running = 0;
    pthread_mutex_lock(&g_frames.mutex);
    pthread_cond_broadcast(&g_frames.ready);
    pthread_mutex_unlock(&g_frames.mutex);
    pthread_join(writer, NULL);
    close(pipefd[0]);
    if (g_fifo.fd >= 0) close(g_fifo.fd);
    free(g_capture.framebuffer);
    frame_exchange_free(&g_frames);
    pthread_cond_destroy(&g_frames.ready);
}

/* T113/T2939: every production invalidation reaches a stalled write through
 * the exchange's wake descriptor: mode retirement, pause, and shutdown, whose
 * stop flag is followed by the exchange wake (shutdown_capture). */
enum { T113_DEADLINE, T113_RETIRE, T113_SUSPEND, T113_SHUTDOWN };
static atomic_int t113_waits, t113_woken;

/* Count the POLLOUT waits and those that the wake descriptor ended. */
static int t113_poll(struct pollfd *fds, nfds_t count, int timeout) {
    assert((fds[0].events & POLLOUT) && count == 2 && fds[1].events == POLLIN);
    atomic_fetch_add(&t113_waits, 1);
    int ready = poll(fds, count, timeout);
    if (ready > 0 && (fds[1].revents & POLLIN)) atomic_fetch_add(&t113_woken, 1);
    return ready;
}

static void *cancel_fifo_write(void *arg) {
    while (!atomic_load(&t113_waits)) usleep(1000);
    usleep(50000);
    if ((intptr_t)arg == T113_RETIRE) assert(frame_exchange_retire(&g_frames));
    else if ((intptr_t)arg == T113_SUSPEND) frame_exchange_suspend(&g_frames);
    else {
        handle_signal(SIGTERM);
        frame_exchange_wake(&g_frames);
    }
    return NULL;
}

static void assert_stalled_write_exits(int reader, int cancel) {
    close(reader);
    t1185_poll_observer = t113_poll;
    pthread_t cancellation;
    if (cancel) assert(pthread_create(&cancellation, NULL, cancel_fifo_write, (void *)(intptr_t)cancel) == 0);
    size_t size = 2u << 20;
    unsigned char *frame = calloc(1, size);
    assert(frame);
    long long start = now_ms();
    size_t remaining = fifo_writer_write(&g_fifo, frame, size, g_frames.generation);
    long long elapsed = now_ms() - start;
    assert(remaining > 0 && g_fifo.fd == -1);
    assert(elapsed < (cancel ? 600 : 1400));
    /* T2939: the wait is entered once. Only the wake descriptor ends it before
       the one-second stall deadline; no shorter timeout rechecks the state. */
    assert(atomic_load(&t113_waits) == 1 && atomic_load(&t113_woken) == !!cancel);
    assert(cancel || elapsed >= 1000);
    if (cancel) pthread_join(cancellation, NULL);
    free(frame);
}

static void test_stalled_fifo(int cancel) {
    char root[] = "/tmp/blent-fifo-test-XXXXXX";
    assert(mkdtemp(root));
    char path[4096];
    snprintf(path, sizeof(path), "%s/capture.fifo", root);
    assert(mkfifo(path, 0600) == 0);
    int reader = open(path, O_RDONLY | O_NONBLOCK);
    assert(reader >= 0);
    g_fifo.path = path;
    g_fifo.fd = fifo_writer_open(&g_fifo);
    assert(g_fifo.fd >= 0);
    frame_exchange_init(&g_frames);
    g_fifo.wake_fd = frame_exchange_writer_wake_fd(&g_frames);
    assert(g_fifo.wake_fd >= 0);
    pid_t child = fork();
    assert(child >= 0);
    if (child == 0) {
        assert_stalled_write_exits(reader, cancel);
        _exit(0);
    }
    int status = 0;
    int finished = 0;
    long long deadline = now_ms() + 1600;
    while (now_ms() < deadline) {
        if (waitpid(child, &status, WNOHANG) == child) { finished = 1; break; }
        usleep(10000);
    }
    if (!finished) { kill(child, SIGKILL); waitpid(child, &status, 0); }
    close(reader);
    close(g_fifo.fd);
    g_fifo.fd = g_fifo.wake_fd = -1;
    frame_exchange_free(&g_frames);
    pthread_cond_destroy(&g_frames.ready);
    unlink(path);
    rmdir(root);
    assert(finished && WIFEXITED(status) && WEXITSTATUS(status) == 0 && "T113: stalled FIFO ignores deadline/cancellation");
}

static void test_helper_options(void)
{
    char *args[] = {"helper", "--unknown", "--edid", "sample.edid", "--capture-fifo", "/tmp/sample.fifo",
        "--fps", "999", "--scale", "9", "--card", "4", "--edid"};
    helper_options_t options = parse_helper_options((int)(sizeof(args) / sizeof(args[0])), args);
    assert(strcmp(options.edid_path, "sample.edid") == 0);
    assert(strcmp(options.fifo_path, "/tmp/sample.fifo") == 0);
    assert(options.fps == 60);
    assert(options.invalid);
    assert(options.scale == 1);
    assert(options.pinned_card == 4);
    char *low[] = {"helper", "--scale", "0", "--fps", "0", "--card", "-1"};
    options = parse_helper_options((int)(sizeof(low) / sizeof(low[0])), low);
    assert(options.edid_path == NULL);
    assert(options.fifo_path == NULL);
    assert(options.invalid);
    assert(options.scale == 1);
    assert(options.fps == 60);
    assert(options.pinned_card == -1);
    char *preferred[] = {"helper", "--preferred-card", "7"};
    options = parse_helper_options((int)(sizeof(preferred) / sizeof(preferred[0])), preferred);
    assert(options.preferred_card == 7);
    assert(options.pinned_card == -1);
}

static void assert_external_card_preserved(const char *root) {
    int index = -1;
    char path[4096];
    snprintf(path, sizeof(path), "%s/evdi.0/drm/card0/card0-DVI-I-1", root);
    assert(mkdir(path, 0700) == 0);
    strncat(path, "/status", sizeof(path) - strlen(path) - 1);
    FILE *status = fopen(path, "w"); assert(status);
    fputs("connected\n", status); fclose(status);
    evdi_handle external = open_available_device_in(root, -1, &index);
    assert(external && index == 2 && "T108: do not steal another EVDI application's output");
    evdi_close(external);
    assert(!open_session_device_in(root, 0, -1, &index));
    assert(!open_session_device_in(root, 0, 2, &index) && "T330: preference cannot override a strict pin");
    external = open_session_device_in(root, -1, 0, &index);
    assert(external && index == 2 && "T330: busy preference must use a free lease");
    evdi_close(external);
    unlink(path);
    snprintf(path, sizeof(path), "%s/evdi.0/drm/card0/card0-DVI-I-1", root); rmdir(path);
}

static void assert_busy_preference_skipped(const char *root)
{
    int index = -1;
    int before = mock_open_calls;
    evdi_handle preferred = open_session_device_in(root, -1, 0, &index);
    assert(preferred && index == 2);
    assert(mock_open_calls - before == 2 && "T2689: duplicate open of a busy preferred card");
    evdi_close(preferred);
}

static void test_t108(void)
{
    char root[] = "/tmp/blent-card-lease-test-XXXXXX";
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    make_test_card(root, 0); make_test_card(root, 2);
    int index = -1;
    evdi_handle first = open_available_device_in(root, -1, &index);
    assert(first && index == 0);
    assert_busy_preference_skipped(root);
    evdi_handle second = open_available_device_in(root, -1, &index);
    assert(second && index == 2 && "T108: another helper already owns the lowest card");
    assert(!open_session_device_in(root, 0, -1, &index) && "T108: pinned busy card must not fall back");
    make_test_card(root, 4);
    evdi_handle added = open_available_device_in(root, -1, &index);
    assert(added && index == 4 && "T108: discover newly added free card after busy cards");
    evdi_close(first); evdi_close(second); evdi_close(added);
    evdi_handle reclaimed = open_available_device_in(root, -1, &index);
    assert(reclaimed && index == 0);
    evdi_close(reclaimed);
    assert_external_card_preserved(root);
    char path[4096];
    for (int card = 0; card <= 4; card += 2) {
        snprintf(path, sizeof(path), "%s/card%d", root, card); unlink(path);
        snprintf(path, sizeof(path), "%s/evdi.%d/drm/card%d", root, card, card); rmdir(path);
        snprintf(path, sizeof(path), "%s/evdi.%d/drm", root, card); rmdir(path);
        snprintf(path, sizeof(path), "%s/evdi.%d", root, card); rmdir(path);
    }
    assert(rmdir(root) == 0);
}

/* T752: Mutter51 CPU-copy output uses advertised XBGR8888. */
static void test_t752(void) {
    frame_exchange_init(&g_frames); g_running=1;
    on_mode_changed((struct evdi_mode){8,8,60,32,0x34324258}, &g_capture);
    assert(g_capture.have_mode && "T752: accept supported 8-bit XBGR through explicit conversion");
    unsigned char *native=t752_registered.buffer;
    for (int y=0;y<8;y++) for (int x=0;x<8;x++) {
        unsigned char *pixel=native+y*t752_registered.stride+4*x;
        pixel[0]=255;pixel[1]=0;pixel[2]=0;pixel[3]=255;
    }
    t752_grabs=1;t752_count=2;
    t752_rects[0]=(struct evdi_rect){0,0,8,8};t752_rects[1]=t752_rects[0];
    grab_now(&g_capture);
    assert(*(uint32_t*)g_capture.framebuffer==0xffff0000 && "T752: overlapping damage must not double-swap red/blue");
    unsigned char nv12[96];capture_to_nv12(&g_capture,g_capture.framebuffer,nv12,NULL,NULL);
    assert(nv12[0]==63 && nv12[64]==102 && nv12[65]==240 && "T752: red must stay red in NV12");
    on_mode_changed((struct evdi_mode){8,8,60,32,0x34325258}, &g_capture);
    assert(t752_registered.buffer==g_capture.framebuffer && "T752: same-size channel-order changes must replace registration");
    free(g_capture.framebuffer);g_capture.framebuffer=NULL;
    frame_exchange_free(&g_frames);pthread_cond_destroy(&g_frames.ready);
}

/* T753: event-owned cursor removal must restore a static captured background. */
static void test_t753(void) {
    frame_exchange_init(&g_frames);
    t497_capture_events = 1;
    g_running = 1;
    on_mode_changed((struct evdi_mode){8, 8, 60, 32, 0x34325258}, &g_capture);
    struct evdi_cursor_set cursor = {.width=2, .height=2, .enabled=1,
        .buffer_length=16, .stride=8, .pixel_format=0x34325241};
    cursor.buffer = malloc(16); assert(cursor.buffer);
    for (int i=0;i<4;i++) cursor.buffer[i] = 0xffffffff;
    on_cursor_set(cursor, &g_capture);
    assert(*(uint32_t *)g_capture.framebuffer == 0xffffffff && "T753: cursor events must be composed");
    on_cursor_move((struct evdi_cursor_move){3, 2}, &g_capture);
    assert(*(uint32_t *)g_capture.framebuffer == 0x18181818 && "T753: old cursor area must be restored");
    assert(*(uint32_t *)(g_capture.framebuffer+2*g_capture.mode_stride+12) == 0xffffffff);
    on_cursor_set((struct evdi_cursor_set){0}, &g_capture);
    for (int i=0;i<g_capture.fb_size;i++) assert(g_capture.framebuffer[i]==0x18 && "T753: hide must restore background without new desktop damage");
    free(g_capture.framebuffer);g_capture.framebuffer=NULL;
    frame_exchange_free(&g_frames);conv_pool_destroy(&g_conversion);
    pthread_cond_destroy(&g_frames.ready);
}

/* T751: capacity exhaustion must not hot-add a DRM card under Xorg. */
static void test_t751(void) {
    char root[] = "/tmp/blent-t751-XXXXXX", path[4096];
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    t751_xorg_running = 1;
    int index = -1;
    assert(acquire_capture_device_in(root, -1, -1, &g_running, &index) == EVDI_INVALID_HANDLE);
    assert(mock_add_calls == 0 && "T751: exhausted Xorg capacity must not add a DRM card");
    make_test_card(root, 17);
    evdi_handle reused = acquire_capture_device_in(root, -1, -1, &g_running, &index);
    assert(reused && index == 17 && mock_add_calls == 0);
    assert(acquire_capture_device_in(root, -1, -1, &g_running, &index) == EVDI_INVALID_HANDLE);
    assert(mock_add_calls == 0 && "T751: leased Xorg capacity must not trigger hot-add");
    evdi_close(reused);
    snprintf(path, sizeof(path), "%s/card17", root); unlink(path);
    snprintf(path, sizeof(path), "%s/evdi.17/drm/card17", root); rmdir(path);
    snprintf(path, sizeof(path), "%s/evdi.17/drm", root); rmdir(path);
    snprintf(path, sizeof(path), "%s/evdi.17", root); rmdir(path);
    assert(rmdir(root) == 0);
}

static void assert_small_scaled_modes(int scale) {
    for (int small = 1; small < 2 * scale; small++) {
        for (int axis = 0; axis < 2; axis++) {
            g_running = 1;
            g_capture.capture_failed = 0; /* Independent mode-validation scenario. */
            struct evdi_mode mode = {axis ? 2 * scale : small, axis ? small : 2 * scale, 60, 32, 0x34325258};
            on_mode_changed(mode, &g_capture);
            assert(!g_capture.have_mode && !g_frames.buffers_ready && !g_running && "T082: undersized mode reaches conversion");
        }
    }
}

static void test_t082(void) {
    frame_exchange_init(&g_frames);
    for (int scale = 1; scale <= 4; scale++) {
        g_capture.scale = scale;
        assert_small_scaled_modes(scale);
        g_running = 1;
        g_capture.capture_failed = 0;
        struct evdi_mode mode = {2 * scale, 2 * scale, 60, 32, 0x34325258};
        on_mode_changed(mode, &g_capture);
        assert(g_frames.width == 2 && g_frames.height == 2 && g_capture.have_mode);
        test_conversion(2 * scale, 2 * scale, scale);
        test_conversion(2 * scale + 1, 2 * scale + 1, scale);
    }
    free(g_capture.framebuffer);
    frame_exchange_free(&g_frames);
    pthread_cond_destroy(&g_frames.ready);
}

static void test_t113(void) {
    test_stalled_fifo(T113_DEADLINE);
    test_stalled_fifo(T113_RETIRE);
    test_stalled_fifo(T113_SUSPEND);
    test_stalled_fifo(T113_SHUTDOWN);
}

static void test_t083(void) {
    int pipefd[2];
    pthread_t writer = start_test_writer(pipefd);
    read_test_frame(pipefd[0], 8, 8);
    for (int i = 0; i < 50; i++) {
        struct evdi_mode mode = {8 + (i % 2) * 2, 8, 60, 32, 0x34325258};
        on_mode_changed(mode, &g_capture);
        publish_frame(&g_capture);
        read_test_frame(pipefd[0], mode.width, mode.height);
    }
    signal(SIGTERM, handle_signal);
    assert(pthread_kill(writer, SIGTERM) == 0);
    stop_test_writer(writer, pipefd);
}

static void test_t081(void) {
    int pipefd[2];
    pthread_t writer = start_test_writer(pipefd);
    read_test_frame(pipefd[0], 8, 8);
    for (int i = 0; i < 3; i++) {
        usleep(50000); /* several unchanged frames, before the idle keepalive */
        long long start = now_ms();
        struct evdi_mode mode = {10 + i * 2, 8, 60, 32, 0x34325258};
        on_mode_changed(mode, &g_capture);
        assert(now_ms() - start < 250 && "T081: idle writer falsely retains buffer ownership");
        read_test_frame(pipefd[0], mode.width, mode.height);
    }
    stop_test_writer(writer, pipefd);
}

static void test_t012(void) {
    test_conversion(6, 4, 1);
    test_conversion(7, 4, 1);
    test_conversion(6, 5, 1);
    test_conversion(7, 5, 1);
    test_conversion(13, 9, 2);
}

static void test_t013(void) {
    /* Regression T013: announce the packed size on initial and changed modes,
     * without emitting a false change for repeated compositor events. */
    frame_exchange_init(&g_frames);
    g_capture.scale = 2;
    struct evdi_mode mode = {13, 9, 60, 32, 0x34325258};
    on_mode_changed(mode, &g_capture);
    on_mode_changed(mode, &g_capture);
    mode.width = 20;
    mode.height = 12;
    on_mode_changed(mode, &g_capture);
    free(g_capture.framebuffer);
    frame_exchange_free(&g_frames);
    pthread_cond_destroy(&g_frames.ready);
}

static void stop_test_pool(void) {
    conv_pool_stop(&g_conversion);
}

static void test_t2518(void)
{
    permitted_cpus = 32;
    frame_exchange_init(&g_frames);
    g_capture.scale = 1;
    conv_pool_init(0);
    assert(g_conversion.count == 1);
    struct evdi_mode mode = {1280, 800, 60, 32, 0x34325258};
    on_mode_changed(mode, &g_capture);
    assert(g_conversion.count == 4);
    fail_worker = 2;
    on_mode_changed(mode, &g_capture);
    assert(g_conversion.count == 4);
    on_mode_changed((struct evdi_mode){320, 240, 60, 32, 0x34325258}, &g_capture);
    assert(g_conversion.count == 1);
    on_mode_changed(mode, &g_capture);
    assert(g_conversion.count == 2);
    fail_worker = 0;
    on_mode_changed((struct evdi_mode){1282, 800, 60, 32, 0x34325258}, &g_capture);
    assert(g_conversion.count == 4);
    conv_pool_destroy(&g_conversion);
    free(g_capture.framebuffer);
    frame_exchange_free(&g_frames);
    pthread_cond_destroy(&g_frames.ready);
}

static void test_t383_affinity(void)
{
    const int available[] = {1, 2, 4, 8, 32, 130, 256, -1, -2};
    const int expected[] = {1, 1, 2, 6, 30, 128, 128, 6, 1};
    for (size_t i = 0; i < sizeof(available) / sizeof(available[0]); i++) {
        permitted_cpus = available[i];
        pid_t child = fork();
        assert(child >= 0);
        if (child == 0) {
            conv_pool_init(0);
            conv_pool_mode(&g_conversion, 8192, 4096, 1);
            assert(g_conversion.count == expected[i] && "T383: worker budget ignores allowed CPUs");
            conv_pool_destroy(&g_conversion);
            _exit(0);
        }
        int status;
        assert(waitpid(child, &status, 0) == child);
        assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    }
}

static void t474_capacity_case(const char *request, int effective, int failure)
{
    pid_t child = fork();
    assert(child >= 0);
    if (child == 0)
    {
        permitted_cpus = 1;
        fail_worker = failure;
        char *args[] = {"helper", "--conversion-threads", (char *)request};
        helper_options_t options = parse_helper_options(3, args);
        if (options.invalid)
        {
            assert(effective == 0 && options.conversion_threads == 0);
            _exit(0);
        }
        conv_pool_init(options.conversion_threads);
        conv_pool_mode(&g_conversion, 8, 8, 1);
        assert(g_conversion.count == effective && "T474: explicit capacity ignored or incorrect failure accounting");
        test_conversion(8, 8, 1);
        conv_pool_destroy(&g_conversion);
        _exit(0);
    }
    int status;
    assert(waitpid(child, &status, 0) == child);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
}

static void test_t474_capacity(void)
{
    t474_capacity_case("0", 1, 0);
    t474_capacity_case("1", 1, 0);
    t474_capacity_case("8", 8, 0);
    t474_capacity_case("128", 128, 0);
    t474_capacity_case("128", 3, 3);
    t474_capacity_case("129", 0, 0);
    t474_capacity_case("-1", 0, 0);
    t474_capacity_case("8junk", 0, 0);
    t474_capacity_case("4294967304", 0, 0);
}

static void t2451_shutdown(int failed_join, int writer_fails)
{
    evdi_handle handle = malloc(sizeof(*handle));
    assert(handle);
    handle->fd = eventfd(0, EFD_CLOEXEC);
    assert(handle->fd >= 0);
    frame_exchange_init(&g_frames);
    g_running = 0;
    fail_worker = 3;
    t497_fail_writer = writer_fails;
    pthread_t writer = 0;
    int started = start_capture_writer("unused", 4, &writer);
    assert(started == !writer_fails);
    assert(g_conversion.count == 3);
    t2451_fail_join = failed_join;
    shutdown_capture(handle, started ? writer : 0);
    assert(!t2451_unconfirmed);
    assert(mock_disconnect_calls == 1);
}

static void t2451_expect(int failed_join, int writer_fails)
{
    pid_t child = fork();
    assert(child >= 0);
    if (child == 0)
    {
        t2451_shutdown(failed_join, writer_fails);
        exit(EXIT_SUCCESS);
    }
    int status;
    assert(waitpid(child, &status, 0) == child);
    assert(WIFEXITED(status));
    assert(WEXITSTATUS(status) == (failed_join ? EXIT_FAILURE : EXIT_SUCCESS));
}

static void test_t2451_writer(void)
{
    t2451_expect(0, 0);
    t2451_expect(1, 0);
}

static void test_t2451_conversion(void)
{
    t2451_expect(0, 1);
    t2451_expect(1, 1);
    t2451_expect(2, 1);
    t2451_expect(3, 0);
}

static void test_t047(void)
{
    fail_worker = 2;
    conv_pool_init(0);
    conv_pool_mode(&g_conversion, 640, 400, 2);
    assert(g_conversion.count == 2 && "T047: count only successfully created workers");
    test_conversion(8, 8, 1);
    stop_test_pool();
}

static void test_t272(void) {
    int pipefd[2];
    assert(pipe(pipefd) == 0);
    assert(close(pipefd[1]) == 0);
    struct evdi_device_context handle = {.fd = pipefd[0]};
    g_capture.have_mode = 0;
    g_running = 1;
    alarm(2); /* T272: a persistent hangup must not spin forever. */
    capture_run(&g_capture, &handle);
    alarm(0);
    assert(close(pipefd[0]) == 0);
    alarm(2); /* T272: POLLNVAL must retire the loop too. */
    capture_run(&g_capture, &handle);
    alarm(0);
    assert(pipe(pipefd) == 0);
    assert(close(pipefd[0]) == 0);
    handle.fd = pipefd[1];
    alarm(2); /* T272: a pipe writer without readers reports POLLERR. */
    capture_run(&g_capture, &handle);
    alarm(0);
    assert(close(pipefd[1]) == 0);
}

static void check_t315_exit_status(int condition, int expected) {
    int pipefd[2];
    assert(pipe(pipefd) == 0);
    assert(close(pipefd[1]) == 0);
    evdi_handle handle = malloc(sizeof(*handle));
    assert(handle);
    handle->fd = pipefd[0];
    g_capture.handle = handle;
    initialize_helper_runtime();
    if (condition == 1) {
        struct evdi_mode mode = {.bits_per_pixel = 16};
        assert(!validate_frame_format(&g_capture, mode));
    } else if (condition == 2) {
        handle_signal(SIGTERM);
    }
    alarm(2);
    int status = run_capture(handle, 0);
    alarm(0);
    assert(mock_disconnect_calls == 1 && "T315: every exit must disconnect");
    assert(g_capture.handle == EVDI_INVALID_HANDLE && "T315: every exit must close the device");
    assert(status == expected && "T315: fatal errors must not report successful shutdown");
}

static void test_t315_channel(void) { check_t315_exit_status(0, 1); }
static void test_t315_mode(void) { check_t315_exit_status(1, 1); }
static void test_t315_signal(void) { check_t315_exit_status(2, 0); }

static void test_t324(void) {
    alarm(5);
    int pipefd[2];
    pthread_t writer = start_test_writer(pipefd);
    read_test_frame(pipefd[0], 8, 8);
    pause_writer = 1;
    while (!writer_paused) {
        publish_frame(&g_capture);
        usleep(1000);
    }
    /* Begin mode retirement while the writer is paused, without timing out. */
    pthread_mutex_lock(&g_frames.mutex);
    g_frames.buffers_ready = 0;
    g_frames.latest_valid = 0;
    g_frames.generation++;
    pthread_mutex_unlock(&g_frames.mutex);
    pause_writer = 0;
    while (g_frames.writer_busy) usleep(1000);
    unsigned char bytes[96];
    ssize_t received = read(pipefd[0], bytes, sizeof(bytes));
    int running = g_running;
    stop_test_writer(writer, pipefd);
    assert(running && "T324: discard a retired frame without stopping capture");
    assert(received <= 0 && "T324: writer sent a retired frame after generation cutoff");
    alarm(0);
}

static void test_t274(void) {
    alarm(5);
    int pipefd[2];
    pthread_t writer = start_test_writer(pipefd);
    read_test_frame(pipefd[0], 8, 8);
    pause_writer = 1;
    while (!writer_paused) {
        publish_frame(&g_capture);
        usleep(1000);
    }
    struct evdi_mode smaller = {4, 4, 60, 32, 0x34325258};
    long long started = now_ms();
    on_mode_changed(smaller, &g_capture);
    assert(now_ms() - started < 2500 && "T274: mode retirement must remain bounded");
    pause_writer = 0;
    while (g_frames.writer_busy) usleep(1000);
    unsigned char bytes[96];
    assert(read(pipefd[0], bytes, sizeof(bytes)) == 0 &&
           "T274: retired writer must close without sending stale frame bytes");
    stop_test_writer(writer, pipefd);
    alarm(0);
}

static void check_allocation_failure(int allocation, int changed_mode) {
    frame_exchange_init(&g_frames);
    struct evdi_mode mode = {8, 8, 60, 32, 0x34325258};
    if (changed_mode) {
        on_mode_changed(mode, &g_capture);
        assert(g_capture.have_mode && g_frames.buffers_ready && g_capture.buffer_registered);
        mode.width = 10;
    }
    allocation_countdown = allocation;
    on_mode_changed(mode, &g_capture);
    assert(!g_running && "T279: failed allocation must allow helper-exit recovery");
    assert(!g_capture.have_mode && !g_frames.buffers_ready && !g_capture.buffer_registered);
    free(g_capture.framebuffer);
    frame_exchange_free(&g_frames);
    pthread_cond_destroy(&g_frames.ready);
}

static void test_t279(void) {
    for (int changed_mode = 0; changed_mode <= 1; changed_mode++) {
        for (int allocation = 1; allocation <= 10; allocation++) {
            pid_t child = fork();
            assert(child >= 0);
            if (child == 0) {
                check_allocation_failure(allocation, changed_mode);
                _exit(0);
            }
            int status;
            assert(waitpid(child, &status, 0) == child);
            assert(WIFEXITED(status) && WEXITSTATUS(status) == 0 &&
                   "T279: capture continued after mode allocation failure");
        }
    }
}

static void test_t254(void)
{
    alarm(5); /* A missed dispatch must fail instead of hanging the suite. */
    unsigned char source[8 * 8 * 4];
    unsigned char destination[8 * 8 * 3 / 2];
    g_capture.mode_w = g_capture.mode_h = g_frames.width = g_frames.height = 8;
    g_capture.mode_stride = 8 * 4;
    g_capture.scale = 1;
    conv_pool_init(0);
    conv_pool_mode(&g_conversion, 1280, 800, 1);
    assert(g_conversion.count > 1);
    for (int frame = 0; frame < 4; frame++)
    {
        int white = frame % 2;
        memset(source, white ? 255 : 0, sizeof(source));
        memset(destination, 0, sizeof(destination));
        capture_to_nv12(&g_capture, source, destination, NULL, NULL);
        assert(g_conversion.last_jobs > 1);
        int luma = white ? 235 : 16;
        for (size_t i = 0; i < sizeof(destination); i++)
            assert(destination[i] == (i < 64 ? luma : 128) && "T254: original workers finished this frame");
    }
    stop_test_pool();
    alarm(0);
}

static void test_t048(void) {
    frame_exchange_init(&g_frames);
    struct evdi_mode mode = {8, 8, 60, 16, 0x36314752};
    on_mode_changed(mode, &g_capture);
    assert(!g_capture.have_mode && !g_frames.buffers_ready && "T048: reject non-BGRA data before conversion");
    mode.bits_per_pixel = 32;
    mode.pixel_format = 0x30335258; /* T752 adds XBGR8888; packed 10-bit is still unsupported. */
    on_mode_changed(mode, &g_capture);
    assert(!g_capture.have_mode && !g_frames.buffers_ready);
}

static void test_t049(void) {
    int pipefd[2];
    assert(pipe2(pipefd, O_NONBLOCK) == 0);
    g_fifo.fd = pipefd[1];
    stall_once = 1;
    const unsigned char frame[] = {1, 2, 3, 4};
    assert(fifo_writer_write(&g_fifo, frame, sizeof(frame), g_frames.generation) == 0 && "T049: transient poll timeout lost frame");
    unsigned char received[4];
    assert(read(pipefd[0], received, sizeof(received)) == sizeof(received));
    assert(memcmp(frame, received, sizeof(frame)) == 0);
    close(pipefd[0]);
    close(pipefd[1]);
}

static void test_t050(void) {
    pthread_t thread;
    pthread_mutex_lock(&g_frames.mutex);
    assert(pthread_create(&thread, NULL, sample_latency, NULL) == 0);
    while (!atomic_load(&sample_started)) usleep(1000);
    usleep(20000);
    int finished_while_locked = atomic_load(&sample_finished);
    pthread_mutex_unlock(&g_frames.mutex);
    pthread_join(thread, NULL);
    assert(!finished_while_locked && "T050: writer bypassed the statistics lock");
    assert(g_frames.latency_count == 1);
}

static void test_t051(void) {
    char root[] = "/tmp/blent-card-test-XXXXXX";
    assert(mkdtemp(root));
    const char *paths[] = {"evdi.9", "evdi.9/drm", "evdi.9/drm/card9",
                           "evdi.0", "evdi.0/drm", "evdi.0/drm/card0"};
    char path[4096];
    for (size_t i = 0; i < sizeof(paths) / sizeof(paths[0]); i++) {
        snprintf(path, sizeof(path), "%s/%s", root, paths[i]);
        assert(mkdir(path, 0700) == 0);
    }
    int card = find_evdi_device_in(root);
    for (int i = 5; i >= 0; i--) {
        snprintf(path, sizeof(path), "%s/%s", root, paths[i]);
        assert(rmdir(path) == 0);
    }
    rmdir(root);
    assert(card == 0 && "T051: use the lowest available card, including card0");
}

static void test_t2749(void) {
    char root[] = "/tmp/blent-t2749-XXXXXX", pid[128], path[160];
    assert(mkdtemp(root));
    snprintf(pid, sizeof(pid), "%s/123", root);
    assert(mkdir(pid, 0700) == 0);
    snprintf(path, sizeof(path), "%s/comm", pid);
    FILE *name = fopen(path, "w");
    assert(name && fputs("Xwayland\n", name) >= 0);
    assert(fclose(name) == 0);
    add_result = 1;
    assert(!request_evdi_device(root) && "T2749: refuse hot-add with a live Xwayland");
    assert(mock_add_calls == 0);
    assert(!unlink(path) && !rmdir(pid) && !rmdir(root));
    assert(!request_evdi_device(root) && "T2749: missing process inventory");
}

static void test_t052(void) {
    char root[] = "/tmp/blent-t052-XXXXXX";
    assert(mkdtemp(root));
    add_result = 0;
    assert(!request_evdi_device(root) && "T052: libevdi reports failure as zero bytes written");
    add_result = -1;
    assert(!request_evdi_device(root));
    add_result = 1;
    assert(request_evdi_device(root));
    assert(!rmdir(root));
}

static void t293_uniform_color(int red, int green, int blue, int scale) {
    g_capture.mode_w = g_capture.mode_h = 16;
    g_capture.mode_stride = 80; /* exercise padded source rows */
    g_capture.scale = scale;
    g_frames.width = g_frames.height = (16 / scale) & ~1;
    unsigned char source[16 * 80] = {0}, dest[16 * 16 * 3 / 2];
    for (int y = 0; y < 16; y++) {
        for (int x = 0; x < 16; x++) {
            unsigned char *pixel = source + y * 80 + x * 4;
            pixel[0] = blue; pixel[1] = green; pixel[2] = red; pixel[3] = 255;
        }
    }
    capture_to_nv12(&g_capture, source, dest, NULL, NULL);
    /* Independent equations from ITU-R BT.709-6, section 3.2–3.4.
       Input RGB is full-range 8-bit; output Y/Cb/Cr is limited-range. */
    const double luma = (0.2126 * red + 0.7152 * green + 0.0722 * blue) / 255.0;
    const int expected_y = (int)(16 + 219 * luma + 0.5);
    const int expected_u = (int)(128 + 224 * (blue / 255.0 - luma) / 1.8556 + 0.5);
    const int expected_v = (int)(128 + 224 * (red / 255.0 - luma) / 1.5748 + 0.5);
    const int pixels = g_frames.width * g_frames.height;
    for (int i = 0; i < pixels; i++) assert(abs(dest[i] - expected_y) <= 1);
    const int tolerance = (red == green && green == blue) ? 0 : 1;
    for (int i = pixels; i < pixels * 3 / 2; i += 2) {
        assert(abs(dest[i] - expected_u) <= tolerance && "T293: neutral pixels gained blue-difference chroma");
        assert(abs(dest[i + 1] - expected_v) <= tolerance);
    }
}

static void test_t293(void) {
    for (int scale = 1; scale <= 4; scale++) {
        for (int gray = 0; gray <= 255; gray++) t293_uniform_color(gray, gray, gray, scale);
        for (int color = 0; color < 8; color++)
            t293_uniform_color((color & 1) * 255, ((color >> 1) & 1) * 255,
                               ((color >> 2) & 1) * 255, scale);
    }
}

/* T750: periodic requests must not exceed their configured integer rate. */
static void test_t750_period(void)
{
    for (int fps = 1; fps <= 240; fps++)
    {
        g_capture.fps = fps;
        long long period = capture_period_ns(g_capture.fps);
        assert((long long)period * fps >= 1000000000 && "T750: truncated period exceeds configured FPS");
        assert((long long)(period - 1) * fps < 1000000000);
    }
    const int invalid[] = {INT_MIN, -1, 0};
    for (unsigned i = 0; i < 3; i++)
    {
        g_capture.fps = invalid[i];
        assert(capture_period_ns(g_capture.fps) == 16666667);
    }
    g_capture.fps = INT_MAX;
    assert(capture_period_ns(g_capture.fps) == 1);
}

static void test_t294(void)
{
    g_capture.have_mode = 1;
    for (long long elapsed = 249; elapsed <= 251; elapsed++)
    {
        g_capture.cadence = (capture_cadence_t){.idle_until_ns = 1250000000};
        mock_monotonic_ms = 1000 + elapsed;
        mock_grab_calls = 0;
        int expired = elapsed >= 250;
        assert(capture_wait_ns(&g_capture, monotonic_ns()) == (expired ? 0 : 1000000));
        long long now = mock_monotonic_ms * 1000000;
        capture_if_due(&g_capture, now, 16000000);
        capture_if_due(&g_capture, now, 16000000);
        assert(mock_grab_calls == expired);
        assert(capture_wait_ns(&g_capture, monotonic_ns()) > 0);
    }
}

static void test_t405_writable_fifo(void) {
    int ends[2];
    assert(pipe2(ends, O_NONBLOCK) == 0);
    g_fifo.fd = ends[1];
    const unsigned char source[] = {1, 2, 3, 4};
    mock_poll_calls = 0;
    assert(fifo_writer_write(&g_fifo, source, sizeof(source), g_frames.generation) == 0);
    assert(mock_poll_calls == 0 && "T405: an immediately writable FIFO needs no readiness poll");
    unsigned char received[sizeof(source)];
    assert(read(ends[0], received, sizeof(received)) == sizeof(received));
    assert(memcmp(received, source, sizeof(source)) == 0);
    close(ends[0]); close(ends[1]);
    g_fifo.fd = -1;
}

static void test_t405_capture_deadline(void)
{
    mock_monotonic_ms = 1000;
    g_capture.have_mode = 1;
    g_capture.cadence.next_request_ns = 1016000000;
    assert(capture_wait_ns(&g_capture, monotonic_ns()) == 16000000 &&
           "T405: capture must wait for its deadline; events wake poll immediately");
    mock_monotonic_ms = -1;
}

static void test_t405_idle_writer(void) {
    frame_exchange_init(&g_frames);
    frame_exchange_resize(&g_frames, 4, 4);
    assert(frame_exchange_allocated(&g_frames));
    memset(g_frames.fill.data, 42, (size_t)g_frames.size);
    g_frames.buffers_ready = 1;
    frame_exchange_publish(&g_frames, 0, g_frames.generation);
    int ends[2];
    assert(pipe(ends) == 0);
    g_fifo.fd = ends[1];
    g_running = 1;
    mock_monotonic_ms = 1000;
    t405_check_idle_wait = 1;
    writer_run(&g_writer);
    assert(t405_idle_wait_seen == 1);
    unsigned char data[24];
    assert(read(ends[0], data, sizeof(data)) == sizeof(data));
    assert(data[0] == 42 && data[23] == 42);
    close(ends[0]); close(ends[1]);
    g_fifo.fd = -1;
    frame_exchange_free(&g_frames);
    mock_monotonic_ms = -1;
}

static void test_t290(void)
{
    const long long uptimes[] = {1234,
                                 (long long)INT_MAX - 1,
                                 (long long)INT_MAX + 17,
                                 (long long)INT_MAX + 18,
                                 (long long)UINT_MAX + 18,
                                 (1LL << 40) + INT_MAX + 1000};
    for (size_t i = 0; i < sizeof(uptimes) / sizeof(uptimes[0]); i++)
    {
        mock_monotonic_ms = uptimes[i];
        g_capture.have_mode = 1;
        g_capture.cadence.next_request_ns = 0; /* first request, or an overdue request after a long wait */
        assert(capture_wait_ns(&g_capture, monotonic_ns()) == 0 &&
               "T290: overdue pipeline capture gained a poll delay");
        g_capture.cadence.next_request_ns = mock_monotonic_ms * 1000000 + 16000000;
        assert(capture_wait_ns(&g_capture, monotonic_ns()) ==
               16000000); /* T405: exact deadline, still wide before clamping. */
        g_capture.cadence.next_request_ns = mock_monotonic_ms * 1000000 + 1000000;
        assert(capture_wait_ns(&g_capture, monotonic_ns()) == 1000000);
        g_capture.cadence.next_request_ns = mock_monotonic_ms * 1000000;
        assert(capture_wait_ns(&g_capture, monotonic_ns()) == 0);
        g_capture.cadence.idle_until_ns = (mock_monotonic_ms + 150) * 1000000;
        assert(capture_wait_ns(&g_capture, monotonic_ns()) == 150000000);
        g_capture.cadence.idle_until_ns = (mock_monotonic_ms - 1) * 1000000;
        assert(capture_wait_ns(&g_capture, monotonic_ns()) == 0);
        g_capture.cadence.idle_until_ns = 0;
        g_capture.have_mode = 0;
        assert(capture_wait_ns(&g_capture, monotonic_ns()) == 100000000);
    }
    mock_monotonic_ms = -1;
}

/* Independent, structurally valid base block with one non-header payload byte. */
static const unsigned char fixture_edid[128] = {0, 255, 255, 255, 255, 255, 255, 0,
                                                [24] = 0x5a, [127] = 172};

static void t340_startup_case(int bytes)
{
    char root[] = "/tmp/blent-t340-XXXXXX";
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    char path[4096];
    snprintf(path, sizeof(path), "%s/edid", root);
    if (bytes >= 0)
    {
        int fd = open(path, O_CREAT | O_WRONLY, 0600);
        assert(fd >= 0);
        if (bytes == 128)
            assert(write(fd, fixture_edid, sizeof(fixture_edid)) == sizeof(fixture_edid));
        else
            assert(ftruncate(fd, bytes) == 0);
        close(fd);
    }
    else if (bytes == -2)
    {
        assert(mkdir(path, 0700) == 0);
    }
    char *args[] = {"evdi_helper", "--edid", path};
    int status = evdi_helper_main(3, args);
    if (bytes == -2) assert(rmdir(path) == 0);
    else if (bytes >= 0) assert(unlink(path) == 0);
    assert(rmdir(root) == 0);
    assert(status == 1);
    assert(mock_open_calls == 0);
    int readable = bytes == 128;
    assert(mock_add_calls == readable && "T340: unreadable EDID requested a kernel device");
    assert(mock_discovery_calls == readable && "T340: unreadable EDID reached DRM discovery");
}

static void test_t340_missing(void) { t340_startup_case(-1); }
static void test_t340_directory(void) { t340_startup_case(-2); }
static void test_t340_empty(void) { t340_startup_case(0); }
static void test_t340_oversized(void) { t340_startup_case(32769); }
static void test_t340_readable(void) { t340_startup_case(128); }

static void t1960_reject_edid(char *path, const unsigned char *bytes, size_t size)
{
    int fd = open(path, O_CREAT | O_TRUNC | O_WRONLY, 0600);
    assert(fd >= 0);
    assert(write(fd, bytes, size) == (ssize_t)size);
    assert(close(fd) == 0);

    char *args[] = {"evdi_helper", "--edid", path};
    assert(evdi_helper_main(3, args) == 1);
    assert(unlink(path) == 0);
    assert(mock_discovery_calls == 0 && "T1960: malformed EDID reached DRM discovery");
    assert(mock_add_calls == 0 && mock_open_calls == 0);
}

static void test_t1960(void)
{
    char root[] = "/tmp/blent-t1960-XXXXXX", path[4096];
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    snprintf(path, sizeof(path), "%s/edid", root);
    unsigned char block[256] = {0, 255, 255, 255, 255, 255, 255, 0};
    block[126] = 1;
    block[127] = 5;
    block[128] = 2;
    block[255] = 254;

    t1960_reject_edid(path, block, 1);
    t1960_reject_edid(path, block, 128);
    t1960_reject_edid(path, block, 255);
    block[0] = 1;
    block[127] = 4;
    t1960_reject_edid(path, block, sizeof(block));
    block[0] = 0;
    block[127] = 4;
    t1960_reject_edid(path, block, sizeof(block));
    block[127] = 5;
    block[255] = 253;
    t1960_reject_edid(path, block, sizeof(block));
    assert(rmdir(root) == 0);
}

static void t341_regular_edid(void)
{
    char root[] = "/tmp/blent-t341-regular-XXXXXX", path[4096], link[4096];
    assert(mkdtemp(root));
    snprintf(path, sizeof(path), "%s/custom edid.bin", root);
    snprintf(link, sizeof(link), "%s/linked edid.bin", root);
    int fd = open(path, O_CREAT | O_WRONLY, 0600);
    assert(fd >= 0);
    assert(write(fd, fixture_edid, sizeof(fixture_edid)) == sizeof(fixture_edid));
    close(fd);
    assert(symlink("custom edid.bin", link) == 0);
    const char *inputs[] = {path, link};
    for (int i = 0; i < 2; i++)
    {
        long size = 0;
        unsigned char *edid = read_edid_file(inputs[i], &size);
        assert(edid && "T341: readable EDID or symlink rejected");
        assert(size == sizeof(fixture_edid));
        assert(memcmp(edid, fixture_edid, sizeof(fixture_edid)) == 0);
        free(edid);
    }
    assert(unlink(link) == 0);
    assert(unlink(path) == 0);
    assert(rmdir(root) == 0);
}

static void test_t341(void) {
    t341_regular_edid();
    char root[] = "/tmp/blent-t341-XXXXXX", path[4096];
    assert(mkdtemp(root));
    snprintf(path, sizeof(path), "%s/edid", root);
    assert(mkfifo(path, 0600) == 0);
    pid_t reader = fork();
    assert(reader >= 0);
    if (reader == 0) {
        alarm(2);
        long size;
        unsigned char *edid = read_edid_file(path, &size);
        assert(edid == NULL && "T341: FIFO cannot supply seekable EDID input");
        _exit(0);
    }
    int status;
    assert(waitpid(reader, &status, 0) == reader);
    assert(unlink(path) == 0);
    assert(rmdir(root) == 0);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == 0 &&
           "T341: EDID reader blocked waiting for a FIFO writer");
}

static void t343_regular_destination(void) {
    char path[] = "/tmp/blent-t343-file-XXXXXX";
    const char original[] = "existing file contents";
    int file = mkstemp(path);
    assert(file >= 0);
    assert(write(file, original, sizeof(original)) == sizeof(original));
    g_fifo.path = path;
    int writer = fifo_writer_open(&g_fifo);
    if (writer >= 0) {
        assert(write(writer, "frame", 5) == 5);
        close(writer);
    }
    char actual[sizeof(original)];
    assert(pread(file, actual, sizeof(actual), 0) == sizeof(actual));
    close(file);
    assert(unlink(path) == 0);
    assert(memcmp(actual, original, sizeof(original)) == 0 &&
           "T343: capture overwrote an ordinary file");
    assert(writer < 0 && "T343: accepted a non-FIFO capture destination");
}

static void t343_fifo_destination(void) {
    char root[] = "/tmp/blent-t343-fifo-XXXXXX", path[4096], link[4096];
    assert(mkdtemp(root));
    snprintf(path, sizeof(path), "%s/capture pipe", root);
    snprintf(link, sizeof(link), "%s/linked pipe", root);
    assert(mkfifo(path, 0600) == 0);
    g_fifo.path = path;
    assert(fifo_writer_open(&g_fifo) < 0 && "T343: FIFO without reader should fail promptly");
    int reader = open(path, O_RDONLY | O_NONBLOCK);
    assert(reader >= 0);
    int writer = fifo_writer_open(&g_fifo);
    assert(writer >= 0);
    assert(write(writer, "frame", 5) == 5);
    char actual[5];
    assert(read(reader, actual, sizeof(actual)) == sizeof(actual));
    assert(memcmp(actual, "frame", sizeof(actual)) == 0);
    assert(symlink("capture pipe", link) == 0);
    g_fifo.path = link;
    assert(fifo_writer_open(&g_fifo) < 0 && "T343: symlink destination must remain rejected");
    close(writer);
    close(reader);
    assert(unlink(link) == 0);
    assert(unlink(path) == 0);
    assert(rmdir(root) == 0);
}

static void test_t343(void) {
    alarm(2);
    t343_regular_destination();
    t343_fifo_destination();
    alarm(0);
}

/* T330: production option parsing/allocation, fake DRM inodes, real flock.
   The Rust daemon fixture starts concurrent helpers and owns their lifetime. */
static int t330_command_lease(int argc, char **argv, const char *root) {
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    helper_options_t options = parse_helper_options(argc, argv);
    assert(!options.invalid);
    int card = -1;
    evdi_handle handle = acquire_capture_device_in(root, options.pinned_card, options.preferred_card,
                                                   &g_running, &card);
    if (handle == EVDI_INVALID_HANDLE) return 1;
    printf("EVDI_CONNECTED card%d\n", card);
    fflush(stdout);
    alarm(20);
    for (;;) pause(); /* SIGTERM/SIGKILL closes the leased fake inode. */
}

/* T226: no encoder may see new bytes appended to a retired partial frame. */
static void test_t226(void) {
    char root[] = "/tmp/blent-t226-XXXXXX", path[4096], fresh[4096];
    assert(mkdtemp(root));
    snprintf(path, sizeof(path), "%s/frames", root);
    snprintf(fresh, sizeof(fresh), "%s/new", root);
    assert(mkfifo(path, 0600) == 0);
    int old_reader = open(path, O_RDONLY | O_NONBLOCK);
    assert(old_reader >= 0);
    g_fifo.path = path;
    assert(ensure_writer_fifo(&g_writer));
    size_t capacity = (size_t)fcntl(g_fifo.fd, F_GETPIPE_SZ);
    size_t size = capacity + 64;
    unsigned char *frame = malloc(size);
    assert(frame);
    memset(frame, 48, size);
    assert(fifo_writer_write(&g_fifo, frame, size, g_frames.generation) == 64);
    assert(!ensure_writer_fifo(&g_writer) && "T226: immediate reopen can join two frame generations");
    unsigned char *old = malloc(size);
    assert(old);
    assert(read(old_reader, old, size) == (ssize_t)capacity);
    assert(read(old_reader, old, size) == -1 && errno == EAGAIN &&
           "T226: premature EOF lets encoder exit race the reset announcement");
    assert(!ensure_writer_fifo(&g_writer) && "T226: draining the pipe does not authorize reuse");
    /* Allocate the replacement while the old inode still exists. */
    assert(mkfifo(fresh, 0600) == 0);
    assert(rename(fresh, path) == 0);
    int new_reader = open(path, O_RDONLY | O_NONBLOCK);
    assert(new_reader >= 0 && ensure_writer_fifo(&g_writer));
    memset(frame, 160, 64);
    assert(fifo_writer_write(&g_fifo, frame, 64, g_frames.generation) == 0);
    assert(read(new_reader, old, size) == 64);
    assert(memcmp(frame, old, 64) == 0);
    assert(read(old_reader, old, size) == 0 && "T226: old reader received replacement bytes");
    close(old_reader); close(new_reader); close(g_fifo.fd);
    g_fifo.fd = -1;
    free(frame); free(old); unlink(path); rmdir(root);
}

static void t226_mark(const char *root, const char *name) {
    char path[4096];
    snprintf(path, sizeof(path), "%s/%s", root, name);
    FILE *marker = fopen(path, "a");
    assert(marker);
    fputs("ready\n", marker);
    fclose(marker);
}

static void t226_requests(const char *root, int *live, int *stale) {
    char path[4096];
    snprintf(path, sizeof(path), "%s/request-live", root);
    if (!*live && access(path, F_OK) == 0) {
        *live = 1;
        /* Exercise the same recovery announcement after encoding is active. */
        retire_partial_fifo(&g_fifo);
        t226_mark(root, "live");
    }
    snprintf(path, sizeof(path), "%s/request-stale", root);
    if (!*stale && access(path, F_OK) == 0) {
        *stale = 1;
        printf("FIFO_RESET %ju %ju\n", (uintmax_t)g_fifo.retired_device,
               (uintmax_t)g_fifo.retired_inode);
        fflush(stdout);
        t226_mark(root, "stale");
    }
}

/* Real FIFO writer and stock encoder; no DRM, EVDI or input-device access. */
static int t226_command(int argc, char **argv, const char *root) {
    helper_options_t options = parse_helper_options(argc, argv);
    assert(options.fifo_path);
    apply_helper_options(&options);
    g_fifo.path = options.fifo_path;
    signal(SIGTERM, handle_signal);
    signal(SIGPIPE, SIG_IGN);
    alarm(20);
    t226_mark(root, "starts");
    printf("EVDI_CONNECTED card4294967295\nSTREAM_SIZE 1024 1024\n");
    fflush(stdout);
    while (g_running && !ensure_writer_fifo(&g_writer)) {}
    size_t size = 1024 * 1024 * 3 / 2;
    unsigned char *frame = malloc(size);
    assert(frame);
    memset(frame, 48, 1024 * 1024);
    memset(frame + 1024 * 1024, 128, size - 1024 * 1024);
    /* T459: a host allowing the requested 2 MiB can hold this entire frame.
       Constrain only this empty, isolated first pipe to force a partial write;
       replacement pipes still exercise the real saved 2/4 MiB requests. */
    int partial_capacity = fcntl(g_fifo.fd, F_SETPIPE_SZ, 4096);
    assert(partial_capacity > 0 && (size_t)partial_capacity < size);
    const char *capacity_path = g_fifo.capacity_path;
    g_fifo.capacity_path = NULL; /* Do not regrow it if this fixture is descheduled. */
    size_t remaining = fifo_writer_write(&g_fifo, frame, size, g_frames.generation);
    g_fifo.capacity_path = capacity_path;
    assert(remaining > 0 && remaining < size);
    /* Reopen before the old reader drains, the original corruption trigger. */
    ensure_writer_fifo(&g_writer);
    t226_mark(root, "partial");
    memset(frame, 160, 1024 * 1024);
    int live = 0, stale = 0;
    while (g_running) {
        t226_requests(root, &live, &stale);
        if (!ensure_writer_fifo(&g_writer)) continue;
        fifo_writer_write(&g_fifo, frame, size, g_frames.generation);
        usleep(50000);
    }
    free(frame);
    if (g_fifo.fd >= 0) close(g_fifo.fd);
    return 0;
}

static void t415_request(const char *path, const char *text) {
    FILE *file = fopen(path, "w");
    assert(file);
    assert(fputs(text, file) >= 0);
    assert(fclose(file) == 0);
}

static void test_t415_open(void) {
    char root[] = "/tmp/blent-t415-XXXXXX", fifo[256], request[256];
    assert(mkdtemp(root));
    snprintf(fifo, sizeof(fifo), "%s/frames", root);
    snprintf(request, sizeof(request), "%s/request", root);
    char *args[] = {"helper", "--pipe-size-file", request};
    helper_options_t options = parse_helper_options(3, args);
    apply_helper_options(&options);
    assert(mkfifo(fifo, 0600) == 0);
    int reader = open(fifo, O_RDONLY | O_NONBLOCK);
    assert(reader >= 0);
    g_fifo.path = fifo;
    const char *values[] = {"2\n", "4\n", "8\n", "1\n", "3\n", "0\n", "16\n", "8junk\n"};
    const int expected[] = {2, 4, 8, 1, 1, 1, 1, 1};
    for (unsigned i = 0; i < sizeof(expected)/sizeof(expected[0]); i++) {
        t415_request(request, values[i]);
        int previous_default_attempts = pipe_default_attempt;
        int before_capacity = fcntl(reader, F_GETPIPE_SZ);
        g_fifo.fd = fifo_writer_open(&g_fifo);
        assert(g_fifo.fd >= 0 && "T415: refusal must retain a usable pipe");
        if (before_capacity < 1048576)
            assert(pipe_default_attempt > previous_default_attempts && "T415: establish the old 1 MiB fallback before a larger request");
        assert(pipe_request_seen == expected[i] * 1048576 && "T415: respect persisted capacity on every open");
        assert(fcntl(g_fifo.fd, F_GETPIPE_SZ) > 0);
        fifo_writer_close(&g_fifo);
    }
    close(reader);
    unlink(request); unlink(fifo); rmdir(root);
}

/* Scale only resize syscall arguments so an unprivileged CI process can
 * exercise real Linux EBUSY/rounding below a 1 MiB system ceiling. Bytes and
 * open/write/read/resize behavior remain real; production requests stay MiB. */
static void test_t415_live(void) {
    char root[] = "/tmp/blent-t415-live-XXXXXX", path[256];
    assert(mkdtemp(root));
    snprintf(path, sizeof(path), "%s/request", root);
    int ends[2]; assert(pipe(ends) == 0);
    g_fifo.fd = ends[1]; g_fifo.capacity_path = path;
    pipe_divisor = 256;
    t415_request(path, "2\n");
    update_capacity(&g_fifo, ends[1], 1);
    assert(g_fifo.capacity_effective == 8192);
    unsigned char input[6000], output[6001]; memset(input, 0x42, sizeof(input));
    assert(write(ends[1], input, sizeof(input)) == sizeof(input));
    t415_request(path, "1\n");
    mock_monotonic_ms = g_fifo.capacity_checked_ms + 1000;
    assert(fifo_writer_write(&g_fifo, (unsigned char*)"!", 1, g_frames.generation) == 0);
    assert(g_fifo.capacity_error == EBUSY && g_fifo.capacity_effective == 8192);
    assert(read(ends[0], output, sizeof(output)) == sizeof(output));
    assert(memcmp(input, output, sizeof(input)) == 0 && output[6000] == '!');
    mock_monotonic_ms += 1000;
    assert(fifo_writer_write(&g_fifo, (unsigned char*)"x", 1, g_frames.generation) == 0);
    assert(g_fifo.capacity_error == 0 && g_fifo.capacity_effective == 4096);
    assert(read(ends[0], output, 1) == 1 && output[0] == 'x');
    t415_request(path, "8\n"); pipe_deny = 1; mock_monotonic_ms += 1000;
    assert(fifo_writer_write(&g_fifo, (unsigned char*)"y", 1, g_frames.generation) == 0);
    assert(g_fifo.capacity_error == EPERM && g_fifo.capacity_effective == 4096);
    assert(read(ends[0], output, 1) == 1 && output[0] == 'y');
    pipe_deny = 0; mock_monotonic_ms += 1000;
    assert(fifo_writer_write(&g_fifo, (unsigned char*)"z", 1, g_frames.generation) == 0);
    assert(g_fifo.capacity_error == 0 && g_fifo.capacity_effective == 32768);
    assert(read(ends[0], output, 1) == 1 && output[0] == 'z');
    fifo_writer_close(&g_fifo); close(ends[0]); unlink(path); rmdir(root);
}

static void test_t415_rounding(void) {
    char request[] = "/tmp/blent-t415-request-XXXXXX";
    int file = mkstemp(request); assert(file >= 0); close(file);
    t415_request(request, "2\n");
    int ends[2]; assert(pipe(ends) == 0);
    g_fifo.capacity_path = request;
    pipe_divisor = 300;
    update_capacity(&g_fifo, ends[1], 1);
    assert(pipe_request_seen == 2097152);
    assert(g_fifo.capacity_effective == fcntl(ends[1], F_GETPIPE_SZ));
    assert(g_fifo.capacity_effective >= 2097152 / 300);
    close(ends[0]); close(ends[1]); unlink(request);
}

#include "coverage_capture.c"
#include "damage_regions.c"
#include "idle_capture.c"
#include "idle_recheck.c"
#include "idle_record.c"
#include "idle_record_separators.c"
#include "idle_admission.c"
#include "shared_capture.c"
#include "cursor_overlay.c"
#include "frame_format.c"
#include "normalization_work.c"
#include "native_format.c"
#include "cursor_pacing.c"
#include "cursor_failure.c"
#include "async_pacing.c"
#include "snapshot_order.c"
#include "helper_simd.c"
#include "simd_dispatch.c"
#include "conversion_rejection.c"
#include "shared_damage.c"
#include "shared_pacing.c"
#include "capture_wait.c"
#include "cursor_events.c"
#include "fifo_demand.c"

#include "c_boundary_fuzz.c"
#include "shutdown_registration.c"
#include "failed_mode.c"
#include "helper_arguments.c"
#include "hot_add_exit.c"
#include "device_wait_deadline.c"
#include "library_version.c"
#include "helper_numeric_options.c"
#include "helper_idle_read.c"
#include "capture_pause.c"
#include "display_progress.c"
#include "capture_diagnostics.c"
#include "capture_watchdog.c"
#include "capture_fallback.c"
#include "capture_latency.c"
#include "capture_cadence.c"

static void canonical_format_fixture(const char *id) {
    if (!strncmp(id, "T752", 4) || !strcmp(id, "T779") || !strcmp(id, "T780")) g_capture.normalize_rgba = 1;
}
#ifndef BLENT_C_FUZZ_DRIVER
int main(int argc, char **argv)
{
    const char *fifo_fixture = getenv("BLENT_T226_ROOT");
    if (fifo_fixture) return t226_command(argc, argv, fifo_fixture);
    const char *root = getenv("BLENT_T330_DRM");
    if (root) return t330_command_lease(argc, argv, root);
    assert(argc == 2);
    canonical_format_fixture(argv[1]);
    static const struct { const char *id; void (*run)(void); } cases[] = {
        {"T2025", test_t2025_quiet_capture},
        {"T1607", test_t1607_empty_watchdog},
        {"T1688", test_t1688_regular_grabs},
        {"T1690", test_t1690_sample_window},
        {"T2316", test_t2316_long_writes},
        {"T1692", test_t1692_ranks},
        {"T1689-60", test_t1689_sixty},
        {"T1689-90", test_t1689_ninety},
        {"T1689-boundaries", test_t1689_boundaries},
        {"T1284", test_t1284_shutdown_registration},
        {"T1186-trace", test_t1186_trace},
        {"T1186-admission", test_t1186_admission},
        {"T1185-progress", test_t1185_progress},
        {"T1185-resume", test_t1185_resume_snapshot},
        {"T1021-wire", test_t1021_wire},
        {"T1021-control", test_t1021_control},
        {"T1021-pause", test_t1021_pause},
        {"T1021-modeset", test_t1021_paused_modeset},
        {"T1021-raw", test_t1021_raw},
        {"T1021-boundaries", test_t1021_boundaries},
        {"T1021-rights", test_t1021_rights},
        {"T1025", test_t1025_resume_pacing},
        {"T580", test_t580_no_reader},
        {"T580-reconnect", test_t580_reconnect},
        {"T580-tsan", test_t580_reconnect},
        {"T580-generation", test_t580_generation},
        {"T580-unavailable", test_t580_unavailable},
        {"T580-early", test_t580_early_reader},
        {"T580-transitions", test_t580_transitions},
        {"T418-ring", test_t418_ring},
        {"T570", test_t570_idle},
        {"T570-history", test_t570_histories},
        {"T418-capture", test_t418_capture},
        {"T418-startup", test_t418_startup},
        {"T2911-jitter", test_t2911_jitter},
        {"T2911-late", test_t2911_late},
        {"T2911-rate", test_t2911_rate},
        {"T2911-deadlines", test_t2911_deadlines},
        {"T2912", test_t2912_nanosecond_wait},
        {"T2918", test_t2918_cursor_events_once},
        {"T492", test_t492_idle},
        {"T1119-value", test_t1119_interval},
        {"T2520", test_t2520_deadline},
        {"T1119-wait", test_t1119_recheck},
        {"T1119-second", test_t1119_one_second_recheck},
        {"T1121", test_t1121_exact_record},
        {"T2921", test_t2921_separator_layouts},
        {"T1120-stale", test_t1120_stale_advice},
        {"T1120-current", test_t1120_current_advice},
        {"T1120-lifetime", test_t1120_reader_lifetime},
        {"T1120-boundaries", test_t1120_reader_boundaries},
        {"T1120-exhaustion", test_t1120_reader_exhaustion},
        {"T1120-unsafe", test_t1120_unsafe_writer_advice},
        {"T554", test_t554_regions},
        {"T2725", test_t2725_projection},
        {"T497-callbacks", test_t497_callbacks},
        {"T497-main", test_t497_main},
        {"T1915", test_t1915_writer_failure_retires_display},
        {"T1915-invalid", test_t1915_invalid_startup_stays_disconnected},
        {"T1936-alias", test_t1936_capture_channels_reject_aliases},
        {"T1936-distinct", test_t1936_distinct_capture_channels_retire},
        {"T1936-bad-control", test_t1936_failed_control_retires_raw_endpoint},
        {"T1947", test_t1947_reads_complete_extended_edid},
        {"T497-bounds", test_t497_bounds},
        {"T2518", test_t2518},
        {"T474", test_t474_capacity},
        {"T415-open", test_t415_open},
        {"T415-live", test_t415_live},
        {"T415-rounding", test_t415_rounding},
        {"T405-fifo", test_t405_writable_fifo},
        {"T405-capture", test_t405_capture_deadline},
        {"T405-writer", test_t405_idle_writer},
        {"T343", test_t343},
        {"T341", test_t341},
        {"T340-missing", test_t340_missing},
        {"T340-directory", test_t340_directory},
        {"T340-empty", test_t340_empty},
        {"T340-oversized", test_t340_oversized},
        {"T340-readable", test_t340_readable},
        {"T1960", test_t1960},
        {"T324", test_t324},
        {"T294", test_t294},
        {"T623", test_t623},
        {"T750-period", test_t750_period},
        {"T750-async", test_t750_async},
        {"T750-snapshot", test_t750_snapshot_order},
        {"T767", test_t767_boundaries},
        {"T760", test_t760_failed_mode},
        {"T762", test_t762_arguments},
        {"T1610-numeric", test_t1610_numeric_options},
        {"T1610-descriptors", test_t1610_descriptor_options},
        {"T1610-usage", test_t1610_usage},
        {"T2917-option", test_t2917_option},
        {"T2917-applied", test_t2917_applied},
        {"T2925-grammar", test_t2925_numeric_grammar},
        {"T2925-repeated", test_t2925_repeated_options},
        {"T751", test_t751},
        {"T752", test_t752},
        {"T780", test_t780_full_rect_capacity},
        {"T779", test_t779_normalization_work},
        {"T778", test_t778_simd_options},
        {"T2944", test_t2944_simd_dispatch},
        {"T2945", test_t2945_rejected_conversion},
        {"T783", test_t783_native_mode},
        {"T2519", test_t2519_cursor_batch},
        {"T2913", test_t2913_cursor_pacing},
        {"T2927", test_t2927_cursor_failure},
        {"T783-cursor", test_t783_native_cursor},
        {"T783-shared", test_t752_shared},
        {"T783-options", test_t783_format_options},
        {"T752-bounds", test_t752_bounds},
        {"T752-allocation", test_t752_allocation},
        {"T752-cursor", test_t752_cursor},
        {"T752-shared", test_t752_shared},
        {"T753", test_t753},
        {"T789", test_t789_owned_cursor},
        {"T753-bounds", test_t753_bounds},
        {"T753-shared", test_t753_shared},
        {"T2569", test_t2569_snapshot_cursor_history},
        {"T293", test_t293},
        {"T290", test_t290},
        {"T279", test_t279},
        {"T274", test_t274},
        {"T272", test_t272},
        {"T315-channel", test_t315_channel},
        {"T315-mode", test_t315_mode},
        {"T315-signal", test_t315_signal},
        {"T254", test_t254},
        {"T170", test_helper_options},
        {"T108", test_t108},
        {"T082", test_t082},
        {"T113", test_t113},
        {"T226", test_t226},
        {"T083", test_t083},
        {"T081", test_t081},
        {"T012", test_t012},
        {"T013", test_t013},
        {"T047", test_t047},
        {"T383-affinity", test_t383_affinity},
        {"T2451-writer", test_t2451_writer},
        {"T2451-conversion", test_t2451_conversion},
        {"T048", test_t048},
        {"T049", test_t049},
        {"T050", test_t050},
        {"T051", test_t051},
        {"T2749", test_t2749},
        {"T2941", test_t2941},
        {"T2942", test_t2942},
        {"T2926-equal", test_t2926_equal},
        {"T2926-older-minor", test_t2926_older_minor},
        {"T2926-older-major", test_t2926_older_major},
        {"T2926-newer-patch", test_t2926_newer_patch},
        {"T2926-newer-minor", test_t2926_newer_minor},
        {"T2926-newer-major", test_t2926_newer_major},
        {"T052", test_t052},
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++)
    {
        if (strcmp(argv[1], cases[i].id) == 0)
        {
            cases[i].run();
            return 0;
        }
    }
    assert(0 && "unknown regression case");
    return 0;
}
#endif
