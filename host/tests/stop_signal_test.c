/* T2976: a stop signal handled between the capture loop's running-flag check
 * and its wait must end that wait at once, not when its timeout expires.
 * Mocked EVDI only; the signals, their masks and ppoll(2) are real. */
#define _GNU_SOURCE
#define BLENT_C_FUZZ_DRIVER
#include "evdi_helper_test.c"

enum { STOP_SIDE = 64, STOP_ARMED_MS = 1000, STOP_LIMIT_MS = 300 };

static int stop_signal;
static int stop_dispatches;
static int stop_handled_early;
static sigset_t stop_initial;

static void stop_check_mask(void)
{
    sigset_t current;
    assert(pthread_sigmask(SIG_SETMASK, NULL, &current) == 0);
    for (int sig = 1; sig < NSIG; sig++)
        assert(sigismember(&current, sig) == sigismember(&stop_initial, sig) &&
               "T2976: a capture run must leave the signal mask as it found it");
}

/* SIGUSR1 makes the initial mask distinguishable from an empty one. */
static void stop_prepare(int inherited)
{
    g_frames = (frame_exchange_t)FRAME_EXCHANGE_INITIALIZER;
    g_conversion = (conv_pool_t)CONV_POOL_INITIALIZER;
    g_capture = (capture_context_t)CAPTURE_INITIALIZER(&g_frames, &g_conversion, &g_running);
    g_fifo = (fifo_writer_t)FIFO_WRITER_INITIALIZER(&g_running, &g_frames.generation);
    g_running = 1;
    stop_signal = SIGTERM;
    stop_dispatches = stop_handled_early = 0;
    mock_grab_calls = mock_ppoll_calls = 0;
    mock_ppoll_ns = -1;
    sigemptyset(&stop_initial);
    sigaddset(&stop_initial, SIGUSR1);
    if (inherited)
        sigaddset(&stop_initial, inherited);
    assert(pthread_sigmask(SIG_SETMASK, &stop_initial, NULL) == 0);
    initialize_helper_runtime();
    on_mode_changed((struct evdi_mode){STOP_SIDE, STOP_SIDE, 60, 32, 0x34325258}, &g_capture);
}

/* The next read is one maximum idle interval away, as on a static screen. */
static void stop_arm_wait(void)
{
    struct timespec now;
    assert(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
    g_capture.cadence.next_request_ns =
        (long long)now.tv_sec * 1000000000 + now.tv_nsec + STOP_ARMED_MS * 1000000LL;
}

/* Process-directed, as the host sends it: any thread may take it. */
static void stop_send(void)
{
    assert(kill(getpid(), stop_signal) == 0);
}

static void stop_race(void)
{
    assert(g_running && "T2976 fixture: the loop must already have passed its flag check");
    stop_arm_wait();
    stop_send();
}

/* capture_run reads the clock once before its loop, then right after each flag
 * check. The caller proves the placement: the loop must have reached ppoll. */
static void stop_hook(void (*hook)(void))
{
    t2976_clock_skip = 1;
    t2976_clock_hook = hook;
}

/* Runs to completion and returns the elapsed milliseconds. */
static long long stop_run(int fd, pthread_t writer)
{
    evdi_handle handle = malloc(sizeof(*handle));
    assert(handle);
    handle->fd = fd;
    g_capture.handle = handle;
    alarm(10);
    long long start = now_ms();
    int status = run_capture(handle, writer);
    long long elapsed = now_ms() - start;
    alarm(0);
    pthread_cond_destroy(&g_frames.ready);
    assert(!t2976_clock_hook && "T2976 fixture: the hook never ran");
    assert(status == 0 && "T2976: a stop signal is a successful shutdown");
    stop_check_mask();
    return elapsed;
}

/* A channel that never becomes ready; run_capture closes the read end. */
static long long stop_run_quiet(pthread_t writer)
{
    int channel[2];
    assert(pipe(channel) == 0);
    long long elapsed = stop_run(channel[0], writer);
    close(channel[1]);
    return elapsed;
}

static void stop_check_wait(const char *name, long long elapsed)
{
    fprintf(stderr, "T2976 %s signal=%d armed_ms=%.1f elapsed_ms=%lld waits=%d\n", name, stop_signal,
            mock_ppoll_ns / 1e6, elapsed, mock_ppoll_calls);
    assert(mock_ppoll_calls == 1 && "T2976: the signal must arrive after the flag check, before the wait");
    assert(mock_ppoll_ns > (STOP_ARMED_MS - 100) * 1000000LL && mock_ppoll_ns <= STOP_ARMED_MS * 1000000LL);
    assert(elapsed < STOP_LIMIT_MS && "T2976: a stop signal must not wait for the poll timeout");
}

static void stop_case_race(void)
{
    static const int signals[] = {SIGTERM, SIGINT};
    for (size_t index = 0; index < sizeof(signals) / sizeof(signals[0]); index++)
    {
        stop_prepare(0);
        stop_signal = signals[index];
        block_stop_signals();
        stop_hook(stop_race);
        stop_check_wait("race", stop_run_quiet(0));
    }
}

/* A parent may leave the signal blocked; the wait must still accept it. */
static void stop_case_inherited(void)
{
    stop_prepare(SIGTERM);
    block_stop_signals();
    stop_hook(stop_race);
    stop_check_wait("inherited", stop_run_quiet(0));
}

/* Sent before the loop starts: held until the first wait, then honoured. */
static void stop_case_pending(void)
{
    stop_prepare(0);
    block_stop_signals();
    stop_send();
    assert(g_running && "T2976: a blocked signal must stay pending outside the wait");
    stop_hook(stop_arm_wait);
    stop_check_wait("pending", stop_run_quiet(0));
}

/* Returns how many threads were checked. */
static int stop_check_threads(void)
{
    DIR *tasks = opendir("/proc/self/task");
    assert(tasks);
    const unsigned long long stops = 1ULL << (SIGINT - 1) | 1ULL << (SIGTERM - 1);
    int count = 0;
    for (struct dirent *task; (task = readdir(tasks));)
    {
        if (task->d_name[0] == '.')
            continue;
        char path[320], line[256];
        snprintf(path, sizeof(path), "/proc/self/task/%s/status", task->d_name);
        FILE *status = fopen(path, "r");
        assert(status);
        unsigned long long blocked = 0;
        while (fgets(line, sizeof(line), status))
            sscanf(line, "SigBlk: %llx", &blocked);
        fclose(status);
        assert((blocked & stops) == stops && "T2976: every thread must leave stop signals to the loop");
        count++;
    }
    closedir(tasks);
    return count;
}

/* The writer and a conversion worker run: neither may take the signal. */
static void stop_case_threads(void)
{
    char directory[] = "/tmp/blent-t2976-XXXXXX", path[64];
    assert(mkdtemp(directory));
    snprintf(path, sizeof(path), "%s/frames", directory);
    assert(mkfifo(path, 0600) == 0);
    stop_prepare(0);
    pthread_t writer = 0;
    block_stop_signals();
    assert(start_capture_writer(path, 2, &writer));
    assert(stop_check_threads() == 3);
    stop_hook(stop_race);
    stop_check_wait("threads", stop_run_quiet(writer));
    assert(unlink(path) == 0 && rmdir(directory) == 0);
}

/* ppoll leaves a signal pending while a descriptor is ready. */
static void stop_dispatch(struct evdi_event_context *events)
{
    (void)events;
    if (++stop_dispatches == 100)
        g_running = 0;
}

static void stop_case_ready(void)
{
    stop_prepare(0);
    block_stop_signals();
    dispatch_fixture = stop_dispatch;
    stop_hook(stop_race);
    stop_run(open("/dev/zero", O_RDONLY), 0);
    dispatch_fixture = NULL;
    assert(stop_dispatches == 1 && "T2976: ready events must not hold a stop signal pending");
}

/* Every main() step up to the loop: the mask is in place when it runs. */
static void stop_dispatch_main(struct evdi_event_context *events)
{
    if (!stop_dispatches)
    {
        stop_check_threads();
        stop_send();
        stop_handled_early = !g_running;
    }
    stop_dispatch(events);
}

static void stop_case_main(void)
{
    char root[] = "/tmp/blent-t2976-XXXXXX", edid[4096];
    assert(mkdtemp(root));
    snprintf(mock_card_root, sizeof(mock_card_root), "%s", root);
    make_test_card(root, 17);
    snprintf(edid, sizeof(edid), "%s/edid", root);
    FILE *file = fopen(edid, "wb");
    assert(file && fwrite(fixture_edid, 1, sizeof(fixture_edid), file) == sizeof(fixture_edid));
    assert(fclose(file) == 0);
    stop_prepare(0);
    frame_exchange_free(&g_frames);
    free(g_capture.framebuffer);
    g_capture = (capture_context_t)CAPTURE_INITIALIZER(&g_frames, &g_conversion, &g_running);
    dispatch_fixture = stop_dispatch_main;
    t497_capture_events = 1; /* lets the mocked connect succeed */
    char *args[] = {"helper", "--edid", edid};
    alarm(10);
    assert(evdi_helper_main(3, args) == 0);
    alarm(0);
    dispatch_fixture = NULL;
    t497_capture_events = 0;
    assert(!stop_handled_early && "T2976: main must block the stop signals before its loop");
    assert(stop_dispatches == 2 && "T2976: the wait after the signal must deliver it");
    stop_check_mask();
    t2918_remove_card(root, edid);
}

static void *stop_send_later(void *target)
{
    usleep(50000);
    assert(pthread_kill(*(pthread_t *)target, SIGTERM) == 0);
    return NULL;
}

/* Without a wait mask the loop still ends on a signal that interrupts it. */
static void stop_case_unmasked(void)
{
    stop_prepare(0);
    pthread_t self = pthread_self(), sender;
    stop_hook(stop_arm_wait);
    assert(pthread_create(&sender, NULL, stop_send_later, &self) == 0);
    stop_check_wait("unmasked", stop_run_quiet(0));
    assert(pthread_join(sender, NULL) == 0);
}

int main(int argc, char **argv)
{
    static const struct
    {
        const char *id;
        void (*run)(void);
    } cases[] = {
        {"race", stop_case_race},
        {"inherited", stop_case_inherited},
        {"pending", stop_case_pending},
        {"threads", stop_case_threads},
        {"ready", stop_case_ready},
        {"main", stop_case_main},
        {"unmasked", stop_case_unmasked},
    };
    for (size_t index = 0; index < sizeof(cases) / sizeof(cases[0]); index++)
    {
        if (argc == 2 && strcmp(argv[1], cases[index].id) != 0)
            continue;
        cases[index].run();
        fprintf(stderr, "T2976 %s ok\n", cases[index].id);
    }
    return 0;
}
