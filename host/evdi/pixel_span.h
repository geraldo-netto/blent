#ifndef BLENT_PIXEL_SPAN_H
#define BLENT_PIXEL_SPAN_H
/* Half-open pixel interval. Conversion spans use even output coordinates:
 * each interval contains complete 2x2 NV12 chroma blocks. No native OS types. */
typedef struct { int begin, end; } pixel_span_t;
/* The enclosing interval minus at most two known-clean gaps, largest first.
 * Dropping any further gaps can only add work. Coordinates are clipped/even. */
typedef struct { int begin, end; pixel_span_t gap, second; } pixel_row_t;

static inline int pixel_width(pixel_span_t span)
{
    return span.end - span.begin;
}

/* Return the number of skipped gaps. Amortize the extra loops over at
 * least half a row and never split for a gap shorter than 128 pixels. */
static inline int pixel_row_split(pixel_row_t row)
{
    int first = pixel_width(row.gap);
    if (first < 128)
        return 0;
    int second = pixel_width(row.second);
    int half = (row.end - row.begin) / 2;
    if (second >= 128 && first + second >= half)
        return 2;
    return first >= half;
}

/* Clip an unordered source interval without arithmetic on untrusted endpoints.
 * limit is a nonnegative dimension validated by the buffer owner. */
static inline pixel_span_t pixel_span_clipped(int begin, int end, int limit) {
    if (end < begin) { int swap = begin; begin = end; end = swap; }
    if (begin < 0) begin = 0;
    if (end > limit) end = limit;
    if (begin >= end) return (pixel_span_t){0};
    return (pixel_span_t){begin, end};
}
#endif
