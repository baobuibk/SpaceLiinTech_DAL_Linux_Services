#pragma once
#include <stdbool.h>
#include <stdint.h>

/* Link indications only. Data consumers still enforce their own deadlines. */
enum { EXP_LINK_TIMEOUT_MS = 10000, EXP_LINK_MISSES = 5 };
typedef struct {
    uint64_t last_good_ms;
    unsigned misses;
} ExpLinkWatch;

static inline void exp_link_observe(ExpLinkWatch *watch, bool fresh, uint64_t now)
{
    if (fresh) {
        watch->last_good_ms = now;
        watch->misses = 0;
    } else if (watch->misses < EXP_LINK_MISSES) {
        watch->misses++;
    }
}

static inline bool exp_link_lost(const ExpLinkWatch *watch, uint64_t now)
{
    return watch->misses >= EXP_LINK_MISSES && now >= watch->last_good_ms &&
           now - watch->last_good_ms >= EXP_LINK_TIMEOUT_MS;
}
