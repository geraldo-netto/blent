#define _GNU_SOURCE
#include "probe.h"
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <zlib.h>

static accessory_usb usb;
static struct probe_buffers buffers;

static void cleanup(void)
{
    /* Only synchronous transfers run here. On uncertain release, keep the
     * handle until the supervisor observes full worker process retirement. */
    if (!probe_release(&buffers))
    {
        fputs("USB device memory release failed\n", stderr);
        _Exit(2);
    }
    accessory_close(&usb);
}

static void put32(unsigned char *bytes,uint32_t value) {
    for (int index=0;index<4;index++) bytes[index]=(unsigned char)(value>>(24-index*8));
}
static void put64(unsigned char *bytes,uint64_t value) {
    for (int index=0;index<8;index++) bytes[index]=(unsigned char)(value>>(56-index*8));
}
static uint64_t cpu_ns(void)
{
    struct timespec value;
    accessory_require(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &value) == 0, "probe CPU clock");
    return (uint64_t)value.tv_sec * UINT64_C(1000000000) + (uint64_t)value.tv_nsec;
}

static void prepare(unsigned char *header, uint64_t session, int sequence, int length)
{
    for (int i = 0; i < length; i++)
        buffers.send[i] = (unsigned char)(i * 31 + sequence * 17);
    put32(header, 0x42414f31);
    put64(header + 4, session);
    put32(header + 12, (uint32_t)sequence);
    put32(header + 16, (uint32_t)length);
    put32(header + 20, (uint32_t)crc32(0, buffers.send, (uInt)length));
}

static void frame(FILE *output, uint64_t session, int sequence)
{
    static const int sizes[] = {1, 64, 512, 4096, 16384, PROBE_PAYLOAD};
    unsigned char header[24], reply[24];
    int length = sizes[sequence % 6];
    prepare(header, session, sequence, length);
    uint64_t cpu = cpu_ns();
    uint64_t start = accessory_clock();
    accessory_write(&usb, header, sizeof(header));
    accessory_write(&usb, buffers.send, length);
    probe_read(&usb, reply, sizeof(reply));
    accessory_require(!memcmp(header, reply, sizeof(header)), "echo header mismatch");
    probe_read(&usb, buffers.receive, length);
    uint64_t elapsed = accessory_clock() - start;
    cpu = cpu_ns() - cpu;
    for (int i = 0; i < length; i++)
        accessory_require(buffers.receive[i] == (unsigned char)(i * 31 + sequence * 17), "echo pixel pattern mismatch");
    accessory_require(fprintf(output, "%d,%d,%" PRIu64 ",%" PRIu64 ",%d\n",
                              sequence, length, elapsed, cpu,
                              buffers.storage == PROBE_DMA ? 2 * PROBE_PAYLOAD : 0) > 0, "result write");
}

static void exchange(accessory_target target, accessory_selection selected, enum probe_storage mode, const char *path)
{
    alarm(70);
    accessory_require(atexit(cleanup) == 0, "cleanup registration");
    FILE *output = fopen(path, "wx");
    accessory_require(output != NULL, "result file already exists or cannot be created");
    accessory_open_selected(&usb, target, selected, &probe_identity);
    probe_allocate(&buffers, usb.handle, mode);
    fprintf(stderr, "Starting in 10 seconds. Approve accessory access and tap Start USB test if needed.\n");
    struct timespec ready = {.tv_sec = 10};
    nanosleep(&ready, NULL);
    accessory_require(fputs("sequence,payload_bytes,echo_roundtrip_ns,transfer_cpu_ns,device_memory_bytes\n",
                            output) >= 0, "result header");
    uint64_t session = accessory_clock() | 1;
    for (int sequence = 0; sequence < 4096; sequence++)
        frame(output, session, sequence);
    accessory_require(fclose(output) == 0, "result close");
}

static int wait_child(pid_t pid,int seconds) {
    uint64_t deadline=accessory_clock()+(uint64_t)seconds*1000000000;
    struct timespec pause={.tv_nsec=100000000};
    while (accessory_clock()<deadline) {
        int status; pid_t result=waitpid(pid,&status,WNOHANG);
        if (result==pid) return WIFEXITED(status)?WEXITSTATUS(status):2;
        accessory_require(result==0 || errno==EINTR,"wait for probe worker");
        nanosleep(&pause,NULL);
    }
    return -1;
}

int main(int argc, char **argv)
{
    accessory_require(argc == 8, "usage: aoa-probe BUS PORT.PATH ADDRESS VENDOR PRODUCT heap|dma NEW_RESULT.csv (changes target USB mode)");
    accessory_target target = accessory_parse_target(argv[1], argv[2]);
    accessory_selection selected = accessory_parse_selection(argv[3], argv[4], argv[5]);
    enum probe_storage mode = probe_mode(argv[6]);
    int lock = accessory_lock(target);
    pid_t pid = fork();
    accessory_require(pid >= 0, "fork probe worker");
    if (!pid)
    {
        exchange(target, selected, mode, argv[7]);
        exit(0);
    }
    close(lock);
    int result = wait_child(pid, 75);
    if (result == 0)
        fputs("PASS. 4096 patterned frames. Unplug and replug to restore normal USB mode.\n", stderr);
    if (result >= 0)
        return result;
    kill(pid, SIGKILL);
    result = wait_child(pid, 2);
    accessory_require(result >= 0, "native worker did not retire. Port remains quarantined by its lock");
    return 2;
}
