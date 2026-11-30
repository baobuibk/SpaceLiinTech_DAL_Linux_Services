#include "services/obc_reboot.h"

#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_t worker;
static bool started;
static bool simulate;
static atomic_bool pending;
static atomic_bool stopping;

static void pause_ms(long milliseconds)
{
    struct timespec delay = { milliseconds / 1000, (milliseconds % 1000) * 1000000L };
    while (nanosleep(&delay, &delay) && errno == EINTR) {}
}

static void *run(void *unused)
{
    (void)unused;
    /* Give the console/RS-422 ACK time to leave before stopping services. */
    pause_ms(1000);
    if (atomic_load(&stopping)) return NULL;
    if (simulate) {
        fprintf(stderr, "[OBC-REBOOT] simulated reboot; no system command executed\n");
        return NULL;
    }
    char *args[] = { "systemctl", "--no-block", "reboot", NULL };
    pid_t child;
    int error = posix_spawnp(&child, args[0], NULL, NULL, args, environ);
    if (!error) {
        int status = 0;
        bool reaped = false;
        for (unsigned i = 0; i < 100; ++i) {
            pid_t result = waitpid(child, &status, WNOHANG);
            if (result == child) { reaped = true; break; }
            if (result < 0 && errno != EINTR) { error = errno; break; }
            pause_ms(50);
        }
        if (!reaped) {
            kill(child, SIGKILL);
            while (waitpid(child, &status, 0) < 0 && errno == EINTR) {}
            if (!error) error = ETIMEDOUT;
        } else if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
            error = EIO;
        }
    }
    if (error) {
        fprintf(stderr, "[OBC-REBOOT] request failed: %s; operator may retry\n", strerror(error));
        atomic_store(&pending, false);
    } else {
        fprintf(stderr, "[OBC-REBOOT] reboot submitted to systemd\n");
    }
    return NULL;
}

int obc_reboot_request(void)
{
    pthread_mutex_lock(&lock);
    if (atomic_load(&pending)) { pthread_mutex_unlock(&lock); return 0; }
    if (started) { pthread_join(worker, NULL); started = false; }
    const char *value = getenv("DAL_OBC_REBOOT_SIMULATE");
    simulate = value && !strcmp(value, "1");
    if (!simulate && geteuid() != 0) { pthread_mutex_unlock(&lock); return -1; }
    atomic_store(&stopping, false);
    atomic_store(&pending, true);
    int error = pthread_create(&worker, NULL, run, NULL);
    if (error) atomic_store(&pending, false);
    else {
        started = true;
        fprintf(stderr, "[OBC-REBOOT] accepted; reboot scheduled in 1000 ms%s\n", simulate ? " (simulation)" : "");
    }
    pthread_mutex_unlock(&lock);
    return error ? -1 : 0;
}

void obc_reboot_stop(void)
{
    pthread_mutex_lock(&lock);
    atomic_store(&stopping, true);
    if (started) { pthread_join(worker, NULL); started = false; }
    atomic_store(&pending, false);
    pthread_mutex_unlock(&lock);
}
