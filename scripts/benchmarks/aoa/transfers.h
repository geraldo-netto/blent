/* Guest benchmark only. A successful submission borrows the slot until callback. */
#include <libusb.h>
struct pending {
    struct libusb_transfer *transfer;
    int live;
};

static void LIBUSB_CALL retired(struct libusb_transfer *transfer)
{
    struct pending *slot = transfer->user_data;
    accessory_require(slot->live && slot->transfer == transfer, "unexpected callback");
    slot->live = 0;
}

static int enqueue(struct pending *slot, unsigned char ep, unsigned char *data,
                   int length, int flag)
{
    accessory_require(!slot->live, "slot borrowed");
    libusb_fill_bulk_transfer(slot->transfer, usb.handle, ep, data, length, retired, slot, 1500);
    slot->transfer->flags = flag ? LIBUSB_TRANSFER_ADD_ZERO_PACKET : 0;
    int result = libusb_submit_transfer(slot->transfer);
    slot->live = result == 0;
    return result;
}

static void drain(struct pending *slot)
{
    while (slot->live) {
        int result = libusb_handle_events_completed(usb.context, NULL);
        accessory_require(!result || result == LIBUSB_ERROR_INTERRUPTED, "event dispatch");
    }
}

static int exact(struct pending *slot)
{
    struct libusb_transfer *t = slot->transfer;
    return !slot->live && t->status == LIBUSB_TRANSFER_COMPLETED && t->actual_length == t->length;
}
