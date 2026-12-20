/* T2539. Abort the trial on a short write. Resubmission could repeat a ZLP. */
static void submit_one(struct pending *slot, int length, int flag)
{
    int result = enqueue(slot, usb.output, buffers.send, length, flag);
    accessory_require(result != LIBUSB_ERROR_NOT_SUPPORTED, "ZLP unavailable");
    accessory_require(!result, "OUT submission");
    drain(slot);
    accessory_require(exact(slot), "short or failed OUT");
}

static void terminators(int flag)
{
    struct pending slot = {.transfer = libusb_alloc_transfer(0)};
    accessory_require(slot.transfer != NULL, "slot");
    uint64_t elapsed[samples];
    int calls = 0;
    for (int i = 0; i < samples; i++) {
        int n = lengths[i % 5];
        int aligned = n % usb.output_packet == 0;
        memset(buffers.send, i, n);
        uint64_t start = accessory_clock();
        submit_one(&slot, n, aligned && flag);
        calls++;
        if (aligned && !flag) {
            submit_one(&slot, 0, 0);
            calls++;
        }
        elapsed[i] = accessory_clock() - start;
        verify_reply(n);
    }
    libusb_free_transfer(slot.transfer);
    for (int i = 0; i < samples; i++)
        printf("zlp,%d,%d,%d,%llu\n", flag, calls, lengths[i % 5], (unsigned long long)elapsed[i]);
}
