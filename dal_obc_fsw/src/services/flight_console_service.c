#include "services/dose_wire.h"
#include "thermal_wire.h"
#include "services/flight_console_service.h"
#include "services/bee_dal_tmtc_service.h"
#include "services/gui_state.h"
#include "services/self_test.h"
#include "services/fluid_wire.h"
#include "services/exp_csp_service.h"
#include "services/port_config.h"
#include "dal_obc_config.h"
#include "bee_dal_proto.h"

#include <ctype.h>
#include <errno.h>
#include <inttypes.h>
#include <math.h>
#include <pthread.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <fcntl.h>
#include <time.h>
#include <unistd.h>

#define REQUEST_MAX 4096
#define RESPONSE_MAX 140000
#define CONSOLE_LOG_PREVIEW 4096

extern bool g_verbose;
extern bool g_quiet_housekeeping;

static int g_listen_fd = -1;
static pthread_t g_thread;
static volatile bool g_running;
static char g_path[sizeof(((struct sockaddr_un *)0)->sun_path)];
static pthread_mutex_t g_log_lock = PTHREAD_MUTEX_INITIALIZER;

static void log_escaped(const char *data, size_t length)
{
    size_t shown = length < CONSOLE_LOG_PREVIEW ? length : CONSOLE_LOG_PREVIEW;
    for (size_t i = 0; i < shown; ++i) {
        unsigned char c = (unsigned char)data[i];
        if (c == '\n') fputs("\\n", stdout);
        else if (c == '\r') fputs("\\r", stdout);
        else if (c == '\t') fputs("\\t", stdout);
        else if (c < 32 || c >= 127) printf("\\x%02X", c);
        else putchar(c);
    }
    if (shown < length) fputs("... [truncated]", stdout);
}

static void log_exchange(const char *request, const char *response,
                         size_t response_length, bool quiet_read, bool success)
{
    if (!g_verbose || (g_quiet_housekeeping && quiet_read && success)) return;
    pthread_mutex_lock(&g_log_lock);
    fputs("[CONSOLE] RX: ", stdout);
    log_escaped(request, strlen(request));
    printf("\n[CONSOLE] TX (%zu bytes): ", response_length);
    log_escaped(response, response_length);
    putchar('\n');
    fflush(stdout);
    pthread_mutex_unlock(&g_log_lock);
}

static void send_logged(int fd, const char *request, const char *response,
                        size_t length, bool quiet_read, bool success)
{
    size_t sent = 0;
    while (sent < length) {
        ssize_t n = send(fd, response + sent, length - sent, MSG_NOSIGNAL);
        if (n <= 0) break;
        sent += (size_t)n;
    }
    log_exchange(request, response, sent, quiet_read, success && sent == length);
}

static bool routine_console_read(uint8_t type, uint8_t addr)
{
    return (type == BEE_DAL_TYPE_TELEMETRY && addr == BEE_DAL_TM_GET) ||
           (type == BEE_DAL_TYPE_SYS_CFG && (addr == 0x04 || addr == 0x06));
}

static void append(char *out, size_t cap, size_t *used, const char *fmt, ...)
{
    if (*used >= cap) return;
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(out + *used, cap - *used, fmt, ap);
    va_end(ap);
    if (n > 0) *used += (size_t)n < cap - *used ? (size_t)n : cap - *used - 1;
}

static void put_json_string(char *out, size_t cap, size_t *used, const char *s)
{
    append(out, cap, used, "\"");
    for (const unsigned char *p = (const unsigned char *)s; *p; ++p) {
        if (*p == '"' || *p == '\\') append(out, cap, used, "\\%c", *p);
        else if (*p == '\n') append(out, cap, used, "\\n");
        else if (*p == '\r') append(out, cap, used, "\\r");
        else if (*p == '\t') append(out, cap, used, "\\t");
        else if (*p < 32 || *p >= 127) append(out, cap, used, "\\u%04x", *p);
        else append(out, cap, used, "%c", *p);
    }
    append(out, cap, used, "\"");
}
static int number(const char *s, uint32_t max, uint32_t *value)
{
    if (!s || !*s || *s == '-') return -1;
    char *end;
    errno = 0;
    unsigned long v = strtoul(s, &end, 0);
    if (errno || *end || v > max) return -1;
    *value = (uint32_t)v;
    return 0;
}

static int signed_number(const char *s, int32_t *value)
{
    if (!s || !*s) return -1;
    char *end;
    errno=0;
    long long v=strtoll(s,&end,10);
    if (errno || *end || end==s || v<INT32_MIN || v>INT32_MAX) return -1;
    *value=(int32_t)v;
    return 0;
}

static char *token(char **cursor) { return strtok_r(NULL, " \t", cursor); }

static int data_type_arg(const char *arg, uint32_t *type)
{
    if (!arg) return -1;
    if (!strcmp(arg, "hk") || !strcmp(arg, "housekeeping")) { *type = 0; return 0; }
    if (!strcmp(arg, "images") || !strcmp(arg, "sci1")) { *type = 1; return 0; }
    if (!strcmp(arg, "logs") || !strcmp(arg, "sci2") || !strcmp(arg, "data")) { *type = 2; return 0; }
    return number(arg, 2, type);
}

static int thp_u16_arg(char **save,uint8_t *payload,unsigned off,unsigned min,unsigned max)
{
    uint32_t value;
    if (number(token(save),max,&value) || value<min) return -1;
    payload[off]=(uint8_t)value;payload[off+1]=(uint8_t)(value>>8);return 0;
}
static int thp_i16_arg(char **save,uint8_t *payload,unsigned off,int min,int max)
{
    int32_t value;
    if (signed_number(token(save),&value) || value<min || value>max) return -1;
    payload[off]=(uint8_t)value;payload[off+1]=(uint8_t)((uint16_t)value>>8);return 0;
}
static int thp_u8_arg(char **save,uint8_t *payload,unsigned off,unsigned max)
{
    uint32_t value;
    if (number(token(save),max,&value)) return -1;
    payload[off]=(uint8_t)value;return 0;
}
static int thp_gain_arg(char **save,uint8_t *payload,unsigned off)
{
    char *s=token(save),*end;
    if (!s || !*s) return -1;
    errno=0;float value=strtof(s,&end);
    if (errno || *end || !isfinite(value) || value<0) return -1;
    uint32_t bits;memcpy(&bits,&value,4);
    for (unsigned i=0;i<4;i++) payload[off+i]=(uint8_t)(bits>>(8*i));
    return 0;
}

static int bme_os_code(const char *name)
{
    static const char *const choices[] = {"skip", "1x", "2x", "4x", "8x", "16x"};
    if (!name) return -1;
    for (size_t i = 0; i < sizeof(choices) / sizeof(choices[0]); ++i)
        if (!strcasecmp(name, choices[i])) return (int)i;
    return -1;
}

static int bme_filter_code(const char *name)
{
    static const char *const choices[] = {"off", "1", "3", "7", "15", "31", "63", "127"};
    if (!name) return -1;
    for (size_t i = 0; i < sizeof(choices) / sizeof(choices[0]); ++i)
        if (!strcasecmp(name, choices[i])) return (int)i;
    return -1;
}

static int imu_odr_code(const char *name)
{
    static const char *const choices[] = {"off", "12.5hz", "26hz", "52hz",
        "104hz", "208hz", "416hz", "833hz"};
    if (!name) return -1;
    for (size_t i = 0; i < sizeof(choices) / sizeof(choices[0]); ++i)
        if (!strcasecmp(name, choices[i])) return (int)i;
    return -1;
}

static int imu_scale_code(const char *name, bool gyro)
{
    static const char *const accel[] = {"2g", "16g", "4g", "8g"};
    static const char *const gyro_choices[] = {"125dps", "250dps", "500dps", "1000dps", "2000dps"};
    const char *const *choices = gyro ? gyro_choices : accel;
    size_t count = gyro ? 5U : 4U;
    if (!name) return -1;
    for (size_t i = 0; i < count; ++i)
        if (!strcasecmp(name, choices[i])) return (int)i;
    return -1;
}

static int power_line_bit(uint8_t addr, const char *name)
{
    static const char *const obc[]={"AI_power","FPGA_power","USB1_power",
        "USB2_power","USB3_power","USB4_power","MIPI1_power","MIPI2_power"};
    static const char *const exp[]={"EXP12V","SLN_HD","MOTOR"};
    static const char *const pdu[]={"VOUT","TRANS"};
    const char *const *names=addr==3 ? obc : addr==4 ? exp : pdu;
    size_t count=addr==3 ? 8U : addr==4 ? 3U : 2U;
    if (!name) return -1;
    for (size_t i=0;i<count;i++) if (!strcasecmp(name,names[i])) return (int)i;
    return -1;
}

static int parse_command(char *line, uint8_t *type, uint8_t *addr,
                         uint8_t *payload, uint16_t *length)
{
    char *save = NULL;
    char *cmd = strtok_r(line, " \t", &save);
    uint32_t a, b, c;
    if (!cmd) return -1;
    *length = 0;
    if (!strcmp(cmd, "ping")) { *type = 0; *addr = 0; }
    else if (!strcmp(cmd, "sys_info")) {
        *type = 1; *addr = 0;
        char *action = token(&save);
        if (action) {
            if (strcmp(action, "self_test")) return -1;
            char *op = token(&save);
            if (op && (strcmp(op, "status") || token(&save))) return -1;
            payload[0] = op ? 2 : 1; *length = 1;
        }
    }
    else if (!strcmp(cmd, "sys_rtc_cfg")) {
        char *arg = token(&save);
        *type = 1; *addr = 1;
        if (arg && !strcmp(arg,"rtc")) {
            char *action=token(&save);
            if (!action) return -1;
            *length=8; memset(payload,0,8); payload[0]=1;
            if (!strcmp(action,"set")) {
                if (number(token(&save),UINT32_MAX,&a)) return -1;
                payload[1]=1;
                bee_dal_put_u32(payload,&(size_t){4},a);
            } else if (strcmp(action,"get")) return -1;
        } else if (arg && (!strcmp(arg,"obc") || !strcmp(arg,"exp") || !strcmp(arg,"pdu"))) {
            char *action=token(&save);
            if (!action) return -1;
            *length=8; memset(payload,0,8);
            payload[0]=!strcmp(arg,"obc") ? 2 : !strcmp(arg,"exp") ? 3 : 4;
            if (!strcmp(action,payload[0]==2?"reboot":"reset")) payload[1]=1;
            else if (payload[0]==4 && !strcmp(action,"bootloader")) payload[1]=2;
            else return -1;
        } else if (arg) {
            if (!strcmp(arg,"now")) a=(uint32_t)time(NULL);
            else if (number(arg,UINT32_MAX,&a)) return -1;
            *length=4;
            bee_dal_put_u32(payload,&(size_t){0},a);
        }
        if (token(&save)) return -1;
    }
    else if (!strcmp(cmd, "pwr_adj_cfg")) {
        char *action = token(&save);
        *type = 1; *addr = 2;
        if (!action) return -1;
        if (!strcmp(action, "get")) { /* zero-byte read */ }
        else if (!strcmp(action, "set")) {
            if (number(token(&save), 20000, &a) || a < 800) return -1;
            *length = 8;
            memset(payload, 0, 8);
            bee_dal_put_u16(payload, &(size_t){0}, (uint16_t)a);
        } else return -1;
    }
    else if (!strcmp(cmd,"pwr_en")) {
        char *board_name=token(&save);
        if (board_name && !strcmp(board_name, "get")) {
            if (token(&save)) return -1;
            *type = 1; *addr = 3; return 0;
        }
        if (board_name && (!strcmp(board_name, "on") || !strcmp(board_name, "off"))) {
            bool on = !strcmp(board_name, "on");
            if (number(token(&save), 0x1fff, &a) || !a) return -1;
            char *option = token(&save);
            if (option && (strcmp(option, "force") || on || (a & ~0x700u))) return -1;
            if (token(&save)) return -1;
            uint16_t word = (uint16_t)a | (on ? 0x2000u : 0) | (option ? 0x4000u : 0);
            *type = 1; *addr = 3; *length = 2;
            bee_dal_put_u16(payload, &(size_t){0}, word); return 0;
        }
        uint8_t board=board_name && !strcasecmp(board_name,"OBC") ? 3 :
                      board_name && !strcasecmp(board_name,"EXP") ? 4 :
                      board_name && !strcasecmp(board_name,"PDU") ? 5 : 0;
        char *action=token(&save);
        if (!board || !action) return -1;
        *type=1; *addr=3;
        if (!strcasecmp(action,"get")) return token(&save) ? -1 : 0;
        unsigned shift=board==3 ? 0 : board==4 ? 8 : 11;
        uint16_t allowed=board==3 ? 0xff : board==4 ? 7 : 3;
        if (!strcasecmp(action,"set")) {
            if (number(token(&save),allowed,&a) || !a || number(token(&save),allowed,&b) ||
                (b && b!=a)) return -1;
        } else {
            int bit=power_line_bit(board,action);
            char *state=token(&save);
            if (bit<0 || !state) return -1;
            a=1u<<bit;
            if (!strcasecmp(state,"on")) b=a;
            else if (!strcasecmp(state,"off")) b=0;
            else return -1;
        }
        char *option=token(&save);
        if (option && (strcasecmp(option,"force") || board!=4 || b)) return -1;
        uint16_t word=(uint16_t)((a<<shift) | (b ? 0x2000 : 0) | (option ? 0x4000 : 0));
        *length=2;
        bee_dal_put_u16(payload,&(size_t){0},word);
    }
    else if (!strcmp(cmd,"pwr_stat")) {
        char *report=token(&save);
        static const char *const names[]={"all","monitor","enable","error"};
        if (!report || token(&save)) return -1;
        unsigned i;for (i=0;i<4;i++) if (!strcasecmp(report,names[i])) break;
        if (i==4) return -1;
        *type=1;*addr=4;*length=1;payload[0]=(uint8_t)i;
    }
    else if (!strcmp(cmd,"sen_cfg")) {
        char *action=token(&save);
        if (!action) return -1;
        *type=1;*addr=5;*length=0;
        if (!strcasecmp(action,"get")) {if (token(&save)) return -1;}
        else if (!strcasecmp(action,"set")) {
            char *sensor=token(&save);if (!sensor) return -1;
            memset(payload,0,8);*length=8;
            if (!strcasecmp(sensor,"bme")) {
                int t=bme_os_code(token(&save)),p=bme_os_code(token(&save));
                int h=bme_os_code(token(&save)),f=bme_filter_code(token(&save));
                if (t<=0 || p<=0 || h<=0 || f<0) return -1;
                payload[0]=1;payload[2]=t;payload[3]=p;payload[4]=h;payload[5]=f;
            } else if (!strcasecmp(sensor,"imu")) {
                char *op=token(&save);if (!op) return -1;payload[0]=2;
                if (!strcasecmp(op,"accel") || !strcasecmp(op,"gyro")) {
                    bool gyro=!strcasecmp(op,"gyro");
                    int odr=imu_odr_code(token(&save)),scale=imu_scale_code(token(&save),gyro);
                    if (odr<0 || scale<0) return -1;
                    payload[1]=gyro;payload[2]=odr;payload[3]=scale;
                } else if (!strcasecmp(op,"freefall") || !strcasecmp(op,"wakeup")) {
                    bool ff=!strcasecmp(op,"freefall");
                    if (number(token(&save),ff?7:63,&a) || number(token(&save),ff?63:3,&b)) return -1;
                    payload[1]=ff?2:3;payload[2]=a;payload[3]=b;
                } else return -1;
            } else return -1;
            if (token(&save)) return -1;
        } else return -1;
    }
    else if (!strcmp(cmd,"sen_stat")) {
        char *board_name=token(&save);
        static const char *const reports[] = {"all", "temperature", "bme", "imu", "flow"};
        for (unsigned report = 0; board_name && report < 5; ++report) {
            if (strcasecmp(board_name, reports[report])) continue;
            if (token(&save)) return -1;
            *type=1;*addr=6;*length=1;payload[0]=(uint8_t)report;
            return 0;
        }
        return -1;
    }
    else if (!strcmp(cmd,"thm_ctl")) {
        char *kind=token(&save),*channel=token(&save),*action=token(&save);
        if (!kind || !channel || !action) return -1;
        if (!strcasecmp(kind,"profile")) {
            if (number(channel,2,&a) || !a || token(&save) ||
                (strcmp(action,"start") && strcmp(action,"stop"))) return -1;
            *type=1;*addr=0x14;*length=8;memset(payload,0,8);
            payload[0]=3;payload[1]=a;payload[2]=!strcmp(action,"start");
            return 0;
        }
        unsigned board=!strcasecmp(kind,"heater") ? 0u : !strcasecmp(kind,"ir") ? 1u : 2u;
        if (board>1u || number(channel,board?2:4,&a) || !a) return -1;
        *type=1;*addr=0x14;*length=8;
        memset(payload,0,8);payload[0]=(uint8_t)(board+1);payload[1]=(uint8_t)a;
        if (!strcasecmp(action,"off")) {
            if (token(&save)) return -1;
        } else if (board==1u && (!strcasecmp(action,"feedback_start") || !strcasecmp(action,"on"))) {
            if (token(&save)) return -1;
            payload[2]=!strcasecmp(action,"on") ? 3 : 2;
        } else if (!strcasecmp(action,"set")) {
            if (number(token(&save),100,&b) || !b) return -1;
            payload[2]=1;payload[3]=(uint8_t)b;
            if (board==0u) {
                if (number(token(&save),600000,&c) || !c) return -1;
                for (unsigned i=0;i<4;i++) payload[4+i]=(uint8_t)(c>>(8*i));
            }
            if (token(&save)) return -1;
        } else return -1;
    }
    else if (!strcmp(cmd,"thm_stat")) {
        char *action=token(&save);
        *type=1;*addr=0x15;
        if (action && strcasecmp(action,"get")) return -1;
        if (token(&save)) return -1;
    }
    else if (!strcmp(cmd,"rba_cfg")) {
        char *action = token(&save);
        *type = 1; *addr = 0x19; *length = 0;
        if (action && !strcasecmp(action, "set")) {
            if (number(token(&save), 1, &a)) return -1;
            const char *key = token(&save);
            if (!key || number(token(&save), UINT16_MAX, &b)) return -1;
            memset(payload, 0, 32);
            payload[0] = 1; payload[1] = a+1;
            if (!strcmp(key, "burn_time_ms")) {
                if (b < 50 || b > 30000) return -1;
                payload[0] = 2; payload[2] = 1;
            } else if (!strcmp(key, "max_speed_sps")) payload[2] = 1;
            else if (!strcmp(key, "drive_pct")) payload[2] = 2;
            else if (!strcmp(key, "pwm_freq_hz")) payload[2] = 3;
            else if (!strcmp(key, "mode")) payload[2] = 4;
            else return -1;
            bee_dal_put_u16(payload, &(size_t){3}, b);
            *length = 32;
        } else if (action && strcasecmp(action, "get")) return -1;
        if (token(&save)) return -1;
    }
    else if (!strcmp(cmd,"rba_ctl")) {
        char *action=token(&save), *motor=NULL, *argument=NULL, *speed=NULL;
        int32_t signed_value=0;
        uint32_t value=0;
        *type=1;*addr=0x1a;*length=8;
        memset(payload,0,8);
        if (!action) return -1;
        if (!strcasecmp(action, "burn_arm") || !strcasecmp(action, "burn_fire") ||
            !strcasecmp(action, "burn_abort")) {
            if (!strcasecmp(action, "burn_abort")) {
                payload[0] = 0xA2; payload[1] = 1; payload[2] = 6;
            } else {
                if (number(token(&save), 1, &value)) return -1;
                payload[0] = 2; payload[1] = value + 1;
                payload[2] = !strcasecmp(action, "burn_arm") ? 1 : 2;
            }
            return token(&save) ? -1 : 0;
        }
        if (!strcasecmp(action, "clear_faults")) {
            payload[0] = 0xA1;
            payload[1] = 1;
            payload[2] = 8;
            return token(&save) ? -1 : 0;
        }
        if (!strcasecmp(action,"init") || !strcasecmp(action,"disable")) {
            payload[0]=!strcasecmp(action,"init")?1:7;payload[1]=2;
        } else if (!strcasecmp(action,"stop") || !strcasecmp(action,"stop_hold")) {
            motor=token(&save);
            if (!motor) return -1;
            if (!strcasecmp(action,"stop") && !strcasecmp(motor,"all")) value=2;
            else if (number(motor,1,&value)) return -1;
            payload[0]=!strcasecmp(action,"stop")?6:9;
            payload[1]=(uint8_t)value;value=0;
        } else {
            motor=token(&save);
            if (number(motor,1,&value)) return -1;
            payload[1]=(uint8_t)value;value=0;
            if (!strcasecmp(action,"home")) payload[0]=5;
            else if (!strcasecmp(action,"move") || !strcasecmp(action,"move_limits") || !strcasecmp(action,"goto")) {
                payload[0]=!strcasecmp(action,"move_limits")?10:!strcasecmp(action,"move")?2:3;
                argument=token(&save);
                if (signed_number(argument,&signed_value) ||
                    (payload[0]!=3 && (!signed_value || signed_value==INT32_MIN))) return -1;
                value=(uint32_t)signed_value;
            } else if (!strcasecmp(action,"jog")) {
                payload[0]=4;argument=token(&save);
                if (!argument || (strcasecmp(argument,"cw") && strcasecmp(argument,"ccw"))) return -1;
                value=!strcasecmp(argument,"cw")?1u:UINT32_MAX;
            } else return -1;
            speed=token(&save);
            if (payload[0]==5 && speed) return -1;
            if (speed) {
                uint32_t parsed;
                if (number(speed,200,&parsed) || !parsed) return -1;
                payload[2]=(uint8_t)parsed;
            }
        }
        if (token(&save)) return -1;
        uint8_t action_code = payload[0], motor_index = payload[1], rate = payload[2];
        payload[0] = motor_index == 2 ? 0xA1 : 1;
        payload[1] = motor_index == 2 ? 1 : motor_index+1;
        payload[2] = action_code;
        payload[3] = rate;
        for (unsigned i=0;i<4;i++) payload[4+i]=(uint8_t)(value>>(8*i));
    }
    else if (!strcmp(cmd,"rba_stat")) {
        char *action=token(&save);
        if ((action && strcasecmp(action,"get")) || token(&save)) return -1;
        *type=1;*addr=0x1b;
    }
    else if (!strcmp(cmd,"fld_stat")) {
        char *action=token(&save);
        *type=1;*addr=0x18;
        if (action && strcasecmp(action,"get")) return -1;
        if (token(&save)) return -1;
    }
    else if (!strcmp(cmd,"fld_ctl")) {
        char *device=token(&save), *action=token(&save), *arg;
        *type=1;*addr=0x17;*length=8;
        memset(payload,0,8);
        if (!device || !action) return -1;
        if (!strcasecmp(device,"flow")) {
            if (number(action,1,&a)) return -1;
            arg=token(&save);
            if (!arg || token(&save)) return -1;
            static const char *const ops[]={"disable","enable","init","sample"};
            unsigned op=0;
            while (op<4 && strcasecmp(arg,ops[op])) ++op;
            if (op==4) return -1;
            payload[0]=4; payload[1]=a+1; payload[2]=op;
        } else if (!strcasecmp(device,"valve")) {
            if (strcasecmp(action,"mask") || number(token(&save),15,&a) || token(&save)) return -1;
            payload[0]=1;payload[1]=1;payload[2]=1;payload[3]=(uint8_t)a;
        } else if (!strcasecmp(device,"pump")) {
            arg=token(&save);
            if (!arg) return -1;
            a=0;
            if (!strcasecmp(action,"u11")) payload[0]=2;
            else if (!strcasecmp(action,"u15")) payload[0]=3;
            else return -1;
            payload[1]=1;
            if (!strcasecmp(arg,"off")) payload[2]=0;
            else if (!strcasecmp(arg,"on")) payload[2]=1;
            else if (!strcasecmp(arg,"frequency")) {
                if (number(token(&save),payload[0]==2?1992:800,&a) ||
                    a<(payload[0]==2?8:50)) return -1;
                payload[2]=2;
            } else if (!strcasecmp(arg,"voltage")) {
                if (payload[0]==3) {
                    if (number(token(&save),3,&b)) return -1;
                    payload[1]=(uint8_t)b+1;
                }
                if (number(token(&save),payload[0]==2?150:250,&a)) return -1;
                payload[2]=3;
            } else return -1;
            if (token(&save)) return -1;
            for (unsigned i=0;i<4;i++) payload[4+i]=(uint8_t)(a>>(8*i));
        } else return -1;
    }
    else if (!strcmp(cmd,"exp_stat")) {
        char *action=token(&save);
        if ((action && strcasecmp(action,"get")) || token(&save)) return -1;
        *type=2;*addr=0x00;
    }
    else if (!strcmp(cmd,"thp_cfg")) {
        char *kind=token(&save),*action=token(&save);
        uint32_t profile;
        if (kind && !strcmp(kind,"get") && !action) {
            *type=2;*addr=0x03;return 0;
        }
        if (!kind || !action) return -1;
        memset(payload,0,32);*type=2;*addr=0x03;*length=32;
        if (!strcasecmp(kind,"heater")) payload[1]=0;
        else if (!strcasecmp(kind,"ir")) payload[1]=1;
        else return -1;
        if (!strcasecmp(action,"get")) {
            if (payload[1] || number(token(&save),0,&profile) || token(&save)) return -1;
            *length=0; return 0;
        }
        else if (!strcasecmp(action,"set")) payload[0]=1;
        else return -1;
        if (number(token(&save),payload[1]?1:3,&profile)) return -1;
        payload[2]=(uint8_t)profile;
        if (!payload[0]) {if (token(&save)) return -1;}
        else if (!payload[1]) {
            if (thp_u8_arg(&save,payload,3,3) || thp_u8_arg(&save,payload,4,3) ||
                thp_i16_arg(&save,payload,5,-10000,20000) || thp_i16_arg(&save,payload,7,1,32767) ||
                thp_i16_arg(&save,payload,9,1,20000) || thp_u16_arg(&save,payload,11,1,60000) ||
                thp_u8_arg(&save,payload,13,1) || thp_u8_arg(&save,payload,14,100) ||
                thp_u8_arg(&save,payload,15,100) || thp_gain_arg(&save,payload,16) ||
                thp_gain_arg(&save,payload,20) || thp_gain_arg(&save,payload,24) || token(&save)) return -1;
        } else {
            if (thp_u8_arg(&save,payload,3,1) || thp_u8_arg(&save,payload,4,31) ||
                thp_u8_arg(&save,payload,5,23) || thp_u8_arg(&save,payload,6,32) ||
                thp_u8_arg(&save,payload,7,24) || thp_i16_arg(&save,payload,8,-32768,32766) ||
                thp_i16_arg(&save,payload,10,-32767,32767) || thp_i16_arg(&save,payload,12,1,32767) ||
                thp_u16_arg(&save,payload,14,250,10000) || thp_u16_arg(&save,payload,16,251,60000) ||
                thp_u8_arg(&save,payload,18,25) || thp_u8_arg(&save,payload,19,100) ||
                thp_gain_arg(&save,payload,20) || thp_gain_arg(&save,payload,24) ||
                thp_gain_arg(&save,payload,28) || token(&save)) return -1;
        }
    }
    else if (!strcmp(cmd,"thp_en")) {
        char *kind=token(&save),*index=token(&save),*action=token(&save);
        if (kind && !strcmp(kind,"get") && !index && !action) {
            *type=2;*addr=4;return 0;
        }
        uint32_t channel;
        if (!kind || !index || !action || token(&save)) return -1;
        *type=2;*addr=0x04;*length=1;
        uint8_t kind_code;
        if (!strcasecmp(kind,"heater")) kind_code=0;
        else if (!strcasecmp(kind,"ir")) kind_code=1;
        else return -1;
        if (number(index,kind_code?1:3,&channel)) return -1;
        uint8_t action_code;
        if (!strcasecmp(action,"status")) action_code=0;
        else if (!strcasecmp(action,"start")) action_code=1;
        else if (!strcasecmp(action,"stop")) action_code=2;
        else if (!strcasecmp(action,"resume") && !kind_code) action_code=3;
        else return -1;
        payload[0]=(uint8_t)(channel|(kind_code<<2)|(action_code<<3));
    }
    else if (!strcmp(cmd,"exp_ctl")) {
        char *action=token(&save), *selection=NULL;
        if (!action) return -1;
        *type=2;*addr=0x02;*length=8;
        memset(payload,0,8);
        if (!strcasecmp(action,"dosing")) {
            action=token(&save);
            if (!action) return -1;
            payload[0]=1; payload[1]=1;
            if (!strcasecmp(action,"stop")) payload[2]=2;
            else if (!strcasecmp(action,"start")) {
                selection=token(&save);
                if (!selection) return -1;
                payload[2]=1;
                if (strcasecmp(selection,"all")) {
                    if (number(selection,3,&a) || !a) return -1;
                    payload[3]=a;
                }
            } else return -1;
            return token(&save) ? -1 : 0;
        }
        if (!strcasecmp(action,"pc")) action=token(&save);
        if (!action) return -1;
        payload[0]=2; payload[1]=1;
        if (!strcasecmp(action,"activate")) payload[2]=1;
        else if (!strcasecmp(action,"deactivate")) payload[2]=2;
        else if (!strcasecmp(action,"test")) payload[2]=3;
        else if (!strcasecmp(action,"replace")) payload[2]=4;
        else if (!strcasecmp(action,"circulation")) payload[2]=5;
        else if (!strcasecmp(action,"ground")) payload[2]=6;
        else if (!strcasecmp(action,"standby")) payload[2]=7;
        else if (!strcasecmp(action,"stop")) payload[2]=8;
        else if (!strcasecmp(action,"reset_error")) payload[2]=9;
        else return -1;
        if (payload[2]>=3 && payload[2]<=6) {
            selection=token(&save);
            if (payload[2]==6) {
                static const char *const routes[]={"protein_a","protein_b","precip_respol","precip_rsvb"};
                unsigned i;
                for (i=0;i<4;i++) if (selection && !strcasecmp(selection,routes[i])) break;
                if (i==4) return -1;
                payload[3]=(uint8_t)i;
            } else if (!selection || !strcasecmp(selection,"both")) payload[3]=0;
            else if (!strcasecmp(selection,"a")) payload[3]=1;
            else if (!strcasecmp(selection,"b")) payload[3]=2;
            else return -1;
        }
        if (token(&save)) return -1;
    }
    else if (!strcmp(cmd,"fld_cfg") || !strcmp(cmd,"exp_cfg")) {
        char *group=token(&save),*name;
        bool pc=strcmp(cmd,"fld_cfg")!=0;
        *type=pc?2:1;*addr=pc?0x01:0x16;
        if (pc && group && !strcasecmp(group,"pc")) group=token(&save);
        else if (pc && group && !strcasecmp(group,"dosing")) {
            name=token(&save);
            if (!name) return -1;
            *length=32; memset(payload,0,32); payload[0]=1; payload[1]=1;
            if (!strcasecmp(name,"get")) payload[2]=2;
            else if (!strcasecmp(name,"status")) payload[2]=3;
            else if (!strcasecmp(name,"set")) {
                uint32_t v[12];
                for (unsigned i=0;i<12;++i) {
                    uint32_t max=i<5 || i==6 ? UINT8_MAX : i==5 ? UINT16_MAX : UINT32_MAX;
                    if (number(token(&save),max,&v[i])) return -1;
                }
                payload[2]=1; dose_pack_config(payload,v);
            } else return -1;
            return token(&save) ? -1 : 0;
        }
        if (group && !strcasecmp(group,"get")) {
            if (token(&save)) return -1;
            return 0;
        }
        if (!group) return -1;
        memset(payload,0,32);payload[0]=pc ? 2 : 1;*length=32;
        if (pc && !strcasecmp(group,"status")) { payload[1]=1; payload[2]=12; return token(&save) ? -1 : 0; }
        if (!strcasecmp(group,"valve")) {
            name=token(&save);
            if (!name) return -1;
            if (!strcasecmp(name,"map")) {
                payload[1]=1;
                for (unsigned i=0;i<4;i++) {
                    if (number(token(&save),3,&a)) return -1;
                    payload[2+i]=(uint8_t)a;
                }
            } else if (!strcasecmp(name,"pulse")) {
                if (number(token(&save),100,&a) || !a) return -1;
                payload[1]=2;
                for (unsigned i=0;i<4;i++) payload[4+i]=(uint8_t)(a>>(8*i));
            } else return -1;
        } else if (!strcasecmp(group,"flow")) {
            name=token(&save);
            if (!name) return -1;
            if (!pc && !number(name,1,&a)) {
                const char *op=token(&save);
                if (!op) return -1;
                payload[0]=4; payload[1]=a+1;
                if (!strcasecmp(op,"mode")) {
                    const char *mode=token(&save);
                    if (!mode || (strcasecmp(mode,"water") && strcasecmp(mode,"ipa"))) return -1;
                    payload[2]=3; payload[3]=!strcasecmp(mode,"ipa");
                } else if (!strcasecmp(op,"status")) payload[2]=4;
                else if (!strcasecmp(op,"get")) payload[2]=5;
                else if (!strcasecmp(op,"id")) payload[2]=6;
                else return -1;
                return token(&save) ? -1 : 0;
            }
            if (!strcasecmp(name,"channel")) {
                if (number(token(&save),1,&a)) return -1;
                payload[1]=3;
            } else if (!strcasecmp(name,"interval")) {
                if (number(token(&save),UINT32_MAX,&a) || !a) return -1;
                payload[1]=4;
            } else return -1;
            for (unsigned i=0;i<4;i++) payload[4+i]=(uint8_t)(a>>(8*i));
        } else if (!strcasecmp(group,"route")) {
            static const char *const routes[]={"standby","test","replace","circulation","ground"};
            name=token(&save);if (!name) return -1;
            unsigned route=5;
            for (unsigned i=0;i<5;i++) if (!strcasecmp(name,routes[i])) route=i;
            if (route==5) return -1;
            payload[1]=5;payload[2]=(uint8_t)route;
            if (route>=1) {
                name=token(&save);if (!name) return -1;
                if (route==4) {
                    static const char *const presets[]={"protein_a","protein_b","precip_respol","precip_rsvb"};
                    unsigned preset=4;
                    for (unsigned i=0;i<4;i++) if (!strcasecmp(name,presets[i])) preset=i;
                    if (preset==4) return -1;
                    payload[3]=(uint8_t)preset;
                } else if (!strcasecmp(name,"a")) payload[3]=0;
                else if (!strcasecmp(name,"b")) payload[3]=1;
                else return -1;
            }
            for (unsigned i=0;i<4;i++) {
                if (number(token(&save),1,&a)) return -1;
                payload[4]|=(uint8_t)(a<<i);
            }
        } else if (!strcasecmp(group,"profile")) {
            static const char *const targets[]={"global","test","replace","circulation"};
            static const char *const fields[]={"","duration","minflow","flow_action",
                "pump_freq","pump_volt","volume","pump_on","pump_off","cycles",
                "pump_off_settle","run_mode","max_pump_on","flow_check","flow_delay",
                "fail_samples","pump_enable","name"};
            name=token(&save);if (!name) return -1;
            unsigned target=4;
            for (unsigned i=0;i<4;i++) if (!strcasecmp(name,targets[i])) target=i;
            if (target==4) return -1;
            payload[1]=6;payload[2]=(uint8_t)target;
            name=token(&save);if (!name) return -1;
            unsigned field=18;
            for (unsigned i=1;i<18;i++) if (!strcasecmp(name,fields[i])) field=i;
            if (field==18 || (!pc && field>=13)) return -1;
            payload[3]=(uint8_t)field;
            char *value=token(&save);if (!value) return -1;
            if (field==17) {
                size_t len=strlen(value);
                if (target!=0 || !len || len>23) return -1;
                memcpy(payload+4,value,len);
            } else if (field==2 || field==6) {
                char *end;errno=0;double v=strtod(value,&end);
                if (errno || *end || v<0 || v>4294967.0) return -1;
                a=(uint32_t)(v*1000.0+0.5);
            } else if (field==3) {
                if (!strcasecmp(value,"none")) a=0;
                else if (!strcasecmp(value,"warn")) a=1;
                else if (!strcasecmp(value,"stop")) a=2;
                else return -1;
            } else if (field==11) {
                if (!strcasecmp(value,"time")) a=0;
                else if (!strcasecmp(value,"volume")) a=1;
                else return -1;
            } else if (number(value,UINT32_MAX,&a)) return -1;
            if (field!=17) for (unsigned i=0;i<4;i++) payload[4+i]=(uint8_t)(a>>(8*i));
        } else if (pc && !strcasecmp(group,"datalog")) {
            name=token(&save);
            if (!name) return -1;
            payload[1]=10;
            if (!strcasecmp(name,"on")) payload[4]=1;
            else if (strcasecmp(name,"off")) return -1;
        } else if (pc && !strcasecmp(group,"defaults")) {
            payload[1]=11;
        } else if (!pc && !strcasecmp(group,"pump")) {
            name=token(&save);
            if (!name) return -1;
            payload[1]=9;
            if (!strcasecmp(name,"detect")) {
                name=token(&save);
                if (!name) return -1;
                if (!strcasecmp(name,"u11")) payload[3]=0;
                else if (!strcasecmp(name,"u15")) payload[3]=1;
                else return -1;
            } else if (!strcasecmp(name,"result")) {
                if (number(token(&save),UINT32_MAX,&a) || !a) return -1;
                payload[2]=1;payload[3]=0xff;
                for (unsigned i=0;i<4;i++) payload[4+i]=(uint8_t)(a>>(8*i));
            } else return -1;
        } else if (!strcasecmp(group,"resume") || (!pc && !strcasecmp(group,"pump_type"))) {
            name=token(&save);if (!name) return -1;
            payload[1]=!strcasecmp(group,"resume")?7:8;
            if (payload[1]==7) {if (number(name,1,&a)) return -1;}
            else if (!strcasecmp(name,"lowdriver")) a=0;
            else if (!strcasecmp(name,"highdriver")) a=1;
            else return -1;
            payload[4]=(uint8_t)a;
        } else return -1;
        if (token(&save)) return -1;
        if (!pc) {
            uint8_t wire[32];
            if (!fluid_cfg_encode(payload, wire)) return -1;
            memcpy(payload, wire, 32);
        } else {
            memmove(payload+2,payload+1,30);
            payload[1]=1;
        }
    }
    else if (!strcmp(cmd,"thm_cfg")) {
        char *kind=token(&save);
        *type=1;*addr=0x13;
        if (kind && !strcasecmp(kind,"get") && !token(&save)) return 0;
        if (!kind) return -1;
        char *index=token(&save),*action=token(&save);
        if (!strcasecmp(kind,"profile")) {
            if (!action || number(index,2,&a) || !a) return -1;
            *length=32;memset(payload,0,32);payload[1]=a;
            if (!strcmp(action,"sample")) {payload[0]=3;payload[2]=1;return token(&save)?-1:0;}
            if (!strcmp(action,"get")) {payload[0]=3;return token(&save)?-1:0;}
            if (strcmp(action,"set")) return -1;
            payload[0]=0xa3;payload[3]=a-1;payload[6]=payload[7]=1;
            payload[12]=0xff;payload[13]=0x7f;
            if (thp_u8_arg(&save,payload,4,31) || thp_u8_arg(&save,payload,5,23) ||
                thp_i16_arg(&save,payload,8,-32768,32766) || thp_i16_arg(&save,payload,10,-32767,32767) ||
                thp_u16_arg(&save,payload,16,2000,60000) || thp_u8_arg(&save,payload,18,100) ||
                thp_u8_arg(&save,payload,19,100) || thp_gain_arg(&save,payload,20) ||
                thp_gain_arg(&save,payload,24) || token(&save)) return -1;
            return 0;
        }
        if (!action || strcasecmp(action,"set")) return -1;
        bool heater=!strcasecmp(kind,"heater");
        if ((!heater && strcasecmp(kind,"ir")) || number(index,heater?4:2,&a) || !a) return -1;
        static const char *const fields[]={"","max_duty","slew","max_on_ms","duty","pwm_hz","on_ms"};
        uint32_t values[7]={0};
        unsigned mask=0, field=0, count=0;
        char *name;
        while ((name=token(&save))) {
            for (field=1;field<=6;field++) if (!strcasecmp(name,fields[field])) break;
            if (field>6 || (mask & (1u<<field)) || number(token(&save),UINT32_MAX,&values[field])) return -1;
            mask|=1u<<field;
            count++;
        }
        memset(payload,0,32);
        payload[1]=a;
        *length=32;
        if (count==1) {
            payload[0]=heater?1:2;
            payload[2]=field;
            for (unsigned i=0;i<4;i++) payload[3+i]=values[field]>>(8*i);
        } else {
            if (mask!=(heater?0x0eu:0x72u) || values[1]>100 || values[heater?2:4]>100 || values[6]>5000)
                return -1;
            payload[0]=heater?0xa1:0xa2;
            payload[2]=values[1];
            payload[3]=values[heater?2:4];
            for (unsigned i=0;i<4;i++) payload[4+i]=values[heater?3:5]>>(8*i);
            payload[8]=values[6]; payload[9]=values[6]>>8;
        }
        if (!thermal_set_valid(payload)) return -1;
    }
    else if (!strcmp(cmd,"uvc_cfg")) {
        char *camera = token(&save);
        if (camera && !strcmp(camera,"get")) {
            if (token(&save)) return -1;
            *type=1;*addr=0x10;return 0;
        }
        if (camera && !strcmp(camera,"mipi")) {
            if (number(token(&save),2,&a) || !a || number(token(&save),3,&b)) return -1;
            char *op=token(&save);
            if (!op || strcmp(op,"route") || number(token(&save),UINT32_MAX,&c) || !c || token(&save)) return -1;
            *type=1; *addr=0x10; *length=32;
            memset(payload,0,32); payload[0]=2; payload[1]=a; payload[2]=b; payload[3]=1;
            size_t off=4; bee_dal_put_u32(payload,&off,c); return 0;
        }
        if (camera && !strcmp(camera,"ir")) {
            if (number(token(&save),1,&a)) return -1;
            char *op=token(&save), *model=token(&save);
            if (!op || strcmp(op,"set") || !model ||
                (strcmp(model,"mlx90640") && strcmp(model,"mlx90642"))) return -1;
            if (number(token(&save),0x77,&b) || b<8) return -1;
            char *fmt=token(&save);
            if (!fmt || (strcmp(fmt,"int16") && strcmp(fmt,"float32")) ||
                number(token(&save),16,&c)) return -1;
            unsigned hz=c;
            if (number(token(&save),1000,&c) || token(&save)) return -1;
            *type=1; *addr=0x10; *length=32;
            memset(payload,0,32); payload[0]=3; payload[1]=a; payload[3]=1;
            payload[4]=!strcmp(model,"mlx90640")?1:2; payload[5]=b;
            payload[6]=!strcmp(fmt,"int16")?1:2; payload[7]=hz;
            payload[8]=c; payload[9]=c>>8;
            return 0;
        }
        if (camera && !strcmp(camera,"usb")) camera=token(&save);
        if (number(camera,4,&a) || a<1) return -1;
        char *action=token(&save);
        if (!action) return -1;
        *type=1;*addr=0x10;payload[0]=(uint8_t)a;
        if (!strcasecmp(action,"get")) {
            if (token(&save)) return -1;
            if (a!=1) return -1;
            *length=0;
        } else if (!strcasecmp(action,"set")) {
            memset(payload,0,32);payload[0]=1;payload[1]=a;payload[3]=1;*length=32;
            char *name;uint16_t mask=0;
            while ((name=token(&save))) {
                char *value=token(&save);if (!value) return -1;
                int bit=-1,offset=0,size=0;uint32_t v=0;
                if (!strcasecmp(name,"format")) {
                    if (strcasecmp(value,"MJPG")) return -1;
                    payload[6]=1;bit=0;
                } else if (!strcasecmp(name,"resolution")) {
                    unsigned w,h;char tail;
                    if (sscanf(value,"%ux%u%c",&w,&h,&tail)!=2 || !w || !h || w>65535 || h>65535) return -1;
                    payload[8]=w;payload[9]=w>>8;payload[10]=h;payload[11]=h>>8;
                    mask|=(1U<<1)|(1U<<2);continue;
                } else if (!strcasecmp(name,"fps")) {
                    if (number(value,65535,&v) || !v) return -1;
                    payload[12]=v;payload[13]=v>>8;payload[14]=1;payload[15]=0;bit=3;
                } else if (!strcasecmp(name,"exposure")) {
                    if (!strcasecmp(value,"auto")) v=0;
                    else if (!strcasecmp(value,"manual")) v=1;
                    else return -1;
                    bit=4;offset=16;size=1;
                } else if (!strcasecmp(name,"exposure_time")) {bit=5;offset=17;size=4;
                } else if (!strcasecmp(name,"gain")) {bit=6;offset=21;size=2;
                } else if (!strcasecmp(name,"autofocus")) {
                    if (!strcasecmp(value,"on")) v=1;
                    else if (!strcasecmp(value,"off")) v=0;
                    else return -1;
                    bit=7;offset=23;size=1;
                } else if (!strcasecmp(name,"focus")) {bit=8;offset=24;size=2;
                } else if (!strcasecmp(name,"white_balance")) {
                    if (!strcasecmp(value,"auto")) v=1;
                    else if (!strcasecmp(value,"manual")) v=0;
                    else return -1;
                    bit=9;offset=26;size=1;
                } else if (!strcasecmp(name,"white_balance_temp")) {bit=10;offset=27;size=2;
                } else if (!strcasecmp(name,"brightness")) {
                    char *end;errno=0;long n=strtol(value,&end,0);
                    if (errno || !end || *end || n<INT16_MIN || n>INT16_MAX) return -1;
                    v=(uint16_t)(int16_t)n;bit=11;offset=29;size=2;
                } else if (!strcasecmp(name,"led_pwm")) {
                    if (number(value,100,&v)) return -1;
                    bit=12;offset=31;size=1;
                } else return -1;
                if (bit<0 || mask & (1U<<bit)) return -1;
                if (size && bit!=4 && bit!=7 && bit!=9) {
                    if (number(value,size==4 ? UINT32_MAX : 65535,&v)) return -1;
                }
                for (int j=0;j<size;++j) payload[offset+j]=(uint8_t)(v>>(8*j));
                mask|=(uint16_t)(1U<<bit);
            }
            if (!mask) return -1;
            payload[4]=mask;payload[5]=mask>>8;
        } else return -1;
    }
    else if (!strcmp(cmd,"uvc_stat")) {
        *type=1; *addr=0x12;
    }
    else if (!strcmp(cmd,"uvc_ctl")) {
        char *target=token(&save);
        unsigned kind=1, sensor=0;
        if (target && !strcmp(target,"mipi")) {
            kind=2;
            if (number(token(&save),2,&a) || !a || number(token(&save),3,&c)) return -1;
            sensor=c;
        } else if (target && !strcmp(target,"ir")) {
            kind=3;
            if (number(token(&save),1,&a)) return -1;
        } else {
            if (target && !strcmp(target,"usb")) target=token(&save);
            if (number(target,4,&a) || !a) return -1;
        }
        char *action=token(&save);
        if (!action) return -1;
        unsigned op;
        if (!strcmp(action,"capture")) op=1;
        else if (kind==3 && !strcmp(action,"init")) op=2;
        else if (kind==3 && !strcmp(action,"buffer_on")) op=3;
        else if (kind==3 && !strcmp(action,"buffer_off")) op=4;
        else return -1;
        if (number(token(&save),UINT32_MAX,&b) || !b) return -1;
        *type=1; *addr=0x11; *length=8;
        payload[0]=kind; payload[1]=a; payload[2]=sensor; payload[3]=op;
        size_t off=4;
        bee_dal_put_u32(payload,&off,b);
    }
    else if (!strcmp(cmd, "tm_get")) { *type = 4; *addr = 0; }
    else if (!strcmp(cmd, "dat_lst")) {
        *type = 3; *addr = 0;
        if (number(token(&save), 255, &a)) return -1;
        payload[0] = (uint8_t)a; *length = 1;
    }
    else if (!strcmp(cmd, "dat_sel")) {
        if (data_type_arg(token(&save), &a) || number(token(&save), UINT32_MAX, &b) ||
            number(token(&save), BEE_DAL_MAX_PAYLOAD, &c) || c == 0) return -1;
        *type = 3; *addr = 1; *length = 7;
        size_t off = 0;
        bee_dal_put_u8(payload, &off, a);
        bee_dal_put_u32(payload, &off, b);
        bee_dal_put_u16(payload, &off, c);
    }
    else if (!strcmp(cmd, "dat_get")) {
        if (number(token(&save), UINT32_MAX, &a)) return -1;
        *type = 3; *addr = 2; *length = 4;
        bee_dal_put_u32(payload, &(size_t){0}, a);
    }
    else if (!strcmp(cmd, "dat_des")) { *type = 3; *addr = 3; }
    else if (!strcmp(cmd, "dat_del")) {
        if (data_type_arg(token(&save), &a) || number(token(&save), UINT32_MAX, &b)) return -1;
        *type = 3; *addr = 4; *length = 5;
        size_t off = 0;
        bee_dal_put_u8(payload, &off, a); bee_dal_put_u32(payload, &off, b);
    }
    else if (!strcmp(cmd, "dat_mrk")) {
        if (number(token(&save), 254, &a)) return -1;
        *type = 3; *addr = 5; *length = 1; payload[0] = a;
    }
    else if (!strcmp(cmd, "raw")) {
        if (number(token(&save), 255, &a) || number(token(&save), 255, &b)) return -1;
        *type = a; *addr = b;
        char *arg;
        while ((arg = token(&save))) {
            if (*length >= BEE_DAL_MAX_PAYLOAD || number(arg, 255, &c)) return -1;
            payload[(*length)++] = c;
        }
    }
    else return -1;
    if (*length == 32 && ((*type == 1 && *addr == 0x16) || (*type == 2 && *addr == 1)) && payload[0] == 0) return -1;
    return token(&save) ? -1 : 0;
}

static void render_reply(const char *command, uint8_t type, uint8_t addr,
                         const bee_dal_local_reply_t *reply, bool json,
                         char *out, size_t cap)
{
    char info[24000];
    size_t used = 0;
    info[0] = 0;
    bool ok = reply->ack_err != BEE_DAL_ACK_ERR_MARK;
    if (!ok) append(info, sizeof(info), &used, "error code=0x%02X", reply->addr_errcode);
    else if ((type == 0 || (type == 3 && (addr == 3 || addr == 5)) ||
              (type == 1 && (addr == 0x11 || addr == 0x17 || addr == 0x1a)) ||
              (type == 2 && addr == 2)) && reply->length == 4) {
        size_t off = 0;
        append(info, sizeof(info), &used, "uptime=%" PRIu32 "s", bee_dal_get_u32(reply->payload, &off));
    }
    else if (type == 1 && addr == 0 && reply->length == SYS_INFO_PAYLOAD_SIZE &&
             reply->payload[0] == SELF_TEST_SCHEMA) {
        const uint8_t *p = reply->payload;
        const char *states[] = {"IDLE","RUN","PASS","FAIL","INCOMPLETE"};
        append(info,sizeof(info),&used,"Self-test %s; CSV=%.20s state=%u",
               p[1]<5?states[p[1]]:"UNKNOWN",(const char *)p+48,p[68]);
        const char *names[] = {"OBC","EXP","PDU"};
        for (unsigned i=0;i<3;i++) {
            const uint8_t *r=p+12+8*i;
            append(info,sizeof(info),&used," | %s %u/%u OK=%u FAIL=%u MISS=%u BLOCK=%u UNSUP=%u",
                   names[i],r[1],r[0],r[2],r[3],r[4],r[5],r[6]);
        }
    }
    else if (type == 1 && addr == 0 && reply->length == SYS_INFO_PAYLOAD_SIZE &&
             reply->payload[0] == SYS_INFO_SCHEMA && reply->payload[1] == 3) {
        static const char *names[] = {"PDU", "EXP", "OBC"};
        for (size_t i = 0; i < 3; ++i) {
            const uint8_t *board = reply->payload + SYS_INFO_HEADER_SIZE + i * SYS_INFO_RECORD_SIZE;
            char build[SYS_INFO_BUILD_SIZE + 1];
            memcpy(build, board + 8, SYS_INFO_BUILD_SIZE);
            build[SYS_INFO_BUILD_SIZE] = 0;
            if (i) append(info, sizeof(info), &used, "\n");
            append(info, sizeof(info), &used, "%s %s hardware=%u.%u.%u",
                   names[i], board[1] ? "online" : "offline", board[2], board[3], board[4]);
            if (board[1]) {
                append(info, sizeof(info), &used, " firmware=%u.%u.%u",
                       board[5], board[6], board[7]);
                if (build[0]) append(info, sizeof(info), &used, " build=%s", build);
            }
        }
    }
    else if (type == 1 && addr == 1 && reply->length >= 4) {
        size_t off = 0;
        append(info, sizeof(info), &used, "epoch=%" PRIu32, bee_dal_get_u32(reply->payload, &off));
    }
    else if (type == 1 && addr == 2 && reply->length == 8) {
        size_t off = 0;
        uint16_t setpoint = bee_dal_get_u16(reply->payload, &off);
        uint16_t voltage = bee_dal_get_u16(reply->payload, &off);
        uint16_t current = bee_dal_get_u16(reply->payload, &off);
        uint16_t flags = bee_dal_get_u16(reply->payload, &off);
        append(info, sizeof(info), &used, "TRANS=%s VOUT=%s setpoint=",
               flags & GUI_PDU_VOUT_TRANS_ON ? "on" : "off",
               !(flags&GUI_PDU_VOUT_STATE_VALID) ? "unknown" : flags & GUI_PDU_VOUT_ENABLED ? "on" : "off");
        if (flags & GUI_PDU_VOUT_SET_VALID) append(info, sizeof(info), &used, "%u mV", setpoint);
        else append(info, sizeof(info), &used, "unavailable");
        append(info, sizeof(info), &used, " measured=");
        if (flags & GUI_PDU_VOUT_VOLT_VALID) append(info, sizeof(info), &used, "%u mV", voltage);
        else append(info, sizeof(info), &used, "unavailable");
        append(info, sizeof(info), &used, " current=");
        if (flags & GUI_PDU_VOUT_CURR_VALID) append(info, sizeof(info), &used, "%u mA", current);
        else append(info, sizeof(info), &used, "unavailable");
    }
    else if (type == 1 && addr == 3 && reply->length == 2) {
        size_t off = 0;
        uint16_t value = bee_dal_get_u16(reply->payload, &off);
        append(info,sizeof(info),&used,"global_on_mask=0x%04x OBC_valid=%u EXP_valid=%u PDU_valid=%u",
               value & 0x1fffu, !!(value & 0x2000u), !!(value & 0x4000u), !!(value & 0x8000u));
    }
    else if (type == 1 && addr == 0x12 && reply->length == 6) {
        size_t off = 0;
        uint16_t states = bee_dal_get_u16(reply->payload, &off);
        uint16_t known = bee_dal_get_u16(reply->payload, &off);
        static const char *const names[] = {"unknown","queued","capturing","saved","capture_failed","file_missing"};
        for (unsigned i=0;i<4;++i) {
            unsigned state=(states>>(4*i))&15;
            append(info,sizeof(info),&used,"%scamera%u known=%u state=%s error=%u",i?"\n":"",
                   i+1,state!=0,state<6?names[state]:"invalid",state>=4?state-3:0);
        }
        static const char *const ir_states[]={"idle","capturing","captured_on_exp","saved_on_obc","failed","initializing","initialized","unconfirmed"};
        for (unsigned i = 0; i < 2; ++i) {
            uint8_t state = reply->payload[4 + i];
            const char *buffer = !(state & 0x80) ? "unknown" : state & 0x40 ? "on" : "off";
            append(info, sizeof(info), &used, "\nir%u state=%s buffer=%s", i, ir_states[state & 7], buffer);
        }
        static const char *const phases[]={"idle","running","done","failed"};
        unsigned phase=(known>>4)&3;
        append(info,sizeof(info),&used,"\nmipi state=%s",phases[phase]);
        if (phase) append(info,sizeof(info),&used," board=%u sensor=%u operation=%s tag=%u",
                          1+((known>>7)&1),(known>>8)&3,known&64?"capture":"route",known>>10);
    }
    else if (type==1 && addr==4 && reply->length>=6 && reply->length<=200 &&
             reply->payload[1]==2 && reply->length==22U+6U*reply->payload[2] && reply->payload[3]==0) {
        const uint8_t *p=reply->payload;
        size_t off=4;uint16_t errors=bee_dal_get_u16(p,&off);
        append(info,sizeof(info),&used,"report=%u records=%u availability_errors=0x%04x hardware_faults=unavailable",p[0],p[2],errors&7);
        for (unsigned i=0;i<p[2];i++) {
            uint16_t d=bee_dal_get_u16(p,&off),mv=bee_dal_get_u16(p,&off);
            int16_t ma=(int16_t)bee_dal_get_u16(p,&off);unsigned flags=(d>>7)&31;
            append(info,sizeof(info),&used,"\nboard=%u source=%u flags=0x%02x state=%s voltage=",(d>>4)&7,d&15,flags,
                   !(flags&1) ? "unknown" : (flags&2) ? "on" : "off");
            if (flags&4) append(info,sizeof(info),&used,"%u mV",mv);else append(info,sizeof(info),&used,"unavailable");
            if (flags&8) append(info,sizeof(info),&used," current=%d mA",ma);else append(info,sizeof(info),&used," current=unavailable");
        }
        size_t tail=reply->length-16U, to=tail;
        uint16_t valid=bee_dal_get_u16(p,&to), status=bee_dal_get_u16(p,&to);
        uint8_t mode=p[to++], tps=p[to++];
        int16_t temp=(int16_t)bee_dal_get_u16(p,&to);
        uint32_t age=bee_dal_get_u32(p,&to);
        static const char *const names[]={"UNKNOWN","UNPOWERED","STARTING","READY","COMM_ERROR"};
        append(info,sizeof(info),&used,"\nPDU valid=0x%04x status=0x%04x mode=%u TPS=%s age_ms=%" PRIu32,
            valid,status,mode,tps<5?names[tps]:"INVALID",age);
        if(valid&PDU_VALID_TEMP) append(info,sizeof(info),&used," temperature=%.1f C",temp/10.0);

    }

    else if (type==1 && addr==0x10 && reply->length==32) {
        const uint8_t *p=reply->payload;
        uint16_t mask=(uint16_t)p[2]|((uint16_t)p[3]<<8);
        append(info,sizeof(info),&used,"camera=%u mask=0x%03x",p[0],mask);
        if (mask&1) append(info,sizeof(info),&used," format=%.4s",(const char *)p+4);
        if (mask&6) append(info,sizeof(info),&used," resolution=%ux%u",
                           (unsigned)p[8]|((unsigned)p[9]<<8),(unsigned)p[10]|((unsigned)p[11]<<8));
        if (mask&8) append(info,sizeof(info),&used," fps=%u/%u",
                           (unsigned)p[12]|((unsigned)p[13]<<8),(unsigned)p[14]|((unsigned)p[15]<<8));
        if (mask&(1U<<4)) append(info,sizeof(info),&used," exposure=%s",p[16]?"manual":"auto");
        if (mask&(1U<<5)) append(info,sizeof(info),&used," exposure_time=%" PRIu32,
                                 (uint32_t)p[17]|((uint32_t)p[18]<<8)|((uint32_t)p[19]<<16)|((uint32_t)p[20]<<24));
        if (mask&(1U<<6)) append(info,sizeof(info),&used," gain=%u",(unsigned)p[21]|((unsigned)p[22]<<8));
        if (mask&(1U<<7)) append(info,sizeof(info),&used," autofocus=%s",p[23]?"on":"off");
        if (mask&(1U<<8)) append(info,sizeof(info),&used," focus=%u",(unsigned)p[24]|((unsigned)p[25]<<8));
        if (mask&(1U<<9)) append(info,sizeof(info),&used," white_balance=%s",p[26]?"auto":"manual");
        if (mask&(1U<<10)) append(info,sizeof(info),&used," white_balance_temp=%u",(unsigned)p[27]|((unsigned)p[28]<<8));
        if (mask&(1U<<11)) append(info,sizeof(info),&used," brightness=%d",(int16_t)((unsigned)p[29]|((unsigned)p[30]<<8)));
    }
    else if (type==1 && addr==5 && reply->length==8) {
        const uint8_t *p=reply->payload;
        append(info,sizeof(info),&used,"effective config: BME valid=%u t_os_code=%u p_os_code=%u h_os_code=%u filter_code=%u; IMU valid=%u accel=%u/%u gyro=%u/%u freefall=%u/%u wakeup=%u/%u",
               !!(p[0]&0x40),p[0]&7,(p[0]>>3)&7,p[1]&7,(p[1]>>3)&7,
               !!(p[6]&0x20),p[2]&7,(p[2]>>3)&3,p[2]>>5,p[3]&7,p[6]&7,p[4]&63,p[5]&63,p[4]>>6);
    }
    else if (type==1 && addr==6 && (reply->length==8 || reply->length==16 ||
             reply->length==24 || reply->length==10 || reply->length==58)) {
        static const char *const names[4][11] = {
            {"OBC_board_cC", "OBC_NTC1_cC", "OBC_NTC2_cC", "OBC_NTC3_cC", "OBC_NTC4_cC",
             "PDU_board_cC", "EXP_board_cC", "EXP_NTC1_cC", "EXP_NTC2_cC", "EXP_NTC3_cC", "EXP_NTC4_cC"},
            {"temperature_cC", "pressure_10Pa", "humidity_cPct"},
            {"temperature_cC", "accel_x_mg", "accel_y_mg", "accel_z_mg", "gyro_x_dps", "gyro_y_dps", "gyro_z_dps"},
            {"SLF1_flow_uL_min", "SLF1_temperature_cC", "SLF2_flow_uL_min", "SLF2_temperature_cC"}
        };
        static const char *const groups[] = {"Temperature", "EXP BME", "EXP IMU", "EXP Flow"};
        static const unsigned counts[] = {11, 3, 7, 4};
        unsigned selected = reply->length == 24 ? 0 : reply->length == 8 ? 1 :
                            reply->length == 16 ? 2 : 3;
        size_t off = 0;
        for (unsigned group = 0; group < 4; ++group) {
            if (reply->length != 58 && group != selected) continue;
            uint16_t mask = bee_dal_get_u16(reply->payload, &off);
            append(info,sizeof(info),&used,"%s%s valid_mask=0x%04x",off>2 ? "\n" : "",groups[group],mask);
            for (unsigned i = 0; i < counts[group]; ++i) {
                int16_t value = (int16_t)bee_dal_get_u16(reply->payload, &off);
                if (mask & (1u << i)) append(info,sizeof(info),&used," %s=%d",names[group][i],value);
                else append(info,sizeof(info),&used," %s=unavailable",names[group][i]);
            }
        }
    }
    else if (type == 3 && (addr == 0 || addr == 4) && reply->length >= 12) {
        size_t off = 0;
        uint32_t hk = bee_dal_get_u32(reply->payload, &off);
        uint32_t sci1 = bee_dal_get_u32(reply->payload, &off);
        uint32_t sci2 = bee_dal_get_u32(reply->payload, &off);
        append(info, sizeof(info), &used, "HK=%" PRIu32 " SCI1=%" PRIu32 " SCI2=%" PRIu32, hk, sci1, sci2);
    }
    else if (type == 3 && addr == 1 && reply->length >= 41) {
        size_t off = 0;
        uint8_t dt = bee_dal_get_u8(reply->payload, &off);
        uint32_t index = bee_dal_get_u32(reply->payload, &off);
        uint32_t chunk = bee_dal_get_u32(reply->payload, &off);
        char name[21]; memcpy(name, reply->payload + off, 20); name[20] = 0; off += 20;
        uint32_t size = bee_dal_get_u32(reply->payload, &off);
        uint32_t crc = bee_dal_get_u32(reply->payload, &off);
        uint32_t count = bee_dal_get_u32(reply->payload, &off);
        append(info, sizeof(info), &used, "type=%u index=%" PRIu32 " chunk_size=%" PRIu32
               " name=%s size=%" PRIu32 " crc32=%08" PRIX32 " chunks=%" PRIu32,
               dt, index, chunk, name, size, crc, count);
    }
    else if (type == 4 && addr == 0 && reply->length == 57) {
        size_t off = 0;
        uint32_t epoch = bee_dal_get_u32(reply->payload, &off);
        int8_t status = reply->payload[off++];
        uint32_t boot = bee_dal_get_u32(reply->payload, &off);
        append(info, sizeof(info), &used, "epoch=%" PRIu32 " status=%d bootcount=%" PRIu32,
               epoch, status, boot);
        const char *names[]={"pdu_temp_cC","exp_temp_cC","obc_temp_cC",
            "ntc0_cC","ntc1_cC","ntc2_cC","ntc3_cC","mlx_avg_cC",
            "bme_temp_cC","bme_pressure_10Pa","bme_humidity_cPct",
            "imu_temp_cC","ax_mg","ay_mg","az_mg","gx_dps","gy_dps","gz_dps",
            "slf1_temp_cC","slf1_flow_uL_min","slf2_temp_cC","slf2_flow_uL_min","rba_status","ta_status"};
        for(unsigned i=0;i<24;i++) {
            uint16_t v=bee_dal_get_u16(reply->payload,&off);
            bool u=i==9 || i==10 || i>=22;
            if((u && v==UINT16_MAX) || (!u && v==0x8000)) append(info,sizeof(info),&used,"\n%s=unavailable",names[i]);
            else append(info,sizeof(info),&used,"\n%s=%d",names[i],u ? (int)v : (int)(int16_t)v);
        }
    }
    else if (type==1 && addr==0x14 && reply->length==4) {
        size_t off=0;
        append(info,sizeof(info),&used,"accepted uptime=%" PRIu32 "s; use thm_stat for applied PWM",
               bee_dal_get_u32(reply->payload,&off));
    }
    else if (type==1 && addr==0x15 && reply->length==8) {
        for (unsigned i=0;i<6;i++) {
            uint8_t value=reply->payload[i];
            append(info,sizeof(info),&used,"%s%s%u %s duty=%u%%",
                   i?"\n":"",i<4?"heater":"ir",i<4?i+1:i-3,
                   value&0x80u ? "running" : "stopped",value&0x7fu);
        }
        for (unsigned i=0;i<2;i++) {
            uint8_t v=reply->payload[6+i];
            if (v==0xff) append(info,sizeof(info),&used,"\nprofile%u unavailable",i+1);
            else append(info,sizeof(info),&used,"\nprofile%u configured=%u phase=%u reason=%u",
                        i+1,v>>7,v&7,(v>>3)&15);
        }
    }
    else if (type==2 && addr==0x00 && reply->length==1) {
        static const char *const states[]={"standby","test","replace","circulation",
            "stopping","error","onground"};
        uint8_t p=reply->payload[0];
        static const char *const dose[]={"idle","B1","B2","B3","done","fault","busy","unknown"};
        append(info,sizeof(info),&used,"PC=%s activated=%u error=%u Dosing=%s",
            (p&7)<7?states[p&7]:"unknown",(p>>3)&1,(p>>4)&1,dose[p>>5]);
    }
    else if (type==2 && addr==0x03 && reply->length==32) {
        const uint8_t *p=reply->payload;
        if (p[1]==0) {
            append(info,sizeof(info),&used,"heater profile=%u main_ntc=%u sec_ntc=%u target_cC=%d delta_cC=%d cutoff_cC=%d timeout_ms=%u resume=%u slew_up=%u slew_down=%u",
                p[2],p[3],p[4],(int16_t)(p[5]|(p[6]<<8)),(int16_t)(p[7]|(p[8]<<8)),
                (int16_t)(p[9]|(p[10]<<8)),(unsigned)(p[11]|(p[12]<<8)),p[13],p[14],p[15]);
        } else {
            append(info,sizeof(info),&used,"ir led=%u camera=%u roi=%u,%u,%u,%u target_cC=%d cutoff_cC=%d rise_cC=%d sample_ms=%u timeout_ms=%u max_duty=%u slew=%u",
                p[2],p[3],p[4],p[5],p[6],p[7],(int16_t)(p[8]|(p[9]<<8)),
                (int16_t)(p[10]|(p[11]<<8)),(int16_t)(p[12]|(p[13]<<8)),
                (unsigned)(p[14]|(p[15]<<8)),(unsigned)(p[16]|(p[17]<<8)),p[18],p[19]);
        }
        unsigned gain_off=p[1]?20:16;
        float gains[3];
        for (unsigned j=0;j<3;j++) {
            unsigned o=gain_off+4*j;
            uint32_t bits=(uint32_t)p[o]|((uint32_t)p[o+1]<<8)|((uint32_t)p[o+2]<<16)|((uint32_t)p[o+3]<<24);
            memcpy(&gains[j],&bits,4);
        }
        append(info,sizeof(info),&used," kp=%.3f ki=%.3f kd=%.3f",gains[0],gains[1],gains[2]);
    }
    else if (type==2 && addr==0x04 && reply->length==1) {
        uint8_t value=reply->payload[0];
        bool ir=strstr(command,"thp_en ir ")!=NULL;
        static const char *const heater_states[]={"disabled","soak","error"};
        static const char *const ir_states[]={"idle","starting","wait_sample","running","fault"};
        static const char *const heater_reasons[]={"none","config","sensor","over_temp","ntc_delta","power","restored","manual_timeout"};
        static const char *const ir_reasons[]={"none","config","owner","camera","stale","hot","rise","ir_service"};
        unsigned phase=value&7u,reason=(value>>3)&7u;
        if (phase>=(ir?5u:3u)) ok=false;
        append(info,sizeof(info),&used,"%s phase=%s reason=%s configured=%s running=%s",
            ir?"ir":"heater",phase<(ir?5u:3u)?(ir?ir_states[phase]:heater_states[phase]):"invalid",
            ir?ir_reasons[reason]:heater_reasons[reason],value&0x40u?"yes":"no",value&0x80u?"yes":"no");
    }
    else if (((type==1 && addr==0x16) || (type==2 && addr==0x01)) && reply->length==32) {
        if (type==2 && !strncmp(command,"exp_cfg dosing ",15)) {
            const uint8_t *p=reply->payload;
            if (p[2]==3) {
                size_t off=13;
                unsigned id=bee_dal_get_u32(p,&off), elapsed=bee_dal_get_u32(p,&off);
                append(info,sizeof(info),&used,"Dosing id=%u phase=%u error=%u busy=%u step=%u next=%u B1=%u B2=%u B3=%u elapsed_ms=%u",
                    id,p[3],p[4],p[5]&1,p[6],p[7],p[9],p[10],p[11],elapsed);
            } else {
                size_t off=8;
                unsigned hz=bee_dal_get_u16(p,&off);
                off=11;
                uint32_t values[5];
                for (unsigned i=0;i<5;++i) values[i]=bee_dal_get_u32(p,&off);
                append(info,sizeof(info),&used,"Dosing v1=%u v2=%u P1=%u P2=%u flow=%u Hz=%u Vpp=%u prime_uL=%u drop_uL=%u delivery_ms=%u timeout_ms=%u delay_ms=%u",
                    p[3],p[4],p[5],p[6],p[7],hz,p[10],values[0],values[1],values[2],values[3],values[4]);
            }
        } else if (type==2 && (!strcmp(command,"exp_cfg pc status") || !strcmp(command,"exp_cfg status"))) {
            append(info,sizeof(info),&used,"PC status=0x%02X",reply->payload[3]);
        } else if (type==1 && !strncmp(command,"fld_cfg flow ",13) && reply->payload[0]==4 && reply->payload[2]>=3) {
            const uint8_t *p=reply->payload;
            size_t off=3;
            if (p[2]==5) {
                uint32_t bits=bee_dal_get_u32(p,&off); float flow,temp;
                memcpy(&flow,&bits,4); bits=bee_dal_get_u32(p,&off); memcpy(&temp,&bits,4);
                unsigned flags=bee_dal_get_u16(p,&off);
                unsigned seq=bee_dal_get_u32(p,&off), age=bee_dal_get_u32(p,&off);
                append(info,sizeof(info),&used,"flow%u flow=%.3f uL/min temp=%.2f C flags=0x%04x sequence=%u age_ms=%u medium=%u", p[1]-1,flow,temp,flags,seq,age,p[21]);
            } else if (p[2]==6) {
                append(info,sizeof(info),&used,"flow%u product=0x%08x",p[1]-1,bee_dal_get_u32(p,&off));
            } else {
                off=9;
                append(info,sizeof(info),&used,"flow%u desired=%u applied=%u state=%u mode=%s desired_mode=%s configured=%u error=%u product=0x%08x",
                    p[1]-1,p[3]&1,(p[3]>>1)&1,p[4],p[5]?"ipa":"water",p[6]?"ipa":"water",p[7],p[8],bee_dal_get_u32(p,&off));
            }
        } else if (type==1 && strstr(command,"pump ") && (reply->payload[0]==8 || ((reply->payload[0]==2 || reply->payload[0]==3) && reply->payload[2]==2))) {
            static const char *const states[]={"queued","accepted","done","refused",
                "io_error","power_lost","cancelled","busy","interlocked",
                "not_ready","invalid","unknown"};
            const uint8_t *p=reply->payload;
            if (p[8]>2) ok=false;
            uint32_t id=(uint32_t)p[4]|((uint32_t)p[5]<<8)|
                ((uint32_t)p[6]<<16)|((uint32_t)p[7]<<24);
            uint32_t error=(uint32_t)p[9]|((uint32_t)p[10]<<8)|
                ((uint32_t)p[11]<<16)|((uint32_t)p[12]<<24);
            append(info,sizeof(info),&used,"pump %s target=%s state=%s request_id=%" PRIu32 " driver_error=%" PRIu32,
                p[0]==8?"result":"detect",p[0]==2?"u11":p[0]==3?"u15":"unspecified",
                p[8]<12?states[p[8]]:"invalid",id,error);
        } else if (strncmp(command,"fld_cfg get",11)!=0 &&
            strncmp(command,"exp_cfg get",11)!=0 && strncmp(command,"exp_cfg pc get",14)!=0)
            append(info,sizeof(info),&used,"configuration accepted");
        else {
            unsigned total=reply->payload[0]|((unsigned)reply->payload[1]<<8);
            unsigned offset=reply->payload[2]|((unsigned)reply->payload[3]<<8);
            append(info,sizeof(info),&used,"config JSON offset=%u total=%u data=",offset,total);
            for (unsigned i=0;i<28 && offset+i<total;i++)
                append(info,sizeof(info),&used,"%c",reply->payload[4+i]);
        }
    }
    else if (type == 1 && addr == 0x19 && reply->length == 32) {
        size_t off = 0;
        for (unsigned motor = 0; motor < 2; motor++) {
            unsigned speed = bee_dal_get_u16(reply->payload, &off);
            unsigned duty = bee_dal_get_u16(reply->payload, &off);
            unsigned hz = bee_dal_get_u16(reply->payload, &off);
            append(info, sizeof(info), &used, "%sMotor %u max_speed_sps=%u drive_pct=%u pwm_freq_hz=%u",
                   motor ? "\n" : "", motor, speed, duty, hz);
            const uint8_t *detail = reply->payload + 12 + 4*motor;
            append(info, sizeof(info), &used, " mode=%s home=0x%02x min=0x%02x max=0x%02x",
                detail[0]==1?"MANUAL":detail[0]==2?"OPERATION":"UNKNOWN",detail[1],detail[2],detail[3]);
        }
        off = 20;
        for (unsigned i = 0; i < 2; ++i) {
            unsigned ms = bee_dal_get_u16(reply->payload, &off);
            unsigned attempts = bee_dal_get_u16(reply->payload, &off);
            unsigned peak = bee_dal_get_u16(reply->payload, &off);
            if (ms) append(info, sizeof(info), &used, "\nwire%u burn_time_ms=%u attempts=%u peak_delta_ma=%u", i, ms, attempts, peak);
        }
    }
    else if (type==1 && addr==0x1b && reply->length==16) {
        static const char *const states[]={"stopped","moving","jogging","homing","holding","error"};
        const uint8_t *p=reply->payload;
        append(info,sizeof(info),&used,"driver initialized=%s asleep=%s fault=%s diagnostic=%s burn_reserved=%s limits_powered=%s",
            p[0]&1?"yes":"no",p[0]&2?"yes":"no",p[0]&4?"yes":"no",
            p[0]&8?"yes":"no",p[0]&16?"yes":"no",p[0]&32?"yes":"no");
        for (unsigned i=0;i<2;i++) {
            unsigned o=6+4*i;
            int32_t position=(int32_t)((uint32_t)p[o]|((uint32_t)p[o+1]<<8)|
                ((uint32_t)p[o+2]<<16)|((uint32_t)p[o+3]<<24));
            append(info,sizeof(info),&used,"\nmotor%u state=%s position=%" PRId32 " reference=%s direction=%s speed=%u steps/s",
                i,p[4+i]<6?states[p[4+i]]:"invalid",position,
                p[3]&(1u<<i)?"valid":"invalid",p[3]&(1u<<(i+2))?"reverse":"forward",p[14+i]);
        }
        if (p[3] & 0x80) {
            static const char *const phases[] = {"IDLE","ARMED","FIRING","POST_MONITOR"};
            append(info,sizeof(info),&used,"\nburn state=%s active_wire=%d result0=%u result1=%u",
                phases[(p[3]>>4)&3], (p[3]&0x30) ? (int)((p[3]>>6)&1) : -1, p[1]>>4, p[2]>>4);
        }
        for (unsigned i=0;i<4;i++)
            append(info,sizeof(info),&used,"\nlimit%u=%s",i,
                !(p[2]&(1u<<i))?"invalid":p[1]&(1u<<i)?"active":"inactive");
    }
    else if (type==1 && addr==0x18 && reply->length==16) {
        const uint8_t *p=reply->payload;
        append(info,sizeof(info),&used,"valves commanded=0x%02x valid=0x%02x busy=%s driver_ready=%s\n"
               "U11 type=%u rail=%s initialized=%s enabled=%s pump_busy=%s frequency=%uHz voltage=%uVpp\n"
               "U15 initialized=%s enabled=%s frequency=%uHz voltage=[%u,%u,%u,%u]Vpp",
               p[0],p[1],p[2]&32?"yes":"no",p[2]&64?"yes":"no",
               p[3],p[2]&1?"on":"off",p[2]&2?"yes":"no",p[2]&4?"yes":"no",p[2]&128?"yes":"no",
               p[4]|((unsigned)p[5]<<8),p[6],p[2]&8?"yes":"no",p[2]&16?"yes":"no",
               p[7]|((unsigned)p[8]<<8),p[9],p[10],p[11],p[12]);
        for (unsigned i=0;i<2;i++) {
            unsigned v=p[13+i];
            if (v&0x80) append(info,sizeof(info),&used,"\nflow%u desired=%u applied=%u valid=%u health=%u",i,v&1,(v>>1)&1,(v>>2)&1,(v>>3)&7);
            else append(info,sizeof(info),&used,"\nflow%u unavailable",i);
        }
    }
    else if (type==1 && addr==0x13 && reply->length==32 && reply->payload[0]==3 && reply->payload[2]==1) {
        const uint8_t *p=reply->payload;
        size_t off=7;
        append(info,sizeof(info),&used,"IR profile=%u phase=%u valid=%u point=(%u,%u) point_cC=%d",
               p[1],p[3],p[4],p[5],p[6],(int32_t)bee_dal_get_u32(p,&off));
    }
    else if (type==1 && addr==0x13 && reply->length==32 && reply->payload[0]==3) {
        const uint8_t *p=reply->payload;
        append(info,sizeof(info),&used,"IR profile=%u camera=%u point=(%u,%u) target_cC=%d cutoff_cC=%d timeout_ms=%u max_duty=%u slew=%u",
               p[1],p[3],p[4],p[5],(int16_t)(p[8]|p[9]<<8),(int16_t)(p[10]|p[11]<<8),
               p[16]|p[17]<<8,p[18],p[19]);
    }
    else if (type==1 && addr==0x13 && reply->length==32 && (reply->payload[0]==1 || reply->payload[0]==2)) {
        const uint8_t *p=reply->payload;
        for (unsigned i=0;i<4;i++) {
            unsigned o=2+4*i;
            unsigned on=p[o+2]|((unsigned)p[o+3]<<8);
            append(info,sizeof(info),&used,"%sheater%u max_duty=%u%% slew=%u pct/s max_on_ms=%u",
                   i?"\n":"",i+1,p[o],p[o+1],on*10);
        }
        for (unsigned i=0;i<2;i++) {
            unsigned o=18+7*i;
            uint32_t hz=(uint32_t)p[o+2]|((uint32_t)p[o+3]<<8)|
                ((uint32_t)p[o+4]<<16)|((uint32_t)p[o+5]<<24);
            if (p[0]==2) {
                append(info,sizeof(info),&used,"\nir%u max_duty=%u%% duty=%u%% pwm_hz=%u on_ms=%u",
                       i+1,p[o],p[o+1],(unsigned)(hz&0xffffffu),p[o+5]|((unsigned)p[o+6]<<8));
                continue;
            }
            append(info,sizeof(info),&used,"\nir%u max_duty=%u%% max_on_ms=%u pwm_hz=%" PRIu32 " min_off_ms=%u",
                   i,p[o],p[o+1],hz,p[o+6]*100);
        }
    }
    else append(info, sizeof(info), &used, "payload_length=%u", reply->length);

    used = 0;
    out[0] = 0;
    if (json) {
        append(out, cap, &used, "{\"ok\":%s,\"command\":", ok ? "true" : "false");
        put_json_string(out, cap, &used, command);
        append(out, cap, &used, ",\"type\":%u,\"address\":%u,\"ack\":%u,\"code\":%u,\"length\":%u,\"text\":",
               type, addr, reply->ack_err, reply->addr_errcode, reply->length);
        put_json_string(out, cap, &used, info);
        append(out, cap, &used, ",\"payload_hex\":\"");
        for (uint16_t i = 0; i < reply->length; ++i) append(out, cap, &used, "%02x", reply->payload[i]);
        append(out, cap, &used, "\"}\n");
    } else {
        append(out, cap, &used, "%s %s: %s\n", ok ? "OK" : "ERROR", command, info);
        if (reply->length) {
            append(out, cap, &used, "payload: ");
            for (uint16_t i = 0; i < reply->length; ++i) append(out, cap, &used, "%02x", reply->payload[i]);
            append(out, cap, &used, "\n");
        }
    }
}

static void handle_client(int fd)
{
    char line[REQUEST_MAX + 1];
    size_t len = 0;
    while (len < REQUEST_MAX) {
        ssize_t n = read(fd, line + len, REQUEST_MAX - len);
        if (n <= 0) break;
        len += (size_t)n;
        if (memchr(line, '\n', len)) break;
    }
    line[len] = 0;
    char *nl = strchr(line, '\n'); if (nl) *nl = 0;
    if (len == REQUEST_MAX && !nl) {
        const char *error="ERROR command too long\n";
        send_logged(fd,line,error,strlen(error),false,false);return;
    }
    bool json = false;
    char *cmd = line;
    if (!strncmp(cmd, "json ", 5)) { json = true; cmd += 5; }
    while (*cmd == ' ' || *cmd == '\t') ++cmd;
    char command[REQUEST_MAX + 1];
    snprintf(command, sizeof(command), "%s", cmd);
    if (!strcmp(cmd, "help")) {
        const char *help = "ping | sys_info [self_test [status]] | sys_rtc_cfg [epoch|now|rtc get|rtc set <epoch>|obc reboot|exp reset|pdu reset|pdu bootloader] | pwr_adj_cfg get|set <mV>\n"
                           "pwr_en get|on <global_mask>|off <global_mask> [force] (ICD 01/03)\n"
                           "pwr_en <OBC|EXP|PDU> get | <output> on|off (ICD 01/03)\n"
                           "OBC outputs: AI_power FPGA_power USB1_power USB2_power USB3_power USB4_power MIPI1_power MIPI2_power\n"
                           "EXP outputs: EXP12V SLN_HD MOTOR (force for off)\n"
                           "PDU outputs: VOUT TRANS\n"
                           "For multiple outputs: pwr_en <board> set <select_mask> <0 or select_mask> [force for EXP off]\n"
                           "pwr_stat all|monitor|enable|error\n"
                           "sen_cfg get | sen_cfg set bme <temp_os> <press_os> <hum_os> <filter>\n"
                           "sen_cfg set imu accel|gyro <odr> <scale> | sen_cfg set imu freefall|wakeup <threshold> <duration>\n"
                           "sen_stat all|temperature|bme|imu|flow (ICD v1.2)\n"
                           "uvc_cfg usb <1-4> set <setting> <value> | uvc_cfg mipi <1-2> <0-3> route <id> | uvc_cfg ir <0-1> set <model> <addr> <format> <hz> <emissivity_milli>\n"
                           "uvc_ctl <1|2|3|4> capture <request_id> | uvc_ctl mipi <1-2> <0-3> capture <id> | uvc_ctl ir <0-1> capture|init|buffer_on|buffer_off <id> | uvc_stat\n"
                           "thm_cfg profile <1-2> get|sample|set <x> <y> <target_cC> <cutoff_cC> <timeout_ms> <max_duty> <slew> <kp> <ki>\n"
                           "thm_ctl profile <1-2> start|stop\n"
                           "thm_cfg get | thm_cfg heater <1-4> set <field value ...> (max_duty, slew, max_on_ms: one or all)\n"
                           "thm_cfg ir <1-2> set <field value ...> (max_duty, duty, pwm_hz, on_ms: one or all)\n"
                           "thm_ctl heater <1-4> set <duty_pct> <duration_ms>|off\n"
                           "thm_ctl ir <1-2> on|off|set <1-100>|feedback_start\n"
                           "thm_stat [get] (all four heaters and both IR LEDs)\n"
                           "fld_cfg flow <0|1> mode water|ipa | status | get | id\n"
                           "fld_ctl flow <0|1> disable|enable|init|sample\n"
                           "fld_cfg get | valve map <v1> <v2> <v3> <v4> | valve pulse <ms>\n"
                           "fld_cfg flow channel <0|1> | flow interval <ms> | route <standby|test|replace|circulation|ground> [case|preset] <v1> <v2> <v3> <v4>\n"
                           "fld_cfg profile <global|test|replace|circulation> <field> <value> | resume <0|1> | pump_type <lowdriver|highdriver>\n"
                           "fld_cfg pump detect <u11|u15> | pump result <request_id>\n"
                           "exp_cfg dosing get|status|set <v1 v2 p1 p2 flow Hz Vpp prime drop delivery timeout delay> | exp_cfg pc status\n"
                           "exp_cfg get | valve map/pulse ... | flow channel/interval ... | route ... | profile <global|test|replace|circulation> <field> <value> | resume <0|1> | datalog on|off | defaults\n"
                           "exp_ctl dosing start <1|2|3|all> | exp_ctl dosing stop\n"
                           "exp_ctl [pc] activate|deactivate|test [a|b|both]|replace [a|b|both]|circulation [a|b|both]|ground <preset>|standby|stop|reset_error\n"
                           "exp_stat [get] (one-byte PC experiment state and flags)\n"
                           "thp_cfg heater set <profile> <main_ntc> <sec_ntc> <target_cC> <delta_cC> <cutoff_cC> <timeout_ms> <resume> <slew_up> <slew_down> <kp> <ki> <kd>\n"
                           "thp_cfg ir set <led> <camera> <x> <y> <width> <height> <target_cC> <cutoff_cC> <rise_cC> <sample_ms> <timeout_ms> <max_duty> <slew> <kp> <ki> <kd>\n"
                           "thp_en heater <0-3> start|stop|status|resume | thp_en ir <0-1> start|stop|status\n"
                           "fld_ctl valve mask <0-15> | pump <u11|u15> on|off|frequency <Hz>|voltage [channel] <Vpp>\n"
                           "fld_stat [get] (valves and U11/U15 pump actuator state)\n"
                           "rba_cfg get | rba_cfg set <0|1> <max_speed_sps|drive_pct|pwm_freq_hz|mode|burn_time_ms> <value>\n"
                           "rba_ctl burn_arm|burn_fire <0|1> | rba_ctl burn_abort\n"
                           "rba_ctl init|disable|clear_faults|move|move_limits <0|1> <steps> [speed]|goto <0|1> <position> [speed]|jog <0|1> <cw|ccw> [speed]|home <0|1>|stop <0|1|all>|stop_hold <0|1>\n"
                           "uvc_cfg get | uvc_stat | thp_cfg get | thp_en get (native empty GET)\n"
                           "rba_stat [get] (both motors and four optical limits)\n"
                           "tm_get\n"
                           "dat_lst <mark> | dat_sel <type> <index> <chunk_size> | dat_get <chunk>\n"
                           "dat_des | dat_del <type> <index> | dat_mrk <mark>\n"
                           "raw <type> <address> [byte ...]\n"
                           "Values accept decimal or 0x hex.";
        if (json) {
            char out[8192] = "{\"ok\":true,\"help\":";
            size_t used = strlen(out);
            put_json_string(out, sizeof(out), &used, help);
            append(out, sizeof(out), &used, "}\n");
            send_logged(fd,line,out,strlen(out),false,true);
        } else {
            char out[8192];
            int n=snprintf(out,sizeof(out),"%s\nUse --json on the client for JSON replies.\n",help);
            if (n>0 && (size_t)n<sizeof(out)) send_logged(fd,line,out,(size_t)n,false,true);
        }
        return;
    }
    uint8_t type, addr, payload[BEE_DAL_MAX_PAYLOAD];
    uint16_t length;
    if (parse_command(cmd, &type, &addr, payload, &length)) {
        const char *error=json ? "{\"ok\":false,\"error\":\"invalid command or arguments\"}\n" :
                                 "ERROR invalid command or arguments; type help\n";
        send_logged(fd,line,error,strlen(error),false,false);
        return;
    }
    bee_dal_local_reply_t *reply = malloc(sizeof(*reply));
    char *out = malloc(RESPONSE_MAX);
    if (!reply || !out) {
        const char *error="ERROR out of memory\n";
        send_logged(fd,line,error,strlen(error),false,false);
        free(reply); free(out); return;
    }
    if (bee_dal_tmtc_execute_local(type, addr, payload, length, reply) == XERR_OK) {
        render_reply(command, type, addr, reply, json, out, RESPONSE_MAX);
        bool success=json ? !strncmp(out,"{\"ok\":true",10) : !strncmp(out,"OK ",3);
        send_logged(fd,line,out,strlen(out),routine_console_read(type,addr),success);
    } else {
        const char *error="ERROR dispatch failed\n";
        send_logged(fd,line,error,strlen(error),false,false);
    }
    free(reply); free(out);
}

static void *console_thread(void *unused)
{
    (void)unused;
    while (g_running) {
        int fd = accept(g_listen_fd, NULL, NULL);
        if (fd < 0) { if (errno == EINTR) continue; if (g_running) g_running = false; break; }
        struct timeval timeout = { .tv_sec = 5 };
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout));
        handle_client(fd);
        close(fd);
    }
    return NULL;
}

xerr_t flight_console_service_init(void)
{
    const char *override = getenv("DAL_FLIGHT_CONSOLE_SOCKET");
    const char *path = override && *override ? override : DAL_OBC_CONSOLE_SOCKET;
    if (strlen(path) >= sizeof(g_path)) return XERR_INVAL;
    strcpy(g_path, path);
    char dir[sizeof(g_path)]; strcpy(dir, g_path);
    char *slash = strrchr(dir, '/');
    if (!slash) return XERR_INVAL;
    *slash = 0;
    if (!override) { mkdir("/run/dal", 0755); mkdir(dir, 0700); }
    struct stat st;
    if (lstat(g_path, &st) == 0) {
        if (!S_ISSOCK(st.st_mode)) return XERR_IO;
        if (unlink(g_path)) return XERR_IO;
    }
    g_listen_fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (g_listen_fd < 0) return XERR_IO;
    struct sockaddr_un addr = { .sun_family = AF_UNIX };
    strcpy(addr.sun_path, g_path);
    if (bind(g_listen_fd, (struct sockaddr *)&addr, sizeof(addr)) || chmod(g_path, 0600) ||
        listen(g_listen_fd, 4)) {
        close(g_listen_fd); g_listen_fd = -1; unlink(g_path); return XERR_IO;
    }
    printf("[CONSOLE] Listening on %s\n", g_path);
    return XERR_OK;
}

xerr_t flight_console_service_start(void)
{
    if (g_listen_fd < 0 || g_running) return XERR_STATE;
    g_running = true;
    if (pthread_create(&g_thread, NULL, console_thread, NULL)) {
        g_running = false; return XERR_IO;
    }
    return XERR_OK;
}

void flight_console_service_stop(void)
{
    if (g_running) {
        g_running = false;
        shutdown(g_listen_fd, SHUT_RDWR);
        pthread_join(g_thread, NULL);
    }
    if (g_listen_fd >= 0) { close(g_listen_fd); g_listen_fd = -1; }
    if (*g_path) unlink(g_path);
}

bool flight_console_service_is_running(void) { return g_running; }
