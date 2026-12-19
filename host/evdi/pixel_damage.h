#ifndef BLENT_PIXEL_DAMAGE_H
#define BLENT_PIXEL_DAMAGE_H
#include "pixel_span.h"
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

/* CPU-owned histories. Updating metadata never grants access to leased pixels.
 * Dimensions and backing storage are validated by the buffer owner. */
/* OR one bit range without revisiting every row of overlapping rectangles. */
static inline void pixel_damage_range(unsigned char *mask, int first, int end) {
    if (first >= end) return;
    int begin_byte = first / 8, last_byte = (end - 1) / 8;
    unsigned char left = (unsigned char)(0xFFu << (first & 7));
    unsigned char right = (unsigned char)(0xFFu >> (7 - ((end - 1) & 7)));
    if (begin_byte == last_byte) { mask[begin_byte] |= left & right; return; }
    mask[begin_byte] |= left;
    memset(mask + begin_byte + 1, 0xFF, (size_t)(last_byte - begin_byte - 1));
    mask[last_byte] |= right;
}

/* Normalize in source space before rounding. Wider arithmetic also handles
 * INT_MIN/INT_MAX damage reported outside a validated framebuffer. */
static inline pixel_span_t pixel_chroma_range(int begin, int end, int scale, int limit) {
    if (end < begin) { int swap = begin; begin = end; end = swap; }
    if (begin == end) return (pixel_span_t){0};
    int64_t first = begin, last = end, divisor = 2 * scale;
    if (first < 0) first = 0;
    if (last > (int64_t)limit * divisor) last = (int64_t)limit * divisor;
    if (first >= last) return (pixel_span_t){0};
    return (pixel_span_t){(int)(first / divisor), (int)((last + divisor - 1) / divisor)};
}

typedef struct
{
    pixel_span_t columns;
    pixel_span_t rows;
} pixel_damage_rect_t;

/* Project source coordinates into even luma columns and chroma row indices.
 * The caller supplies the dimensions of its already validated backing. */
static inline bool pixel_project_damage(pixel_damage_rect_t source, int scale, int width, int rows,
                                        pixel_damage_rect_t *result)
{
    if (scale < 1 || scale > 4)
        return false;
    pixel_span_t columns = pixel_chroma_range(source.columns.begin, source.columns.end, scale, width / 2);
    pixel_span_t projected_rows = pixel_chroma_range(source.rows.begin, source.rows.end, scale, rows);
    if (columns.begin == columns.end || projected_rows.begin == projected_rows.end)
        return false;
    *result = (pixel_damage_rect_t){.columns = {2 * columns.begin, 2 * columns.end}, .rows = projected_rows};
    return true;
}

static inline void retain_gap(pixel_row_t *row, pixel_span_t gap)
{
    if (pixel_width(gap) > pixel_width(row->gap))
    {
        row->second = row->gap;
        row->gap = gap;
    }
    else if (pixel_width(gap) > pixel_width(row->second))
        row->second = gap;
}

static inline void subtract_damage(pixel_row_t *row, pixel_span_t gap, pixel_span_t x)
{
    if (gap.begin == gap.end)
        return;
    if (x.end <= gap.begin || x.begin >= gap.end)
    {
        retain_gap(row, gap);
        return;
    }
    retain_gap(row, (pixel_span_t){gap.begin, x.begin});
    retain_gap(row, (pixel_span_t){x.end, gap.end});
}

static inline void pixel_row_merge(pixel_row_t *row, pixel_span_t x)
{
    /* A contained rectangle can still dirty pixels inside a retained gap. */
    if (row->gap.begin == row->gap.end && x.begin >= row->begin && x.end <= row->end)
        return;
    pixel_row_t merged = {.begin = row->begin, .end = row->end};
    subtract_damage(&merged, row->gap, x);
    subtract_damage(&merged, row->second, x);
    if (x.begin < row->begin)
    {
        retain_gap(&merged, (pixel_span_t){x.end, row->begin});
        merged.begin = x.begin;
    }
    if (x.end > row->end)
    {
        retain_gap(&merged, (pixel_span_t){row->end, x.begin});
        merged.end = x.end;
    }
    *row = merged;
}

/* Each byte covers up to eight clipped rows. A clean mask makes every
 * previous span in that group invalid, independent of the stored bytes. */
static inline void pixel_damage_merge(unsigned char *mask, pixel_row_t *spans, pixel_span_t rows, pixel_span_t x)
{
    if (!spans) return;
    pixel_row_t initial = {.begin = x.begin, .end = x.end};
    int cy = rows.begin;
    while (cy < rows.end)
    {
        unsigned dirty = mask[cy / 8];
        int next = (cy / 8 + 1) * 8;
        if (next > rows.end) next = rows.end;
        if (dirty == 0)
        {
            for (; cy < next; cy++)
                spans[cy] = initial;
        }
        else
        {
            for (; cy < next; cy++)
            {
                if (dirty & (1u << (cy % 8)))
                    pixel_row_merge(&spans[cy], x);
                else
                    spans[cy] = initial;
            }
        }
    }
}

static inline void pixel_damage_region(unsigned char *mask, pixel_row_t *spans,
                                        pixel_span_t rows, pixel_span_t x) {
    pixel_damage_merge(mask, spans, rows, x);
    pixel_damage_range(mask, rows.begin, rows.end);
}

/* Full invalidation supersedes earlier spans and both retained gaps. */
static inline void pixel_damage_full_spans(pixel_row_t *spans, int rows, int width)
{
    if (!spans) return;
    for (int row = 0; row < rows; row++)
        spans[row] = (pixel_row_t){.begin = 0, .end = width};
}
#endif
