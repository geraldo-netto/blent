/* T2945: conv_pool_convert() rejects a job outside its geometry contract and
 * reports it. Every borrowed pointer addresses an inaccessible page, so a
 * rejection that reads a mask or pixel, or writes output, faults. */
#include <sys/mman.h>

enum { T2945_W = 8, T2945_H = 8, T2945_SCALE = 2, T2945_STRIDE = T2945_W * T2945_SCALE * 4 };

static conv_job_t t2945_job(unsigned char *guard)
{
    return (conv_job_t){.src = guard, .ydst = guard, .uvdst = guard, .stride = T2945_STRIDE,
        .ow = T2945_W, .oh = T2945_H, .scale = T2945_SCALE, .cy1 = T2945_H / 2,
        .dirty = guard, .spans = (const pixel_row_t *)(void *)guard, .order = PIXEL_BGRA};
}

static void t2945_rejected(conv_pool_t *pool, const conv_job_t *job)
{
    pool->last_jobs = 77;
    assert(!conv_pool_convert(pool, job) && "T2945: invalid job must be reported as rejected");
    assert(pool->last_jobs == 0 && "T2945: rejection must not dispatch work");
}

typedef struct { size_t field; const int *values; size_t count; } t2945_field_t;
#define T2945_FIELD(name, values) {offsetof(conv_job_t, name), values, sizeof(values) / sizeof(*(values))}

/* Each explicit invalid value changes one member of an otherwise valid job. */
static void t2945_boundaries(conv_pool_t *pool, unsigned char *guard)
{
    static const int scales[] = {INT_MIN, -1, 0, 5, INT_MAX};
    static const int widths[] = {INT_MIN, -2, 0, 1, 7, 10, INT_MAX - 1, INT_MAX};
    static const int heights[] = {INT_MIN, -2, 0, 1, 7, INT_MAX - 1, INT_MAX};
    static const int strides[] = {INT_MIN, -T2945_STRIDE, 0, T2945_W * 4, T2945_STRIDE - 1};
    static const int begins[] = {INT_MIN, -1, T2945_H / 2 + 1, INT_MAX};
    static const int ends[] = {INT_MIN, -1, T2945_H / 2 + 1, INT_MAX};
    static const int orders[] = {INT_MIN, -1, PIXEL_RGBA + 1, INT_MAX};
    static const t2945_field_t fields[] = {
        T2945_FIELD(scale, scales), T2945_FIELD(ow, widths), T2945_FIELD(oh, heights),
        T2945_FIELD(stride, strides), T2945_FIELD(cy0, begins), T2945_FIELD(cy1, ends),
        T2945_FIELD(order, orders),
    };
    for (size_t f = 0; f < sizeof(fields) / sizeof(*fields); f++)
    {
        for (size_t i = 0; i < fields[f].count; i++)
        {
            conv_job_t job = t2945_job(guard);
            memcpy((char *)&job + fields[f].field, &fields[f].values[i], sizeof(int));
            t2945_rejected(pool, &job);
        }
    }
}

/* Independent statement of the contract in 128-bit arithmetic. */
static int t2945_source_valid(const conv_job_t *job)
{
    __int128 row = (__int128)job->ow * job->scale * 4;
    __int128 bytes = (__int128)job->oh * job->scale * job->stride;
    return job->scale >= 1 && job->scale <= 4 && row <= job->stride && bytes <= INT_MAX;
}

static int t2945_output_valid(const conv_job_t *job)
{
    int even = job->ow % 2 == 0 && job->oh % 2 == 0;
    return even && job->ow > 0 && job->oh > 0;
}

static int t2945_valid(const conv_job_t *job)
{
    int rows = 0 <= job->cy0 && job->cy0 <= job->cy1 && job->cy1 <= job->oh / 2;
    return rows && t2945_source_valid(job) && t2945_output_valid(job);
}

static int t2945_pick(unsigned *seed)
{
    static const int edges[] = {INT_MIN, INT_MIN + 1, -4, -1, 0, 1, 2, 3, 4, 5, 6, 8, 16, 31, 32, 64,
        4096, 16384, 46340, 65536, INT_MAX / 4, INT_MAX - 1, INT_MAX};
    *seed = *seed * 1664525u + 1013904223u;
    return edges[(*seed >> 16) % (sizeof(edges) / sizeof(*edges))];
}

/* Valid samples use an all-clean mask: acceptance is observed without needing
 * storage for the largest legal geometries. */
static void t2945_fuzz(conv_pool_t *pool, unsigned char *guard)
{
    static unsigned char clean[65536 / 16]; /* Largest legal edge height is 65536. */
    unsigned seed = 2945;
    int accepted = 0;
    for (int i = 0; i < 65536; i++)
    {
        conv_job_t job = t2945_job(guard);
        job.scale = t2945_pick(&seed) % 6; job.stride = t2945_pick(&seed);
        job.ow = t2945_pick(&seed); job.oh = t2945_pick(&seed);
        job.cy0 = t2945_pick(&seed) % 4; job.cy1 = t2945_pick(&seed);
        if (!t2945_valid(&job)) { t2945_rejected(pool, &job); continue; }
        job.dirty = clean;
        assert(conv_pool_convert(pool, &job) && "T2945: valid job must be accepted");
        accepted++;
    }
    assert(accepted > 20 && "T2945: fuzz must also reach valid geometry");
}

/* The exact stride bound is accepted, converts, and reports success. */
static void t2945_exact_bounds(conv_pool_t *pool)
{
    unsigned char source[T2945_STRIDE * T2945_H * T2945_SCALE], output[T2945_W * T2945_H * 3 / 2];
    memset(source, 0, sizeof(source)); memset(output, 0xA5, sizeof(output));
    conv_job_t job = t2945_job(source);
    job.ydst = output; job.uvdst = output + T2945_W * T2945_H; job.dirty = NULL; job.spans = NULL;
    assert(conv_pool_convert(pool, &job));
    for (size_t i = 0; i < sizeof(output); i++) assert(output[i] == (i < T2945_W * T2945_H ? 16 : 128));
}

static void t2945_suite(void)
{
    conv_pool_t pool = CONV_POOL_INITIALIZER;
    conv_pool_start(&pool, 2);
    unsigned char *guard = mmap(NULL, 65536, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    assert(guard != MAP_FAILED);
    t2945_boundaries(&pool, guard);
    t2945_fuzz(&pool, guard);
    t2945_exact_bounds(&pool);
    assert(munmap(guard, 65536) == 0);
    conv_pool_destroy(&pool);
}
