#pragma once
#include <stdbool.h>
#include <time.h>

/* UTC MMDDHHMMSS, ten ASCII bytes plus the terminator. */
static inline bool capture_stamp(time_t when, char stamp[11])
{
    struct tm utc;
    return when != (time_t)-1 && gmtime_r(&when, &utc) &&
           strftime(stamp, 11, "%m%d%H%M%S", &utc) == 10;
}
