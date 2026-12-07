#pragma once

/* sys_info TM: 12-byte header followed by three 28-byte board records. */
#define SYS_INFO_SCHEMA 1U
#define SYS_INFO_HEADER_SIZE 12U
#define SYS_INFO_RECORD_SIZE 28U
#define SYS_INFO_BUILD_SIZE 20U
#define SYS_INFO_PAYLOAD_SIZE 96U
#define SYS_INFO_PDU 1U
#define SYS_INFO_EXP 2U
#define SYS_INFO_OBC 3U

/* Header byte 2: bits 0..2 board online mask, 3..5 HK storage status
 * (legacy, SD, eMMC/SD absent, eMMC/SD ro, eMMC/SD low, blocked),
 * 6..7 boot root (unknown, eMMC, SD). SD usage remains in bytes 3,8..11. */
/* Record: board, online, HW major/minor/patch, FW major/minor/patch,
 * 20-byte zero-terminated build ID (zero padded). Unknown FW = FF.FF.FF. */
