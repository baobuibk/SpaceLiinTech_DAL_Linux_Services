#include "dal_storage.h"
#include "hk_csv.h"
#include <assert.h>

static bool sd_low, emmc_low, sd_offline;
int __real_stat(const char *path, struct stat *st);
int __wrap_stat(const char *path, struct stat *st)
{
    if (!strcmp(path, "/dev/mmcblk1p3") || !strcmp(path, "/dev/mmcblk0p3")) {
        if (sd_offline && !strcmp(path, "/dev/mmcblk1p3")) return -1;
        if (__real_stat(DAL_STORE_BASE, st)) return -1;
        st->st_mode = S_IFBLK;
        st->st_rdev = st->st_dev;
        return 0;
    }
    return __real_stat(path, st);
}

int __wrap_statvfs(const char *path, struct statvfs *fs)
{
    assert(!strcmp(path, DAL_SD_ROOT) || !strcmp(path, DAL_EMMC_ROOT));
    bool low = !strcmp(path, DAL_SD_ROOT) ? sd_low : emmc_low;
    *fs = (struct statvfs){.f_frsize = 4096, .f_favail = 100,
                           .f_bavail = (low ? 100 : 600) * 256};
    return 0;
}

static void check_log(const char *name, const char *volume, const char *expected)
{
    char alias[256], backing[256], content[256] = "";
    snprintf(alias, sizeof(alias), "%s/%s", DAL_STORE_BASE, name);
    snprintf(backing, sizeof(backing), "%s/%s", volume, name);
    struct stat a, b;
    assert(!stat(alias, &a) && !stat(backing, &b) && a.st_ino == b.st_ino);
    FILE *log = fopen(alias, "r");
    assert(log && fread(content, 1, sizeof(content)-1, log) && !fclose(log));
    assert(!strcmp(content, expected));
    assert(!dal_product_link(backing, true) && access(alias,F_OK) && !unlink(backing));
}

int main(void)
{
    char tmp[] = "/tmp/dal-storage-XXXXXX";
    assert(mkdtemp(tmp) && !chdir(tmp));
    assert(!mkdir(DAL_STORE_BASE, 0700) && !mkdir(DAL_SD_ROOT, 0700) && !mkdir(DAL_EMMC_ROOT, 0700));
    setenv("DAL_MANAGED_STORAGE", "1", 1);
    unsetenv("DAL_DATA_DIR");
    HkCsv csv;
    hk_csv_init(&csv, dal_data_root(), "HK0", 1);
    assert(!hk_csv_append(&csv, "time,value", 1, "first"));
    sd_low = true;
    assert(dal_storage_status() == 4);
    assert(!hk_csv_append(&csv, "time,value", 2, "fallback"));
    emmc_low = true;
    assert(dal_storage_status() == 5 && hk_csv_append(&csv, "time,value", 3, "blocked") < 0);
    emmc_low = sd_low = false;
    sd_offline = true;
    assert(dal_storage_status() == 2);
    sd_offline = false;
    assert(dal_storage_status() == 1 && !hk_csv_append(&csv, "time,value", 4, "again"));
    hk_csv_close(&csv);
    check_log("HK0_19700101.csv", DAL_SD_ROOT, "time,value\n1,first\n4,again\n");
    check_log("HK0E_19700101.csv", DAL_EMMC_ROOT, "time,value\n2,fallback\n");
    assert(!rmdir(DAL_SD_ROOT) && !rmdir(DAL_EMMC_ROOT));
    assert(!rmdir(DAL_STORE_BASE) && !chdir("/") && !rmdir(tmp));
}
