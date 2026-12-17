#ifndef BLENT_BENCHMARK_AOA_PROBE_H
#define BLENT_BENCHMARK_AOA_PROBE_H
#include "accessory.h"
static const accessory_identity probe_identity = {
    "Blent USB Probe", "T846 synthetic USB integrity test", "blent-probe-1"
};
void probe_read(accessory_usb *usb, unsigned char *data, int length);
enum { PROBE_PAYLOAD = 65536 };
enum probe_storage { PROBE_HEAP, PROBE_DMA };
struct probe_buffers
{
    enum probe_storage storage;
    libusb_device_handle *owner;
    unsigned char *send, *receive;
};

enum probe_storage probe_mode(const char *name);
void probe_allocate(struct probe_buffers *buffers, libusb_device_handle *owner, enum probe_storage mode);
int probe_release(struct probe_buffers *buffers);
#endif
