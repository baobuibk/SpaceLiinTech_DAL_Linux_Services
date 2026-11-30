#include "services/ir_camera.h"
#include "services/exp_uart_service.h"
#include "services/exp_csp_service.h"
#include "services/exp_data_service.h"
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

/* Commands enter under the FSW dispatch lock. Each monitor follows one MCU ticket. */
enum { IDLE, CAPTURING, CAPTURED, SAVED, FAILED, INITIALIZING, INITIALIZED, UNCONFIRMED };
typedef struct {
    unsigned camera, action, phase, ticket, object, boot;
    bool boot_known, joinable;
    uint32_t request;
    pthread_t worker;
} camera_job;
static camera_job cameras[2] = {{.camera=0}, {.camera=1}};
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static atomic_bool stopping;

static void *monitor(void *arg)
{
    camera_job *j = arg;
    char cmd[32], reply[4096], result[32];
    snprintf(cmd, sizeof(cmd), "camera_status %u", j->camera);
    unsigned phase = UNCONFIRMED, object = 0;
    struct timespec start, now, delay = {.tv_nsec=250000000};
    clock_gettime(CLOCK_MONOTONIC, &start);
    do {
        nanosleep(&delay, NULL);
        if (atomic_load(&stopping)) break;
        if (!exp_uart_sensor_command(cmd, reply, sizeof(reply))) {
            unsigned camera, ticket, op, obj;
            char *line = strstr(reply, "CAMERA camera=");
            if (line) line[strcspn(line, "\r\n")] = 0;
            char *job = line ? strstr(line, " request=") : NULL;
            if (job && sscanf(line, "CAMERA camera=%u", &camera)==1 && camera==j->camera &&
                sscanf(job," request=%u op=%u result=%31s error=%*d object=%u",
                       &ticket,&op,result,&obj)==4 && ticket==j->ticket &&
                op==(j->action==1 ? 2u : 1u)) {
                if (!strcmp(result,"OK")) {
                    phase = j->action==2 ? INITIALIZED : obj ? CAPTURED : FAILED;
                    object = obj;
                    break;
                }
                if (strcmp(result,"RUNNING") && strcmp(result,"QUEUED")) {
                    phase = FAILED;
                    break;
                }
            }
        }
        clock_gettime(CLOCK_MONOTONIC, &now);
    } while (now.tv_sec-start.tv_sec < 60);
    HkExpInventory inventory;
    if (j->boot_known && exp_csp_inventory(&inventory) == 0 && inventory.boot_id != j->boot)
        phase = UNCONFIRMED;
    pthread_mutex_lock(&lock);
    j->phase = phase;
    j->object = object;
    pthread_mutex_unlock(&lock);
    return NULL;
}

static uint8_t camera_phase(unsigned camera)
{
    pthread_mutex_lock(&lock);
    camera_job *j = &cameras[camera];
    if (j->phase==CAPTURED && j->boot_known &&
        exp_data_image_saved(camera,j->boot,j->object)) j->phase=SAVED;
    uint8_t status = j->phase;
    pthread_mutex_unlock(&lock);
    return status;
}

void ir_camera_summary(uint8_t status[2])
{
    status[0] = camera_phase(0);
    status[1] = camera_phase(1);
    /* Either camera's status includes the MCU output latch for both I2C buffers. */
    char reply[4096];
    if (exp_uart_sensor_command("camera_status 0", reply, sizeof(reply))) return;

    char *save = NULL;
    for (char *line = strtok_r(reply, "\r\n", &save); line; line = strtok_r(NULL, "\r\n", &save)) {
        if (strncmp(line, "CAMERA buffer=", 14) || (line[14] != '0' && line[14] != '1')) continue;
        unsigned camera = line[14] - '0';
        if (!strcmp(line + 15, " ENABLED result=0")) status[camera] |= 0xc0;
        else if (!strcmp(line + 15, " DISABLED result=0")) status[camera] |= 0x80;
    }
}

int ir_camera_config(const uint8_t p[32])
{
    unsigned c=p[1], hz=p[7], emiss=p[8] | (p[9]<<8);
    if (c>1 || p[2] || p[3]!=1 || p[4]<1 || p[4]>2 || p[5]<8 || p[5]>0x77 ||
        p[6]<1 || p[6]>2 || !(hz==2 || hz==4 || hz==8 || hz==16) ||
        emiss<100 || emiss>1000 || memcmp(p+10,(uint8_t[22]){0},22)) return -1;
    unsigned phase=camera_phase(c);
    if (phase==CAPTURING || phase==INITIALIZING) return -1;
    char cmd[96], reply[512];
    snprintf(cmd,sizeof(cmd),"camera_config %u mlx9064%u %u %s %u %u",
             c,p[4]==1?0:2,p[5],p[6]==1?"int16":"float32",hz,emiss);
    if (exp_uart_sensor_command(cmd,reply,sizeof(reply))) return -1;
    char *save=NULL;
    for (char *line=strtok_r(reply,"\r\n",&save);line;line=strtok_r(NULL,"\r\n",&save))
        if (!strcmp(line,"OK")) {
            if (phase==INITIALIZED) cameras[c].phase=IDLE;
            return 0;
        }
    return -1;
}

int ir_camera_control(unsigned c, unsigned action, uint32_t request)
{
    if (c>1 || action<1 || action>4 || !request) return -1;
    camera_job *j=&cameras[c];
    if (request==j->request) return action==j->action ? 0 : -1;
    unsigned phase=camera_phase(c);
    if (phase==CAPTURING || phase==INITIALIZING) return -1;
    if (j->joinable) { pthread_join(j->worker,NULL); j->joinable=false; }
    const char *commands[]={"","camera_capture","camera_init","camera_buffer_enable","camera_buffer_disable"};
    char cmd[40],reply[512],expected[64];
    snprintf(cmd,sizeof(cmd),"%s %u",commands[action],c);
    HkExpInventory inventory;
    bool boot_known=exp_csp_inventory(&inventory)==0;
    if (exp_uart_sensor_command(cmd,reply,sizeof(reply))) return -1;
    if (action>=3) {
        snprintf(expected,sizeof(expected),"CAMERA buffer=%u %s result=0",c,action==3?"ENABLED":"DISABLED");
        char *line=strstr(reply,expected);
        if (!line || (line[strlen(expected)] && !strchr("\r\n",line[strlen(expected)]))) return -1;
    } else {
        char *line=strstr(reply,"CAMERA camera=");
        unsigned cam,ticket;
        char result[32];
        if (!line || sscanf(line,"CAMERA camera=%u request=%u result=%31s",&cam,&ticket,result)!=3 ||
            cam!=c || !ticket || strcmp(result,"QUEUED")) return -1;
        j->ticket=ticket;
        j->boot_known=boot_known;
        j->boot=boot_known?inventory.boot_id:0;
        j->object=0;
        j->phase=action==1?CAPTURING:INITIALIZING;
    }
    j->action=action;
    j->request=request;
    if (action<=2) {
        atomic_store(&stopping,false);
        if (pthread_create(&j->worker,NULL,monitor,j)!=0) { j->phase=UNCONFIRMED; return 0; }
        j->joinable=true;
    }
    return 0;
}

void ir_camera_stop(void)
{
    atomic_store(&stopping,true);
    for (unsigned i=0;i<2;++i) if (cameras[i].joinable) {
        pthread_join(cameras[i].worker,NULL);
        cameras[i].joinable=false;
    }
}
