#pragma once
#include <stdint.h>

/* Device 04 native FLD records. Return zero on success or a protocol error. */
unsigned flow_wire_cfg(const uint8_t request[32], uint8_t reply[32]);
unsigned flow_wire_ctl(const uint8_t request[8]);
void flow_wire_summary(uint8_t summary[2], int allow_uart);
