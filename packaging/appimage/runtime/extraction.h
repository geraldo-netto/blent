/* Blent-owned extraction lifecycle adapter for type2-runtime 20251108. */
#ifndef BLENT_EXTRACTION_H
#define BLENT_EXTRACTION_H

#include <signal.h>
#include <stdbool.h>
#include <sys/types.h>

enum blent_extraction_phase
{
    BLENT_EXTRACTION_EMPTY,
    BLENT_EXTRACTION_READY,
    BLENT_EXTRACTION_CHILD,
    BLENT_EXTRACTION_RUNNING,
    BLENT_EXTRACTION_SETTLED,
    BLENT_EXTRACTION_CLOSED
};

/* One process-entry owner. Initialize to zero; never copy after admission:
 * begin registers its address for blent_extraction_stopped until release.
 * The child receives only its fork copy and retires its descriptor before exec.
 * watched signals stay blocked in the parent through exact reap and cleanup.
 * stops holds the watched TERM/INT/HUP whose inherited action is not SIG_IGN;
 * stop is the first of them consumed before the spawn, which it then forbids. */
struct blent_extraction
{
    char *path;
    int directory;
    pid_t child;
    enum blent_extraction_phase phase;
    sigset_t watched;
    sigset_t stops;
    int stop;
    sigset_t previous_mask;
    struct sigaction previous_child;
};

int blent_extraction_begin(struct blent_extraction *owner, const char *temporary);
/* T2973: true once a stop reached the admitted owner before its spawn. Polls
 * without waiting; false when no owner is admitted or its child was spawned. */
bool blent_extraction_stopped(void);
/* Fails with ECANCELED and creates no child once a stop was consumed. */
pid_t blent_extraction_spawn(struct blent_extraction *owner);
int blent_extraction_child(struct blent_extraction *owner);
int blent_extraction_wait(struct blent_extraction *owner);
int blent_extraction_finish(struct blent_extraction *owner, int status);

#endif
