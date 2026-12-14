/*
 * hk_csv.c - Daily-rotating CSV logger
 */

#include "dal_storage.h"
#include "hk_csv.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <unistd.h>
#include <pthread.h>
#include <sys/stat.h>

static pthread_mutex_t interval_lock = PTHREAD_MUTEX_INITIALIZER;
static uint32_t intervals[] = {HK_DEFAULT_INTERVAL_S, HK_DEFAULT_INTERVAL_S};

uint32_t hk_log_interval(enum hk_log log)
{
    pthread_mutex_lock(&interval_lock);
    uint32_t seconds = intervals[log];
    pthread_mutex_unlock(&interval_lock);
    return seconds;
}

void hk_log_configure(uint32_t obc, uint32_t exp, uint32_t applied[2])
{
    pthread_mutex_lock(&interval_lock);
    if (obc) intervals[HK_LOG_OBC] = obc;
    if (exp) intervals[HK_LOG_EXP] = exp;
    applied[0] = intervals[HK_LOG_OBC];
    applied[1] = intervals[HK_LOG_EXP];
    pthread_mutex_unlock(&interval_lock);
}

uint32_t hk_csv_seconds_remaining(const HkCsv *csv, time_t now)
{
    if (!csv->last_sample_ts || now < csv->last_sample_ts) return 0;
    uint64_t elapsed = (uint64_t)(now - csv->last_sample_ts);
    return elapsed < csv->min_interval_s ? csv->min_interval_s - elapsed : 0;
}

static int ensure_dir(const char *dir)
{
    struct stat st;
    if (stat(dir, &st) == 0)
        return S_ISDIR(st.st_mode) ? 0 : -1;

    char tmp[400];
    snprintf(tmp, sizeof(tmp), "%s", dir);
    for (char *p = tmp + 1; *p; p++) {
        if (*p == '/') {
            *p = '\0';
            mkdir(tmp, 0755);
            *p = '/';
        }
    }
    return (mkdir(tmp, 0755) == 0 || errno == EEXIST) ? 0 : -1;
}

void hk_csv_init(HkCsv *csv, const char *base_dir, const char *prefix,
                 uint32_t min_interval_s)
{
    memset(csv, 0, sizeof(*csv));
    snprintf(csv->base_dir, sizeof(csv->base_dir), "%s", base_dir);
    snprintf(csv->prefix, sizeof(csv->prefix), "%s", prefix);
    csv->min_interval_s = min_interval_s;
}

int hk_csv_day_dir(const char *base_dir, time_t ts, char *out, size_t out_sz)
{
    struct tm tmv;
    gmtime_r(&ts, &tmv);

    char date_str[9];
    if (strftime(date_str, sizeof(date_str), "%Y%m%d", &tmv) != 8)
        return -1;

    snprintf(out, out_sz, "%s/%s", base_dir, date_str);
    return ensure_dir(out);
}

static int rotate_if_needed(HkCsv *csv, time_t ts, const char *header_line)
{
    struct tm tmv;
    gmtime_r(&ts, &tmv);

    char date_str[9];
    if (strftime(date_str, sizeof(date_str), "%Y%m%d", &tmv) != 8)
        return -1;

    if (csv->fp && strcmp(date_str, csv->cur_date) == 0)
        return 0;

    if (csv->fp) {
        fclose(csv->fp);
        csv->fp = NULL;
    }

    char path[512];
    if (ensure_dir(csv->base_dir) < 0)
        return -1;

    snprintf(path, sizeof(path), "%s/%s%s_%s.csv", csv->base_dir, csv->prefix,
             !strcmp(csv->base_dir, DAL_EMMC_ROOT) ? "E" : "", date_str);

    struct stat existing;
    bool need_header = stat(path, &existing) || !existing.st_size;

    csv->fp = fopen(path, "a");
    if (!csv->fp)
        return -1;

    if (dal_product_link(path, false)) { hk_csv_close(csv); return -1; }
    setvbuf(csv->fp, NULL, _IOLBF, 0);

    if (need_header && (fprintf(csv->fp, "%s\n", header_line) < 0 || fflush(csv->fp))) {
        hk_csv_close(csv);
        return -1;
    }

    snprintf(csv->cur_date, sizeof(csv->cur_date), "%s", date_str);
    return 0;
}

static int append_row(HkCsv *csv, const char *header_line, time_t ts, const char *row_fields)
{
    if (rotate_if_needed(csv, ts, header_line) < 0)
        return -1;

    if (fprintf(csv->fp, "%ld,%s\n", (long)ts, row_fields) < 0 || fflush(csv->fp) != 0)
        return -1;
    csv->last_sample_ts = ts;
    return 0;
}

int hk_csv_append(HkCsv *csv, const char *header_line, time_t ts, const char *row_fields)
{
    if (hk_csv_seconds_remaining(csv, ts)) return 0;
    if (dal_managed_storage()) {
        const char *directory;
        dal_select_volume(65536, &directory);
        if (!directory) { hk_csv_close(csv); return -1; }
        if (strcmp(csv->base_dir, directory)) {
            hk_csv_close(csv);
            snprintf(csv->base_dir, sizeof(csv->base_dir), "%s", directory);
        }
    }
    int result = append_row(csv, header_line, ts, row_fields);
    if (dal_managed_storage() && csv->fp && !result)
        result = fsync(fileno(csv->fp));
    if (result) hk_csv_close(csv);
    return result;
}

void hk_csv_close(HkCsv *csv)
{
    if (csv->fp) {
        fclose(csv->fp);
        csv->fp = NULL;
    }
}
