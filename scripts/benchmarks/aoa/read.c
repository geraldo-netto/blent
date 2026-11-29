#include "probe.h"

void probe_read(accessory_usb *usb, unsigned char *data, int length)
{
    uint64_t deadline = accessory_clock() + UINT64_C(5000000000);
    int offset = 0, empty = 0;
    do
    {
        int count = accessory_bulk_chunk(usb, usb->input, data + offset, length - offset, deadline);
        if (count == 0)
            accessory_require(++empty <= 8, "bulk transfer made no progress");
        else
            empty = 0;
        offset += count;
    } while (offset < length);
}
