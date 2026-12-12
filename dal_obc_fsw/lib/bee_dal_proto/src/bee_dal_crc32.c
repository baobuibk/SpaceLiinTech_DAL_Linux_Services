/* bee_dal_crc32.c  */
#include "bee_dal_crc32.h"

uint32_t bee_dal_crc32_init(void)
{
    return 0xFFFFFFFFU;
}

uint32_t bee_dal_crc32_update(uint32_t crc, const void *data, size_t len)
{
    /* Four reflected polynomial steps per lookup (ISO-HDLC, 0xEDB88320).
     * dat_sel verifies the entire file, including on a chunk-size change. */
    static const uint32_t nibble[16] = {
        0x00000000, 0x1DB71064, 0x3B6E20C8, 0x26D930AC,
        0x76DC4190, 0x6B6B51F4, 0x4DB26158, 0x5005713C,
        0xEDB88320, 0xF00F9344, 0xD6D6A3E8, 0xCB61B38C,
        0x9B64C2B0, 0x86D3D2D4, 0xA00AE278, 0xBDBDF21C
    };
    const uint8_t *p = data;
    while (len--) {
        crc ^= *p++;
        crc = (crc >> 4) ^ nibble[crc & 15];
        crc = (crc >> 4) ^ nibble[crc & 15];
    }
    return crc;
}

uint32_t bee_dal_crc32_finalize(uint32_t crc)
{
    return crc ^ 0xFFFFFFFFU;
}

uint32_t bee_dal_crc32(const void *data, size_t len)
{
    return bee_dal_crc32_finalize(bee_dal_crc32_update(bee_dal_crc32_init(), data, len));
}
