"""T2539, T2511 Linux transfer ownership under refusal and partial completion."""
from pathlib import Path
import subprocess
import tempfile
import unittest


class GuestTransferTest(unittest.TestCase):
    def test_t2539_callback_is_the_only_retirement(self):
        root = Path(__file__).resolve().parents[2]
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / 'fixture'
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I/usr/include/libusb-1.0', '-I' + str(root / 'host/accessory'),
                            '-I' + str(root / 'scripts/benchmarks/aoa'), '-x', 'c', '-',
                            str(root / 'host/accessory/contract.c'), '-lusb-1.0', '-o', binary],
                           input=FIXTURE, text=True, check=True)
            subprocess.run([binary], check=True, timeout=5)


FIXTURE = r"""
#include "accessory.h"
#include <assert.h>
#include <libusb.h>
static accessory_usb usb;
static int refusal;
static struct libusb_transfer *pending;
int libusb_submit_transfer(struct libusb_transfer *t) {
    if (!refusal) pending = t;
    return refusal;
}
int libusb_handle_events_completed(libusb_context *ctx, int *done) {
    assert(!ctx && !done);
    pending->callback(pending);
    pending = NULL;
    return 0;
}
#include "transfers.h"
int main(void) {
    struct pending slot = {.transfer = libusb_alloc_transfer(0)};
    unsigned char data[512];
    refusal = LIBUSB_ERROR_NOT_SUPPORTED;
    assert(enqueue(&slot, 1, data, 512, 1) == refusal && !slot.live);
    refusal = 0;
    for (int n = -1; n <= 513; ++n) {
        assert(!enqueue(&slot, 1, data, 512, 1));
        assert(pending->flags == LIBUSB_TRANSFER_ADD_ZERO_PACKET);
        pending->status = LIBUSB_TRANSFER_COMPLETED;
        pending->actual_length = n;
        assert(slot.live && !exact(&slot));
        drain(&slot);
        assert(!slot.live && exact(&slot) == (n == 512));
    }
    assert(!enqueue(&slot, 1, data, 511, 0) && !pending->flags);
    pending->status = LIBUSB_TRANSFER_CANCELLED;
    pending->actual_length = 511;
    drain(&slot);
    assert(!slot.live && !exact(&slot));
    libusb_free_transfer(slot.transfer);
}
"""
