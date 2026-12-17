/* Dedicated payload allocations for the two directions of one echo worker.
 * Allocation is only attempted after exact target selection and interface claim. */
#include "probe.h"
#include <libusb.h>
#include <stdlib.h>
#include <string.h>

enum probe_storage probe_mode(const char *name)
{
    if (!strcmp(name, "dma"))
        return PROBE_DMA;
    accessory_require(!strcmp(name, "heap"), "expected heap or dma storage");
    return PROBE_HEAP;
}

static unsigned char *allocate(const struct probe_buffers *buffers)
{
    if (buffers->storage == PROBE_DMA)
        return libusb_dev_mem_alloc(buffers->owner, PROBE_PAYLOAD);
    return aligned_alloc(64, PROBE_PAYLOAD);
}

void probe_allocate(struct probe_buffers *buffers, libusb_device_handle *owner, enum probe_storage mode)
{
    accessory_require(owner && !buffers->owner, "invalid probe memory owner");
    buffers->owner = owner;
    buffers->storage = mode;
    buffers->send = allocate(buffers);
    accessory_require(buffers->send != NULL, "probe send memory unavailable");
    buffers->receive = allocate(buffers);
    accessory_require(buffers->receive != NULL, "probe receive memory unavailable");
}

static int release(const struct probe_buffers *buffers, unsigned char **bytes)
{
    if (!*bytes)
        return 1;
    if (buffers->storage == PROBE_DMA)
    {
        if (libusb_dev_mem_free(buffers->owner, *bytes, PROBE_PAYLOAD) != 0)
            return 0;
    }
    else
        free(*bytes);
    *bytes = NULL;
    return 1;
}

int probe_release(struct probe_buffers *buffers)
{
    int sent = release(buffers, &buffers->send);
    int received = release(buffers, &buffers->receive);
    if (!sent || !received)
        return 0;
    buffers->owner = NULL;
    return 1;
}
