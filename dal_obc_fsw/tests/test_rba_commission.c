/* Drive the CAN-only commissioning loop against a simulated monotonic clock. */
#include <assert.h>
#include <time.h>
#include <unistd.h>
#include <stdint.h>

static uint64_t now_ms;
static int fake_clock(clockid_t clock, struct timespec *t)
{
    assert(clock == CLOCK_MONOTONIC);
    t->tv_sec = now_ms / 1000;
    t->tv_nsec = (now_ms % 1000) * 1000000;
    return 0;
}

static int fake_sleep(useconds_t us)
{
    now_ms += us / 1000;
    return 0;
}

#define clock_gettime fake_clock
#define usleep fake_sleep
#include "../src/services/rba_commission.c"
#undef clock_gettime
#undef usleep

static unsigned stage, starts, reads, scenario, warnings;
static uint64_t cancel_at;
static uint8_t flags;

static bool active(unsigned phase)
{
    stage = phase;
    return now_ms < cancel_at;
}

static void notice(uint8_t status)
{
    flags = status;
    if (flags == COMM_WAIT_LINK) {
        assert(now_ms >= 10000);
        if (scenario == 0) assert(now_ms == 15000);
        /* At 3 s per poll, the fifth new poll after the command is at 15 s. */
        if (scenario == 9) assert(now_ms == 15000);
        warnings++;
    }
}

uint8_t exp_uart_sensor_command(const char *cmd, char *buf, size_t len)
{
    assert(!strcmp(cmd, "motor5_commission 1 cycle 77"));
    starts++;
    snprintf(buf, len, "partial");
    return 2; /* Even the motion ACK can disappear. */
}

void exp_uart_reserve_burn(bool enable) { (void)enable; }
void exp_csp_commission_mode(bool active) { (void)active; }

int exp_csp_commission_status(HkExpIcdStatus *out, uint64_t *received, uint32_t *poll)
{
    reads++;
    *poll = now_ms / (scenario == 9 ? 3000 : 1000) + 1;
    *received = now_ms;
    *out = (HkExpIcdStatus){.layout_ver=3, .boot_id=9, .seq=now_ms/1000,
        .rba_cycle={77, ACCEPTED, 410, 0, 0, 0, 0, 0, 1000, 100000}};
    uint32_t *c = out->rba_cycle;
    if (scenario == 3 || scenario == 4 || scenario == 9) return -1;
    if (now_ms < 1000) {
        c[TOKEN] = 76;
        c[RESULT] = DONE | RETURNING;
        c[BACK_STEPS] = 410;
    } else if (scenario == 0) {
        if (now_ms < 4000 || (now_ms >= 6000 && now_ms < 199800)) return -1;
        if (now_ms >= 199800) {
            c[RESULT] = DONE | RETURNING;
            c[BACK_STEPS] = 412;
        }
    } else if (scenario == 1) {
        if (now_ms < 100000) return -1;
        c[RESULT] = ENDPOINT_MISSING;
    } else if (scenario == 2) {
        if (now_ms < 200000) return -1;
        c[RESULT] = ENDPOINT_MISSING | RETURNING;
        c[BACK_STEPS] = 980;
    } else if (scenario == 5) {
        out->boot_id++;
    } else if (scenario == 6) {
        c[RESULT] = STEP_EXHAUSTED;
        c[OUT_STEPS] = 1000;
    } else if (scenario == 7) {
        c[RESULT] = RETURNING | STEP_EXHAUSTED;
        c[BACK_STEPS] = 1000;
    } else {
        c[RESULT] = RETURNING | DONE;
        c[BACK_STEPS] = 1001;
    }
    return 0;
}

int main(void)
{
    for (scenario=0; scenario<=9; ++scenario) {
        starts = reads = warnings = now_ms = flags = 0;
        cancel_at = scenario == 4 ? 1120 : UINT64_MAX;
        int code = motor_cycle(active, 77, 9, notice);
        assert(starts == 1 && reads);
        if (scenario == 0) {
            assert(code == 0 && stage == COMM_HOME && !flags && warnings == 1);
            assert(now_ms >= 199800 && now_ms < 201000);
        } else if (scenario == 1 || scenario == 6) {
            assert(code == COMM_NO_MAX && stage == COMM_MAX);
            assert(now_ms == (scenario == 1 ? 100000 : 1000));
        } else if (scenario == 2 || scenario == 7) {
            assert(code == COMM_NO_HOME && stage == COMM_HOME);
            assert(now_ms == (scenario == 2 ? 200000 : 1000));
        } else if (scenario == 3 || scenario == 8 || scenario == 9) {
            assert(code == COMM_IO_FAIL && now_ms == 203000 && warnings == 1);
        } else {
            assert(code == COMM_IO_FAIL && now_ms == (scenario == 4 ? cancel_at : 1000));
        }
    }
    puts("CAN commissioning, stale tokens, reset, step cap, timeouts and STOP passed");
    return 0;
}
