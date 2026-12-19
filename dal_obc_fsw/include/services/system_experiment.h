#pragma once
#include <stdbool.h>
#include <stdint.h>

/* OBC-owned experiment objects in the native 02/01 and 02/02 envelopes. */
bool system_experiment_cfg(const uint8_t request[32], uint8_t reply[32]);
bool system_experiment_ctl(const uint8_t request[8]);
bool system_experiment_owned(void);
bool system_commission_owned(void);
bool system_experiment_internal(void);
void system_experiment_shutdown(void);
