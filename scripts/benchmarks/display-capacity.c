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

int main(void)
{
    assert(getpid() != 1 && access("/blent-display-guest", F_OK) == 0);
    long size;
    unsigned char *edid = read_edid_file("/display.bin", &size);
    assert(edid);
    atomic_int running = 1;
    int index = -1;
    for (int i = 0; i < 3; i++) {
        evdi_handle dev = acquire_capture_device_in("/sys/devices/platform", -1, index, &running, &index);
        assert(dev && !connected(index));
        evdi_connect(dev, edid, size, 1920 * 1080);
        usleep(100000);
        assert(connected(index));
        evdi_disconnect(dev);
        evdi_close(dev);
        usleep(100000);
        assert(!connected(index));
        printf("card%d attach/detach %d\n", index, i + 1);
    }
    free(edid);
    return 0;
}
