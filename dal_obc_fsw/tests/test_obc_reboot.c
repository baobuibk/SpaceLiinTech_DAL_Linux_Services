/* Intercept process/privilege operations: this test cannot reboot the host. */
#define geteuid mock_geteuid
#define posix_spawnp mock_spawn
#define waitpid mock_waitpid
#define kill mock_kill
#include "../src/services/obc_reboot.c"
#undef geteuid
#undef posix_spawnp
#undef waitpid
#undef kill
#include <assert.h>

static uid_t test_uid;
static atomic_int calls;
static int spawn_error;

uid_t mock_geteuid(void) { return test_uid; }
int mock_spawn(pid_t *pid, const char *path, const posix_spawn_file_actions_t *actions,
               const posix_spawnattr_t *attrs, char *const argv[], char *const env[])
{
    (void)actions; (void)attrs; (void)env;
    assert(!strcmp(path, "systemctl"));
    assert(!strcmp(argv[0], "systemctl") && !strcmp(argv[1], "--no-block"));
    assert(!strcmp(argv[2], "reboot") && argv[3] == NULL);
    atomic_fetch_add(&calls, 1);
    *pid = 123;
    return spawn_error;
}
pid_t mock_waitpid(pid_t pid, int *status, int flags)
{
    (void)flags; assert(pid == 123); *status = 0; return pid;
}
int mock_kill(pid_t pid, int signal)
{
    (void)pid; (void)signal; assert(!"unexpected kill"); return 0;
}
static void wait_finished(void)
{
    for (unsigned i = 0; i < 100 && atomic_load(&calls) == 0; ++i) pause_ms(20);
    assert(atomic_load(&calls) == 1);
    /* Stop joins the worker, including waitpid and final result processing. */
    obc_reboot_stop();
}
int main(void)
{
    unsetenv("DAL_OBC_REBOOT_SIMULATE");
    test_uid = 1000;
    assert(obc_reboot_request() == -1 && atomic_load(&calls) == 0);
    test_uid = 0;
    assert(obc_reboot_request() == 0);
    assert(obc_reboot_request() == 0);
    pause_ms(100); assert(atomic_load(&calls) == 0); /* ACK grace, no early exec */
    wait_finished();
    atomic_store(&calls, 0);
    assert(obc_reboot_request() == 0);
    obc_reboot_stop(); /* Cancels a scheduled reboot before process launch. */
    assert(atomic_load(&calls) == 0);
    spawn_error = ENOENT;
    assert(obc_reboot_request() == 0);
    for (unsigned i = 0; i < 100 && atomic_load(&pending); ++i) pause_ms(20);
    assert(!atomic_load(&pending) && atomic_load(&calls) == 1);
    spawn_error = 0; atomic_store(&calls, 0);
    assert(obc_reboot_request() == 0); /* Failure allows an explicit retry. */
    wait_finished();
    atomic_store(&calls, 0);
    setenv("DAL_OBC_REBOOT_SIMULATE", "1", 1);
    test_uid = 1000;
    assert(obc_reboot_request() == 0);
    pause_ms(1100); obc_reboot_stop();
    assert(atomic_load(&calls) == 0);
    puts("OBC reboot: privilege, ACK grace, argv, deduplication, cancellation, retry and simulation OK");
    return 0;
}
