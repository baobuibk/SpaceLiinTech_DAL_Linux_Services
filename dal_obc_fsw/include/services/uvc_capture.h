#ifndef DAL_UVC_CAPTURE_H
#define DAL_UVC_CAPTURE_H

#include <stdint.h>
#include <stdbool.h>

/* State: 0 unknown, 1 queued, 2 capturing, 3 saved, 4 failed. */
enum { UVC_VIDEO_STARTING = 6, UVC_RECORDING, UVC_FINALIZING, UVC_VIDEO_SAVED, UVC_VIDEO_FAILED };
int uvc_capture_queue(uint8_t camera, uint32_t request_id, uint8_t video_seconds);
int uvc_record_stop(uint8_t camera, uint32_t request_id);
bool uvc_video_active(void);
int uvc_auto_configure(uint8_t camera, uint32_t seconds);
int uvc_auto_control(uint8_t camera, bool enable);
void uvc_auto_tick(void);
uint8_t uvc_capture_summary(uint8_t reply[6]);

#endif
