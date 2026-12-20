/* T2511. Single event owner, ordered consumer and a fixed in-flight limit. */
struct pair {
    struct pending out, in;
    unsigned char send[PROBE_PAYLOAD], receive[PROBE_PAYLOAD];
};
static struct pair ring[4];
static uint64_t sent[samples], received[samples];

static void cancel_slot(struct pending *slot)
{
    if (slot->live) {
        int result = libusb_cancel_transfer(slot->transfer);
        accessory_require(!result || result == LIBUSB_ERROR_NOT_FOUND, "cancel");
        drain(slot);
    }
    libusb_free_transfer(slot->transfer);
    slot->transfer = NULL;
}

static void release_ring(int depth)
{
    for (int i = 0; i < depth; i++) {
        cancel_slot(&ring[i].in);
        cancel_slot(&ring[i].out);
    }
}

static int launch(struct pair *p, int i)
{
    int n = lengths[i % 5];
    memset(p->send, i, n);
    sent[i] = accessory_clock();
    if (enqueue(&p->out, usb.output, p->send, n, !(n % usb.output_packet)))
        return 0;
    return !enqueue(&p->in, usb.input, p->receive, PROBE_PAYLOAD, 0);
}

static int consume(struct pair *p, int i)
{
    drain(&p->out);
    drain(&p->in);
    received[i] = accessory_clock();
    struct libusb_transfer *reply = p->in.transfer;
    int n = lengths[i % 5];
    return exact(&p->out) && reply->status == LIBUSB_TRANSFER_COMPLETED &&
           reply->actual_length == n && !memcmp(p->send, p->receive, n);
}

static int stream_ring(int depth)
{
    int next = 0;
    for (int i = 0; i < samples; i++) {
        while (next < samples && next - i < depth) {
            if (!launch(&ring[next % depth], next))
                return 0;
            next++;
        }
        if (i % 10 == 9)
            nanosleep(&(struct timespec){.tv_nsec = 5000000}, NULL);
        if (!consume(&ring[i % depth], i))
            return 0;
    }
    return 1;
}

static void pipeline(int depth)
{
    for (int i = 0; i < depth; i++) {
        ring[i].in.transfer = libusb_alloc_transfer(0);
        ring[i].out.transfer = libusb_alloc_transfer(0);
        accessory_require(ring[i].in.transfer && ring[i].out.transfer, "queue storage");
    }
    int ok = stream_ring(depth);
    /* With no OUT remaining these reads cannot finish from an echo. */
    for (int i = 0; ok && i < depth; i++)
        ok = !enqueue(&ring[i].in, usb.input, ring[i].receive, PROBE_PAYLOAD, 0);
    release_ring(depth);
    accessory_require(ok, "pipeline failed");
    for (int i = 0; i < samples; i++)
        printf("queue,%d,%d,%d,%llu,%llu\n", depth, i, lengths[i % 5],
               (unsigned long long)(sent[i] - sent[0]),
               (unsigned long long)(received[i] - sent[0]));
}
