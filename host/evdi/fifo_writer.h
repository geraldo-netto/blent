#ifndef BLENT_FIFO_WRITER_H
#define BLENT_FIFO_WRITER_H
#include <stddef.h>
#include <stdatomic.h>
#include <sys/types.h>
#include <sys/stat.h>

/* One writer owns descriptors and quarantine identity. The capture owner
 * publishes generation and running; their addresses outlive this context.
 * wake_fd is borrowed from the frame exchange, which signals it whenever
 * generation or running may have changed and closes it after the writer join.
 * The helper refuses to start a writer without one; -1 only suits callers
 * that never change either value during a write, because a write blocked on a
 * full pipe observes a change only through this descriptor, a signal or its
 * one-second stall deadline (T2939). */
typedef struct {
    const char *path;
    const char *capacity_path;
    long long capacity_checked_ms;
    int capacity_requested, capacity_effective, capacity_error;
    int fd, retired_fd, retired, wake_fd;
    int failed; /* The writer stopped capture; the owner reads it after the join. */
    dev_t retired_device;
    ino_t retired_inode;
    atomic_int *running;
    const atomic_uint *generation;
} fifo_writer_t;
#define FIFO_WRITER_INITIALIZER(stop, epoch) \
    { .fd = -1, .retired_fd = -1, .wake_fd = -1, .running = (stop), .generation = (epoch) }

/* Returns an opened nonblocking descriptor; the caller assigns it to fd. */
int fifo_writer_open(fifo_writer_t *fifo);
/* Returns bytes left. A partial frame quarantines its inode until replaced. */
size_t fifo_writer_write(fifo_writer_t *fifo, const unsigned char *data,
                         size_t size, unsigned generation);
/* Writer only, between frames. Nonzero when the open pipe has lost its last
 * reader; a zero-timeout probe that never blocks (T2975). */
int fifo_writer_reader_gone(const fifo_writer_t *fifo);
/* Writer only, between frames: close a pipe whose reader is retired. No frame
 * was cut short, so the inode is not quarantined and an existing quarantine
 * stays in place. The caller reports the lost reader to the frame exchange. */
void fifo_writer_release(fifo_writer_t *fifo);
/* After writer join; closes both active and quarantined descriptors and
 * drops the borrowed wake descriptor. */
void fifo_writer_close(fifo_writer_t *fifo);
#endif
