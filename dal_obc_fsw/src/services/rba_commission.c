#include "services/rba_commission.h"
#include "services/exp_uart_service.h"
#include "services/exp_csp_service.h"
#include "services/exp_link_watch.h"
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

typedef bool (*progress_fn)(unsigned);
typedef void (*report_fn)(uint8_t);
static uint64_t millis(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static bool pause_ms(progress_fn advance, unsigned phase, unsigned duration)
{
    uint64_t until = millis() + duration;
    while (millis() < until) {
        if (!advance(phase)) return false;
        usleep(20000);
    }
    return advance(phase);
}

static bool has_response(char *buf, const char *response)
{
    char *save = NULL;
    for (char *s = strtok_r(buf, "\r\n", &save); s; s = strtok_r(NULL, "\r\n", &save))
        if (!strncmp(s, response, strlen(response))) return true;
    return false;
}

static bool expect(const char *command, const char *response)
{
    char buf[512];
    return !exp_uart_sensor_command(command, buf, sizeof(buf)) && has_response(buf, response);
}

/* RPARAM table 12, layout 3. All observation is through the CAN worker.
 * UART carries only single-shot controls, including cancellation. */
enum { TOKEN, RESULT, OUT_STEPS, BACK_STEPS, INIT_ID, FLAGS, STEP_LIMIT=8, STROKE_MS };
enum { READY=0x100, HOME=0x200, MAX_ACTIVE=0x400, VALID=0x800, RAIL=0x1000 };
enum { QUEUED=0, ACCEPTED=1, DONE=2, LIMIT_INVALID=14, ENDPOINT_MISSING=19,
       STEP_EXHAUSTED=20, RETURNING=0x100 };
enum { COMM_STROKE_MS=100000, COMM_STEP_LIMIT=1000 };

typedef struct {
    HkExpIcdStatus data;
    uint64_t received;
    uint32_t poll;
} can_sample_t;

static int sample(can_sample_t *s)
{
    if (exp_csp_commission_status(&s->data, &s->received, &s->poll)) return COMM_IO_FAIL;
    const uint32_t *c = s->data.rba_cycle;
    if (s->data.layout_ver != 3 || c[STEP_LIMIT] != COMM_STEP_LIMIT ||
        c[STROKE_MS] != COMM_STROKE_MS) return COMM_NOT_HOME;
    return 0;
}

static int preflight(progress_fn advance, bool *holding, uint32_t *boot, uint32_t token)
{
    const uint64_t deadline = millis() + EXP_LINK_TIMEOUT_MS;
    can_sample_t s;
    do {
        int err = sample(&s);
        if (err == COMM_NOT_HOME) return err;
        if (!err) {
            const uint8_t *r = s.data.rba_stat;
            if ((r[0] & 0x18) || (r[3] & 0xf0) != 0x80 ||
                (r[4] && r[4] != 5) || (r[5] && r[5] != 4 && r[5] != 5) ||
                s.data.rba_cycle[TOKEN] == token) return COMM_INIT_FAIL;
            *holding = r[5] == 4;
            *boot = s.data.boot_id;
            return 0;
        }
        if (!pause_ms(advance, COMM_POWER, 100)) break;
    } while (millis() < deadline);
    return COMM_IO_FAIL;
}

static int init_and_check(progress_fn advance, unsigned phase, uint32_t boot)
{
    char reply[512], *save = NULL;
    unsigned ticket = 0;
    if (!advance(phase) || exp_uart_sensor_command("motor5_init", reply, sizeof(reply)))
        return COMM_IO_FAIL;
    for (char *line = strtok_r(reply, "\r\n", &save); line; line = strtok_r(NULL, "\r\n", &save)) {
        char state[32];
        long pos;
        if (!strncmp(line, "ERROR ", 6)) return COMM_INIT_FAIL;
        if (sscanf(line, "%31s request=%u position=%ld", state, &ticket, &pos) == 3) {
            if (strcmp(state,"DONE") && strcmp(state,"QUEUED") && strcmp(state,"ACCEPTED"))
                return COMM_INIT_FAIL;
            break;
        }
        ticket = 0;
    }
    if (!ticket) return COMM_INIT_FAIL;

    const uint64_t start = millis();
    uint64_t deadline = start + EXP_LINK_TIMEOUT_MS;
    uint32_t seq = 0;
    bool initialized = false;
    int err = COMM_IO_FAIL;
    do {
        can_sample_t s;
        if (!sample(&s) && s.received > start) {
            const uint32_t *c = s.data.rba_cycle;
            if (s.data.boot_id != boot) return COMM_IO_FAIL;
            if (c[INIT_ID] == ticket && (!initialized || seq != s.data.seq)) {
                seq = s.data.seq;
                unsigned flags = c[FLAGS], code = flags & 255;
                if (code > DONE) return COMM_INIT_FAIL;
                if (code == DONE) {
                    if (!initialized) { initialized = true; deadline = millis() + 5000; }
                    fprintf(stderr, "[Commission] CAN phase=%u init=%u rail=%d ready=%d valid=%d home=%d max=%d\n",
                            phase, ticket, !!(flags & RAIL), !!(flags & READY),
                            !!(flags & VALID), !!(flags & HOME), !!(flags & MAX_ACTIVE));
                    if ((flags & (VALID|HOME|MAX_ACTIVE|READY)) == (VALID|HOME|READY)) return 0;
                    err = flags & READY ? COMM_NOT_HOME : COMM_INIT_FAIL;
                }
            }
        } else err = COMM_IO_FAIL;
        if (!pause_ms(advance, phase, 100)) break;
    } while (millis() < deadline);
    return err;
}

static int motor_cycle(progress_fn advance, uint32_t token, uint32_t boot, report_fn report)
{
    unsigned phase = COMM_MAX;
    if (!advance(phase)) return COMM_NO_MAX;
    char cmd[64], reply[512];
    snprintf(cmd, sizeof(cmd), "motor5_commission 1 cycle %u", token);
    /* The cached INIT publication predates this command and is not a miss. */
    can_sample_t baseline;
    (void)sample(&baseline);
    uint32_t last_poll = baseline.poll;
    const uint64_t start = millis(), deadline = start + 2 * COMM_STROKE_MS + 3000;
    /* A missing ACK must never launch a second cycle. */
    if (!exp_uart_sensor_command(cmd, reply, sizeof(reply))) {
        char refused[80];
        snprintf(refused, sizeof(refused), "RBA_CYCLE token=%u leg=MAX result=", token);
        char *p = strstr(reply, refused);
        if (p && (strstr(p,"result=BUSY ") || strstr(p,"result=NOT_READY ") ||
                  strstr(p,"result=REFUSED "))) return COMM_INIT_FAIL;
    }
    bool waiting = false, seen = false;
    uint32_t seq = 0;
    ExpLinkWatch link = {.last_good_ms=start};
    do {
        can_sample_t s;
        bool fresh = false;
        if (!sample(&s)) {
            if (s.data.boot_id != boot) return COMM_IO_FAIL;
            const uint32_t *c = s.data.rba_cycle;
            bool back = (c[RESULT] & RETURNING) != 0;
            unsigned code = c[RESULT] & 255;
            bool matched = s.received > start && c[TOKEN] == token &&
                      !(c[RESULT] & ~0x1ffu) && code <= STEP_EXHAUSTED &&
                      (phase != COMM_HOME || back) && c[OUT_STEPS] <= COMM_STEP_LIMIT &&
                      c[BACK_STEPS] <= COMM_STEP_LIMIT && (back || !c[BACK_STEPS]);
            if (matched && (!seen || seq != s.data.seq)) {
                fresh = true;
                seen = true;
                seq = s.data.seq;
                if (waiting) { waiting = false; report(0); }
                phase = back ? COMM_HOME : COMM_MAX;
                if (!advance(phase)) return COMM_IO_FAIL;
                fprintf(stderr, "[Commission] CAN token=%u leg=%s out=%u back=%u result=%u%s\n",
                        token, back ? "MIN" : "MAX", c[OUT_STEPS], c[BACK_STEPS], code,
                        code == STEP_EXHAUSTED ? " STEP_LIMIT" : "");
                if (code == DONE && back && c[OUT_STEPS] && c[BACK_STEPS]) return 0;
                if (code == ENDPOINT_MISSING || code == LIMIT_INVALID || code == STEP_EXHAUSTED)
                    return back ? COMM_NO_HOME : COMM_NO_MAX;
                if (code > DONE) return COMM_INIT_FAIL;
            }
        }
        /* The 100 ms STOP loop may see one CAN read many times. */
        if (s.poll != last_poll) {
            last_poll = s.poll;
            exp_link_observe(&link, fresh, millis());
        }
        if (!waiting && exp_link_lost(&link, millis())) {
            waiting = true;
            report(COMM_WAIT_LINK);
            fprintf(stderr, "[Commission] CAN token=%u status=unavailable\n", token);
        }
        if (!pause_ms(advance, phase, 100)) return COMM_IO_FAIL;
    } while (millis() < deadline);
    return COMM_IO_FAIL;
}

/* EXP 506 applies the 30 s pulse to this attempt only. Keep STOP responsive
 * without polling telemetry or retrying a FIRE with an ambiguous response. */
static int burn(progress_fn advance)
{
    if (!advance(COMM_BURN) || !expect("burn_arm 1", "OK armed") ||
        !pause_ms(advance, COMM_BURN, 120)) return COMM_BURN_FAIL;
    if (!expect("burn_commission", "OK firing 30000 ms")) return COMM_BURN_FAIL;
    if (!pause_ms(advance, COMM_BURN, 30000) || !advance(COMM_OFF))
        return COMM_BURN_FAIL;
    /* Only hand the shared rail back to the motor after OFF is acknowledged. */
    return expect("burn_off", "OK both outputs off") ? 0 : COMM_BURN_FAIL;
}

static int prepare_motor(progress_fn advance, unsigned phase, bool holding, uint32_t boot)
{
    if (!advance(phase) || !expect("power_motor_on", "Power MOTOR ON: OK")) return COMM_POWER_FAIL;
    /* ON is acknowledged by EXP. INIT and the limit check still require a
     * fresh matching ticket, without a separate PAC voltage/age gate. */
    if (holding && (!expect("motor5_stop 1", "STOP_REQUESTED") ||
                    !pause_ms(advance, phase, 100))) return COMM_INIT_FAIL;
    return init_and_check(advance, phase, boot);
}

static bool confirm_off(uint32_t boot)
{
    if (!expect("power_motor_off", "Power MOTOR OFF: OK")) return false;
    const uint64_t start = millis();
    do {
        can_sample_t s;
        if (!sample(&s) && s.data.boot_id == boot && s.received > start &&
            !(s.data.rba_cycle[FLAGS] & RAIL) && !(s.data.rba_stat[0] & 32)) return true;
        usleep(50000);
    } while (millis() - start < 3000);
    return false;
}

int rba_commission(progress_fn advance, uint32_t token, report_fn report)
{
    if (!advance(COMM_POWER)) return 0;
    bool holding = false;
    uint32_t boot = 0;
    /* Reserve the UART for controls only. In particular, a CAN loss must
     * not start a background param_show or status query on this port. */
    exp_uart_reserve_burn(true);
    exp_csp_commission_mode(true);
    int err = preflight(advance, &holding, &boot, token);
    if (!err && advance(COMM_POWER)) {
        err = prepare_motor(advance, COMM_POWER, holding, boot);
        if (!err) err = burn(advance);
        if (!err) err = prepare_motor(advance, COMM_INIT, false, boot);
        if (!err) err = motor_cycle(advance, token, boot, report);
        if (err) {
            bool aborted = expect("burn_abort", "OK both outputs off");
            bool disabled = expect("motor5_disable", "DISABLE_REQUESTED");
            usleep(100000);
            bool off = confirm_off(boot);
            fprintf(stderr, "[Commission] error=%d abort=%d disable=%d rail_off=%d\n",
                    err, aborted, disabled, off);
            report((aborted ? 0 : COMM_ABORT_UNKNOWN) | (disabled ? 0 : COMM_DISABLE_UNKNOWN) |
                   (off ? 0 : COMM_OFF_UNKNOWN));
        }
    }
    exp_csp_commission_mode(false);
    exp_uart_reserve_burn(false);
    return err;
}
