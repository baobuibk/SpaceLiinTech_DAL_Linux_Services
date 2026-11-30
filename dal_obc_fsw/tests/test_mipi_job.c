#include "services/mipi_job.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static void pause_ms(unsigned ms)
{
    struct timespec t = {.tv_sec = ms / 1000, .tv_nsec = (ms % 1000) * 1000000};
    nanosleep(&t, NULL);
}
static uint32_t get_id(const uint8_t *p)
{
    return p[4] | (uint32_t)p[5]<<8 | (uint32_t)p[6]<<16 | (uint32_t)p[7]<<24;
}
static void finished(uint8_t p[200], size_t *n)
{
    for (unsigned i = 0; i < 100; ++i) {
        assert(mipi_job_status(0, p, n) == 0);
        if (p[0] != 1) return;
        pause_ms(20);
    }
    assert(!"job did not finish");
}
int main(int argc, char **argv)
{
    if (argc == 5 && !strcmp(argv[1], "--gui-hw")) {
        pause_ms(200);
        const char *mode = getenv("MIPI_TEST_MODE");
        if (mode && !strcmp(mode, "hang")) { sleep(30); return 0; }
        if (mode && !strcmp(mode, "fail")) return 1;
        assert(!strcmp(argv[3], "2") && !strcmp(argv[4], "3"));
        if (!strcmp(argv[2], "mipi-capture") && !(mode && !strcmp(mode, "missing")))
            puts("Saved /tmp/MIPI1.3_H_000001.png (12345 bytes)");
        return 0;
    }
    uint8_t p[200]; size_t n;
    assert(mipi_job_status(0, p, &n) == 0 && n == 16 && p[0] == 0);
    assert(mipi_job_request(1, 0, 0, 1) < 0);
    assert(mipi_job_request(1, 2, 4, 2) < 0);
    assert(mipi_job_request(3, 2, 3, 3) < 0);
    assert(mipi_job_request(1, 2, 3, 4) == 0);
    assert(mipi_job_status(0, p, &n) == 0 && p[0] == 1);
    assert(mipi_job_request(1, 2, 3, 4) == 0); /* retransmission */
    assert(mipi_job_summary() == ((4 << 10) | (3 << 8) | (1 << 7) | (1 << 6) | (1 << 4)));
    uint32_t id = get_id(p);
    assert(id && mipi_job_request(0, 2, 3, 5) < 0);
    assert(mipi_job_status(id+1, p, &n) < 0);
    finished(p, &n);
    assert(p[0] == 2 && p[1] == 2 && p[2] == 3 && p[3] == 0);
    assert(n == 16 + strlen("/tmp/MIPI1.3_H_000001.png"));
    assert(!memcmp(p+16, "/tmp/MIPI1.3_H_000001.png", n-16));
    assert(p[8] == (12345 & 255) && p[9] == (12345 >> 8));
    setenv("MIPI_TEST_MODE", "fail", 1);
    assert(mipi_job_request(1, 2, 3, 6) == 0);
    finished(p, &n);
    assert(p[0] == 3 && p[3] == 1 && n == 16);
    setenv("MIPI_TEST_MODE", "missing", 1);
    assert(mipi_job_request(1, 2, 3, 7) == 0);
    finished(p, &n);
    assert(p[0] == 3 && p[3] == 3);
    unsetenv("MIPI_TEST_MODE");
    assert(mipi_job_request(0, 2, 3, 8) == 0);
    finished(p, &n);
    assert(p[0] == 2 && n == 16);
    setenv("MIPI_TEST_MODE", "hang", 1);
    assert(mipi_job_request(1, 2, 3, 9) == 0);
    pause_ms(50);
    mipi_job_stop();
    assert(mipi_job_status(0, p, &n) == 0 && p[0] == 3 && p[3] == 2);
    mipi_job_stop();
    puts("MIPI jobs: acceptance, busy, id, saved path, failures, route and shutdown OK");
    return 0;
}
