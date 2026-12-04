#pragma once
#include <stdbool.h>
#include <stdint.h>
#include "services/sys_info_wire.h"

/* A distinct TM schema preserves empty sys_info GET. */
#define SELF_TEST_SCHEMA 2U
void self_test_request(bool start, uint8_t out[SYS_INFO_PAYLOAD_SIZE]);
void self_test_join(void);
