#include "conversion_private.h"
#include <limits.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>

#if (defined(__x86_64__) || defined(__i386__)) && !defined(BLENT_NO_X86_SIMD)
#define BLENT_X86_SIMD 1
#endif

void conv_copy_rgba_to_bgra(unsigned char *destination, const unsigned char *source, size_t pixels) {
    for (size_t x = 0; x < pixels; x++, destination += 4, source += 4) {
        destination[0] = source[2]; destination[1] = source[1];
        destination[2] = source[0]; destination[3] = source[3];
    }
}

static inline int row_is_dirty(const unsigned char *mask, int cy) {
    return mask == NULL || (mask[cy >> 3] & (1u << (cy & 7)));
}

static inline pixel_row_t row_span(const conv_job_t *job, int cy) {
    return job->spans ? job->spans[cy] : (pixel_row_t){.begin=0, .end=job->ow};
}

static inline unsigned char clamp_byte(int value) {
    if (value < 0) return 0;
    if (value > 255) return 255;
    return (unsigned char)value;
}

/* BT.709 limited-range chroma from the sum of four luma samples. */
static inline void write_chroma(unsigned char *uv, int sb, int sg, int sr) {
    int ab = sb >> 2, ag = sg >> 2, ar = sr >> 2;
    uv[0] = clamp_byte(((-26 * ar - 86 * ag + 112 * ab + 128) >> 8) + 128);
    uv[1] = clamp_byte(((112 * ar - 102 * ag - 10 * ab + 128) >> 8) + 128);
}

/* Downscaling variant: every output pixel is the mean of a scale x scale
   source block, and each chroma sample the mean of the 2*scale square it
   covers. Box averaging rather than point sampling — dropping pixels would
   alias hard on desktop content, where single-pixel lines are everywhere. */
static inline void convert_scaled_span(const conv_job_t *j, int cy, int n, pixel_span_t span, int swap_rb) {
    const int stride = j->stride, ow = j->ow;
    const int inv = n * n, bi = swap_rb ? 2 : 0, ri = swap_rb ? 0 : 2;
    unsigned char *yo0 = j->ydst + (size_t)(cy * 2) * ow;
    unsigned char *yo1 = yo0 + ow;
    unsigned char *uv  = j->uvdst + (size_t)cy * ow;
    for (int ox = span.begin; ox < span.end; ox += 2) {
        int csb = 0, csg = 0, csr = 0;      /* chroma: whole 2n x 2n block */
        for (int q = 0; q < 4; q++) {       /* four output luma pixels */
            int oxx = ox + (q & 1);
            int oyy = cy * 2 + (q >> 1);
            int sb = 0, sg = 0, sr = 0;
            for (int dy = 0; dy < n; dy++) {
                const unsigned char *row =
                    j->src + (size_t)(oyy * n + dy) * stride + (size_t)(oxx * n) * 4;
                for (int dx = 0; dx < n; dx++) {
                    sb += row[dx * 4 + bi];
                    sg += row[dx * 4 + 1];
                    sr += row[dx * 4 + ri];
                }
            }
            int b = sb / inv, g = sg / inv, r = sr / inv;
            unsigned char yv =
                (unsigned char)(((47 * r + 157 * g + 16 * b + 128) >> 8) + 16);
            if (q < 2) yo0[oxx] = yv; else yo1[oxx] = yv;
            csb += b; csg += g; csr += r;
        }
        write_chroma(uv + ox, csb, csg, csr);
    }
}

static inline pixel_span_t row_part(pixel_row_t row, int part, int split)
{
    if (!split)
        return (pixel_span_t){row.begin, row.end};
    pixel_span_t left = row.gap, right = row.second;
    if (split == 2 && right.begin < left.begin)
    {
        left = row.second;
        right = row.gap;
    }
    if (!part)
        return (pixel_span_t){row.begin, left.begin};
    if (split == 1)
        return (pixel_span_t){left.end, row.end};
    if (part == 1)
        return (pixel_span_t){left.end, right.begin};
    return (pixel_span_t){right.end, row.end};
}

static inline void convert_strip_scaled(const conv_job_t *j, const int n, int adaptive, int swap_rb)
{
    for (int cy = j->cy0; cy < j->cy1; cy++)
    {
        if (!row_is_dirty(j->dirty, cy)) continue;
        pixel_row_t row = row_span(j, cy);
        int split = adaptive ? pixel_row_split(row) : 0;
        for (int part = 0; part <= split; part++)
            convert_scaled_span(j, cy, n, row_part(row, part, split), swap_rb);
    }
}

static inline __attribute__((always_inline)) void convert_native_span(const conv_job_t *j, int cy, pixel_span_t span, int swap_rb) {
    const int w = j->ow, stride = j->stride, bi = swap_rb ? 2 : 0, ri = swap_rb ? 0 : 2;
    int y0 = cy * 2, y1 = y0 + 1;
    const unsigned char *row0 = j->src + (size_t)y0 * stride;
    const unsigned char *row1 = j->src + (size_t)y1 * stride;
    unsigned char *yo0 = j->ydst + (size_t)y0 * w;
    unsigned char *yo1 = j->ydst + (size_t)y1 * w;
    unsigned char *uv  = j->uvdst + (size_t)cy * w;
    for (int x = span.begin; x < span.end; x += 2) {
        const unsigned char *p;
        int b, g, r, sb, sg, sr;
        p = row0 + (size_t)x * 4;       b = p[bi]; g = p[1]; r = p[ri];
        yo0[x]   = (unsigned char)(((47*r + 157*g + 16*b + 128) >> 8) + 16);
        sb = b; sg = g; sr = r;
        p = row0 + (size_t)(x+1) * 4;   b = p[bi]; g = p[1]; r = p[ri];
        yo0[x+1] = (unsigned char)(((47*r + 157*g + 16*b + 128) >> 8) + 16);
        sb += b; sg += g; sr += r;
        p = row1 + (size_t)x * 4;       b = p[bi]; g = p[1]; r = p[ri];
        yo1[x]   = (unsigned char)(((47*r + 157*g + 16*b + 128) >> 8) + 16);
        sb += b; sg += g; sr += r;
        p = row1 + (size_t)(x+1) * 4;   b = p[bi]; g = p[1]; r = p[ri];
        yo1[x+1] = (unsigned char)(((47*r + 157*g + 16*b + 128) >> 8) + 16);
        sb += b; sg += g; sr += r;
        write_chroma(uv + x, sb, sg, sr);
    }
}

static inline __attribute__((always_inline)) void convert_strip(const conv_job_t *j, int adaptive, int swap_rb)
{
    for (int cy = j->cy0; cy < j->cy1; cy++)
    {
        if (!row_is_dirty(j->dirty, cy)) continue;
        pixel_row_t row = row_span(j, cy);
        int split = adaptive ? pixel_row_split(row) : 0;
        for (int part = 0; part <= split; part++)
            convert_native_span(j, cy, row_part(row, part, split), swap_rb);
    }
}

/* Constant scales let the compiler simplify box sums/divisions without
 * ISA-specific code or changes to the two-stage integer rounding. */
static inline __attribute__((always_inline)) void convert_ordered_job(const conv_job_t *job, int adaptive, int swap_rb) {
    switch (job->scale) {
        case 1: convert_strip(job, adaptive, swap_rb); break;
        case 2: convert_strip_scaled(job, 2, adaptive, swap_rb); break;
        case 3: convert_strip_scaled(job, 3, adaptive, swap_rb); break;
        default: convert_strip_scaled(job, 4, adaptive, swap_rb); break;
    }
}

static void convert_job(const conv_job_t *job) { convert_ordered_job(job, 0, 0); }
static void convert_adaptive_job(const conv_job_t *job) { convert_ordered_job(job, 1, 0); }
static void convert_rgba_job(const conv_job_t *job) { convert_ordered_job(job, 0, 1); }
static void convert_rgba_adaptive_job(const conv_job_t *job) { convert_ordered_job(job, 1, 1); }

#ifdef BLENT_X86_SIMD
#include "conversion_box.h"
__attribute__((target("avx2"), always_inline)) static inline void convert_avx2_ordered(
        const conv_job_t *job, int adaptive, int swap_rb)
{
    if (job->scale == 1) convert_strip(job, adaptive, swap_rb);
    else if (job->scale == 2) convert_box_strip(job, 2, adaptive, swap_rb, box_row_avx2_two);
    else if (job->scale == 3) convert_box_strip(job, 3, adaptive, swap_rb, box_row_avx2_three);
    else convert_box_strip(job, 4, adaptive, swap_rb, box_row_avx2_four);
}
__attribute__((target("avx2"))) static void convert_avx2_job(const conv_job_t *job) { convert_avx2_ordered(job, 0, 0); }
__attribute__((target("avx2"))) static void convert_avx2_adaptive_job(const conv_job_t *job) { convert_avx2_ordered(job, 1, 0); }
__attribute__((target("avx2"))) static void convert_avx2_rgba_job(const conv_job_t *job) { convert_avx2_ordered(job, 0, 1); }
__attribute__((target("avx2"))) static void convert_avx2_rgba_adaptive_job(const conv_job_t *job) { convert_avx2_ordered(job, 1, 1); }
__attribute__((target("ssse3"))) static void convert_ssse3_job(const conv_job_t *job) { convert_box_strip(job, 2, 0, 0, box_row_ssse3); }
__attribute__((target("ssse3"))) static void convert_ssse3_adaptive_job(const conv_job_t *job) { convert_box_strip(job, 2, 1, 0, box_row_ssse3); }
__attribute__((target("ssse3"))) static void convert_ssse3_rgba_job(const conv_job_t *job) { convert_box_strip(job, 2, 0, 1, box_row_ssse3); }
__attribute__((target("ssse3"))) static void convert_ssse3_rgba_adaptive_job(const conv_job_t *job) { convert_box_strip(job, 2, 1, 1, box_row_ssse3); }
#endif

/* Runtime CPU/OS features usable by the kernels in this build. */
enum { SIMD_SSSE3 = 1, SIMD_AVX2 = 2 };

static unsigned simd_capabilities(void)
{
#ifdef BLENT_X86_SIMD
    return (__builtin_cpu_supports("ssse3") ? SIMD_SSSE3 : 0) | (__builtin_cpu_supports("avx2") ? SIMD_AVX2 : 0);
#else
    return 0;
#endif
}

static int simd_supported(conv_simd_t policy, unsigned capabilities)
{
    if (policy == CONV_SIMD_AUTO || policy == CONV_SIMD_PORTABLE) return 1;
    if (policy == CONV_SIMD_AVX2) return (capabilities & SIMD_AVX2) != 0;
    return policy == CONV_SIMD_SSSE3 && (capabilities & SIMD_SSSE3);
}

/* Widest tier a policy may use; individual jobs can still select portable code. */
static const char *simd_tier(conv_simd_t policy, unsigned capabilities)
{
    if (policy == CONV_SIMD_PORTABLE) return "portable";
    if (policy != CONV_SIMD_SSSE3 && (capabilities & SIMD_AVX2)) return "avx2";
    return capabilities & SIMD_SSSE3 ? "ssse3" : "portable";
}

int conv_simd_available(conv_simd_t policy) { return simd_supported(policy, simd_capabilities()); }

int conv_pool_set_simd(conv_pool_t *pool, conv_simd_t policy) {
    if (!conv_simd_available(policy)) return 0;
    pool->simd = policy;
    return 1;
}

typedef struct
{
    int rows;
    size_t width;
    int split;
    const size_t *cumulative;
} conv_work_t;

#ifdef BLENT_X86_SIMD
static int use_avx2(const conv_job_t *frame, conv_work_t work, conv_simd_t policy) {
    if (policy == CONV_SIMD_AVX2 || frame->scale != 1) return 1;
    if (frame->dirty || frame->spans) return work.rows > 0 && work.width >= (size_t)work.rows * 256;
    return frame->ow >= 256;
}

static conv_kernel_t avx2_kernel(pixel_order_t order, int split)
{
    if (order == PIXEL_RGBA) return split ? convert_avx2_rgba_adaptive_job : convert_avx2_rgba_job;
    return split ? convert_avx2_adaptive_job : convert_avx2_job;
}

static conv_kernel_t ssse3_kernel(pixel_order_t order, int split)
{
    if (order == PIXEL_RGBA) return split ? convert_ssse3_rgba_adaptive_job : convert_ssse3_rgba_job;
    return split ? convert_ssse3_adaptive_job : convert_ssse3_job;
}

/* NULL selects the portable kernel. The policy was admitted by simd_supported(). */
static conv_kernel_t x86_kernel(const conv_job_t *frame, conv_work_t work, conv_simd_t policy, unsigned capabilities)
{
    if (policy == CONV_SIMD_PORTABLE) return NULL;
    if (policy != CONV_SIMD_SSSE3 && (capabilities & SIMD_AVX2))
        return use_avx2(frame, work, policy) ? avx2_kernel(frame->order, work.split) : NULL;
    if (frame->scale == 2 && (capabilities & SIMD_SSSE3)) return ssse3_kernel(frame->order, work.split);
    return NULL;
}
#endif

static conv_kernel_t choose_kernel(const conv_job_t *frame, conv_work_t work, conv_simd_t policy, unsigned capabilities)
{
#ifdef BLENT_X86_SIMD
    conv_kernel_t accelerated = x86_kernel(frame, work, policy, capabilities);
    if (accelerated) return accelerated;
#else
    (void)policy; (void)capabilities;
#endif
    if (frame->order == PIXEL_RGBA) return work.split ? convert_rgba_adaptive_job : convert_rgba_job;
    return work.split ? convert_adaptive_job : convert_job;
}

static conv_kernel_t select_kernel(const conv_job_t *frame, conv_work_t work, conv_simd_t policy)
{
    return choose_kernel(frame, work, policy, simd_capabilities());
}

static size_t row_work(const conv_job_t *frame, int cy)
{
    if (!row_is_dirty(frame->dirty, cy)) return 0;
    pixel_row_t span = row_span(frame, cy);
    size_t width = (size_t)(span.end - span.begin);
    int split = pixel_row_split(span);
    if (split)
        width -= (size_t)pixel_width(span.gap);
    if (split == 2)
        width -= (size_t)pixel_width(span.second);
    return width;
}

static conv_work_t measure_work(const conv_job_t *frame, conv_pool_t *pool)
{
    size_t *weights = NULL;
    if (pool && pool->count > 1 && frame->dirty && frame->cy1 <= CONV_WEIGHT_ROWS)
        weights = pool->cumulative;
    conv_work_t work = {.cumulative = weights};
    for (int cy = frame->cy0; cy < frame->cy1; cy++)
    {
        if (row_is_dirty(frame->dirty, cy))
        {
            work.rows++;
            size_t width = row_work(frame, cy);
            pixel_row_t row = row_span(frame, cy);
            work.width += width;
            work.split |= width != (size_t)(row.end - row.begin);
        }
        if (weights) weights[cy] = work.width;
    }
    return work;
}

static int work_limit(int limit, int rows, size_t width, int scale, int auto_full)
{
    size_t pixels = width * 2 * scale * scale;
    size_t count = (pixels + 262143) / 262144;
    /* T2679: keep up to four participants across dense native mode changes.
     * Partial damage, scaled modes and manual dispatch keep their work budget. */
    if (auto_full && scale == 1 && count > 1 && count < 4) count = 4;
    if (count > (size_t)rows) count = (size_t)rows;
    if (count > (size_t)limit) count = (size_t)limit;
    return (int)count;
}

void conv_pool_mode(conv_pool_t *pool, int width, int height, int scale)
{
    if (!pool->auto_limit) return;
    int rows = height / 2;
    int count = work_limit(pool->auto_limit, rows, (size_t)width * rows, scale, 1);
    if (count == pool->count) return;
    conv_pool_stop(pool);
    pool->shutdown = 0;
    conv_pool_start(pool, count);
}

/* Explicit NULL masks retain row-count dispatch for pool measurements and
 * callers supplying empty spans. Capture uses its per-buffer dirty history. */
static int job_count(const conv_pool_t *pool, const conv_job_t *frame, conv_work_t work)
{
    if (!frame->dirty) return pool->count;
    int auto_full = pool->auto_limit && work.width == (size_t)frame->ow * (frame->oh / 2);
    return work_limit(pool->count, work.rows, work.width, frame->scale, auto_full);
}

static void *conv_worker(void *arg) {
    conv_worker_arg_t *worker = arg;
    conv_pool_t *pool = worker->pool;
    int id = worker->id;
    for (;;) {
        pthread_mutex_lock(&pool->mutex);
        while (!worker->pending && !pool->shutdown)
            pthread_cond_wait(&worker->ready, &pool->mutex);
        if (pool->shutdown) { pthread_mutex_unlock(&pool->mutex); break; }
        worker->pending = 0;
        pthread_mutex_unlock(&pool->mutex);

        pool->kernel(&pool->jobs[id]);

        pthread_mutex_lock(&pool->mutex);
        if (--pool->active == 0)
            pthread_cond_signal(&pool->done);
        pthread_mutex_unlock(&pool->mutex);
    }
    return NULL;
}

void conv_pool_start(conv_pool_t *pool, int count) {
    pool->count = count < 1 ? 1 : count;
    if (pool->count > MAX_CONV_THREADS) pool->count = MAX_CONV_THREADS;
    /* Worker threads handle jobs 1..n-1; the caller runs job 0 itself. */
    for (int i = 1; i < pool->count; i++) {
        pool->workers[i].pool = pool;
        pool->workers[i].id = i;
        int error = pthread_cond_init(&pool->workers[i].ready, NULL);
        if (error == 0) {
            error = pthread_create(&pool->threads[i], NULL, conv_worker, &pool->workers[i]);
            if (error) pthread_cond_destroy(&pool->workers[i].ready);
        }
        if (error != 0) {
            fprintf(stderr, "[evdi-helper] Conversion worker unavailable: %s\n", strerror(error));
            pool->count = i;
            break;
        }
    }
    fprintf(stderr, "[evdi-helper] NV12 conversion using %d thread(s), simd=%s\n", pool->count,
            simd_tier(pool->simd, simd_capabilities()));
}

/* First inclusive prefix reaching target. A plateau belongs to the next job.
 * Taller modes still use bounded sequential partitioning without extra storage. */
static int cumulative_end(const size_t *weights, int begin, int end, size_t target)
{
    while (begin < end)
    {
        int mid = begin + (end - begin) / 2;
        if (weights[mid] < target)
            begin = mid + 1;
        else
            end = mid;
    }
    return begin + 1;
}

static int weighted_end(const conv_job_t *frame, int begin, size_t target, size_t *accumulated) {
    while (begin < frame->cy1 && *accumulated < target) {
        *accumulated += row_work(frame, begin);
        begin++;
    }
    return begin;
}

static void prepare_jobs(conv_pool_t *pool, const conv_job_t *frame, int count, conv_work_t work)
{
    int begin = frame->cy0;
    size_t accumulated = 0;
    for (int i = 0; i < count; i++)
    {
        pool->jobs[i] = *frame;
        pool->jobs[i].cy0 = begin;
        /* The last job inherits cy1, including trailing empty rows. */
        if (i == count - 1) break;
        if (frame->dirty)
        {
            size_t target = (work.width * (i + 1) + count - 1) / count;
            begin = work.cumulative
                ? cumulative_end(work.cumulative, frame->cy0, frame->cy1, target)
                : weighted_end(frame, begin, target, &accumulated);
        }
        else
            begin = frame->cy0 + (frame->cy1 - frame->cy0) * (i + 1) / count;
        pool->jobs[i].cy1 = begin;
    }
}

static void start_workers(conv_pool_t *pool, int count) {
    pthread_mutex_lock(&pool->mutex);
    pool->active = count - 1;
    for (int i = 1; i < count; i++) {
        pool->workers[i].pending = 1;
        pthread_cond_signal(&pool->workers[i].ready);
    }
    pthread_mutex_unlock(&pool->mutex);
}

static int job_geometry_valid(const conv_job_t *job)
{
    if (job->scale < 1 || job->scale > 4) return 0;
    if (job->ow < 2 || job->oh < 2 || ((job->ow | job->oh) & 1)) return 0;
    if (job->stride < (long long)job->ow * job->scale * 4) return 0;
    return job->oh <= INT_MAX / job->scale / job->stride;
}

static int job_valid(const conv_job_t *job)
{
    if (!pixel_order_valid(job->order) || !job_geometry_valid(job)) return 0;
    return job->cy0 >= 0 && job->cy0 <= job->cy1 && job->cy1 <= job->oh / 2;
}

int conv_pool_convert(conv_pool_t *pool, const conv_job_t *frame)
{
    if (!job_valid(frame))
    {
        pool->last_jobs = 0;
        return 0;
    }
    conv_work_t work = (frame->dirty || frame->spans) ? measure_work(frame, pool) : (conv_work_t){0};
    pool->kernel = select_kernel(frame, work, pool->simd);
    int count = job_count(pool, frame, work);
    pool->last_jobs = count;
    if (count == 0) return 1;
    if (count == 1)
    {
        pool->kernel(frame);
        return 1;
    }
    prepare_jobs(pool, frame, count, work);
    start_workers(pool, count);
    pool->kernel(&pool->jobs[0]);   /* caller does its own strip */
    pthread_mutex_lock(&pool->mutex);
    while (pool->active > 0)
        pthread_cond_wait(&pool->done, &pool->mutex);
    pthread_mutex_unlock(&pool->mutex);
    return 1;
}

void conv_pool_stop(conv_pool_t *pool)
{
    pthread_mutex_lock(&pool->mutex);
    pool->shutdown = 1;
    for (int i = 1; i < pool->count; i++) pthread_cond_signal(&pool->workers[i].ready);
    pthread_mutex_unlock(&pool->mutex);
    for (int i = 1; i < pool->count; i++)
    {
        if (pthread_join(pool->threads[i], NULL) != 0)
            _Exit(EXIT_FAILURE);
        pthread_cond_destroy(&pool->workers[i].ready);
    }
}

void conv_pool_destroy(conv_pool_t *pool) {
    conv_pool_stop(pool);
    pthread_cond_destroy(&pool->done);
    pthread_mutex_destroy(&pool->mutex);
}
