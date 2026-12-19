/* Table snapshots are private to the CSP worker in ICD v1.2. */
#include "../src/services/exp_csp_service.c"
#include <assert.h>

int exp_data_last_saved_json(char *output, size_t size)
{
    return snprintf(output, size, "null") == 4 ? 0 : -1;
}

static void check_snapshot(unsigned table, bool fresh, const char *field)
{
    char json[4096];
    assert(exp_csp_snapshot_json(table, json, sizeof(json)) == 0);
    assert(strstr(json, fresh ? "\"fresh\":true" : "\"fresh\":false"));
    assert(strstr(json, field));
}

int main(void)
{
    HkExpInventory inventory = {
        .schema = 6, .boot_id = 9, .object_id = 17, .type_count = {0, 0, 2}
    };
    HkExpThermal thermal = {
        .schema = 6, .seq = 53, .tick_ms = 124200, .state = {5, 0, 8, 0},
        .applied_pct = {18, 0, 0, 0}, .main_mC = {24500, 25000, 0, 26000}
    };
    HkExpIcdStatus status = {
        .schema = 6, .seq = 52, .boot_id = 9, .tick_ms = 124100,
        .valid_mask = 31, .build_id = "20261101abc"
    };
    HkExpIdentity board = {
        .schema = 6, .boot_id = 9, .board = "DAL_EXP",
        .firmware = "1.0.0", .hardware = "1.1"
    };
    uint8_t fw[3], hw[3];
    char build[21];
    HkExpInventory copy;
    check_snapshot(6, false, "\"data\":null");
    assert(exp_csp_inventory(&copy) != 0);
    publish_inventory(&inventory);
    check_snapshot(6, true, "\"type_count\":[0,0,2]");
    assert(exp_csp_inventory(&copy) == 0 && copy.object_id == 17 && copy.boot_id == 9);
    publish_inventory(NULL);
    check_snapshot(6, false, "\"object_id\":17");
    assert(exp_csp_inventory(&copy) != 0);

    publish_thermal(&thermal);
    check_snapshot(3, true, "\"state\":[5,0,8,0]");
    check_snapshot(3, true, "\"main_mC\":[24500,25000,0,26000]");
    publish_thermal(NULL);
    check_snapshot(3, false, "\"applied_pct\":[18,0,0,0]");

    /* Re-reading an unchanged sequence must not reset the sample's age. */
    thermal_received.tv_sec -= 4;
    publish_thermal(&thermal);
    check_snapshot(3, false, "\"seq\":53");
    thermal.seq++;
    publish_thermal(&thermal);
    check_snapshot(3, true, "\"seq\":54");

    /* Table 0 only identifies the current EXP when table 12 confirms the boot. */
    assert(publish_identity(&board));
    check_snapshot(0, false, "\"boot_id\":9");
    publish_icd(&status);
    check_snapshot(12, true, "\"boot_id\":9");
    check_snapshot(0, true, "\"firmware\":\"1.0.0\"");
    assert(exp_csp_identity(fw, hw, build, sizeof(build)) == 0);
    assert(!strcmp(build, status.build_id));
    assert(!exp_csp_link_identity(fw, hw, build, sizeof(build)));
    /* Four missed worker polls, even over 10 s, must not drop SYS_INFO.
     * Repeated callers cannot add misses or authorize stale RBA data. */
    display_link.watch.last_good_ms -= EXP_LINK_TIMEOUT_MS;
    for (unsigned i=0; i<4; i++) publish_icd(NULL);
    for (unsigned i=0; i<20; i++)
        assert(!exp_csp_link_identity(fw, hw, build, sizeof(build)));
    assert(exp_csp_identity(fw, hw, build, sizeof(build)) != 0);
    publish_icd(NULL);
    assert(exp_csp_link_identity(fw, hw, build, sizeof(build)) != 0);
    ++status.seq;
    publish_icd(&status);
    assert(!exp_csp_link_identity(fw, hw, build, sizeof(build)));
    for (unsigned i=0; i<5; i++) publish_icd(&status);
    assert(!exp_csp_link_identity(fw, hw, build, sizeof(build)));
    assert(display_link.watch.misses==5);
    display_link.watch.last_good_ms -= EXP_LINK_TIMEOUT_MS;
    assert(exp_csp_link_identity(fw, hw, build, sizeof(build)) != 0);
    ++status.seq;
    publish_icd(&status);
    assert(!display_link.watch.misses && !exp_csp_link_identity(fw, hw, build, sizeof(build)));
    ExpLinkWatch w = {.last_good_ms=1000, .misses=5};
    assert(!exp_link_lost(&w,10999) && exp_link_lost(&w,11000));
    exp_link_observe(&w,true,11000);
    assert(!exp_link_lost(&w,50000));
    status.boot_id++;
    publish_icd(&status);
    check_snapshot(0, false, "\"boot_id\":9");
    assert(!publish_identity(&board));
    assert(exp_csp_identity(fw, hw, build, sizeof(build)) != 0);
    board.boot_id = status.boot_id;
    assert(publish_identity(&board));
    check_snapshot(0, true, "\"boot_id\":10");
    /* Do not answer post-FIRE reads with the old IDLE, a stale CAN frame
     * or a copy acquired over the general CSP failover transports. */
    uint8_t rba[16];
    uint64_t fire = monotonic_ms() - 1500;
    status.rba_stat[3] = 0xe0;
    status.group_tick_ms[2] = status.tick_ms;
    ++status.seq;
    publish_icd(&status);
    assert(exp_csp_manual_burn_status(monotonic_ms(), rba) != 0);
    assert(exp_csp_manual_burn_status(fire, rba) == 0 && rba[3] == 0xe0);
    icd_can_received_ms -= 3000;
    publish_icd(&status);
    assert(exp_csp_manual_burn_status(fire - 4000, rba) != 0);
    on_rs485 = true;
    ++status.seq;
    publish_icd(&status);
    assert(exp_csp_manual_burn_status(fire, rba) != 0);
    HkExpIcdStatus cycle;
    uint64_t received;
    assert(exp_csp_commission_status(&cycle, &received, NULL) != 0);
    on_rs485 = false;
    on_uart = true;
    ++status.seq;
    publish_icd(&status);
    assert(exp_csp_commission_status(&cycle, &received, NULL) != 0);
    on_uart = false;
    status.layout_ver = 3;
    status.rba_cycle[0] = 77;
    ++status.seq;
    publish_icd(&status);
    assert(exp_csp_commission_status(&cycle, &received, NULL) == 0 && cycle.rba_cycle[0] == 77);
    check_snapshot(12, true, "\"rba_cycle\":[77,");
    icd_received.tv_sec -= 4;
    publish_icd(&status);
    assert(exp_csp_commission_status(&cycle, &received, NULL) != 0);
    publish_icd(NULL);
    check_snapshot(12, false, "\"build_id\":\"20261101abc\"");
    assert(exp_csp_identity(fw, hw, build, sizeof(build)) != 0);
    return 0;
}
