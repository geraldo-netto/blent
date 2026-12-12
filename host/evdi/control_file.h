#ifndef BLENT_CONTROL_FILE_H
#define BLENT_CONTROL_FILE_H

#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

/* The caller retains the original descriptor through the comparison. A negative
 * descriptor allows the initial file. Neither the path nor the buffer escapes. */
static inline int control_file_changed(int original_fd, const struct stat *current)
{
    if (original_fd < 0)
        return 1;
    struct stat original;
    if (fstat(original_fd, &original) != 0)
        return 0;
    return original.st_dev != current->st_dev || original.st_ino != current->st_ino;
}

static inline int control_file_allowed(const struct stat *info, mode_t forbidden, int original_fd)
{
    return S_ISREG(info->st_mode) && info->st_uid == geteuid() &&
           !(info->st_mode & forbidden) && control_file_changed(original_fd, info);
}

/* Read at most capacity bytes from the descriptor we checked. This call owns
 * that descriptor until close on every admitted path. The destination is borrowed. */
static inline ssize_t read_owned_control(const char *path, char *bytes, size_t capacity,
                                         mode_t forbidden, int original_fd)
{
    if (!path)
        return -1;
    int file = open(path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC);
    if (file < 0)
        return -1;
    struct stat info;
    ssize_t count = -1;
    if (fstat(file, &info) == 0 && control_file_allowed(&info, forbidden, original_fd))
        count = read(file, bytes, capacity);
    close(file);
    return count;
}

#endif
