#ifndef BLENT_FRAME_EXCHANGE_PRIVATE_H
#define BLENT_FRAME_EXCHANGE_PRIVATE_H
#include "frame_exchange.h"
#include <pthread.h>

/* A row is valid only while its dirty bit is set. Pixels, history and
 * the frame timestamp stay together as roles rotate. */
typedef struct
{
    unsigned char *data;
    unsigned char *dirty;
    pixel_row_t *spans;
    long long grabbed_us;
} frame_slot_t;

/* The capture owner alone converts fill. The writer may borrow write until release. */
struct frame_exchange {
    pthread_mutex_t mutex;
    pthread_cond_t ready;
    frame_slot_t fill, latest, write;
    int width, height, size, chroma_rows, dirty_bytes;
    int buffers_ready, latest_valid;
    int demand_fd, reader_connected, refresh_needed;
    int wake_fd; /* Writer wake; readable after an invalidation or exchange wake. */
    /* Pause state (T2975). suspended lasts until capture is ready again;
     * reader_release lasts until the writer has given up its reader. */
    int suspended, reader_release;
    atomic_int writer_busy;
    atomic_uint generation;
    long long latency[LAT_SAMPLES];
    size_t latency_count, latency_omitted;
};
#define FRAME_EXCHANGE_INITIALIZER \
    { .mutex = PTHREAD_MUTEX_INITIALIZER, .demand_fd = -1, .wake_fd = -1 }

struct frame_damage { frame_exchange_t *frames; };

/* Call damage routines with mutex held once a writer exists. */
void frame_exchange_mark_all(frame_exchange_t *frames);
/* Source rectangle; normalizes reversed endpoints, clips bounds and includes
 * complete scaled chroma blocks. Empty/off-frame rectangles do no work. */
void frame_exchange_damage_rect(frame_exchange_t *frames, int x0, int y0, int x1, int y1, int scale);
#endif
