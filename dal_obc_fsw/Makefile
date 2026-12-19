HOSTCC ?= cc
SDK_ROOT ?= /home/buildmachine/oecore-obcv110
DEPLOY_DIR ?= ../deploy/dal_obc_fsw
COMMON_FLAGS = -std=c11 -D_GNU_SOURCE -Wall -Wextra -O2 -Iinclude \
               -Iinclude/services/obc_hk \
               -Ilib/bee_dal_proto/include -Ilib/bee_dal_files/include \
               -Ilib/libutils/include -pthread
SOURCES = src/main.c src/services/system_experiment.c src/services/self_test.c src/services/flow_wire.c src/services/dose_wire.c src/services/ir_camera.c src/services/obc_reboot.c src/services/hk_service.c src/services/bee_dal_tmtc_service.c \
          src/services/rba_commission.c src/services/exp_csp_can.c src/services/exp_csp_uart.c src/services/exp_csp_service.c \
          src/services/exp_data_service.c \
          src/services/obc_hk_collector.c \
          src/services/obc_hk/hk_temp_src.c src/services/obc_hk/hk_bme_src.c \
          src/services/obc_hk/hk_csv.c src/services/obc_hk/hk_fs.c \
          src/services/obc_hk/pac1934.c \
          src/services/flight_console_service.c \
          src/services/port_config.c \
          src/services/gui_state.c \
          src/services/sensor_stat.c src/services/sensor_cfg.c src/services/tm_payload.c \
          src/services/uvc_capture.c \
          src/services/power_en.c \
          src/services/power_stat.c \
          src/services/gui_hw.c \
          src/services/exp_uart_service.c \
          src/services/obc_hk_wire.c src/services/obc_snapshot.c \
          lib/bee_dal_proto/src/bee_dal_proto.c \
          lib/bee_dal_proto/src/bee_dal_crc16.c \
          lib/bee_dal_proto/src/bee_dal_crc32.c \
          lib/bee_dal_files/src/bee_dal_files.c \
          lib/libutils/src/error.c
HEADERS = $(wildcard include/*.h include/services/*.h include/services/obc_hk/*.h \
          lib/bee_dal_proto/include/*.h lib/bee_dal_files/include/*.h \
          lib/libutils/include/utils/*.h)

.PHONY: fsw-sim-test all check target deploy clean sdk-build
all: build-host/dal_obc_fsw build-host/dal_flight_console

build-host/dal_flight_console: src/flight_console_client.c $(HEADERS) Makefile
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ src/flight_console_client.c

build-host/dal_obc_fsw: $(SOURCES) $(HEADERS) Makefile
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ $(SOURCES) -lm -lsqlite3

build-host/test_obc_hk_wire: tests/test_obc_hk_wire.c src/services/obc_hk_wire.c \
                             lib/bee_dal_proto/src/bee_dal_proto.c \
                             lib/bee_dal_proto/src/bee_dal_crc16.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_obc_hk_wire.c \
	    src/services/obc_hk_wire.c lib/bee_dal_proto/src/bee_dal_proto.c \
	    lib/bee_dal_proto/src/bee_dal_crc16.c -lm

build-host/test_obc_snapshot: tests/test_obc_snapshot.c src/services/obc_snapshot.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_obc_snapshot.c \
	    src/services/obc_snapshot.c -lm

build-host/test_hk_csv_files: tests/test_hk_csv_files.c \
                             lib/bee_dal_files/src/bee_dal_files.c \
                             lib/bee_dal_proto/src/bee_dal_crc32.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_hk_csv_files.c \
	    lib/bee_dal_files/src/bee_dal_files.c \
	    lib/bee_dal_proto/src/bee_dal_crc32.c -lm

build-host/test_exp_uart_probe: tests/exp_uart_probe.c src/services/exp_uart_service.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/exp_uart_probe.c src/services/exp_uart_service.c

build-host/test_port_config: tests/test_port_config.c src/services/port_config.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_port_config.c src/services/port_config.c

build-host/test_sensor_cfg: tests/test_sensor_cfg.c src/services/sensor_cfg.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_sensor_cfg.c src/services/sensor_cfg.c

build-host/test_power_stat_v12: tests/test_power_stat_v12.c src/services/power_stat.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_power_stat_v12.c src/services/power_stat.c lib/bee_dal_proto/src/bee_dal_proto.c lib/bee_dal_proto/src/bee_dal_crc16.c -lm

build-host/test_mipi_job: tests/test_mipi_job.c src/services/mipi_job.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_mipi_job.c src/services/mipi_job.c

build-host/test_obc_reboot: tests/test_obc_reboot.c src/services/obc_reboot.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_obc_reboot.c

build-host/test_mipi_probe: tests/test_mipi_probe.c src/services/gui_hw.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_mipi_probe.c src/services/gui_hw.c -Wl,--wrap=open,--wrap=ioctl

build-host/test_self_test_values: tests/test_self_test_values.c src/services/self_test.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -ffunction-sections -fdata-sections -Wl,--gc-sections -o $@ tests/test_self_test_values.c

build-host/test_rba_commission: tests/test_rba_commission.c src/services/rba_commission.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ tests/test_rba_commission.c

build-host/test_exp_csp_cache: tests/test_exp_csp_cache.c src/services/exp_csp_service.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -ffunction-sections -fdata-sections -Wl,--gc-sections -o $@ tests/test_exp_csp_cache.c

build-host/test_exp_object_name: tests/test_exp_object_name.c src/services/exp_data_service.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -ffunction-sections -fdata-sections -Wl,--gc-sections -o $@ tests/test_exp_object_name.c -lsqlite3

build-host/test_storage: tests/test_storage.c src/services/obc_hk/hk_csv.c $(HEADERS)
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -DDAL_STORE_BASE='"data"' -o $@ \
	    tests/test_storage.c src/services/obc_hk/hk_csv.c -Wl,--wrap=statvfs,--wrap=stat

check: build-host/test_rba_commission build-host/test_exp_csp_cache build-host/test_storage build-host/test_exp_object_name build-host/test_self_test_values build-host/test_mipi_probe build-host/test_mipi_job build-host/test_obc_reboot build-host/test_power_stat_v12 build-host/test_sensor_cfg build-host/dal_obc_fsw build-host/dal_flight_console build-host/test_obc_hk_wire build-host/test_tm_payload \
       build-host/test_obc_snapshot build-host/test_hk_csv_files build-host/test_exp_uart_probe build-host/test_port_config
	./build-host/dal_obc_fsw --help >/dev/null
	./build-host/dal_flight_console --help >/dev/null
	./build-host/test_storage
	./build-host/test_rba_commission
	./build-host/test_exp_csp_cache
	./build-host/test_exp_object_name
	./build-host/test_self_test_values
	./build-host/test_obc_reboot
	./build-host/test_mipi_job
	./build-host/test_mipi_probe
	./build-host/test_obc_hk_wire
	./build-host/test_obc_snapshot
	./build-host/test_hk_csv_files
	./build-host/test_port_config
	./build-host/test_sensor_cfg
	./build-host/test_tm_payload
	./build-host/test_power_stat_v12
	python3 tests/test_exp_uart.py
	python3 tests/test_flight_console.py
	python3 tests/test_exp_csp.py
	python3 tests/test_exp_csp_failover.py
	python3 tests/test_exp_uart_fallback.py
	python3 tests/test_exp_clock_recovery.py
	python3 tests/test_exp_data.py
	python3 tests/test_obc_collector.py
	python3 tests/test_rs422_socket.py
	python3 tests/test_quiet_housekeeping.py

# Run the automated RS-422 and console tests separately from `check`.
fsw-sim-test: build-host/dal_obc_fsw build-host/dal_flight_console
	python3 -W ignore tests/fsw_auto/run_all.py $(FSW_TEST_ARGS)

sdk-build:
	install -d build-target
	$(CC) $(CFLAGS) $(COMMON_FLAGS) -o build-target/dal_obc_fsw $(SOURCES) $(LDFLAGS) -lm -lsqlite3
	$(CC) $(CFLAGS) $(COMMON_FLAGS) -o build-target/dal_flight_console src/flight_console_client.c $(LDFLAGS)

target:
	SDK_ROOT="$(SDK_ROOT)" ./build-sdk.sh

deploy: target
	install -d "$(DEPLOY_DIR)"
	install -m 0755 build-target/dal_obc_fsw "$(DEPLOY_DIR)/dal_obc_fsw"
	install -m 0755 build-target/dal_flight_console "$(DEPLOY_DIR)/dal_flight_console"
	install -m 0644 files/dal_obc_fsw.service "$(DEPLOY_DIR)/dal_obc_fsw.service"
	install -m 0644 files/dal-obc-fsw.env "$(DEPLOY_DIR)/dal-obc-fsw.env"
	install -m 0644 docs/LEV_ICD.md "$(DEPLOY_DIR)/../LEV_ICD.md"
	install -d "$(DEPLOY_DIR)/lev"
	install -m 0644 lev/*.py lev/LICENSE files/obc-web-simulation.conf files/dal-lev.service files/calibration.json "$(DEPLOY_DIR)/lev/"
	install -m 0755 lev/start.sh "$(DEPLOY_DIR)/lev/"


clean:
	rm -rf build-host build-target

build-host/test_tm_payload: tests/test_tm_payload.c src/services/tm_payload.c
	install -d build-host
	$(HOSTCC) $(COMMON_FLAGS) -o $@ $^ lib/bee_dal_proto/src/bee_dal_proto.c lib/bee_dal_proto/src/bee_dal_crc16.c -lm
