#ifndef DAL_THERMAL_WIRE_H
#define DAL_THERMAL_WIRE_H
#include <stdbool.h>
#include <stdint.h>

/* ICD 01/13 SET. Validate before narrowing values or touching an output. */
static inline uint32_t thermal_u32(const uint8_t *p) {
    return p[0] | ((uint32_t)p[1]<<8) | ((uint32_t)p[2]<<16) | ((uint32_t)p[3]<<24);
}
static inline bool heater_time_valid(uint32_t ms) {
    return ms >= 10 && ms <= 600000 && ms % 10 == 0;
}
static inline bool thermal_set_valid(const uint8_t p[32]) {
    unsigned kind = p[0] & 15, end = 7;
    if ((kind != 1 && kind != 2) || !p[1] || p[1] > (kind == 1 ? 4 : 2)) return false;
    if (p[0] == 0xa1 || p[0] == 0xa2) {
        uint32_t value = thermal_u32(p+4);
        if (p[2] > 100) return false;
        if (kind == 1) {
            if (p[3] > 100 || !heater_time_valid(value)) return false;
            end = 8;
        } else {
            if (p[3] > p[2] || value < 100 || value > 100000 ||
                (p[8] | (p[9]<<8)) > 5000) return false;
            end = 10;
        }
    } else if (p[0] == kind) {
        uint32_t value = thermal_u32(p+3);
        switch (p[2]) {
        case 1: if (value > 100) return false; break;
        case 2: if (kind != 1 || value > 100) return false; break;
        case 3: if (kind != 1 || !heater_time_valid(value)) return false; break;
        case 4: if (kind != 2 || value > 100) return false; break;
        case 5: if (kind != 2 || value < 100 || value > 100000) return false; break;
        case 6: if (kind != 2 || value > 5000) return false; break;
        default: return false;
        }
    } else return false;
    for (unsigned i=end; i<32; ++i) if (p[i]) return false;
    return true;
}
#endif
