#pragma once
#include <stdbool.h>
#include <stdint.h>

/* Object and phase/error values in SYSTEM status, 02/01. */
enum { RBA_COMMISSION = 6 };
enum { COMM_POWER = 10, COMM_BURN, COMM_OFF, COMM_INIT, COMM_MAX, COMM_HOME };
enum { COMM_IO_FAIL = 1, COMM_STOP_FAIL = 6, COMM_POWER_FAIL, COMM_NOT_HOME,
       COMM_BURN_FAIL, COMM_INIT_FAIL, COMM_STUCK, COMM_NO_MAX, COMM_NO_HOME };
/* Commission status byte 26. Bits 0..2 identify missing acknowledgements. */
enum { COMM_ABORT_UNKNOWN=1, COMM_DISABLE_UNKNOWN=2, COMM_OFF_UNKNOWN=4, COMM_WAIT_LINK=8 };
int rba_commission(bool (*advance)(unsigned), uint32_t token, void (*report)(uint8_t));
