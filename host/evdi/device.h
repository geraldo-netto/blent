#ifndef BLENT_EVDI_DEVICE_H
#define BLENT_EVDI_DEVICE_H

#include <stdatomic.h>

#include "evdi_lib.h"

/* Borrow root and running until return. A valid result transfers one exclusive
 * DRM handle and its inode lease to the caller, which must close the handle.
 * A nonnegative pin is strict. A nonnegative preference is best effort. */
evdi_handle acquire_capture_device_in(const char *root, int pinned, int preferred,
                                     const atomic_int *running, int *index);

#endif
