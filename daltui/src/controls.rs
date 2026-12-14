//! Control tables for the three subsystems. The UI renders these generically;
//! `Sim` (and later a real backend) interprets the `id`.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sub {
    Obc,
    Exp,
    Pdu,
}

impl Sub {
    pub const ALL: [Sub; 3] = [Sub::Obc, Sub::Exp, Sub::Pdu];

    pub fn idx(self) -> usize {
        self as usize
    }
    pub fn name(self) -> &'static str {
        match self {
            Sub::Obc => "OBC",
            Sub::Exp => "EXP",
            Sub::Pdu => "PDU",
        }
    }
    // Page IDs also index saved control focus. Keep them stable when reordering tabs.
    pub fn pages(self) -> &'static [(usize, &'static str)] {
        match self {
            Sub::Obc => &[(0, "Overview"), (1, "Camera"), (2, "Data transfer"), (3, "LEV")],
            Sub::Exp => &[
                (0, "Overview"),
                (1, "Pump U11"),
                (2, "Pump U15"),
                (11, "Flow sensors"),
                (3, "Motor"),
                (10, "Delivery_cfg"),
                (13, "Collection_cfg"),
                (4, "IR LEDs"),
                (8, "IR Camera"),
                (12, "IR Temp"),
                (5, "Burn wire"),
                (7, "Heater"),
                (9, "Sensor"),
            ],
            Sub::Pdu => &[(0, "Overview")],
        }
    }

    pub fn adjacent_page(self, page: usize, direction: isize) -> usize {
        let pages = self.pages();
        let current = pages.iter().position(|&(id, _)| id == page).unwrap_or(0);
        pages[(current as isize + direction).rem_euclid(pages.len() as isize) as usize].0
    }

    pub fn controls(self, page: usize) -> &'static [Control] {
        match (self, page) {
            (Sub::Obc, 0) => OBC_MAIN,
            (Sub::Obc, 1) => OBC_CAM,
            (Sub::Obc, 3) => OBC_LEV,
            (Sub::Obc, _) => OBC_DATA,
            (Sub::Exp, 0) => EXP_MAIN,
            (Sub::Exp, 1) => EXP_U11,
            (Sub::Exp, 2) => EXP_U15,
            (Sub::Exp, 3) => EXP_MOTOR,
            (Sub::Exp, 4) => EXP_IR,
            (Sub::Exp, 5) => EXP_BURN,
            (Sub::Exp, 7) => EXP_HEATER,
            (Sub::Exp, 8) => EXP_CAMERA,
            (Sub::Exp, 10) => crate::dose::CONTROLS,
            (Sub::Exp, 11) => crate::flow::CONTROLS,
            (Sub::Exp, 12) => EXP_IR_TEMP,
            (Sub::Exp, 13) => crate::collect::CONTROLS,
            (Sub::Exp, _) => EXP_SENSORS,
            (Sub::Pdu, _) => PDU,
        }
    }
}

pub enum Kind {
    Unsigned,
    Toggle,
    Step {
        min: i32,
        max: i32,
        _step: i32,
        unit: &'static str,
    },
    Choice(&'static [&'static str]),
    Action,
    /// Needs a second confirmation before it runs.
    Danger,
}

pub struct Control {
    pub group: &'static str,
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub hint: &'static str,
}

const fn c(
    group: &'static str,
    id: &'static str,
    label: &'static str,
    kind: Kind,
    hint: &'static str,
) -> Control {
    Control {
        group,
        id,
        label,
        kind,
        hint,
    }
}

const fn step(min: i32, max: i32, step: i32, unit: &'static str) -> Kind {
    Kind::Step {
        min,
        max,
        _step: step,
        unit,
    }
}

pub static OBC_MAIN: &[Control] = &[
    c(
        "eFuses",
        "obc.ai_efuse",
        "5V_AI eFuse",
        Kind::Toggle,
        "Switched 5 V AI output on PC104 H2.",
    ),
    c(
        "eFuses",
        "obc.fpga_efuse",
        "5V_FPGA eFuse",
        Kind::Toggle,
        "Artix-7 supply. Switching off drops the FPGA configuration.",
    ),
    c(
        "Housekeeping",
        "obc.rtc_set",
        "Set Time",
        Kind::Action,
        "Enter to edit UTC time (YYYY-MM-DD HH:MM:SS), then Enter to set RTC.",
    ),
    c(
        "Housekeeping",
        "obc.hk_refresh",
        "Refresh HK snapshot",
        Kind::Action,
        "Forces hk_service to rewrite obc_data.json.",
    ),
    c(
        "Housekeeping",
        "obc.reboot",
        "Reboot OBC",
        Kind::Danger,
        "Reboots Linux. RS422 telemetry drops until the daemon is back.",
    ),
];

pub fn mipi_controls_start() -> usize {
    OBC_CAM.partition_point(|control| control.group != "MIPI cameras")
}

pub const USB_RESOLUTIONS: &[&str] = &[
    "1600x1200", "3264x2448", "2592x1944", "1920x1080", "1280x720", "800x600", "640x480",
];
pub const USB_DEFAULT_RESOLUTION: usize = 3; // 1920x1080
pub const USB_FPS: &[&str] = &["15", "30", "60"];
pub const USB_DEFAULT_FPS_INDEX: usize = 2; // HD USB Camera at 1920x1080

pub static OBC_CAM: &[Control] = &[
    c("Power", "obc.usb0", "USB cam 1 power", Kind::Toggle, "Port power switch (U10/U20/U40) plus U32 route."),
    c("Power", "obc.usb1", "USB cam 2 power", Kind::Toggle, ""),
    c("Power", "obc.usb2", "USB cam 3 power", Kind::Toggle, ""),
    c("Power", "obc.usb3", "USB cam 4 power", Kind::Toggle, ""),
    c("Settings", "obc.usb_sel", "Capture camera", Kind::Choice(&["Cam 1", "Cam 2", "Cam 3", "Cam 4"]), "Camera used by Capture JPEG."),
    c("Settings", "obc.led_pwm", "Capture LED PWM", step(0, 100, 10, "%"), "Saved in the selected camera's UVC profile. Capture applies this duty, then turns the LED off."),
    c("Settings", "obc.usb_resolution", "Resolution", Kind::Choice(USB_RESOLUTIONS), "Select an MJPG resolution for this camera. Enter applies it and saves it for future captures."),
    c("Settings", "obc.usb_fps", "Frame rate (fps)", Kind::Choice(USB_FPS), "Select a rate supported at the current resolution. Enter applies it to the selected USB camera."),
    c("Settings", "obc.usb_exposure", "Exposure", step(1, 5000, 1, "×100 µs"), "Manual exposure time. 157 equals 15.7 ms."),
    c("Settings", "obc.usb_focus", "Focus", step(1, 1023, 1, ""), "Manual lens position in camera units."),
    c("Settings", "obc.usb_params_set", "Apply settings", Kind::Action, "Apply manual exposure and focus to the selected camera and read both values back."),
    c("Settings", "obc.capture", "Capture JPEG", Kind::Action, "Powers the selected USB port and saves the JPEG in an encrypted .7z archive under /home/bee/data. The HD USB Camera defaults to 1920x1080 at 60 fps."),
    c("Settings", "obc.auto_interval", "Auto Capture Interval (s)", Kind::Unsigned, "Set the selected camera's interval in whole seconds. Changing the interval does not enable capture."),
    c("Settings", "obc.auto_capture", "Auto Capture", Kind::Toggle, "Enter to read an unknown state or toggle the OBC schedule. The first photo is due after one interval."),
    c("Settings", "obc.video_seconds", "Video duration (s)", step(1, 60, 1, "s"), "Duration on the OBC. Recording stops automatically."),
    c("Settings", "obc.video_record", "Record video", Kind::Action, "Record MJPEG video and save the AVI inside an encrypted 7z archive."),
    c("Settings", "obc.video_stop", "Stop recording", Kind::Action, "Finish the active recording on the selected USB camera and save the encrypted video archive."),
    c("MIPI cameras", "obc.mipi_sel", "MIPI camera", Kind::Choice(&["Camera 1", "Camera 2"]), "Selects the camera board (sel_mipicam_on2_off1 low = 1, high = 2)."),
    c("MIPI cameras", "obc.mipi_sensor", "Sensor", Kind::Choice(&["Sensor 0", "Sensor 1", "Sensor 2", "Sensor 3"]), "AR2020 sensor slot on the selected camera. Remembered per camera."),
    c("MIPI cameras", "obc.mipi_power", "Power (selected)", Kind::Toggle, "pow_mipicam_N and en_i2c_mipicam_N of the selected camera."),
    c("MIPI cameras", "obc.mipi_capture", "Capture PNG", Kind::Action, "Applies the route, captures 5120x3840 BG10 RAW, then saves a full-resolution PNG. Both files are retained."),
];

pub static EXP_MAIN: &[Control] = &[
    c(
        "Switched rails",
        "exp.power_all_on",
        "All rails ON",
        Kind::Action,
        "power_all_on",
    ),
    c(
        "Switched rails",
        "exp.power_all_off",
        "All rails OFF",
        Kind::Action,
        "Owned rails require CANCEL / FORCE OFF confirmation.",
    ),
    c(
        "Switched rails",
        "exp.sln",
        "SLN / HD",
        Kind::Toggle,
        "power_sln_hd_on / _off. Supplies the pump drivers.",
    ),
    c(
        "Switched rails",
        "exp.motor",
        "MOTOR",
        Kind::Toggle,
        "power_motor_on / _off. 12 V motor supply.",
    ),
    c(
        "Switched rails",
        "exp.exp12v",
        "EXP 12 V",
        Kind::Toggle,
        "Shared by heaters and IR LEDs.",
    ),
    c(
        "Heaters",
        "exp.heater0",
        "Heater 0 duty",
        step(0, 100, 5, "%"),
        "heater_set. Needs EXP 12 V. Firmware keeps the thermal limit.",
    ),
    c(
        "Heaters",
        "exp.heater1",
        "Heater 1 duty",
        step(0, 100, 5, "%"),
        "",
    ),
    c(
        "Heaters",
        "exp.heater2",
        "Heater 2 duty",
        step(0, 100, 5, "%"),
        "",
    ),
    c(
        "Heaters",
        "exp.heater3",
        "Heater 3 duty",
        step(0, 100, 5, "%"),
        "",
    ),
    c(
        "Heaters",
        "exp.heater_stop",
        "Stop all heaters",
        Kind::Action,
        "heater_stop all",
    ),
    c(
        "IR / burn wire",
        "exp.ir0",
        "IR LED 0",
        Kind::Toggle,
        "Needs EXP 12 V and IR limits configured on the IR LEDs page.",
    ),
    c("IR / burn wire", "exp.ir1", "IR LED 1", Kind::Toggle, ""),
    c(
        "IR / burn wire",
        "exp.burn_request",
        "Burn request",
        Kind::Action,
        "Open the timed CANCEL/FIRE confirmation for the selected wire. Configure it on the Burn wire page first.",
    ),
    c(
        "Reset",
        "exp.reset",
        "Reset EXP",
        Kind::Danger,
        "Send a software reset to the EXP SAMV71. Read status after startup to verify recovery.",
    ),
];

pub static EXP_U11: &[Control] = &[
    c(
        "Rail",
        "exp.sln",
        "SLN / HD rail",
        Kind::Toggle,
        "Pump drivers are powered from this rail.",
    ),
    c(
        "01 Driver setup",
        "exp.u11_type",
        "Fitted driver",
        Kind::Choice(&["lowdriver", "highdriver"]),
        "Staged type. Press Set type to send it.",
    ),
    c(
        "01 Driver setup",
        "exp.u11_type_set",
        "Set type",
        Kind::Action,
        "pump_type_set. Change type with the SLN / HD rail OFF.",
    ),
    c(
        "01 Driver setup",
        "exp.u11_type_get",
        "Read type",
        Kind::Action,
        "pump_type_get",
    ),
    c(
        "01 Driver setup",
        "exp.u11_detect",
        "Detect",
        Kind::Action,
        "pump_detect. Needs SLN / HD rail ON.",
    ),
    c(
        "01 Driver setup",
        "exp.u11_init",
        "Initialize",
        Kind::Action,
        "pump_init. Needs a detected driver.",
    ),
    c(
        "02 Output settings",
        "exp.u11_freq",
        "Frequency",
        step(10, 1990, 10, "Hz"),
        "Staged value. Press Set frequency to send it.",
    ),
    c(
        "02 Output settings",
        "exp.u11_freq_set",
        "Set frequency",
        Kind::Action,
        "pump_set_freq",
    ),
    c(
        "02 Output settings",
        "exp.u11_volt",
        "Voltage",
        step(0, 150, 5, "Vpp"),
        "Staged value. Press Set voltage to send it.",
    ),
    c(
        "02 Output settings",
        "exp.u11_volt_set",
        "Set voltage",
        Kind::Action,
        "pump_set_volt",
    ),
    c(
        "03 Operation",
        "exp.u11_en",
        "Output enable",
        Kind::Toggle,
        "pump_enable / pump_disable. Set values do not indicate measured output.",
    ),
    c(
        "03 Operation",
        "exp.u11_state",
        "Read state",
        Kind::Action,
        "pump_state",
    ),
];

pub static EXP_U15: &[Control] = &[
    c(
        "Rail",
        "exp.sln",
        "SLN / HD rail",
        Kind::Toggle,
        "Pump drivers are powered from this rail.",
    ),
    c(
        "01 Driver setup",
        "exp.u15_detect",
        "Detect",
        Kind::Action,
        "pump4_detect. U15 / mp-Highdriver4, fixed driver type.",
    ),
    c(
        "01 Driver setup",
        "exp.u15_init",
        "Initialize",
        Kind::Action,
        "pump4_init. Needs a detected driver.",
    ),
    c(
        "02 Output settings",
        "exp.u15_ch",
        "Output channel",
        Kind::Choice(&["Ch 0", "Ch 1", "Ch 2", "Ch 3"]),
        "Channel that Voltage / Set voltage apply to.",
    ),
    c(
        "02 Output settings",
        "exp.u15_freq",
        "Frequency",
        step(50, 800, 10, "Hz"),
        "Shared by all channels. Staged until Set frequency.",
    ),
    c(
        "02 Output settings",
        "exp.u15_freq_set",
        "Set frequency",
        Kind::Action,
        "pump4_set_freq",
    ),
    c(
        "02 Output settings",
        "exp.u15_volt",
        "Voltage",
        step(0, 250, 5, "Vpp"),
        "Staged value for the selected channel.",
    ),
    c(
        "02 Output settings",
        "exp.u15_volt_set",
        "Set voltage",
        Kind::Action,
        "pump4_set_volt <ch> <volt>",
    ),
    c(
        "03 Operation",
        "exp.u15_en",
        "Output enable",
        Kind::Toggle,
        "pump4_enable / pump4_disable. Enable is shared by all channels.",
    ),
    c(
        "03 Operation",
        "exp.u15_state",
        "Read state",
        Kind::Action,
        "pump4_state",
    ),
];

pub const MOTOR_TRAVEL_STEPS: i32 = 680;
pub const MOTOR_TRAVEL_MM: f64 = 16.15;

pub fn motor_mm(steps: i32) -> String {
    let mm = f64::from(steps) * MOTOR_TRAVEL_MM / f64::from(MOTOR_TRAVEL_STEPS);
    format!("{mm:.5}").trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub fn motor_distance_steps(text: &str) -> Option<i32> {
    let mm = text.parse::<f64>().ok()?;
    if !(0.0..=MOTOR_TRAVEL_MM).contains(&mm) {
        return None;
    }
    let steps = (mm * f64::from(MOTOR_TRAVEL_STEPS) / MOTOR_TRAVEL_MM).round() as i32;
    (steps > 0).then_some(steps)
}

pub static EXP_MOTOR: &[Control] = &[
    c(
        "Driver setup",
        "exp.motor",
        "MOTOR rail",
        Kind::Toggle,
        "Shared MOTOR rail. Owned rails require FORCE OFF confirmation.",
    ),
    c(
        "Driver setup",
        "exp.drv_init",
        "Initialize driver",
        Kind::Action,
        "Initialize the DRV8910 after turning on the MOTOR rail.",
    ),
    c(
        "Driver setup",
        "exp.drv_status",
        "Driver status",
        Kind::Action,
        "drv8910_status",
    ),
    c(
        "Driver setup",
        "exp.drv_fault_clear",
        "Clear faults",
        Kind::Action,
        "Clear the shared DRV8910 fault latch when all motor outputs are off.",
    ),
    c(
        "Motor 1 mode",
        "exp.mmode",
        "Mode",
        Kind::Choice(&["MANUAL", "OPERATION"]),
        "Stage mode for the selected motor; Set mode sends it to MCU.",
    ),
    c(
        "Motor 1 mode",
        "exp.mmode_apply",
        "Set mode",
        Kind::Action,
        "motor5_mode_set; motor must be stopped. The TUI reads back the result.",
    ),
    c(
        "Motor 1 mode",
        "exp.mmode_read",
        "Read mode",
        Kind::Action,
        "Read actual mode from MCU with motor5_cfg_get.",
    ),
    c(
        "Motion parameters",
        "exp.mdir",
        "Direction",
        Kind::Choice(&["cw", "ccw"]),
        "",
    ),
    c(
        "Motion parameters",
        "exp.msps",
        "Speed",
        step(1, 1000, 10, "st/s"),
        "Jog/move speed; press Enter to type 1–1000 steps/s.",
    ),
    c(
        "Motion parameters",
        "exp.msteps",
        "Move dimensions (mm)",
        step(1, MOTOR_TRAVEL_STEPS, 1, "mm"),
        "Relative distance up to 16.15 mm (680 steps), rounded to the nearest step.",
    ),
    c(
        "MANUAL commands",
        "exp.mmove",
        "Move CW/CCW",
        Kind::Action,
        "motor5_move: finite relative move; MANUAL mode does not supervise optical limits.",
    ),
    c(
        "MANUAL commands",
        "exp.mjog",
        "Jog",
        Kind::Action,
        "motor5_run. Continues until stopped (no timeout).",
    ),
    c(
        "MANUAL commands",
        "exp.mstop",
        "STOP MOTOR",
        Kind::Action,
        "Stops movement and holds the current winding phase until the next motor action; press again to release.",
    ),
    c(
        "MANUAL commands",
        "exp.mhome",
        "HOME",
        Kind::Action,
        "motor5_home. Assign the optical limit before HOME.",
    ),
    c(
        "OPERATION commands",
        "exp.mmove_op",
        "Move with limits",
        Kind::Action,
        "motor5_move uses mapped MIN/MAX switches in OPERATION mode.",
    ),
    c(
        "OPERATION commands",
        "exp.mhome_op",
        "HOME",
        Kind::Action,
        "motor5_home uses the mapped HOME switch.",
    ),
    c(
        "OPERATION commands",
        "exp.mstop_op",
        "STOP MOTOR",
        Kind::Action,
        "Stops and holds the selected motor; press again to release holding torque.",
    ),
    c(
        "Motor settings",
        "exp.mmax_sps",
        "Max speed",
        step(1, 1000, 10, "st/s"),
        "Maximum steps per second for the selected motor.",
    ),
    c(
        "Motor settings",
        "exp.mmax_apply",
        "Set max speed",
        Kind::Action,
        "motor5_cfg_set <motor> max_speed_sps <value>. Motor must be stopped.",
    ),
    c(
        "Motor settings",
        "exp.mdrive_pct",
        "Duty cycle",
        step(1, 80, 1, "%"),
        "Motor drive PWM duty for the selected motor (1–80%).",
    ),
    c(
        "Motor settings",
        "exp.mdrive_apply",
        "Set duty cycle",
        Kind::Action,
        "motor5_cfg_set <motor> drive_pct <value>. Both motors must be idle.",
    ),
    c(
        "Motor settings",
        "exp.mpwm",
        "PWM frequency",
        Kind::Choice(&["80 Hz", "100 Hz", "200 Hz", "2000 Hz"]),
        "DRV8910 PWM frequency for the selected motor.",
    ),
    c(
        "Motor settings",
        "exp.mpwm_apply",
        "Set PWM",
        Kind::Action,
        "motor5_pwm_freq_set. Driver must be initialized.",
    ),
    c(
        "Readback",
        "exp.msettings_read",
        "Read settings",
        Kind::Action,
        "Read MCU motor config, PWM, mapping, and limit status.",
    ),
];

pub fn ir_field(id: &str) -> Option<(usize, &str)> {
    let (channel, field) = id.strip_prefix("exp.ir")?.split_once('.')?;
    let channel: usize = channel.parse().ok()?;
    (channel < 2).then_some((channel, field))
}

pub static EXP_IR: &[Control] = &[
    c(
        "IR 0",
        "exp.ir0.max",
        "Max duty",
        step(0, 100, 1, "%"),
        "Maximum allowed duty.",
    ),
    c(
        "IR 0",
        "exp.ir0.set_max",
        "Set Duty Max",
        Kind::Action,
        "Apply only Max duty.",
    ),
    c(
        "IR 0",
        "exp.ir0.duty",
        "Duty",
        step(0, 100, 1, "%"),
        "Stage duty; Set Duty applies it without restarting the timer.",
    ),
    c(
        "IR 0",
        "exp.ir0.set_duty",
        "Set Duty",
        Kind::Action,
        "Apply duty without starting the LED or restarting its timer. Use IR OFF to switch off.",
    ),
    c(
        "IR 0",
        "exp.ir0.pwm",
        "PWM",
        step(100, 100000, 100, "Hz"),
        "Stage PWM frequency.",
    ),
    c(
        "IR 0",
        "exp.ir0.set_pwm",
        "Set PWM",
        Kind::Action,
        "Apply only PWM frequency.",
    ),
    c(
        "IR 0",
        "exp.ir0.time",
        "On time",
        step(0, 5000, 1, "ms"),
        "Zero means continuous. A new duration applies to the next ON.",
    ),
    c(
        "IR 0",
        "exp.ir0.set_time",
        "Set On time",
        Kind::Action,
        "Apply only On time.",
    ),
    c("IR 0", "exp.ir0.set_all", "Set config", Kind::Action, "Apply all four settings together."),
    c(
        "IR 0",
        "exp.ir0.on",
        "IR ON",
        Kind::Action,
        "Start using the duty applied to EXP.",
    ),
    c(
        "IR 0",
        "exp.ir0.off",
        "IR OFF",
        Kind::Action,
        "Stop this IR channel.",
    ),
    c(
        "IR 0",
        "exp.ir0.read",
        "Read status",
        Kind::Action,
        "Read applied configuration and output from EXP.",
    ),
    c(
        "IR 1",
        "exp.ir1.max",
        "Max duty",
        step(0, 100, 1, "%"),
        "Maximum allowed duty.",
    ),
    c(
        "IR 1",
        "exp.ir1.set_max",
        "Set Duty Max",
        Kind::Action,
        "Apply only Max duty.",
    ),
    c(
        "IR 1",
        "exp.ir1.duty",
        "Duty",
        step(0, 100, 1, "%"),
        "Stage duty; Set Duty applies it without restarting the timer.",
    ),
    c(
        "IR 1",
        "exp.ir1.set_duty",
        "Set Duty",
        Kind::Action,
        "Apply duty without starting the LED or restarting its timer. Use IR OFF to switch off.",
    ),
    c(
        "IR 1",
        "exp.ir1.pwm",
        "PWM",
        step(100, 100000, 100, "Hz"),
        "Stage PWM frequency.",
    ),
    c(
        "IR 1",
        "exp.ir1.set_pwm",
        "Set PWM",
        Kind::Action,
        "Apply only PWM frequency.",
    ),
    c(
        "IR 1",
        "exp.ir1.time",
        "On time",
        step(0, 5000, 1, "ms"),
        "Zero means continuous. A new duration applies to the next ON.",
    ),
    c(
        "IR 1",
        "exp.ir1.set_time",
        "Set On time",
        Kind::Action,
        "Apply only On time.",
    ),
    c("IR 1", "exp.ir1.set_all", "Set config", Kind::Action, "Apply all four settings together."),
    c(
        "IR 1",
        "exp.ir1.on",
        "IR ON",
        Kind::Action,
        "Start using the duty applied to EXP.",
    ),
    c(
        "IR 1",
        "exp.ir1.off",
        "IR OFF",
        Kind::Action,
        "Stop this IR channel.",
    ),
    c(
        "IR 1",
        "exp.ir1.read",
        "Read status",
        Kind::Action,
        "Read applied configuration and output from EXP.",
    ),
];

pub static EXP_CAMERA: &[Control] = &[
    c("Camera", "exp.cam_sel", "Camera", Kind::Choice(&["Camera 0", "Camera 1"]), "Fixed camera/LED pair."),
    c("Config", "exp.cam_model", "Sensor model", Kind::Choice(&["MLX90640", "MLX90642"]), "Must match the fitted sensor."),
    c("Config", "exp.cam_addr", "I2C address", step(8,119,1,"dec"), "Draft sensor address in decimal."),
    c("Config", "exp.cam_format", "Pixel format", Kind::Choice(&["int16", "float32"]), "int16 is 1/50 °C; float32 is Celsius."),
    c("Config", "exp.cam_hz", "Refresh rate", Kind::Choice(&["2 Hz","4 Hz","8 Hz","16 Hz"]), "Sensor refresh rate; independent of monitor sampling interval."),
    c("Config", "exp.cam_emiss", "Emissivity", step(100,1000,10,"milli"), "100-1000 means 0.100-1.000."),
    c("Config", "exp.cam_apply", "Apply config", Kind::Action, "Send and persist sensor config. Initialize again afterward."),
    c("Config", "exp.cam_buffer_on", "I2C enable", Kind::Action, "Enable this camera branch. Both branches can stay enabled with distinct configured addresses and no pending address restart."),
    c("Config", "exp.cam_buffer_off", "I2C disable", Kind::Action, "Disable this camera branch."),
    c("Config", "exp.cam_init", "Initialize camera", Kind::Action, "Load calibration and apply sensor settings."),
    c("Config", "exp.cam_status", "Read status", Kind::Action, "Read actual sensor and temperature-control status."),
    c("Capture image", "exp.cam_capture", "Capture", Kind::Action, "Capture a thermal frame and hand it to PSRAM storage; OBC downloads it."),
    c("Temperature control", "exp.cam_pi_point", "Point (x,y)", Kind::Action, "Edit the exact feedback pixel: x=0-31, y=0-23. Set config sends it to EXP."),
    c("Temperature control", "exp.cam_pi_target", "Target temp", step(0,300,1,"°C"), "Draft target for the configured feedback point."),
    c("Temperature control", "exp.cam_pi_cutoff", "Overtemp", step(1,327,1,"°C"), "Full-frame maximum cutoff; must exceed target."),
    c("Temperature control", "exp.cam_pi_max", "PI max duty", step(1,100,1,"%"), "Maximum automatic duty, within the applied LED limit."),
    c("Temperature control", "exp.cam_pi_kp", "PI Kp", step(0,1000000,1,"milli"), "1000 means 1.000 percent per °C."),
    c("Temperature control", "exp.cam_pi_ki", "PI Ki", step(0,1000000,1,"milli"), "10 means 0.010 percent per °C per second."),
    c("Temperature control", "exp.cam_pi_set", "Set config", Kind::Action, "Send point and PI draft to EXP; no heating starts. Stop control before changing configuration."),
    c("Temperature control", "exp.cam_pi_start", "Start", Kind::Action, "Start immediately using confirmed EXP config, not the current draft. EXP prepares power, I2C buffer and camera automatically."),
    c("Temperature control", "exp.cam_pi_stop", "Stop", Kind::Action, "Stop this pair's LED immediately; the other pair and monitor continue."),
];

pub static EXP_IR_TEMP: &[Control] = &[
    c("Profile", "exp.cam_sel", "Profile", Kind::Choice(&["1","2"]), "Fixed camera and LED pair."),
    c("Temperature control", "exp.cam_pi_point", "Point (x,y)", Kind::Action, "Edit the exact feedback pixel: x=0-31, y=0-23. Set config sends it to EXP."),
    c("Temperature control", "exp.cam_pi_target", "Target temp", step(0,300,1,"°C"), "Draft target for the configured feedback point."),
    c("Temperature control", "exp.cam_pi_cutoff", "Overtemp", step(1,327,1,"°C"), "Full-frame maximum cutoff; must exceed target."),
    c("Temperature control", "exp.cam_pi_max", "PI max duty", step(1,100,1,"%"), "Maximum automatic duty, within the applied LED limit."),
    c("Temperature control", "exp.cam_pi_kp", "PI Kp", step(0,1000000,1,"milli"), "1000 means 1.000 percent per °C."),
    c("Temperature control", "exp.cam_pi_ki", "PI Ki", step(0,1000000,1,"milli"), "10 means 0.010 percent per °C per second."),
    c("Temperature control","exp.cam_pi_slew","Duty rise limit",step(1,100,1,"%/s"),"Maximum duty increase per second."),
    c("Temperature control","exp.cam_pi_timeout","Feedback timeout",step(2,60,1,"s"),"Stop heating when feedback exceeds this age."),
    c("Profile","exp.profile_set","Set config",Kind::Action,"Apply this draft to the stopped profile on EXP."),
    c("Profile","exp.profile_read","Read profile / status",Kind::Action,"Read the applied configuration, controller phase and LED duty."),
    c("Profile","exp.profile_start","Start",Kind::Action,"Start using the stored profile. EXP prepares power, I2C buffer and camera automatically."),
    c("Profile","exp.profile_stop","Stop",Kind::Action,"Stop heating for this camera and LED."),
];

pub static EXP_BURN: &[Control] = &[
    c(
        "Wire",
        "exp.burn_sel",
        "Selected wire",
        Kind::Choice(&["Wire 0", "Wire 1"]),
        "Configuration and arm apply to this wire.",
    ),
    c(
        "Power",
        "exp.motor",
        "Motor power",
        Kind::Toggle,
        "Shared MOTOR 12 V rail for both burn wires and motors. Enable before Burn request; active consumers may refuse OFF.",
    ),
    c(
        "Timing",
        "exp.burn_time",
        "Burn time",
        step(50, 30000, 10, "ms"),
        "ON duration, 50–30000 ms (default 5000 ms).",
    ),
    c(
        "Configuration",
        "exp.burn_apply",
        "Set config",
        Kind::Action,
        "Save the selected wire duration on EXP.",
    ),
    c(
        "Operation",
        "exp.burn_status",
        "Read status",
        Kind::Action,
        "Load the current persisted configuration and state.",
    ),
    c(
        "Operation",
        "exp.burn_request",
        "Burn request",
        Kind::Action,
        "Open a 5-second confirmation. CANCEL is selected by default; choose FIRE to burn.",
    ),
];

pub static PDU: &[Control] = &[
    c(
        "Power",
        "pdu.trans_en",
        "TRANS VOL",
        Kind::Toggle,
        "Coil 2. Turning TRANS off also turns VOUT off.",
    ),
    c(
        "Power",
        "pdu.vout_set",
        "VOUT target",
        step(800, 20000, 100, "mV"),
        "Holding 40001: 800-20000 mV in 10 mV steps.",
    ),
    c(
        "Power",
        "pdu.vout_en",
        "VOUT",
        Kind::Toggle,
        "Coil 1. Needs a programmed setpoint; enabling also powers TRANS.",
    ),
    c(
        "Faults",
        "pdu.fault_clear",
        "Clear latched faults",
        Kind::Action,
        "FSW writes PDU coil 3. A live eFuse fault must clear first.",
    ),
    c("Reset", "pdu.reset", "Reset PDU", Kind::Danger, "Restart the PDU application."),
];

pub static EXP_HEATER: &[Control] = &[
    c(
        "Heater manual",
        "exp.ht_sel",
        "Heater channel",
        Kind::Choice(&["0", "1", "2", "3"]),
        "Select heater for manual and auto commands.",
    ),
    c(
        "Heater manual",
        "exp.exp12v",
        "EXP 12 V rail",
        Kind::Toggle,
        "Supply power to heater outputs before starting a profile.",
    ),
    c(
        "Heater manual",
        "exp.ht_duty",
        "Manual duty",
        step(1, 100, 1, "%"),
        "Duty for manual run.",
    ),
    c(
        "Heater manual",
        "exp.ht_duration",
        "Run time",
        step(1, 600000, 100, "ms"),
        "Manual run duration.",
    ),
    c(
        "Heater manual",
        "exp.ht_max_duty",
        "Duty limit",
        step(0, 100, 1, "%"),
        "Maximum manual heater duty.",
    ),
    c(
        "Heater manual",
        "exp.ht_manual_slew",
        "Slew limit",
        step(0, 100, 1, "%"),
        "Manual duty slew limit.",
    ),
    c(
        "Heater manual",
        "exp.ht_max_on",
        "Max ON",
        step(10, 600000, 10, "ms"),
        "Must be divisible by 10 ms.",
    ),
    c(
        "Heater manual",
        "exp.ht_limits_read",
        "Read limits",
        Kind::Action,
        "Read heater limits from EXP.",
    ),
    c(
        "Heater manual",
        "exp.ht_limits_apply",
        "Apply limits",
        Kind::Action,
        "Set limits for selected heater.",
    ),
    c(
        "Heater manual",
        "exp.ht_manual_set",
        "Set manual duty",
        Kind::Action,
        "Start manual run with staged duty and duration; EXP 12 V must be on.",
    ),
    c(
        "Heater manual",
        "exp.ht_manual_off",
        "Manual OFF",
        Kind::Action,
        "Stop selected heater output.",
    ),
    c(
        "Heater auto",
        "exp.ht_toggle0",
        "Profile 0",
        Kind::Action,
        "Start or stop profile 0 on heater channel 0.",
    ),
    c(
        "Heater auto",
        "exp.ht_toggle1",
        "Profile 1",
        Kind::Action,
        "Start or stop profile 1 on heater channel 1.",
    ),
    c(
        "Heater auto",
        "exp.ht_toggle2",
        "Profile 2",
        Kind::Action,
        "Start or stop profile 2 on heater channel 2.",
    ),
    c(
        "Heater auto",
        "exp.ht_toggle3",
        "Profile 3",
        Kind::Action,
        "Start or stop profile 3 on heater channel 3.",
    ),
    c(
        "Heater profile",
        "exp.ht_profile_sel",
        "Profile number",
        Kind::Choice(&["0", "1", "2", "3"]),
        "Select the profile to configure; profile N controls heater channel N.",
    ),
    c(
        "Heater profile",
        "exp.ht_main_ntc",
        "Main NTC",
        Kind::Choice(&["0", "1", "2", "3"]),
        "Primary temperature sensor.",
    ),
    c(
        "Heater profile",
        "exp.ht_sec_ntc",
        "Secondary NTC",
        Kind::Choice(&["0", "1", "2", "3"]),
        "Safety temperature sensor.",
    ),
    c(
        "Heater profile",
        "exp.ht_target",
        "Target",
        step(-10000, 20000, 100, "cC"),
        "Temperature in centi-degrees Celsius; 3000 = 30 °C.",
    ),
    c(
        "Heater profile",
        "exp.ht_delta",
        "NTC delta",
        step(1, 32767, 100, "cC"),
        "Maximum disagreement between NTC sensors.",
    ),
    c(
        "Heater profile",
        "exp.ht_cutoff",
        "Cutoff",
        step(1, 20000, 100, "cC"),
        "Overtemperature cutoff; must exceed target.",
    ),
    c(
        "Heater profile",
        "exp.ht_timeout",
        "Sensor timeout",
        step(1, 60000, 100, "ms"),
        "Maximum age of sensor reading.",
    ),
    c(
        "Heater profile",
        "exp.ht_resume_boot",
        "Resume at boot",
        Kind::Toggle,
        "Permit automatic restart after reset.",
    ),
    c(
        "Heater profile",
        "exp.ht_slew_up",
        "Slew up",
        step(1, 100, 1, "%"),
        "Maximum duty increase per control step.",
    ),
    c(
        "Heater profile",
        "exp.ht_slew_down",
        "Slew down",
        step(1, 100, 1, "%"),
        "Maximum duty decrease per control step.",
    ),
    c(
        "Heater profile",
        "exp.ht_kp",
        "Kp x1000",
        step(0, 1000000, 1, "milli"),
        "PID Kp multiplied by 1000; 1500 = 1.500.",
    ),
    c(
        "Heater profile",
        "exp.ht_ki",
        "Ki x1000",
        step(0, 1000000, 1, "milli"),
        "PID Ki multiplied by 1000.",
    ),
    c(
        "Heater profile",
        "exp.ht_kd",
        "Kd x1000",
        step(0, 1000000, 1, "milli"),
        "PID Kd multiplied by 1000.",
    ),
    c(
        "Heater profile",
        "exp.ht_profile_read",
        "Read profile",
        Kind::Action,
        "Load selected profile from EXP; overwrites local draft.",
    ),
    c(
        "Heater profile",
        "exp.ht_profile_apply",
        "Apply profile",
        Kind::Action,
        "Stop auto first, then save selected profile on EXP.",
    ),
    c(
        "Heater auto",
        "exp.ht_status",
        "Read status",
        Kind::Action,
        "Refresh all four profile states from cached RPARAM table 3.",
    ),
    c(
        "Heater auto",
        "exp.ht_resume",
        "Resume auto",
        Kind::Action,
        "Resume selected heater profile after permitted interruption.",
    ),
];

pub const SENSOR_FIELDS: [&str; 12] = [
    "exp.sensor_t_os",
    "exp.sensor_p_os",
    "exp.sensor_h_os",
    "exp.sensor_filter",
    "exp.sensor_accel_odr",
    "exp.sensor_accel_scale",
    "exp.sensor_gyro_odr",
    "exp.sensor_gyro_scale",
    "exp.sensor_ff_threshold",
    "exp.sensor_ff_duration",
    "exp.sensor_wu_threshold",
    "exp.sensor_wu_duration",
];
pub fn sensor_field(id: &str) -> Option<usize> {
    SENSOR_FIELDS.iter().position(|name| *name == id)
}
pub static EXP_SENSORS: &[Control] = &[
    c(
        "Sensor configuration",
        "exp.sensor_get",
        "Read both configs",
        Kind::Action,
        "Read effective BME and IMU configuration. Draft is unchanged.",
    ),
    c(
        "BME config draft",
        "exp.sensor_t_os",
        "Temperature oversampling",
        Kind::Choice(&["1x", "2x", "4x", "8x", "16x"]),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "BME config draft",
        "exp.sensor_p_os",
        "Pressure oversampling",
        Kind::Choice(&["1x", "2x", "4x", "8x", "16x"]),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "BME config draft",
        "exp.sensor_h_os",
        "Humidity oversampling",
        Kind::Choice(&["1x", "2x", "4x", "8x", "16x"]),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "BME config draft",
        "exp.sensor_filter",
        "IIR filter",
        Kind::Choice(&["off", "1", "3", "7", "15", "31", "63", "127"]),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "BME config draft",
        "exp.sensor_set_bme",
        "Set bme config",
        Kind::Action,
        "Apply only this sensor configuration; wait for verified readback.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_accel_odr",
        "Accel ODR",
        Kind::Choice(&[
            "off", "12.5Hz", "26Hz", "52Hz", "104Hz", "208Hz", "416Hz", "833Hz",
        ]),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_accel_scale",
        "Accel scale",
        Kind::Choice(&["2g", "16g", "4g", "8g"]),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_set_accel",
        "Set accel config",
        Kind::Action,
        "Apply only this sensor configuration; wait for verified readback.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_gyro_odr",
        "Gyro ODR",
        Kind::Choice(&[
            "off", "12.5Hz", "26Hz", "52Hz", "104Hz", "208Hz", "416Hz", "833Hz",
        ]),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_gyro_scale",
        "Gyro scale",
        Kind::Choice(&["125dps", "250dps", "500dps", "1000dps", "2000dps"]),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_set_gyro",
        "Set gyro config",
        Kind::Action,
        "Apply only this sensor configuration; wait for verified readback.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_ff_threshold",
        "Free-fall threshold",
        step(0, 7, 1, "reg"),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_ff_duration",
        "Free-fall duration",
        step(0, 63, 1, "reg"),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_set_freefall",
        "Set freefall config",
        Kind::Action,
        "Apply only this sensor configuration; wait for verified readback.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_wu_threshold",
        "Wake-up threshold",
        step(0, 63, 1, "reg"),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_wu_duration",
        "Wake-up duration",
        step(0, 3, 1, "reg"),
        "Edit draft only; use the corresponding Set command to apply.",
    ),
    c(
        "IMU config draft",
        "exp.sensor_set_wakeup",
        "Set wakeup config",
        Kind::Action,
        "Apply only this sensor configuration; wait for verified readback.",
    ),
    c(
        "Sensor measurements",
        "exp.sensor_bme_read",
        "Read BME status",
        Kind::Action,
        "Native ICD 01/06, report 2.",
    ),
    c(
        "Sensor measurements",
        "exp.sensor_imu_read",
        "Read IMU status",
        Kind::Action,
        "Native ICD 01/06, report 3.",
    ),
];

pub fn lev_panel(control: &Control) -> usize {
    match control.group {
        "Trap position" => 1,
        "Destination" | "Motion" => 2,
        _ => 0,
    }
}

pub static OBC_LEV: &[Control] = &[
    c("FPGA", "obc.fpga_power", "Power FPGA", Kind::Toggle, "Enter switches 5V_FPGA. If unknown, Enter reads power status first."),
    c("FPGA", "obc.lev_stat", "Read status", Kind::Action, "Read the latest FPGA status from FSW."),
    c("FPGA", "obc.lev_stop_off", "Stop all outputs", Kind::Action, "Stop all outputs via FSW."),
    c("Setup", "obc.lev_use_cal", "Phase correction", Kind::Choice(&["Base phases","Use calibration"]), "Use the measured phase corrections."),
    c("Calibration", "obc.lev_cal_edit", "Edit offset", Kind::Action, "Edit the local 128-channel offset table."),
    c("Calibration", "obc.lev_cal_get", "Read offset", Kind::Action, "Load the saved OBC table into the draft."),
    c("Calibration", "obc.lev_cal_set", "Config offset", Kind::Danger, "Write the saved draft to the OBC."),
    c("Trap position", "obc.lev_trap_x", "X", step(-32768,32767,1,"mm"), "Millimetres from the center between the arrays."),
    c("Trap position", "obc.lev_trap_y", "Y", step(-32768,32767,1,"mm"), "Millimetres from the center between the arrays."),
    c("Trap position", "obc.lev_trap_z", "Z", step(-32768,32767,1,"mm"), "Millimetres from the center between the arrays."),
    c("Trap position", "obc.lev_trap_start", "Start trap", Kind::Action, "Hold at this position until the next command."),
    c("Destination", "obc.lev_move_x", "X", step(-32768,32767,1,"mm"), "Millimetres from the center between the arrays."),
    c("Destination", "obc.lev_move_y", "Y", step(-32768,32767,1,"mm"), "Millimetres from the center between the arrays."),
    c("Destination", "obc.lev_move_z", "Z", step(-32768,32767,1,"mm"), "Millimetres from the center between the arrays."),
    c("Motion", "obc.lev_points", "Points per segment", step(2,500,1,""), "2-500 points, including the held start and the destination."),
    c("Motion", "obc.lev_interval", "Time between frames (ms)", step(10,5000,1,"ms"), "Frame interval from 10 to 5000 ms."),
    c("Motion", "obc.lev_move_start", "Start move", Kind::Action, "Move from the held position and keep holding at the destination."),
];

pub static OBC_DATA: &[Control] = &[
    c("1. List", "obc.dat_filter", "Mark filter", step(0,255,1,""), "255 = all; 0 = unmarked; 1..254 = exact mark"),
    c("1. List", "obc.dat_list", "List files", Kind::Action, "dat_lst: rebuild index; clears selection"),
    c("2. Select", "obc.dat_type", "Data type", Kind::Choice(&["HK (housekeeping)","SCI1 (images)","SCI2 (LWL logs)"]), "Select the file category"),
    c("2. Select", "obc.dat_index", "File index", Kind::Unsigned, "Zero-based index within the listed category (U32)"),
    c("2. Select", "obc.dat_chunk", "Chunk size", step(1,32768,1,"B"), "Maximum bytes per dat_get reply"),
    c("2. Select", "obc.dat_select", "Select file", Kind::Action, "dat_sel: read filename, size, CRC32 and chunk count"),
    c("3. Download", "obc.dat_read", "Read next chunk", Kind::Action, "dat_get: append one sequential chunk to local .part"),
    c("3. Download", "obc.dat_download", "Download file", Kind::Action, "Read remaining chunks; save only after size and CRC32 verification"),
    c("3. Download", "obc.dat_cancel", "Pause download", Kind::Action, "Stop after any pending chunk; Download resumes"),
    c("4. Mark (optional)", "obc.dat_mark_value", "Mark value", step(0,255,1,""), "0 = unmarked; 1..255 = label; applies only on Mark selected"),
    c("4. Mark (optional)", "obc.dat_mrk", "Mark selected", Kind::Action, "dat_mrk: label the selected OBC file"),
    c("5. Finish", "obc.dat_deselect", "Deselect file", Kind::Action, "dat_des: release selection; local file is retained"),
    c("6. Delete (optional)", "obc.dat_delete", "Delete selected file", Kind::Danger, "Select and check the target first; deletes the selected file on OBC, then clears selection"),
];
