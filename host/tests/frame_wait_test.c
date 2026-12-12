/* T2452: isolate terminal native errors in the same process boundary as the
 * capture helper. A second attempt after a failed wait catches a spin. */
#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <unistd.h>

enum fault
{
    NONE, ATTRIBUTE, CLOCK, CONDITION, DESTROY, UNTIMED, TIMED, RETIRE, NOW
};
static enum fault fault;
static int waits;

static int init_attributes(pthread_condattr_t *attr)
{
    if (fault == ATTRIBUTE)
        return ENOMEM;
    return pthread_condattr_init(attr);
}

static int set_clock(pthread_condattr_t *attr, clockid_t clock)
{
    assert(fault != ATTRIBUTE);
    assert(clock == CLOCK_MONOTONIC);
    if (fault == CLOCK)
        return EINVAL;
    return pthread_condattr_setclock(attr, clock);
}

static int initialize(pthread_cond_t *condition, const pthread_condattr_t *attr)
{
    assert(fault != CLOCK);
    if (fault == CONDITION)
        return ENOMEM;
    return pthread_cond_init(condition, attr);
}

static int destroy_attributes(pthread_condattr_t *attr)
{
    assert(pthread_condattr_destroy(attr) == 0);
    return fault == DESTROY ? EINVAL : 0;
}

static int read_clock(clockid_t clock, struct timespec *now)
{
    assert(clock_gettime(clock, now) == 0);
    return fault == NOW ? -1 : 0;
}

static int wait_without_deadline(pthread_cond_t *condition, pthread_mutex_t *mutex)
{
    (void)condition;
    (void)mutex;
    assert(++waits == 1);
    return EINVAL;
}

static int wait_until(pthread_cond_t *condition, pthread_mutex_t *mutex,
                      const struct timespec *deadline)
{
    (void)condition;
    (void)mutex;
    if (fault != NONE)
    {
        assert(++waits == 1);
        return EINVAL;
    }
    assert(deadline->tv_sec == 123 && deadline->tv_nsec == 456);
    assert(++waits <= 3);
    return waits == 3 ? ETIMEDOUT : 0;
}

#define pthread_condattr_init init_attributes
#define pthread_condattr_setclock set_clock
#define pthread_cond_init initialize
#define pthread_condattr_destroy destroy_attributes
#define clock_gettime read_clock
#define pthread_cond_wait wait_without_deadline
#define pthread_cond_timedwait wait_until
#include "../evdi/frame_exchange.c"

static void claim(frame_exchange_t *frames)
{
    frame_cursor_t cursor = {0};
    frame_lease_t lease = {0};
    const atomic_int running = 1;
    const struct timespec deadline = {123, 456};
    int result = frame_exchange_claim(frames, &cursor, &running,
                                      fault == UNTIMED ? NULL : &deadline, &lease);
    assert(result == 0 && waits == 3 && !frames->writer_busy);
}

static void exercise(enum fault selected)
{
    fault = selected;
    frame_exchange_t frames = FRAME_EXCHANGE_INITIALIZER;
    frame_exchange_init(&frames);
    if (fault == RETIRE || fault == NOW)
    {
        frames.writer_busy = 1;
        frame_exchange_retire(&frames);
    }
    else if (fault == NONE || fault == TIMED || fault == UNTIMED)
        claim(&frames);
    assert(fault == NONE && "T2452: helper continued after a native failure");
    frame_exchange_free(&frames);
    assert(pthread_cond_destroy(&frames.ready) == 0);
    assert(pthread_mutex_destroy(&frames.mutex) == 0);
}

int main(void)
{
    for (enum fault selected = NONE; selected <= NOW; selected++)
    {
        pid_t child = fork();
        assert(child >= 0);
        if (child == 0)
        {
            exercise(selected);
            exit(EXIT_SUCCESS);
        }
        int status;
        assert(waitpid(child, &status, 0) == child);
        assert(WIFEXITED(status));
        assert(WEXITSTATUS(status) == (selected == NONE ? EXIT_SUCCESS : EXIT_FAILURE));
    }
    return 0;
}
