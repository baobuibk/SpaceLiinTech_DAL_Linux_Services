#include "dal_storage.h"
#include "services/dose_wire.h"
#include "services/system_experiment.h"
#include "services/rba_commission.h"
#include "thermal_wire.h"
/* src/services/bee_dal_tmtc_service.c */
#include "services/bee_dal_tmtc_service.h"
#include "services/hk_service.h"
#include "services/obc_reboot.h"
#include "services/ir_camera.h"
#include "services/tm_payload.h"
#include "hk_csv.h"
#include "services/obc_hk_wire.h"
#include "services/exp_uart_service.h"
#include "services/gui_state.h"
#include "services/power_en.h"
#include "services/power_stat.h"
#include "services/sensor_stat.h"
#include "services/sensor_cfg.h"
#include "services/uvc_capture.h"
#include "services/self_test.h"
#include "services/fluid_wire.h"
#include "services/flow_wire.h"
#include "services/exp_csp_service.h"
#include "dal_obc_config.h"
#include "bee_dal_proto.h"
#include "bee_dal_files.h"

#include <pthread.h>
#include <unistd.h>
#include <fcntl.h>
#include <termios.h>
#include <errno.h>
#include <math.h>
#include <string.h>
#include <stdio.h>
#include <stdlib.h>
#include <ctype.h>
#include <time.h>
#include <sys/ioctl.h>
#include <linux/rtc.h>
#include <sys/wait.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <poll.h>
#include <stdatomic.h>

extern bool g_verbose;
extern bool g_quiet_housekeeping;

static int              g_fd = -1;
static pthread_t        g_rx_thread;
static pthread_t        g_socket_thread;
static atomic_bool     g_running = false;
static bool             g_rx_started = false;
static bool             g_socket_started = false;
static int              g_socket_fd = -1;
static char             g_socket_path[sizeof(((struct sockaddr_un *)0)->sun_path)];
static pthread_mutex_t  g_dispatch_lock = PTHREAD_MUTEX_INITIALIZER;
static _Thread_local bee_dal_local_reply_t *g_local_reply;
static _Thread_local int g_reply_fd = -1;
static _Thread_local bool g_suppress_hk_trace;
static atomic_int_fast64_t g_rtc_sim_offset = 0;

static bool rtc_simulated(void)
{
    const char *value = getenv("DAL_OBC_RTC_SIMULATE");
    return value && strcmp(value, "1") == 0;
}

/* Routine read-only telemetry that GUI and host pollers request frequently. */
static bool is_housekeeping_read(const bee_dal_tc_frame_t *frame)
{
    if (frame->type == BEE_DAL_TYPE_TELEMETRY)
        return frame->addr == BEE_DAL_TM_GET;
    if (frame->type == BEE_DAL_TYPE_SYS_CFG)
        return frame->addr == 0x04 || frame->addr == 0x06; /* pwr_stat, sen_stat */
    return false;
}

static const char *serial_port(void)
{
    const char *override = getenv("DAL_OBC_RS422_PORT");
    return override && *override ? override : DAL_OBC_RS422_PORT;
}

/* =========================================================================
 * Verbose dump helpers
 * ========================================================================= */
static void hex_dump(const uint8_t *data, size_t len)
{
    for (size_t off = 0; off < len; off += 16) {
        size_t line_len = (len - off < 16) ? (len - off) : 16;
        char   hex[16 * 3 + 1];
        char   ascii[17];
        size_t hpos = 0;

        for (size_t i = 0; i < line_len; i++) {
            hpos += (size_t)snprintf(hex + hpos, sizeof(hex) - hpos, "%02X ", data[off + i]);
            ascii[i] = (data[off + i] >= 32 && data[off + i] < 127) ? (char)data[off + i] : '.';
        }
        ascii[line_len] = '\0';

        printf("    %04zX  %-48s  %s\n", off, hex, ascii);
    }
    if (len == 0)
        printf("    (empty)\n");
}

/* =========================================================================
 * Serial port setup
 * ========================================================================= */
static int open_serial(const char *path, speed_t baud)
{
    int fd = open(path, O_RDWR | O_NOCTTY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0)
        return -1;

    struct termios tio;
    memset(&tio, 0, sizeof(tio));
    if (tcgetattr(fd, &tio) != 0) {
        close(fd);
        return -1;
    }

    cfmakeraw(&tio);
    cfsetispeed(&tio, baud);
    cfsetospeed(&tio, baud);

    tio.c_cflag |= (tcflag_t)(CLOCAL | CREAD);
    tio.c_cflag &= (tcflag_t)~PARENB;   /* no parity */
    tio.c_cflag &= (tcflag_t)~CSTOPB;   /* 1 stop bit */
    tio.c_cflag &= (tcflag_t)~CSIZE;
    tio.c_cflag |= CS8;                 /* 8 data bits */
#ifdef CRTSCTS
    tio.c_cflag &= (tcflag_t)~CRTSCTS;
#endif

    tio.c_cc[VMIN]  = 0;
    tio.c_cc[VTIME] = (cc_t)(DAL_OBC_RS422_READ_TIMEOUT_MS / 100);

    if (tcsetattr(fd, TCSANOW, &tio) != 0) {
        close(fd);
        return -1;
    }
    tcflush(fd, TCIOFLUSH);

    return fd;
}

static double elapsed_ms_since(const struct timespec *start);

/* A blocked consumer must not hold the native dispatcher beyond one package. */
static ssize_t write_frame(int fd, const uint8_t *buf, size_t len, bool socket_peer)
{
    struct timespec start;
    clock_gettime(CLOCK_MONOTONIC, &start);
    struct pollfd peer = {.fd = fd, .events = POLLOUT};
    size_t sent = 0;
    while (sent < len) {
        double left = BEE_DAL_PACKAGE_TIMEOUT_MS - elapsed_ms_since(&start);
        if (left <= 0) { errno = ETIMEDOUT; return -1; }
        int ready = poll(&peer, 1, (int)ceil(left));
        if (ready < 0 && errno == EINTR) continue;
        if (ready < 0) return -1;
        if (!ready || elapsed_ms_since(&start) >= BEE_DAL_PACKAGE_TIMEOUT_MS) {
            errno = ETIMEDOUT;
            return -1;
        }
        if (!(peer.revents & POLLOUT)) { errno = EIO; return -1; }
        ssize_t n = socket_peer ? send(fd, buf + sent, len - sent, MSG_NOSIGNAL | MSG_DONTWAIT)
                                : write(fd, buf + sent, len - sent);
        if (n < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        if (n <= 0) return -1;
        sent += (size_t)n;
    }
    return (ssize_t)sent;
}

/* =========================================================================
 * TM reply helpers
 * ========================================================================= */
static void send_tm(uint8_t ack_err, uint8_t addr_errcode,
                    const uint8_t *payload, uint16_t len)
{
    if (g_local_reply) {
        g_local_reply->ack_err = ack_err;
        g_local_reply->addr_errcode = addr_errcode;
        g_local_reply->length = len;
        if (len && payload) memcpy(g_local_reply->payload, payload, len);
        g_local_reply->ready = true;
        return;
    }
    uint8_t out[BEE_DAL_TM_HDR_LEN + BEE_DAL_MAX_PAYLOAD + 2];
    int n = bee_dal_encode_tm(ack_err, addr_errcode, payload, len, out, sizeof(out));
    if (n < 0) {
        fprintf(stderr, "[BEE-DAL] encode overflow (len=%u)\n", len);
        return;
    }

    if (g_verbose && (!g_suppress_hk_trace || ack_err == BEE_DAL_ACK_ERR_MARK)) {
        if (ack_err == BEE_DAL_ACK_ERR_MARK)
            printf("[TX] ACK/ERR=0xFF (ERR)  ERRCODE=0x%02X  payload_len=%u\n",
                   addr_errcode, len);
        else
            printf("[TX] ACK/ERR=0x%02X (echo TYPE)  ADDR=0x%02X  payload_len=%u\n",
                   ack_err, addr_errcode, len);
        if (len > 0) {
            printf("[TX] payload:\n");
            hex_dump(payload, len);
        }
        printf("[TX] frame (%d bytes):\n", n);
        hex_dump(out, (size_t)n);
    }

    int target = g_reply_fd >= 0 ? g_reply_fd : g_fd;
    if (write_frame(target, out, (size_t)n, g_reply_fd >= 0) < 0)
        fprintf(stderr, "[BEE-DAL] write failed: %s\n", strerror(errno));
}

static void send_ack(const bee_dal_tc_frame_t *f, const uint8_t *payload, uint16_t len)
{
    send_tm(f->type, f->addr, payload, len);
}

static void send_err(uint8_t errcode)
{
    send_tm(BEE_DAL_ACK_ERR_MARK, errcode, NULL, 0);
}

static uint32_t read_uptime_sec(void)
{
    FILE *f = fopen("/proc/uptime", "r");
    if (!f) return 0;
    double up = 0.0;
    int ok = (fscanf(f, "%lf", &up) == 1);
    fclose(f);
    return ok ? (uint32_t)up : 0;
}

/* Generic "TM ACK package": ACK/ERR=TC TYPE, ADDR/ERRCODE=TC ADDR,
 * LENGTH=4, System uptime (sec) U32. Used by ping and dat_des. */
static void send_ack_uptime(const bee_dal_tc_frame_t *f)
{
    uint8_t payload[4];
    size_t  off = 0;
    bee_dal_put_u32(payload, &off, read_uptime_sec());
    send_ack(f, payload, (uint16_t)off);
}

/* PING (TYPE=0x00, ADDR=0x00) */
static void handle_ping(const bee_dal_tc_frame_t *f)
{
    if (f->length) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    send_ack_uptime(f);
}

/* Report the mounted SD data partition, even when DAL_DATA_DIR points elsewhere. */
static void sys_info_sd_usage(uint8_t *payload)
{
    struct stat data, parent;
    struct statvfs fs;
    int fd = open(dal_managed_storage() ? DAL_SD_ROOT : BEEIF_DATA_DIR, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd < 0) return;
    bool mounted = fstat(fd, &data) == 0 && fstatat(fd, "..", &parent, 0) == 0 &&
                   data.st_dev != parent.st_dev;
    bool valid = mounted && fstatvfs(fd, &fs) == 0 && fs.f_frsize && fs.f_blocks &&
                 fs.f_bfree <= fs.f_blocks && fs.f_blocks <= UINT64_MAX / fs.f_frsize;
    close(fd);
    if (!valid) return;

    uint64_t size = (uint64_t)fs.f_blocks * fs.f_frsize;
    uint64_t used = (uint64_t)(fs.f_blocks - fs.f_bfree) * fs.f_frsize;
    unsigned shift = 0;
    while ((size >> shift) > UINT16_MAX) ++shift;
    payload[3] = (uint8_t)(shift + 1); /* zero means unavailable */
    size_t offset = 8;
    bee_dal_put_u16(payload, &offset, (uint16_t)(used >> shift));
    bee_dal_put_u16(payload, &offset, (uint16_t)(size >> shift));
}

static void handle_sys_info(const bee_dal_tc_frame_t *f)
{
    if (f->length == 1 && (f->payload[0] == 1 || (g_local_reply && f->payload[0] == 2))) {
        uint8_t summary[SYS_INFO_PAYLOAD_SIZE];
        self_test_request(f->payload[0] == 1, summary);
        send_ack(f, summary, sizeof(summary));
        return;
    }
    if (f->length) {
        send_err(BEE_DAL_ERR_TC_INVALID); return;
    }
    uint8_t payload[SYS_INFO_PAYLOAD_SIZE] = {0};
    payload[0] = SYS_INFO_SCHEMA;
    payload[1] = 3;
    sys_info_sd_usage(payload);
    size_t stamp = 4;
    bee_dal_put_u32(payload, &stamp, (uint32_t)time(NULL));

    uint8_t *pdu = payload + SYS_INFO_HEADER_SIZE;
    pdu[0] = SYS_INFO_PDU;
    pdu[2] = DAL_PDU_HW_VERSION_MAJOR;
    pdu[3] = DAL_PDU_HW_VERSION_MINOR;
    pdu[4] = DAL_PDU_HW_VERSION_PATCH;
    memset(pdu + 5, 0xff, 3);
    uint8_t version[3];
    uint32_t build;
    if (gui_pdu_read_version(version, &build) == 0) {
        pdu[1] = 1;
        memcpy(pdu + 5, version, 3);
        snprintf((char *)pdu + 8, SYS_INFO_BUILD_SIZE, "%08X", build);
    }

    uint8_t *exp = pdu + SYS_INFO_RECORD_SIZE;
    exp[0] = SYS_INFO_EXP;
    memset(exp + 2, 0xff, 6);
    uint8_t firmware[3], hardware[3];
    char build_id[21];
    if (exp_csp_link_identity(firmware, hardware, build_id, sizeof(build_id)) == 0) {
        exp[1] = 1;
        memcpy(exp + 2, hardware, 3);
        memcpy(exp + 5, firmware, 3);
        memcpy(exp + 8, build_id, strnlen(build_id, SYS_INFO_BUILD_SIZE));
    }

    uint8_t *obc = exp + SYS_INFO_RECORD_SIZE;
    obc[0] = SYS_INFO_OBC;
    obc[1] = 1;
    obc[2] = DAL_OBC_HW_VERSION_MAJOR;
    obc[3] = DAL_OBC_HW_VERSION_MINOR;
    obc[4] = DAL_OBC_HW_VERSION_PATCH;
    obc[5] = DAL_OBC_VERSION_MAJOR;
    obc[6] = DAL_OBC_VERSION_MINOR;
    obc[7] = DAL_OBC_VERSION_PATCH;
    payload[2] = (uint8_t)((pdu[1] ? 1U : 0U) | (exp[1] ? 2U : 0U) | 4U);
    payload[2] |= (uint8_t)((dal_storage_status() << 3) | (dal_boot_medium() << 6));
    send_ack(f, payload, sizeof(payload));
}

/* pwr_adj_cfg: VOUT setpoint in mV. The PDU handles TRANS power sequencing. */
static void handle_pwr_adj_cfg(const bee_dal_tc_frame_t *f)
{
    if (f->length != 0 && f->length != 8) {
        send_err(BEE_DAL_ERR_TC_INVALID);
        return;
    }
    bool set = f->length == 8;
    if (set) {
        for (unsigned i = 2; i < 8; ++i)
            if (f->payload[i]) { send_err(BEE_DAL_ERR_DATA); return; }
    }
    uint16_t target_mv = 0;
    if (set) {
        size_t off = 0;
        target_mv = bee_dal_get_u16(f->payload, &off);
        if (target_mv < 800 || target_mv > 20000) {
            send_err(BEE_DAL_ERR_DATA);
            return;
        }
    }
    gui_pdu_vout_t state;
    if (gui_pdu_vout(set, target_mv, &state) != 0) {
        send_err(BEE_DAL_ERR_UNKNOWN);
        return;
    }
    uint8_t payload[8];
    size_t off = 0;
    bee_dal_put_u16(payload, &off, state.setpoint_mv);
    bee_dal_put_u16(payload, &off, state.voltage_mv);
    bee_dal_put_u16(payload, &off, state.current_ma);
    bee_dal_put_u16(payload, &off, state.flags);
    send_ack(f, payload, sizeof(payload));
}

static void handle_sensor_cfg(const bee_dal_tc_frame_t *f)
{
    uint8_t out[8];
    int rc=sensor_cfg_execute(f->payload,f->length,out);
    if (rc) {send_err(rc==-2 ? BEE_DAL_ERR_TC_INVALID : BEE_DAL_ERR_DATA);return;}
    send_ack(f,out,sizeof(out));
}

/* ICD 1.2 compact I16 reports. The PDF leaves channel ordering to DAL.
 * Each group starts with a U16 valid mask, followed by fixed I16 channels. */
static void sensor_compact_group(unsigned group, uint8_t *out, size_t *length)
{
    unsigned count = group == 1 ? 11 : group == 2 ? 3 : group == 3 ? 7 : 4;
    memset(out, 0, 2 + 2 * count);
    for (unsigned i = 0; i < count; ++i) {
        size_t at = 2 + 2 * i;
        bee_dal_put_i16(out, &at, INT16_MIN);
    }
    for (unsigned board = 3; board <= 5; ++board) {
        if (group != 1 && board != 4) continue;
        uint8_t raw[SENSOR_STAT_MAX_PAYLOAD]; size_t n = 0;
        if (sensor_stat_read(board, group, 0, 0, raw, sizeof(raw), &n)) continue;
        for (unsigned i = 0; i < raw[4]; ++i) {
            const uint8_t *r = raw + 10 + 12 * i;
            int channel = -1;
            if (group == 1) {
                if (r[0] == 1 && r[1] == 0) channel = board == 3 ? 0 : board == 5 ? 5 : 6;
                if (r[0] == 2 && r[1] >= 1 && r[1] <= 4 && board != 5)
                    channel = (board == 3 ? 0 : 6) + r[1];
            } else if (group == 4) {
                if (r[0] >= 5 && r[0] <= 6 && r[1] >= 1 && r[1] <= 2)
                    channel = 2 * (r[0] - 5) + r[1] - 1;
            } else if (r[1] >= 1 && r[1] <= count) channel = r[1] - 1;
            if (channel < 0 || !(r[2] & 1)) continue;
            size_t at = 8;
            int32_t value = (int32_t)bee_dal_get_u32(r, &at);
            if (group == 2 && r[1] == 2) value /= 10;
            if (group == 3 && r[1] >= 5) value /= 1000;
            if (group == 4 && r[1] == 1) value /= 100;
            if (value <= INT16_MIN || value > INT16_MAX) continue;
            out[channel / 8] |= (uint8_t)(1u << (channel % 8));
            at = 2 + 2 * channel;
            bee_dal_put_i16(out, &at, (int16_t)value);
        }
    }
    *length = 2 + 2 * count;
}

static void handle_sensor_stat_v12(const bee_dal_tc_frame_t *f)
{
    if (f->length != 1 || f->payload[0] > 4) {
        send_err(BEE_DAL_ERR_TC_INVALID); return;
    }
    uint8_t out[58]; size_t length = 0;
    unsigned report = f->payload[0];
    for (unsigned group = 1; group <= 4; ++group) {
        if (report && report != group) continue;
        size_t n;
        sensor_compact_group(group, out + length, &n);
        length += n;
    }
    send_ack(f, out, (uint16_t)length);
}

static int thermal_hex(char c)
{
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

/* Pump detection is queued on EXP UART0. Return its ticket and poll it
 * separately, so one RS-422 transaction never waits for hardware init. */
static void handle_fld_pump_detect(const bee_dal_tc_frame_t *f, const uint8_t *p)
{
    uint8_t out[32]={0};
    char command[48],reply[512];
    unsigned long id=0,driver_error=0;
    char state[32]={0};
    for (unsigned i=8;i<32;i++) if (p[i]) {send_err(BEE_DAL_ERR_DATA);return;}
    if (p[2]>1 || (p[2]==0 && (p[3]>1 || p[4] || p[5] || p[6] || p[7])) ||
        (p[2]==1 && (p[3]!=0xff || !(p[4]|p[5]|p[6]|p[7])))) {
        send_err(BEE_DAL_ERR_DATA);return;
    }
    memcpy(out, f->payload, 3);
    if (p[2]==0) snprintf(command,sizeof(command),"%s",p[3]?"pump4_detect":"pump_detect");
    else {
        id=(unsigned long)p[4]|((unsigned long)p[5]<<8)|
            ((unsigned long)p[6]<<16)|((unsigned long)p[7]<<24);
        snprintf(command,sizeof(command),"pump_result %lu",id);
        memcpy(out+4,p+4,4);
    }
    if (exp_uart_command(command,reply,sizeof(reply))!=0) {send_err(BEE_DAL_ERR_UNKNOWN);return;}
    char *marker=strstr(reply,"Pump request QUEUED id=");
    if (marker && p[2]==0 && sscanf(marker,"Pump request QUEUED id=%lu",&id)==1 && id<=UINT32_MAX) {
        out[4]=(uint8_t)id;out[5]=(uint8_t)(id>>8);
        out[6]=(uint8_t)(id>>16);out[7]=(uint8_t)(id>>24);
        out[8]=0; /* queued */
    } else if (p[2]==0 && (strstr(reply,"Pump detected") || strstr(reply,"Pump4 detected"))) {
        out[8]=2; /* done; UART2 CLI may wait internally */
    } else if (p[2]==1 && (marker=strstr(reply,"Pump request ")) &&
        sscanf(marker,"Pump request %lu %31s (r=%lu)",&id,state,&driver_error)==3 &&
        id==((unsigned long)p[4]|((unsigned long)p[5]<<8)|
             ((unsigned long)p[6]<<16)|((unsigned long)p[7]<<24)) && driver_error<=UINT32_MAX) {
        static const char *const names[]={"QUEUED","ACCEPTED","DONE","REFUSED",
            "IO_ERROR","POWER_LOST","CANCELLED"};
        unsigned code=11;
        for (unsigned i=0;i<sizeof(names)/sizeof(*names);i++)
            if (!strcmp(state,names[i])) {code=i;break;}
        out[8]=(uint8_t)code;
        out[9]=(uint8_t)driver_error;out[10]=(uint8_t)(driver_error>>8);
        out[11]=(uint8_t)(driver_error>>16);out[12]=(uint8_t)(driver_error>>24);
    } else if (strstr(reply,"Pump type unconfigured") || strstr(reply,"Pump request NOT_READY")) out[8]=9;
    else if (strstr(reply,"Pump request BUSY")) out[8]=7;
    else if (strstr(reply,"Pump request INTERLOCKED")) out[8]=8;
    else if (strstr(reply,"Pump request INVALID")) out[8]=10;
    else if (strstr(reply,"Pump result expired or unknown")) out[8]=11;
    else {send_err(BEE_DAL_ERR_DATA);return;}
    send_ack(f,out,sizeof(out));
}

/* Collect uses an unused DAL device selector, under the ICD fluidic envelopes.
 * The dispatcher serializes access to this bounded client-token map. */
#define FLD_COLLECT_DEVICE 0x09
static struct {
    uint32_t token, ticket;
} collect_jobs[32];
static unsigned collect_next;

static uint32_t collect_ticket(uint32_t token)
{
    if (!token) return 0;
    for (size_t i = 0; i < sizeof(collect_jobs) / sizeof(collect_jobs[0]); ++i)
        if (collect_jobs[i].token == token) return collect_jobs[i].ticket;
    return 0;
}

static int collect_submit(uint8_t op, uint32_t token, const char *value)
{
    static const char *const commands[] = {"collect_status", "collect_start", "collect_stop",
        NULL, "collect_config_get", "collect_config_set"};
    uint32_t ticket;
    if (!token || collect_ticket(token) ||
        exp_csp_submit(EXP_CSP_COLLECT, 0, commands[op], value, &ticket))
        return -1;
    collect_jobs[collect_next].token = token;
    collect_jobs[collect_next].ticket = ticket;
    collect_next = (collect_next + 1) % (sizeof(collect_jobs) / sizeof(collect_jobs[0]));
    return 0;
}

static void handle_fld_collect(const bee_dal_tc_frame_t *f)
{
    const uint8_t *p = f->payload;
    size_t off = 3;
    uint32_t token = bee_dal_get_u32(p, &off);
    uint8_t op = p[2], offset = p[7];
    bool control = f->addr == 0x17;
    uint8_t out[32] = {0};
    if (p[1] != 1 || !token ||
        (control ? (op != 1 && op != 2) : (op != 0 && (op < 3 || op > 5))) ||
        (op != 3 && offset)) {
        send_err(BEE_DAL_ERR_DATA);
        return;
    }
    for (size_t i = op == 5 ? 19 : 8; i < f->length; ++i) {
        if (p[i]) { send_err(BEE_DAL_ERR_DATA); return; }
    }
    char values[64];
    if (op == 5) {
        size_t cfg = 12;
        unsigned hz = bee_dal_get_u16(p, &cfg);
        unsigned vpp = p[cfg++];
        uint32_t duration = bee_dal_get_u32(p, &cfg);
        for (unsigned i = 8; i < 12; ++i) {
            if (!p[i] || p[i] > 4) { send_err(BEE_DAL_ERR_DATA); return; }
        }
        if (p[8] == p[9] || p[10] == p[11] ||
            ((hz || vpp) && (hz < 50 || hz > 800 || !vpp || vpp > 250)) || duration > 86400u) {
            send_err(BEE_DAL_ERR_DATA);
            return;
        }
        snprintf(values, sizeof(values), "%u %u %u %u %u %u %lu",
                 p[8], p[9], p[10], p[11], hz, vpp, (unsigned long)duration);
    }
    if (op != 3) {
        if (collect_submit(op, token, op == 5 ? values : NULL)) send_err(BEE_DAL_ERR_DATA);
        else if (control) send_ack_uptime(f);
        else send_ack(f, out, sizeof(out));
        return;
    }

    exp_csp_state_t state;
    char detail[128];
    if (exp_csp_collect_result(collect_ticket(token), &state, detail, sizeof(detail))) {
        send_err(BEE_DAL_ERR_DATA);
        return;
    }
    size_t length = state == EXP_CSP_DONE || state == EXP_CSP_FAILED ? strlen(detail) : 0;
    if (offset > length || (offset && offset == length)) {
        send_err(BEE_DAL_ERR_DATA);
        return;
    }
    out[0] = (uint8_t)state;
    out[1] = (uint8_t)length;
    out[2] = offset;
    size_t count = length - offset;
    if (count > sizeof(out) - 3) count = sizeof(out) - 3;
    memcpy(out + 3, detail + offset, count);
    send_ack(f, out, sizeof(out));
}

static void handle_fld_cfg(const bee_dal_tc_frame_t *f)
{
    uint8_t out[32] = {0};
    char command[96], reply[4096];
    const uint8_t *p = f->payload;
    if (f->length != 0 && f->length != 32) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    if (!f->length) {
        const uint8_t read_flow[32] = {4, 1, 4};  /* fluidic default: flow sensor 1 */
        unsigned err = flow_wire_cfg(read_flow, out);
        if (err) send_err(err); else send_ack(f, out, sizeof(out));
        return;
    }
    uint8_t pump_fields[32];
    if (f->type == 1 && f->length == 32) {
        if (p[0] == FLD_COLLECT_DEVICE) { handle_fld_collect(f); return; }
        if (p[0]==4 && p[2]>=3) {
            unsigned err=flow_wire_cfg(p,out);
            if (err) send_err(err); else send_ack(f,out,sizeof(out));
            return;
        }
        if (!fluid_cfg_decode(p, pump_fields)) {send_err(BEE_DAL_ERR_DATA);return;}
        p = pump_fields;
    }
    if (f->length != 32) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    uint32_t value = (uint32_t)p[4] | ((uint32_t)p[5]<<8) |
        ((uint32_t)p[6]<<16) | ((uint32_t)p[7]<<24);
    const char *expected = NULL;
    switch (p[1]) {
    case 8:
        if (value>1) break;
        snprintf(command,sizeof(command),"pump_type_set %s",value?"highdriver":"lowdriver");
        expected="Pump type"; goto execute;
    case 9:
        handle_fld_pump_detect(f, p); return;
    }
    send_err(BEE_DAL_ERR_DATA); return;
execute:
    if (exp_uart_command(command,reply,sizeof(reply))!=0) {send_err(BEE_DAL_ERR_UNKNOWN);return;}
    if (!strstr(reply,expected) ||
        (p[1]==8 && !strstr(reply,value?"Pump type: highdriver":"Pump type: lowdriver"))) {
        send_err(BEE_DAL_ERR_DATA);return;
    }
    memcpy(out,f->payload,32);
    send_ack(f,out,32);
}

static void handle_delivery_cfg(const bee_dal_tc_frame_t *f)
{
    const uint8_t get_delivery[32] = {1, 1, 2};
    if (f->length && f->length != 32) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    const uint8_t *request = f->length ? f->payload : get_delivery;
    if (request[0] != 1 || request[1] != 1) { send_err(BEE_DAL_ERR_DATA); return; }
    uint8_t out[32] = {0};
    unsigned err = dose_wire_cfg(request, out);
    if (err) send_err(err); else send_ack(f, out, sizeof(out));
}

static unsigned exp_profile_cfg(const uint8_t p[32], uint8_t out[32], bool tagged)
{
    static uint32_t cfg_tag; /* command dispatch is serialized */
    char command[96],reply[512];
    static const char digits[]="0123456789abcdef";
    memcpy(command,"thp_wire_cfg ",13);
    for (unsigned i=0;i<32;i++) {
        command[13+2*i]=digits[p[i]>>4];command[14+2*i]=digits[p[i]&15];
    }
    command[77]='\0';
    if (tagged) snprintf(command+77,sizeof(command)-77," %08x",++cfg_tag);
    if (exp_uart_command(command,reply,sizeof(reply))!=0) return BEE_DAL_ERR_UNKNOWN;
    const char *hex=strstr(reply,"THP_CFG ");
    if (!hex) return BEE_DAL_ERR_DATA;
    hex+=8;
    if (strlen(hex)<64) return BEE_DAL_ERR_DATA;
    if (tagged && (strncmp(hex+64,command+77,9) ||
        !strchr("\r\n",hex[73]))) return BEE_DAL_ERR_DATA;
    for (unsigned i=0;i<32;i++) {
        unsigned byte;int consumed=0;
        if (sscanf(hex+2*i,"%2x%n",&byte,&consumed)!=1 || consumed!=2) {
            return BEE_DAL_ERR_DATA;
        }
        out[i]=(uint8_t)byte;
    }
    if (out[0]!=p[0] || out[1]!=p[1] || out[2]!=p[2]) return BEE_DAL_ERR_DATA;
    return 0;
}

static void handle_thp_cfg(const bee_dal_tc_frame_t *f)
{
    if (f->length != 0 && f->length != 32) {
        send_err(BEE_DAL_ERR_TC_INVALID); return;
    }
    const uint8_t default_profile[32] = {0};
    const uint8_t *p = f->length ? f->payload : default_profile;
    if (f->length && p[0] != 1) {
        send_err(BEE_DAL_ERR_DATA); return;
    }
    if (p[0]>1 || p[1]>1 || p[2]>=(p[1]?2:1)) {send_err(BEE_DAL_ERR_DATA);return;}
    if (!p[0]) {
        for (unsigned i=3;i<32;i++) if (p[i]) {send_err(BEE_DAL_ERR_DATA);return;}
    } else if (!p[1]) {
        if (p[3] || p[4]) { send_err(BEE_DAL_ERR_DATA); return; }
        for (unsigned i=28;i<32;i++) if (p[i]) {send_err(BEE_DAL_ERR_DATA);return;}
    }
    uint8_t out[32];
    unsigned err=exp_profile_cfg(p,out,false);
    if (!err && !p[1] && (out[3] || out[4])) err = BEE_DAL_ERR_DATA;
    if (err) {send_err(err);return;}
    send_ack(f,out,32);
}

static unsigned exp_profile_ctl(uint8_t selector, uint8_t *out)
{
    unsigned kind=(selector>>2)&1u;
    char command[24],reply[256];
    snprintf(command,sizeof(command),"thp_wire_ctl %02x",selector);
    if (exp_uart_command(command,reply,sizeof(reply))!=0) return BEE_DAL_ERR_UNKNOWN;
    const char *hex=strstr(reply,"THP_CTL ");
    unsigned value;int consumed=0;
    if (!hex || sscanf(hex+8,"%2x%n",&value,&consumed)!=1 || consumed!=2 ||
        (value&7u)>(kind?4u:2u)) return BEE_DAL_ERR_DATA;
    uint8_t status=(uint8_t)value;
    if ((!!(status&0x80u))!=
        (kind?((status&7u)>=1u && (status&7u)<=3u):((status&7u)==1u))) {
        return BEE_DAL_ERR_DATA;
    }
    *out=status;
    return 0;
}

static void handle_thp_ctl(const bee_dal_tc_frame_t *f)
{
    if (f->length > 1) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    uint8_t selector = f->length ? f->payload[0] : 0;
    unsigned channel=selector&3u,kind=(selector>>2)&1u,action=(selector>>3)&3u;
    if ((selector&0xe0u) || (!kind && channel) || (kind && (channel>1u || action==3u))) {
        send_err(BEE_DAL_ERR_DATA);return;
    }
    uint8_t status;
    unsigned err=exp_profile_ctl(selector,&status);
    if (err) {send_err(err);return;}
    send_ack(f,&status,1);
}

static unsigned request_board_restart(uint8_t board)
{
    char reply[128];
    int failed;
    switch (board) {
    case BEE_DAL_BOARD_OBC: failed = obc_reboot_request(); break;
    case BEE_DAL_BOARD_EXP: failed = exp_uart_command("reset", reply, sizeof(reply)); break;
    case BEE_DAL_BOARD_PDU: failed = gui_pdu_reset(); break;
    default: return BEE_DAL_ERR_DATA;
    }
    return failed ? BEE_DAL_ERR_UNKNOWN : 0;
}

static void handle_board_restart(const bee_dal_tc_frame_t *f)
{
    const uint8_t *p = f->payload;
    if (f->length != 8) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    if (p[1] != 1 || p[2] != 1 || memcmp(p + 4, (uint8_t[4]){0}, 4)) {
        send_err(BEE_DAL_ERR_DATA);
        return;
    }
    unsigned err = request_board_restart(p[3]);
    if (err) send_err(err);
    else send_ack_uptime(f);
}

static void handle_delivery_ctl(const bee_dal_tc_frame_t *f)
{
    if (f->length!=8) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    if (f->payload[1]!=1) {send_err(BEE_DAL_ERR_DATA);return;}
    if (f->payload[0]==1) {
        unsigned err=dose_wire_ctl(f->payload,NULL);
        if (err) send_err(err); else send_ack_uptime(f);
        return;
    }
    send_err(BEE_DAL_ERR_DATA);
}

static bool icd_can_required(void)
{
    const char *enabled = getenv("DAL_EXP_CSP_ENABLE");
    return !enabled || strcmp(enabled, "0") != 0;
}

static void handle_delivery_stat(const bee_dal_tc_frame_t *f)
{
    if (f->length) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    uint8_t dose[32] = {0};
    unsigned err = dose_wire_status(dose);
    if (err) { send_err(err); return; }
    unsigned summary;
    if (dose[4] || dose[3] == 13) summary = 5;
    else if (dose[5] & 1) summary = dose[6] ? dose[6] : 6;
    else if (dose[3] == 11) summary = 4;
    else summary = 0;
    uint8_t out = (uint8_t)(summary << 5);
    send_ack(f,&out,1);
}

static void handle_fld_ctl(const bee_dal_tc_frame_t *f)
{
    const uint8_t *p=f->payload;
    char command[96], reply[512];
    uint32_t value;
    if (f->length!=8) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    if (p[0] == FLD_COLLECT_DEVICE) { handle_fld_collect(f); return; }
    value=(uint32_t)p[4]|((uint32_t)p[5]<<8)|((uint32_t)p[6]<<16)|((uint32_t)p[7]<<24);
    if (p[0]==4) {
        unsigned err=flow_wire_ctl(p);
        if (err) send_err(err); else send_ack_uptime(f);
        return;
    }
    if ((p[0]==2 || p[0]==3) && p[3]==0) {
        const char *prefix=p[0]==2?"pump":"pump4";
        if (p[2]<=1 && p[1]==1 && value==0)
            snprintf(command,sizeof(command),"%s_%s",prefix,p[2]?"enable":"disable");
        else if (p[2]==2 && p[1]==1 &&
                 value>=(p[0]==2?8u:50u) && value<=(p[0]==2?1992u:800u))
            snprintf(command,sizeof(command),"%s_set_freq %u",prefix,value);
        else if (p[2]==3 && p[1]>=1 && p[1]<=(p[0]==2?1u:4u) && value<=(p[0]==2?150u:250u)) {
            if (p[0]==2) snprintf(command,sizeof(command),"pump_set_volt %u",value);
            else snprintf(command,sizeof(command),"pump4_set_volt %u %u",p[1]-1,value);
        } else {send_err(BEE_DAL_ERR_DATA);return;}
    } else {send_err(BEE_DAL_ERR_DATA);return;}
    if (exp_uart_command(command,reply,sizeof(reply))!=0) {send_err(BEE_DAL_ERR_UNKNOWN);return;}
    if (!strstr(reply,"Pump request QUEUED id=") &&
               !strstr(reply,"Pump enabled") && !strstr(reply,"Pump disabled") &&
               !strstr(reply,"Pump4 enabled") && !strstr(reply,"Pump4 disabled") &&
               !strstr(reply,"Pump value set")) {send_err(BEE_DAL_ERR_DATA);return;}
    if (p[0]!=1) {
        const char *queued=strstr(reply,"Pump request QUEUED id=");
        unsigned long id=0;
        if (queued) {
            if (sscanf(queued,"Pump request QUEUED id=%lu",&id)!=1 ||
                id==0 || id>UINT32_MAX) {send_err(BEE_DAL_ERR_DATA);return;}

        }
    }
    send_ack_uptime(f);
}

/* 01/19: one setting per write, followed by fresh readback of both motors. */
static bool rba_value_valid(unsigned field, unsigned value)
{
    switch (field) {
    case 1: return value >= 1 && value <= 1000;
    case 2: return value >= 1 && value <= 80;
    case 3: return value == 80 || value == 100 || value == 200 || value == 2000;
    case 4: return value <= 1;
    default: return false;
    }
}

static const char *rba_reply_line(const char *text, const char *prefix)
{
    size_t n = strlen(prefix);
    while (*text) {
        if (!strncmp(text, prefix, n)) return text;
        text += strcspn(text, "\r\n");
        text += strspn(text, "\r\n");
    }
    return NULL;
}

static bool rba_uint(const char *text, const char *key, uint32_t *out)
{
    const char *p = strstr(text, key);
    if (!p || (p != text && p[-1] != ' ') || p - text >= (ptrdiff_t)strcspn(text, "\r\n"))
        return false;
    p += strlen(key);
    if (!isdigit((unsigned char)*p)) return false;
    errno = 0;
    char *end;
    unsigned long value = strtoul(p, &end, 10);
    if (errno || value > UINT32_MAX || (*end && !isspace((unsigned char)*end))) return false;
    *out = (uint32_t)value;
    return true;
}

/* Return 0 for an unassigned input, 1..4 for PMU0..PML1, bit 7 for active high. */
static bool rba_limit_read(const char *reply, unsigned motor, const char *role, uint8_t *out)
{
    char prefix[32];
    snprintf(prefix, sizeof(prefix), "MOTOR%u %s=", motor, role);
    const char *line = rba_reply_line(reply, prefix);
    if (!line) return false;
    line += strlen(prefix);
    size_t n = strcspn(line, "\r\n");
    if (n == 4 && !strncmp(line, "none", n)) { *out = 0; return true; }
    const char *inputs[] = {"pmu0", "pmu1", "pml0", "pml1"};
    for (unsigned i = 0; i < 4; i++) {
        if (strncmp(line, inputs[i], 4)) continue;
        const char *suffix = line + 4;
        if (n == 4 + strlen(" Light-ON active_LOW") && !strncmp(suffix, " Light-ON active_LOW", n-4))
            { *out = i+1; return true; }
        if (n == 4 + strlen(" Light-ON active_HIGH") && !strncmp(suffix, " Light-ON active_HIGH", n-4))
            { *out = 0x80 | (i+1); return true; }
    }
    return false;
}

static unsigned rba_config_read(unsigned motor, uint16_t values[4], uint8_t limits[3])
{
    char cmd[48], reply[4096], prefix[24];
    snprintf(cmd, sizeof(cmd), "motor5_cfg_get %u", motor);
    if (exp_uart_sensor_command(cmd, reply, sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    snprintf(prefix, sizeof(prefix), "MOTOR%u mode=", motor);
    const char *header = rba_reply_line(reply, prefix);
    const char *cfg = header ? rba_reply_line(header, "max_speed_sps=") : NULL;
    if (!header) return BEE_DAL_ERR_DATA;
    const char *mode = header + strlen(prefix);
    if (!strncmp(mode, "MANUAL ", 7)) values[3] = 0;
    else if (!strncmp(mode, "OPERATION ", 10)) values[3] = 1;
    else return BEE_DAL_ERR_DATA;
    uint32_t speed, duty, hz;
    if (!cfg || !rba_uint(cfg, "max_speed_sps=", &speed) || !rba_uint(cfg, "drive_pct=", &duty) ||
        !rba_value_valid(1, speed) || !rba_value_valid(2, duty)) return BEE_DAL_ERR_DATA;

    snprintf(cmd, sizeof(cmd), "motor5_pwm_freq_get %u", motor);
    if (exp_uart_sensor_command(cmd, reply, sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    snprintf(prefix, sizeof(prefix), "motor=%u pwm_freq_hz=", motor);
    cfg = rba_reply_line(reply, prefix);
    if (!cfg || !rba_uint(cfg, "pwm_freq_hz=", &hz) || !rba_value_valid(3, hz))
        return BEE_DAL_ERR_DATA;
    values[0] = speed;
    values[1] = duty;
    values[2] = hz;
    snprintf(cmd, sizeof(cmd), "motor5_limit_get %u", motor);
    if (exp_uart_sensor_command(cmd, reply, sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    if (!rba_limit_read(reply, motor, "home", &limits[0]) ||
        !rba_limit_read(reply, motor, "min", &limits[1]) ||
        !rba_limit_read(reply, motor, "max", &limits[2])) return BEE_DAL_ERR_DATA;
    return 0;
}

static unsigned rba_wait_done(const char *command)
{
    char poll[48], reply[512];
    uint32_t ticket = 0;
    for (unsigned attempt = 0; attempt < 6; ++attempt) {
        if (exp_uart_sensor_command(command, reply, sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
        const char *line = rba_reply_line(reply, "DONE request=");
        bool done = line != NULL;
        if (!line) line = rba_reply_line(reply, "QUEUED request=");
        if (!line) line = rba_reply_line(reply, "ACCEPTED request=");
        uint32_t id;
        if (!line || !rba_uint(line, "request=", &id) || !id || (ticket && id != ticket))
            return BEE_DAL_ERR_DATA;
        if (done) return 0;
        ticket = id;
        snprintf(poll, sizeof(poll), "motor5_result %u", ticket);
        command = poll;
        usleep(20000);
    }
    return BEE_DAL_ERR_DATA;
}

static unsigned rba_config_write(unsigned motor, unsigned field, unsigned value)
{
    char cmd[80];
    if (field == 4) snprintf(cmd, sizeof(cmd), "motor5_mode_set %u %s", motor, value ? "operation" : "manual");
    else if (field == 3) snprintf(cmd, sizeof(cmd), "motor5_pwm_freq_set %u %u", motor, value);
    else snprintf(cmd, sizeof(cmd), "motor5_cfg_set %u %s %u", motor,
                  field == 1 ? "max_speed_sps" : "drive_pct", value);

    return rba_wait_done(cmd);
}

/* Accessed under g_dispatch_lock. Bypass pre-command CSP snapshots during actuator status verification. */
static time_t rba_live_status_until;
static uint64_t manual_burn_fired_ms;

static unsigned burn_command(const char *command, const char *expected)
{
    char reply[256];
    if (exp_uart_command(command, reply, sizeof(reply)) != 0) return BEE_DAL_ERR_UNKNOWN;
    return rba_reply_line(reply, expected) ? 0 : BEE_DAL_ERR_DATA;
}

static bool burn_config_read(uint8_t *out)
{
    char reply[256];
    if (exp_uart_command("burn_info", reply, sizeof(reply)) != 0) return false;
    const char *line = rba_reply_line(reply, "BURN_INFO ");
    unsigned ms, attempt, peak;
    if (!line || sscanf(line, "BURN_INFO %*u %*u %*u %u %u %u", &ms, &attempt, &peak) != 3 ||
        ms < 50 || ms > 30000 || peak > UINT16_MAX) return false;
    size_t off = 0;
    bee_dal_put_u16(out, &off, ms);
    bee_dal_put_u16(out, &off, attempt > UINT16_MAX ? UINT16_MAX : attempt);
    bee_dal_put_u16(out, &off, peak);
    return true;
}

static void handle_rba_cfg(const bee_dal_tc_frame_t *f)
{
    if (f->length != 0 && f->length != 32) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    unsigned field = 0, selected = 0, value = 0;
    bool burn_set = f->length && f->payload[0] == 2;
    if (f->length) {
        const uint8_t *p = f->payload;
        selected = p[1] - 1u;
        field = p[2];
        size_t off = 3;
        value = bee_dal_get_u16(p, &off);
        if (selected > 1 || (burn_set ? (selected != 1 || field != 1 || value < 50 || value > 30000) :
            (p[0] != 1 || !rba_value_valid(field, value))) || memcmp(p + 5, (uint8_t[27]){0}, 27)) {
            send_err(BEE_DAL_ERR_DATA);
            return;
        }
        unsigned err;
        if (burn_set) {
            char cmd[64];
            snprintf(cmd, sizeof(cmd), "burn_cfg_set 1 burn_time_ms %u", value);
            err = burn_command(cmd, "OK persisted");
        } else err = rba_config_write(selected, field, value);
        if (err) { send_err(err); return; }
    }

    uint8_t out[32] = {0};
    bool burn_valid = burn_config_read(out + 26);
    for (unsigned motor = 0; motor < 2; ++motor) {
        size_t off = motor * 6;
        uint16_t values[4];
        uint8_t *detail = out + 12 + 4 * motor;
        unsigned err = rba_config_read(motor, values, detail+1);
        if (err) {
            if (!burn_valid || (field && !burn_set)) { send_err(err); return; }
            memset(detail, 0, 4);
            continue;
        }
        if (!burn_set && field && motor == selected && values[field - 1] != value) {
            send_err(BEE_DAL_ERR_DATA);
            return;
        }
        detail[0] = values[3]+1; /* 1 manual, 2 operation */
        for (unsigned i = 0; i < 3; ++i) bee_dal_put_u16(out, &off, values[i]);
    }
    size_t burn_offset = 26;
    if (burn_set && (!burn_valid || bee_dal_get_u16(out, &burn_offset) != value)) {
        send_err(BEE_DAL_ERR_DATA); return;
    }
    send_ack(f, out, sizeof(out));
}

/* 01/1A: one fixed-width manual motor request, translated to the EXP CLI. */
static void handle_rba_ctl(const bee_dal_tc_frame_t *f)
{
    if (f->length!=8) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    const uint8_t *p=f->payload;
    uint32_t value=(uint32_t)p[4]|((uint32_t)p[5]<<8)|
        ((uint32_t)p[6]<<16)|((uint32_t)p[7]<<24);
    int32_t signed_value=(int32_t)value;
    char command[96],reply[512];
    unsigned device = p[0], channel = p[1], action = p[2], speed = p[3];
    if (device == 2 || device == 0xA2) {
        if (speed || value || channel < 1 || channel > 2) { send_err(BEE_DAL_ERR_DATA); return; }
        const char *expected;
        if (device == 2 && channel == 2 && (action == 1 || action == 2)) {
            snprintf(command, sizeof(command), "burn_%s 1", action == 1 ? "arm" : "fire");
            expected = action == 1 ? "OK armed" : "OK firing";
        } else if (device == 0xA2 && channel == 1 && action == 6) {
            strcpy(command, "burn_abort");
            expected = "OK both outputs off";
        } else { send_err(BEE_DAL_ERR_DATA); return; }
        unsigned err = burn_command(command, expected);
        struct timespec now;
        clock_gettime(CLOCK_MONOTONIC, &now);
        rba_live_status_until = now.tv_sec + 36;
        manual_burn_fired_ms = !err && action == 2 ?
            (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000 : 0;
        if (err) send_err(err); else send_ack_uptime(f);
        return;
    }
    bool motor_group = device == 0xA1;
    if ((motor_group && (channel != 1 || (action != 1 && action != 6 && action != 7 && action != 8))) ||
        (!motor_group && (device != 1 || channel < 1 || channel > 2 ||
                     (action != 2 && action != 3 && action != 4 && action != 5 && action != 6 && action != 9 && action != 10))) ||
        speed > 200 || (action != 10 && (action < 2 || action > 4) && (speed || value))) {
        send_err(BEE_DAL_ERR_DATA);return;
    }
    unsigned motor = channel-1;
    switch (action) {
    case 1: snprintf(command,sizeof(command),"motor5_init");break;
    case 2:
    case 10:
        if (!signed_value || signed_value==INT32_MIN) {send_err(BEE_DAL_ERR_DATA);return;}
        if (action == 10) {
            uint16_t settings[4];
            uint8_t limits[3];
            unsigned err = rba_config_read(motor, settings, limits);
            if (err) { send_err(err); return; }
            if (settings[3] != 1 || (system_experiment_internal() && !limits[0]) || !limits[1] || !limits[2] ||
                (limits[1]&0x7f) == (limits[2]&0x7f)) {
                send_err(BEE_DAL_ERR_DATA); return;
            }
        }
        if (speed) snprintf(command,sizeof(command),"motor5_move %u %d %u",motor,signed_value,speed);
        else snprintf(command,sizeof(command),"motor5_move %u %d",motor,signed_value);
        break;
    case 3:
        if (speed) snprintf(command,sizeof(command),"motor5_goto %u %d %u",motor,signed_value,speed);
        else snprintf(command,sizeof(command),"motor5_goto %u %d",motor,signed_value);
        break;
    case 4:
        if (value!=1 && value!=UINT32_MAX) {send_err(BEE_DAL_ERR_DATA);return;}
        if (speed) snprintf(command,sizeof(command),"motor5_run %u %s %u",motor,value==1?"cw":"ccw",speed);
        else snprintf(command,sizeof(command),"motor5_run %u %s 0",motor,value==1?"cw":"ccw");
        break;
    case 5:
        snprintf(command,sizeof(command),"motor5_home %u",motor);break;
    case 6: snprintf(command,sizeof(command),"motor5_stop %s",motor_group?"all":motor==0?"0":"1");break;
    case 7: snprintf(command,sizeof(command),"motor5_disable");break;
    case 8: {
        unsigned err = rba_wait_done("drv8910_fault_clear");
        if (err) { send_err(err); return; }
        struct timespec now;
        clock_gettime(CLOCK_MONOTONIC, &now);
        if (rba_live_status_until < now.tv_sec + 5)
            rba_live_status_until = now.tv_sec + 5;
        send_ack_uptime(f);
        return;
    }
    case 9: snprintf(command,sizeof(command),"motor5_stop %u hold",motor);break;
    default: send_err(BEE_DAL_ERR_DATA);return;
    }
    if (exp_uart_command(command,reply,sizeof(reply))!=0) {send_err(BEE_DAL_ERR_UNKNOWN);return;}
    if (action==6 || action==7 || action==9) {
        const char *accepted=action==6?"STOP_REQUESTED":
                             action==7?"DISABLE_REQUESTED":"STOP_HOLD_REQUESTED";
        if (!strstr(reply,accepted)) {
            send_err(BEE_DAL_ERR_DATA);return;
        }
        send_ack_uptime(f);
        return;
    }
    static const char *const states[]={"QUEUED","ACCEPTED","DONE","INVALID","BUSY",
        "NOT_READY","REFUSED","NOT_HOMED","LIMIT_REACHED","FAULT","POWER_LOST",
        "CANCELLED","STORAGE_ERROR","NOT_FOUND","LIMIT_INVALID","POWER_OFF",
        "SPI_ERROR","WRONG_DEVICE"};
    unsigned code=0;
    const char *line=NULL;
    for (;code<sizeof(states)/sizeof(*states);code++) {
        const char *candidate=strstr(reply,states[code]);
        if (candidate && candidate[strlen(states[code])]==' ' &&
            !strncmp(candidate+strlen(states[code])+1,"request=",8)) {
            line=candidate;break;
        }
    }
    unsigned long id;long position;
    if (!line || sscanf(line,"%*s request=%lu position=%ld",&id,&position)!=2 ||
        id==0 || id>UINT32_MAX || position<INT32_MIN || position>INT32_MAX ||
        code>=3) {send_err(BEE_DAL_ERR_DATA);return;}
    if (g_local_reply) g_local_reply->motor_ticket=(uint32_t)id;
    send_ack_uptime(f);
}

static void handle_fld_stat(const bee_dal_tc_frame_t *f)
{
    char reply[256];
    uint8_t out[16];
    if (f->length) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    if (exp_csp_icd_status(1, out, sizeof(out)) == 0) {
        if ((out[0]&0xf0u) || (out[1]&0xf0u) || out[3]>2 ||
            out[13] || out[14] || out[15]) {send_err(BEE_DAL_ERR_DATA);return;}
        flow_wire_summary(out+13,!icd_can_required());
        send_ack(f,out,sizeof(out));return;
    }
    if (icd_can_required()) {send_err(BEE_DAL_ERR_UNKNOWN);return;}
    if (exp_uart_cached_command("fld_wire_stat",reply,sizeof(reply))!=0) {
        send_err(BEE_DAL_ERR_UNKNOWN);return;
    }
    const char *data=strstr(reply,"FLD_STAT ");
    if (!data) {send_err(BEE_DAL_ERR_DATA);return;}
    data+=9;
    for (unsigned i=0;i<16;i++) {
        unsigned byte;
        if (!isxdigit((unsigned char)data[2*i]) ||
            !isxdigit((unsigned char)data[2*i+1])) {send_err(BEE_DAL_ERR_DATA);return;}
        if (sscanf(data+2*i,"%2x",&byte)!=1) {send_err(BEE_DAL_ERR_DATA);return;}
        out[i]=(uint8_t)byte;
    }
    if ((data[32]>='0' && data[32]<='9') ||
        (data[32]>='a' && data[32]<='f') ||
        (data[32]>='A' && data[32]<='F') ||
        (out[0]&0xf0u) || (out[1]&0xf0u) || out[3]>2 ||
        out[13] || out[14] || out[15]) {send_err(BEE_DAL_ERR_DATA);return;}
    flow_wire_summary(out+13,1);
    send_ack(f,out,sizeof(out));
}

/* EXP still reports both physical wires. Keep the motor/limit bits and
 * publish only wire 1 at its original offsets on both status paths. */
static void send_rba_status(const bee_dal_tc_frame_t *f, uint8_t p[16])
{
    p[1] &= 0x0f;
    if ((p[0] & 0xc0u) || (p[1] & ~p[2] & 15u) || p[4] > 5 || p[5] > 5 ||
        p[14] > 200 || p[15] > 200 || (p[2] >> 4) > 7 ||
        (!(p[3] & 0x80) && ((p[2] | p[3]) & 0xf0)) ||
        ((p[3] & 0x40) && !(p[3] & 0x30))) {
        send_err(BEE_DAL_ERR_DATA);
        return;
    }
    if ((p[3] & 0x30) && !(p[3] & 0x40)) {
        /* The other wire owns the shared driver. No wire-1 phase is available. */
        p[3] &= 0x0f;
        p[2] &= 0x0f;
    }
    send_ack(f, p, 16);
}

static void handle_rba_stat(const bee_dal_tc_frame_t *f)
{
    if (f->length) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    uint8_t cached[16];
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    bool manual_burn = manual_burn_fired_ms && now.tv_sec < rba_live_status_until;
    if (!system_experiment_internal() &&
        ((manual_burn && exp_csp_manual_burn_status(manual_burn_fired_ms, cached) == 0) ||
         (now.tv_sec >= rba_live_status_until && exp_csp_icd_status(2, cached, sizeof(cached)) == 0))) {
        send_rba_status(f, cached);
        return;
    }
    char reply[256];
    /* A manually requested status must work when periodic CSP polling is off
     * or the cache is stale. Query the MCU once on this request only. */
    if ((manual_burn ? exp_uart_sensor_command : exp_uart_command)
            ("rba_wire_stat", reply, sizeof(reply)) != 0) {
        send_err(BEE_DAL_ERR_UNKNOWN);return;
    }
    const char *hex=strstr(reply,"RBA_STAT ");
    if (!hex) {send_err(BEE_DAL_ERR_DATA);return;}
    hex+=9;
    uint8_t out[16];
    for (unsigned i=0;i<sizeof(out);i++) {
        unsigned value;
        if (!isxdigit((unsigned char)hex[2*i]) ||
            !isxdigit((unsigned char)hex[2*i+1]) ||
            sscanf(hex+2*i,"%2x",&value)!=1) {send_err(BEE_DAL_ERR_DATA);return;}
        out[i]=(uint8_t)value;
    }
    if (isxdigit((unsigned char)hex[32])) {send_err(BEE_DAL_ERR_DATA);return;}
    send_rba_status(f, out);
}

/* Read the PI worker's accepted pixel sample, including its run phase. */
static void send_profile_sample(const bee_dal_tc_frame_t *f)
{
    unsigned index=f->payload[1];
    if (index<1 || index>2 || memcmp(f->payload+3,(uint8_t[29]){0},29)) {
        send_err(BEE_DAL_ERR_DATA); return;
    }
    HkIrProfile pi;
    if (exp_csp_ir_profile(index-1, &pi)) { send_err(BEE_DAL_ERR_UNKNOWN); return; }
    uint8_t out[32]={3,index,1,pi.state & 7u,pi.valid,pi.x,pi.y};
    size_t off=7;
    bee_dal_put_u32(out,&off,(uint32_t)pi.centi_c);
    send_ack(f,out,sizeof(out));
}

static void handle_thm_cfg(const bee_dal_tc_frame_t *f)
{
    if (f->length != 0 && f->length != 32) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    if (f->length && f->payload[0]==3 && f->payload[2]==1) {send_profile_sample(f);return;}
    if (f->length && (f->payload[0]==3 || f->payload[0]==0xa3)) {
        uint8_t record[32], out[32];
        memcpy(record,f->payload,sizeof(record));
        bool set=record[0]==0xa3;
        unsigned index=record[1];
        if (!index || index>2 || record[2] ||
            (!set && memcmp(record+3,(uint8_t[29]){0},29)) ||
            (set && (record[3]!=index-1 || record[6]!=1 || record[7]!=1))) {
            send_err(BEE_DAL_ERR_DATA);return;
        }
        record[0]=set; record[1]=1; record[2]=index-1;
        unsigned err=exp_profile_cfg(record,out,set);
        if (set) exp_csp_refresh_ir(index-1);
        if (err) {send_err(err);return;}
        out[0]=3; out[1]=index; out[2]=0;
        send_ack(f,out,sizeof(out));return;
    }
    if (f->length && !thermal_set_valid(f->payload)) { send_err(BEE_DAL_ERR_DATA); return; }
    char command[80]="thm_cfg";
    if (f->length) {
        strcpy(command,"thm_cfg set ");
        for (unsigned i=0;i<32;i++) snprintf(command+12+2*i,3,"%02x",f->payload[i]);
    }
    char reply[512];
    if (exp_uart_command(command,reply,sizeof(reply))!=0) { send_err(BEE_DAL_ERR_UNKNOWN); return; }
    char *marker=strstr(reply,"THM_CFG ");
    if (!marker || strlen(marker+8)<64) { send_err(BEE_DAL_ERR_DATA); return; }
    marker+=8;
    uint8_t payload[32];
    for (unsigned i=0;i<32;i++) {
        int hi=thermal_hex(marker[2*i]),lo=thermal_hex(marker[2*i+1]);
        if (hi<0 || lo<0) { send_err(BEE_DAL_ERR_DATA); return; }
        payload[i]=(uint8_t)((hi<<4)|lo);
    }
    if (payload[0]!=2 || payload[1]!=0x3f) { send_err(BEE_DAL_ERR_DATA); return; }
    send_ack(f,payload,32);
}

static void handle_thm_ctl(const bee_dal_tc_frame_t *f)
{
    if (f->length!=8) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    const uint8_t *p=f->payload;
    if (p[0]==3) {
        if (!p[1] || p[1]>2 || p[2]>1 || memcmp(p+3,(uint8_t[5]){0},5)) {
            send_err(BEE_DAL_ERR_DATA);return;
        }
        static uint32_t ctl_tag;
        unsigned selector=4u+(p[1]-1u)+((p[2]?1u:2u)<<3);
        char command[40],reply[256],expected[40];
        snprintf(command,sizeof(command),"thp_wire_ctl %02x %08x",selector,++ctl_tag);
        snprintf(expected,sizeof(expected),"\nIR_ACK %02x %08x 0",selector,ctl_tag);
        int result=exp_uart_sensor_command(command,reply,sizeof(reply));
        exp_csp_refresh_ir(p[1]-1);
        const char *ack=result ? NULL : strstr(reply,expected);
        if (result) send_err(BEE_DAL_ERR_UNKNOWN);
        else if (!ack || !strchr("\r\n",ack[strlen(expected)])) send_err(BEE_DAL_ERR_DATA);
        else send_ack_uptime(f);
        return;
    }
    uint32_t duration=(uint32_t)p[4]|((uint32_t)p[5]<<8)|
        ((uint32_t)p[6]<<16)|((uint32_t)p[7]<<24);
    if ((p[0]!=1 && p[0]!=2) || !p[1] || p[1]>(p[0]==1?4:2) || p[2]>3 || p[3]>100 ||
        (p[2]==0 && (p[3] || duration)) ||
        (p[2]==1 && (!p[3] || (p[0]==2 && duration) || (p[0]==1 && (!duration || duration>600000)))) ||
        (p[2]>=2 && (p[0]!=2 || p[3] || duration))) {send_err(BEE_DAL_ERR_DATA);return;}
    char command[80],reply[256];
    snprintf(command,sizeof(command),"thm_wire_ctl %u %u %u %u %lu",
             p[0]-1u,p[1]-1u,p[2],p[3],(unsigned long)duration);
    if (exp_uart_command(command,reply,sizeof(reply))!=0) {send_err(BEE_DAL_ERR_UNKNOWN);return;}
    unsigned state,duty;unsigned long id;
    char *marker=strstr(reply,"THM_CTL ");
    if (!marker || sscanf(marker,"THM_CTL %u %u %lu",&state,&duty,&id)!=3 ||
        state>2 || duty>100 || id>UINT32_MAX) {send_err(BEE_DAL_ERR_DATA);return;}
    (void)id;
    send_ack_uptime(f);
}

static void handle_thm_stat(const bee_dal_tc_frame_t *f)
{
    if (f->length!=0) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    uint8_t cached[8];
    if (exp_csp_thermal_status(cached) == 0) {
        for (unsigned i=0;i<6;i++)
            if ((cached[i]&0x7fu)>100u || (i<4 && (cached[i]&0x80u) && !(cached[i]&0x7fu))) {
                send_err(BEE_DAL_ERR_DATA);return;
            }
        send_ack(f,cached,sizeof(cached));return;
    }
    if (icd_can_required()) {send_err(BEE_DAL_ERR_UNKNOWN);return;}
    char reply[256];
    if (exp_uart_command("thm_wire_stat all",reply,sizeof(reply))!=0) {
        send_err(BEE_DAL_ERR_UNKNOWN);return;
    }
    char *marker=strstr(reply,"THM_STAT6 ");
    if (!marker || strlen(marker+10)<12u) {send_err(BEE_DAL_ERR_DATA);return;}
    marker+=10;
    uint8_t out[8]={0};
    for (unsigned i=0;i<6u;i++) {
        int hi=thermal_hex(marker[2*i]),lo=thermal_hex(marker[2*i+1]);
        if (hi<0 || lo<0) {send_err(BEE_DAL_ERR_DATA);return;}
        out[i]=(uint8_t)((hi<<4)|lo);
        if ((out[i]&0x7fu)>100u || (i<4 && (out[i]&0x80u)!=0 && (out[i]&0x7fu)==0)) {
            send_err(BEE_DAL_ERR_DATA);return;
        }
    }
    out[6]=out[7]=0xff; /* UART-only mode has no PI telemetry cache. */
    send_ack(f,out,sizeof(out));
}

static void handle_uvc_cfg(const bee_dal_tc_frame_t *f)
{
    if (f->length != 0 && f->length != 32) {
        send_err(BEE_DAL_ERR_TC_INVALID); return;
    }
    const uint8_t *p = f->payload;
    if (f->length == 32 && p[0] == 1 && p[3] == 2) {
        size_t offset = 4;
        uint32_t seconds = bee_dal_get_u32(p, &offset);
        if (p[2] || memcmp(p + 8, (uint8_t[24]){0}, 24) || uvc_auto_configure(p[1], seconds)) {
            send_err(BEE_DAL_ERR_TC_INVALID);
            return;
        }
        send_ack(f, p, 32);
        return;
    }
    if (f->length && p[0] == 3) {
        if (ir_camera_config(p)) { send_err(BEE_DAL_ERR_DATA); return; }
        send_ack(f,p,32); return;
    }
    uint8_t camera = f->length ? p[1] : 1;
    uint16_t mask = f->length == 32 ? (uint16_t)p[4] | ((uint16_t)p[5] << 8) : 0;
    if (camera < 1 || camera > 4 || (f->length == 32 &&
        (p[0] != 1 || p[2] || p[3]!=1 || p[6]!=(mask & 1) || p[7] || f->payload[31] > 100 || (mask & 0xe000) ||
         (f->payload[31] && !(mask & (1u << 12)))))) {
        send_err(BEE_DAL_ERR_DATA); return;
    }
    if (uvc_video_active()) { send_err(BEE_DAL_ERR_DATA); return; }
    const char *tool = getenv("DAL_USB_CAM_TOOL");
    if (!tool || !*tool) tool = "/home/root/tools/bin/usb_cam";
    char camera_arg[2] = {(char)('0' + camera), 0};
    char hex[65] = {0};
    if (f->length == 32) {
        /* usb_cam retains its on-disk schema and FOURCC representation. */
        uint8_t profile[32] = {camera, 1, p[4], p[5]};
        if (mask & 1) memcpy(profile+4,"MJPG",4);
        memcpy(profile+8,p+8,24);
        for (size_t i=0;i<32;++i) snprintf(hex+2*i,3,"%02x",profile[i]);
    }
    int pipes[2];
    if (pipe(pipes)) { send_err(BEE_DAL_ERR_UNKNOWN); return; }
    pid_t pid = fork();
    if (pid < 0) { close(pipes[0]); close(pipes[1]); send_err(BEE_DAL_ERR_UNKNOWN); return; }
    if (pid == 0) {
        dup2(pipes[1], STDOUT_FILENO);
        close(pipes[0]); close(pipes[1]);
        if (f->length != 32) execl(tool, tool, camera_arg, "--uvc-get", (char *)NULL);
        else execl(tool, tool, camera_arg, "--uvc-set", hex, (char *)NULL);
        _exit(127);
    }
    close(pipes[1]);
    char output[128] = {0}; size_t used = 0;
    while (used < sizeof(output) - 1) {
        ssize_t n = read(pipes[0], output + used, sizeof(output) - 1 - used);
        if (n <= 0) break;
        used += (size_t)n;
    }
    close(pipes[0]);
    int status = 0;
    if (waitpid(pid, &status, 0) < 0 || !WIFEXITED(status) || WEXITSTATUS(status) != 0 || used < 64) {
        send_err(BEE_DAL_ERR_DATA); return;
    }
    uint8_t reply[32];
    for (size_t i = 0; i < 32; ++i) {
        unsigned value;
        if (sscanf(output + 2 * i, "%2x", &value) != 1) { send_err(BEE_DAL_ERR_DATA); return; }
        reply[i] = (uint8_t)value;
    }
    if (reply[0] != camera || reply[1] != 1) { send_err(BEE_DAL_ERR_DATA); return; }
    if ((reply[2]&1) && memcmp(reply+4,"MJPG",4)) { send_err(BEE_DAL_ERR_DATA); return; }
    /* A resolution SET succeeds only for the MJPG dimensions the helper verified. */
    if ((reply[2] & mask & 7u) != (mask & 7u) ||
        ((mask & 2u) && memcmp(reply + 8, p + 8, 2) != 0) ||
        ((mask & 4u) && memcmp(reply + 10, p + 10, 2) != 0)) {
        send_err(BEE_DAL_ERR_DATA);
        return;
    }
    reply[4]=reply[2]; reply[5]=reply[3]; reply[6]=reply[4]&1; reply[7]=0;
    reply[0]=1; reply[1]=camera; reply[2]=0; reply[3]=1;
    send_ack(f, reply, sizeof(reply));
}

static void handle_uvc_ctl(const bee_dal_tc_frame_t *f)
{
    if (f->length != 8) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    const uint8_t *p = f->payload;
    size_t off = 4;
    uint32_t id = bee_dal_get_u32(p, &off);
    int rc;
    if (p[0]==1 && !p[2] && p[3]==1)
        rc = uvc_capture_queue(p[1], id, 0);
    else if (p[0]==1 && p[3]==2 && p[2]>=1 && p[2]<=60)
        rc = uvc_capture_queue(p[1], id, p[2]);
    else if (p[0]==1 && p[3]==3 && !p[2])
        rc = uvc_record_stop(p[1], id);
    else if (p[0] == 1 && (p[3] == 4 || p[3] == 5)) {
        if (p[1] < 1 || p[1] > 4 || p[2] || !id) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
        rc = uvc_auto_control(p[1], p[3] == 4);
    }
    else if (p[0]==3 && !p[2])
        rc = ir_camera_control(p[1],p[3],id);
    else rc = -2;
    if (rc) { send_err(BEE_DAL_ERR_DATA); return; }
    send_ack_uptime(f);
}

static void handle_uvc_stat(const bee_dal_tc_frame_t *f)
{
    if (f->length) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    uint8_t summary[6];
    uint8_t auto_mask = uvc_capture_summary(summary);
    /* USB: one nibble per camera; 4 capture failure, 5 missing output. */
    for (unsigned i=0;i<4;++i) {
        unsigned shift=(i%2)*4;
        if (((summary[2+i/2]>>shift)&15)==2 && ((summary[i/2]>>shift)&15)==4) summary[i/2] |= 1u<<shift;
    }
    summary[2] = auto_mask & 0x0f;
    summary[3] = 0;
    ir_camera_summary(summary + 4);
    send_ack(f, summary, sizeof(summary));
}


/* ICD 01/03: selected global rail mask (bits 0..12), desired on (13),
 * force EXP off (14), reserved (15). GET is empty. TM: on[12:0],
 * full-board readback-valid flags OBC/EXP/PDU in bits 13/14/15. */
static void handle_power_en(const bee_dal_tc_frame_t *f)
{
    if (f->length != 0 && f->length != 2) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    size_t at = 0;
    uint16_t request = f->length ? bee_dal_get_u16(f->payload, &at) : 0;
    uint16_t selected = request & 0x1fffu;
    bool on = (request & 0x2000u) != 0, force = (request & 0x4000u) != 0;
    if (f->length && (!selected || (request & 0x8000u) ||
        (force && (on || (selected & ~0x0700u))))) {
        send_err(BEE_DAL_ERR_DATA);return;
    }
    static const unsigned shifts[] = {0, 8, 11};
    static const uint16_t masks[] = {0xff, 7, 3};
    uint16_t status = 0; bool any = false, failed = false;
    for (unsigned i = 0; i < 3; ++i) {
        uint16_t select = (selected >> shifts[i]) & masks[i];
        power_en_result_t result = {0};
        uint8_t flags = force && i == 1 ? POWER_EN_FORCE_OFF : 0;
        if (i == 2 && on && selected == 0x1fffU) flags = POWER_EN_DEFAULT_VOUT;
        int rc = power_en_execute((uint8_t)(3 + i), select, on ? select : 0, flags, &result);
        if (!rc) {
            status |= (uint16_t)((result.on & result.known & masks[i]) << shifts[i]);
            if ((result.known & masks[i]) == masks[i]) status |= (uint16_t)(1u << (13 + i));
            any = true;
        }
        if (select && (rc || result.failed || (select & ~result.known))) failed = true;
    }
    if (failed || !any) {send_err(BEE_DAL_ERR_DATA);return;}
    uint8_t out[2]; at = 0; bee_dal_put_u16(out, &at, status);
    send_ack(f, out, sizeof(out));
}

static void handle_power_stat(const bee_dal_tc_frame_t *f)
{
    if (f->length!=1 || f->payload[0]>3) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    uint8_t payload[POWER_STAT_V12_MAX_PAYLOAD];size_t length=0;
    if (power_stat_report(f->payload[0],payload,sizeof(payload),&length)!=0 || length>200) {
        send_err(BEE_DAL_ERR_DATA);return;
    }
    send_ack(f,payload,(uint16_t)length);
}

static bool set_hw_rtc(time_t epoch)
{
    int fd = open(DAL_OBC_RTC_DEVICE, O_RDONLY);
    if (fd < 0) {
        fprintf(stderr, "[BEE-DAL] sys_rtc: open %s failed: %s\n",
                DAL_OBC_RTC_DEVICE, strerror(errno));
        return false;
    }

    struct tm tm_utc;
    gmtime_r(&epoch, &tm_utc);

    struct rtc_time rtc_tm;
    memset(&rtc_tm, 0, sizeof(rtc_tm));
    rtc_tm.tm_sec  = tm_utc.tm_sec;
    rtc_tm.tm_min  = tm_utc.tm_min;
    rtc_tm.tm_hour = tm_utc.tm_hour;
    rtc_tm.tm_mday = tm_utc.tm_mday;
    rtc_tm.tm_mon  = tm_utc.tm_mon;
    rtc_tm.tm_year = tm_utc.tm_year;

    bool ok = (ioctl(fd, RTC_SET_TIME, &rtc_tm) == 0);
    if (!ok)
        fprintf(stderr, "[BEE-DAL] sys_rtc: RTC_SET_TIME on %s failed: %s\n",
                DAL_OBC_RTC_DEVICE, strerror(errno));

    close(fd);
    return ok;
}

static void handle_sys_rtc(const bee_dal_tc_frame_t *f)
{
    bool set_clock = f->length == 4;
    size_t off = 0;
    if (g_local_reply && f->length == 8) {
        const uint8_t *p = f->payload;
        if (p[2] || p[3]) { send_err(BEE_DAL_ERR_DATA); return; }
        set_clock = p[0] == 1 && p[1] == 1;
        off = 4;
        if (!set_clock) {
            if (memcmp(p+4, (uint8_t[4]){0}, 4)) { send_err(BEE_DAL_ERR_DATA); return; }
            int failed;
            if (p[0] == 1 && p[1] == 0) failed = 0;
            else if (p[0] >= BEE_DAL_BOARD_OBC && p[0] <= BEE_DAL_BOARD_PDU && p[1] == 1)
                failed = request_board_restart(p[0]);
            else if (p[0] == 4 && p[1] == 2) failed = gui_pdu_enter_bootloader();
            else { send_err(BEE_DAL_ERR_DATA); return; }
            if (failed) { send_err(BEE_DAL_ERR_UNKNOWN); return; }
        }
    } else if (f->length != 0 && f->length != 4) {
        send_err(BEE_DAL_ERR_TC_INVALID);
        return;
    }
    if (set_clock) {
        uint32_t epoch = bee_dal_get_u32(f->payload, &off);
        if (rtc_simulated()) {
            time_t host_now = time(NULL);
            if (host_now == (time_t)-1) { send_err(BEE_DAL_ERR_UNKNOWN); return; }
            atomic_store(&g_rtc_sim_offset, (int64_t)epoch - (int64_t)host_now);
        } else {
            struct timespec ts = { .tv_sec = (time_t)epoch, .tv_nsec = 0 };
            if (clock_settime(CLOCK_REALTIME, &ts) != 0) {
                fprintf(stderr, "[BEE-DAL] sys_rtc: clock_settime failed: %s\n", strerror(errno));
                send_err(BEE_DAL_ERR_UNKNOWN);
                return;
            }
            (void)set_hw_rtc((time_t)epoch);
        }
    }

    time_t now = time(NULL);
    if (now == (time_t)-1) { send_err(BEE_DAL_ERR_UNKNOWN); return; }
    if (rtc_simulated()) now = (time_t)((int64_t)now + atomic_load(&g_rtc_sim_offset));
    uint8_t payload[4];
    size_t  poff = 0;
    bee_dal_put_u32(payload, &poff, (uint32_t)now);
    send_ack(f, payload, (uint16_t)poff);
}

/* =========================================================================
 * Data transfer state -- snapshot generation id from the last dat_lst
 * ========================================================================= */
static uint32_t g_dat_snap_id      = 0;
static bool     g_dat_selected     = false;
static uint8_t  g_dat_data_type    = 0;
static uint32_t g_dat_index        = 0;
static uint16_t g_dat_chunk_size   = 0;

static void handle_dat_lst(const bee_dal_tc_frame_t *f)
{
    if (f->length != 1) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    uint8_t mark_filt = f->payload[0];
    g_dat_selected = false;

    uint32_t hk_count = 0, sci1_count = 0, sci2_count = 0;
    if (bee_dal_files_scan(mark_filt, &g_dat_snap_id, &hk_count, &sci1_count, &sci2_count) != XERR_OK) {
        send_err(BEE_DAL_ERR_DATA); return;
    }

    uint8_t payload[12];
    size_t  off = 0;
    bee_dal_put_u32(payload, &off, hk_count);
    bee_dal_put_u32(payload, &off, sci1_count);
    bee_dal_put_u32(payload, &off, sci2_count);
    send_ack(f, payload, (uint16_t)off);
}

static void handle_dat_sel(const bee_dal_tc_frame_t *f)
{
    if (f->length != 7) { send_err(BEE_DAL_ERR_TC_INVALID); return; }

    size_t   off        = 0;
    uint8_t  data_type   = bee_dal_get_u8(f->payload, &off);
    uint32_t data_index  = bee_dal_get_u32(f->payload, &off);
    uint16_t chunk_size  = bee_dal_get_u16(f->payload, &off);

    if (data_type > BEE_DAL_DATA_TYPE_SCI2) { send_err(BEE_DAL_ERR_TC_INVALID); return; }

    if (chunk_size == 0 || chunk_size > BEE_DAL_MAX_CHUNK) {
        fprintf(stderr, "[BEE-DAL] dat_sel: chunk_size=%u outside 1..%u\n",
                chunk_size, (unsigned)BEE_DAL_MAX_CHUNK);
        send_err(BEE_DAL_ERR_TC_INVALID);
        return;
    }

    bee_dal_file_entry_t entry;
    xerr_t err = bee_dal_files_get_entry(g_dat_snap_id, data_type, data_index, &entry);
    if (err != XERR_OK) {
        send_err(err == XERR_STALE ? BEE_DAL_ERR_UNKNOWN : BEE_DAL_ERR_DATA);
        return;
    }

    uint32_t size = 0, crc32 = 0;
    if (bee_dal_files_info(g_dat_snap_id, data_type, data_index, &size, &crc32) != XERR_OK) {
        send_err(BEE_DAL_ERR_DATA);
        return;
    }

    g_dat_selected   = true;
    g_dat_data_type  = data_type;
    g_dat_index      = data_index;
    g_dat_chunk_size = chunk_size;

    uint32_t chunk_count = size / chunk_size + (size % chunk_size != 0);

    uint8_t payload[41];
    size_t  poff = 0;
    bee_dal_put_u8 (payload, &poff, data_type);
    bee_dal_put_u32(payload, &poff, data_index);
    bee_dal_put_u32(payload, &poff, chunk_size);
    bee_dal_put_str(payload, &poff, entry.name, 20);
    bee_dal_put_u32(payload, &poff, size);
    bee_dal_put_u32(payload, &poff, crc32);
    bee_dal_put_u32(payload, &poff, chunk_count);

    send_ack(f, payload, (uint16_t)poff);
}

/* dat_get (TYPE=0x03, ADDR=0x02): TC payload = Chunk Index(U32). Streams
 * one chunk of the file currently selected by dat_sel. */
static void handle_dat_get(const bee_dal_tc_frame_t *f)
{
    if (f->length != 4) { send_err(BEE_DAL_ERR_TC_INVALID); return; }

    if (!g_dat_selected) { send_err(BEE_DAL_ERR_DATA); return; }

    size_t   off         = 0;
    uint32_t chunk_index = bee_dal_get_u32(f->payload, &off);

    uint8_t  chunk_buf[BEE_DAL_MAX_CHUNK];
    uint16_t chunk_len = 0;
    xerr_t err = bee_dal_files_read_chunk(g_dat_snap_id, g_dat_data_type, g_dat_index,
                                          chunk_index, g_dat_chunk_size,
                                          chunk_buf, &chunk_len);
    if (err != XERR_OK) {
        send_err(err == XERR_STALE ? BEE_DAL_ERR_UNKNOWN : BEE_DAL_ERR_DATA);
        return;
    }

    send_ack(f, chunk_buf, chunk_len);
}

static void handle_dat_des(const bee_dal_tc_frame_t *f)
{
    if (f->length != 0) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    g_dat_selected = false;
    send_ack_uptime(f);
}

static void handle_dat_del(const bee_dal_tc_frame_t *f)
{
    if (f->length != 5) { send_err(BEE_DAL_ERR_TC_INVALID); return; }

    size_t   off        = 0;
    uint8_t  data_type   = bee_dal_get_u8(f->payload, &off);
    uint32_t data_index  = bee_dal_get_u32(f->payload, &off);

    if (data_type > BEE_DAL_DATA_TYPE_SCI2) { send_err(BEE_DAL_ERR_TC_INVALID); return; }

    uint32_t hk_count = 0, sci1_count = 0, sci2_count = 0;
    xerr_t err = bee_dal_files_delete(g_dat_snap_id, data_type, data_index,
                                      &hk_count, &sci1_count, &sci2_count);
    if (err != XERR_OK) {
        send_err(err == XERR_STALE ? BEE_DAL_ERR_UNKNOWN : BEE_DAL_ERR_DATA);
        return;
    }

    g_dat_snap_id++;
    g_dat_selected = false;

    uint8_t payload[12];
    size_t  poff = 0;
    bee_dal_put_u32(payload, &poff, hk_count);
    bee_dal_put_u32(payload, &poff, sci1_count);
    bee_dal_put_u32(payload, &poff, sci2_count);
    send_ack(f, payload, (uint16_t)poff);
}

static void handle_dat_mark(const bee_dal_tc_frame_t *f)
{
    if (f->length != 1) { send_err(BEE_DAL_ERR_TC_INVALID); return; }

    size_t  off  = 0;
    uint8_t mark = bee_dal_get_u8(f->payload, &off);

    if (!g_dat_selected) { send_err(BEE_DAL_ERR_DATA); return; }

    xerr_t err = bee_dal_files_mark(g_dat_snap_id, g_dat_data_type, g_dat_index, mark);
    if (err != XERR_OK) {
        send_err(err == XERR_STALE ? BEE_DAL_ERR_UNKNOWN : BEE_DAL_ERR_DATA);
        return;
    }

    send_ack_uptime(f);
}

/* ICD v1.2 TYPE 04/00: 57-byte payload, 64-byte TM, CRC at offset 62. */
static void handle_tm_cfg(const bee_dal_tc_frame_t *f)
{
    uint32_t obc = 0, exp = 0, applied[2];
    size_t offset = 0;
    if (f->length == 8) {
        obc = bee_dal_get_u32(f->payload, &offset);
        exp = bee_dal_get_u32(f->payload, &offset);
        if (!obc && !exp) {
            send_err(BEE_DAL_ERR_TC_INVALID);
            return;
        }
    } else if (f->length != 0) {
        send_err(BEE_DAL_ERR_TC_INVALID);
        return;
    }
    hk_log_configure(obc, exp, applied);
    uint8_t reply[8];
    offset = 0;
    bee_dal_put_u32(reply, &offset, applied[0]);
    bee_dal_put_u32(reply, &offset, applied[1]);
    send_ack(f, reply, sizeof(reply));
}

static void handle_tm_get(const bee_dal_tc_frame_t *f)
{
    if(f->length!=0) {send_err(BEE_DAL_ERR_TC_INVALID);return;}
    uint8_t payload[TM_GET_V12_LEN];
    if(tm_get_encode(payload)!=0) {send_err(BEE_DAL_ERR_DATA);return;}
    send_ack(f,payload,sizeof(payload));
}

/* Local sequenced packets preserve message boundaries. The daemon owns UART
 * I/O and playback; a telemetry poll only reads its cached snapshot. */
static void handle_lev(const bee_dal_tc_frame_t *f)
{
    static const unsigned sizes[] = {130,32,8,0};
    unsigned expected = sizes[f->addr - 0x20];
    bool read_offsets = g_local_reply && f->addr == 0x20 && f->length == 1 && f->payload[0] == 0;
    bool timed_move = g_local_reply && f->addr == 0x22 && f->length == 12 && f->payload[0] == 10;
    if (f->length != expected && !(f->addr < 0x22 && !f->length) && !read_offsets && !timed_move) {
        send_err(BEE_DAL_ERR_TC_INVALID);
        return;
    }
    const char *path = getenv("DAL_LEV_SOCKET");
    if (!path || !*path) path = "/run/dal-lev/control.sock";
    struct sockaddr_un address = {.sun_family=AF_UNIX};
    int fd = -1;
    uint8_t request[131], reply[132];
    ssize_t n = -1;
    if (strlen(path) < sizeof(address.sun_path)) {
        strcpy(address.sun_path,path);
        fd = socket(AF_UNIX,SOCK_SEQPACKET|SOCK_CLOEXEC|SOCK_NONBLOCK,0);
    }
    if (fd >= 0 && connect(fd,(struct sockaddr *)&address,sizeof(address)) == 0) {
        request[0] = f->addr;
        memcpy(request+1,f->payload,f->length);
        struct pollfd ready = {.fd=fd,.events=POLLIN};
        if (send(fd,request,1+f->length,MSG_NOSIGNAL) == 1+f->length &&
            poll(&ready,1,300) > 0)
            n = recv(fd,reply,sizeof(reply),MSG_TRUNC);
    }
    if (fd >= 0) close(fd);
    if (n == 1 && reply[0] == 1) { send_err(BEE_DAL_ERR_TC_INVALID); return; }
    unsigned size = f->addr == 0x22 ? 0 : f->addr == 0x23 ? 16 : expected;
    if (n != (ssize_t)size+1 || reply[0]) { send_err(BEE_DAL_ERR_DATA); return; }
    if (f->addr == 0x22) send_ack_uptime(f);
    else send_ack(f,reply+1,size);
}

/* These requests only read/update the job mutex or return uptime. Thread-local
 * reply routing lets the operator stop or inspect a job during an EXP exchange. */
static bool fast_request(const bee_dal_tc_frame_t *f)
{
    if (f->type==0 && f->addr==0) return true;
    if (f->type!=2 || !f->length || (f->payload[0]!=3 && f->payload[0]!=4)) return false;
    return (f->addr==1 && f->length==32 && f->payload[2]==3) ||
           (f->addr==2 && f->length==8 && f->payload[2]==2);
}

/* Accepted TC payload sizes from the detailed native tables, printed pp. 12-34.
 * Unassigned addresses fall through to the dispatcher's unsupported-command reply. */
static bool valid_native_size(const bee_dal_tc_frame_t *f)
{
    uint16_t n = f->length;
    switch (((unsigned)f->type << 8) | f->addr) {
    case 0x000: case 0x112: case 0x115: case 0x118: case 0x11b:
    case 0x123: case 0x200: case 0x303: case 0x400: return n == 0;
    case 0x100: case 0x204: case 0x206: return n <= 1;
    case 0x101: return n == 0 || n == 4;
    case 0x102: case 0x105: case 0x401: return n == 0 || n == 8;
    case 0x103: return n == 0 || n == 2;
    case 0x104: case 0x106: case 0x300: case 0x305: return n == 1;
    case 0x110: case 0x113: case 0x116: case 0x119: case 0x121:
    case 0x201: case 0x203: case 0x205: case 0x209: return n == 0 || n == 32;
    case 0x111: case 0x114: case 0x117: case 0x11a: case 0x122: case 0x202: return n == 8;
    case 0x120: return n == 0 || n == 130;
    case 0x207: case 0x208: return n == 32;
    case 0x301: return n == 7;
    case 0x302: return n == 4;
    case 0x304: return n == 5;
    default: return true;
    }
}

static void dispatch(const bee_dal_tc_frame_t *f)
{
    if (!g_local_reply && !valid_native_size(f)) {
        send_err(BEE_DAL_ERR_TC_INVALID);
        return;
    }
    if (!system_experiment_internal() && system_experiment_owned()) {
        if (system_commission_owned() && f->length &&
            ((f->type==1 && (f->addr==0 || f->addr==2 || f->addr==3)) ||
             (f->type==2 && f->addr==2 && f->payload[0]==BEE_DAL_EXP_CTL_BOARD))) {
            send_err(BEE_DAL_ERR_DATA); return;
        }
        bool manual_fluid = f->type == 1 && (f->addr == 0x17 ||
            (f->addr == 0x16 && f->length && !(f->payload[0]==9 && (f->payload[2]==0 || f->payload[2]==3 || f->payload[2]==4))));
        bool motor_or_trap = f->type == 1 && f->length && (f->addr == 0x19 || f->addr == 0x1a ||
            (f->addr == 0x20 && f->length>1) || f->addr == 0x21 || f->addr == 0x22);
        bool delivery = f->type == 2 && f->length && f->payload[0]==1 &&
            (f->addr==2 || (f->addr==1 && f->payload[2]==1));
        if (manual_fluid || motor_or_trap || delivery) { send_err(BEE_DAL_ERR_DATA); return; }
    }
    switch (f->type) {

    case BEE_DAL_TYPE_PING:
        if (f->addr == 0x00) { handle_ping(f); return; }
        break;

    case BEE_DAL_TYPE_SYS_CFG:
        switch (f->addr) {
        case 0x00: handle_sys_info(f); return;
        case 0x01: handle_sys_rtc(f);  return;
        case 0x02: handle_pwr_adj_cfg(f); return;
        case 0x03: handle_power_en(f); return;
        case 0x04: handle_power_stat(f); return;
        case 0x05: handle_sensor_cfg(f); return;
        case 0x06: handle_sensor_stat_v12(f); return;
        case 0x10: handle_uvc_cfg(f); return;
        case 0x11: handle_uvc_ctl(f); return;
        case 0x12: handle_uvc_stat(f); return;
        case 0x13: handle_thm_cfg(f); return;
        case 0x14: handle_thm_ctl(f); return;
        case 0x15: handle_thm_stat(f); return;
        case 0x16: handle_fld_cfg(f); return;
        case 0x17: handle_fld_ctl(f); return;
        case 0x18: handle_fld_stat(f); return;
        case 0x19: handle_rba_cfg(f); return;
        case 0x1a: handle_rba_ctl(f); return;
        case 0x1b: handle_rba_stat(f); return;
        case 0x20: handle_lev(f); return;
        case 0x21: handle_lev(f); return;
        case 0x22: handle_lev(f); return;
        case 0x23: handle_lev(f); return;
        default:
            send_err(BEE_DAL_ERR_UNKNOWN); 
            return;
        }

    case BEE_DAL_TYPE_DATA_XFER:
        switch (f->addr) {
        case BEE_DAL_DAT_LST: handle_dat_lst(f); return;
        case BEE_DAL_DAT_SEL: handle_dat_sel(f); return;
        case BEE_DAL_DAT_GET: handle_dat_get(f); return;
        case BEE_DAL_DAT_DES: handle_dat_des(f); return;
        case BEE_DAL_DAT_DEL: handle_dat_del(f); return;
        case BEE_DAL_DAT_MARK: handle_dat_mark(f); return;
        default: break;
        }
        break;

    case BEE_DAL_TYPE_TELEMETRY:
        switch (f->addr) {
        case BEE_DAL_TM_GET: handle_tm_get(f); return;
        case BEE_DAL_TM_CFG: handle_tm_cfg(f); return;
        default: break;
        }
        break;

    case BEE_DAL_TYPE_EXP_CTRL:
        if (f->addr == 2 && f->length && f->payload[0] == BEE_DAL_EXP_CTL_BOARD) {
            handle_board_restart(f);
            return;
        }
        if ((f->addr==1 || f->addr==2) && f->length &&
            (f->payload[0]==3 || f->payload[0]==4 || f->payload[0]==RBA_COMMISSION)) {
            if (f->addr==1 && f->length==32) {
                uint8_t out[32];
                if (system_experiment_cfg(f->payload,out)) send_ack(f,out,32);
                else send_err(BEE_DAL_ERR_DATA);
            } else if (f->addr==2 && f->length==8) {
                if (system_experiment_ctl(f->payload)) send_ack_uptime(f);
                else send_err(BEE_DAL_ERR_DATA);
            } else send_err(BEE_DAL_ERR_TC_INVALID);
            return;
        }
        if (f->addr==3) { handle_thp_cfg(f); return; }
        if (f->addr==4) { handle_thp_ctl(f); return; }
        if (f->addr==0x00) {handle_delivery_stat(f);return;}
        if (f->addr==0x01) {handle_delivery_cfg(f);return;}
        if (f->addr==0x02) {handle_delivery_ctl(f);return;}
        send_err(BEE_DAL_ERR_UNKNOWN);
        return;
    case BEE_DAL_TYPE_SFU:  
        send_err(BEE_DAL_ERR_UNKNOWN);
        return;

    default:
        break;
    }

    send_err(BEE_DAL_ERR_TC_INVALID);
}

/* =========================================================================
 * RX thread
 * ========================================================================= */
static double elapsed_ms_since(const struct timespec *start)
{
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (double)(now.tv_sec - start->tv_sec) * 1000.0
         + (double)(now.tv_nsec - start->tv_nsec) / 1.0e6;
}

typedef struct {
    bee_dal_decoder_t decoder;
    struct timespec frame_start;
    uint8_t raw[BEE_DAL_TC_HDR_LEN + BEE_DAL_MAX_PAYLOAD + 2];
    size_t raw_len;
} rx_state_t;

static void rx_state_init(rx_state_t *state)
{
    memset(state, 0, sizeof(*state));
    bee_dal_decoder_init(&state->decoder);
}

static void rx_check_deadline(rx_state_t *state)
{
    if (bee_dal_decoder_pending(&state->decoder) &&
        elapsed_ms_since(&state->frame_start) >= BEE_DAL_PACKAGE_TIMEOUT_MS) {
        fprintf(stderr, "[BEE-DAL] package timeout after %zu frame bytes\n", state->raw_len);
        bee_dal_decoder_init(&state->decoder);
        state->raw_len = 0;
    }
}

static void rx_byte(rx_state_t *state, uint8_t byte, int reply_fd)
{
    rx_check_deadline(state);
    if (!bee_dal_decoder_pending(&state->decoder)) {
        if (byte != BEE_DAL_START_BYTE) return;
        state->raw_len = 0;
        clock_gettime(CLOCK_MONOTONIC, &state->frame_start);
    }
    if (state->raw_len < sizeof(state->raw))
        state->raw[state->raw_len++] = byte;

    bee_dal_tc_frame_t frame;
    bee_dal_dec_result_t result = bee_dal_decoder_feed(&state->decoder, byte, &frame);
    if (result == BEE_DAL_DEC_FRAME_OK) {
        /* The normal flight log would hex-dump every bulk payload twice. */
        bool chunk = frame.type == BEE_DAL_TYPE_DATA_XFER && frame.addr == BEE_DAL_DAT_GET;
        bool trace = g_verbose && !(g_quiet_housekeeping && (chunk || is_housekeeping_read(&frame)));
        if (trace) {
            printf("[RX] frame (%zu bytes):\n", state->raw_len);
            hex_dump(state->raw, state->raw_len);
            printf("[RX] TYPE=0x%02X  ADDR=0x%02X  LENGTH=%u\n",
                   frame.type, frame.addr, frame.length);
            if (frame.length > 0) {
                printf("[RX] payload:\n");
                hex_dump(frame.payload, frame.length);
            }
        }
        state->raw_len = 0;
        struct timespec started;
        clock_gettime(CLOCK_MONOTONIC, &started);
        bool fast=fast_request(&frame);
        if (!fast) pthread_mutex_lock(&g_dispatch_lock);
        g_reply_fd = reply_fd;
        g_suppress_hk_trace = !trace && g_verbose;
        dispatch(&frame);
        g_suppress_hk_trace = false;
        g_reply_fd = -1;
        if (!fast) pthread_mutex_unlock(&g_dispatch_lock);
        if (trace)
            printf("[RX] processed in %.2f ms\n", elapsed_ms_since(&started));
    } else if (result == BEE_DAL_DEC_CRC_ERROR) {
        if (g_verbose) {
            printf("[RX] CRC error, frame discarded (%zu bytes):\n", state->raw_len);
            hex_dump(state->raw, state->raw_len);
        } else {
            fprintf(stderr, "[BEE-DAL] CRC error, frame discarded\n");
        }
        state->raw_len = 0;
    }
}

static void *rx_thread(void *arg)
{
    (void)arg;
    rx_state_t state;
    rx_state_init(&state);
    printf("[BEE-DAL] RX thread started on %s\n", serial_port());
    while (g_running) {
        struct pollfd port = {.fd = g_fd, .events = POLLIN};
        int ready = poll(&port, 1, DAL_OBC_RS422_READ_TIMEOUT_MS);
        if (ready < 0 && errno == EINTR) continue;
        if (!ready) { rx_check_deadline(&state); continue; }
        if (ready < 0 || !(port.revents & POLLIN)) break;
        uint8_t bytes[4096];
        ssize_t n = read(g_fd, bytes, sizeof(bytes));
        if (n < 0 && (errno == EINTR || errno == EAGAIN)) continue;
        if (n <= 0) break;
        for (ssize_t i = 0; i < n && g_running; ++i) rx_byte(&state, bytes[i], -1);
    }
    printf("[BEE-DAL] RX thread stopped\n");
    return NULL;
}

static int open_frame_socket(const char *path)
{
    if (!path || path[0] != '/') { errno = EINVAL; return -1; }
    if (strlen(path) >= sizeof(g_socket_path)) { errno = ENAMETOOLONG; return -1; }
    const char *console_override = getenv("DAL_FLIGHT_CONSOLE_SOCKET");
    const char *console_path = console_override && *console_override ?
        console_override : DAL_OBC_CONSOLE_SOCKET;
    if (strcmp(path, console_path) == 0) { errno = EINVAL; return -1; }
    struct stat st;
    if (lstat(path, &st) == 0) {
        if (!S_ISSOCK(st.st_mode)) { errno = EEXIST; return -1; }
        int probe = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
        if (probe < 0) return -1;
        struct sockaddr_un existing = { .sun_family = AF_UNIX };
        strcpy(existing.sun_path, path);
        int connected = connect(probe, (struct sockaddr *)&existing, sizeof(existing));
        int reason = errno;
        close(probe);
        if (connected == 0) { errno = EADDRINUSE; return -1; }
        if (reason != ECONNREFUSED && reason != ENOENT) { errno = reason; return -1; }
        if (unlink(path) != 0) return -1;
    } else if (errno != ENOENT) {
        return -1;
    }
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    struct sockaddr_un addr = { .sun_family = AF_UNIX };
    strcpy(addr.sun_path, path);
    mode_t old_umask = umask(0177);
    int bound = bind(fd, (struct sockaddr *)&addr, sizeof(addr));
    umask(old_umask);
    if (bound != 0 || chmod(path, 0600) != 0 || listen(fd, 4) != 0) {
        close(fd);
        if (bound == 0) unlink(path);
        return -1;
    }
    strcpy(g_socket_path, path);
    return fd;
}

static void *socket_thread(void *arg)
{
    (void)arg;
    while (g_running) {
        struct pollfd listener = { .fd = g_socket_fd, .events = POLLIN };
        int ready = poll(&listener, 1, 200);
        if (ready < 0) {
            if (errno == EINTR) continue;
            fprintf(stderr, "[BEE-DAL] socket poll failed: %s\n", strerror(errno));
            g_running = false;
            break;
        }
        if (!ready || !(listener.revents & POLLIN)) continue;
        int client = accept4(g_socket_fd, NULL, NULL, SOCK_CLOEXEC);
        if (client < 0) {
            if (errno == EINTR || errno == EAGAIN) continue;
            fprintf(stderr, "[BEE-DAL] socket accept failed: %s\n", strerror(errno));
            g_running = false;
            break;
        }
        struct timeval send_timeout = { .tv_sec = 5 };
        if (setsockopt(client, SOL_SOCKET, SO_SNDTIMEO,
                       &send_timeout, sizeof(send_timeout)) != 0) {
            close(client);
            continue;
        }
        rx_state_t state;
        rx_state_init(&state);
        while (g_running) {
            struct pollfd peer = { .fd = client, .events = POLLIN | POLLHUP };
            ready = poll(&peer, 1, 200);
            if (ready < 0) {
                if (errno == EINTR) continue;
                break;
            }
            if (!ready) { rx_check_deadline(&state); continue; }
            uint8_t bytes[512];
            ssize_t count = read(client, bytes, sizeof(bytes));
            if (count <= 0) break;
            for (ssize_t i = 0; i < count; i++) rx_byte(&state, bytes[i], client);
        }
        close(client);
    }
    return NULL;
}

/* =========================================================================
 * Public API
 * ========================================================================= */
xerr_t bee_dal_tmtc_service_init(void)
{
    /* DAL_DATA_DIR redirects the ICD file backend (used by the host test framework). */
    bee_dal_files_init(dal_data_root());

    g_fd = open_serial(serial_port(), DAL_OBC_RS422_BAUD);
    if (g_fd < 0) {
        fprintf(stderr, "[BEE-DAL] Failed to open %s: %s\n",
                serial_port(), strerror(errno));
        return XERR_IO;
    }
    printf("[BEE-DAL] Opened %s @ %d bps 8N1\n", serial_port(), DAL_OBC_RS422_BAUD_NUM);
    return XERR_OK;
}

xerr_t bee_dal_tmtc_service_start(void)
{
    if (g_running) {
        fprintf(stderr, "[BEE-DAL] Already running\n");
        return XERR_INVAL;
    }
    if (g_fd < 0) {
        fprintf(stderr, "[BEE-DAL] Not initialized\n");
        return XERR_STATE;
    }

    const char *path = getenv("DAL_OBC_RS422_SOCKET");
    if (path && *path) {
        g_socket_fd = open_frame_socket(path);
        if (g_socket_fd < 0) {
            fprintf(stderr, "[BEE-DAL] Failed to open frame socket %s: %s\n",
                    path, strerror(errno));
            return XERR_IO;
        }
    }

    g_running = true;
    if (pthread_create(&g_rx_thread, NULL, rx_thread, NULL) != 0) {
        fprintf(stderr, "[BEE-DAL] Failed to create RX thread\n");
        g_running = false;
        if (g_socket_fd >= 0) {
            close(g_socket_fd); g_socket_fd = -1;
            unlink(g_socket_path); g_socket_path[0] = 0;
        }
        return XERR_IO;
    }
    g_rx_started = true;
    if (g_socket_fd >= 0) {
        if (pthread_create(&g_socket_thread, NULL, socket_thread, NULL) != 0) {
            fprintf(stderr, "[BEE-DAL] Failed to create frame socket thread\n");
            g_running = false;
            pthread_join(g_rx_thread, NULL);
            g_rx_started = false;
            close(g_socket_fd); g_socket_fd = -1;
            unlink(g_socket_path); g_socket_path[0] = 0;
            return XERR_IO;
        }
        g_socket_started = true;
        printf("[BEE-DAL] Frame socket listening on %s\n", g_socket_path);
    }

    printf("[BEE-DAL] Started\n");
    return XERR_OK;
}

void bee_dal_tmtc_service_stop(void)
{
    if (!g_rx_started && !g_socket_started && g_fd < 0) { self_test_join(); obc_reboot_stop(); ir_camera_stop(); return; }
    printf("[BEE-DAL] Stopping...\n");
    g_running = false;
    if (g_socket_started) {
        pthread_join(g_socket_thread, NULL);
        g_socket_started = false;
    }
    if (g_rx_started) {
        pthread_join(g_rx_thread, NULL);
        g_rx_started = false;
    }
    if (g_socket_fd >= 0) {
        close(g_socket_fd);
        g_socket_fd = -1;
        unlink(g_socket_path);
        g_socket_path[0] = 0;
    }
    if (g_fd >= 0) {
        close(g_fd);
        g_fd = -1;
    }
    self_test_join();
    obc_reboot_stop();
    ir_camera_stop();
    printf("[BEE-DAL] Stopped\n");
}

bool bee_dal_tmtc_service_is_running(void) { return g_running; }

int bee_dal_tmtc_execute_local(uint8_t type, uint8_t addr,
                               const uint8_t *payload, uint16_t length,
                               bee_dal_local_reply_t *reply)
{
    if (!reply || (length && !payload))
        return XERR_INVAL;
    bee_dal_tc_frame_t frame = { .type = type, .addr = addr, .length = length };
    if (length) memcpy(frame.payload, payload, length);
    memset(reply, 0, sizeof(*reply));
    bool fast=fast_request(&frame);
    if (!fast) pthread_mutex_lock(&g_dispatch_lock);
    g_local_reply = reply;
    dispatch(&frame);
    g_local_reply = NULL;
    if (!fast) pthread_mutex_unlock(&g_dispatch_lock);
    return reply->ready ? XERR_OK : XERR_IO;
}
