#ifndef BLENT_EDID_H
#define BLENT_EDID_H

#include <stdbool.h>
#include <stddef.h>
#include <string.h>

/* The base block's one-byte extension count admits 0 through 255 extras. */
enum { EDID_BLOCK_BYTES = 128, EDID_MAX_BYTES = 256 * EDID_BLOCK_BYTES };

/* Borrow exactly length bytes for this call. Validate transport structure,
 * without interpreting the monitor's timings or extension payloads. */
static inline bool edid_structurally_valid(const unsigned char *bytes, size_t length)
{
    static const unsigned char header[] = {0, 255, 255, 255, 255, 255, 255, 0};
    if (length < EDID_BLOCK_BYTES || length > EDID_MAX_BYTES || length % EDID_BLOCK_BYTES)
        return false;
    if (memcmp(bytes, header, sizeof(header)))
        return false;
    if ((bytes[126] + 1u) * EDID_BLOCK_BYTES != length)
        return false;
    for (size_t block = 0; block < length; block += EDID_BLOCK_BYTES)
    {
        unsigned char sum = 0;
        for (size_t i = 0; i < EDID_BLOCK_BYTES; i++)
            sum += bytes[block + i];
        if (sum)
            return false;
    }
    return true;
}

/* Return an owned, structurally valid allocation of at most EDID_MAX_BYTES.
 * The caller frees it. On failure return NULL and leave size untouched. */
unsigned char *read_edid_file(const char *edid_path, long *size);

#endif
