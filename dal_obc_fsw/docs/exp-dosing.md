# EXP Delivery: Primer → Dose → Delivery

Use **EXP → Delivery**. Hardware selectors map logical V1/V2, P1 (water), P2 (air),
P4 (air) and F1 to the physical EXP outputs. Select different valve outputs and different
pump outputs. Configure the U11 driver type first if used. Set frequency and amplitude in the Pump U11/U15 panels, not in Delivery.
P4 defaults to U15 ch4 and runs with P1 during B1 and B2.

## Editable process parameters

| Parameter | Default | Use |
|---|---:|---|
| Vprime | 100 µL | Extra water volume after F1 detects liquid in B1 |
| Vdrop | 23 µL | Water volume for B2; used directly, without any additional volume |
| Delivery time | 1000 ms | P2 ON duration in B3 |
| Timeout | 3000 ms | Common per-step deadline, reset separately when B1, B2 or B3 is requested |
| Inter-step delay | 10 ms | Minimum wait between automatic steps after valve closure |

All values are editable. Delivery time must be shorter than Timeout; allow
margin for the valve and pump acknowledgements. There is no Time/Volume stop
mode, Vgen1, fixed Vdrop offset, configurable settle delay or separate pump timer.
Valve pulses use the existing 30 ms service operation.

## Run individual steps or the full sequence

1. Edit settings and **Apply configuration**. Only Apply sends the draft; DALTUI
   reads back the actual EXP configuration. Applying resets the order to B1.
2. **Start B1 – primer**: open V1 and V2, start P1 and P4. While F1 reports air, wait for
   water without counting volume. As soon as a valid sample reports liquid,
   begin measuring Vprime. If water is already present, a preceding air event
   is not required. If air returns, pause integration and resume from the next liquid sample. Stop both pumps at Vprime. Close both valves and wait for the
   user's B2 request.
3. **Start B2 – dose**: open V1 and V2, start P1 and P4 and integrate F1 volume from
   confirmed pump enable. At Vdrop, stop both pumps, close V1, then close V2. Wait for B3.
4. **Start B3 – delivery**: issue and acknowledge both valve CLOSE commands before enabling P2.
   Run P2 for Delivery time, stop P2, then issue both close commands again. B3 does not
   require initialized or valid flow data.

**Run all steps** starts B1 → B2 → B3 on EXP. The sequence keeps its resource reservations and reports STEP_DELAY between successful steps. STOP or a fault cancels further steps. EXP checks the order even for
console commands. Each button and the status panel show `WAITING`, `RUNNING`,
`DONE`, `ERROR` or `STOPPED`; before the first read the state is `UNKNOWN`.
The status identifies the current B1/B2/B3 step and phase, including waiting for
water, measuring Vprime, measuring Vdrop, valve closure and the delivery timer.

**STOP experiment** cancels the active operation, stops the active pump and closes
both valves. STOP/failure resets the next step to B1. After a normal B3 completion,
B1 is available for a new sequence. Wait for `busy=0` before another step. `QUEUED`
means the request was stored, not that it finished.

## Timeout and failures

Timeout is measured from each step's accepted request and includes preparation,
flow ownership/readiness, valve operations, waiting for water and pumping. The
same configured value applies independently to B1, B2 and B3. On expiration EXP
reports `TIMEOUT`, requests pump OFF and valve closure, then reports `ERROR`.
A normal shutdown that crosses the deadline also fails the step. Cleanup can
finish after the deadline; each unacknowledged shutdown action is bounded by the
same Timeout value. A failed pump-stop action does not skip the attempts to close
V1 and V2. Delivery no longer forces the shared SLN_HD supply off on an operation
or shutdown error. It reports FAULT/ERROR, resets the next step to B1, and releases
its resources while preserving an already-on shared supply. The same keep-on
policy applies to later releases by device jobs that were still finishing.
Explicit operator OFF/force-OFF and system emergency shutdown still work. The
keep-on release never raises a rail that an operator or emergency path cut off.
Normal successful cleanup and normal STOP without an error retain their existing
power-ownership behavior. A failed pump-stop acknowledgement is not confirmation
that a fitted pump is physically stopped.

Invalid or old flow samples, sensor generation changes and failed actuator
commands also stop a water step. Negative flow does not add volume; duplicate
samples are not counted twice. Flow sampling and hydraulic inertia can cause
volume overshoot. `NO_AIR_DETECTED` is the sensor's liquid indication, not a
chemical identification of water.

## Console / RS-422

The OBC console uses `exp_cfg delivery` (02/01) and `exp_ctl delivery` (02/02). The former `dosing` spelling is also accepted. The following commands are for the EXP firmware CLI, which retains its `dose_*` aliases.
The fixed ICD v1.2 frame lengths are unchanged. The Delivery record now
encodes P4 at byte 31 as output ID + 1. Zero omits P4 for legacy clients.
Zero for both Hz and Vpp uses the manual pump-panel settings.

```text
delivery_config <V1:1-4> <V2:1-4> <P1:0-4> <P2:0-4> <F1:1-2> <Hz> <Vpp> <Vprime_uL> <Vdrop_uL> <delivery_ms> <timeout_ms> [delay_ms [P4:0-4]]
delivery_start <1|2|3|all>
delivery_status
delivery_stop
```

For an automatic run from the OBC console:

```sh
dal_flight_console exp_cfg delivery set 1 2 0 1 1 0 0 100 23 1000 3000 10 4
dal_flight_console exp_ctl delivery start all
dal_flight_console exp_cfg delivery status
```

Pump output IDs: 0=U11, 1–4=U15 channels. F1 selector 1/2 maps to Flow Service
channel 0/1. Example on OBC:

```sh
dal_flight_console exp_cfg delivery set 1 2 0 1 1 0 0 100 23 1000 3000 10 4
dal_flight_console exp_ctl delivery start 1
dal_flight_console exp_cfg delivery status
# Wait for B1=DONE and busy=0 before explicitly starting B2:
dal_flight_console exp_ctl delivery start 2
# Wait for B2=DONE and busy=0 before explicitly starting B3:
dal_flight_console exp_ctl delivery start 3
dal_flight_console exp_cfg delivery status
# Cancel the active step, or reset the waiting sequence:
dal_flight_console exp_ctl delivery stop
```

Status reports applied `prime`, `drop`, `delivery_ms`, `timeout_ms`, `delay_ms`, active `step`,
`measuring`, elapsed time, integrated volume, flow, and the individual step states.
A configuration is applied only when EXP reports `configured=1`. The command
limit remains 95 ASCII bytes; oversized commands are rejected, not truncated.

## Execution and verification

The EXP Dose task advances a nonblocking core every 20 ms. Existing pump/valve
owners execute commands and publish results. Each step leases both pump drivers
and the valve service; B1/B2 also lease the selected flow sensor. Leases are
released before busy clears. Configuration is RAM-only; reset does not resume a
run. A valve acknowledgement confirms an electrical pulse, not measured physical
position. Mechanically latched valves cannot be assumed closed after power loss.

Host coverage includes water already present, waiting for water, direct Vprime
and Vdrop thresholds, B1/B2 closing both valves, automatic sequencing and cancellation between steps, B3 closing both valves
before P2, delivery timing without flow, per-step deadlines, STOP, invalid samples,
resource refusal, power loss and clock wrap. Physical volumes, polarity and
hydraulic behavior still require bench verification.
