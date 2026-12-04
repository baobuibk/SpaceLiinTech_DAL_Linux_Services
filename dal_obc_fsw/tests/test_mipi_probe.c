#include "services/gui_hw.h"

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>

static char root[]="/tmp/dal-mipi-probe-XXXXXX";
static const char *pins[]={"pow_mipicam_1","pow_mipicam_2","sel_mipicam_on2_off1",
                           "en_i2c_mipicam_1","en_i2c_mipicam_2"};
static int bad_id, nack, calls, fail_restore;
static int seen[8];
static int original_second;
static int cold, cold_reads;
static uint8_t regs[8], lane;

static void pin_path(unsigned pin, char path[192])
{
    snprintf(path,192,"%s/%s/brightness",root,pins[pin]);
}

static int pin_read(unsigned pin)
{
    char path[192];
    pin_path(pin,path);
    FILE *file=fopen(path,"r");
    assert(file);
    int bit=fgetc(file)-'0';
    fclose(file);
    return bit;
}

static void pin_write(unsigned pin, int bit)
{
    char path[192];
    pin_path(pin,path);
    FILE *file=fopen(path,"w");
    assert(file);
    fprintf(file,"%d",bit);
    fclose(file);
}

int __real_open(const char *, int, ...);
int __wrap_open(const char *path,int flags,...)
{
    if (strcmp(path,"/dev/i2c-1")==0) return __real_open("/dev/null",flags);
    if (flags&O_CREAT) {
        va_list ap;
        va_start(ap,flags);
        int mode=va_arg(ap,int);
        va_end(ap);
        return __real_open(path,flags,mode);
    }
    return __real_open(path,flags);
}

int __wrap_ioctl(int fd,unsigned long request,struct i2c_rdwr_ioctl_data *rd)
{
    (void)fd;
    assert(request==I2C_RDWR);
    int branch=pin_read(2);
    assert(pin_read(3)==!branch && pin_read(4)==branch);
    struct i2c_msg *m=rd->msgs;
    if (cold && branch) {
        if (m[0].addr == 0x70) {
            assert(rd->nmsgs==1 && m[0].len==1);
            if (m[0].flags==I2C_M_RD) m[0].buf[0]=lane;
            else lane=m[0].buf[0];
            return 1;
        }
        if (m[0].addr == 0x20) {
            unsigned reg=m[0].buf[0];
            assert(reg==2 || reg==3 || reg==6 || reg==7);
            if (rd->nmsgs==1) {
                assert(!m[0].flags && m[0].len==2);
                regs[reg]=m[0].buf[1];
                return 1;
            }
            assert(rd->nmsgs==2 && m[1].len==1);
            m[1].buf[0]=regs[reg];
            return 2;
        }
        assert(m[0].addr==0x36);
        cold_reads++;
        if (regs[6] || regs[7] || cold==2) {errno=EREMOTEIO;return -1;}
        assert(regs[2]==0x80 && regs[3]==0x70 && lane==4);
    }
    assert(rd->nmsgs==2);
    assert(!m[0].flags && m[1].flags==I2C_M_RD && m[0].addr==m[1].addr);
    seen[calls++]=(branch<<8)|m[0].addr;
    if (m[0].addr==0x20) {
        assert(m[0].len==1 && m[0].buf[0]==6 && m[1].len==1);
        m[1].buf[0]=0x80;
    } else {
        assert(m[0].addr==0x36 && m[0].len==2 && m[0].buf[0]==0 &&
               m[0].buf[1]==0x16 && m[1].len==2);
        m[1].buf[0]=6;
        m[1].buf[1]=!branch && bad_id ? 0 : 0x53;
        if (branch && fail_restore) {
            char path[192];
            pin_path(3,path);
            assert(unlink(path)==0 && mkdir(path,0700)==0);
        }
    }
    if (!branch && m[0].addr==nack) {errno=EREMOTEIO;return -1;}
    return 2;
}

static void probe(enum mipi_probe_status a,const char *detail,enum mipi_probe_status b)
{
    mipi_probe_result_t result[2];
    calls=0;
    gui_hw_probe_mipi_pair(result);
    assert(result[0].status==a && strcmp(result[0].detail,detail)==0 && result[1].status==b);
    if (!fail_restore) assert(pin_read(2)==1 && pin_read(3)==0 && pin_read(4)==original_second);
}

int main(void)
{
    assert(mkdtemp(root));
    char path[192],lockpath[192];
    snprintf(lockpath,sizeof(lockpath),"%s/lock",root);
    setenv("DAL_GUI_LED_ROOT",root,1);
    setenv("DAL_GUI_MIPI_LOCK",lockpath,1);
    for (unsigned i=0;i<5;i++) {
        snprintf(path,sizeof(path),"%s/%s",root,pins[i]);
        assert(mkdir(path,0700)==0);
        pin_write(i,i<=2);
    }
    probe(MIPI_PROBE_OK,"20+36",MIPI_PROBE_OK);
    assert(calls==4 && seen[0]==0x20 && seen[1]==0x36 && seen[2]==0x120 && seen[3]==0x136);
    original_second=1;
    pin_write(4,1);
    for (cold=1;cold<=2;cold++) {
        regs[6]=regs[7]=0xff;regs[2]=0xe1;regs[3]=0x39;lane=7;
        cold_reads=0;
        probe(MIPI_PROBE_OK,"20+36",cold==1?MIPI_PROBE_OK:MIPI_PROBE_MISS);
        assert(cold_reads==2 && regs[6]==0xff && regs[7]==0xff &&
               regs[2]==0xe1 && regs[3]==0x39 && lane==7);
    }
    cold=0;
    nack=0x20;
    probe(MIPI_PROBE_MISS,"nack20",MIPI_PROBE_OK);
    assert(calls==3);
    nack=0x36;
    probe(MIPI_PROBE_MISS,"nack36",MIPI_PROBE_OK);
    nack=0;bad_id=1;
    probe(MIPI_PROBE_FAIL,"id36",MIPI_PROBE_OK);
    pin_write(0,0);
    probe(MIPI_PROBE_BLOCK,"power_off",MIPI_PROBE_OK);
    assert(calls==2);
    int lock=open(lockpath,O_RDWR);
    assert(lock>=0 && flock(lock,LOCK_EX)==0);
    probe(MIPI_PROBE_BLOCK,"lock",MIPI_PROBE_BLOCK);
    assert(calls==0);
    close(lock);
    pin_write(0,1);bad_id=0;fail_restore=1;
    probe(MIPI_PROBE_FAIL,"restore",MIPI_PROBE_FAIL);
    for (unsigned i=0;i<5;i++) {
        pin_path(i,path);
        assert((i==3 ? rmdir(path) : unlink(path))==0);
        snprintf(path,sizeof(path),"%s/%s",root,pins[i]);
        assert(rmdir(path)==0);
    }
    assert(unlink(lockpath)==0 && rmdir(root)==0);
    puts("MIPI branch probes, isolation, failures and restoration: PASS");
}
