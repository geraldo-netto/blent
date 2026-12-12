#ifndef BLENT_EVDI_MONOTONIC_H
#define BLENT_EVDI_MONOTONIC_H

#include <time.h>

static inline struct timespec monotonic_now(void)
{
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return now;
}

static inline long long monotonic_ns(void)
{
    struct timespec now = monotonic_now();
    return (long long)now.tv_sec * 1000000000 + now.tv_nsec;
}

static inline long long monotonic_us(void)
{
    struct timespec now = monotonic_now();
    return (long long)now.tv_sec * 1000000 + now.tv_nsec / 1000;
}

static inline long long monotonic_ms(void)
{
    struct timespec now = monotonic_now();
    return (long long)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

#endif
