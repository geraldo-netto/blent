#ifndef BLENT_CONVERSION_H
#define BLENT_CONVERSION_H
#include <stddef.h>
#include "pixel_span.h"
#include "pixel_format.h"

typedef struct {
    const unsigned char *src;   /* packed pixels in order, stride-padded */
    unsigned char *ydst;        /* Y plane, w bytes/row */
    unsigned char *uvdst;       /* interleaved CbCr, w bytes per chroma row */
    int w, h, stride;           /* source dimensions */
    int ow, oh;                 /* destination dimensions (w/scale, h/scale) */
    int scale;                  /* 1 = no downscale */
    int cy0, cy1;               /* chroma-row range [cy0, cy1) this job owns */
    const unsigned char *dirty; /* NULL = all rows; otherwise one bit/chroma row */
    const pixel_row_t *spans;  /* Optional bounded three-span row history; NULL = full width.
                                * Borrowed, aligned and clipped by frame owner. */
    pixel_order_t order;       /* zero defaults to BGRA; invalid orders reject the job */
} conv_job_t;

/* AUTO uses available box kernels for scales 2 through 4 and wide unscaled work.
 * PORTABLE retains compiler-vectorized baseline code; AVX2 requires CPU/OS
 * support and forces its unscaled kernel even for short spans.
 * Unsupported/invalid requests leave state intact. */
typedef enum { CONV_SIMD_AUTO, CONV_SIMD_PORTABLE, CONV_SIMD_AVX2 } conv_simd_t;

#define MAX_CONV_THREADS 128
typedef struct conv_pool conv_pool_t;

/* The native owner initializes storage; do not move after start. One capture
 * thread owns submission. convert() joins every job before returning, so input,
 * output and dirty masks are borrowed only for the duration of that call.
 * Native/scaled kernels retain distinct hot loops. Destroy after final convert. */
/* Copy nonoverlapping borrowed RGBA pixels to BGRA; callers validate lengths.
 * Alpha/X bytes are preserved. Duplicate damage may safely recopy native pixels. */
void conv_copy_rgba_to_bgra(unsigned char *destination, const unsigned char *source, size_t pixels);
int conv_simd_available(conv_simd_t policy);
/* Owner-thread only, before submission or after convert() has joined jobs. */
int conv_pool_set_simd(conv_pool_t *pool, conv_simd_t policy);
void conv_pool_start(conv_pool_t *pool, int count);
/* Owner only, between synchronous submissions. Takes validated, even NV12
 * output dimensions and source reduction factor. Manual pools stay fixed. */
void conv_pool_mode(conv_pool_t *pool, int width, int height, int scale);
void conv_pool_convert(conv_pool_t *pool, const conv_job_t *frame);
/* Stop and destroy return only after joining all started workers. A join
 * error terminates the helper before releasing any still-borrowed storage. */
void conv_pool_stop(conv_pool_t *pool);
void conv_pool_destroy(conv_pool_t *pool);
#endif
