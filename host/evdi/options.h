#ifndef BLENT_EVDI_OPTIONS_H
#define BLENT_EVDI_OPTIONS_H

#include "conversion.h"

typedef struct {
    const char *edid_path;
    const char *fifo_path;
    const char *pipe_size_path;
    const char *idle_control_path;
    int socket_fd; /* zero means absent, otherwise at least 3 */
    int activity_fd;
    int pinned_card;
    int preferred_card;
    int conversion_threads; /* zero uses the affinity budget */
    int scale;
    int fps;
    int idle_read_max_ms;
    int normalize_rgba;
    conv_simd_t simd;
    int invalid;
} helper_options_t;

/* Path values borrow argv. Parsing neither opens nor adopts descriptors. */
helper_options_t parse_helper_options(int argc, char *argv[]);
int parse_helper_environment(helper_options_t *options, const char *format, const char *simd);
void print_helper_usage(const char *program);

#endif
