// T2749. Run inside a disposable guest without device forwarding.
#define _DEFAULT_SOURCE
#include "device.h"
#include "edid.h"
#include <assert.h>
#include <stdio.h>
#include <glob.h>
#include <unistd.h>

static int connected(int index)
{
    char path[128], state[32];
    snprintf(path, sizeof(path), "/sys/class/drm/card%d-*/status", index);
    glob_t files = {0};
    assert(!glob(path, 0, NULL, &files));
    assert(files.gl_pathc == 1);
    FILE *f = fopen(files.gl_pathv[0], "r");
    globfree(&files);
    assert(f && fgets(state, sizeof state, f));
    fclose(f);
    return !strcmp(state, "connected\n");
}

// T2750: hold the pre-existing display until the second connector retires.
static void hold_existing(unsigned char *edid, long size)
{
    atomic_int running = 1;
    int index = -1;
    evdi_handle dev = acquire_capture_device_in("/sys/devices/platform", 1, -1, &running, &index);
    assert(dev && index == 1 && !connected(index));
    evdi_connect(dev, edid, size, 1920 * 1080);
    for (int i = 0; i < 600 && access("/release", F_OK); i++)
        usleep(100000);
    assert(connected(index));
    evdi_disconnect(dev);
    evdi_close(dev);
}

static int check_guard(void)
{
    atomic_int running = 1;
    int index = -1;
    evdi_handle dev = acquire_capture_device_in("/sys/devices/platform", -1, -1, &running, &index);
    assert(dev == EVDI_INVALID_HANDLE);
    return 0;
}

static void cycle(unsigned char *edid, long size, int pinned)
{
    atomic_int running = 1;
    int index = -1;
    for (int i = 0; i < 3; i++) {
        evdi_handle dev = acquire_capture_device_in("/sys/devices/platform", pinned, index, &running, &index);
        assert(dev && !connected(index));
        evdi_connect(dev, edid, size, 1920 * 1080);
        usleep(pinned < 0 ? 100000 : 500000);
        assert(connected(index));
        if (pinned == 2)
            assert(index == 2 && connected(1));
        evdi_disconnect(dev);
        evdi_close(dev);
        usleep(100000);
        assert(!connected(index));
        printf("card%d attach/detach %d\n", index, i + 1);
    }
}

int main(void)
{
    assert(getpid() != 1 && access("/blent-display-guest", F_OK) == 0);
    if (!access("/check-guard", F_OK))
        return check_guard();
    long size;
    unsigned char *edid = read_edid_file("/display.bin", &size);
    assert(edid);
    if (!access("/hold", F_OK)) {
        hold_existing(edid, size);
        free(edid);
        return 0;
    }
    int pinned = access("/second", F_OK) ? -1 : 2;
    cycle(edid, size, pinned);
    free(edid);
    return 0;
}
