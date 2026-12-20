// T2531: queue capability trial for a dedicated, disposable loopback only.
// Never pass a production endpoint. REQBUFS changes queue state.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/videodev2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <unistd.h>

#define LABEL "Blent Queue Trial"

static int isolated(int fd)
{
    struct stat st;
    char path[128], label[64];
    if (fstat(fd, &st) || !S_ISCHR(st.st_mode)) return 0;
    snprintf(path, sizeof(path), "/sys/dev/char/%u:%u/name",
             major(st.st_rdev), minor(st.st_rdev));
    FILE *f = fopen(path, "re");
    if (!f) return 0;
    int match = fgets(label, sizeof(label), f) && !strcmp(label, LABEL "\n");
    fclose(f);
    return match;
}

static int output(int fd)
{
    struct v4l2_capability cap = {0};
    if (ioctl(fd, VIDIOC_QUERYCAP, &cap)) return 0;
    unsigned flags = cap.capabilities & V4L2_CAP_DEVICE_CAPS
        ? cap.device_caps : cap.capabilities;
    unsigned needed = V4L2_CAP_VIDEO_OUTPUT | V4L2_CAP_STREAMING;
    return (flags & needed) == needed &&
           !strncmp((char *)cap.card, LABEL, sizeof(cap.card)) &&
           !strncmp((char *)cap.driver, "v4l2 loopback", sizeof(cap.driver));
}

enum { WIDTH = 1280, HEIGHT = 720, Y = WIDTH*HEIGHT, BYTES = Y + Y/2 };

static int layout(const struct v4l2_pix_format *p)
{
    return p->width == WIDTH && p->height == HEIGHT && p->bytesperline == WIDTH &&
           p->sizeimage == BYTES && p->pixelformat == V4L2_PIX_FMT_YUV420 &&
           p->field == V4L2_FIELD_NONE;
}

static int configure(int fd)
{
    struct v4l2_format f = { .type = V4L2_BUF_TYPE_VIDEO_OUTPUT, .fmt.pix = {
        .width = WIDTH, .height = HEIGHT, .pixelformat = V4L2_PIX_FMT_YUV420,
        .field = V4L2_FIELD_NONE, .bytesperline = WIDTH, .sizeimage = BYTES,
        .colorspace = V4L2_COLORSPACE_SMPTE170M, .ycbcr_enc = V4L2_YCBCR_ENC_601,
        .quantization = V4L2_QUANTIZATION_LIM_RANGE, .xfer_func = V4L2_XFER_FUNC_709,
        .priv = V4L2_PIX_FMT_PRIV_MAGIC
    }};
    if (ioctl(fd, VIDIOC_S_FMT, &f)) return 0;
    struct v4l2_pix_format *p = &f.fmt.pix;
    return layout(p) && p->colorspace == V4L2_COLORSPACE_SMPTE170M &&
        p->ycbcr_enc == V4L2_YCBCR_ENC_601 && p->quantization == V4L2_QUANTIZATION_LIM_RANGE &&
        p->xfer_func == V4L2_XFER_FUNC_709;
}

static int probe(int fd)
{
    struct v4l2_requestbuffers request = {
        .count = 2, .type = V4L2_BUF_TYPE_VIDEO_OUTPUT, .memory = V4L2_MEMORY_DMABUF
    };
    if (ioctl(fd, VIDIOC_REQBUFS, &request)) {
        perror("DMA-BUF output request failed");
        return 1;
    }
    printf("DMA-BUF output slots=%u capabilities=%#x. Import remains unverified.\n",
           request.count, request.capabilities);
    unsigned count = request.count;
    request.count = 0;
    return ioctl(fd, VIDIOC_REQBUFS, &request) || !count;
}

int main(int argc, char **argv)
{
    if (argc != 2 || strncmp(argv[1], "/dev/video", 10)) return 2;
    const char *number = argv[1]+10;
    if (!*number || number[strspn(number, "0123456789")]) return 2;
    int fd = open(argv[1], O_RDWR | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) { perror("open"); return 2; }
    int result = 2;
    if (isolated(fd) && !flock(fd, LOCK_EX | LOCK_NB) && output(fd) && configure(fd))
        result = probe(fd);
    else
        fprintf(stderr, "Require a dedicated, unused " LABEL " streaming output\n");
    if (close(fd)) return 1;
    return result;
}
