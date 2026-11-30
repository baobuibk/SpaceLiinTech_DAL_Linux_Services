#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

/* Convert the shared PC configuration fields to the 01/16 wire layout.
 * 02/01 keeps its own encoding. All wire channels start at one. */
static inline bool fluid_cfg_encode(const uint8_t fields[32], uint8_t wire[32])
{
    memset(wire, 0, 32);
    wire[1] = 1;
    switch (fields[1]) {
    case 1: /* Four physical valve outputs */
        wire[0] = 1; wire[2] = 1;
        for (unsigned i = 0; i < 4; i++) wire[3+i] = fields[2+i]+1;
        return true;
    case 2: wire[0] = 1; wire[2] = 2; break;
    case 3: wire[0] = 4; wire[1] = fields[4]+1; wire[2] = 1; return true;
    case 4: wire[0] = 4; wire[2] = 2; break;
    case 5: /* Complete route: one mask defines all four valves. */
        wire[0] = 0xa5; wire[1] = fields[2]+1;
        wire[2] = fields[3]+1; wire[3] = fields[4]; return true;
    case 6: wire[0] = 6; wire[1] = fields[2]+1; wire[2] = fields[3]; break;
    case 7: wire[0] = 7; wire[2] = 1; break;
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
    if (dev == 1 && op == 1) {
        fields[1] = 1;
        for (unsigned i = 0; i < 4; i++) {
            if (wire[3+i] < 1 || wire[3+i] > 4) return false;
            fields[2+i] = wire[3+i]-1;
        }
    } else if (dev == 1 && op == 2) fields[1] = 2;
    else if (dev == 4 && op == 1 && ch <= 2) {
        fields[1] = 3; fields[4] = ch-1;
    } else if (dev == 4 && op == 2) fields[1] = 4;
    else if (dev == 0xa5 && ch <= 5 && op >= 1 && op <= (ch == 1 ? 1 : ch == 5 ? 4 : 2)) {
        fields[1] = 5; fields[2] = ch-1; fields[3] = op-1;
    } else if (dev == 6 && ch <= 4 && op >= 1 && op <= 12) {
        fields[1] = 6; fields[2] = ch-1; fields[3] = op;
    } else if (dev == 7 && op == 1) fields[1] = 7;
    else if (dev == 2 && op == 1) fields[1] = 8;
    else if ((dev == 2 || dev == 3) && op == 2) {
        fields[1] = 9; fields[3] = dev-2;
    } else if (dev == 8 && op == 1) {
        fields[1] = 9; fields[2] = 1; fields[3] = 0xff;
    } else return false;
    return fluid_cfg_encode(fields, canonical) && !memcmp(wire, canonical, 32);
}
