#pragma once
#include <errno.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <unistd.h>

#ifndef DAL_STORE_BASE
#define DAL_STORE_BASE "/home/bee/data"
#endif
#define DAL_SD_ROOT DAL_STORE_BASE "/sdcard"
#define DAL_EMMC_ROOT DAL_STORE_BASE "/emmc"
#define DAL_MIB (UINT64_C(1024) * 1024)

static inline bool dal_managed_storage(void)
{
    const char *mode = getenv("DAL_MANAGED_STORAGE");
    const char *override = getenv("DAL_DATA_DIR");
    return mode && !strcmp(mode, "1") && !(override && *override);
}

static inline bool dal_volume_matches(const char *root, const char *device)
{
    struct stat volume, block;
    return !lstat(root, &volume) && S_ISDIR(volume.st_mode) &&
           !stat(device, &block) && S_ISBLK(block.st_mode) &&
           volume.st_dev == block.st_rdev;
}

/* One data root for captures, housekeeping, EXP downloads and the ICD file list. */
static inline const char *dal_data_root(void)
{
    const char *root = getenv("DAL_DATA_DIR");
    return root && *root ? root : DAL_STORE_BASE;
}

/* Check the selected partition itself before opening any product. */
static inline unsigned dal_volume_state(const char *root, const char *device, uint64_t budget)
{
    struct statvfs fs;
    if (!dal_volume_matches(root, device) || statvfs(root, &fs) || !fs.f_frsize) return 2;
    if (fs.f_flag & ST_RDONLY) return 3;
    uint64_t needed = 100 * DAL_MIB + budget;
    return fs.f_favail && fs.f_bavail >= needed / fs.f_frsize + (needed % fs.f_frsize != 0) ? 1 : 4;
}

static inline unsigned dal_select_volume(uint64_t budget, const char **directory)
{
    if (!dal_managed_storage()) {
        *directory = dal_data_root();
        return 0;
    }
    unsigned sd = dal_volume_state(DAL_SD_ROOT, "/dev/mmcblk1p3", budget);
    if (sd == 1) *directory = DAL_SD_ROOT;
    else if (dal_volume_state(DAL_EMMC_ROOT, "/dev/mmcblk0p3", budget) == 1)
        *directory = DAL_EMMC_ROOT;
    else {
        *directory = NULL;
        return 5;
    }
    return sd;
}

static inline int dal_camera_directory(uint64_t budget, char *path, size_t capacity)
{
    const char *dir;
    dal_select_volume(budget, &dir);
    if (!dir || snprintf(path, capacity, "%s", dir) >= (int)capacity) return -1;
    return mkdir(path, 0755) && errno != EEXIST ? -1 : 0;
}

/* The public directory contains relative links, so both Linux installations
 * can rebuild the same view from the mounted volumes. Never replace a file. */
static inline int dal_product_link(const char *path, bool remove_link)
{
    if (!dal_managed_storage()) return 0;
    if (strncmp(path, DAL_STORE_BASE "/", sizeof(DAL_STORE_BASE)) != 0) return -1;
    const char *relative = path + sizeof(DAL_STORE_BASE);
    const char *name = strchr(relative, '/');
    if (!name || strchr(name + 1, '/') ||
        (strncmp(relative, "sdcard/", 7) && strncmp(relative, "emmc/", 5))) return -1;
    for (unsigned attempt = 0; attempt < 2; attempt++) {
        char alias[512], target[512];
        int n = attempt ? snprintf(alias, sizeof(alias), "%s/%.*s-%s", DAL_STORE_BASE,
                                   (int)(name-relative), relative, name+1) :
                          snprintf(alias, sizeof(alias), "%s/%s", DAL_STORE_BASE, name+1);
        if (n < 0 || (size_t)n >= sizeof(alias)) return -1;
        if (!remove_link) {
            if (!symlink(relative, alias)) return 0;
            if (errno != EEXIST) return -1;
        }
        ssize_t len = readlink(alias, target, sizeof(target));
        if (len == (ssize_t)strlen(relative) && !memcmp(target, relative, len))
            return remove_link ? unlink(alias) : 0;
    }
    return remove_link ? 0 : -1;
}

static inline unsigned dal_storage_status(void)
{
    const char *dir;
    return dal_select_volume(65536, &dir);
}

static inline unsigned dal_boot_medium(void)
{
    if (dal_volume_matches("/", "/dev/mmcblk0p2")) return 1;
    if (dal_volume_matches("/", "/dev/mmcblk1p2")) return 2;
    return 0;
}

static inline const char *dal_storage_text(unsigned status)
{
    static const char *const labels[] = {"legacy", "SD ready", "eMMC (SD offline)",
        "eMMC (SD read-only)", "eMMC (SD low space)", "no writable volume"};
    return status < sizeof(labels) / sizeof(labels[0]) ? labels[status] : "unknown";
}
