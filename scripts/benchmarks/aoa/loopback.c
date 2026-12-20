/* T2510: run only in the disposable guest against g_zero's loopback configuration. */
#define _POSIX_C_SOURCE 200809L
#include "probe.h"
#include <libusb.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <sys/wait.h>

static accessory_usb usb;
static struct probe_buffers buffers;

static void connect_loop(void)
{
    accessory_require(getpid() != 1 && access("/dummy_hcd.ko", F_OK) == 0, "guest only");
    accessory_require(!libusb_init(&usb.context), "libusb init");
    usb.handle = libusb_open_device_with_vid_pid(usb.context, 0x0525, 0xa4a0);
    accessory_require(usb.handle != NULL, "missing loopback");
    struct libusb_config_descriptor *cfg;
    libusb_device *dev = libusb_get_device(usb.handle);
    accessory_require(!libusb_get_active_config_descriptor(dev, &cfg), "configuration");
    accessory_require(cfg->bConfigurationValue == 2 && cfg->bNumInterfaces == 1, "wrong function");
    const struct libusb_interface_descriptor *iface = cfg->interface[0].altsetting;
    accessory_require(iface->bNumEndpoints == 2, "loopback pair");
    for (int i = 0; i < 2; ++i) {
        const struct libusb_endpoint_descriptor *ep = &iface->endpoint[i];
        if (ep->bEndpointAddress & LIBUSB_ENDPOINT_IN) usb.input = ep->bEndpointAddress;
        else { usb.output = ep->bEndpointAddress; usb.output_packet = ep->wMaxPacketSize; }
    }
    libusb_free_config_descriptor(cfg);
    accessory_require(usb.input && usb.output && usb.output_packet == 512, "expected high speed");
    accessory_require(!libusb_claim_interface(usb.handle, 0), "claim");
    usb.claimed = 1;
}

static void verify_reply(int n)
{
    int actual = -1;
    int status = libusb_bulk_transfer(usb.handle, usb.input, buffers.receive, PROBE_PAYLOAD, &actual, 1500);
    accessory_require(!status && actual == n, "echo extent");
    accessory_require(!memcmp(buffers.send, buffers.receive, n), "echo bytes");
}

static void exchange(int n)
{
    int actual = -1;
    accessory_write(&usb, buffers.send, n);
    if (n % usb.output_packet == 0) {
        int status = libusb_bulk_transfer(usb.handle, usb.output, NULL, 0, &actual, 1500);
        accessory_require(!status && !actual, "terminator");
    }
    verify_reply(n);
}

enum { samples = 100 };
static const int lengths[] = {511, 512, 513, 16384, 65024};

static void pipe_bytes(int fd, unsigned char *data, int n, int send)
{
    while (n > 0) {
        ssize_t count = send ? write(fd, data, n) : read(fd, data, n);
        accessory_require(count > 0, "pipe progress");
        data += count;
        n -= count;
    }
}

static void parent_load(int source, int sink)
{
    unsigned char data[PROBE_PAYLOAD];
    for (int i = 0; i < samples; i++) {
        int n = lengths[i % 5];
        memset(data, i, n);
        pipe_bytes(source, data, n, 1);
        if (i % 10 == 9)
            nanosleep(&(struct timespec){.tv_nsec = 5000000}, NULL);
        pipe_bytes(sink, data, n, 0);
        for (int j = 0; j < n; j++)
            accessory_require(data[j] == i, "pipe ordering");
    }
    _exit(0);
}

static pid_t start_load(int source[2], int sink[2])
{
    accessory_require(!pipe(source) && !pipe(sink), "pipes");
    pid_t pid = fork();
    accessory_require(pid >= 0, "fork");
    if (!pid) {
        close(source[0]);
        close(sink[1]);
        parent_load(source[1], sink[0]);
    }
    close(source[1]);
    close(sink[0]);
    return pid;
}

static void sample(enum probe_storage mode, int pipes)
{
    int source[2], sink[2], status;
    pid_t pid = pipes ? start_load(source, sink) : 0;
    connect_loop();
    probe_allocate(&buffers, usb.handle, mode);
    uint64_t duration[samples];
    clock_t ticks[samples];
    for (int i = 0; i < samples; ++i) {
        int n = lengths[i % 5];
        clock_t cpu = clock();
        uint64_t start = accessory_clock();
        if (pipes) pipe_bytes(source[0], buffers.send, n, 0);
        else memset(buffers.send, i, n);
        exchange(n);
        if (pipes) pipe_bytes(sink[1], buffers.receive, n, 1);
        duration[i] = accessory_clock() - start;
        ticks[i] = clock() - cpu;
    }
    accessory_require(probe_release(&buffers), "release original allocations");
    accessory_close(&usb);
    memset(&usb, 0, sizeof usb);
    if (pipes) {
        close(source[0]);
        close(sink[1]);
        accessory_require(waitpid(pid, &status, 0) == pid && status == 0, "pipe peer");
    }
    for (int i = 0; i < samples; i++)
        printf("echo,%d,%d,%d,%d,%llu,%ld\n", mode, pipes, i, lengths[i % 5],
               (unsigned long long)duration[i], (long)ticks[i]);
}

#include "transfers.h"
#include "terminator.h"
#include "pipeline.h"

int main(void)
{
    for (int pipes = 0; pipes <= 1; pipes++) {
        sample(PROBE_HEAP, pipes);
        sample(PROBE_DMA, pipes);
        sample(PROBE_DMA, pipes);
        sample(PROBE_HEAP, pipes);
    }
    connect_loop();
    probe_allocate(&buffers, usb.handle, PROBE_HEAP);
    terminators(0);
    terminators(1);
    pipeline(1);
    pipeline(4);
    accessory_require(probe_release(&buffers), "release heap");
    accessory_close(&usb);
    return 0;
}
