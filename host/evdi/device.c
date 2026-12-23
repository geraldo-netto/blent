#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <unistd.h>

#include "device.h"
#include "monotonic.h"

static int choose_card_after(const char *name, int after, int found)
{
    const char *digits = name + 4;
    char *end = NULL;
    long card = strtol(digits, &end, 10);
    if (end != digits && *end == '\0' && card > after && card <= INT_MAX
            && (found < 0 || card < found))
{
        found = (int)card;
    }    return found;
}

static int find_card_after(const char *drm_path, int after, int found)
{
    DIR *drm_dir = opendir(drm_path);
    if (!drm_dir) return found;

    struct dirent *drm_entry;
    while ((drm_entry = readdir(drm_dir)) != NULL)
    {
        if (strncmp(drm_entry->d_name, "card", 4) != 0)
            continue;
        found = choose_card_after(drm_entry->d_name, after, found);
    }
    closedir(drm_dir);
    return found;
}

static int find_evdi_device_after(const char *root, int after)
{
    DIR *dir = opendir(root);
    if (!dir) return -1;

    struct dirent *entry;
    int found = -1;
    while ((entry = readdir(dir)) != NULL)
    {
        if (strncmp(entry->d_name, "evdi.", 5) != 0)
            continue;

        char drm_path[4096];
        snprintf(drm_path, sizeof(drm_path), "%s/%s/drm", root, entry->d_name);

        found = find_card_after(drm_path, after, found);
    }
    closedir(dir);
    return found;
}

static int find_evdi_device_in(const char *root)
{
    return find_evdi_device_after(root, -1);
}

static int connector_status_connected(const char *path, const char *name)
{
    int connected = 0;
    char status_path[8192];
    snprintf(status_path, sizeof(status_path), "%s/%s/status", path, name);
    FILE *status = fopen(status_path, "r");
    if (status)
{
        char value[32] = {0};
        if (fgets(value, sizeof(value), status) && strcmp(value, "connected\n") == 0) connected = 1;
        fclose(status);
    }    return connected;
}

static int directory_has_connected_output(const char *path)
{
    DIR *connectors = opendir(path);
    if (!connectors) return 0;
    int connected = 0;
    struct dirent *connector;
    while ((connector = readdir(connectors)) != NULL)
    {
        if (strncmp(connector->d_name, "card", 4) != 0 || !strchr(connector->d_name, '-')) continue;
        if (connector_status_connected(path, connector->d_name)) connected = 1;
    }
    closedir(connectors);
    return connected;
}

static int card_connected_in(const char *root, int card)
{
    DIR *devices = opendir(root);
    if (!devices) return 0;
    int connected = 0;
    struct dirent *device;
    while (!connected && (device = readdir(devices)) != NULL)
    {
        if (strncmp(device->d_name, "evdi.", 5) != 0) continue;
        char path[4096];
        snprintf(path, sizeof(path), "%s/%s/drm/card%d", root, device->d_name, card);
        connected = directory_has_connected_output(path);
    }
    closedir(devices);
    return connected;
}

static int claim_card(const char *root, int card, evdi_handle handle)
{
    /* The inode lease lasts until evdi_close. The connector may have
       changed during the potentially slow library open. */
    return flock(evdi_get_event_ready(handle), LOCK_EX | LOCK_NB) == 0 &&
           !card_connected_in(root, card);
}

static evdi_handle open_card_in(const char *root, int card, int *index, long long searching)
{
    *index = card;
    if (card_connected_in(root, card))
        return EVDI_INVALID_HANDLE;

    fprintf(stderr, "[evdi-helper] startup card%d discovery_us=%lld\n", card, monotonic_us() - searching);
    long long opening = monotonic_us();
    evdi_handle handle = evdi_open(card);
    fprintf(stderr, "[evdi-helper] startup card%d open_us=%lld\n", card, monotonic_us() - opening);
    if (handle == EVDI_INVALID_HANDLE)
        return EVDI_INVALID_HANDLE;

    long long claiming = monotonic_us();
    int acquired = claim_card(root, card, handle);
    fprintf(stderr, "[evdi-helper] startup card%d lease_us=%lld acquired=%d\n",
            card, monotonic_us() - claiming, acquired);
    if (acquired)
        return handle;

    evdi_close(handle);
    return EVDI_INVALID_HANDLE;
}

static evdi_handle open_available_device_in(const char *root, int tried, int *index)
{
    long long searching = monotonic_us();
    for (int card = find_evdi_device_in(root); card >= 0; card = find_evdi_device_after(root, card))
    {
        if (card == tried)
            continue;
        evdi_handle handle = open_card_in(root, card, index, searching);
        searching = monotonic_us();
        if (handle != EVDI_INVALID_HANDLE)
            return handle;
    }
    return EVDI_INVALID_HANDLE;
}

/* A strict pin never falls back. A preference is tried once per scan. */
static evdi_handle open_session_device_in(const char *root, int pinned, int preferred, int *index)
{
    long long searching = monotonic_us();
    if (pinned >= 0)
        return open_card_in(root, pinned, index, searching);

    int tried = -1;
    if (preferred >= 0 && find_evdi_device_after(root, preferred - 1) == preferred)
    {
        evdi_handle handle = open_card_in(root, preferred, index, searching);
        if (handle != EVDI_INVALID_HANDLE)
            return handle;
        tried = preferred;
    }
    return open_available_device_in(root, tried, index);
}

static bool process_blocks_add(const char *root, const char *pid)
{
    char path[PATH_MAX], name[32];
    int length = snprintf(path, sizeof(path), "%s/%s/comm", root, pid);
    if (length < 0 || (size_t)length >= sizeof(path)) return true;
    FILE *file = fopen(path, "re");
    if (!file) return errno != ENOENT;
    errno = 0;
    bool read_name = fgets(name, sizeof(name), file) != NULL;
    int failure = errno;
    fclose(file);
    /* ESRCH: the process exited after the open, so it cannot block. */
    if (!read_name) return failure != ESRCH;
    name[strcspn(name, "\n")] = 0;
    return !strcmp(name, "Xwayland") || !strcmp(name, "Xorg") ||
           !strcmp(name, "X") || !strcmp(name, "Xorg.wrap");
}

static bool hot_add_blocked(const char *root)
{
    DIR *processes = opendir(root);
    if (!processes) return true;
    bool blocked = true;
    for (;;) {
        errno = 0;
        struct dirent *entry = readdir(processes);
        if (!entry) {
            blocked = errno != 0;
            break;
        }
        const char *pid = entry->d_name;
        if (pid[strspn(pid, "0123456789")] != 0) continue;
        if (process_blocks_add(root, pid)) break;
    }
    closedir(processes);
    return blocked;
}

static int request_evdi_device(const char *processes)
{
    if (Xorg_running() || hot_add_blocked(processes))
    {
        fprintf(stderr, "[evdi-helper] No free pre-created EVDI device; refusing DRM hot-add with Xorg, Xwayland or unknown server status.\n"
                        "[evdi-helper] Increase evdi initial_device_count in your boot configuration and reboot.\n");
        return 0;
    }
    int written = evdi_add_device();
    if (written <= 0)
    {
        fprintf(stderr, "[evdi-helper] Failed to add EVDI device (result=%d); check module and sysfs permissions with blent doctor\n", written);
        return 0;
    }
    return 1;
}

/* The deadline bounds elapsed time. An attempt that began before it can still
 * overrun by its own duration: evdi_open cannot be interrupted. */
static evdi_handle wait_for_available_device(const char *root, int timeout_ms,
                                             const atomic_int *running, int *index)
{
    const long long deadline = monotonic_ms() + timeout_ms;
    while (*running && monotonic_ms() < deadline)
    {
        evdi_handle handle = open_available_device_in(root, -1, index);
        if (handle != EVDI_INVALID_HANDLE) return handle;
        long long remaining = deadline - monotonic_ms();
        if (remaining > 0) usleep((useconds_t)(remaining < 100 ? remaining : 100) * 1000);
    }
    return EVDI_INVALID_HANDLE;
}

evdi_handle acquire_capture_device_in(const char *root, int pinned, int preferred,
                                     const atomic_int *running, int *index)
{
    /* Reuse an existing EVDI device if one is free (e.g. from a previous
       run) — adding a new DRM card on every restart floods the compositor
       with display hotplug events. */
    evdi_handle handle = open_session_device_in(root, pinned, preferred, index);
    if (handle != EVDI_INVALID_HANDLE)
    {
        fprintf(stderr, "[evdi-helper] Reusing EVDI device /dev/dri/card%d\n", (*index));
    }

    if (handle == EVDI_INVALID_HANDLE)
    {
        if (pinned >= 0)
        {
            fprintf(stderr, "[evdi-helper] Assigned card%d is unavailable; refusing another slot's card\n", pinned);
            return EVDI_INVALID_HANDLE;
        }
        fprintf(stderr, "[evdi-helper] Creating EVDI device...\n");
        if (!request_evdi_device("/proc")) return EVDI_INVALID_HANDLE;

        fprintf(stderr, "[evdi-helper] Waiting for EVDI device...\n");
        handle = wait_for_available_device(root, 5000, running, index);
        if (handle == EVDI_INVALID_HANDLE)
        {
            fprintf(stderr, "[evdi-helper] No free EVDI device appeared within timeout.\n"
                            "[evdi-helper] Check module availability and configured device capacity.\n"
                            "[evdi-helper] Use scripts/setup-evdi.sh for guarded setup that preserves existing configuration.\n"
                            "[evdi-helper] Keep the live module loaded. If adding fails, reboot after checking evdi-dkms; see docs/installation.md.\n");
            return EVDI_INVALID_HANDLE;
        }
        fprintf(stderr, "[evdi-helper] Found EVDI device at /dev/dri/card%d\n", (*index));
    }
    return handle;
}
