#ifndef BLENT_REPLAY_EXCHANGE_H
#define BLENT_REPLAY_EXCHANGE_H
#include "frame_exchange_private.h"
#include <assert.h>

/* One replay producer owns the original generation through publication. */
static inline void replay_publish(frame_exchange_t *frames)
{
    unsigned generation;
    assert(frame_exchange_begin(frames, &generation));
    frame_exchange_publish(frames, 0, generation);
}
#endif
