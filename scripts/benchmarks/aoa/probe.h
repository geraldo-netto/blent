#ifndef BLENT_BENCHMARK_AOA_PROBE_H
#define BLENT_BENCHMARK_AOA_PROBE_H
#include "accessory.h"
static const accessory_identity probe_identity = {
    "Blent USB Probe", "T846 synthetic USB integrity test", "blent-probe-1"
};
void probe_read(accessory_usb *usb, unsigned char *data, int length);
#endif
