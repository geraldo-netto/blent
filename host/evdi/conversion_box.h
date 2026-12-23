#ifndef BLENT_CONVERSION_BOX_H
#define BLENT_CONVERSION_BOX_H
/* Private x86 box reducers. Scale two needs only SSSE3; scales three and four
 * use AVX2. Each load covers exactly two output pixels;
 * callers supply validated even spans. Sums fit before unsigned truncation. */
#include <immintrin.h>

__attribute__((target("ssse3"), always_inline)) static inline __m128i box_two(const unsigned char *row, int stride) {
    const __m128i order = _mm_setr_epi8(0,4,1,5,2,6,3,7,8,12,9,13,10,14,11,15);
    const __m128i ones = _mm_set1_epi8(1);
    __m128i a = _mm_maddubs_epi16(_mm_shuffle_epi8(_mm_loadu_si128((const __m128i *)row), order), ones);
    __m128i b = _mm_maddubs_epi16(_mm_shuffle_epi8(_mm_loadu_si128((const __m128i *)(row + stride)), order), ones);
    return _mm_packus_epi16(_mm_srli_epi16(_mm_add_epi16(a, b), 2), _mm_setzero_si128());
}

/* The last two loads overlap by eight bytes for scale three. Lanes
 * cover exactly six input pixels, even at the last unpadded row. */
__attribute__((target("avx2"), always_inline)) static inline __m256i
box_samples(const unsigned char *p, int scale)
{
    if (scale == 4)
        return _mm256_loadu_si256((const __m256i *)p);
    return _mm256_set_m128i(_mm_loadu_si128((const __m128i *)(p + 8)),
                            _mm_loadu_si128((const __m128i *)p));
}

__attribute__((target("avx2"), always_inline)) static inline __m128i
box_large(const unsigned char *row, int stride, int scale)
{
    const __m256i order = scale == 3 ?
        _mm256_setr_epi8(0,4,8,-1,1,5,9,-1,2,6,10,-1,3,7,11,-1,
                         4,8,12,-1,5,9,13,-1,6,10,14,-1,7,11,15,-1) :
        _mm256_setr_epi8(0,4,8,12,1,5,9,13,2,6,10,14,3,7,11,15,
                         0,4,8,12,1,5,9,13,2,6,10,14,3,7,11,15);
    __m256i pairs = _mm256_setzero_si256();
    for (int y = 0; y < scale; y++)
    {
        __m256i bytes = box_samples(row + (size_t)y * stride, scale);
        __m256i grouped = _mm256_shuffle_epi8(bytes, order);
        pairs = _mm256_add_epi16(pairs, _mm256_maddubs_epi16(grouped, _mm256_set1_epi8(1)));
    }
    __m256i sum = _mm256_madd_epi16(pairs, _mm256_set1_epi16(1));
    __m128i words = _mm_packus_epi32(_mm256_castsi256_si128(sum), _mm256_extracti128_si256(sum, 1));
    /* 7282 * 9 = 65536 + 2. At sums <= 2295 the extra fraction is
     * strictly below 1/9, so high-half multiplication floors exactly. */
    __m128i means = scale == 3 ? _mm_mulhi_epu16(words, _mm_set1_epi16(7282))
                               : _mm_srli_epi16(words, 4);
    return _mm_packus_epi16(means, _mm_setzero_si128());
}

__attribute__((target("avx2"), always_inline)) static inline void box_row(
        unsigned char *destination, const unsigned char *source, int stride, int width, int scale)
{
    for (int x = 0; x < width; x += 2)
    {
        const unsigned char *pixels = source + (size_t)x * scale * 4;
        __m128i pair = scale == 2 ? box_two(pixels, stride) : box_large(pixels, stride, scale);
        _mm_storel_epi64((__m128i *)(destination + x * 4), pair);
    }
}

__attribute__((target("ssse3"))) static void box_row_ssse3(
        unsigned char *destination, const unsigned char *source, int stride, int width)
{
    for (int x = 0; x < width; x += 2)
        _mm_storel_epi64((__m128i *)(destination + x * 4), box_two(source + (size_t)x * 8, stride));
}

/* Each instantiation compiles its row reducer and color arithmetic for one ISA. */
typedef void (*box_reduce_t)(unsigned char *destination, const unsigned char *source, int stride, int width);
__attribute__((target("avx2"))) static void box_row_avx2_two(unsigned char *d, const unsigned char *s, int stride, int width) { box_row(d, s, stride, width, 2); }
__attribute__((target("avx2"))) static void box_row_avx2_three(unsigned char *d, const unsigned char *s, int stride, int width) { box_row(d, s, stride, width, 3); }
__attribute__((target("avx2"))) static void box_row_avx2_four(unsigned char *d, const unsigned char *s, int stride, int width) { box_row(d, s, stride, width, 4); }

/* Two 128-pixel rows stay in L1 and reuse the exact unscaled color arithmetic.
 * Original output stride is retained, while the temporary source stride is fixed. */
static inline __attribute__((always_inline)) void convert_box_span(
        const conv_job_t *job, int cy, pixel_span_t span, int scale, int swap_rb, box_reduce_t reduce) {
    enum { TILE = 128, STRIDE = TILE * 4 };
    unsigned char pixels[STRIDE * 2];
    for (int x = span.begin; x < span.end; x += TILE) {
        int count = span.end - x;
        if (count > TILE) count = TILE;
        for (int row = 0; row < 2; row++) {
            const unsigned char *source = job->src + (size_t)(cy * 2 + row) * scale * job->stride + (size_t)x * scale * 4;
            reduce(pixels + row * STRIDE, source, job->stride, count);
        }
        conv_job_t reduced = {.src=pixels, .stride=STRIDE, .ow=job->ow,
            .ydst=job->ydst + (size_t)cy * 2 * job->ow + x,
            .uvdst=job->uvdst + (size_t)cy * job->ow + x};
        convert_native_span(&reduced, 0, (pixel_span_t){0, count}, swap_rb);
    }
}

static inline __attribute__((always_inline)) void convert_box_strip(
        const conv_job_t *job, int scale, int adaptive, int swap_rb, box_reduce_t reduce)
{
    for (int cy = job->cy0; cy < job->cy1; cy++)
    {
        if (!row_is_dirty(job->dirty, cy)) continue;
        pixel_row_t row = row_span(job, cy);
        int split = adaptive ? pixel_row_split(row) : 0;
        for (int part = 0; part <= split; part++) convert_box_span(job, cy, row_part(row, part, split), scale, swap_rb, reduce);
    }
}
#endif
