#pragma once
#include <stddef.h>
#include <stdint.h>

/* Native uvc_ctl/uvc_stat, bounded asynchronous MIPI route/capture helper. */
int mipi_job_request(uint8_t operation, uint8_t board, uint8_t sensor, uint32_t id);
uint16_t mipi_job_summary(void);
int mipi_job_status(uint32_t id, uint8_t out[200], size_t *length);
void mipi_job_stop(void);
