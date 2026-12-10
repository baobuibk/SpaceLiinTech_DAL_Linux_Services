#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

/* Pump operations on 01/16 use one-based wire channels. */
static inline bool fluid_cfg_encode(const uint8_t fields[32], uint8_t wire[32])
{
    memset(wire, 0, 32);
    wire[1] = 1;
    switch (fields[1]) {
    case 8: wire[0] = 2; wire[2] = 1; break;
    case 9:
        wire[0] = fields[2] ? 8 : fields[3]+2; /* common EXP request queue */
        wire[2] = fields[2] ? 1 : 2;
        break;
    default: return false;
    }
    memcpy(wire+3, fields+4, 4);
    return true;
}

static inline bool fluid_cfg_decode(const uint8_t wire[32], uint8_t fields[32])
{
    unsigned dev = wire[0], ch = wire[1], op = wire[2];
    uint8_t canonical[32];
    memset(fields, 0, 32);
    fields[0] = 1;
    if (!ch) return false;
    memcpy(fields+4, wire+3, 4);
    if (dev == 2 && op == 1) fields[1] = 8;
    else if ((dev == 2 || dev == 3) && op == 2) {
        fields[1] = 9; fields[3] = dev-2;
    } else if (dev == 8 && op == 1) {
        fields[1] = 9; fields[2] = 1; fields[3] = 0xff;
    } else return false;
    return fluid_cfg_encode(fields, canonical) && !memcmp(wire, canonical, 32);
}
