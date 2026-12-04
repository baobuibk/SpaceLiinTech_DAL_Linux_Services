#include "services/capture_stamp.h"
#include "services/self_test.h"
#include "services/exp_csp_service.h"
#include "services/exp_uart_service.h"
#include "services/gui_state.h"
#include "services/gui_hw.h"
#include "services/hk_service.h"
#include "services/sensor_stat.h"
#include "dal_obc_config.h"
#include <errno.h>
#include <ctype.h>
#include <fcntl.h>
#include <inttypes.h>
#include <linux/rtc.h>
#include <spawn.h>
#include <sys/wait.h>
extern char **environ;
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <sys/ioctl.h>
#include <sys/file.h>
#include <termios.h>
#include <glob.h>
#include <poll.h>
#include "bee_dal_crc16.h"
#include "bee_dal_proto.h"
#include <time.h>

enum board { OBC=1, EXP, PDU };
enum state { IDLE, RUN, PASS, FAILED, INCOMPLETE };
enum result { OK, FAIL, MISS, BLOCK, UNSUP };
enum probe { BOARD, SENSOR, RTC, RESERVED_3, USB, MIPI, PRESENCE, EXP_RTC, PSRAM,
             DRIVER, LIMIT, PDU_TEMP, PDU_PAC, TPS, NO_READBACK, RESERVED_15, FPGA_ID };
typedef struct { uint8_t board, probe, source, channel; const char *name; } device_t;
#define D(b,p,n) {b,p,0,0,n}
#define S(b,s,c,n) {b,SENSOR,s,c,n}
#define C(b,p,c,n) {b,p,0,c,n}
static const device_t devices[] = {
    D(OBC,BOARD,"MCU"),D(OBC,RTC,"RTC"),
    S(OBC,1,0,"BoardTemp"),S(OBC,2,1,"NTC1"),S(OBC,2,2,"NTC2"),S(OBC,2,3,"NTC3"),S(OBC,2,4,"NTC4"),
    S(OBC,3,1,"BME688"),S(OBC,4,1,"PAC-U6"),S(OBC,4,2,"PAC-U6"),S(OBC,4,3,"PAC-U6"),S(OBC,4,4,"PAC-U6"),
    S(OBC,5,1,"PAC-U2"),S(OBC,5,2,"PAC-U2"),S(OBC,5,3,"PAC-U2"),S(OBC,5,4,"PAC-U2"),
    C(OBC,USB,1,"USB1"),C(OBC,USB,2,"USB2"),C(OBC,USB,3,"USB3"),C(OBC,USB,4,"USB4"),
    C(OBC,MIPI,1,"MIPI1"),C(OBC,MIPI,2,"MIPI2"),D(OBC,FPGA_ID,"FPGA"),D(OBC,NO_READBACK,"AI"),
    D(EXP,BOARD,"MCU"),D(EXP,EXP_RTC,"RTC"),D(EXP,PSRAM,"PSRAM"),D(EXP,PRESENCE,"FRAM"),
    S(EXP,1,0,"BoardTemp"),S(EXP,2,1,"NTC1"),S(EXP,2,2,"NTC2"),S(EXP,2,3,"NTC3"),S(EXP,2,4,"NTC4"),
    S(EXP,3,1,"BME688"),S(EXP,4,1,"IMU"),S(EXP,5,1,"Flow0"),S(EXP,6,1,"Flow1"),S(EXP,7,1,"PAC1934"),S(EXP,7,2,"PAC1934"),S(EXP,7,3,"PAC1934"),S(EXP,7,4,"PAC1934"),
    D(EXP,PRESENCE,"U11"),D(EXP,PRESENCE,"U15"),D(EXP,PRESENCE,"IR0"),D(EXP,PRESENCE,"IR1"),
    D(EXP,PRESENCE,"MAX22200"),C(EXP,DRIVER,2,"DRV8910"),
    C(EXP,LIMIT,0,"Limit0"),C(EXP,LIMIT,1,"Limit1"),C(EXP,LIMIT,2,"Limit2"),C(EXP,LIMIT,3,"Limit3"),
    D(PDU,BOARD,"MCU"),D(PDU,PDU_TEMP,"NTC"),D(PDU,PDU_PAC,"PAC1934"),D(PDU,TPS,"TPS55287"),
};
static const char *const boards[] = {"","OBC","EXP","PDU"};
static const char *const results[] = {"OK","FAIL","MISS","BLOCK","UNSUP"};
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_t worker;
static bool joinable;
static uint8_t tm[96] = {SELF_TEST_SCHEMA};
static uint32_t serial;

static void put32(unsigned offset, uint32_t value)
{
    for (unsigned i=0;i<4;i++) tm[offset+i]=(uint8_t)(value>>(8*i));
}

static enum result sensor(const device_t *d, int32_t *temp_centi_c)
{
    uint8_t p[SENSOR_STAT_MAX_PAYLOAD];
    size_t n;
    if (sensor_stat_read(d->board==OBC?3:4,0,d->source,0,p,sizeof(p),&n) || p[3]) return BLOCK;
    for (size_t i=10;i+12<=n;i+=12) {
        if (p[i+1]!=d->channel) continue;
        if (p[i+2]&1) {
            if (d->source == 2 || d->source == 1) {
                size_t offset = i + 8;
                *temp_centi_c = (int32_t)bee_dal_get_u32(p, &offset);
            }
            return OK;
        }
        return (p[i+2]&16)?FAIL:BLOCK;
    }
    return BLOCK;
}

static int read_bit(const char *name)
{
    char path[160];
    const char *root=getenv("DAL_GUI_LED_ROOT");
    if (snprintf(path,sizeof(path),"%s/%s/brightness",root && *root ? root : "/sys/class/leds",name)>=(int)sizeof(path)) return -1;
    FILE *fp=fopen(path,"r");
    if (!fp) return -1;
    int value;
    int valid=fscanf(fp,"%d",&value)==1 && (value==0 || value==1);
    fclose(fp);
    return valid?value:-1;
}

/* GET_ID on the DAL FPGA console. Respect existing serial users, including
 * processes that have already opened the port without a flock. */
static bool uart_in_use(int fd, dev_t dev)
{
    glob_t entries={0};
    if(glob("/proc/[0-9]*/fd/[0-9]*",GLOB_NOSORT,NULL,&entries)!=0) return true;
    char own[80];
    snprintf(own,sizeof(own),"/proc/%ld/fd/%d",(long)getpid(),fd);
    bool used=false;
    for(size_t i=0;i<entries.gl_pathc && !used;i++) {
        struct stat st;
        const char *name=entries.gl_pathv[i];
        used=strcmp(name,own) && stat(name,&st)==0 && S_ISCHR(st.st_mode) && st.st_rdev==dev;
    }
    globfree(&entries);
    return used;
}

static enum result fpga_identity_value(const uint8_t *identity, char *value, size_t capacity)
{
    if (memcmp(identity, "DAL1", 4) || (identity[17] & 0xfe)) return FAIL;
    uint64_t dna = 0;
    for (int i = 17; i >= 10; --i) dna = (dna << 8) | identity[i];
    snprintf(value, capacity, "0x%015" PRIX64, dna);
    return OK;
}

static enum result fpga_id(char *value, size_t capacity)
{
    if(read_bit("pow_onoff_fpga")!=1) return BLOCK;
    const char *path="/dev/ttyS5";
    struct stat target, other;
    if(stat(path,&target) || !S_ISCHR(target.st_mode)) return BLOCK;
    const char *reserved[]={"DAL_OBC_RS422_PORT","DAL_EXP_UART_PORT","DAL_GUI_PDU_PORT",
                           "DAL_EXP_CSP_RS485_PORT","DAL_FLIGHT_CONSOLE_UART"};
    for(size_t i=0;i<sizeof(reserved)/sizeof(*reserved);i++) {
        const char *port=getenv(reserved[i]);
        if(port && stat(port,&other)==0 && other.st_rdev==target.st_rdev) return BLOCK;
    }
    int fd=open(path,O_RDWR|O_NOCTTY|O_NONBLOCK|O_CLOEXEC);
    if(fd<0) return BLOCK;
    enum result r=BLOCK;
    struct termios saved, tty;
    int exclusive=0;
    if(ioctl(fd,TIOCGEXCL,&exclusive)<0 || exclusive ||
       flock(fd,LOCK_EX|LOCK_NB) || ioctl(fd,TIOCEXCL)<0) goto done;
    if(uart_in_use(fd,target.st_rdev) || tcgetattr(fd,&saved)) goto release;
    tty=saved;
    cfmakeraw(&tty); tty.c_cflag&=~(CRTSCTS|CSTOPB);
    tty.c_cflag|=CLOCAL|CREAD;
    cfsetispeed(&tty,B230400); cfsetospeed(&tty,B230400);
    if(tcsetattr(fd,TCSANOW,&tty)) goto release;
    uint8_t cmd[]={0xf0,1,(uint8_t)serial,0,0,0}, response[25];
    uint16_t crc=bee_dal_crc16(cmd+1,3);
    cmd[4]=crc; cmd[5]=crc>>8;
    size_t n=0;
    if(write(fd,cmd,sizeof(cmd))==(ssize_t)sizeof(cmd)) {
        while(n<sizeof(response)) {
            struct pollfd wait={.fd=fd,.events=POLLIN};
            if(poll(&wait,1,100)!=1) break;
            ssize_t count=read(fd,response+n,sizeof(response)-n);
            if(count<=0) break;
            n+=(size_t)count;
        }
        if(n==sizeof(response) && response[0]==0xf1 && response[1]==1 &&
           response[2]==cmd[2] && response[3]==0 && response[4]==18 &&
           bee_dal_crc16(response+1,22)==(uint16_t)(response[23]|response[24]<<8))
            r=fpga_identity_value(response+5, value, capacity);
    }
    tcsetattr(fd,TCSANOW,&saved);
release:
    ioctl(fd,TIOCNXCL);
done:
    close(fd);
    return r;
}

static enum result exp_read(const device_t *d, char *value, size_t size)
{
    char cmd[40], reply[512];
    if(d->probe==EXP_RTC) strcpy(cmd,"rtc_get hard");
    else if(d->probe==PSRAM) strcpy(cmd,"psram_id");
    else snprintf(cmd,sizeof(cmd),"device_presence %s",d->name);
    if(exp_uart_sensor_command(cmd,reply,sizeof(reply))) return BLOCK;
    if (d->probe == EXP_RTC) {
        const char *clock = strstr(reply, "Hard RTC: ");
        struct tm t = {0};
        if (!clock) return strstr(reply, "ERROR") ? FAIL : BLOCK;
        char *end = strptime(clock + strlen("Hard RTC: "), "%H:%M:%S, %d/%m/%Y", &t);
        if (!end || (*end && *end != '\r' && *end != '\n')) return FAIL;
        int day = t.tm_mday;
        if (timegm(&t) == (time_t)-1 || t.tm_mday != day) return FAIL;
        strftime(value, size, "%Y-%m-%dT%H:%M:%SZ", &t);
        return OK;
    }
    if (d->probe == PSRAM) {
        const char *id = strstr(reply, "PSRAM ID: ");
        if (!id) return BLOCK;
        id += strlen("PSRAM ID: ");
        for (unsigned i = 0; i < 8; ++i) {
            if (!isxdigit((unsigned char)id[0]) || !isxdigit((unsigned char)id[1])) return BLOCK;
            id += 2;
            if (i < 7 && *id++ != ' ') return BLOCK;
        }
        if (*id && *id != '\r' && *id != '\n') return BLOCK;
        snprintf(value, size, "%.23s", id - 23);
        return strncmp(value, "9D 5D", 5) == 0 ? OK : FAIL;
    }
    for (unsigned i=0;i<=UNSUP;i++) {
        char expected[40];
        snprintf(expected,sizeof(expected),"PRESENCE %s %s",d->name,results[i]);
        if (strstr(reply,expected)) {
            /* EXP returns FRAM OK only after RDID reads manufacturer byte 0x04. */
            if (i == OK && !strcmp(d->name, "FRAM")) snprintf(value, size, "manufacturer=0x04");
            else if (i == OK || i == MISS) snprintf(value, size, "%u", i == OK ? 1U : 0U);
            return i;
        }
    }
    return strstr(reply,"Unknown command")?UNSUP:BLOCK;
}

/* Both EXP workers can acknowledge submission before the SPI operation finishes. */
static enum result exp_driver_probe(bool motor, char *value, size_t size)
{
    char cmd[48], reply[2048];
    snprintf(cmd, sizeof(cmd), "%s", motor ? "drv8910_detect" : "sln_detect");
    unsigned ticket = 0;
    for (unsigned attempt = 0; attempt < 30; ++attempt) {
        if (exp_uart_sensor_command(cmd, reply, sizeof(reply))) {
            snprintf(value, size, "uart");
            return BLOCK;
        }
        char state[24] = "";
        unsigned id = 0;
        char *save = NULL;
        unsigned reg = 0;
        bool readback = false;
        for (char *line = strtok_r(reply, "\r\n", &save); line;
             line = strtok_r(NULL, "\r\n", &save)) {
            const char *body = line;
            if (!strncmp(body, "ERROR: ", 7)) body += 7;
            else if (!strncmp(body, "ERROR ", 6)) body += 6;
            if (body != line && !strstr(body, " request=")) {
                sscanf(body, "%23[A-Z_]", state);
                continue;
            }
            unsigned found;
            char word[24];
            if (motor && sscanf(body, "%23[A-Z_] request=%u", word, &found) == 2) {
                id = found;
                strcpy(state, word);
            } else if (!motor && sscanf(body, "id=%u result=%23[A-Z_]", &found, word) == 2) {
                id = found;
                strcpy(state, word);
            } else if (!motor && sscanf(body, "QUEUED id=%u", &found) == 1) {
                id = found;
                strcpy(state, "QUEUED");
            } else if (motor && sscanf(line, "DRV8910 config_ctrl=0x%2x", &reg) == 1) {
                readback = true;
            } else if (!motor) {
                unsigned mask;
                if (sscanf(line, "read_mask=0x%x STATUS=0x%*x CFG_CH0=0x%x", &mask, &reg) == 2)
                    readback = (mask & 2U) != 0;
            }
        }
        if (ticket && ticket != id) break;
        if (!strcmp(state, "ACCEPTED") || !strcmp(state, "QUEUED")) {
            if (!id) break;
            ticket = id;
            snprintf(cmd, sizeof(cmd), motor ? "motor5_result %u" : "sln_result %u", ticket);
            usleep(50000);
            continue;
        }
        if (!state[0]) break;
        snprintf(value, size, "%s", state);
        if (!strcmp(state, "DONE") || !strcmp(state, "WRONG_DEVICE") ||
            !strcmp(state, "VERIFY_FAILED")) {
            if (!id) break;
            if (readback) {
                if (motor) snprintf(value, size, "ic_id=%u", (reg >> 4) & 7U);
                else snprintf(value, size, "%sCFG_CH0=0x%08X",
                              !strcmp(state, "DONE") ? "" : "VERIFY_FAILED ", reg);
            }
            if (strcmp(state, "DONE")) return FAIL;
            if (!readback) break;
            return !motor || (reg & 0x70U) == 0x10U ? OK : FAIL;
        }
        if (!strcmp(state, "SPI_ERROR") || !strcmp(state, "FAULT") ||
            !strcmp(state, "OFF_ERROR")) return FAIL;
        return BLOCK;
    }
    snprintf(value, size, "result_unavailable");
    return BLOCK;
}

static enum result rtc_clock(char *value, size_t capacity)
{
    int fd = open(DAL_OBC_RTC_DEVICE, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return BLOCK;
    struct rtc_time rtc;
    int rc = ioctl(fd, RTC_RD_TIME, &rtc);
    close(fd);
    if (rc < 0) return FAIL;
    snprintf(value, capacity, "%04d-%02d-%02dT%02d:%02d:%02dZ",
             rtc.tm_year + 1900, rtc.tm_mon + 1, rtc.tm_mday,
             rtc.tm_hour, rtc.tm_min, rtc.tm_sec);
    return OK;
}

static enum result check(const device_t *d, const gui_pdu_status_t *pdu,
                         int32_t *temp_centi_c)
{
    uint8_t data[16], fw[3], hw[3];
    char build[21];
    switch(d->probe) {
    case BOARD:
        if(d->board==OBC) return OK;
        if(d->board==PDU) return pdu?OK:BLOCK;
        return exp_csp_identity(fw,hw,build,sizeof(build))==0?OK:BLOCK;
    case SENSOR: return sensor(d, temp_centi_c);
    case LIMIT:
        if(exp_csp_icd_status(2,data,sizeof(data)) || !(data[0]&32)) return BLOCK;
        return (data[2]&(1U<<d->channel))?OK:BLOCK;
    case TPS:
        if(!pdu) return BLOCK;
        if(pdu->tps_state==PDU_TPS_READY) return OK;
        return pdu->tps_state==PDU_TPS_COMM_ERROR?FAIL:BLOCK;
    case PDU_TEMP:
        if (!pdu || !(pdu->valid & PDU_VALID_TEMP) || pdu->temp_tenth == INT16_MIN) return BLOCK;
        *temp_centi_c = (int32_t)pdu->temp_tenth * 10;
        return OK;
    case PDU_PAC: return pdu && (pdu->valid&PDU_VALID_RAILS) && pdu->input_12v_mv!=UINT16_MAX?OK:BLOCK;
    default: return UNSUP;
    }
}

static bool fresh_hk(uint32_t epoch)
{
    time_t now = time(NULL);
    return epoch && now >= (time_t)epoch && now - (time_t)epoch <= 30;
}

/* All four channels of a chip use the same acquisition and validity flag. */
static enum result obc_measurement(const device_t *d, const bee_dal_telemetry_t *hk,
                                   char *value, size_t size)
{
    if (!hk->obc_snapshot_valid) return BLOCK;
    if (d->source == 3) {
        if (!hk->bme_valid || !fresh_hk(hk->bme_sample_epoch)) return BLOCK;
        char gas[48] = "NA";
        if (hk->bme_gas_valid)
            snprintf(gas, sizeof(gas), "%.0f", hk->bme_gas_resistance_ohm);
        snprintf(value, size, "T_C=%.2f P_Pa=%.0f RH_pct=%.2f gas_ohm=%s",
                 hk->bme_temp_full_c, hk->bme_pressure_pa, hk->bme_humidity_rh, gas);
    } else {
        unsigned chip = d->source - 4;
        unsigned channel = chip * 4 + d->channel - 1;
        if (!hk->pac_valid[chip] || !fresh_hk(hk->pac_sample_epoch)) return BLOCK;
        snprintf(value, size, "%.3f V %.3f A", hk->pwr_volt_v[channel], hk->pwr_curr_a[channel]);
    }
    return OK;
}

static const char *method(const device_t *d)
{
    static const char *const names[]={"link","sample","clock","reserved","capture","i2c","ack",
        "ack","id","chip_id","input","sample","sample","status","presence","reserved","chip_id"};
    if (d->board == OBC && d->probe == SENSOR) {
        static const char *const rails[2][4] = {
            {"CH1_5V_SAMA7", "CH2_5V_FPGA", "CH3_3V3", "CH4_5V_AI"},
            {"CH1_PMIC_3V3", "CH2_PMIC_DDR_1V35", "CH3_PMIC_CORE_1V15", "CH4_PMIC_CPU_1V15"}
        };
        if (d->source == 4 || d->source == 5) return rails[d->source-4][d->channel-1];
    }
    if (d->probe == EXP_RTC) return "clock";
    if (d->probe == PRESENCE && !strcmp(d->name, "FRAM")) return "id";
    if (d->board == EXP && d->probe == SENSOR && d->source == 7) {
        static const char *const rails[] = {"CH1_12V_MOTOR","CH2_12V_EXP","CH3_5V_EXP","CH4_5V_SLN_HD"};
        return rails[d->channel-1];
    }
    return names[d->probe];
}

static enum result capture_usb(unsigned camera, const char *dir, const char *image)
{
    char path[560], channel[2] = {(char)('0' + camera), 0};
    if (snprintf(path, sizeof(path), "%s/%s", dir, image) >= (int)sizeof(path))
        return FAIL;
    const char *tool = getenv("DAL_USB_CAM_TOOL");
    if (!tool || !*tool) tool = "/home/root/tools/bin/usb_cam";
    char *argv[] = {(char *)tool, channel, "-o", path, "--self-test", NULL};
    pid_t child;
    if (posix_spawn(&child, tool, NULL, NULL, argv, environ) != 0) return FAIL;
    int status;
    while (waitpid(child, &status, 0) < 0)
        if (errno != EINTR) return FAIL;
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) return FAIL;
    /* usb_cam validates the JPEG frame before publishing the file. */
    struct stat st;
    return lstat(path, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0 ? OK : FAIL;
}

static void *run(void *unused)
{
    (void)unused;
    const char *root=getenv("DAL_DATA_DIR");
    if(!root || !*root) root=BEEIF_DATA_DIR;
    char dir[512], temp[560]="", path[560]="", name[20]="";
    FILE *file=NULL;
    if(snprintf(dir,sizeof(dir),"%s/self_test",root)<(int)sizeof(dir) &&
       (!mkdir(root,0755) || errno==EEXIST) && (!mkdir(dir,0755) || errno==EEXIST)) {
        for (unsigned attempt = 0; attempt < 2; ++attempt) {
            char stamp[11];
            if (!capture_stamp(time(NULL), stamp)) break;
            snprintf(name, sizeof(name), "ST_%s.csv", stamp);
            snprintf(path, sizeof(path), "%s/%s", dir, name);
            snprintf(temp, sizeof(temp), "%s/.%s", dir, name);
            if (access(path, F_OK) < 0 && errno == ENOENT) {
                file = fopen(temp, "wx");
                if (file) {
                    /* A CSV may have been deleted while its JPEGs remain. */
                    bool available = access(path, F_OK) < 0 && errno == ENOENT;
                    for (unsigned ch = 1; available && ch <= 4; ++ch) {
                        char jpeg[560];
                        snprintf(jpeg, sizeof(jpeg), "%s/ST_%sU%u.jpg", dir, stamp, ch);
                        available = access(jpeg, F_OK) < 0 && errno == ENOENT;
                    }
                    if (available) break;
                    fclose(file);
                    unlink(temp);
                    file = NULL;
                } else if (errno != EEXIST) break;
            }
            if (!attempt) sleep(1);
        }
    }
    pthread_mutex_lock(&lock);
    if(file) memcpy(tm+48,name,strlen(name));
    tm[68]=file?1:3;
    pthread_mutex_unlock(&lock);
    bool written=file && fprintf(file,"board,device,test,value,status\n")>0;
    bee_dal_telemetry_t hk;
    hk_service_get_telemetry(&hk);
    gui_pdu_status_t pdu;
    bool pdu_ok=false;
    mipi_probe_result_t mipi[2];
    for(size_t i=0;i<sizeof(devices)/sizeof(*devices);i++) {
        const device_t *d=&devices[i];
        pthread_mutex_lock(&lock);
        tm[2]=d->board; tm[3]=(uint8_t)(i+1);
        snprintf((char *)tm+69,20,"%s",d->name);
        pthread_mutex_unlock(&lock);
        if(d->board==PDU && d->probe==BOARD) pdu_ok=gui_pdu_status(&pdu)==0;
        char image[20], measurement[256] = "";
        enum result r;
        const char *value;
        if (d->probe == RTC || d->probe == FPGA_ID) {
            r = d->probe == RTC ? rtc_clock(measurement, sizeof(measurement))
                                : fpga_id(measurement, sizeof(measurement));
            value = measurement;
        } else if (d->probe == DRIVER || (d->probe == PRESENCE && !strcmp(d->name, "MAX22200"))) {
            r = exp_driver_probe(d->probe == DRIVER, measurement, sizeof(measurement));
            value = measurement;
        } else if (d->probe == PRESENCE || d->probe == EXP_RTC || d->probe == PSRAM) {
            r = exp_read(d, measurement, sizeof(measurement));
            value = measurement;
        } else if (d->board == EXP && d->probe == SENSOR &&
                   (d->source == 3 || d->source == 4 || d->source == 7)) {
            int rc = sensor_stat_exp_measurement(d->source, d->channel, measurement, sizeof(measurement));
            r = rc == 0 ? OK : rc < 0 ? FAIL : BLOCK;
            value = measurement;
        } else if (d->probe == USB) {
            snprintf(image, sizeof(image), "%.13sU%c.jpg", name, (char)('0' + d->channel));
            r = file ? capture_usb(d->channel, dir, image) : FAIL;
            value = r == OK ? image : "";
        } else if (d->probe == MIPI) {
            static const enum result statuses[] = {
                [MIPI_PROBE_OK]=OK, [MIPI_PROBE_MISS]=MISS, [MIPI_PROBE_FAIL]=FAIL, [MIPI_PROBE_BLOCK]=BLOCK
            };
            if (d->channel == 1) gui_hw_probe_mipi_pair(mipi);
            mipi_probe_result_t board = mipi[d->channel - 1];
            r = statuses[board.status];
            value = board.detail;
        } else if (d->board == OBC && d->probe == SENSOR && d->source >= 3 && d->source <= 5) {
            r = obc_measurement(d, &hk, measurement, sizeof(measurement));
            value = measurement;
        } else {
            int32_t temp_centi_c = INT32_MIN;
            r = check(d, pdu_ok ? &pdu : NULL, &temp_centi_c);
            value = r == OK ? "1" : r == MISS ? "0" : "";
            if (r == OK && temp_centi_c != INT32_MIN) {
                snprintf(measurement, sizeof(measurement), "%.2f", temp_centi_c / 100.0);
                value = measurement;
            }
        }
        if(written) written=fprintf(file,"%s,%s,%s,%s,%s\n",boards[d->board],d->name,
            method(d),value,results[r])>0;
        pthread_mutex_lock(&lock);
        uint8_t *rec=tm+12+8*(d->board-1);
        rec[1]++; rec[2+r]++;
        if(r!=OK) {
            if(!rec[7]) rec[7]=(uint8_t)(i+1);
            unsigned bit=d->probe;
            tm[36+4*(d->board-1)+bit/8]|=(uint8_t)(1u<<(bit%8));
        }
        pthread_mutex_unlock(&lock);
    }
    if(file) {
        if(fflush(file) || fsync(fileno(file))) written=false;
        if(fclose(file)) written=false;
        if(written) written=rename(temp,path)==0;
        if(!written) unlink(temp);
    }
    pthread_mutex_lock(&lock);
    tm[68]=written?2:3;
    bool failed=false, incomplete=!written;
    for(unsigned i=0;i<3;i++){
        uint8_t *r=tm+12+8*i;
        failed |= r[3] || r[4]; incomplete |= r[5] || r[6];
    }
    tm[1]=failed?FAILED:incomplete?INCOMPLETE:PASS;
    tm[2]=tm[3]=tm[69]=0;
    pthread_mutex_unlock(&lock);
    return NULL;
}

void self_test_request(bool start,uint8_t out[96])
{
    pthread_mutex_lock(&lock);
    if(start && tm[1]!=RUN) {
        if(joinable) pthread_join(worker,NULL);
        memset(tm,0,sizeof(tm)); tm[0]=SELF_TEST_SCHEMA; tm[1]=RUN;
        uint32_t now=(uint32_t)time(NULL);
        serial=serial>=now?serial+1:now;
        put32(4,serial); put32(8,now);
        for(size_t i=0;i<sizeof(devices)/sizeof(*devices);i++) tm[12+8*(devices[i].board-1)]++;
        joinable=pthread_create(&worker,NULL,run,NULL)==0;
        if(!joinable) {tm[1]=INCOMPLETE; tm[68]=3;}
    }
    memcpy(out,tm,sizeof(tm));
    pthread_mutex_unlock(&lock);
}

void self_test_join(void)
{
    if(joinable) {pthread_join(worker,NULL); joinable=false;}
}
