#include "services/flow_wire.h"
#include "services/exp_uart_service.h"
#include "services/exp_csp_service.h"
#include "bee_dal_proto.h"
#include <math.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static const char *const states[] = {"disabled","initializing","ready","backoff","suspended"};
static const char *const health[] = {"uninitialized","initializing","valid","stale","error","disabled"};

static int lookup(const char *word, const char *const values[], size_t count)
{
    for (size_t i = 0; i < count; ++i)
        if (!strcmp(word, values[i])) return (int)i;
    return -1;
}

/* Match response lines, never the echoed command or the shell prompt. */
static const char *line(const char *reply, const char *prefix)
{
    size_t len = strlen(prefix);
    while (*reply) {
        if (!strncmp(reply, prefix, len)) return reply;
        reply += strcspn(reply, "\r\n");
        reply += strspn(reply, "\r\n");
    }
    return NULL;
}

static unsigned health_byte(unsigned i, uint8_t *value)
{
    char cmd[32], reply[768], prefix[32], lifecycle[32], status[32];
    snprintf(cmd, sizeof(cmd), "sensor_status flow%u", i);
    snprintf(prefix, sizeof(prefix), "SENSOR flow%u ", i);
    if (exp_uart_sensor_command(cmd,reply,sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    const char *p = line(reply,prefix);
    unsigned desired, applied, pending, valid;
    if (!p || sscanf(p+strlen(prefix), "desired=%u applied=%u pending=%u lifecycle=%31s status=%31s valid=%u",
        &desired,&applied,&pending,lifecycle,status,&valid)!=6 ||
        desired>1 || applied>1 || valid>1) return BEE_DAL_ERR_DATA;
    int code=lookup(status,health,6);
    if (code<0) return BEE_DAL_ERR_DATA;
    *value=0x80 | (code<<3) | (valid<<2) | (applied<<1) | desired;
    return 0;
}

void flow_wire_summary(uint8_t summary[2], int allow_uart)
{
    if (exp_csp_flow_summary(summary)) return;
    memset(summary,0,2);
    if (allow_uart)
        for (unsigned i=0;i<2;i++) (void)health_byte(i,&summary[i]);
}

static unsigned execute(unsigned i, const char *cmd, int manager)
{
    char reply[768], poll[48], state[24], target[16], expected[16];
    const char *prefix=manager?"SENSOR ":"FLOW ";
    snprintf(expected,sizeof(expected),manager?"name=flow%u":"sensor=%u",i);
    unsigned ticket=0;
    struct timespec start, now;
    clock_gettime(CLOCK_MONOTONIC,&start);
    for (;;) {
        if (exp_uart_sensor_command(cmd,reply,sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
        unsigned id;
        const char *p=line(reply,prefix);
        if (!p || sscanf(p+strlen(prefix),"%23s id=%u %15s",state,&id,target)!=3 ||
            !id || (ticket && ticket!=id) || strcmp(target,expected)) return BEE_DAL_ERR_DATA;
        if (!strcmp(state,"DONE")) return 0;
        if (strcmp(state,"QUEUED") && strcmp(state,"ACCEPTED")) return BEE_DAL_ERR_DATA;
        clock_gettime(CLOCK_MONOTONIC,&now);
        if (now.tv_sec-start.tv_sec >= 4) return BEE_DAL_ERR_UNKNOWN;
        ticket=id;
        snprintf(poll,sizeof(poll),"%s_result %u",manager?"sensor":"flow",ticket);
        cmd=poll;
        usleep(50000);
    }
}

unsigned flow_wire_ctl(const uint8_t p[8])
{
    if (p[1]<1 || p[1]>2 || p[2]>3 || memcmp(p+3,(uint8_t[5]){0},5)) return BEE_DAL_ERR_DATA;
    static const char *const ops[]={"sensor_disable flow%u","sensor_enable flow%u","flow_init %u","flow_read_all %u"};
    char cmd[48];
    unsigned i=p[1]-1;
    snprintf(cmd,sizeof(cmd),ops[p[2]],i);
    return execute(i,cmd,p[2]<=1);
}

static unsigned status_record(unsigned i, uint8_t out[32])
{
    char cmd[40], reply[768], prefix[24], state[24], desired[8], mode[8];
    unsigned address,configured,valid,product,error,seq,generation,errors;
    snprintf(cmd,sizeof(cmd),"flow_status %u",i);
    if (exp_uart_sensor_command(cmd,reply,sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    snprintf(prefix,sizeof(prefix),"Flow %u: address=",i);
    const char *p=line(reply,prefix);
    if (!p || sscanf(p+strlen(prefix),"0x%x state=%23s desired=%7s mode=%7s configured=%u valid=%u product=0x%x error=%u sequence=%u generation=%u errors=%u",
        &address,state,desired,mode,&configured,&valid,&product,&error,&seq,&generation,&errors)!=11 ||
        address!=10+i || configured>1 || valid>1 || error>255) return BEE_DAL_ERR_DATA;
    static const char *const modes[]={"water","ipa"};
    int st=lookup(state,states,5), effective=lookup(mode,modes,2), want=lookup(desired,modes,2);
    if (st<0 || effective<0 || want<0) return BEE_DAL_ERR_DATA;
    out[4]=st; out[5]=effective; out[6]=want; out[7]=configured; out[8]=error;
    size_t off=9;
    bee_dal_put_u32(out,&off,product); bee_dal_put_u32(out,&off,seq); bee_dal_put_u32(out,&off,errors);
    unsigned err = health_byte(i,&out[3]);
    if (!valid) out[3] &= ~4u;
    return err;
}

unsigned flow_wire_cfg(const uint8_t p[32], uint8_t out[32])
{
    unsigned op=p[2];
    if (p[1]<1 || p[1]>2 || op<3 || op>6 || p[3]>(op==3) ||
        memcmp(p+4,(uint8_t[28]){0},28)) return BEE_DAL_ERR_DATA;
    unsigned i=p[1]-1;
    memcpy(out,p,3);
    char cmd[48],reply[768],prefix[40];
    if (op==3) {
        snprintf(cmd,sizeof(cmd),"flow_mode_set %u %s",i,p[3]?"ipa":"water");
        unsigned err=execute(i,cmd,0);
        if (err) return err;
    }
    if (op==3 || op==4) return status_record(i,out);
    snprintf(cmd,sizeof(cmd),op==5?"flow_get %u":"flow_id %u",i);
    if (exp_uart_sensor_command(cmd,reply,sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    size_t off=3;
    if (op==6) {
        unsigned product;
        snprintf(prefix,sizeof(prefix),"Flow %u cached product=0x",i);
        const char *p_id=line(reply,prefix);
        if (!p_id || sscanf(p_id+strlen(prefix),"%x",&product)!=1 || !product) return BEE_DAL_ERR_DATA;
        bee_dal_put_u32(out,&off,product);
        return 0;
    }
    snprintf(prefix,sizeof(prefix),"Sensor %u: Flow=",i);
    const char *sample=line(reply,prefix);
    float flow,temp;
    unsigned flags,seq,age;
    if (!sample || sscanf(sample+strlen(prefix),"%f uL/min, Temp=%f C, Flags=0x%x AirInLine=%*u HighFlow=%*u Smoothing=%*u sequence=%u age_ms=%u",
        &flow,&temp,&flags,&seq,&age)!=5 || !isfinite(flow) || !isfinite(temp) || flags>UINT16_MAX) return BEE_DAL_ERR_DATA;
    uint32_t bits;
    memcpy(&bits,&flow,4); bee_dal_put_u32(out,&off,bits);
    memcpy(&bits,&temp,4); bee_dal_put_u32(out,&off,bits);
    bee_dal_put_u16(out,&off,flags); bee_dal_put_u32(out,&off,seq); bee_dal_put_u32(out,&off,age);
    snprintf(prefix,sizeof(prefix),"Flow %u: medium_at_sample=",i);
    const char *medium=line(reply,prefix);
    char word[32];
    static const char *const media[]={"UNKNOWN","AIR_DETECTED","NO_AIR_DETECTED"};
    int m=medium && sscanf(medium+strlen(prefix),"%31s",word)==1 ? lookup(word,media,3) : -1;
    if (m<0) return BEE_DAL_ERR_DATA;
    out[off]=m;
    return 0;
}
