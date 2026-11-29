#ifndef BLENT_EDID_EXTENT_H
#define BLENT_EDID_EXTENT_H

/* The base block's one-byte extension count admits 0 through 255 extras. */
enum { EDID_BLOCK_BYTES = 128, EDID_MAX_BYTES = 256 * EDID_BLOCK_BYTES };

#endif
