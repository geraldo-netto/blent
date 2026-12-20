// T2750 synthetic direct-touch source for the disposable seat guest only.
#define _DEFAULT_SOURCE
#include <assert.h>
#include <fcntl.h>
#include <linux/uinput.h>
#include <stdio.h>
#include <unistd.h>

static void axis(int fd, int code, int max)
{
    struct uinput_abs_setup spec = {.code = code, .absinfo.maximum = max};
    assert(ioctl(fd, UI_SET_ABSBIT, code) == 0);
    assert(ioctl(fd, UI_ABS_SETUP, &spec) == 0);
}

static int create_touch(void)
{
    int fd = open("/dev/uinput", O_WRONLY | O_CLOEXEC);
    assert(fd >= 0);
    assert(ioctl(fd, UI_SET_PROPBIT, INPUT_PROP_DIRECT) == 0);
    assert(ioctl(fd, UI_SET_EVBIT, EV_KEY) == 0);
    assert(ioctl(fd, UI_SET_KEYBIT, BTN_TOUCH) == 0);
    assert(ioctl(fd, UI_SET_EVBIT, EV_ABS) == 0);
    axis(fd, ABS_X, 1000);
    axis(fd, ABS_Y, 1000);
    axis(fd, ABS_MT_POSITION_X, 1000);
    axis(fd, ABS_MT_POSITION_Y, 1000);
    axis(fd, ABS_MT_SLOT, 1);
    axis(fd, ABS_MT_TRACKING_ID, 65535);
    struct uinput_setup setup = {.name = "Blent Seat Trial", .id.bustype = BUS_VIRTUAL};
    assert(ioctl(fd, UI_DEV_SETUP, &setup) == 0);
    assert(ioctl(fd, UI_DEV_CREATE) == 0);
    return fd;
}

static void send_event(int fd, unsigned type, unsigned code, int value)
{
    struct input_event event = {.type = type, .code = code, .value = value};
    assert(write(fd, &event, sizeof(event)) == sizeof(event));
}

static void tap(int fd, int id)
{
    send_event(fd, EV_KEY, BTN_TOUCH, 1);
    send_event(fd, EV_ABS, ABS_MT_SLOT, 0);
    send_event(fd, EV_ABS, ABS_MT_TRACKING_ID, id);
    send_event(fd, EV_ABS, ABS_MT_POSITION_X, 500);
    send_event(fd, EV_ABS, ABS_MT_POSITION_Y, 500);
    send_event(fd, EV_ABS, ABS_X, 500);
    send_event(fd, EV_ABS, ABS_Y, 500);
    send_event(fd, EV_SYN, SYN_REPORT, 0);
    usleep(30000);
    send_event(fd, EV_KEY, BTN_TOUCH, 0);
    send_event(fd, EV_ABS, ABS_MT_TRACKING_ID, -1);
    send_event(fd, EV_SYN, SYN_REPORT, 0);
}

int main(void)
{
    assert(getppid() == 1 && !access("/blent-display-guest", F_OK));
    int fd = create_touch();
    for (int id = 1; id <= 180 && access("/release", F_OK); id++) {
        usleep(250000);
        tap(fd, id);
    }
    assert(ioctl(fd, UI_DEV_DESTROY) == 0);
    close(fd);
    return 0;
}
