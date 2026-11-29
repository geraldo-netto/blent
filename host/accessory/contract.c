#define _POSIX_C_SOURCE 200809L
#include "accessory.h"
#include <errno.h>
#include <fcntl.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

/* Set once by the main thread before publishing a native stream reader.
 * Single-threaded probes retain their ordinary diagnostic exit handlers. */
static int stream_errors;

const accessory_identity blent_accessory_identity = {"Blent", "Blent USB connection", "blent-1"};

void accessory_stream_errors(void)
{
    stream_errors = 1;
}

void accessory_require(int condition, const char *message)
{
    if (condition)
        return;
    fprintf(stderr, "USB probe failed: %s\n", message);
    if (stream_errors)
        _Exit(2);
    exit(2);
}

uint64_t accessory_clock(void) {
    struct timespec time;
    accessory_require(clock_gettime(CLOCK_MONOTONIC, &time)==0, "monotonic clock");
    return (uint64_t)time.tv_sec*1000000000 + (uint64_t)time.tv_nsec;
}
static uint8_t number(const char *text, char **end) {
    accessory_require(*text>='0' && *text<='9', "numeric bus/port required");
    errno=0; unsigned long value=strtoul(text,end,10);
    accessory_require(!errno && value>0 && value<=255, "bus/port outside 1..255");
    return (uint8_t)value;
}
accessory_target accessory_parse_target(const char *bus, const char *ports) {
    accessory_target result={0}; char *end;
    result.bus=number(bus,&end); accessory_require(!*end,"invalid bus suffix");
    do {
        accessory_require(result.count<7,"port path too deep");
        result.ports[result.count++]=number(ports,&end);
        if (!*end) break;
        accessory_require(*end=='.',"invalid port separator"); ports=end+1;
    } while (1);
    return result;
}
static uint16_t selected_number(const char *text,unsigned long maximum) {
    accessory_require(text && *text>='0' && *text<='9',"numeric selection required");
    accessory_require(*text!='0' || !text[1],"noncanonical selection number");
    errno=0; char *end; unsigned long value=strtoul(text,&end,10);
    accessory_require(!errno && !*end && value<=maximum,"selection outside range");
    return (uint16_t)value;
}
accessory_selection accessory_parse_selection(const char *address,const char *vendor,const char *product) {
    accessory_selection result={0};
    result.address=(uint8_t)selected_number(address,127);
    accessory_require(result.address>0,"selected address outside 1..127");
    result.vendor=selected_number(vendor,65535);
    result.product=selected_number(product,65535);
    return result;
}

/* The broker supplies its selected private runtime; a helper never guesses a
 * second location. Hold the directory only through lock-file admission. */
static int runtime_directory(void)
{
    const char *path = getenv("BLENT_USB_RUNTIME_DIR");
    accessory_require(path && path[0] == '/', "absolute USB runtime directory required");
    int directory = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    accessory_require(directory >= 0, "cannot open USB runtime directory");
    struct stat status;
    accessory_require(fstat(directory, &status) == 0, "USB runtime metadata");
    accessory_require(status.st_uid == getuid() && (status.st_mode & 077) == 0,
                      "USB runtime must be owned and private");
    return directory;
}

static void probe_name(char name[64], accessory_target target)
{
    accessory_require(target.bus > 0 && target.count >= 1 && target.count <= 7,
                      "invalid probe lock target");
    int offset = snprintf(name, 64, "blent-aoa-probe-%u", target.bus);
    for (int index = 0; index < target.count; index++)
    {
        accessory_require(target.ports[index] > 0, "invalid probe lock port");
        offset += snprintf(name + offset, 64 - (size_t)offset, "-%u", target.ports[index]);
    }
}

int accessory_lock(accessory_target target)
{
    char name[64];
    probe_name(name, target);
    int directory = runtime_directory();
    int fd = openat(directory, name, O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0600);
    close(directory);
    accessory_require(fd >= 0, "cannot open probe ownership lock");
    struct stat status;
    accessory_require(fstat(fd, &status) == 0, "probe lock metadata");
    accessory_require(S_ISREG(status.st_mode) && status.st_uid == getuid(),
                      "unsafe probe ownership lock");
    accessory_require(flock(fd, LOCK_EX | LOCK_NB) == 0,
                      "another probe still owns this port; do not start a replacement");
    return fd;
}
