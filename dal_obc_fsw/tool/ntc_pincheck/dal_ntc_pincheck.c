/* SAMA7G5 PIOC diagnostic and targeted PC15/PC16 input-direction repair.
 * --read never writes CFGR; --fix-input clears DIR only on those two GPIOs.
 * MSKR must select a pin for CFGR reads; restore the original selector.
 * Register layout: linux4microchip-2025.10-rc5 pinctrl-at91-pio4.c.
 */
#define _FILE_OFFSET_BITS 64
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <stdatomic.h>

#define PIO_BASE UINT32_C(0xe0014000)
#define PIOC_MSKR (0x80u / sizeof(uint32_t))
#define PIOC_CFGR (0x84u / sizeof(uint32_t))
static const unsigned pins[] = {15, 16, 17, 20};

static unsigned is_output(uint32_t cfg) { return (cfg >> 8) & 1u; }

static void snapshot(volatile uint32_t *regs, uint32_t cfgs[4])
{
    uint32_t saved = regs[PIOC_MSKR];
    /* Keep the selector-access window short; print only after restoring MSKR. */
    for (unsigned i = 0; i < sizeof(pins)/sizeof(pins[0]); ++i) {
        regs[PIOC_MSKR] = UINT32_C(1) << pins[i];
        atomic_thread_fence(memory_order_seq_cst);
        cfgs[i] = regs[PIOC_CFGR];
    }
    regs[PIOC_MSKR] = saved;
    atomic_thread_fence(memory_order_seq_cst);
}

static int fix_input(volatile uint32_t *regs)
{
    uint32_t saved = regs[PIOC_MSKR];
    int error = 0;
    /* Validate both pins before changing either. Never steal a peripheral pin. */
    for (unsigned pin = 15; pin <= 16; ++pin) {
        regs[PIOC_MSKR] = UINT32_C(1) << pin;
        atomic_thread_fence(memory_order_seq_cst);
        if (regs[PIOC_CFGR] & 7u) { error = 1; break; }
    }
    if (!error) {
        for (unsigned pin = 15; pin <= 16; ++pin) {
            regs[PIOC_MSKR] = UINT32_C(1) << pin;
            atomic_thread_fence(memory_order_seq_cst);
            uint32_t input_cfg = regs[PIOC_CFGR] & ~UINT32_C(0x100);
            regs[PIOC_CFGR] = input_cfg;
            atomic_thread_fence(memory_order_seq_cst);
            if (regs[PIOC_CFGR] != input_cfg) { error = 2; break; }
        }
    }
    regs[PIOC_MSKR] = saved;
    atomic_thread_fence(memory_order_seq_cst);
    return error;
}

static void show(unsigned pin, uint32_t cfg)
{
    printf("PC%-2u CFGR=0x%08x FUNC=%u DIR=%u (%s) PU=%u PD=%u\n",
           pin, cfg, cfg & 7u, is_output(cfg),
           is_output(cfg) ? "OUTPUT" : "INPUT",
           (cfg >> 9) & 1u, (cfg >> 10) & 1u);
}

static int self_test(void)
{
    uint32_t fake[64] = {0};
    fake[PIOC_MSKR] = 0x55aa;
    fake[PIOC_CFGR] = 0x800;
    uint32_t cfgs[4];
    snapshot(fake, cfgs);
    for (unsigned i = 0; i < 4; ++i) if (cfgs[i] != 0x800) return 1;
    if (fake[PIOC_MSKR] != 0x55aa || fake[PIOC_CFGR] != 0x800) return 1;
    if (!is_output(0x900) || is_output(0x800)) return 1;
    fake[PIOC_CFGR] = 0x900;
    if (fix_input(fake) || fake[PIOC_CFGR] != 0x800 || fake[PIOC_MSKR] != 0x55aa) return 1;
    fake[PIOC_CFGR] = 0xf901;
    if (fix_input(fake) != 1 || fake[PIOC_CFGR] != 0xf901 || fake[PIOC_MSKR] != 0x55aa) return 1;
    fake[PIOC_CFGR] = 0xfa00;
    if (fix_input(fake) || fake[PIOC_CFGR] != 0xfa00) return 1;
    puts("Self-test passed: read-only snapshot, targeted DIR clear, unrelated bits and MSKR preserved, peripheral mode refused.");
    return 0;
}

int main(int argc, char **argv)
{
    if (argc == 2 && !strcmp(argv[1], "--self-test")) return self_test();
    int repair = argc == 2 && !strcmp(argv[1], "--fix-input");
    if (argc != 2 || (strcmp(argv[1], "--read") && !repair)) {
        puts("Usage: dal_ntc_pincheck --read | --fix-input | --self-test\n"
             "--read: SAMA7G5 OBC only, run as root; inspect PC15/16/17/20.\n"
             "--fix-input: PC15/PC16 only, clear DIR (output -> input); other bits unchanged.");
        return argc == 2 && !strcmp(argv[1], "--help") ? 0 : 1;
    }
    long page = sysconf(_SC_PAGESIZE);
    if (page < 0 || (PIO_BASE % (unsigned long)page) != 0) {
        fputs("Unsupported page size\n", stderr); return 1;
    }
    int fd = open("/dev/mem", O_RDWR | O_SYNC);
    if (fd < 0) { fprintf(stderr, "open /dev/mem: %s\n", strerror(errno)); return 1; }
    void *map = mmap(NULL, (size_t)page, PROT_READ | PROT_WRITE,
                     MAP_SHARED, fd, (off_t)PIO_BASE);
    if (map == MAP_FAILED) {
        fprintf(stderr, "mmap PIO: %s\n", strerror(errno)); close(fd); return 1;
    }
    volatile uint32_t *regs = map;
    int error = repair ? fix_input(regs) : 0;
    uint32_t cfgs[4];
    snapshot(regs, cfgs);
    munmap(map, (size_t)page);
    close(fd);
    for (unsigned i = 0; i < sizeof(pins)/sizeof(pins[0]); ++i) show(pins[i], cfgs[i]);
    puts("Expected for ADC: FUNC=0 DIR=0 PU=0 PD=0. MSKR selector restored.");
    if (error) fprintf(stderr, "Input repair failed: %s\n", error == 1 ? "pin is in peripheral mode; no changes made" : "CFGR readback mismatch");
    else if (repair) puts("PC15/PC16 are INPUT. This runtime change is lost at reboot; install the kernel/DT fix for persistence.");
    return error ? 1 : 0;
}
