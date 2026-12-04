/* Supply an RTC hardware sample without reading or setting the host's clock. */
#define open fake_open
#define ioctl fake_ioctl
#include "../src/services/self_test.c"
#undef open
#undef ioctl
#include <assert.h>
#include <stdarg.h>

static int rtc_result;
int fake_open(const char *path, int flags, ...)
{
    assert(!strcmp(path, "/dev/rtc2") && (flags & O_ACCMODE) == O_RDONLY);
    return rtc_result == -2 ? -1 : dup(STDIN_FILENO);
}

int fake_ioctl(int fd, unsigned long request, ...)
{
    assert(fd >= 0 && request == RTC_RD_TIME);
    va_list args;
    va_start(args, request);
    *va_arg(args, struct rtc_time *) = (struct rtc_time){
        .tm_year=124, .tm_mon=1, .tm_mday=29, .tm_hour=3, .tm_min=4, .tm_sec=5
    };
    va_end(args);
    return rtc_result;
}

static const char *submit_reply, *result_reply;
uint8_t exp_uart_sensor_command(const char *cmd, char *reply, size_t size)
{
    const char *text = submit_reply;
    if (strcmp(cmd, "drv8910_detect") && strcmp(cmd, "sln_detect")) {
        assert(!strcmp(cmd, "motor5_result 9") || !strcmp(cmd, "sln_result 9"));
        text = result_reply;
    }
    snprintf(reply, size, "%s", text);
    return 0;
}

int main(void)
{
    char value[64] = "";
    assert(rtc_clock(value, sizeof(value)) == OK && !strcmp(value,"2024-02-29T03:04:05Z"));
    value[0] = 0;
    rtc_result = -1;
    assert(rtc_clock(value, sizeof(value)) == FAIL && !*value);
    rtc_result = -2;
    assert(rtc_clock(value, sizeof(value)) == BLOCK && !*value);

    uint8_t id[18] = {'D','A','L','1',1,128,3,0,0,0,0xef,0xcd,0xab,0x89,0x67,0x45,0x23,1};
    assert(fpga_identity_value(id,value,sizeof(value)) == OK && !strcmp(value,"0x123456789ABCDEF"));
    id[17] = 0; id[16] = 0;
    assert(fpga_identity_value(id,value,sizeof(value)) == OK && !strcmp(value,"0x000456789ABCDEF"));
    value[0] = 0;
    id[17] = 2;
    assert(fpga_identity_value(id,value,sizeof(value)) == FAIL && !*value);
    submit_reply = "ACCEPTED request=9 position=0";
    result_reply = "ERROR WRONG_DEVICE request=9 position=0\nDRV8910 config_ctrl=0x20 ic_id=2 expected_id=1 match=0";
    assert(exp_driver_probe(true,value,sizeof(value)) == FAIL && !strcmp(value,"ic_id=2"));
    result_reply = "DONE request=2 position=0\nDRV8910 config_ctrl=0x10";
    assert(exp_driver_probe(true,value,sizeof(value)) == BLOCK);
    submit_reply = "QUEUED id=9; use sln_result 9";
    result_reply = "id=9 result=VERIFY_FAILED complete=0x00 uncertain=0x0F\nread_mask=0x03 STATUS=0x00008000 CFG_CH0=0x00000000";
    assert(exp_driver_probe(false,value,sizeof(value)) == FAIL && !strcmp(value,"VERIFY_FAILED CFG_CH0=0x00000000"));
    result_reply = "id=9 result=SPI_ERROR complete=0x00 uncertain=0x0F";
    assert(exp_driver_probe(false,value,sizeof(value)) == FAIL && !strcmp(value,"SPI_ERROR"));
    submit_reply = "ERROR: INTERLOCKED";
    assert(exp_driver_probe(false,value,sizeof(value)) == BLOCK && !strcmp(value,"INTERLOCKED"));
    puts("Self-test RTC UTC and FPGA Device DNA: PASS");
}
