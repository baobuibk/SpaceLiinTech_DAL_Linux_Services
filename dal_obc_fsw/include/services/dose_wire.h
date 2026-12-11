#pragma once
#include <stdint.h>

void dose_pack_config(uint8_t out[32], const uint32_t values[12]);
unsigned dose_wire_cfg(const uint8_t p[32], uint8_t out[32]);
unsigned dose_wire_ctl(const uint8_t p[8], uint32_t *run_id);
unsigned dose_wire_status(uint8_t out[32]);
