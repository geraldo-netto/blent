#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <signal.h>
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <sys/stat.h>
#include <stdatomic.h>
#include <limits.h>
/* Only the public client API. The headers are upstream libevdi 1.15's, kept
   in sync with the library: the previous copies predated the
   ddcci_data_handler member of evdi_event_context, so a struct one pointer
   too short was being handed to a library that reads that member. */
#include "evdi_lib.h"
#include "device.h"
#include "monotonic.h"
#include "edid.h"
#include "options.h"
#include "conversion_private.h"
#include "frame_exchange_private.h"
#include "fifo_writer.h"
#include "capture.h"
#include "writer.h"

static frame_exchange_t g_frames = FRAME_EXCHANGE_INITIALIZER;

/* Lock-free atomics are safe in the signal handler and publish shutdown to
   every thread. volatile alone supplies neither ordering nor race safety. */
_Static_assert(ATOMIC_INT_LOCK_FREE == 2, "signal shutdown requires lock-free int atomics");
/* Cleared by the signal handler, by the event-loop thread on a fatal capture
   error and at shutdown, and by the writer thread when it cannot identify a
   damaged FIFO. */
static atomic_int g_running = 1;

static conv_pool_t g_conversion = CONV_POOL_INITIALIZER;
static capture_context_t g_capture = CAPTURE_INITIALIZER(&g_frames, &g_conversion, &g_running);
static capture_control_t g_control = {.fd = -1};
static raw_ring_t g_raw_ring = RAW_RING_INITIALIZER;

static fifo_writer_t g_fifo = FIFO_WRITER_INITIALIZER(&g_running, &g_frames.generation);

static writer_context_t g_writer = { .frames = &g_frames, .fifo = &g_fifo, .running = &g_running, .fps = 60 };

static void handle_signal(int sig)
{
    (void)sig;
    g_running = 0;
}

static sigset_t g_original_mask;
static sigset_t g_wait_mask;

/* T2976: a stop signal handled between the capture loop's flag check and its
 * wait would interrupt nothing. Keep both signals blocked except inside that
 * wait. Call this before any thread starts: threads inherit the mask, and one
 * that left a signal open would take it from the waiting loop. */
static void block_stop_signals(void)
{
    sigset_t stop;
    sigemptyset(&stop);
    sigaddset(&stop, SIGINT);
    sigaddset(&stop, SIGTERM);
    pthread_sigmask(SIG_BLOCK, &stop, &g_original_mask);
    g_wait_mask = g_original_mask;
    sigdelset(&g_wait_mask, SIGINT);
    sigdelset(&g_wait_mask, SIGTERM);
    g_capture.wait_mask = &g_wait_mask;
}

static void restore_stop_signals(void)
{
    if (!g_capture.wait_mask)
        return;
    g_capture.wait_mask = NULL;
    pthread_sigmask(SIG_SETMASK, &g_original_mask, NULL);
}

/* Large CPU IDs require a dynamically sized mask even when only one CPU is
 * allowed. A fixed cpu_set_t can fail with EINVAL on large kernel masks. */
static long available_cpus(void)
{
    for (int cpus = CPU_SETSIZE; cpus <= INT_MAX / 2; cpus *= 2)
    {
        size_t size = CPU_ALLOC_SIZE(cpus);
        cpu_set_t *allowed = CPU_ALLOC(cpus);
        if (!allowed) return 1;
        int status = sched_getaffinity(0, size, allowed);
        int error = errno;
        long count = status == 0 ? CPU_COUNT_S(size, allowed) : 0;
        CPU_FREE(allowed);
        if (status == 0) return count;
        if (error != EINVAL) return sysconf(_SC_NPROCESSORS_ONLN);
    }
    return 1;
}

static void conv_pool_init(int conversion_threads)
{
    int requested = conversion_threads;
    if (!requested)
    {
        long cpus = available_cpus();
        if (cpus > MAX_CONV_THREADS + 2) cpus = MAX_CONV_THREADS + 2;
        requested = cpus > 2 ? (int)(cpus - 2) : 1;
        g_conversion.auto_limit = requested;
        fprintf(stderr, "[evdi-helper] Conversion capacity: policy=auto ceiling=%d (including caller)\n", requested);
        return;
    }
    conv_pool_start(&g_conversion, requested);
    fprintf(stderr, "[evdi-helper] Conversion capacity: policy=manual requested=%d effective=%d (including caller)\n",
            requested, g_conversion.count);
}

static void initialize_helper_runtime(void)
{
    frame_exchange_init(&g_frames);

    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = handle_signal;
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGTERM, &sa, NULL);
    signal(SIGPIPE, SIG_IGN);

}

/* T2926: source builds link whichever libevdi the system provides. Report a
 * library other than the vendored header's version; never refuse to start. */
static void report_library_version(void)
{
    struct evdi_lib_version loaded = {0};
    evdi_get_lib_version(&loaded);
    if (loaded.version_major == LIBEVDI_VERSION_MAJOR && loaded.version_minor == LIBEVDI_VERSION_MINOR &&
        loaded.version_patchlevel == LIBEVDI_VERSION_PATCH)
        return;
    fprintf(stderr, "[evdi-helper] Loaded libevdi %d.%d.%d differs from the %d.%d.%d this helper was built for; "
                    "continuing\n",
            loaded.version_major, loaded.version_minor, loaded.version_patchlevel,
            LIBEVDI_VERSION_MAJOR, LIBEVDI_VERSION_MINOR, LIBEVDI_VERSION_PATCH);
}

static int start_capture_writer(const char *fifo_path, int conversion_threads, pthread_t *writer)
{
    if (g_capture.raw_ring)
    {
        conv_pool_init(conversion_threads);
        return 1;
    }
    if (fifo_path)
    {
        if (!frame_exchange_enable_demand(&g_frames))
            fprintf(stderr, "[evdi-helper] FIFO demand wakeup unavailable; retaining continuous conversion\n");
        g_fifo.wake_fd = frame_exchange_writer_wake_fd(&g_frames);
        if (g_fifo.wake_fd < 0)
        {
            fprintf(stderr, "[evdi-helper] Writer wake descriptor unavailable; FIFO writer not started\n");
            return 0;
        }
        g_fifo.path = fifo_path;
        g_writer.fps = g_capture.fps;
        conv_pool_init(conversion_threads);   /* spawn NV12 conversion workers before first grab */
        fprintf(stderr, "[evdi-helper] Capture FIFO: %s (opened on demand)\n", fifo_path);
        if (pthread_create(writer, NULL, writer_run, &g_writer) != 0)
        {
            fprintf(stderr, "[evdi-helper] Failed to start writer thread\n");
            return 0;
        }
    }

    return 1;
}

static void shutdown_capture(evdi_handle handle, pthread_t writer)
{
    g_running = 0;
    /* Wake the writer out of its condition or FIFO wait so shutdown is
       immediate rather than up to one frame period or stall deadline late. */
    frame_exchange_wake(&g_frames);
    /* A failed join leaves writer borrows unresolved. Skip cleanup and exit
     * handlers, leaving the host to observe actual process retirement. */
    if (writer && pthread_join(writer, NULL) != 0)
        _Exit(EXIT_FAILURE);
    conv_pool_destroy(&g_conversion);
    fifo_writer_close(&g_fifo);
    if (g_capture.raw_ring)
        raw_ring_close(g_capture.raw_ring);
    if (g_capture.control)
    {
        close(g_capture.control->fd);
        g_capture.control = NULL;
    }
    cursor_overlay_destroy(&g_capture.cursor);
    if (g_capture.buffer_registered)
    {
        evdi_unregister_buffer(handle, 0);
        g_capture.buffer_registered = 0;
    }
    free(g_capture.native_framebuffer);
    free(g_capture.framebuffer);
    frame_exchange_free(&g_frames);

    fprintf(stderr, "[evdi-helper] Disconnecting...\n");
    evdi_disconnect(handle);
    evdi_close(handle);
    g_capture.handle = EVDI_INVALID_HANDLE;

    fprintf(stderr, "[evdi-helper] Done.\n");
}

static int run_capture(evdi_handle handle, pthread_t writer)
{
    int status = capture_run(&g_capture, handle);
    shutdown_capture(handle, writer);
    restore_stop_signals();
    /* Joined above: a writer that stopped capture fails the exit status (T2920). */
    return status || g_fifo.failed;
}

static int configure_raw_socket(int fd)
{
    if (!fd)
        return 1;
    if (!raw_ring_init(&g_raw_ring, fd))
        return 0;
    g_capture.raw_ring = &g_raw_ring;
    return 1;
}

static int configure_capture_control(int fd)
{
    if (!fd)
        return 1;
    if (!capture_control_init(&g_control, fd))
        return 0;
    g_capture.control = &g_control;
    return 1;
}

/* Each protocol owns one endpoint. dup() aliases the same socket even if
 * the integer descriptors differ. Check before either consumer adopts it. */
static int capture_channels_distinct(const helper_options_t *options)
{
    if (!options->socket_fd || !options->activity_fd)
        return 1;

    struct stat raw_info, activity_info;
    return fstat(options->socket_fd, &raw_info) == 0 &&
           fstat(options->activity_fd, &activity_info) == 0 &&
           (raw_info.st_dev != activity_info.st_dev ||
            raw_info.st_ino != activity_info.st_ino);
}

static int configure_capture_channels(const helper_options_t *options)
{
    if (!capture_channels_distinct(options))
    {
        fprintf(stderr, "[evdi-helper] Capture sockets must be distinct and accessible\n");
        return 0;
    }
    if (!configure_raw_socket(options->socket_fd))
    {
        fprintf(stderr, "[evdi-helper] Invalid shared capture socket\n");
        return 0;
    }
    if (!configure_capture_control(options->activity_fd))
    {
        if (g_capture.raw_ring)
        {
            raw_ring_close(g_capture.raw_ring);
            g_capture.raw_ring = NULL;
        }
        fprintf(stderr, "[evdi-helper] Invalid capture activity socket\n");
        return 0;
    }
    return 1;
}

static void apply_helper_options(const helper_options_t *options)
{
    g_capture.fps = options->fps;
    g_capture.scale = options->scale;
    g_capture.cadence.idle_max_ms = options->idle_read_max_ms;
    g_capture.normalize_rgba = options->normalize_rgba;
    g_conversion.simd = options->simd;
    g_fifo.capacity_path = options->pipe_size_path;
    g_writer.idle_control = options->idle_control_path;
}

int main(int argc, char *argv[])
{
    helper_options_t options = parse_helper_options(argc, argv);
    if (!parse_helper_environment(&options, getenv("BLENT_CAPTURE_FORMAT"),
                                  getenv("BLENT_CONVERSION_SIMD")))
        return 2;
    if (options.invalid)
    {
        fprintf(stderr, "[evdi-helper] Invalid or incomplete command-line option\n");
        return 2;
    }
    const char *edid_path = options.edid_path;
    const char *fifo_path = options.fifo_path;

    if (!edid_path)
    {
        print_helper_usage(argv[0]);
        return 1;
    }

    apply_helper_options(&options);
    initialize_helper_runtime();
    report_library_version();
    if (!configure_capture_channels(&options))
        return 1;

    /* File errors must fail before opening DRM cards or creating devices. */
    long edid_size;
    unsigned char *edid = read_edid_file(edid_path, &edid_size);
    if (!edid)
        return 1;

    int dev_idx = -1;
    evdi_handle handle = acquire_capture_device_in("/sys/devices/platform", options.pinned_card,
                                                   options.preferred_card, &g_running, &dev_idx);
    if (handle == EVDI_INVALID_HANDLE)
    {
        free(edid);
        return 1;
    }
    g_capture.device_index = dev_idx;
    g_capture.handle = handle;

    fprintf(stderr, "[evdi-helper] Connecting with EDID (%ld bytes)...\n", edid_size);
    /* Once, before the connect, so no cursor update after it finds events
     * disabled. The EVDI module keeps the setting until the disconnect. */
    evdi_enable_cursor_events(handle, true);
    long long connecting = monotonic_us();
    evdi_connect(handle, edid, (unsigned int)edid_size, 0);
    fprintf(stderr, "[evdi-helper] startup card%d connect_us=%lld\n", dev_idx, monotonic_us() - connecting);
    free(edid);

    /* Device acquisition above relies on the handler running during its waits. */
    block_stop_signals();
    pthread_t writer = 0;
    if (!start_capture_writer(fifo_path, options.conversion_threads, &writer))
    {
        shutdown_capture(handle, 0);
        restore_stop_signals();
        return 1;
    }

    printf("EVDI_CONNECTED card%d\n", dev_idx);
    fflush(stdout);

    fprintf(stderr, "[evdi-helper] Connected. Capture at %d fps. Entering event loop.\n",
            g_capture.fps);
    return run_capture(handle, writer);
}
