#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <unistd.h>

#include "edid.h"

static FILE *open_edid_file(const char *path)
{
    /* Do not wait for a FIFO writer before discovering it cannot be sought. */
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) return NULL;
    struct stat info;
    if (fstat(fd, &info) != 0 || !S_ISREG(info.st_mode))
    {
        close(fd);
        return NULL;
    }
    FILE *file = fdopen(fd, "rb");
    if (!file) close(fd);
    return file;
}

unsigned char *read_edid_file(const char *edid_path, long *size)
{
    FILE *f = open_edid_file(edid_path);
    if (!f)
    {
        fprintf(stderr, "[evdi-helper] Failed to open EDID file: %s\n", edid_path);
        return NULL;
    }
    fseek(f, 0, SEEK_END);
    long edid_size = ftell(f);
    if (edid_size <= 0 || edid_size > EDID_MAX_BYTES)
    {
        fprintf(stderr, "[evdi-helper] Invalid EDID size: %ld\n", edid_size);
        fclose(f);
        return NULL;
    }
    fseek(f, 0, SEEK_SET);
    unsigned char *edid = malloc((size_t)edid_size);
    if (!edid)
    {
        fprintf(stderr, "[evdi-helper] Failed to allocate EDID buffer\n");
        fclose(f);
        return NULL;
    }
    size_t read_bytes = fread(edid, 1, (size_t)edid_size, f);
    fclose(f);
    if ((long)read_bytes != edid_size)
    {
        fprintf(stderr, "[evdi-helper] EDID read error: got %zu of %ld bytes\n", read_bytes, edid_size);
        free(edid);
        return NULL;
    }
    if (!edid_structurally_valid(edid, read_bytes))
    {
        fprintf(stderr, "[evdi-helper] Invalid EDID header, block count or checksum: %s\n", edid_path);
        free(edid);
        return NULL;
    }

    *size = edid_size;
    return edid;
}
