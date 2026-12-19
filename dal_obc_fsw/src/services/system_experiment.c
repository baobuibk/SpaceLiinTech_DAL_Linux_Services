#include "services/system_experiment.h"
#include "services/rba_commission.h"
#include <sys/random.h>
#include "services/bee_dal_tmtc_service.h"
#include "services/exp_csp_service.h"
#include "services/dose_wire.h"
#include "services/exp_uart_service.h"
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

enum { DELIVERY = 3, COLLECT = 4 };
enum { IDLE, RUNNING, COMPLETE, STOPPING, STOPPED, FAILED };
enum { CHECK = 1, RBA_OUT, STATIC_TRAP, DISPENSE, RBA_HOME, MOVE_TRAP, ASPIRATE, DWELL, PARK };
enum { IO_ERROR = 1, RBA_ERROR, TRAP_ERROR, FLUID_ERROR, DEADLINE, STOP_FAILED };

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t finished = PTHREAD_COND_INITIALIZER;
static atomic_bool cancel;
static _Thread_local bool internal;
static uint8_t staged[2][32], run[32], held_xyz[6];
static uint32_t held_id, consumed[2];
static uint32_t commission_token;
static atomic_uchar commission_flags;

static void report_commission(uint8_t flags)
{
    atomic_store(&commission_flags, flags);
}
static unsigned state, phase, error;
static uint64_t began, ended;
static bool shutting_down;

static uint16_t u16(const uint8_t *p) { return p[0] | (uint16_t)p[1] << 8; }
static uint32_t u32(const uint8_t *p) { return u16(p) | (uint32_t)u16(p + 2) << 16; }
static void put32(uint8_t *p, uint32_t n)
{
    for (unsigned i = 0; i < 4; ++i) p[i] = n >> (8*i);
}
static uint64_t now(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec*1000 + t.tv_nsec/1000000;
}
static bool busy(void) { return state == RUNNING || state == STOPPING; }
bool system_experiment_internal(void) { return internal; }
bool system_experiment_owned(void)
{
    pthread_mutex_lock(&lock);
    bool active = busy();
    pthread_mutex_unlock(&lock);
    return active;
}
static bool step(unsigned next)
{
    pthread_mutex_lock(&lock);
    if (!cancel) phase = next;
    pthread_mutex_unlock(&lock);
    return !cancel;
}
bool system_commission_owned(void)
{
    pthread_mutex_lock(&lock);
    bool active = busy() && run[0] == RBA_COMMISSION;
    pthread_mutex_unlock(&lock);
    return active;
}
static bool zero(const uint8_t *p, unsigned n) { return !memcmp(p, (uint8_t[32]){0}, n); }
static bool valid_plan(const uint8_t *p)
{
    int y0 = (int16_t)u16(p+6), y1 = (int16_t)u16(p+12);
    return p[3] <= 1 && y0 > -300 && y0 < 300 && y1 > -300 && y1 < 300 &&
        u16(p+16) <= 680 &&
        u16(p+18) >= 2 && u16(p+18) <= 500 && u16(p+20) >= 10 && u16(p+20) <= 5000 &&
        (p[0] == DELIVERY ? !u32(p+22) : u32(p+22) <= 86400000) &&
        u32(p+26) && zero(p+30, 2);
}
bool system_experiment_cfg(const uint8_t p[32], uint8_t out[32])
{
    bool commission = p[0] == RBA_COMMISSION;
    if ((!commission && p[0] != DELIVERY && p[0] != COLLECT) || p[1] != 1 ||
        (commission && p[2] != 3)) return false;
    pthread_mutex_lock(&lock);
    bool ok = false;
    uint8_t *plan = commission ? NULL : staged[p[0]-DELIVERY];
    if (p[2] == 1 && !busy() && valid_plan(p)) {
        // A token binds a Start to exactly one verified plan.
        if (!memcmp(plan,p,32) || (u32(p+26)!=consumed[p[0]-DELIVERY] && u32(plan+26)!=u32(p+26))) {
            memcpy(plan,p,32);
            memcpy(out,p,32);
            ok = true;
        }
    } else if (p[2] == 2 && zero(p+3,29) && plan[0]) {
        memcpy(out,plan,32);
        out[2] = 2;
        ok = true;
    } else if (p[2] == 3 && zero(p+3,29)) {
        memset(out,0,32);
        memcpy(out,p,3);
        out[3]=state; out[4]=phase; out[5]=error; out[6]=held_id != 0 || (busy() && run[0]==COLLECT); out[7]=run[0];
        memcpy(out+8,run+26,4);
        put32(out+12, state == IDLE ? 0 : (uint32_t)((busy()?now():ended)-began));
        memcpy(out+16,held_xyz,6);
        if (commission && run[0]==RBA_COMMISSION) out[26]=atomic_load(&commission_flags);
        if (commission && !busy() && !held_id && !shutting_down) {
            /* A new OBC-issued token is required after each attempt or reboot. */
            if (!commission_token) {
                uint32_t t;
                if (getrandom(&t,sizeof(t),GRND_NONBLOCK)==sizeof(t) && t!=u32(run+26))
                    commission_token=t;
            }
            put32(out+22,commission_token);
        }
        ok = true;
    }
    pthread_mutex_unlock(&lock);
    return ok;
}

/* Use the same flight handlers as manual operation. Only the transport dispatch
 * is serialized; no lock is held while waiting for motion or a dwell. */
static bool tc(unsigned type,unsigned addr,const uint8_t *p,unsigned n,uint8_t *out,unsigned size)
{
    bee_dal_local_reply_t r;
    if (bee_dal_tmtc_execute_local(type,addr,p,n,&r) || r.ack_err != type ||
        r.addr_errcode != addr || r.length != size) return false;
    if (out) memcpy(out,r.payload,size);
    return true;
}
static int motor_at(unsigned position)
{
    uint8_t r[16];
    if (!tc(1,0x1b,NULL,0,r,16)) return -IO_ERROR;
    if ((r[0]&0x1f)!=1 || r[5]==5) return -RBA_ERROR;
    return (r[3]&2) && (r[5]==0 || r[5]==4) && u32(r+10)==position;
}
static int motor_move(unsigned position)
{
    uint8_t p[8]={1,2,position ? 10 : 5};
    put32(p+4,position);
    bee_dal_local_reply_t reply;
    if (bee_dal_tmtc_execute_local(1,0x1a,p,8,&reply) || reply.ack_err!=1 ||
        reply.addr_errcode!=0x1a || reply.length!=4 || !reply.motor_ticket) return RBA_ERROR;
    char command[48];
    snprintf(command,sizeof(command),"motor5_result %u",reply.motor_ticket);
    uint64_t until=now()+720000; /* 680 steps at the minimum 1 step/s, plus homing margin. */
    do {
        char data[512], state_name[24];
        unsigned ticket;
        long actual;
        if (exp_uart_sensor_command(command,data,sizeof(data))) return IO_ERROR;
        bool found=false;
        for (char *save=NULL,*line=strtok_r(data,"\r\n",&save);line;line=strtok_r(NULL,"\r\n",&save)) {
            if (sscanf(line,"%23s request=%u position=%ld",state_name,&ticket,&actual)!=3 ||
                ticket!=reply.motor_ticket) continue;
            found=true;
            if (!strcmp(state_name,"DONE"))
                return actual==(long)position && motor_at(position)==1 ? 0 : RBA_ERROR;
            if (strcmp(state_name,"QUEUED") && strcmp(state_name,"ACCEPTED")) return RBA_ERROR;
            break;
        }
        if (!found) return RBA_ERROR;
        usleep(100000);
    } while (!cancel && now()<until);
    return DEADLINE;
}
static bool trap_at(const uint8_t xyz[6],uint32_t id)
{
    uint8_t p[32];
    if (!tc(1,0x21,NULL,0,p,32) || p[1]!=2 || p[3]!=0 || u32(p+16)!=id) return false;
    return u16(p+4)==u16(xyz) && (int16_t)u16(p+6)==(int16_t)u16(xyz+2)+300 &&
           u16(p+8)==u16(xyz+4);
}
static int trap(bool move,uint32_t *confirmed)
{
    const uint8_t *xyz=run+(move?10:4);
    uint8_t p[12]={move?10:9, move?0:run[3]}, r[16];
    memcpy(p+2,xyz,6);
    memcpy(p+8,run+18,4);
    if (!tc(1,0x22,p,move?12:8,NULL,4)) return TRAP_ERROR;
    uint64_t until=now()+60000+(uint64_t)u16(run+18)*u16(run+20);
    do {
        if (!tc(1,0x23,NULL,0,r,16) || r[0]==7 || r[2]) return TRAP_ERROR;
        if (r[0]==3 && (r[1]&3)==3 && r[3]==128 && trap_at(xyz,u32(r+12))) {
            *confirmed=u32(r+12);
            return 0;
        }
        usleep(100000);
    } while (!cancel && now()<until);
    return DEADLINE;
}
static int collect_cmd(const char *cmd,char reply[192])
{
    uint32_t ticket;
    if (exp_csp_submit(EXP_CSP_COLLECT,0,cmd,NULL,&ticket)) return FLUID_ERROR;
    uint64_t until=now()+30000;
    do {
        exp_csp_state_t result;
        if (exp_csp_collect_result(ticket,&result,reply,192)) return FLUID_ERROR;
        if (result==EXP_CSP_DONE) return 0;
        if (result==EXP_CSP_FAILED) return FLUID_ERROR;
        usleep(50000);
    } while (now()<until);
    return DEADLINE;
}
static bool collect_phase(char name[24])
{
    char reply[192], fault[24];
    return !collect_cmd("collect_status",reply) &&
        sscanf(reply,"%*s state=%23s error=%23s",name,fault)==2 &&
        !strcmp(fault,"NONE") && strcmp(name,"FAULT") && strcmp(name,"OFFLINE");
}
static int collect_wait(const char *desired,bool cleanup)
{
    uint64_t until=now()+30000;
    do {
        char actual[24];
        if (!collect_phase(actual)) return FLUID_ERROR;
        if (!strcmp(desired,actual)) return 0;
        usleep(100000);
    } while ((cleanup || !cancel) && now()<until);
    return DEADLINE;
}
static int dispense(void)
{
    uint8_t p[32]={1,1,2}, cfg[32], r[32], start[8]={1,1,1};
    if (!tc(2,1,p,32,cfg,32)) return FLUID_ERROR;
    p[2]=3;
    if (!tc(2,1,p,32,r,32) || !(r[5]&4) || (r[5]&1)) return FLUID_ERROR;
    uint32_t ticket;
    if (cancel || dose_wire_ctl(start,&ticket)) return FLUID_ERROR;
    uint64_t until=now()+30000+3ULL*u32(cfg+23)+2ULL*u32(cfg+27);
    do {
        if (!tc(2,1,p,32,r,32) || r[4] || r[3]==13) return FLUID_ERROR;
        if (u32(r+13)!=ticket || r[3]==12) return FLUID_ERROR;
        if (r[3]==11 && !(r[5]&1) && r[9]==2 && r[10]==2 && r[11]==2) return 0;
        usleep(100000);
    } while (!cancel && now()<until);
    return DEADLINE;
}
static int check_start(bool delivery)
{
    uint8_t r[16];
    if (motor_at(0)!=1) return RBA_ERROR;
    if (!tc(1,0x23,NULL,0,r,16) || r[2] || !(r[1]&1)) return TRAP_ERROR;
    if (delivery) {
        if (r[0]!=0 && r[0]!=1 && !(r[0]==3 && (r[1]&3)==3 && r[3]==128)) return TRAP_ERROR;
        uint8_t dose[32];
        if (!tc(2,1,(uint8_t[32]){1,1,3},32,dose,32) || !(dose[5]&4) ||
            (dose[5]&1) || dose[7]!=1) return FLUID_ERROR;
        return 0;
    }
    if (r[0]!=3 || (r[1]&3)!=3 || u32(r+12)!=held_id || !trap_at(run+4,held_id)) return TRAP_ERROR;
    char actual[24];
    if (!collect_phase(actual) || strcmp(actual,"STANDBY")) return FLUID_ERROR;
    return 0;
}
static bool stop_confirmed(unsigned device)
{
    uint8_t r[32];
    unsigned type=1, addr, count;
    uint8_t stop[8]={0};
    if (device==RBA_OUT) {
        addr=0x1a; count=16;
        stop[0]=1; stop[1]=2; stop[2]=6;
    } else if (device==DISPENSE) {
        type=2; addr=2; count=32;
        stop[0]=1; stop[1]=1; stop[2]=2;
    } else {
        addr=0x22; count=16; stop[0]=6;
    }
    if (!tc(type,addr,stop,8,NULL,4)) return false;
    uint64_t until=now()+30000;
    do {
        if (device==DISPENSE) {
            if (!tc(2,1,(uint8_t[32]){1,1,3},32,r,count)) return false;
            if (!(r[5]&1)) return true;
        } else if (device==RBA_OUT) {
            if (!tc(1,0x1b,NULL,0,r,count)) return false;
            if (r[5]==0 || r[5]==4) return true;
        } else {
            if (!tc(1,0x23,NULL,0,r,count)) return false;
            if (!r[0] && (r[1]&3)==3 && !r[3]) return true;
        }
        usleep(100000);
    } while (now()<until);
    return false;
}
static void finish_job(int err)
{
    ended=now();
    state=cancel && err!=STOP_FAILED ? STOPPED : err ? FAILED : COMPLETE;
    error=state==FAILED ? err : 0;
    pthread_cond_broadcast(&finished);
}
static void *worker(void *unused)
{
    (void)unused;
    internal=true;
    if (run[0]==RBA_COMMISSION) {
        int err=rba_commission(step,u32(run+26),report_commission);
        pthread_mutex_lock(&lock);
        if (cancel && atomic_load(&commission_flags)) err=STOP_FAILED;
        finish_job(err);
        pthread_mutex_unlock(&lock);
        return NULL;
    }
    bool delivery=run[0]==DELIVERY;
    bool motor=false, lev=false, fluid=false;
    uint32_t target=0;
    int err=check_start(delivery);
    if (!delivery && !err) {
        pthread_mutex_lock(&lock);
        held_id=0;
        pthread_mutex_unlock(&lock);
    }
    unsigned travel=u16(run+16);
    if (!err && travel && step(RBA_OUT)) {
        motor=true;
        err=motor_move(travel);
        if (!err) motor=false;
    }
    if (!err && step(delivery?STATIC_TRAP:MOVE_TRAP)) {
        lev=true;
        err=trap(!delivery,&target);
        if (!err) lev=false; /* completed trap continues holding */
    }
    if (!err && step(delivery?DISPENSE:ASPIRATE)) {
        char result[192];
        fluid=true;
        if (delivery) err=dispense();
        else {
            err=collect_cmd("collect_start",result);
            if (!err) err=collect_wait("COLLECTING",false);
            if (!err && step(DWELL)) {
                uint32_t duration_ms = u32(run + 22);
                uint64_t until = duration_ms ? now() + duration_ms : UINT64_MAX;
                uint64_t next_read = now() + 1000;
                while (!cancel) {
                    uint64_t t=now();
                    if (t>=until || t>=next_read) {
                        char actual[24];
                        if (!collect_phase(actual) || (!duration_ms && strcmp(actual, "COLLECTING"))) {
                            err = FLUID_ERROR;
                            break;
                        }
                        if (now()>=until) break;
                        next_read=now()+1000;
                        continue;
                    }
                    usleep((useconds_t)((until-t>20?20:until-t)*1000));
                }
            }
            if (!err && step(PARK)) {
                err=collect_cmd("collect_stop",result);
                if (!err) err=collect_wait("STANDBY",false);
            }
        }
        if (!err && !cancel) fluid=false;
    }
    if (!err && !travel && motor_at(0)!=1) err=RBA_ERROR;
    if (!err && travel && step(RBA_HOME)) {
        motor=true;
        err=motor_move(0);
        if (!err) motor=false;
    }
    if (!err && delivery && step(MOVE_TRAP)) {
        lev=true;
        err=trap(true,&target);
        if (!err) lev=false;
    }
    if (err || cancel) {
        char reply[192];
        if (fluid && (delivery ? !stop_confirmed(DISPENSE) :
            (collect_cmd("collect_stop",reply) || collect_wait("STANDBY",true)))) err=STOP_FAILED;
        if (motor && !stop_confirmed(RBA_OUT)) err=STOP_FAILED;
        if (lev && !stop_confirmed(STATIC_TRAP)) err=STOP_FAILED;
    }
    pthread_mutex_lock(&lock);
    if (!err && !cancel && delivery) {
        memcpy(held_xyz,run+10,6);
        held_id=target;
    } else held_id=0;
    finish_job(err);
    pthread_mutex_unlock(&lock);
    return NULL;
}
bool system_experiment_ctl(const uint8_t p[8])
{
    bool commission=p[0]==RBA_COMMISSION;
    if ((!commission && p[0]!=DELIVERY && p[0]!=COLLECT) || p[1]!=1 || p[3]) return false;
    pthread_mutex_lock(&lock);
    uint32_t token=u32(p+4);
    uint8_t job[32]={RBA_COMMISSION,1};
    put32(job+26,token);
    unsigned index=commission ? 0 : p[0]-DELIVERY;
    uint8_t *plan=commission ? job : staged[index];
    bool ok=false;
    if (p[2]==2 && run[0]==p[0] && token && token==u32(run+26)) {
        if (busy()) { cancel=true; state=STOPPING; }
        ok=true;
    } else if (p[2]==1 && token && run[0]==p[0] && token==u32(run+26)) {
        ok=true; /* replay after lost ACK */
    } else if (p[2]==1 && !shutting_down && !busy() && token &&
               (commission ? (!held_id && token==commission_token) :
                (token!=consumed[index] && token==u32(plan+26) &&
                 (p[0]==DELIVERY || (held_id && !memcmp(held_xyz,plan+4,6)))))) {
        commission_token=0;
        report_commission(0);
        if (!commission) consumed[index]=token;
        memcpy(run,plan,32);
        if (p[0]==DELIVERY) held_id=0;
        began=now(); state=RUNNING; phase=CHECK; error=0; cancel=false;
        pthread_t t;
        if (!pthread_create(&t,NULL,worker,NULL)) { pthread_detach(t); ok=true; }
        else { state=FAILED; error=IO_ERROR; ended=now(); }
    }
    pthread_mutex_unlock(&lock);
    return ok;
}
void system_experiment_shutdown(void)
{
    pthread_mutex_lock(&lock);
    shutting_down=true;
    if (busy()) cancel=true;
    while (busy()) pthread_cond_wait(&finished,&lock);
    pthread_mutex_unlock(&lock);
}
