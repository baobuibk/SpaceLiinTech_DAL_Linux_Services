#ifndef DAL_IR_CAMERA_H
#define DAL_IR_CAMERA_H
#include <stdint.h>

int ir_camera_config(const uint8_t profile[32]);
int ir_camera_control(unsigned camera, unsigned action, uint32_t request);
void ir_camera_summary(uint8_t status[2]);
void ir_camera_stop(void);
#endif
