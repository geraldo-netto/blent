#ifndef BLENT_GPU_OPTIONS_H
#define BLENT_GPU_OPTIONS_H
#include <stdint.h>
#include <stddef.h>
#include "../evdi/edid_extent.h"
typedef struct {
    const char *connector, *device;
    unsigned width, height, scale, fps, quality, bitrate, limit;
    int pattern;
} gpu_options;
typedef struct { int width, height, xhot, yhot; } gpu_cursor_shape;
int gpu_cursor_intersects(int x, int y, int width, int height,
    int pointer_x, int pointer_y, const gpu_cursor_shape *shape);
void gpu_require(int condition, const char *operation);
uint64_t gpu_now_ns(void);
gpu_options gpu_parse(int argc, char **argv);
int gpu_edid_valid(const unsigned char *bytes, size_t length);
int gpu_same_render_node(uint64_t producer, uint64_t consumer);
int gpu_identity_transform(const int32_t matrix[9]);
uint64_t gpu_capture_deadline(uint64_t previous, unsigned fps, int dirty);
int gpu_intersects(int x, int y, int width, int height, int rx, int ry, int rw, int rh);
int gpu_refresh_due(int64_t previous, int64_t now);
#endif
