#include "dal_storage.h"
#include "services/capture_stamp.h"
#include "services/uvc_capture.h"
#include "services/gui_hw.h"
#include "dal_obc_config.h"

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>
#include <time.h>

#define UVC_HISTORY 8
typedef struct { uint32_t id; uint8_t state, error; } job_state_t;
typedef struct { uint8_t camera, pwm_duty, seconds, slot; int recorder_fd; uint32_t id; char path[512], directory[512]; } job_arg_t;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static job_state_t history[4][UVC_HISTORY];
static unsigned next_slot[4];
static bool busy;
/* Monotonic deadlines in nanoseconds. A zero deadline means disabled. */
static struct { uint32_t seconds; uint64_t deadline; } schedule[4];
static unsigned first_camera;

static uint64_t monotonic_ns(void)
{
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (uint64_t)now.tv_sec * 1000000000ULL + now.tv_nsec;
}

int uvc_auto_configure(uint8_t camera, uint32_t seconds)
{
    if (camera < 1 || camera > 4 || !seconds) return -1;
    pthread_mutex_lock(&lock);
    unsigned i = camera - 1;
    if (schedule[i].seconds != seconds && schedule[i].deadline)
        schedule[i].deadline = monotonic_ns() + seconds * 1000000000ULL;
    schedule[i].seconds = seconds;
    pthread_mutex_unlock(&lock);
    return 0;
}

int uvc_auto_control(uint8_t camera, bool enable)
{
    if (camera < 1 || camera > 4) return -1;
    unsigned i = camera - 1;
    pthread_mutex_lock(&lock);
    int rc = 0;
    if (!enable) schedule[i].deadline = 0;
    else if (!schedule[i].seconds) rc = -1;
    else if (!schedule[i].deadline)
        schedule[i].deadline = monotonic_ns() + schedule[i].seconds * 1000000000ULL;
    pthread_mutex_unlock(&lock);
    return rc;
}
static int video_control = -1;
static uint8_t video_camera;
static uint32_t video_id;

bool uvc_video_active(void)
{
    pthread_mutex_lock(&lock);
    bool active = video_control >= 0;
    pthread_mutex_unlock(&lock);
    return active;
}

int uvc_record_stop(uint8_t camera, uint32_t request_id)
{
    pthread_mutex_lock(&lock);
    int result = -1;
    if (video_control >= 0 && camera == video_camera && (!request_id || request_id == video_id))
        result = send(video_control, "S", 1, MSG_NOSIGNAL | MSG_DONTWAIT) == 1 ? 0 : -1;
    pthread_mutex_unlock(&lock);
    return result;
}

static int profile_pwm(uint8_t camera, uint8_t *duty)
{
    const char *root = getenv("DAL_UVC_PROFILE_DIR");
    if (!root || !*root) root = "/var/lib/dal/uvc";
    char path[512];
    if (snprintf(path, sizeof(path), "%s/camera%u.bin", root, camera) >= (int)sizeof(path)) return -1;
    FILE *fp = fopen(path, "rb");
    if (!fp) { if (errno == ENOENT) { *duty = 0; return 0; } return -1; }
    uint8_t profile[32];
    size_t n = fread(profile, 1, sizeof(profile), fp);
    int extra = fgetc(fp);
    fclose(fp);
    if (n != sizeof(profile) || extra != EOF || profile[0] != camera || profile[1] != 1) return -1;
    uint16_t mask = (uint16_t)profile[2] | ((uint16_t)profile[3] << 8);
    if (mask & 0xe000 || profile[31] > 100 || (profile[31] && !(mask & (1u << 12)))) return -1;
    *duty = (mask & (1u << 12)) ? profile[31] : 0;
    return 0;
}

static bool capture_path(const char *directory, uint8_t camera, const char *suffix, char *path, size_t capacity)
{
    /* A second capture in the same second may use the next actual UTC second. */
    for (unsigned attempt = 0; attempt < 2; ++attempt) {
        time_t now = time(NULL);
        char stamp[11];
        if (!capture_stamp(now, stamp)) return false;
        int n = snprintf(path, capacity, "%s/USB%u_%s%s", directory, camera - 1, stamp, suffix);
        if (n < 0 || (size_t)n >= capacity) return false;
        struct stat st;
        if (lstat(path, &st) < 0) return errno == ENOENT;
        if (attempt == 0) sleep(1);
    }
    return false;
}

static job_state_t *find_job(uint8_t camera, uint32_t id)
{
    for (unsigned i = 0; i < UVC_HISTORY; ++i)
        if (history[camera - 1][i].id == id) return &history[camera - 1][i];
    return NULL;
}

static bool prepare_job(job_arg_t *job)
{
    uint32_t space = (job->seconds ? 16 + 2 * 21 * job->seconds : 16) * DAL_MIB;
    return dal_camera_directory(space, job->directory, sizeof(job->directory)) == 0 &&
           profile_pwm(job->camera, &job->pwm_duty) == 0;
}

static void *capture_worker(void *opaque)
{
    job_arg_t *job = opaque;
    char camera_arg[2] = {(char)('0' + job->camera), 0};
    const char *tool = getenv("DAL_USB_CAM_TOOL");
    if (!tool || !*tool) tool = "/home/root/tools/bin/usb_cam";
    pthread_mutex_lock(&lock);
    job_state_t *entry = &history[job->camera - 1][job->slot];
    if (entry && !job->seconds) entry->state = 2;
    pthread_mutex_unlock(&lock);

    /* Automatic jobs perform storage/profile I/O here, outside the FSW timer. */
    bool path_ok = (job->id || prepare_job(job)) && capture_path(job->directory, job->camera, job->seconds ? "V.jpg" : ".jpg", job->path, sizeof(job->path));
    bool lit = path_ok && job->pwm_duty > 0;
    bool led_ok = !lit || gui_hw_set_led(job->pwm_duty) == 0;
    char seconds[4], control[16];
    snprintf(seconds, sizeof(seconds), "%u", job->seconds);
    snprintf(control, sizeof(control), "%d", job->recorder_fd);
    fprintf(stderr, "USB camera %u: request=%u %s destination=%s\n", job->camera, job->id,
            job->seconds ? "record" : "capture", path_ok ? job->path : job->directory);
    pid_t pid = path_ok && led_ok ? fork() : -1;
    int status = 0;
    if (pid == 0) {
        int fd = open("/dev/null", O_WRONLY);
        if (fd >= 0) {
            dup2(fd, STDOUT_FILENO);
            close(fd);
        }
        if (job->seconds) {
            if (fcntl(job->recorder_fd, F_SETFD, 0) < 0) _exit(127);
            execl(tool, tool, camera_arg, "-o", job->path, "--record", seconds,
                  "--control-fd", control, (char *)NULL);
            _exit(127);
        }
        execl(tool, tool, camera_arg, "-o", job->path, (char *)NULL);
        _exit(127);
    }
    if (job->seconds) {
        close(job->recorder_fd);
        char notice;
        for (;;) {
            ssize_t n = recv(video_control, &notice, 1, 0);
            if (n < 0 && errno == EINTR) continue;
            if (n != 1) break;
            pthread_mutex_lock(&lock);
            if (notice == 'R') entry->state = UVC_RECORDING;
            if (notice == 'F') entry->state = UVC_FINALIZING;
            pthread_mutex_unlock(&lock);
            /* Acquisition is complete. Encryption can take longer than the clip. */
            if (notice == 'F' && lit && gui_hw_set_led(0) == 0) lit = false;
        }
    }
    if (pid > 0) {
        pid_t waited;
        do { waited = waitpid(pid, &status, 0); } while (waited < 0 && errno == EINTR);
        if (waited < 0) status = -1;
    } else status = -1;
    bool led_off_ok = !lit || gui_hw_set_led(0) == 0;
    bool ok = led_ok && led_off_ok && status >= 0 && WIFEXITED(status) && WEXITSTATUS(status) == 0;
    struct stat st;
    bool saved = ok && stat(job->path, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0 &&
                 !dal_product_link(job->path, false);
    fprintf(stderr, "USB camera %u: request=%u %s path=%s helper_exit=%d LED_ok=%d\n",
            job->camera, job->id, saved ? "saved" : "failed", job->path,
            status >= 0 && WIFEXITED(status) ? WEXITSTATUS(status) : -1, led_ok && led_off_ok);
    pthread_mutex_lock(&lock);
    entry->state = job->seconds ? (saved ? UVC_VIDEO_SAVED : UVC_VIDEO_FAILED) : (saved ? 3 : 4);
    entry->error = saved ? 0 : ok ? 2 : 1;
    if (job->seconds) {
        close(video_control);
        video_control = -1;
    }
    busy = false;
    pthread_mutex_unlock(&lock);
    free(job);
    return NULL;
}

/* Called with lock held. The worker takes ownership on success. */
static int queue_locked(job_arg_t *job)
{
    uint8_t camera = job->camera, video_seconds = job->seconds;
    uint32_t request_id = job->id;
    if (busy || (request_id && find_job(camera, request_id))) return -2;
    if (video_seconds) {
        int pair[2];
        if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pair)) {
            return -1;
        }
        video_control = pair[0];
        job->recorder_fd = pair[1];
        video_camera = camera;
        video_id = request_id;
    }
    unsigned slot = next_slot[camera - 1] % UVC_HISTORY;
    job->slot = slot;
    pthread_t thread;
    if (pthread_create(&thread, NULL, capture_worker, job) != 0) {
        if (video_seconds) {
            close(video_control);
            close(job->recorder_fd);
            video_control = -1;
        }
        return -1;
    }
    history[camera - 1][slot] = (job_state_t){.id = request_id, .state = video_seconds ? UVC_VIDEO_STARTING : 1};
    next_slot[camera - 1]++;
    busy = true;
    pthread_detach(thread);
    return 0;
}

int uvc_capture_queue(uint8_t camera, uint32_t request_id, uint8_t video_seconds)
{
    if (camera < 1 || camera > 4 || !request_id || video_seconds > 60) return -2;
    job_arg_t *job = calloc(1, sizeof(*job));
    if (!job) return -1;
    job->camera = camera;
    job->id = request_id;
    job->seconds = video_seconds;
    int rc = -1;
    if (prepare_job(job)) {
        pthread_mutex_lock(&lock);
        rc = queue_locked(job);
        pthread_mutex_unlock(&lock);
    }
    if (rc) free(job);
    return rc;
}

void uvc_auto_tick(void)
{
    pthread_mutex_lock(&lock);
    uint64_t now = monotonic_ns();
    unsigned start = first_camera;
    for (unsigned n = 0; n < 4; ++n) {
        unsigned i = (start + n) % 4;
        uint64_t due = schedule[i].deadline;
        if (!due || now < due) continue;
        uint64_t period = schedule[i].seconds * 1000000000ULL;
        schedule[i].deadline = now + period - (now - due) % period;
        if (busy) continue;
        job_arg_t *job = calloc(1, sizeof(*job));
        if (!job) continue;
        job->camera = i + 1; /* ID zero denotes an internal JPEG job. */
        if (queue_locked(job)) free(job);
        else first_camera = (i + 1) % 4;
    }
    pthread_mutex_unlock(&lock);
}

uint8_t uvc_capture_summary(uint8_t reply[6])
{
    uint16_t states = 0, errors = 0, known = 0;
    uint8_t enabled = 0;
    pthread_mutex_lock(&lock);
    for (unsigned camera = 0; camera < 4; ++camera) {
        if (schedule[camera].deadline) enabled |= 1u << camera;
        if (!next_slot[camera]) continue;
        job_state_t *entry = &history[camera][(next_slot[camera] - 1) % UVC_HISTORY];
        states |= (uint16_t)((entry->state & 15u) << (4 * camera));
        errors |= (uint16_t)((entry->error & 15u) << (4 * camera));
        known |= (uint16_t)(1u << camera);
    }
    pthread_mutex_unlock(&lock);
    reply[0] = (uint8_t)states; reply[1] = (uint8_t)(states >> 8);
    reply[2] = (uint8_t)errors; reply[3] = (uint8_t)(errors >> 8);
    reply[4] = (uint8_t)known; reply[5] = (uint8_t)(known >> 8);
    return enabled;
}
