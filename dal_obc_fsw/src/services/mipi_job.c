#include "services/mipi_job.h"
#include <pthread.h>
#include <spawn.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <signal.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <errno.h>

extern char **environ;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_t thread;
static bool joinable;
static atomic_bool stopping;
static uint8_t state, board, sensor, operation, error;
static uint32_t request_id;
static uint64_t bytes;
static char path[185];

/* pread leaves the helper's shared stdout/stderr file offset untouched. */
static void forward_output(FILE *output, off_t *offset)
{
    char buffer[4096];
    for (unsigned i = 0; i < 16; ++i) {
        ssize_t n = pread(fileno(output), buffer, sizeof(buffer), *offset);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        fwrite(buffer, 1, (size_t)n, stderr);
        fflush(stderr);
        *offset += n;
    }
}

static void *worker(void *unused)
{
    (void)unused;
    char b[4], s[4];
    snprintf(b, sizeof(b), "%u", board);
    snprintf(s, sizeof(s), "%u", sensor);
    char *args[] = {"/proc/self/exe", "--gui-hw",
                   operation ? "mipi-capture" : "mipi-route", b, s, NULL};
    FILE *output = tmpfile();
    off_t logged = 0;
    pid_t child = -1;
    int status = 0, failed = 1;
    if (output) {
        posix_spawn_file_actions_t actions;
        posix_spawnattr_t attr;
        posix_spawn_file_actions_init(&actions);
        posix_spawn_file_actions_adddup2(&actions, fileno(output), STDOUT_FILENO);
        posix_spawn_file_actions_adddup2(&actions, fileno(output), STDERR_FILENO);
        posix_spawnattr_init(&attr);
        posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETPGROUP);
        posix_spawnattr_setpgroup(&attr, 0);
        int rc = posix_spawn(&child, args[0], &actions, &attr, args, environ);
        posix_spawnattr_destroy(&attr);
        posix_spawn_file_actions_destroy(&actions);
        if (rc == 0) {
            struct timespec start, now;
            clock_gettime(CLOCK_MONOTONIC, &start);
            for (;;) {
                forward_output(output, &logged);
                pid_t done = waitpid(child, &status, WNOHANG);
                if (done == child) {
                    failed = !(WIFEXITED(status) && WEXITSTATUS(status) == 0);
                    break;
                }
                if (done < 0 && errno != EINTR) break;
                clock_gettime(CLOCK_MONOTONIC, &now);
                if (atomic_load(&stopping) || now.tv_sec - start.tv_sec >= 600) {
                    kill(-child, SIGKILL);
                    while (waitpid(child, &status, 0) < 0 && errno == EINTR) {}
                    failed = 2;
                    break;
                }
                struct timespec pause = {.tv_nsec = 100000000};
                nanosleep(&pause, NULL);
            }
            /* Remove any descendants that outlived the helper. */
            kill(-child, SIGKILL);
        }
    }
    char saved[185] = {0};
    unsigned long long count = 0;
    if (output) {
        forward_output(output, &logged);
        char line[1024];
        rewind(output);
        while (fgets(line, sizeof(line), output)) {
            char candidate[1024];
            unsigned long long size;
            if (sscanf(line, "Saved %1023s (%llu bytes)", candidate, &size) == 2 &&
                strlen(candidate) >= 4 && !strcmp(candidate + strlen(candidate) - 4, ".png")) {
                if (strlen(candidate) < sizeof(saved)) {
                    strcpy(saved, candidate);
                    count = size;
                }
            }
        }
        fclose(output);
    }
    pthread_mutex_lock(&lock);
    if (!failed && operation && (!saved[0] || !count)) failed = 3;
    fprintf(stderr, "[MIPI] camera=%u sensor=%u operation=%u result=%d\n", board, sensor, operation, failed);
    error = (uint8_t)failed;
    state = failed ? 3 : 2;
    bytes = count;
    strcpy(path, saved);
    pthread_mutex_unlock(&lock);
    return NULL;
}

int mipi_job_request(uint8_t op, uint8_t camera, uint8_t channel, uint32_t id)
{
    if (!id || op > 1 || camera < 1 || camera > 2 || channel > 3) return -1;
    pthread_mutex_lock(&lock);
    if (request_id == id) {
        int rc = (board == camera && sensor == channel && operation == op) ? 0 : -1;
        pthread_mutex_unlock(&lock);
        return rc;
    }
    if (state == 1) { pthread_mutex_unlock(&lock); return -1; }
    if (joinable) { pthread_join(thread, NULL); joinable = false; }
    operation = op; board = camera; sensor = channel;
    state = 1; error = 0; bytes = 0; path[0] = 0;
    request_id = id;
    atomic_store(&stopping, false);
    if (pthread_create(&thread, NULL, worker, NULL) != 0) {
        state = 3; error = 1;
        pthread_mutex_unlock(&lock);
        return -1;
    }
    joinable = true;
    pthread_mutex_unlock(&lock);
    return 0;
}

/* MIPI word in uvc_stat bytes 2–3. Bits 0–3 are reserved. */
uint16_t mipi_job_summary(void)
{
    pthread_mutex_lock(&lock);
    uint16_t summary = 0;
    if (state)
        summary = (uint16_t)((state << 4) | (operation << 6) | ((board-1) << 7) |
                             (sensor << 8) | ((request_id & 63u) << 10));
    pthread_mutex_unlock(&lock);
    return summary;
}

int mipi_job_status(uint32_t id, uint8_t out[200], size_t *length)
{
    pthread_mutex_lock(&lock);
    if (id && id != request_id) { pthread_mutex_unlock(&lock); return -1; }
    out[0] = state; out[1] = board; out[2] = sensor; out[3] = error;
    for (unsigned i = 0; i < 4; ++i) out[4+i] = (uint8_t)(request_id >> (8*i));
    for (unsigned i = 0; i < 8; ++i) out[8+i] = (uint8_t)(bytes >> (8*i));
    size_t n = strlen(path);
    memcpy(out + 16, path, n);
    *length = 16 + n;
    pthread_mutex_unlock(&lock);
    return 0;
}

void mipi_job_stop(void)
{
    atomic_store(&stopping, true);
    /* Called after command dispatch has stopped; worker can still acquire lock. */
    if (joinable) { pthread_join(thread, NULL); joinable = false; }
}
