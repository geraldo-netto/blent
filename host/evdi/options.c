#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "options.h"

/* Decimal digits, preceded by one minus sign only where the range admits it. */
static int numeric_argument(const char *text, int negative, int *value)
{
    const char *digits = text + (negative && *text == '-');
    if (!*digits || digits[strspn(digits, "0123456789")])
        return 0;
    errno = 0;
    long number = strtol(text, NULL, 10);
    if (errno || number < INT_MIN || number > INT_MAX) return 0;
    *value = (int)number;
    return 1;
}

/* Native CLI boundary for the shared product FPS contract. The permanent
 * T1610 cross-language test checks these against blent_config's public limits. */
enum { HELPER_MIN_FPS = 10, HELPER_MAX_FPS = 90, HELPER_MAX_SCALE = 4,
       HELPER_MIN_IDLE_READ_MS = 100, HELPER_MAX_IDLE_READ_MS = 1000 };

static int set_bounded_option(int *target, const char *value, int low, int high)
{
    int number;
    if (!numeric_argument(value, low < 0, &number) || number < low || number > high)
        return -1;
    *target = number;
    return 1;
}

static int set_numeric_option(helper_options_t *options, const char *name, const char *value)
{
    if (!strcmp(name, "--card"))
        return set_bounded_option(&options->pinned_card, value, -1, INT_MAX);
    if (!strcmp(name, "--preferred-card"))
        return set_bounded_option(&options->preferred_card, value, -1, INT_MAX);
    if (!strcmp(name, "--scale"))
        return set_bounded_option(&options->scale, value, 1, HELPER_MAX_SCALE);
    if (!strcmp(name, "--fps"))
        return set_bounded_option(&options->fps, value, HELPER_MIN_FPS, HELPER_MAX_FPS);
    if (!strcmp(name, "--idle-read-max-ms"))
        return set_bounded_option(&options->idle_read_max_ms, value,
                                  HELPER_MIN_IDLE_READ_MS, HELPER_MAX_IDLE_READ_MS);
    return 0;
}

static int set_helper_option(helper_options_t *options, const char *name, const char *value)
{
    if (strcmp(name, "--edid") == 0)
        options->edid_path = value;
    else if (strcmp(name, "--capture-fifo") == 0)
        options->fifo_path = value;
    else if (strcmp(name, "--capture-socket-fd") == 0)
        return set_bounded_option(&options->socket_fd, value, 3, INT_MAX);
    else if (strcmp(name, "--capture-activity-fd") == 0)
        return set_bounded_option(&options->activity_fd, value, 3, INT_MAX);
    else if (strcmp(name, "--pipe-size-file") == 0)
        options->pipe_size_path = value;
    else if (strcmp(name, "--idle-control-file") == 0)
        options->idle_control_path = value;
    else if (strcmp(name, "--conversion-threads") == 0)
        return set_bounded_option(&options->conversion_threads, value, 0, MAX_CONV_THREADS);
    else
        return set_numeric_option(options, name, value);
    return 1;
}

/* Every option before position is followed by its value. */
static int option_repeated(char *argv[], int position)
{
    for (int i = 1; i < position; i += 2)
    {
        if (!strcmp(argv[i], argv[position])) return 1;
    }
    return 0;
}

helper_options_t parse_helper_options(int argc, char *argv[])
{
    helper_options_t options = {
        .pinned_card = -1,
        .preferred_card = -1,
        .fps = 60,
        .scale = 1,
        .idle_read_max_ms = HELPER_MAX_IDLE_READ_MS,
    };
    for (int i = 1; i < argc; i++)
    {
        if (i + 1 == argc)
        {
            options.invalid = 1;
            break;
        }
        int result = option_repeated(argv, i) ? -1 : set_helper_option(&options, argv[i], argv[i + 1]);
        if (result <= 0) options.invalid = 1;
        if (result) i++;
    }
    return options;
}

static int parse_helper_format(const char *value, int *normalize_rgba)
{
    if (!value || strcmp(value, "native") == 0)
    {
        *normalize_rgba = 0;
        return 1;
    }
    if (strcmp(value, "canonical") == 0)
    {
        *normalize_rgba = 1;
        return 1;
    }
    return 0;
}

static int parse_helper_simd(const char *value, conv_simd_t *simd)
{
    if (!value || strcmp(value, "auto") == 0)
        *simd = CONV_SIMD_AUTO;
    else if (strcmp(value, "portable") == 0)
        *simd = CONV_SIMD_PORTABLE;
    else if (strcmp(value, "avx2") == 0 && conv_simd_available(CONV_SIMD_AVX2))
        *simd = CONV_SIMD_AVX2;
    else if (strcmp(value, "ssse3") == 0 && conv_simd_available(CONV_SIMD_SSSE3))
        *simd = CONV_SIMD_SSSE3;
    else
        return 0;
    return 1;
}

int parse_helper_environment(helper_options_t *options, const char *format, const char *simd)
{
    if (!parse_helper_format(format, &options->normalize_rgba))
    {
        fprintf(stderr, "[evdi-helper] Invalid BLENT_CAPTURE_FORMAT; use native or canonical\n");
        return 0;
    }
    if (!parse_helper_simd(simd, &options->simd))
    {
        fprintf(stderr, "[evdi-helper] Invalid or unsupported BLENT_CONVERSION_SIMD; use auto, "
                        "portable, ssse3 or avx2\n");
        return 0;
    }
    return 1;
}

void print_helper_usage(const char *program)
{
    fprintf(stderr,
            "Usage: %s --edid <edid.bin> [--capture-fifo <path>] "
            "[--capture-socket-fd <3..%d>] [--capture-activity-fd <3..%d>] "
            "[--fps <%d-%d>] [--scale <1-%d>] [--card <-1..%d>] "
            "[--preferred-card <-1..%d>] [--pipe-size-file <path>] "
            "[--idle-control-file <path>] [--conversion-threads <0-%d>] "
            "[--idle-read-max-ms <%d-%d>]\n",
            program, INT_MAX, INT_MAX, HELPER_MIN_FPS, HELPER_MAX_FPS,
            HELPER_MAX_SCALE, INT_MAX, INT_MAX, MAX_CONV_THREADS,
            HELPER_MIN_IDLE_READ_MS, HELPER_MAX_IDLE_READ_MS);
}
