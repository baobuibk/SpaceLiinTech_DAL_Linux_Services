#include "services/dose_wire.h"
#include "services/exp_uart_service.h"
#include "bee_dal_proto.h"
#include <math.h>
#include <stdio.h>
#include <string.h>

/* The first five values select the valves, pumps and flow sensor.
 * Then Hz, Vpp, Vprime, Vdrop, delivery, timeout and inter-step delay. */
void dose_pack_config(uint8_t out[32], const uint32_t v[12])
{
    size_t pos = 3;
    for (unsigned i = 0; i < 5; ++i) out[pos++] = v[i];
    bee_dal_put_u16(out, &pos, v[5]);
    out[pos++] = v[6];
    for (unsigned i = 7; i < 12; ++i) bee_dal_put_u32(out, &pos, v[i]);
}

static const char *find_line(const char *text, const char *prefix)
{
    while (*text) {
        if (!strncmp(text, prefix, strlen(prefix))) return text;
        text += strcspn(text, "\r\n");
        text += strspn(text, "\r\n");
    }
    return NULL;
}

static int index_of(const char *word, const char *const names[])
{
    for (int i = 0; names[i]; ++i) if (!strcmp(names[i], word)) return i;
    return -1;
}

unsigned dose_wire_status(uint8_t out[32])
{
    static const char *const states[] = {"IDLE","PREPARING","WAIT_FLOW","OPEN_1","OPEN_2","START_PUMP",
        "RUNNING","STOP_PUMP","SETTLE","CLOSE_1","CLOSE_2","DONE","STOPPED","FAULT","STEP_DELAY",NULL};
    static const char *const errors[] = {"NONE","BUSY","POWER","FLOW","IO","TIMEOUT","MAX_RUN",NULL};
    static const char *const steps[] = {"WAITING","RUNNING","DONE","ERROR","STOPPED",NULL};
    static const char *const media[] = {"UNKNOWN","AIR_DETECTED","NO_AIR_DETECTED",NULL};
    char reply[2048], state[24], error[24], step_names[3][16], medium[24];
    unsigned id, busy, elapsed, valid, configured, step, measuring, next, flags, detected;
    float volume, flow;
    if (exp_uart_sensor_command("dose_status", reply, sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    const char *l = find_line(reply, "dose id=");
    const char *s = find_line(reply, "steps B1=");
    const char *m = find_line(reply, "flow_medium=");
    if (!l || !s || !m ||
        sscanf(l,"dose id=%u state=%23s busy=%u error=%23s elapsed_ms=%u volume_uL=%f flow_uL_min=%f valid=%u configured=%u step=%u measuring=%u",
            &id,state,&busy,error,&elapsed,&volume,&flow,&valid,&configured,&step,&measuring)!=11 ||
        sscanf(s,"steps B1=%15s B2=%15s B3=%15s next=%u",step_names[0],step_names[1],step_names[2],&next)!=4 ||
        sscanf(m,"flow_medium=%23s flow_flags=0x%x detection_valid=%u",medium,&flags,&detected)!=3 ||
        busy>1 || valid>1 || configured>1 || measuring>1 || detected>1 || next>4 || step>3 ||
        flags>65535 || !isfinite(volume) || volume<0 || !isfinite(flow)) return BEE_DAL_ERR_DATA;
    int phase=index_of(state,states), fault=index_of(error,errors), med=index_of(medium,media);
    if (phase<0 || fault<0 || med<0) return BEE_DAL_ERR_DATA;
    out[0]=1; out[1]=1; out[2]=3; out[3]=phase; out[4]=fault;
    out[5]=busy | (valid<<1) | (configured<<2) | (measuring<<3) | (detected<<4);
    out[6]=step; out[7]=next; out[8]=med;
    for (unsigned i=0;i<3;++i) {
        int code=index_of(step_names[i],steps);
        if (code<0) return BEE_DAL_ERR_DATA;
        out[9+i]=code;
    }
    size_t pos=13;
    bee_dal_put_u32(out,&pos,id);
    bee_dal_put_u32(out,&pos,elapsed);
    uint32_t bits;
    memcpy(&bits,&volume,4); bee_dal_put_u32(out,&pos,bits);
    memcpy(&bits,&flow,4); bee_dal_put_u32(out,&pos,bits);
    bee_dal_put_u16(out,&pos,flags);
    return 0;
}

unsigned dose_wire_cfg(const uint8_t p[32], uint8_t out[32])
{
    uint32_t v[12];
    char reply[2048], cmd[112];
    unsigned p4;
    out[0]=1; out[1]=1; out[2]=p[2];
    if (p[2]==2 || p[2]==3) {
        if (memcmp(p+3,(uint8_t[29]){0},29)) return BEE_DAL_ERR_DATA;
        if (p[2]==3) return dose_wire_status(out);
        if (exp_uart_sensor_command("dose_status",reply,sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
        const char *cfg=find_line(reply,"v1=");
        int fields = cfg ? sscanf(cfg,"v1=%u v2=%u pump=%u air=%u flow=%u Hz=%u Vpp=%u prime=%u drop=%u delivery_ms=%u timeout_ms=%u delay_ms=%u p4=%u",
            v,v+1,v+2,v+3,v+4,v+5,v+6,v+7,v+8,v+9,v+10,v+11,&p4) : 0;
        if (fields < 12 || (fields == 13 && p4 > 4) ||
            v[0]>4 || v[1]>4 || v[2]>4 || v[3]>4 || v[4]>2 || v[5]>65535 || v[6]>255)
            return BEE_DAL_ERR_DATA;
        out[31] = fields == 13 ? p4 + 1 : 0;
        dose_pack_config(out,v);
        return 0;
    }
    if (p[2]!=1 || p[31]>5) return BEE_DAL_ERR_DATA;
    size_t pos=3;
    for (unsigned i=0;i<5;++i) v[i]=p[pos++];
    v[5]=bee_dal_get_u16(p,&pos); v[6]=p[pos++];
    for (unsigned i=7;i<12;++i) v[i]=bee_dal_get_u32(p,&pos);
    if (!v[0] || v[0]>4 || !v[1] || v[1]>4 || v[0]==v[1] ||
        v[2]>4 || v[3]>4 || v[2]==v[3] || !v[4] || v[4]>2 ||
        (!!v[5] != !!v[6]) || !v[7] || !v[8] || !v[9] || v[9]>=v[10] ||
        v[10]>86400000 || v[11]>86400000) return BEE_DAL_ERR_DATA;
    snprintf(cmd,sizeof(cmd),"dose_config %u %u %u %u %u %u %u %u %u %u %u %u",
        v[0],v[1],v[2],v[3],v[4],v[5],v[6],v[7],v[8],v[9],v[10],v[11]);
    if (p[31]) {
        p4 = p[31] - 1;
        if (p4 == v[2] || p4 == v[3]) return BEE_DAL_ERR_DATA;
        size_t len = strlen(cmd);
        snprintf(cmd + len, sizeof(cmd) - len, " %u", p4);
    }
    if (exp_uart_sensor_command(cmd,reply,sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    if (!find_line(reply,"OK dose OK")) return BEE_DAL_ERR_DATA;
    memcpy(out,p,32);
    return 0;
}

unsigned dose_wire_ctl(const uint8_t p[8], uint32_t *run_id)
{
    if (memcmp(p+4,(uint8_t[4]){0},4)) return BEE_DAL_ERR_DATA;
    const char *cmd;
    if (p[2]==1 && p[3]<=3) {
        static const char *const start[]={"dose_start all","dose_start 1","dose_start 2","dose_start 3"};
        cmd=start[p[3]];
    } else if (p[2]==2 && !p[3]) cmd="dose_stop";
    else return BEE_DAL_ERR_DATA;
    char reply[512];
    if (exp_uart_sensor_command(cmd,reply,sizeof(reply))) return BEE_DAL_ERR_UNKNOWN;
    if (p[2] == 2)
        return find_line(reply,"OK dose stop requested;") ? 0 : BEE_DAL_ERR_DATA;
    const char *queued = find_line(reply,"QUEUED dose id=");
    unsigned ticket;
    char delimiter;
    if (!queued || sscanf(queued,"QUEUED dose id=%u%c",&ticket,&delimiter) != 2 ||
        !ticket || delimiter != ';') return BEE_DAL_ERR_DATA;
    if (run_id) *run_id=ticket;
    return 0;
}
