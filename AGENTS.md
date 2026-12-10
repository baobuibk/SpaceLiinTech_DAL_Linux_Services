# Repository Guidelines

## Project Structure

- `dal_obc_fsw/` contains the OBC flight software and local console client. Its `src/services/` implements telemetry, power, UART, and housekeeping. `dal/` reads housekeeping snapshots without polling hardware. Sensor services live in `hk_service/`, `temp_service/`, and `bme_service/`.
- C components typically use `src/`, `include/`, and `tests/`. Some hardware tools and camera scripts keep source or configuration in `files/`. Rust front ends include `daltui/`, `exp_tui/`, and `exp_test_gui/`, with source under each crate's `src/`.
- `storage/` holds mount units, udev rules, and boot-media scripts. `deploy/` holds staging and installation assets, and `releases/` holds packaged archives and checksums. Start with the affected component's README and follow any nested `AGENTS.md`.

## Build and Development

- `make -C dal` builds the native CLI in `dal/build-host/`.
- `make -C dal_obc_fsw` builds the native flight software and console client. Use `make -C dal_obc_fsw target SDK_ROOT=/path/to/sdk` for an ARM build.
- `make -C exp_tui sim` runs the experiment terminal UI with its built-in simulator, no board required.
- `cargo run --manifest-path daltui/Cargo.toml -- --sim` runs the OBC, EXP, and PDU UI without connecting to hardware. It also supports `--console` and `--rs422`. With no mode flag, it uses the console if its socket exists and otherwise falls back to simulation. See `daltui/CLAUDE.md` for architecture and headless rendering.
- `make deploy-dal` stages just the DAL CLI. Root `make deploy` stages the broader OBC bundle under `deploy/` without installing it on the board.

## Rebuild and Package After Changes

After every repository change, build DALTUI in release mode for Ubuntu 24.04 x86_64, Raspberry Pi OS 64-bit (ARM64, `aarch64-unknown-linux-gnu`), Linux ARMv7 (OBC), and Windows x86_64. Use the repository build scripts and the matching SDK or toolchain for each target. Publish exactly three standalone DALTUI client archives directly in `releases/`: `daltui-ubuntu-24.04-x64.tar.gz`, `daltui-pi-arm64.tar.gz`, and `daltui-windows-x64.zip`. Omit SHA-256 files for these client packages. Stage the ARMv7 binary in `deploy/daltui/`.

When a prompt changes EXP firmware or its OBC/DALTUI contract, also build and sign both EXP application slots with the firmware repository's signed-firmware target. Verify the new signed HEX files and include them in a matching synchronized release. Do not pass off old or unsigned HEX files as a new signed release. If the signed build is blocked, still refresh the OBC deploy bundle and DALTUI binaries, clearly identify the missing EXP artifact, and leave the historical EXP images untouched. End the delivery report with the update order for EXP, OBC, and DALTUI.

Refresh the deployment bundle in `deploy/` and regenerate the affected archives in `releases/` from the newly staged artifacts. Keep the SHA-256 files for the OBC installer and synchronized firmware bundle. Verify the staged binaries and archive contents before reporting completion. If a target or packaging step is blocked, report which artifact is still stale and why. Staging and packaging do not install anything on a board.

## Style and Testing

Use four-space indentation in C, Python, and Rust, and tabs for Makefile recipes. Follow nearby naming and brace conventions. Prefer snake_case for C functions and Python helpers. Use `cargo fmt --check` in Rust crates.

Run the affected component's checks before opening a PR. For flight software, run `make -C dal_obc_fsw check` and add `make -C dal_obc_fsw fsw-sim-test` for protocol or console changes. Other examples include `make -C hk_service check` for C, `make -C usb_cam check` for Python, and `make -C exp_tui check` or `cargo test --manifest-path daltui/Cargo.toml` for Rust. Name C and Python regression tests `tests/test_*.c` or `tests/test_*.py`. Report hardware checks separately from host tests.

## Commits and Pull Requests

Recent commits use short, verb-led subjects such as `add tutorial`. Name the affected component when useful. In PRs, explain the behavior change, list the checks run, and note any board, SDK, or deployment dependencies. Link related issues when available and include screenshots for visible UI changes.
