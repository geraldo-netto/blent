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

#include <sys/mman.h>
#include <time.h>
enum { FRAMES = 240 };

static long long nanos(void)
{
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) exit(2);
    return t.tv_sec * 1000000000LL + t.tv_nsec;
}

static void fill(unsigned char *dst, int i)
{
    // A black refresh at each end. No borrowed view outlives this call.
    memset(dst, i == 0 || i == FRAMES-1 ? 16 : 16 + i%220, Y);
    memset(dst + Y, 128, BYTES-Y);
}

static int baseline(int fd)
{
    static unsigned char pixels[BYTES];
    long long start = nanos();
    for (int i=0; i<FRAMES; i++) {
        fill(pixels, i);
        if (write(fd, pixels, BYTES) != BYTES) return 1;
    }
    printf("fill + write ns/frame=%lld\n",(nanos()-start)/FRAMES);
    return 0;
}

static int roundtrip(int fd, void *map, int frame)
{
    struct v4l2_buffer b = { .type = V4L2_BUF_TYPE_VIDEO_OUTPUT,
        .memory = V4L2_MEMORY_MMAP, .index = 0, .bytesused = BYTES };
    fill(map, frame);
    if (ioctl(fd, VIDIOC_QBUF, &b)) return 1;
    if (!frame && ioctl(fd, VIDIOC_STREAMON, &b.type)) return 1;
    if (ioctl(fd, VIDIOC_DQBUF, &b)) return 1;
    return b.index != 0 || (b.flags & V4L2_BUF_FLAG_ERROR);
}

static int run_frames(int fd, void *map, int abort_queued)
{
    if (abort_queued) {
        struct v4l2_buffer b = { .type = V4L2_BUF_TYPE_VIDEO_OUTPUT,
            .memory = V4L2_MEMORY_MMAP, .bytesused = BYTES };
        fill(map,0);
        if (ioctl(fd,VIDIOC_QBUF,&b) || ioctl(fd,VIDIOC_STREAMON,&b.type)) return 0;
        puts("Simulated stop while queued");
        return 1;
    }
    int i = 0;
    long long start = nanos();
    while (i < FRAMES && !roundtrip(fd, map, i)) i++;
    long long elapsed = nanos() - start;
    printf("MMAP dequeued=%d elapsed_ns=%lld\n",i,elapsed);
    if (i != FRAMES) perror("incomplete queue cycle");
    return i == FRAMES;
}

static int mapped(int fd, int abort_queued)
{
    struct v4l2_requestbuffers r = { .count = 1, .type = V4L2_BUF_TYPE_VIDEO_OUTPUT,
        .memory = V4L2_MEMORY_MMAP };
    if (ioctl(fd, VIDIOC_REQBUFS, &r) || r.count != 1) return 1;
    struct v4l2_buffer b = { .type = r.type, .memory = r.memory };
    if (ioctl(fd, VIDIOC_QUERYBUF, &b) || b.length < BYTES) return 1;
    void *map = mmap(NULL,b.length,PROT_READ|PROT_WRITE,MAP_SHARED,fd,b.m.offset);
    if (map == MAP_FAILED) return 1;
    int ok = run_frames(fd, map, abort_queued);
    if (ioctl(fd, VIDIOC_STREAMOFF, &r.type)) return 1;
    if (munmap(map,b.length)) return 1;
    r.count = 0;
    return ioctl(fd, VIDIOC_REQBUFS, &r) || !ok;
}

static int measure(int fd, const char *mode)
{
    if (!isolated(fd) || flock(fd, LOCK_EX | LOCK_NB) || !output(fd) || !configure(fd)) {
        fprintf(stderr, "Require a dedicated, unused " LABEL " streaming output\n");
        return 2;
    }
    if (!strcmp(mode, "dma")) return probe(fd);
    if (!strcmp(mode, "write")) return baseline(fd);
    if (!strcmp(mode, "mmap")) return mapped(fd,0);
    if (!strcmp(mode, "stop")) return mapped(fd,1);
    return 2;
}

int main(int argc, char **argv)
{
    if (argc != 3 || strncmp(argv[1], "/dev/video", 10)) return 2;
    const char *number = argv[1]+10;
    if (!*number || number[strspn(number, "0123456789")]) return 2;
    int fd = open(argv[1], O_RDWR | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) { perror("open"); return 2; }
    int result = measure(fd, argv[2]);
    if (close(fd)) return 1;
    return result;
}
