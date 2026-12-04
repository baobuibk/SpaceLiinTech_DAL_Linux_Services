//! Glue between the UI model (`Sim` structs) and the real flight software.
//!
//! Outgoing: `plan()` turns a control id and action into flight commands.
//! Incoming: `apply()` decodes each reply into the same `Obc`/`Exp`/`Pdu` fields
//! the simulator fills, so the panels need no knowledge of the data source.

use crate::controls::Sub;
use crate::json::Json;
use crate::link::{Done, Link, Mode, Reply, Why, DEFAULT_CONSOLE, DEFAULT_RS422};
use crate::proto::{self, Board, Cmd};
use crate::sim::{unix_now, Level, Shot, ShotState, Sim};
use std::collections::VecDeque;
use std::time::Instant;

/// Marker for a counter the active data source does not provide.
pub const NA_U32: u32 = u32::MAX;

#[derive(Clone)]
pub struct Txn {
    pub clock: i64,
    pub why: String,
    pub cmd: String,
    pub ty: u8,
    pub addr: u8,
    pub tx: String,
    pub rx: String,
    pub ms: u64,
    pub ok: bool,
    pub summary: String,
}

/// One housekeeping round in flight (every command of `poll_set` plus `gui_state`).
pub struct Round {
    pub sent: usize,
    pub done: usize,
    pub ok: usize,
    pub manual: bool,
    pub t0: Instant,
}

/// Result of the last finished round, shown on HOME.
#[derive(Clone)]
pub struct Updated {
    pub clock: i64,
    pub sent: usize,
    pub ok: usize,
    pub ms: u64,
}

pub struct Live {
    pub mode: Mode,
    pub console_path: String,
    pub rs422_path: String,
    pub baud: u32,
    pub link: Option<Link>,
    pub pending: usize,
    pub self_test_summary: Option<[u8; 96]>,
    pub power_supply_pending: bool,
    pub power_supply_note: String,
    pub self_test_note: String,
    pub self_test_poll: Option<f64>,
    pub poll_every: f64,
    pub poll_clock: f64,
    /// Housekeeping update: periodic (true) or only when the operator asks (false).
    pub auto: bool,
    /// Live control mode: only explicit operator actions may reach the FSW.
    pub control_only: bool,
    /// The operator pressed UPDATE; the round starts as soon as the link is idle.
    pub update_req: bool,
    pub round: Option<Round>,
    pub last_update: Option<Updated>,
    pub connected: bool,
    pub last_err: String,
    pub power_generation: u64,
    pub power_intent: Option<(u16, u16, bool)>,
    pub power_owner_check: Option<(u64, u16)>,
    pub hist: VecDeque<Txn>,
    pub ok_count: u32,
    pub err_count: u32,
    /// Pending USB capture request per camera: (request id, sent at).
    pub uvc: [Option<(u32, f64)>; 4],
    pub next_req: u32,
    pub uvc_clock: f64,
    /// MIPI job: packed target/tag, accepted time, next query, capture (rather than route).
    pub mipi_job: Option<(u32, f64, f64, bool)>,
    pub mipi_request_pending: bool,
    last_mipi_summary: Option<u16>,
    /// Explicit EXP thermal-camera operations awaiting their asynchronous MCU result.
    pub cam_wait: [Option<f64>; 2],
    /// Capture whose archived filename has not yet been reported by FSW.
    pub cam_download_wait: [Option<f64>; 2],
    pub sample_poll_at: f64,
    pub cam_clock: f64,
    buffer_probe_attempts: u8,
    buffer_probe_at: f64,
    /// Pending asynchronous pump detect: (request id, target 0 = U11 / 1 = U15, sent at).
    pub pump_req: Option<(u32, u8, f64)>,
    pub valve_verify_at: Option<f64>,
    /// MCU-confirmed heater duty while the periodic table-12 cache catches up.
    pub heater_pending: [Option<(u8, f64)>; 4],
    /// One cache read after the next FSW housekeeping cycle following profile control.
    pub thermal_verify_at: Option<f64>,
    /// Profile button waiting for one fresh table-3 cache reply.
    pub heater_preflight: Option<String>,
    /// Latest `gui_state` for the CFG page.
    pub gui_state_age: f64,
    /// Short status follow-up after a burn; the immediate reply can still say FIRING.
    pub burn_verify_until: Option<f64>,
    pub burn_verify_at: f64,
}

pub enum Act {
    Bool(bool),
    Num(i32),
    Epoch(u32),
    Run,
}

const HIST_CAP: usize = 120;

impl Live {
    pub fn new(mode: Mode, console_path: &str, rs422_path: &str) -> Live {
        let mut l = Live {
            mode: Mode::Sim,
            console_path: console_path.into(),
            rs422_path: rs422_path.into(),
            baud: 921_600,
            link: None,
            pending: 0,
            self_test_summary: None,
            power_supply_pending: false,
            power_supply_note: String::new(),
            self_test_note: String::new(),
            self_test_poll: None,
            poll_every: 2.0,
            poll_clock: 0.0,
            auto: true,
            control_only: false,
            update_req: false,
            round: None,
            last_update: None,
            connected: false,
            last_err: String::new(),
            power_generation: 0,
            power_intent: None,
            power_owner_check: None,
            hist: VecDeque::new(),
            ok_count: 0,
            err_count: 0,
            uvc: [None; 4],
            next_req: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| (d.subsec_nanos() ^ std::process::id()) & 0x00ff_ffff),
            uvc_clock: 0.0,
            mipi_job: None,
            mipi_request_pending: false,
            last_mipi_summary: None,
            cam_wait: [None; 2],
            cam_download_wait: [None; 2],
            sample_poll_at: 0.0,
            cam_clock: 0.0,
            buffer_probe_attempts: 0,
            buffer_probe_at: 0.0,
            pump_req: None,
            valve_verify_at: None,
            heater_pending: [None; 4],
            thermal_verify_at: None,
            heater_preflight: None,
            gui_state_age: -1.0,
            burn_verify_until: None,
            burn_verify_at: 0.0,
        };
        l.set_mode(mode);
        l
    }

    pub fn target(&self) -> &str {
        match self.mode {
            Mode::Rs422 => &self.rs422_path,
            _ => &self.console_path,
        }
    }

    /// Drop the old link (closing its socket) and open one for `mode`.
    pub fn set_mode(&mut self, mode: Mode) {
        self.buffer_probe_attempts = 0;
        self.buffer_probe_at = 0.0;
        self.link = None;
        self.mode = mode;
        self.self_test_summary = None;
        self.power_supply_pending = false;
        self.power_supply_note.clear();
        self.self_test_note.clear();
        self.self_test_poll = None;
        self.last_mipi_summary = None;
        self.pending = 0;
        self.mipi_job = None;
        self.mipi_request_pending = false;
        self.connected = false;
        self.last_err.clear();
        self.power_generation = self.power_generation.wrapping_add(1);
        self.power_intent = None;
        self.power_owner_check = None;
        self.uvc = [None; 4];
        self.cam_wait = [None; 2];
        self.cam_download_wait = [None; 2];
        self.pump_req = None;
        self.valve_verify_at = None;
        self.heater_pending = [None; 4];
        self.update_req = false;
        self.round = None;
        self.last_update = None;
        self.poll_clock = self.poll_every; // poll at the next tick
        self.burn_verify_until = None;
        self.burn_verify_at = 0.0;
        if mode != Mode::Sim {
            let target = self.target().to_string();
            self.link = Some(Link::start(mode, &target, self.baud));
        }
    }

    /// AUTO polls every `poll_every`; MANUAL sends nothing until `request_update`.
    pub fn set_auto(&mut self, auto: bool) {
        self.auto = auto;
        self.update_req = false;
        if auto {
            self.poll_clock = self.poll_every; // refresh right away
        }
    }

    /// Ask for one housekeeping round; it starts when the link has no command in flight.
    pub fn request_update(&mut self) {
        self.update_req = true;
    }

    pub fn reconnect(&mut self) {
        let m = self.mode;
        self.set_mode(m);
    }

    fn record(&mut self, t: Txn) {
        if t.ok {
            self.ok_count += 1;
        } else {
            self.err_count += 1;
        }
        self.hist.push_back(t);
        while self.hist.len() > HIST_CAP {
            self.hist.pop_front();
        }
    }

    fn mipi_active(&self) -> bool {
        self.mipi_job.is_some() || self.mipi_request_pending
    }

    fn finish_mipi(&mut self) {
        self.mipi_job = None;
        self.mipi_request_pending = false;
        if let Some(link) = &self.link {
            link.set_mipi_active(false);
        }
    }

    pub fn send(&mut self, cmd: Cmd, why: Why) {
        if !cmd.implemented_in_v12() { return; }
        if self.control_only && !matches!(why, Why::Action(_)) {
            return;
        }
        if let Some(l) = &self.link {
            if matches!(&why, Why::Action(id) if matches!(id.as_str(), "obc.mipi_capture" | "obc.mipi_result")) {
                self.mipi_request_pending = true;
                l.set_mipi_active(true);
            }
            l.send(cmd, why);
            self.pending += 1;
        }
    }
}

// ── Polling ───────────────────────────────────────────────────────────────────

/// One telemetry round. The first column names the UI field family it feeds.
fn poll_set() -> Vec<Cmd> {
    let mut commands = vec![
        proto::ping(), proto::sys_info(), proto::sys_rtc_get(), proto::sen_temperature(),
        proto::sen_flow(), proto::tm_get(), proto::pwr_stat(), proto::pdu_vout_get(),
        proto::uvc_stat(), proto::thm_stat(), proto::fld_stat(), proto::rba_stat(), proto::exp_stat(),
    ];
    commands.extend((0..4).map(|i| proto::thp_en(i, 0)));
    commands
}

impl Sim {
    /// Called when leaving the simulator: values the real system does not report become n/a.
    pub fn enter_live(&mut self) {
        self.exp.flows = crate::flow::Flow::default();
        self.exp.dose.actual = None;
        self.exp.dose.status = None;
        self.exp.dose.seen = None;
        self.exp.dose.watch = false;
        self.exp.dose.actual = None;
        self.exp.dose.seen = None;
        self.exp.dose.watch = false;
        self.exp.dose.message =
            "Read EXP status to verify configuration after connection change".into();
        self.exp.power_off_request = None;
        let o = &mut self.obc;
        o.boot_count = None;
        o.cpu_pct = f32::NAN;
        o.mem_pct = f32::NAN;
        o.disk_pct = f32::NAN;
        o.rx_frames = NA_U32;
        o.tx_frames = NA_U32;
        o.fsw_up = false;
        o.bme_gas = None;
        o.ntc = [f32::NAN; 4];
        o.temp_onboard = f32::NAN;
        o.bme_t = f32::NAN;
        let e = &mut self.exp;
        e.link = false;
        e.board_t = f32::NAN;
        e.bme_t = f32::NAN;
        e.ntc = [f32::NAN; 4];
        e.flow = [f32::NAN; 2];
        e.ir = [false; 2];
        e.ir_actual_duty = [0; 2];
        e.ir_status_seen = [false; 2];
        e.ir_limits = [None; 2];
        e.ir_applied = [None; 2];
        for c in &mut e.camera {
            c.actual_emissivity = None;
            c.image_result = None;
            c.pi_status = None;
            c.profile_sample = None;
            c.profile_state = None;
            c.pi_watch = false;
            c.monitor = None;
            c.monitor_enabled = None;
            c.monitor_running = false;
            c.monitor_period_ms = None;
            c.confirmed = false;
            c.buffer_enabled = None;
            c.initialized = false;
            c.data_exist = false;
            c.request_id = 0;
            c.object_id = 0;
            c.saved_file = None;
            c.result = "not read".into();
            c.temp_centi = None;
            c.mean_centi = None;
            c.peak = None;
        }
        e.ht_status_seen = [false; 4];
        e.ht_status_at = None;
        e.ht_native_seen_at = [None; 4];
        e.ht_loaded = [false; 4];
        e.ht_main_temp = [f32::NAN; 4];
        e.ht_sec_temp = [f32::NAN; 4];
        e.motor_mode_verified = [false; 2];
        e.motor_limits_verified = [false; 2];
        e.burn_armed_until = None;
        e.burn_state = "UNKNOWN".into();
        e.burn_active_wire = None;
        e.burn_status_seen = [false; 2];
        e.faults.clear();
        let p = &mut self.pdu;
        p.status = None;
        p.poll_age = f64::NAN;
        p.power_valid = [[false; 2]; 4];
        p.online = false;
        p.temp = f32::NAN;
        p.boot_cause = "n/a";
        p.event_seq = NA_U32;
        p.last_event = "n/a".into();
        p.boot_count = 0;
        self.inject = [false; 3];
        self.paused = false;
        let _ = self.take_logs();
        self.obc.usb_shot = [Shot::idle(), Shot::idle(), Shot::idle(), Shot::idle()];
    }

    /// Live-mode replacement for the physics step.
    pub fn live_tick(&mut self, dt: f64) {
        self.t += dt;
        if self.live.buffer_probe_attempts == 0 {
            for camera in &mut self.exp.camera {
                camera.buffer_enabled = None;
            }
        }
        if self.live.pending == 0 && self.live.self_test_poll.is_some_and(|at| self.t >= at) {
            self.live.self_test_poll = None;
            self.live.send(proto::self_test(false), Why::Action("system.self_test_status".into()));
        }
        if self.exp.dose.watch && self.live.pending == 0 && self.t - self.exp.dose.queried >= 1.0 {
            self.exp.dose.queried = self.t;
            self.live.send(
                proto::dosing_cfg(3,&self.exp.dose).expect("fixed status operation"),
                Why::Action("dose follow-up".into()),
            );
        }
        if self.pdu.poll_age.is_finite() {
            self.pdu.poll_age += dt;
        }
        for i in 0..4 {
            if self.exp.ht_native_seen_at[i].is_some_and(|at| self.t - at > 3.0) {
                self.exp.ht_status_seen[i] = false;
            }
        }
        if self.exp.ht_status_at.is_some_and(|at| self.t - at > 3.0) {
            self.exp.ht_status_seen = [false; 4];
        }
        let done = match &self.live.link {
            Some(l) => l.drain(),
            None => Vec::new(),
        };
        for d in done {
            self.live.pending = self.live.pending.saturating_sub(1);
            if d.why == Why::Poll {
                let good = match (&d.state, &d.result) {
                    (Some(st), _) => st.is_ok(),
                    (None, Ok(r)) => !r.is_err(),
                    _ => false,
                };
                self.round_progress(good, d.deferred);
            }
            if !d.deferred {
                apply(self, d);
            }
        }
        if self.live.buffer_probe_attempts < 3 && self.t >= self.live.buffer_probe_at
            && self.live.link.is_some() && self.live.pending == 0
        {
            if self.exp.camera.iter().any(|c| c.buffer_enabled.is_none()) {
                self.live.send(proto::uvc_stat(), Why::Action("exp.cam_status".into()));
                self.live.buffer_probe_attempts += 1;
                self.live.buffer_probe_at = self.t + 3.0;
            } else {
                self.live.buffer_probe_attempts = 3;
            }
        }
        self.obc.uptime += dt;
        self.live.poll_clock += dt;
        self.live.uvc_clock += dt;
        self.live.cam_clock += dt;
        self.live.gui_state_age += dt;
        self.obc.snapshot_age += dt;

        if self.t >= self.live.sample_poll_at && self.live.pending == 0 {
            self.live.sample_poll_at = self.t + 2.0;
            for (i,camera) in self.exp.camera.iter().enumerate() {
                if camera.profile_state.is_some_and(|v| matches!(v & 7, 1..=3)) {
                    self.live.send(proto::thermal_profile_sample(i), Why::Action("exp.profile_sample".into()));
                }
            }
        }

        // Complete an explicitly requested camera capture even with background polling off.
        if self.live.cam_clock >= 1.0 && self.live.pending == 0 {
            self.live.cam_clock = 0.0;
            let mut poll_camera = false;
            for camera in 0..2 {
                if self.live.cam_wait[camera].is_some_and(|t| self.t - t > 75.0) {
                    self.live.cam_wait[camera] = None;
                    self.exp.camera[camera].result = "camera status timeout".into();
                }
                if self.live.cam_download_wait[camera].is_some_and(|t| self.t - t > 600.0) {
                    self.live.cam_download_wait[camera] = None;
                }
                poll_camera |= self.live.cam_wait[camera].is_some() || self.live.cam_download_wait[camera].is_some();
            }
            if poll_camera {
                self.live.send(proto::uvc_stat(), Why::Action("exp.cam_status".into()));
            }
            for camera in 0..2 {
                let c = &self.exp.camera[camera];
                if c.monitor_enabled == Some(false)
                    && c.monitor_running
                    && self.live.cam_wait[camera].is_none()
                {
                    self.live.send(
                        proto::exp_run(&format!("camera_status {camera}")),
                        Why::Action("exp.cam_status".into()),
                    );
                }
            }
            if self.exp.camera.iter().any(|camera| camera.pi_watch) {
                self.live.send(proto::thm_stat(), Why::Action("exp.cam_pi_status".into()));
            }

        }
        // Follow an explicitly requested MIPI job even without housekeeping polling.
        if let Some((id, since, next, capture)) = self.live.mipi_job {
            if self.t - since > 620.0 {
                self.live.finish_mipi();
                if capture {
                    self.obc.mipi_shot.state = ShotState::Failed;
                    self.obc.mipi_shot.note = "MIPI result timeout; check OBC logs".into();
                }
                self.log(Sub::Obc, Level::Err, "MIPI result timeout");
            } else if self.t >= next && !self.live.mipi_request_pending && self.live.link.is_some()
            {
                self.live.mipi_job = Some((id, since, self.t + 1.0, capture));
                self.live.send(
                    proto::uvc_stat(),
                    Why::Action("obc.mipi_result".into()),
                );
            }
        }
        // USB capture: poll the request until it is saved or failed.
        if self.live.uvc.iter().any(Option::is_some) && self.live.uvc_clock >= 1.0 && self.live.pending == 0 {
            self.live.uvc_clock = 0.0;
            let mut needs_status = false;
            for cam in 0..4 {
                if let Some((_, since)) = self.live.uvc[cam] {
                    if self.t - since > 60.0 {
                        self.live.uvc[cam] = None;
                        self.obc.usb_shot[cam].state = ShotState::Failed;
                        self.obc.usb_shot[cam].note = "no result after 60 s".into();
                    } else {
                        needs_status = true;
                    }
                }
            }
            if needs_status { self.live.send(proto::uvc_stat(), Why::Action("obc.usb_result".into())); }
        }

        if self.live.control_only {
            return;
        }

        if self.live.link.is_none() {
            return;
        }
        if self.live.thermal_verify_at.is_some_and(|at| self.t >= at) && self.live.pending == 0 {
            self.live.thermal_verify_at = None;
            for channel in 0..4 { self.live.send(proto::thp_en(channel, 0), Why::Refresh); }
        }
        if let Some((id, _, since)) = self.live.pump_req {
            if self.t - since > 30.0 {
                self.live.pump_req = None;
            } else if self.live.uvc_clock >= 1.0 && self.live.pending == 0 {
                self.live.uvc_clock = 0.0;
                self.live.send(proto::fld_pump_result(id), Why::Refresh);
            }
        }
        if self.live.valve_verify_at.is_some_and(|at| self.t >= at) && self.live.pending == 0 {
            self.live.valve_verify_at = None;
            self.live.send(proto::fld_stat(), Why::Refresh);
            self.live.send(proto::exp_stat(), Why::Refresh);
        }
        if let Some(until) = self.live.burn_verify_until {
            if self.t >= until {
                self.live.burn_verify_until = None;
                self.log(
                    Sub::Exp,
                    Level::Warn,
                    "burn status has not reached IDLE; inspect EXP and read status again",
                );
            } else if self.t >= self.live.burn_verify_at && self.live.pending == 0 {
                self.live.send(proto::rba_stat(), Why::Refresh);
                self.live.burn_verify_at = self.t + 0.5;
            }
        }
        let due = if self.live.auto {
            self.live.poll_clock >= self.live.poll_every
        } else {
            self.live.update_req
        };
        if due
            && self.live.pending == 0
            && self.live.burn_verify_until.is_none()
        {
            self.live.poll_clock = 0.0;
            let manual = self.live.update_req;
            self.live.update_req = false;
            let cmds: Vec<_> = poll_set()
                .into_iter()
                .filter(|cmd| !self.live.mipi_active() || crate::link::mipi_safe_poll(cmd))
                .collect();
            let sent = cmds.len();
            for c in cmds {
                self.live.send(c, Why::Poll);
            }
            self.live.round = Some(Round {
                sent,
                done: 0,
                ok: 0,
                manual,
                t0: Instant::now(),
            });
        }
    }

    /// Count one finished poll command; when the round is complete keep its summary.
    fn round_progress(&mut self, good: bool, deferred: bool) {
        let Some(r) = self.live.round.as_mut() else {
            return;
        };
        if deferred {
            r.sent = r.sent.saturating_sub(1);
        } else {
            r.done += 1;
            r.ok += good as usize;
        }
        if r.done < r.sent {
            return;
        }
        let (sent, ok, manual, ms) = (r.sent, r.ok, r.manual, r.t0.elapsed().as_millis() as u64);
        self.live.round = None;
        self.live.last_update = Some(Updated {
            clock: self.rtc_now(),
            sent,
            ok,
            ms,
        });
        if manual {
            let lvl = if ok == sent { Level::Info } else { Level::Warn };
            self.log(
                Sub::Obc,
                lvl,
                format!("housekeeping update: {ok}/{sent} replies OK in {ms} ms (details on CFG)"),
            );
        }
    }

    /// Operator action in live mode. Returns false if the id is local-only
    /// (staged value or selector), so the caller applies it to the model.
    pub fn live_action(&mut self, id: &str, act: Act) -> bool {
        if is_local(id) {
            return false;
        }
        if id.starts_with("exp.ht_toggle")
            || matches!(id, "exp.ht_manual_set" | "exp.ht_manual_off")
        {
            let i = if id.starts_with("exp.ht_toggle") {
                (id.as_bytes()[id.len() - 1] - b'0') as usize
            } else {
                self.exp.ht_sel
            };
            if !self.exp.ht_status_seen[i] {
                if self.live.control_only {
                    self.log(
                        Sub::Exp,
                        Level::Warn,
                        "heater status unavailable; use Read status before control",
                    );
                    return true;
                }
                if self.live.heater_preflight.is_some() {
                    self.log(
                        Sub::Exp,
                        Level::Warn,
                        "heater status refresh already pending",
                    );
                } else {
                    self.live.heater_preflight = Some(id.to_string());
                    self.live.send(proto::thp_en(i as u8, 0), Why::Action(format!("heater.preflight.{i}")));
                }
                return true;
            }
        }
        match plan(self, id, &act) {
            Ok(cmds) => {
                for command in &cmds {
                    note_exp_power_intent(self, command);
                }
                if id == "exp.mmode_apply" {
                    self.exp.motor_mode_verified[self.exp.mc] = false;
                }
                if id == "exp.reset" {
                    self.live.power_generation = self.live.power_generation.wrapping_add(1);
                    self.live.power_intent = None;
                    self.live.power_owner_check = None;
                    self.exp.power_off_request = None;
                }
                if matches!(id, "exp.cam_pi_start" | "exp.cam_pi_stop" | "exp.profile_start" | "exp.profile_stop") {
                    self.exp.camera[self.exp.cam_sel].pi_watch = true;
                }
                let sub = sub_of(id);
                if matches!(
                    id,
                    "exp.cam_capture"
                        | "exp.cam_init"
                        | "exp.cam_detect"
                        | "exp.cam_address_set"
                        | "exp.cam_temp"
                ) {
                    let camera = self.exp.cam_sel;
                    self.live.cam_wait[camera] = Some(self.t);
                    self.exp.camera[camera].result = "request queued".into();
                    if id == "exp.cam_capture" {
                        self.exp.camera[camera].image_result = Some("QUEUED".into());
                    }
                    if id == "exp.cam_temp" {
                        let c = &mut self.exp.camera[camera];
                        c.temp_centi = None;
                        c.mean_centi = None;
                        c.point_max_centi = None;
                        c.point_request_id = 0;
                        c.point_coords = Some((c.x, c.y, c.delta));
                    }
                    if id == "exp.cam_capture" {
                        self.exp.camera[camera].temp_centi = None;
                        self.exp.camera[camera].mean_centi = None;
                        self.exp.camera[camera].peak = None;
                        self.exp.camera[camera].object_id = 0;
                        self.exp.camera[camera].saved_file = None;
                        self.live.cam_download_wait[camera] = Some(self.t);
                    }
                }
                if id == "exp.pc_profile_apply" {
                    self.exp.pc_apply_pending = cmds.len();
                }
                for c in cmds {
                    self.log(sub, Level::Info, format!("send: {}", c.text));
                    self.live.send(c, Why::Action(id.to_string()));
                }
                // Re-read what the action may have changed.
                if id == "exp.pc_flow_policy_apply" {
                    self.live
                        .send(proto::exp_run("pc_profile_show"), Why::Refresh);
                }
                if id == "exp.pc_manual_valves_apply" {
                    self.live.valve_verify_at = Some(self.t + 1.2);
                }
                if !matches!(
                    id,
                    "obc.led_pwm" | "obc.usb_params_set"
                        | "obc.reboot" | "pdu.reset"
                        | "obc.mipi_capture"
                        | "exp.reset"
                        | "exp.burn_arm"
                        | "exp.burn"
                        | "exp.burn_abort"
                        | "exp.burn_apply"
                        | "exp.mmax_apply"
                        | "exp.mdrive_apply"
                        | "exp.mpwm_apply"
                        | "exp.mlimits_apply"
                        | "exp.mlevels_apply"
                        | "exp.msettings_read"
                        | "exp.mmode_apply"
                        | "exp.mmode_read"
                        | "exp.mmap_read"
                ) && !id.starts_with("exp.dose_")
                    && !id.starts_with("exp.flow_")
                    && !id.starts_with("exp.pc_")
                    && !id.starts_with("exp.profile_")
                    && !id.starts_with("exp.cam_pi_")
                    && !id.starts_with("exp.ht_")
                    && !id.starts_with("exp.sensor_")
                {
                    for c in refresh_after(sub) {
                        self.live.send(c, Why::Refresh);
                    }
                }
                if matches!(id, "exp.ht_manual_set" | "exp.ht_manual_off") {
                    self.live.send(proto::thm_stat(), Why::Refresh);
                }
                if matches!(
                    id,
                    "exp.cam_monitor_start"
                        | "exp.cam_monitor_stop"
                        | "exp.cam_monitor_interval_set"
                ) {
                    self.live.send(
                        proto::exp_run(&format!("camera_status {}", self.exp.cam_sel)),
                        Why::Action("exp.cam_status".into()),
                    );
                }
                if matches!(id,"exp.cam_buffer_on" | "exp.cam_buffer_off") {
                    self.live.send(proto::uvc_stat(), Why::Action("exp.cam_status".into()));
                }
                if id == "exp.cam_status" {
                    self.live.send(
                        proto::thm_stat(),
                        Why::Action("exp.cam_pi_status".into()),
                    );
                }
                if id == "exp.cam_image_info" {
                    self.live
                        .send(proto::exp_csp_snapshot(6), Why::Action(id.to_string()));
                }
                if matches!(
                    id,
                    "exp.ht_start" | "exp.ht_stop" | "exp.ht_resume" | "exp.ht_profile_apply"
                ) || id.starts_with("exp.ht_toggle")
                {
                    self.live.thermal_verify_at = Some(self.t + 1.2);
                }
                let motor = if matches!(id, "exp.mlimits_apply" | "exp.mlevels_apply") {
                    self.exp.map_motor
                } else {
                    self.exp.mc
                };
                let verify = match id {
                    "exp.mlimits_apply" | "exp.mlevels_apply" => {
                        Some(format!("motor5_limit_get {motor}"))
                    }
                    _ => None,
                };
                if let Some(command) = verify {
                    self.live.send(proto::exp_run(&command), Why::Refresh);
                }
            }
            Err(why) => self.log(sub_of(id), Level::Warn, format!("{id}: {why}")),
        }
        true
    }
}

fn sub_of(id: &str) -> Sub {
    if id.starts_with("obc.") {
        Sub::Obc
    } else if id.starts_with("exp.") {
        Sub::Exp
    } else {
        Sub::Pdu
    }
}

/// Controls with no flight command behind them. `None` = wired.
pub fn unwired(id: &str) -> Option<&'static str> {
    match id {
        "pdu.vout_en" | "pdu.trans_en" | "pdu.vout_set" | "pdu.fault_clear" | "pdu.heartbeat"
        | "pdu.led_on" | "pdu.led_off" | "pdu.reset" => None,
        _ if id.starts_with("pdu.") => Some("PDU register not exposed by the flight software."),
        _ => None,
    }
}

pub fn unwired_in(mode: Mode, id: &str) -> Option<&'static str> {
    if mode != Mode::Sim && !is_local(id) && (
        (id.starts_with("exp.cam_") && !id.starts_with("exp.cam_pi_") && !matches!(id,
            "exp.cam_apply" | "exp.cam_capture" | "exp.cam_status" | "exp.cam_init" | "exp.cam_buffer_on" | "exp.cam_buffer_off")) ||
        matches!(id,
            "pdu.fault_clear" | "pdu.heartbeat" | "pdu.led_on" | "pdu.led_off" |
            "exp.mlimits_apply" |
            "exp.mlevels_apply" |
            "exp.pc_profile_read" | "exp.u11_init" | "exp.u15_init" | "exp.pc_manual_pump_init" |
            "exp.ir_apply") ) {
        return Some("Unavailable through ICD v1.2");
    }
    unwired(id)
}

/// Selectors and staged values only edit the draft; the matching Set action sends them.
fn is_local(id: &str) -> bool {
    if matches!(id, "exp.flow_channel" | "exp.flow_mode") {
        return true;
    }
    if crate::dose::field(id).is_some() {
        return true;
    }
    if crate::dose::field(id).is_some() {
        return true;
    }
    if crate::controls::sensor_field(id).is_some() {
        return true;
    }
    if let Some((_, field)) = crate::controls::ir_field(id) {
        return matches!(field, "max" | "duty" | "pwm" | "time");
    }
    if crate::sim::pc_field_index(id).is_some() {
        return true;
    }
    matches!(
        id,
        "obc.usb_sel" | "obc.usb_focus" | "obc.usb_exposure"
            | "obc.mipi_sel"
            | "obc.mipi_sensor"
            | "exp.u11_type"
            | "exp.u11_freq"
            | "exp.u11_volt"
            | "exp.u15_ch"
            | "exp.u15_freq"
            | "exp.u15_volt"
            | "exp.mc"
            | "exp.mdir"
            | "exp.msps"
            | "exp.msteps"
            | "exp.mmode"
            | "exp.map_motor"
            | "exp.mmax_sps"
            | "exp.mdrive_pct"
            | "exp.mpwm"
            | "exp.mbank"
            | "exp.mmin"
            | "exp.mmax"
            | "exp.mhome_end"
            | "exp.mmin_level"
            | "exp.mmax_level"
            | "exp.ht_sel"
            | "exp.ht_profile_sel"
            | "exp.ht_duty"
            | "exp.ht_duration"
            | "exp.ht_max_duty"
            | "exp.ht_manual_slew"
            | "exp.ht_max_on"
            | "exp.ht_main_ntc"
            | "exp.ht_sec_ntc"
            | "exp.ht_target"
            | "exp.ht_delta"
            | "exp.ht_cutoff"
            | "exp.ht_timeout"
            | "exp.ht_resume_boot"
            | "exp.ht_slew_up"
            | "exp.ht_slew_down"
            | "exp.ht_kp"
            | "exp.ht_ki"
            | "exp.ht_kd"
            | "exp.ir_sel"
            | "exp.ir_duty"
            | "exp.ir_max_duty"
            | "exp.ir_max_on"
            | "exp.ir_pwm"
            | "exp.cam_sel"
            | "exp.cam_model"
            | "exp.cam_addr"
            | "exp.cam_format"
            | "exp.cam_hz"
            | "exp.cam_emiss"
            | "exp.cam_pi_point"
            | "exp.cam_pi_target"
            | "exp.cam_pi_cutoff"
            | "exp.cam_pi_max"
            | "exp.cam_pi_kp"
            | "exp.cam_pi_ki"
            | "exp.cam_pi_timeout"
            | "exp.cam_pi_slew"
            | "exp.cam_monitor_interval"
            | "exp.cam_x"
            | "exp.cam_y"
            | "exp.cam_delta"
            | "exp.burn_sel"
            | "exp.burn_time"
            | "exp.pc_v1"
            | "exp.pc_v2"
            | "exp.pc_v3"
            | "exp.pc_v4"
            | "exp.pc_pulse"
            | "exp.pc_flow_ch"
            | "exp.pc_log_ms"
            | "exp.pc_route"
            | "exp.pc_route_case"
            | "exp.pc_rv1"
            | "exp.pc_rv2"
            | "exp.pc_rv3"
            | "exp.pc_rv4"
            | "exp.pc_manual_v1"
            | "exp.pc_manual_v2"
            | "exp.pc_manual_v3"
            | "exp.pc_manual_v4"
            | "exp.pc_target"
            | "exp.pc_field"
            | "exp.pc_value"
            | "exp.pc_minflow"
            | "exp.pc_flow_action"
            | "exp.pc_flow_check"
            | "exp.pc_flow_delay"
            | "exp.pc_fail_samples"
            | "exp.pc_case"
            | "exp.pc_ground"
    )
}

fn refresh_after(sub: Sub) -> Vec<Cmd> {
    match sub {
        Sub::Obc => vec![proto::pwr_stat()],
        Sub::Exp => vec![
            proto::pwr_stat(),
            proto::thm_stat(),
            proto::fld_stat(),
            proto::rba_stat(),
            proto::exp_stat(),
        ],
        Sub::Pdu => vec![
            proto::pwr_stat(),
            proto::pdu_vout_get(),
        ],
    }
}

pub fn motor_group_reason(s: &Sim, group: &str) -> Option<&'static str> {
    let required = match group {
        "MANUAL commands" => 0,
        "OPERATION commands" => 1,
        _ => return None,
    };
    let i = s.exp.mc;
    if !s.exp.motor_mode_verified[i] {
        Some("Read mode to confirm MANUAL or OPERATION")
    } else if s.exp.motor_mode[i] != required {
        Some(if required == 0 {
            "Set motor to MANUAL first"
        } else {
            "Set motor to OPERATION first"
        })
    } else {
        None
    }
}

fn motor_command_group(id: &str) -> Option<&'static str> {
    match id {
        "exp.mmove" | "exp.mjog" | "exp.mhome" => Some("MANUAL commands"),
        "exp.mmove_op" | "exp.mhome_op" => Some("OPERATION commands"),
        _ => None,
    }
}

fn idx(id: &str) -> usize {
    id.chars().last().and_then(|c| c.to_digit(10)).unwrap_or(0) as usize
}

fn pc_profile_setting(target: usize, field: u8, value: u32, name: &str, display: String) -> Cmd {
    let mut p = [0u8; 32];
    p[1] = 6;
    p[2] = target as u8;
    p[3] = field;
    p[4..8].copy_from_slice(&value.to_le_bytes());
    let profile = ["global", "test", "replace", "circulation"][target];
    proto::exp_cfg(format!("exp_cfg profile {profile} {name} {display}"), p)
}

fn pc_profile_name_setting(name: &str) -> Cmd {
    let mut p = [0u8; 32];
    p[1] = 6;
    p[3] = 17;
    p[4..4 + name.len()].copy_from_slice(name.as_bytes());
    proto::exp_cfg(format!("exp_cfg profile global name {name}"), p)
}

fn sync_pc_field(exp: &mut crate::sim::Exp, target: usize, index: usize, value: i32) {
    if !crate::sim::pc_field_allowed(target, index) {
        return;
    }
    // pc_profile_show prints minflow/volume to two decimal places, while the
    // command carries three. Keep the exact value confirmed by the set ACK.
    let value = if matches!(index, 1 | 5) {
        exp.pc_applied[target][index]
            .filter(|old| (old - value).abs() <= 5)
            .unwrap_or(value)
    } else {
        value
    };
    exp.pc_applied[target][index] = Some(value);
    if exp.pc_dirty[target][index] {
        exp.pc_dirty[target][index] = exp.pc_fields[target][index] != value;
    } else {
        exp.pc_fields[target][index] = value;
    }
}

/// Control id + action -> flight commands. `Err` explains why nothing is sent.
pub fn plan(s: &mut Sim, id: &str, act: &Act) -> Result<Vec<Cmd>, String> {
    if let Some(reason) = unwired_in(s.live.mode, id) { return Err(reason.into()); }
    let commands = plan_actions(s, id, act)?;
    if commands.iter().any(|c| !c.implemented_in_v12()) {
        return Err("This operation or value is unavailable through ICD v1.2".into());
    }
    Ok(commands)
}

fn plan_actions(s: &mut Sim, id: &str, act: &Act) -> Result<Vec<Cmd>, String> {
    if id.starts_with("exp.flow_") { return s.exp.flows.plan(id); }
    if id.starts_with("obc.dat_") {
        return s.transfer.plan(id);
    }
    if let Some((i, field)) = crate::controls::ir_field(id) {
        let c = s.exp.ir_setup[i];
        return match field {
            "set_all" => Ok(vec![proto::ir_config_all(i, &c)?, proto::thm_stat()]),
            "set_max" | "set_pwm" | "set_time" | "set_duty" =>
                Ok(vec![proto::ir_setting(i, field, &c)?, proto::thm_stat()]),
            "on" => Ok(vec![proto::ir_on(i), proto::thm_stat()]),
            "off" => Ok(vec![proto::ir_manual(i, None)?, proto::thm_stat()]),
            "read" => Ok(vec![proto::thm_cfg_get(), proto::thm_stat()]),
            _ => Err("Unavailable through ICD v1.2".into()),
        };
    }

    if let Some(why) = unwired_in(s.live.mode, id) {
        return Err(why.into());
    }
    if let Some(group) = motor_command_group(id) {
        if let Some(why) = motor_group_reason(s, group) {
            return Err(why.into());
        }
    }
    let on = matches!(act, Act::Bool(true));
    let num = if let Act::Num(v) = act { *v } else { 0 };
    let e = &s.exp;
    let one = |c: Cmd| Ok(vec![c]);
    match id {
        "exp.sensor_get" => one(proto::sen_cfg_get()),
        "exp.sensor_bme_read" => one(proto::sen_stat(false)),
        "exp.sensor_imu_read" => one(proto::sen_stat(true)),
        "exp.sensor_set_bme" => one(proto::sen_cfg_set(&e.sensor_draft, 0)),
        "exp.sensor_set_accel" => one(proto::sen_cfg_set(&e.sensor_draft, 1)),
        "exp.sensor_set_gyro" => one(proto::sen_cfg_set(&e.sensor_draft, 2)),
        "exp.sensor_set_freefall" => one(proto::sen_cfg_set(&e.sensor_draft, 3)),
        "exp.sensor_set_wakeup" => one(proto::sen_cfg_set(&e.sensor_draft, 4)),
        "exp.profile_set" | "exp.cam_pi_set" => Ok(vec![proto::thermal_profile_set(e.cam_sel,&e.camera[e.cam_sel].pi_draft)?,proto::thm_stat()]),
        "exp.profile_start" | "exp.profile_stop" => Ok(vec![proto::thermal_profile_control(e.cam_sel,id=="exp.profile_start"),proto::thm_stat()]),
        "exp.profile_read" => Ok(vec![proto::thermal_profile_get(e.cam_sel),proto::thm_stat()]),
        "exp.cam_pi_start" => Ok(vec![proto::thermal_profile_control(e.cam_sel, true), proto::thm_stat()]),
        "exp.cam_pi_stop" => Ok(vec![proto::thermal_profile_control(e.cam_sel, false), proto::thm_stat()]),
        "exp.cam_pi_status" => one(proto::thm_stat()),
        "obc.ai_efuse" => one(proto::pwr_en(Board::Obc, 0, on, false)),
        "obc.fpga_efuse" => one(proto::pwr_en(Board::Obc, 1, on, false)),
        "obc.usb0" | "obc.usb1" | "obc.usb2" | "obc.usb3" => {
            one(proto::pwr_en(Board::Obc, 2 + idx(id), on, false))
        }
        "exp.cam_apply" => one(proto::ir_camera_config(e.cam_sel, &e.camera[e.cam_sel])),
        "exp.cam_status" => one(proto::uvc_stat()),
        "exp.cam_capture" | "exp.cam_init" | "exp.cam_buffer_on" | "exp.cam_buffer_off" => {
            let action = match id { "exp.cam_capture" => 1, "exp.cam_init" => 2, "exp.cam_buffer_on" => 3, _ => 4 };
            s.live.next_req = s.live.next_req.wrapping_add(1).max(1);
            one(proto::ir_camera_control(e.cam_sel, action, s.live.next_req))
        }
        "obc.mipi_capture" => {
            if s.live.mipi_active() { return Err("A MIPI request is already pending".into()); }
            let board = s.obc.mipi_sel;
            s.live.next_req = s.live.next_req.wrapping_add(1).max(1);
            one(proto::mipi_capture(board as u8 + 1,
                s.obc.mipi_sensor[board] as u8, s.live.next_req))
        }
        "obc.mipi_power" => one(proto::pwr_en(Board::Obc, 6 + s.obc.mipi_sel, on, false)),
        "obc.usb_params_set" => {
            let i = s.obc.usb_sel;
            one(proto::uvc_manual_params(i as u8 + 1, s.obc.usb_exposure[i] as u32, s.obc.usb_focus[i] as u16))
        }
        "obc.led_pwm" => one(proto::uvc_led_pwm(
            s.obc.usb_sel as u8 + 1,
            num.clamp(0, 100) as u8,
        )),
        "obc.reboot" => one(proto::obc_reboot()),
        "exp.reset" => one(proto::exp_reset()),
        "pdu.reset" => one(proto::pdu_reset()),
        "obc.rtc_set" => match act {
            Act::Epoch(epoch) => one(proto::sys_rtc_set(*epoch)),
            _ => Err("UTC time is required".into()),
        },
        "obc.hk_refresh" => Ok(vec![proto::sen_temperature(), proto::pwr_stat(), proto::tm_get()]),
        "obc.capture" => {
            let cam = s.obc.usb_sel;
            if s.live.uvc[cam].is_some() {
                return Err(format!("camera {} is already capturing", cam + 1));
            }
            s.live.next_req = s.live.next_req.wrapping_add(1).max(1);
            let rid = s.live.next_req;
            s.live.uvc[cam] = Some((rid, s.t));
            s.obc.usb_shot[cam] = Shot {
                state: ShotState::Capturing,
                path: String::new(),
                bytes: 0,
                left: 0.0,
                note: format!("request {rid}"),
            };
            one(proto::uvc_capture(cam as u8 + 1, rid))
        }

        "exp.dose_apply" => one(proto::dosing_cfg(1,&e.dose)?),
        "exp.dose_status" => Ok(vec![proto::dosing_cfg(2,&e.dose)?,proto::dosing_cfg(3,&e.dose)?]),
        "exp.dose_stop" => one(proto::dosing_ctl(2,0)),
        "exp.dose_b1" | "exp.dose_b2" | "exp.dose_b3" | "exp.dose_all" => {
            if !e.dose.matches_actual() { return Err("Read or apply Dosing configuration first".into()); }
            let step=match id { "exp.dose_b1"=>1,"exp.dose_b2"=>2,"exp.dose_b3"=>3,_=>0 };
            one(proto::dosing_ctl(1,step))
        }

        // PC experiment: native ICD 02/01 configuration and 02/02 operations.
        "exp.pc_map_apply" => {
            let v = e.pc_valves;
            if v.iter().any(|x| *x > 3) || (0..4).any(|i| (i + 1..4).any(|j| v[i] == v[j])) {
                return Err("V1–V4 must map to four unique channels 0–3".into());
            }
            let mut p = [0u8; 32];
            p[1] = 1;
            for i in 0..4 {
                p[2 + i] = v[i] as u8;
            }
            one(proto::exp_cfg(
                format!("exp_cfg valve map {} {} {} {}", v[0], v[1], v[2], v[3]),
                p,
            ))
        }
        "exp.pc_pulse_apply" => {
            let mut p = [0u8; 32];
            p[1] = 2;
            p[4..8].copy_from_slice(&(e.pc_pulse as u32).to_le_bytes());
            one(proto::exp_cfg(
                format!("exp_cfg valve pulse {}", e.pc_pulse),
                p,
            ))
        }
        "exp.pc_route_apply" => {
            let route = e.pc_route;
            let selection = e.pc_route_case;
            if (1..=3).contains(&route) && selection > 1 {
                return Err("Test, Replace and Circulation routes only have cases A/B".into());
            }
            let mut p = [0u8; 32];
            p[1] = 5;
            p[2] = route as u8;
            p[3] = selection as u8;
            for i in 0..4 {
                if e.pc_route_valves[i] {
                    p[4] |= 1 << i;
                }
            }
            let kind = ["standby", "test", "replace", "circulation", "ground"][route];
            let selection_text = if route == 0 {
                "".to_string()
            } else if route == 4 {
                format!(
                    " {}",
                    ["protein_a", "protein_b", "precip_respol", "precip_rsvb"][selection]
                )
            } else {
                format!(" {}", ["a", "b"][selection])
            };
            let bits = e.pc_route_valves.map(|v| if v { 1 } else { 0 });
            one(proto::exp_cfg(
                format!(
                    "exp_cfg route {kind}{selection_text} {} {} {} {}",
                    bits[0], bits[1], bits[2], bits[3]
                ),
                p,
            ))
        }
        "exp.pc_flow_apply" => {
            let mut p = [0u8; 32];
            p[1] = 3;
            p[4] = e.pc_flow_ch as u8;
            one(proto::exp_cfg(
                format!("exp_cfg flow channel {}", e.pc_flow_ch),
                p,
            ))
        }
        "exp.pc_log_ms_apply" => {
            let mut p = [0u8; 32];
            p[1] = 4;
            p[4..8].copy_from_slice(&(e.pc_log_ms as u32).to_le_bytes());
            one(proto::exp_cfg(
                format!("exp_cfg flow interval {}", e.pc_log_ms),
                p,
            ))
        }
        "exp.pc_flow_policy_apply" => {
            let target = e.pc_target;
            if target == 0 {
                return Err("select Test, Replace or Circulation profile".into());
            }
            if e.pc_state != "STANDBY" {
                return Err("stop PC and confirm STANDBY before changing flow policy".into());
            }
            let i = target - 1;
            let minflow = e.pc_minflow_milli[i];
            let delay = e.pc_flow_delay_ms[i];
            if !(0..=1_000_000).contains(&minflow) || !(0..=1_000_000).contains(&delay) {
                return Err("min flow or grace period is outside the configured range".into());
            }
            let action = e.pc_flow_action[i];
            if action > 2 {
                return Err("invalid low-flow action".into());
            }
            let mut commands = vec![
                pc_profile_setting(
                    target,
                    2,
                    minflow as u32,
                    "minflow",
                    format!("{}.{:03}", minflow / 1000, minflow % 1000),
                ),
                pc_profile_setting(target, 14, delay as u32, "flow_delay", delay.to_string()),
            ];
            if target < 3 {
                let count = e.pc_fail_samples[i];
                if !(1..=100).contains(&count) {
                    return Err("fail samples must be 1–100".into());
                }
                commands.push(pc_profile_setting(
                    target,
                    15,
                    count as u32,
                    "fail_samples",
                    count.to_string(),
                ));
            }
            commands.push(pc_profile_setting(
                target,
                3,
                action as u32,
                "flow_action",
                ["none", "warn", "stop"][action].into(),
            ));
            commands.push(pc_profile_setting(
                target,
                13,
                e.pc_flow_check[i] as u32,
                "flow_check",
                (e.pc_flow_check[i] as u8).to_string(),
            ));
            Ok(commands)
        }
        "exp.pc_profile_apply" => {
            if e.pc_state != "STANDBY" {
                return Err("stop PC and confirm STANDBY before changing profile".into());
            }
            if e.pc_apply_pending != 0 {
                return Err("profile Apply is still in progress".into());
            }
            let target = e.pc_target;
            let mut commands = Vec::new();
            for (i, name) in crate::sim::PC_FIELDS.iter().enumerate() {
                if !crate::sim::pc_field_allowed(target, i) || !e.pc_dirty[target][i] {
                    continue;
                }
                let value = e.pc_fields[target][i];
                let max = if i == 5 { i32::MAX } else { 1_000_000 };
                if !(0..=max).contains(&value)
                    || (i == 14 && !(1..=100).contains(&value))
                    || (i == 3 && !(8..=1_992).contains(&value))
                    || (i == 4 && value > 250)
                    || (i == 5 && value == 0)
                    || (matches!(i, 12 | 15 | 10) && value > 1)
                    || (i == 2 && value > 2)
                {
                    return Err(format!("{name} is outside its allowed range"));
                }
                let display = match i {
                    1 | 5 => format!("{}.{:03}", value / 1000, value % 1000),
                    2 => ["none", "warn", "stop"][value as usize].to_string(),
                    10 => ["time", "volume"][value as usize].to_string(),
                    _ => value.to_string(),
                };
                commands.push(pc_profile_setting(
                    target,
                    (i + 1) as u8,
                    value as u32,
                    name,
                    display,
                ));
            }
            if target == 0 && e.pc_name_dirty {
                let name = &e.pc_name_draft;
                if name.is_empty()
                    || name.len() > 23
                    || !name.bytes().all(|b| (0x21..=0x7e).contains(&b))
                {
                    return Err(
                        "profile name must be 1–23 printable ASCII characters without spaces"
                            .into(),
                    );
                }
                commands.push(pc_profile_name_setting(name));
            }
            if commands.is_empty() {
                return Err("no changed profile fields to apply".into());
            }
            Ok(commands)
        }
        "exp.pc_datalog" | "exp.pc_resume" => {
            let mut p = [0u8; 32];
            p[1] = if id == "exp.pc_datalog" { 10 } else { 7 };
            p[4] = on as u8;
            let text = if id == "exp.pc_datalog" {
                format!("exp_cfg datalog {}", if on { "on" } else { "off" })
            } else {
                format!("exp_cfg resume {}", on as u8)
            };
            one(proto::exp_cfg(text, p))
        }
        "exp.pc_status" => {
            let mut record=[0;32];
            record[1]=12;
            Ok(vec![proto::exp_stat(),proto::exp_cfg("exp_cfg pc status".into(),record)])
        }
        "exp.pc_activate" => one(proto::exp_ctl(1, 0, "exp_ctl activate".into())),
        "exp.pc_deactivate" => one(proto::exp_ctl(2, 0, "exp_ctl deactivate".into())),
        "exp.pc_test" | "exp.pc_replace" | "exp.pc_circulate" => {
            let (op, verb) = match id {
                "exp.pc_test" => (3, "test"),
                "exp.pc_replace" => (4, "replace"),
                _ => (5, "circulation"),
            };
            let choice = e.pc_case as u8;
            one(proto::exp_ctl(
                op,
                choice,
                format!("exp_ctl {verb} {}", ["both", "a", "b"][e.pc_case]),
            ))
        }
        "exp.pc_ground_apply" => {
            let route = ["protein_a", "protein_b", "precip_respol", "precip_rsvb"][e.pc_ground];
            one(proto::exp_ctl(
                6,
                e.pc_ground as u8,
                format!("exp_ctl ground {route}"),
            ))
        }
        "exp.pc_standby" => one(proto::exp_ctl(7, 0, "exp_ctl standby".into())),
        "exp.pc_stop" => one(proto::exp_ctl(8, 0, "exp_ctl stop".into())),
        "exp.pc_reset_error" => one(proto::exp_ctl(9, 0, "exp_ctl reset_error".into())),
        "exp.pc_manual_valves_apply" => {
            if !e.pc_activated || !matches!(e.pc_state.as_str(), "STANDBY" | "ONGROUND") {
                return Err(
                    "activate PC and enter STANDBY/ONGROUND before manual valve control".into(),
                );
            }
            if e.u11.en {
                return Err("stop the pump before changing manual valve directions".into());
            }
            let mask = e
                .pc_manual_valves
                .iter()
                .enumerate()
                .fold(0u8, |bits, (i, &v)| bits | ((v as u8) << i));
            one(proto::fld_valve_mask(mask))
        }
        "exp.pc_manual_pump_freq_set"
        | "exp.pc_manual_pump_volt_set"
        | "exp.pc_manual_pump_on"
        | "exp.pc_manual_pump_off" => {
            if e.pc_activated {
                return Err("deactivate PC before manual U11 control".into());
            }
            if !e.sln {
                return Err("turn on the SLN/HD rail first".into());
            }
            if !e.u11.inited && id != "exp.pc_manual_pump_off" {
                return Err("initialize U11 before manual pump control".into());
            }
            match id {
                "exp.pc_manual_pump_freq_set" => {
                    if !(8..=1992).contains(&e.u11.freq_staged) {
                        return Err("U11 frequency must be 8–1992 Hz".into());
                    }
                    one(proto::fld_pump(1, 2, 0, e.u11.freq_staged as u32))
                }
                "exp.pc_manual_pump_volt_set" => {
                    if !(0..=150).contains(&e.u11.volt_staged) {
                        return Err("U11 voltage must be 0–150 Vpp".into());
                    }
                    one(proto::fld_pump(1, 3, 0, e.u11.volt_staged as u32))
                }
                "exp.pc_manual_pump_on" => one(proto::fld_pump(1, 1, 0, 0)),
                _ => one(proto::fld_pump(1, 0, 0, 0)),
            }
        }
        "exp.pc_manual_pump_status" => one(proto::fld_stat()),
        // EXP rails: pwr_en EXP <output> on|off
        "exp.exp12v" => one(proto::pwr_en(Board::Exp, 0, on, false)),
        "exp.sln" => one(proto::pwr_en(Board::Exp, 1, on, false)),
        "exp.motor" => one(proto::pwr_en(Board::Exp, 2, on, false)),
        "exp.power_all_on" => one(proto::pwr_en_mask(Board::Exp, 7, true, false)),
        "exp.power_all_off" => one(proto::pwr_en_mask(Board::Exp, 7, false, false)),
        "exp.ht_limits_read" => one(proto::thm_cfg_get()),
        "exp.ht_limits_apply" => {
            let p = e.ht_profile[e.ht_sel];
            if p.max_on % 10 != 0 {
                return Err("max ON must be divisible by 10 ms".into());
            }
            one(proto::thm_cfg_set(e.ht_sel as u8, &p))
        }
        "exp.ht_manual_set" => {
            if !e.ht_status_seen[e.ht_sel] {
                return Err("heater profile status unavailable; use Read status first".into());
            }
            if e.ht_phase[e.ht_sel] != 0 {
                return Err(format!(
                    "profile {} owns heater {}; stop the profile before manual control",
                    e.ht_sel, e.ht_sel
                ));
            }
            let p = e.ht_profile[e.ht_sel];
            if p.duty > p.max_duty {
                return Err("manual duty exceeds staged duty limit".into());
            }
            one(proto::thm_ctl(
                e.ht_sel as u8,
                p.duty as u8,
                p.duration as u32,
            ))
        }
        "exp.ht_manual_off" => {
            if !e.ht_status_seen[e.ht_sel] {
                return Err("heater profile status unavailable; use Read status first".into());
            }
            if e.ht_phase[e.ht_sel] != 0 {
                return Err(format!(
                    "profile {} owns heater {}; stop the profile before manual control",
                    e.ht_sel, e.ht_sel
                ));
            }
            one(proto::thm_ctl(e.ht_sel as u8, 0, 0))
        }
        "exp.ht_profile_read" => one(proto::thp_cfg_get(e.ht_sel as u8)),
        "exp.ht_profile_apply" => {
            let p = e.ht_profile[e.ht_sel];
            if p.cutoff <= p.target {
                return Err("cutoff must exceed target".into());
            }
            if p.slew_up < 1 || p.slew_down < 1 {
                return Err("profile slew must be 1..100".into());
            }
            one(proto::thp_cfg_set(e.ht_sel as u8, &p))
        }
        "exp.ht_status" => Ok((0..4).map(|i| proto::thp_en(i, 0)).collect()),
        "exp.ht_toggle0" | "exp.ht_toggle1" | "exp.ht_toggle2" | "exp.ht_toggle3" => {
            let i = id.as_bytes()[id.len() - 1] - b'0';
            if !e.ht_status_seen[i as usize] {
                return Err(format!(
                    "profile {i} status unavailable; use Read status first"
                ));
            }
            if !e.ht_running[i as usize] && !e.exp12v {
                return Err("EXP 12 V is OFF; enable it before starting a heater profile".into());
            }
            if !e.ht_running[i as usize] && !e.ht_configured[i as usize] {
                return Err(format!("profile {i} is not configured on EXP"));
            }
            if !e.ht_running[i as usize]
                && (!e.ht_main_temp[i as usize].is_finite()
                    || !e.ht_sec_temp[i as usize].is_finite())
            {
                return Err(format!("profile {i} NTC readings are unavailable"));
            }
            one(proto::thp_en(
                i,
                if e.ht_running[i as usize] { 2 } else { 1 },
            ))
        }
        "exp.ht_start" => one(proto::thp_en(e.ht_sel as u8, 1)),
        "exp.ht_stop" => one(proto::thp_en(e.ht_sel as u8, 2)),
        "exp.ht_resume" => one(proto::thp_en(e.ht_sel as u8, 3)),
        "exp.heater0" | "exp.heater1" | "exp.heater2" | "exp.heater3" => {
            if !(0..=100).contains(&num) { return Err("Heater duty must be 0–100%".into()); }
            one(proto::thm_ctl(idx(id) as u8, num as u8, 60000))
        }
        "exp.heater_stop" => Ok((0..4).map(|i| proto::thm_ctl(i, 0, 0)).collect()),
        "exp.ir0" | "exp.ir1" => {
            if on {
                let duty = e.ir_setup[idx(id)].duty;
                if !(0..=100).contains(&duty) {
                    return Err("set IR duty on the IR LEDs page first".into());
                }
                one(proto::ir_manual(idx(id), Some(duty))?)
            } else {
                one(proto::ir_manual(idx(id), None)?)
            }
        }
        "exp.ir_start" => one(proto::ir_manual(e.ir_sel, Some(e.ir_setup[e.ir_sel].duty))?),
        "exp.ir_stop" => one(proto::ir_manual(e.ir_sel, None)?),
        "exp.ir_status" => one(proto::thm_stat()),
        "exp.u11_type_set" => one(proto::fld_pump_type(e.u11.ptype_staged == 1)),
        "exp.u11_type_get" => one(proto::fld_stat()),
        "exp.u11_detect" => one(proto::fld_pump_detect(0)),
        "exp.u11_freq_set" => one(proto::fld_pump(1, 2, 0, e.u11.freq_staged as u32)),
        "exp.u11_volt_set" => one(proto::fld_pump(1, 3, 0, e.u11.volt_staged as u32)),
        "exp.u11_en" => one(proto::fld_pump(1, on as u8, 0, 0)),
        "exp.u11_state" => one(proto::fld_stat()),
        // Pump U15
        "exp.u15_detect" => one(proto::fld_pump_detect(1)),
        "exp.u15_freq_set" => one(proto::fld_pump(2, 2, 0, e.u15.freq_staged as u32)),
        "exp.u15_volt_set" => one(proto::fld_pump(
            2,
            3,
            e.u15.ch as u8,
            e.u15.volt_staged as u32,
        )),
        "exp.u15_en" => one(proto::fld_pump(2, on as u8, 0, 0)),
        "exp.u15_state" => one(proto::fld_stat()),
        "exp.burn_apply" => one(proto::burn_time(e.burn_sel, e.burn_setup[e.burn_sel].burn_time_ms)?),
        "exp.burn_arm" => one(proto::burn_control(e.burn_sel, 1)),
        "exp.burn" => one(proto::burn_control(e.burn_sel, 2)),
        "exp.burn_abort" => one(proto::burn_control(e.burn_sel, 6)),
        "exp.burn_status" => Ok(vec![proto::rba_cfg_get(), proto::rba_stat()]),
        // Motors / DRV8910
        "exp.drv_status" => one(proto::rba_stat()),
        "exp.drv_init" => {
            if !s.exp.motor {
                return Err("Turn MOTOR rail ON first".into());
            }
            one(proto::rba_init())
        }
        "exp.drv_fault_clear" => one(proto::rba_clear_faults()),
        "exp.motor_stop_all" => one(proto::rba_stop(None)),
        "exp.mjog" => {
            if e.msps > e.motor_max_sps[e.mc] {
                return Err("jog speed exceeds selected motor's max speed".into());
            }
            one(proto::rba_motion(e.mc, None, e.mdir == 0, e.msps, false)?)
        }
        "exp.mmove" | "exp.mmove_op" => {
            if id == "exp.mmove_op" && !e.motor_limits_verified[e.mc] {
                return Err(
                    "Read settings to confirm MIN/MAX mapping before an OPERATION move".into(),
                );
            }
            if e.msps > e.motor_max_sps[e.mc] {
                return Err("move speed exceeds selected motor's max speed".into());
            }
            let steps = if e.mdir == 1 {
                -e.move_steps[e.mc]
            } else {
                e.move_steps[e.mc]
            };
            one(proto::rba_motion(e.mc, Some(steps), e.mdir == 0, e.msps, id == "exp.mmove_op")?)
        }
        "exp.mstop" | "exp.mstop_op" => one(if e.motors[e.mc].holding {
            proto::rba_stop(Some(e.mc as u8))
        } else {
            proto::rba_stop_hold(e.mc as u8)
        }),
        "exp.mhome" | "exp.mhome_op" => {
            if !e.motor_limits_verified[e.mc] {
                return Err("Read settings to confirm HOME limit mapping".into());
            }
            one(proto::rba_home(e.mc as u8))
        }
        "exp.mmax_apply" => one(proto::rba_cfg_set(e.mc, 1, e.motor_max_sps[e.mc] as u16)),
        "exp.mdrive_apply" => one(proto::rba_cfg_set(e.mc, 2, e.motor_drive_pct[e.mc] as u16)),
        "exp.mpwm_apply" => one(proto::rba_cfg_set(e.mc, 3, [80, 100, 200, 2000][e.motor_pwm[e.mc]])),
        "exp.mmode_apply" => one(proto::rba_cfg_set(e.mc, 4, e.motor_mode_draft[e.mc] as u16)),
        "exp.msettings_read" | "exp.mmode_read" | "exp.mmap_read" => one(proto::rba_cfg_get()),

        // PDU: pwr_en PDU VOUT|TRANS, pwr_adj_cfg set (TYPE 01 / ADDR 02, 03)
        "pdu.vout_en" => one(proto::pwr_en(Board::Pdu, 0, on, false)),
        "pdu.trans_en" => one(proto::pwr_en(Board::Pdu, 1, on, false)),
        "pdu.vout_set" => one(proto::pdu_vout_set(num.clamp(800, 20_000) as u16)),
        _ if id.starts_with("pdu.") => {
            Err("PDU register not exposed by the flight software (only VOUT/TRANS/setpoint)".into())
        }
        _ => Err("not wired to a flight command".into()),
    }
}

#[cfg(test)]
mod pump_type_tests {
    use super::*;

    #[test]
    fn pc_manual_valves_and_pump_use_existing_icd_with_mcu_ownership() {
        let mut sim = Sim::new();
        sim.exp.pc_manual_valves = [1, 0, 1, 0];
        assert!(plan(&mut sim, "exp.pc_manual_valves_apply", &Act::Run).is_err());
        sim.exp.pc_activated = true;
        sim.exp.pc_state = "STANDBY".into();
        let valve = plan(&mut sim, "exp.pc_manual_valves_apply", &Act::Run).unwrap();
        assert_eq!(valve[0].text, "fld_ctl valve mask 5");
        assert_eq!(valve[0].payload, [1, 1, 1, 5, 0, 0, 0, 0]);
        assert!(plan(&mut sim, "exp.pc_manual_pump_on", &Act::Run).is_err());
        sim.exp.pc_activated = false;
        sim.exp.sln = true;
        sim.exp.u11.ptype_configured = true;
        sim.exp.u11.inited = true;
        sim.exp.u11.freq_staged = 240;
        assert_eq!(
            plan(&mut sim, "exp.pc_manual_pump_freq_set", &Act::Run).unwrap()[0].text,
            "fld_ctl pump u11 frequency 240"
        );
        assert_eq!(
            plan(&mut sim, "exp.pc_manual_pump_on", &Act::Run).unwrap()[0].text,
            "fld_ctl pump u11 on"
        );
        let pump = proto::fld_pump(1, 1, 0, 0);
        let reply = Reply {
            ack: 1,
            code: 0x17,
            payload: 42u32.to_le_bytes().to_vec(),
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 0,
        };
        decode(&mut sim, &pump, &reply);
        assert!(sim.live.pump_req.is_none());
    }

    #[test]
    fn fld_status_updates_valves_without_overwriting_manual_draft() {
        let mut sim = Sim::new();
        let cmd = proto::fld_stat();
        let mut payload = vec![0; 16];
        payload[0] = 0b1010;
        payload[1] = 0x0f;
        let reply = |payload: Vec<u8>| Reply {
            ack: 1,
            code: 0x18,
            payload,
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 0,
        };
        decode(&mut sim, &cmd, &reply(payload.clone()));
        assert_eq!(sim.exp.pc_manual_valves, [0, 1, 0, 1]);
        sim.exp.pc_manual_valves[0] = 1;
        sim.exp.pc_manual_edited = true;
        decode(&mut sim, &cmd, &reply(payload.clone()));
        assert_eq!(sim.exp.pc_manual_valves, [1, 1, 0, 1]);
        payload[0] = 0b1011;
        decode(&mut sim, &cmd, &reply(payload));
        assert!(!sim.exp.pc_manual_edited);
    }

    #[test]
    fn fld_status_distinguishes_unconfigured_low_and_high_driver() {
        let mut sim = Sim::new();
        let cmd = proto::fld_stat();
        for (wire_type, configured, selected) in [(0, false, 0), (1, true, 0), (2, true, 1)] {
            let mut payload = vec![0; 16];
            payload[3] = wire_type;
            let reply = Reply {
                ack: 1,
                code: 0x18,
                payload,
                text: String::new(),
                ok: true,
                tx: String::new(),
                rx: String::new(),
                ms: 0,
            };
            decode(&mut sim, &cmd, &reply);
            assert_eq!(sim.exp.u11.ptype_configured, configured);
            assert_eq!(sim.exp.u11.ptype, selected);
        }
    }

    #[test]
    fn simulated_pc_requires_pump_type_before_activation() {
        let mut sim = Sim::new();
        sim.run("exp.pc_activate");
        assert!(!sim.exp.pc_activated);
        sim.run("exp.u11_type_set");
        sim.run("exp.pc_activate");
        assert!(sim.exp.pc_activated);
    }
}

#[cfg(test)]
mod rtc_tests {
    use super::*;

    #[test]
    fn manual_usb_params_are_staged_per_camera_and_use_one_request() {
        for mode in [Mode::Console, Mode::Rs422] {
            let mut sim = Sim::new();
            sim.live.mode = mode;
            sim.obc.usb_sel = 2;
            sim.set_num("obc.usb_exposure", 5000);
            sim.set_num("obc.usb_focus", 1023);
            assert_eq!(sim.obc.usb_exposure, [157, 157, 5000, 157]);
            assert_eq!(sim.obc.usb_focus, [330, 330, 1023, 330]);
            assert_eq!(sim.obc.usb_params_actual[2], None);
            let commands = plan(&mut sim, "obc.usb_params_set", &Act::Run).unwrap();
            assert_eq!(commands.len(), 1);
            let c = &commands[0];
            assert_eq!(c.text, "uvc_cfg usb 3 set exposure manual exposure_time 5000 autofocus off focus 1023");
            assert_eq!(&c.payload[..6], &[1,3,0,1,0xb0,1]);
            assert_eq!(&c.payload[16..21], &[1,0x88,0x13,0,0]);
            assert_eq!(&c.payload[23..26], &[0,0xff,3]);
        }
    }

    #[test]
    fn set_time_sends_entered_utc_epoch() {
        let mut sim = Sim::new();
        let epoch = crate::sim::parse_utc("2024-02-29 12:34:56").unwrap();
        let commands = plan(&mut sim, "obc.rtc_set", &Act::Epoch(epoch)).unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].text, format!("sys_rtc_cfg rtc set {epoch}"));
        assert_eq!(commands[0].payload, [&[1,1,0,0][..], &epoch.to_le_bytes()].concat());
    }

    #[test]
    fn camera_helpers_use_console_and_record_saved_png_path() {
        let mut sim = Sim::new();
        sim.live.mode = Mode::Console;
        sim.obc.mipi_sel = 1;
        sim.obc.mipi_sensor[1] = 3;
        let led = plan(&mut sim, "obc.led_pwm", &Act::Num(40)).unwrap();
        assert_eq!(led[0].text, "uvc_cfg 1 set led_pwm 40");
        assert_eq!((led[0].ty, led[0].addr), (1, 0x10));
        assert_eq!(led[0].payload[31], 40);
        sim.live.mode = Mode::Rs422;
        assert!(unwired_in(Mode::Rs422, "obc.led_pwm").is_none());
        assert_eq!(
            plan(&mut sim, "obc.led_pwm", &Act::Num(40)).unwrap()[0].payload,
            led[0].payload
        );
        sim.live.mode = Mode::Console;
        for mode in [Mode::Console, Mode::Rs422] {
            sim.live.mode = mode;
            let commands = plan(&mut sim, "obc.mipi_capture", &Act::Run).unwrap();
            assert_eq!(commands.len(), 1);
            assert_eq!((commands[0].ty, commands[0].addr), (1, 0x11));
            assert_eq!(commands[0].payload[..4], [2, 2, 3, 1]);
        }
        assert_ne!(sim.obc.mipi_shot.state, ShotState::Capturing);
    }
}

// ── Incoming ──────────────────────────────────────────────────────────────────

fn first_line(s: &str) -> String {
    s.lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(110)
        .collect()
}

fn heater_applied(text: &str, channel: usize) -> Option<u8> {
    let marker = format!("Heater[{channel}] Duty = ");
    let rest = text.split_once(&marker)?.1;
    let value = rest.split_once('%')?.0.parse::<u8>().ok()?;
    (value <= 100).then_some(value)
}

fn exp_power_intent(command: &Cmd) -> Option<(u16, u16, bool)> {
    if (command.ty, command.addr) != (1, 3) { return None; }
    let word = u16::from_le_bytes(command.payload.as_slice().try_into().ok()?);
    if word & !(0x0700 | 0x2000 | 0x4000) != 0 { return None; }
    let select = (word >> 8) & 7;
    if select == 0 { return None; }
    Some((select, if word & 0x2000 != 0 { select } else { 0 }, word & 0x4000 != 0))
}

pub(crate) fn note_exp_power_intent(s: &mut Sim, command: &Cmd) {
    if let Some(intent) = exp_power_intent(command) {
        s.live.power_generation = s.live.power_generation.wrapping_add(1);
        s.live.power_intent = Some(intent);
        s.live.power_owner_check = None;
        s.exp.power_off_request = None;
    }
}

fn inspect_exp_power_off(s: &mut Sim, command: &Cmd, why: &Why, r: &Reply) {
    let Why::Action(id) = why else {
        return;
    };
    if let Some(tag) = id.strip_prefix("exp.power_owner_check:") {
        if command.text != "exp_run power_all_get" || (command.ty, command.addr) != (2, 0x0c) {
            return;
        }
        let Some((generation, mask)) = s.live.power_owner_check else {
            return;
        };
        if tag != format!("{generation}:{mask}") || generation != s.live.power_generation {
            return;
        }
        s.live.power_owner_check = None;
        if r.is_err() || !r.ok {
            return;
        }
        let Some((0, text)) = proto::dec_exp_text(&r.payload) else {
            return;
        };
        let mut owned = 0;
        for (bit, name) in [(1, "12V_EXP"), (2, "SLN HD"), (4, "MOTOR")] {
            if mask & bit == 0 {
                continue;
            }
            let prefix = format!("Power {name} requested=");
            let Some(start) = text.find(&prefix) else {
                continue;
            };
            let section = &text[start..];
            let first = section.lines().next().unwrap_or("");
            // Never borrow owners from another rail or offer force for a
            // transport/readback failure. Require an actual owner refusal.
            let rest = &section[first.len()..];
            let end = rest.find("Power ").unwrap_or(rest.len());
            if status_word(first, "requested") == Some("ON")
                && status_word(first, "last") == Some("REFUSED")
                && status_u32(&rest[..end], "owners").is_some_and(|n| n > 0)
            {
                owned |= bit;
            }
        }
        if owned != 0 {
            s.exp.power_off_request = Some(crate::sim::PowerOffRequest {
                mask: owned,
                confirm_selected: false,
            });
            s.log(
                Sub::Exp,
                Level::Warn,
                "Rail is owned. Select CANCEL or FORCE OFF.",
            );
        } else {
            s.log(
                Sub::Exp,
                Level::Warn,
                "Owner refusal not confirmed; Force OFF was not offered",
            );
        }
        return;
    }
    let Some(intent @ (select, 0, false)) = exp_power_intent(command) else {
        return;
    };
    // A native refusal carries only ERR DATA. Verify each selected rail before offering force.
    if s.live.power_intent != Some(intent) || !r.is_err() || r.code != 1
        || s.live.power_owner_check.is_some() || s.exp.power_off_request.is_some() {
        return;
    }
    if s.live.mode != Mode::Sim {
        s.log(Sub::Exp, Level::Warn, "Power OFF refused; ICD status does not identify rail owners");
        return;
    }
    let blocked = select;
    let generation = s.live.power_generation;
    s.live.power_owner_check = Some((generation, blocked));
    s.live.send(
        proto::exp_run("power_all_get"),
        Why::Action(format!("exp.power_owner_check:{generation}:{blocked}")),
    );
}

fn status_value(line: &str, key: &str) -> Option<i32> {
    let prefix = format!("{key}=");
    line.split_whitespace()
        .find_map(|part| part.strip_prefix(&prefix)?.parse().ok())
}

fn status_u32(line: &str, key: &str) -> Option<u32> {
    let prefix = format!("{key}=");
    line.split_whitespace()
        .find_map(|part| part.strip_prefix(&prefix)?.parse().ok())
}

fn status_word<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");
    line.split_whitespace()
        .find_map(|part| part.strip_prefix(&prefix))
}

fn apply_ir_pi_reply(s: &mut Sim, command: &str, text: &str) {
    if !command.starts_with("exp_run ir_pi_cfg ") && !command.starts_with("exp_run ir_temp_status ")
    {
        return;
    }
    let channel = command
        .split_whitespace()
        .nth(2)
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|v| *v < 2);
    let Some(channel) = channel else {
        return;
    };
    for line in text.lines() {
        if status_u32(line, "channel") != Some(channel as u32) {
            continue;
        }
        if line.starts_with("IR_PI_CONFIG ") {
            let Some(target) = status_value(line, "target_cC") else {
                continue;
            };
            let a = s.exp.camera[channel]
                .pi_status
                .get_or_insert_with(Default::default);
            a.configured = status_u32(line, "configured") == Some(1);
            let new_x = status_value(line, "x").unwrap_or(0);
            let new_y = status_value(line, "y").unwrap_or(0);
            if a.x != new_x || a.y != new_y {
                a.reference = None;
            }
            a.x = new_x;
            a.y = new_y;
            a.point_feedback = status_word(line, "feedback") == Some("MONITOR_POINT")
                && (0..32).contains(&a.x)
                && (0..24).contains(&a.y);
            a.target_centi = target;
            a.cutoff_centi = status_value(line, "cutoff_cC").unwrap_or(0);
            a.max_duty = status_value(line, "max_pct").unwrap_or(0);
            a.kp = status_value(line, "kp_milli").unwrap_or(0);
            a.ki = status_value(line, "ki_milli").unwrap_or(0);
            a.timeout_ms = status_u32(line, "timeout_ms").unwrap_or(0);
            a.slew = status_value(line, "slew_pct_s").unwrap_or(0);
        } else if line.starts_with("IR_PI_SAMPLE ") {
            let Some(phase) = status_u32(line, "phase").filter(|v| *v <= 4) else {
                continue;
            };
            let a = s.exp.camera[channel]
                .pi_status
                .get_or_insert_with(Default::default);
            a.phase = phase as u8;
            a.reason = status_word(line, "reason").unwrap_or("UNKNOWN").into();
            if a.reason == "LED_ERROR" {
                if let Some(cause) = status_word(line, "ir_reason").filter(|v| *v != "NONE") {
                    a.reason = cause.into();
                }
            }
            a.reference = if status_u32(line, "valid") == Some(1) {
                status_value(line, "point_cC")
            } else {
                None
            };
            a.minimum = if status_u32(line, "valid") == Some(1) {
                status_value(line, "min_cC")
            } else {
                None
            };
            a.maximum = if status_u32(line, "valid") == Some(1) {
                status_value(line, "max_cC")
            } else {
                None
            };
            a.monitor_seq = status_u32(line, "monitor_seq").unwrap_or(0);
            a.requested = status_u32(line, "requested_pct").unwrap_or(0).min(100) as u8;
            a.applied = status_u32(line, "applied_pct").unwrap_or(0).min(100) as u8;
            s.exp.camera[channel].pi_watch = matches!(phase, 1..=3);
        }
    }
}

fn apply_camera_reply(s: &mut Sim, command: &str, text: &str) {
    for line in text.lines() {
        if let Some(i) = status_u32(line, "buffer").filter(|v| *v < 2) {
            let value = if line.contains(" ENABLED ") {
                Some(true)
            } else if line.contains(" DISABLED ") {
                Some(false)
            } else {
                None
            };
            s.exp.camera[i as usize].buffer_enabled = value;
        }
    }
    let mut words = command.split_whitespace();
    if words.next() != Some("exp_run") {
        return;
    }
    let op = words.next().unwrap_or("");
    let Some(camera) = words
        .next()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|v| *v < 2)
    else {
        return;
    };
    if matches!(
        op,
        "camera_capture" | "camera_init" | "camera_detect" | "camera_address_set" | "camera_point"
    ) {
        if let Some(line) = text.lines().find(|line| line.starts_with("CAMERA camera=")) {
            if let Some(result) = status_word(line, "result") {
                s.exp.camera[camera].result = result.into();
                if op == "camera_point" && result == "QUEUED" {
                    s.exp.camera[camera].point_request_id =
                        status_u32(line, "request").unwrap_or(0);
                }
                if result != "QUEUED" {
                    s.live.cam_wait[camera] = None;
                }
            }
        }
    } else if op == "camera_monitor_period" {
        if let Some(line) = text
            .lines()
            .find(|l| l.starts_with("CAMERA_MONITOR_CONFIG "))
        {
            if status_u32(line, "camera") == Some(camera as u32)
                && status_word(line, "result") == Some("OK")
            {
                s.exp.camera[camera].monitor_period_ms =
                    status_u32(line, "period_ms").filter(|ms| (1000..=3_600_000).contains(ms));
            }
        }
    } else if op == "camera_monitor" {
        if let Some(line) = text
            .lines()
            .find(|l| l.starts_with("CAMERA_MONITOR_CONTROL "))
        {
            if status_u32(line, "camera") == Some(camera as u32)
                && status_word(line, "result") == Some("OK")
            {
                s.exp.camera[camera].monitor_enabled =
                    status_value(line, "enabled").map(|v| v != 0);
                s.exp.camera[camera].monitor_running = status_value(line, "running") == Some(1);
            }
        }
    } else if op == "camera_config" {
        if text.lines().any(|line| line.trim() == "OK") {
            s.exp.camera[camera].initialized = false;
            s.exp.camera[camera].result = "configured; initialize".into();
            s.exp.camera[camera].confirmed = false;
        }
    } else if op == "camera_status" {
        if let Some(address_line) = text
            .lines()
            .find(|line| line.starts_with("CAMERA address "))
        {
            s.exp.camera[camera].address_restart_required =
                status_value(address_line, "restart_required") == Some(1);
        }
        let Some(line) = text.lines().find(|line| line.starts_with("CAMERA camera=")) else {
            return;
        };
        let c = &mut s.exp.camera[camera];
        if let (Some(model), Some(address), Some(format), Some(hz)) = (
            status_word(line, "model"),
            status_word(line, "address"),
            status_word(line, "format"),
            status_u32(line, "hz"),
        ) {
            c.actual_model = usize::from(model == "MLX90642");
            c.actual_address = i32::from_str_radix(address.trim_start_matches("0x"), 16)
                .unwrap_or(c.actual_address);
            c.actual_format = usize::from(format == "float32");
            c.actual_hz = hz as i32;
            c.confirmed = true;
        }
        if let Some(v) = status_value(line, "emissivity_milli") {
            c.actual_emissivity = Some(v);
        }
        if status_u32(line, "op") == Some(2) {
            c.image_result = status_word(line, "result").map(str::to_owned);
        }
        if let Some(v) = status_value(line, "initialized") {
            c.initialized = v != 0;
        }
        if let Some(v) = status_value(line, "data_exist") {
            c.data_exist = v != 0;
        }
        if let Some(v) = status_u32(line, "request") {
            c.request_id = v;
        }
        if let Some(v) = status_u32(line, "object") {
            if c.object_id != v {
                c.saved_file = None;
            }
            c.object_id = v;
        }
        let monitor_line = text.lines().find(|l| {
            l.starts_with("CAMERA_MONITOR ") && status_u32(l, "camera") == Some(camera as u32)
        });
        if let Some(ms) = monitor_line
            .and_then(|l| status_u32(l, "period_ms"))
            .filter(|ms| (1000..=3_600_000).contains(ms))
        {
            c.monitor_period_ms = Some(ms);
        }
        c.monitor_enabled = monitor_line
            .and_then(|l| status_value(l, "enabled"))
            .map(|v| v != 0);
        c.monitor_running = monitor_line.and_then(|l| status_value(l, "running")) == Some(1);
        c.monitor = text
            .lines()
            .find(|l| l.starts_with("CAMERA_MONITOR "))
            .and_then(|l| {
                if status_u32(l, "camera") != Some(camera as u32) {
                    return None;
                }
                let x = status_u32(l, "x")?;
                let y = status_u32(l, "y")?;
                if x >= 32 || y >= 24 {
                    return None;
                }
                Some(crate::sim::CameraMonitor {
                    point: if status_u32(l, "point_valid") == Some(1) {
                        status_value(l, "point_cC")
                            .zip(status_u32(l, "point_x"))
                            .zip(status_u32(l, "point_y"))
                            .filter(|((t, x), y)| {
                                *x < 32 && *y < 24 && (-32768..=32767).contains(t)
                            })
                            .map(|((t, x), y)| (t, x as u8, y as u8))
                    } else {
                        None
                    },
                    minimum: status_value(l, "min_cC")
                        .zip(status_u32(l, "min_x"))
                        .zip(status_u32(l, "min_y"))
                        .filter(|((t, x), y)| {
                            *x < 32
                                && *y < 24
                                && (-32768..=32767).contains(t)
                                && status_value(l, "max_cC").is_some_and(|max| *t <= max)
                        })
                        .map(|((t, x), y)| (t, x as u8, y as u8)),
                    valid: status_value(l, "valid")? == 1,
                    error: status_value(l, "error")?,
                    sequence: status_u32(l, "seq")?,
                    max_centi: status_value(l, "max_cC")?,
                    mean_centi: status_value(l, "mean_cC")?,
                    x: x as u8,
                    y: y as u8,
                })
            });
        if let Some(stats) = text.lines().find(|l| {
            l.starts_with("CAMERA_STATS ")
                && status_u32(l, "camera") == Some(camera as u32)
                && status_value(l, "valid") == Some(1)
        }) {
            if let (Some(max), Some(mean), Some(x), Some(y)) = (
                status_value(stats, "max_cC"),
                status_value(stats, "mean_cC"),
                status_u32(stats, "x"),
                status_u32(stats, "y"),
            ) {
                if x < 32 && y < 24 {
                    c.peak = Some((max, x as u8, y as u8));
                    c.frame_mean_centi = Some(mean);
                }
            }
        }
        if let Some(point) = text.lines().find(|l| {
            l.starts_with("CAMERA_POINT ")
                && status_u32(l, "camera") == Some(camera as u32)
                && status_value(l, "valid") == Some(1)
        }) {
            if let (Some(id), Some(x), Some(y), Some(delta), Some(center), Some(max), Some(mean)) = (
                status_u32(point, "request"),
                status_value(point, "x"),
                status_value(point, "y"),
                status_value(point, "delta"),
                status_value(point, "center_cC"),
                status_value(point, "max_cC"),
                status_value(point, "mean_cC"),
            ) {
                if id > 0
                    && (c.point_request_id == 0 || c.point_request_id == id)
                    && (0..32).contains(&x)
                    && (0..24).contains(&y)
                    && (0..32).contains(&delta)
                {
                    c.point_request_id = id;
                    c.point_coords = Some((x, y, delta));
                    c.temp_centi = Some(center);
                    c.point_max_centi = Some(max);
                    c.mean_centi = Some(mean);
                    c.sample_ms = status_u32(point, "sample_ms").unwrap_or(0);
                }
            }
        }
        if let Some(v) = status_word(line, "result") {
            c.result = v.into();
            if !matches!(v, "QUEUED" | "RUNNING") {
                s.live.cam_wait[camera] = None;
                if v != "OK" {
                    s.live.cam_download_wait[camera] = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod ir_camera_tests {
    use super::*;

    #[test]
    fn monitor_samples_are_separate_and_missing_or_invalid_replies_clear_them() {
        let mut s = Sim::new();
        s.t = 20.0;
        let base = "CAMERA camera=0 initialized=1 request=9 op=2 result=OK object=7\nCAMERA_STATS camera=0 request=9 valid=1 max_cC=3000 mean_cC=2600 x=31 y=23 sample_ms=100\n";
        let monitor = "CAMERA_MONITOR camera=0 valid=1 running=0 seq=5 max_cC=3250 mean_cC=2510 x=10 y=12 sample_ms=18000 age_ms=2000 error=0 period_ms=2000";
        apply_camera_reply(
            &mut s,
            "exp_run camera_status 0",
            &format!("{base}{monitor}"),
        );
        let m = s.exp.camera[0].monitor.as_ref().unwrap();
        assert!(m.valid);
        assert_eq!((m.max_centi, m.mean_centi, m.x, m.y), (3250, 2510, 10, 12));
        assert_eq!(m.sequence, 5);
        assert_eq!(s.exp.camera[0].peak, Some((3000, 31, 23)));
        assert_eq!(s.exp.camera[0].object_id, 7);
        apply_camera_reply(
            &mut s,
            "exp_run camera_status 0",
            &format!(
                "{base}{}",
                monitor
                    .replace("valid=1", "valid=0")
                    .replace("error=0", "error=-12")
            ),
        );
        let m = s.exp.camera[0].monitor.as_ref().unwrap();
        assert!(!m.valid);
        assert_eq!(m.error, -12);
        apply_camera_reply(
            &mut s,
            "exp_run camera_status 0",
            &format!("{base}{}", monitor.replace("x=10", "x=32")),
        );
        assert!(s.exp.camera[0].monitor.is_none());
        apply_camera_reply(&mut s, "exp_run camera_status 0", base); // old firmware
        assert!(s.exp.camera[0].monitor.is_none());
    }

    #[test]
    fn monitor_minimum_comes_from_matching_frame_and_valid_coordinates() {
        let mut s = Sim::new();
        let base="CAMERA camera=1 initialized=1 result=OK\nCAMERA_MONITOR camera=1 valid=1 running=0 enabled=1 seq=7 max_cC=4100 mean_cC=1400 x=31 y=0 error=0 period_ms=10000";
        apply_camera_reply(
            &mut s,
            "exp_run camera_status 1",
            &format!("{base} min_cC=-1300 min_x=0 min_y=23"),
        );
        let m = s.exp.camera[1].monitor.as_ref().unwrap();
        assert_eq!(m.minimum, Some((-1300, 0, 23)));
        assert_eq!(m.sequence, 7);
        assert!(s.exp.camera[0].monitor.is_none());
        for fields in [
            "",
            " min_cC=-1300 min_x=32 min_y=23",
            " min_cC=-1300 min_x=0 min_y=24",
            " min_cC=4200 min_x=0 min_y=0",
            " min_cC=-1300 min_x=0",
        ] {
            apply_camera_reply(
                &mut s,
                "exp_run camera_status 1",
                &format!("{base}{fields}"),
            );
            assert_eq!(s.exp.camera[1].monitor.as_ref().unwrap().minimum, None);
        }
    }

    #[test]
    fn v12_rejects_cam_monitor_interval_set() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            for id in ["exp.cam_monitor_interval_set"] {
                assert!(unwired_in(mode, id).is_some(), "{id}");
                assert!(plan(&mut s, id, &Act::Run).is_err());
                assert_eq!(s.live.pending, 0);
            }
        }
    }

    #[test]
    fn v12_rejects_cam_monitor_start() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            for id in ["exp.cam_monitor_start", "exp.cam_monitor_stop"] {
                assert!(unwired_in(mode, id).is_some(), "{id}");
                assert!(plan(&mut s, id, &Act::Run).is_err());
                assert_eq!(s.live.pending, 0);
            }
        }
    }

    #[test]
    fn fresh_point_result_is_distinct_from_frame_statistics_and_saved_image() {
        let mut s = Sim::new();
        apply_camera_reply(&mut s, "exp_run camera_status 0",
            "CAMERA camera=0 initialized=1 request=9 op=2 result=OK object=7\nCAMERA_STATS camera=0 request=9 valid=1 max_cC=3000 mean_cC=2600 x=31 y=23 sample_ms=100");
        s.exp.camera[0].x = 10;
        s.exp.camera[0].y = 10;
        s.exp.camera[0].delta = 2;
        assert!(plan(&mut s, "exp.cam_temp", &Act::Run).is_err());
        apply_camera_reply(&mut s, "exp_run camera_point 0 10 10 2", "CAMERA camera=0 request=10 result=QUEUED");
        assert_eq!(s.exp.camera[0].point_request_id, 10);
        apply_camera_reply(&mut s, "exp_run camera_status 0",
            "CAMERA camera=0 initialized=1 request=10 op=5 result=OK object=7\nCAMERA_STATS camera=0 valid=1 request=10 max_cC=3100 mean_cC=2700 x=31 y=0 sample_ms=200\nCAMERA_POINT camera=0 request=10 valid=1 x=10 y=10 delta=2 center_cC=2400 max_cC=2800 mean_cC=2500 sample_ms=200 error=0");
        let c = &s.exp.camera[0];
        assert_eq!(c.temp_centi, Some(2400));
        assert_eq!(c.point_max_centi, Some(2800));
        assert_eq!(c.mean_centi, Some(2500));
        assert_eq!(c.frame_mean_centi, Some(2700));
        assert_eq!(c.peak, Some((3100, 31, 0)));
        assert_eq!(c.point_coords, Some((10, 10, 2)));
        assert_eq!(c.object_id, 7);
        // A late result from an older measurement cannot replace request 10.
        apply_camera_reply(&mut s, "exp_run camera_status 0",
            "CAMERA camera=0 initialized=1 request=10 op=5 result=OK object=7\nCAMERA_POINT camera=0 request=9 valid=1 x=0 y=0 delta=0 center_cC=1111 max_cC=1111 mean_cC=1111 sample_ms=100 error=0");
        assert_eq!(s.exp.camera[0].temp_centi, Some(2400));
    }

    #[test]
    fn saved_camera_name_requires_matching_boot_object_and_source() {
        let mut s = Sim::new();
        s.exp.camera[1].object_id = 17;
        s.exp.camera[1].result = "OK".into();
        let saved = br#"{"table":6,"fresh":true,"data":{"boot_id":9},"download":{"boot_id":9,"object_id":17,"type":3,"source":1,"file":"images/exp/EXP_C1_B00000009_O00000011_E2.bin"}}"#;
        apply_inventory_snapshot(&mut s, saved).unwrap();
        assert_eq!(
            s.exp.camera[1].saved_file.as_deref(),
            Some("images/exp/EXP_C1_B00000009_O00000011_E2.bin")
        );
        s.exp.camera[1].saved_file = None;
        let wrong_boot = br#"{"table":6,"fresh":true,"data":{"boot_id":10},"download":{"boot_id":9,"object_id":17,"type":3,"source":1,"file":"images/exp/old.bin"}}"#;
        apply_inventory_snapshot(&mut s, wrong_boot).unwrap();
        assert!(s.exp.camera[1].saved_file.is_none());
    }

    #[test]
    fn v12_rejects_unsupported_camera_actions() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            for id in ["exp.cam_address_set", "exp.cam_temp"] {
                assert!(unwired_in(mode, id).is_some(), "{id}");
                assert!(plan(&mut s, id, &Act::Run).is_err());
                assert_eq!(s.live.pending, 0);
            }
        }
    }

    #[test]
    fn camera_reply_tracks_async_capture_and_temperature() {
        let mut s = Sim::new();
        s.live.cam_wait[0] = Some(1.0);
        apply_camera_reply(&mut s, "exp_run camera_status 0",
            "CAMERA camera=0 model=MLX90642 address=0x66 format=float32 hz=8 emissivity_milli=1000 initialized=1 data_exist=1 request=41 op=2 result=OK error=0 object=9 seq=41\nCAMERA address camera=0 requested=0x66 restart_required=1 verified=1\nCAMERA buffer=0 ENABLED result=0");
        assert_eq!(s.exp.camera[0].object_id, 9);
        assert!(s.exp.camera[0].confirmed);
        assert_eq!(s.exp.camera[0].actual_address, 0x66);
        assert!(s.exp.camera[0].address_restart_required);
        assert_eq!(s.exp.camera[0].buffer_enabled, Some(true));
        assert!(s.live.cam_wait[0].is_none());
        apply_camera_reply(
            &mut s,
            "exp_run camera_point 0 0 0 0",
            "CAMERA camera=0 request=42 result=QUEUED",
        );
        apply_camera_reply(&mut s, "exp_run camera_status 0",
            "CAMERA camera=0 initialized=1 request=42 op=5 result=OK object=9\nCAMERA_POINT camera=0 request=42 valid=1 x=0 y=0 delta=0 center_cC=2534 max_cC=2534 mean_cC=2534 sample_ms=4294967294 error=0");
        assert_eq!(s.exp.camera[0].temp_centi, Some(2534));
        assert_eq!(s.exp.camera[0].sample_ms, 4294967294);
    }
}

fn apply_exp_config_status(s: &mut Sim, command: &str, payload: &[u8]) {
    s.exp.dose.receive(command, payload, s.t);
    let Some((0, text)) = proto::dec_exp_text(payload) else {
        return;
    };
    if command == "exp_run ir_status" {
        for line in text.lines() {
            let line = line.trim();
            let Some(channel) = line
                .strip_prefix("IR")
                .and_then(|rest| rest.chars().next())
                .and_then(|c| c.to_digit(10))
                .filter(|&n| n < 2)
            else {
                continue;
            };
            let i = channel as usize;
            if let Some((field, wanted)) = s.exp.ir_set_pending[i] {
                if status_value(line, field) == Some(wanted) {
                    s.exp.ir_set_pending[i] = None;
                    s.exp.ir_config_pending[i] = None;
                }
            }
            let max_duty = status_value(line, "max_duty_pct");
            let max_on = status_value(line, "on_ms");
            let pwm = status_value(line, "pwm_hz");
            if s.exp.ir_config_pending[i].is_some() {
                let wanted = s.exp.ir_setup[i];
                if max_duty == Some(wanted.max_duty)
                    && max_on == Some(wanted.on_ms)
                    && pwm == Some(wanted.pwm_hz)
                {
                    s.exp.ir_config_pending[i] = None;
                    s.exp.ir_configured[i] = true;
                    s.log(
                        Sub::Exp,
                        Level::Ok,
                        format!("IR {i} limits confirmed by MCU"),
                    );
                }
            }
            if let (Some(max_duty), Some(on_ms), Some(pwm_hz), Some(duty)) =
                (max_duty, max_on, pwm, status_value(line, "set_duty_pct"))
            {
                s.exp.ir_applied[i] = Some(crate::sim::IrSetup {
                    max_duty,
                    on_ms,
                    pwm_hz,
                    duty,
                });
                if s.exp.ir_config_pending[i].is_none() {
                    s.exp.ir_configured[i] = true;
                }
            }
            if let Some(v) = status_value(line, "duty_pct") {
                s.exp.ir[i] = v > 0;
                s.exp.ir_actual_duty[i] = v;
            }
            s.exp.ir_status_seen[i] = true;
        }

    }
}

fn apply_motor_settings(s: &mut Sim, command: &str, text: &str) {
    let Some(motor) = command
        .split_whitespace()
        .nth(2)
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&i| i < 2)
    else {
        return;
    };
    if command.starts_with("exp_run motor5_cfg_get ") {
        for line in text.lines() {
            if line.trim().starts_with(&format!("MOTOR{motor} ")) {
                if let Some(mode) = status_word(line, "mode") {
                    if let Some(index) = ["MANUAL", "OPERATION"]
                        .iter()
                        .position(|&name| name == mode)
                    {
                        if !s.exp.motor_mode_verified[motor] {
                            s.exp.motor_mode_draft[motor] = index;
                        }
                        s.exp.motor_mode[motor] = index;
                        s.exp.motor_mode_verified[motor] = true;
                    }
                }
            }
            if let Some(speed) = status_value(line, "max_speed_sps") {
                s.exp.motor_max_sps[motor] = speed as i32;
            }
            if let Some(duty) = status_value(line, "drive_pct") {
                s.exp.motor_drive_applied_pct[motor] = duty;
                if !s.exp.motor_drive_dirty[motor] || s.exp.motor_drive_pct[motor] == duty {
                    s.exp.motor_drive_pct[motor] = duty;
                    s.exp.motor_drive_dirty[motor] = false;
                }
            }
        }
    } else if command.starts_with("exp_run motor5_pwm_freq_get ") {
        for line in text.lines() {
            if let Some(hz) = status_value(line, "pwm_freq_hz") {
                if let Some(idx) = [80, 100, 200, 2000].iter().position(|&v| v == hz) {
                    s.exp.motor_pwm[motor] = idx;
                }
            }
        }
    } else if command.starts_with("exp_run motor5_limit_get ") {
        let mut inputs = [None, None, None];
        for line in text.lines() {
            let line = line.trim();
            if !line.starts_with(&format!("MOTOR{motor} ")) {
                continue;
            }
            for (role, name) in ["home", "min", "max"].iter().enumerate() {
                if let Some(input) = status_word(line, name) {
                    inputs[role] = Some(input.to_string());
                    if role > 0 && input.starts_with("pm") {
                        if let Some(bank) = input.get(..3) {
                            if bank == "pmu" || bank == "pml" {
                                s.exp.motor_bank[motor] = usize::from(bank == "pml");
                            }
                        }
                        if let Some(index) = input.chars().last().and_then(|c| c.to_digit(10)) {
                            if index < 2 {
                                if role == 1 {
                                    s.exp.motor_min[motor] = index as usize;
                                } else {
                                    s.exp.motor_max[motor] = index as usize;
                                }
                            }
                        }
                        let level = usize::from(line.contains("active_HIGH"));
                        if role == 1 {
                            s.exp.motor_min_level[motor] = level;
                        } else {
                            s.exp.motor_max_level[motor] = level;
                        }
                    }
                }
            }
        }
        if inputs[0].is_some() && inputs[0] == inputs[2] {
            s.exp.motor_home_end[motor] = 1;
        } else if inputs[0].is_some() && inputs[0] == inputs[1] {
            s.exp.motor_home_end[motor] = 0;
        }
        s.exp.motor_limits_verified[motor] =
            inputs[1].as_ref().is_some_and(|v| v.starts_with("pm"))
                && inputs[2].as_ref().is_some_and(|v| v.starts_with("pm"))
                && (inputs[0] == inputs[1] || inputs[0] == inputs[2]);
    }
}

fn rail_set(r: &mut crate::sim::Rail, mv: Option<i64>, ma: Option<i64>) {
    r.mv = mv.unwrap_or(0) as i32;
    r.ma = ma.unwrap_or(0) as i32;
}

fn apply_thermal_snapshot(s: &mut Sim, payload: &[u8]) -> Result<String, String> {
    let raw = std::str::from_utf8(payload).map_err(|_| "thermal snapshot is not UTF-8")?;
    let envelope = Json::parse(raw).map_err(|_| "thermal snapshot is not JSON")?;
    let fresh = envelope.get("fresh").bool() == Some(true);
    let data = envelope.get("data");
    if !fresh || data.get("schema").i64() != Some(6) {
        s.exp.ht_status_seen = [false; 4];
        return Err("thermal table 3 is stale or unavailable".into());
    }
    let mut phases = [0u8; 4];
    let mut reasons = [0u8; 4];
    let mut configured = [false; 4];
    let mut running = [false; 4];
    let mut main = [f32::NAN; 4];
    let mut secondary = [f32::NAN; 4];
    let mut target = [f32::NAN; 4];
    let mut requested = [0u8; 4];
    let mut applied = [0u8; 4];
    let mut limit = [0u8; 4];
    for i in 0..4 {
        let field = |name: &str| data.get(name).at(i).i64();
        let state = field("state").ok_or("missing heater state")?;
        phases[i] = match state {
            0 => 0,
            5 => 1,
            8 => 2,
            _ => return Err(format!("unknown heater state {state}")),
        };
        reasons[i] = field("fault")
            .ok_or("missing heater fault")?
            .try_into()
            .map_err(|_| "invalid heater fault")?;
        configured[i] = field("configured") == Some(1);
        running[i] = phases[i] == 1 && field("enabled") == Some(1);
        let sensors_valid = field("sensors_valid") == Some(1);
        if sensors_valid {
            main[i] = field("main_mC").ok_or("missing main temperature")? as f32 / 1000.0;
            secondary[i] = field("sec_mC").ok_or("missing secondary temperature")? as f32 / 1000.0;
        }
        target[i] = field("setpoint_mC").ok_or("missing setpoint")? as f32 / 1000.0;
        requested[i] = field("request_pct")
            .ok_or("missing requested duty")?
            .try_into()
            .map_err(|_| "invalid requested duty")?;
        applied[i] = field("applied_pct")
            .ok_or("missing applied duty")?
            .try_into()
            .map_err(|_| "invalid applied duty")?;
        limit[i] = field("limit_pct")
            .ok_or("missing duty limit")?
            .try_into()
            .map_err(|_| "invalid duty limit")?;
        if requested[i] > 100 || applied[i] > 100 || limit[i] > 100 || reasons[i] > 7 {
            return Err("out-of-range thermal status".into());
        }
    }
    s.exp.ht_phase = phases;
    s.exp.ht_reason = reasons;
    s.exp.ht_configured = configured;
    s.exp.ht_running = running;
    s.exp.ht_main_temp = main;
    s.exp.ht_sec_temp = secondary;
    s.exp.ht_target_actual = target;
    s.exp.ht_requested = requested;
    s.exp.ht_applied = applied;
    s.exp.ht_limit = limit;
    s.exp.ht_status_seen = [true; 4];
    s.exp.ht_status_at = Some(s.t);
    Ok(format!(
        "thermal table 3 seq={} heater {}: phase={} duty={}%",
        data.get("seq").i64().unwrap_or_default(),
        s.exp.ht_sel,
        phases[s.exp.ht_sel],
        applied[s.exp.ht_sel]
    ))
}

fn apply_inventory_snapshot(s: &mut Sim, payload: &[u8]) -> Result<String, String> {
    let raw = std::str::from_utf8(payload).map_err(|_| "inventory snapshot is not UTF-8")?;
    let envelope = Json::parse(raw).map_err(|_| "inventory snapshot is not JSON")?;
    let data = envelope.get("data");
    let saved = envelope.get("download");
    let boot = data.get("boot_id").i64();
    let saved_boot = saved.get("boot_id").i64();
    let object = saved.get("object_id").i64();
    let source = saved.get("source").i64();
    let file = saved.get("file").str();
    if envelope.get("fresh").bool() != Some(true)
        || boot.is_none()
        || boot != saved_boot
        || saved.get("type").i64() != Some(3)
        || !matches!(source, Some(0 | 1))
        || file.is_none_or(|f| !f.starts_with("images/exp/") || f.contains(".."))
    {
        return Ok("no new saved EXP image".into());
    }
    let camera = source.unwrap() as usize;
    let object = object.unwrap_or_default();
    if object > 0
        && s.exp.camera[camera].object_id == object as u32
        && s.exp.camera[camera].result == "OK"
    {
        let filename = file.unwrap().to_string();
        if s.exp.camera[camera].saved_file.as_deref() != Some(filename.as_str()) {
            s.log(Sub::Exp, Level::Ok, format!("EXP image saved: {filename}"));
        }
        s.exp.camera[camera].saved_file = Some(filename.clone());
        s.live.cam_download_wait[camera] = None;
        return Ok(format!("EXP image saved: {filename}"));
    }
    Ok("no matching saved EXP image".into())
}

/// Decode one reply into the model. Returns a one-line summary for the history.
fn decode(s: &mut Sim, cmd: &Cmd, r: &Reply) -> (Level, String) {
    if cmd.ty == 3 {
        return (
            if s.transfer.status.starts_with("Error:") {
                Level::Err
            } else {
                Level::Info
            },
            s.transfer.status.clone(),
        );
    }
    let p = &r.payload;
    let bad = |what: &str| {
        (
            Level::Err,
            format!("{what}: unexpected payload ({} bytes)", p.len()),
        )
    };
    match (cmd.ty, cmd.addr) {
        (2, 0x0f) if cmd.payload == [2] => {
            match std::str::from_utf8(p)
                .ok()
                .and_then(|text| Json::parse(text).ok())
            {
                Some(j) => {
                    s.exp.flows.snapshot(
                        j.get("data"),
                        j.get("fresh").bool() == Some(true),
                        j.get("age_ms")
                            .i64()
                            .unwrap_or(u32::MAX as i64)
                            .clamp(0, u32::MAX as i64) as u32,
                        s.t,
                    );
                    (Level::Info, "EXP flow cache updated".into())
                }
                None => {
                    s.exp.flows.snapshot(&Json::Null, false, 0, s.t);
                    bad("EXP sensor snapshot")
                }
            }
        }
        (2, 0x0f) if cmd.payload == [3] => match apply_thermal_snapshot(s, p) {
            Ok(summary) => (Level::Info, summary),
            Err(reason) => {
                s.exp.ht_status_seen = [false; 4];
                (Level::Warn, reason)
            }
        },
        (2, 0x0f) if cmd.payload == [6] => match apply_inventory_snapshot(s, p) {
            Ok(summary) => (Level::Info, summary),
            Err(reason) => (Level::Warn, reason),
        },
        (1, 0x10) if p.len()==32 && p[0]==3 && p[1]<2 && (1..=2).contains(&p[4]) && (1..=2).contains(&p[6]) => {
            let c=&mut s.exp.camera[p[1] as usize];
            c.actual_model=usize::from(p[4]-1);
            c.actual_address=p[5].into();
            c.actual_format=usize::from(p[6]-1);
            c.actual_hz=p[7].into();
            c.actual_emissivity=Some(u16::from_le_bytes([p[8],p[9]]).into());
            c.initialized=false;
            c.confirmed=true;
            (Level::Ok,format!("IR {} configured",p[1]))
        }
        (1, 0x10) if p.len() == 32 && p[0]==1 && (1..=4).contains(&p[1]) => {
            let cam = (p[1] - 1) as usize;
            let mask = u16::from_le_bytes([p[4], p[5]]);
            s.obc.usb_params_actual[cam] = if mask & 0x01b0 == 0x01b0 && p[16] == 1 && p[23] == 0 {
                Some((u32::from_le_bytes(p[17..21].try_into().unwrap()), u16::from_le_bytes([p[24], p[25]])))
            } else { None };
            s.obc.usb_led_pwm[cam] = if p[5] & 0x10 != 0 { p[31] as i32 } else { 0 };
            if cmd.payload.get(4) == Some(&0xb0) && cmd.payload.get(5) == Some(&1) {
                return match s.obc.usb_params_actual[cam] {
                    Some((exp, focus)) if cmd.payload.get(1) == Some(&p[1]) =>
                        (Level::Ok, format!("USB {} exposure {:.1} ms, focus {focus}", p[1], f64::from(exp)/10.0)),
                    _ => bad("USB manual exposure/focus readback"),
                };
            }
            (
                Level::Ok,
                format!("camera {} LED profile {}%", p[1], s.obc.usb_led_pwm[cam]),
            )
        }
        (0, 0) => {
            if p.len() >= 4 {
                s.obc.uptime = u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as f64;
                (Level::Info, format!("uptime {} s", s.obc.uptime as u64))
            } else {
                bad("ping")
            }
        }
        (1, 0) if !cmd.payload.is_empty() => {
            if p.len() != 96 || p[0] != 2 || p[1] > 4 || p[2] > 3 || p[68] > 3 {
                s.live.self_test_note = "Unsupported self-test reply".into();
                return bad("self-test");
            }
            s.live.self_test_note.clear();
            s.live.self_test_summary = p.as_slice().try_into().ok();
            s.live.self_test_poll = (p[1] == 1).then_some(s.t + 1.0);
            (Level::Info, format!("Self-test {}", ["idle","running","passed","failed","incomplete"][p[1] as usize]))
        }
        (1, 0) => match proto::dec_sys_info(p) {
            Some(i) => {
                s.pdu.online = i[0].online;
                s.exp.link = i[1].online;
                s.obc.fsw_up = i[2].online;
                let f = |b: &proto::BoardInfo| {
                    if b.online {
                        format!("fw {}.{}.{}", b.fw[0], b.fw[1], b.fw[2])
                    } else {
                        "offline".into()
                    }
                };
                (
                    Level::Info,
                    format!("PDU {} | EXP {} | OBC {}", f(&i[0]), f(&i[1]), f(&i[2])),
                )
            }
            None => bad("sys_info"),
        },
        (1, 1) => {
            if p.len() == 4 {
                let e = u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as i64;
                s.obc.rtc_offset = e - unix_now();
                (Level::Info, format!("epoch {e}"))
            } else {
                bad("sys_rtc_cfg")
            }
        }
        (4, 0) => match proto::dec_payload_telemetry(p) {
            Some(h) => {
                s.obc.boot_count = Some(h.boot);
                let celsius = |v: Option<i16>| v.map_or(f32::NAN, |n| n as f32 / 100.0);
                s.exp.ntc = h.ntc_centi.map(celsius);
                for i in 0..4 {
                    if s.exp.ht_loaded[i] {
                        let hp=&s.exp.ht_profile[i];
                        s.exp.ht_main_temp[i]=s.exp.ntc.get(hp.main_ntc).copied().unwrap_or(f32::NAN);
                        s.exp.ht_sec_temp[i]=s.exp.ntc.get(hp.sec_ntc).copied().unwrap_or(f32::NAN);
                    }
                }
                s.exp.board_t = celsius(h.board_centi[1]);
                // All BME fields share the native source-validity group. Do not
                // turn missing pressure/humidity into a plausible zero reading.
                s.exp.bme_t = match (h.bme_centi, h.pressure_10pa, h.humidity_centi) {
                    (Some(t), Some(p), Some(rh)) => {
                        s.exp.bme_p_pa = p as i32 * 10;
                        s.exp.bme_rh = rh as f32 / 100.0;
                        t as f32 / 100.0
                    }
                    _ => f32::NAN,
                };
                for i in 0..2 {
                    s.exp.flow[i] = h.flow[i][1].map_or(f32::NAN, |n| n as f32 / 1000.0);
                }
                let ntc = h
                    .ntc_centi
                    .map(|n| n.map_or("n/a".into(), |n| format!("{:.2}", n as f32 / 100.0)));
                (
                    Level::Info,
                    format!(
                        "EXP NTC {}/{}/{}/{} °C; system status {}",
                        ntc[0], ntc[1], ntc[2], ntc[3], h.system_status
                    ),
                )
            }
            None => {
                clear_exp_payload(s);
                bad("tm_get v1.2 (57 bytes)")
            }
        },
        (4, 2) => match proto::dec_obc_hk(p) {
            Some(h) => {
                let o = &mut s.obc;
                o.temp_onboard = h.onboard_c;
                o.ntc = h.ntc_c;
                o.bme_t = h.bme_c;
                o.bme_p_pa = h.press_pa as i32;
                o.bme_rh = h.rh;
                o.bme_gas = (h.valid & 0x60 == 0x60 && h.gas_ohm > 0).then_some(h.gas_ohm);
                for i in 0..4 {
                    o.u6[i].mv = h.mv[i] as i32;
                    o.u6[i].ma = h.ma[i] as i32;
                    o.u2[i].mv = h.mv[4 + i] as i32;
                    o.u2[i].ma = h.ma[4 + i] as i32;
                }
                o.snapshot_age = 0.0;
                (
                    Level::Info,
                    format!(
                        "onboard {:.2} °C, NTC {:.2}/{:.2}/{:.2}/{:.2} °C",
                        h.onboard_c, h.ntc_c[0], h.ntc_c[1], h.ntc_c[2], h.ntc_c[3]
                    ),
                )
            }
            None => bad("tm_obc_get"),
        },
        (1, 5) => match proto::dec_sen_cfg(p) {
            Some(value) => {
                s.exp.sensor_actual = Some(value);
                (
                    Level::Info,
                    format!(
                        "Sensor config: BME valid={}, IMU valid={}",
                        value.1[0], value.1[1]
                    ),
                )
            }
            None => bad("sen_cfg"),
        },
        (1, 6) => match proto::dec_sen_stat(p) {
            Some(values) => {
                let celsius = |v: Option<i16>| v.map_or(f32::NAN, |n| n as f32 / 100.0);
                match (cmd.payload.as_slice(), values.len()) {
                    ([1], 11) => {
                        s.obc.temp_onboard = celsius(values[0]);
                        for i in 0..4 { s.obc.ntc[i] = celsius(values[i+1]); }
                        s.exp.board_t = celsius(values[6]);
                        for i in 0..4 { s.exp.ntc[i] = celsius(values[i+7]); }
                    }
                    ([4], 4) => for i in 0..2 {
                        s.exp.flows.channels[i].reported = Some((values[2*i], values[2*i+1]));
                    },
                    ([2], 3) => s.exp.sensor_readings[0] = Some(values),
                    ([3], 7) => s.exp.sensor_readings[1] = Some(values),
                    _ => return bad("sen_stat response group"),
                }
                (Level::Info, "Sensor status updated".into())
            }
            None => bad("sen_stat"),
        },
        (1, 4) => {
            s.pdu.status = None;
            s.pdu.power_valid = [[false; 2]; 4];
            s.pdu.online = false;
            s.pdu.temp = f32::NAN;
            s.pdu.poll_age = f64::NAN;
            let Some(status) = proto::dec_pdu_status(p) else {
                return bad("pwr_stat PDU status");
            };
            // Validate all source records before applying any PDU state.
            if proto::dec_pwr_stat(p, Board::Pdu).is_none() {
                return bad("pwr_stat");
            }
            s.pdu.status = Some(status);
            s.pdu.online = status.valid != 0;
            s.pdu.temp = if status.valid & 4 != 0 {
                status.temp as f32 / 10.0
            } else {
                f32::NAN
            };
            if status.valid & 2 != 0 {
                s.pdu.mode = status.mode as usize;
            }
            if status.valid & 1 != 0 {
                s.pdu.led_state = status.flags & 1 != 0;
                s.pdu.trans_fault = status.flags & 4 != 0;
                s.pdu.mcu_fault = status.flags & 8 != 0;
                s.pdu.latched = status.flags & 0x30 != 0;
            }
            if status.valid & 32 != 0 {
                s.pdu.vout_set = status.setpoint as i32;
            }
            s.pdu.poll_age = if status.age_ms == u32::MAX {
                f64::NAN
            } else {
                status.age_ms as f64 / 1000.0
            };
            let mut result = (Level::Info, String::new());
            for board in [Board::Obc, Board::Exp, Board::Pdu] {
                result = match proto::dec_pwr_stat(p, board) {
                    Some((Board::Obc, _, recs)) => {
                        for x in &recs {
                            if !x.state_known {
                                continue;
                            }
                            match x.bit {
                                8 => s.obc.ai_efuse = x.on,
                                9 => s.obc.fpga_efuse = x.on,
                                10..=13 => s.obc.usb[(x.bit - 10) as usize] = x.on,
                                14..=15 => s.obc.mipi[(x.bit - 14) as usize] = x.on,
                                _ => {}
                            }
                        }
                        (
                            Level::Info,
                            format!("OBC power: {} source records", recs.len()),
                        )
                    }
                    Some((Board::Exp, _, recs)) => {
                        for x in &recs {
                            let (mv, ma) = (x.mv.map(|v| v as i64), x.ma.map(|v| v as i64));
                            match x.bit {
                                0..=3 => rail_set(&mut s.exp.pac[x.bit as usize], mv, ma),
                                4 if x.state_known => s.exp.exp12v = x.on,
                                5 if x.state_known => s.exp.sln = x.on,
                                6 if x.state_known => {
                                    s.exp.motor = x.on;
                                    if !x.on {
                                        s.exp.drv.inited = false;
                                    }
                                }
                                _ => {}
                            }
                        }
                        let e = &s.exp;
                        (
                            Level::Info,
                            format!(
                                "EXP12V {} SLN_HD {} MOTOR {}",
                                e.exp12v as u8, e.sln as u8, e.motor as u8
                            ),
                        )
                    }
                    Some((Board::Pdu, _, recs)) => {
                        for x in &recs {
                            let (mv, ma) = (x.mv.map(|v| v as i64), x.ma.map(|v| v as i64));
                            match x.bit {
                                0 => {
                                    s.pdu.power_valid[0] = [x.mv.is_some(), x.ma.is_some()];
                                    if x.state_known {
                                        s.pdu.vout_en = x.on;
                                    }
                                    rail_set(&mut s.pdu.rails[0], mv, ma);
                                }
                                1 => {
                                    s.pdu.power_valid[2] = [x.mv.is_some(), x.ma.is_some()];
                                    if x.state_known {
                                        s.pdu.trans_en = x.on;
                                    }
                                    rail_set(&mut s.pdu.rails[2], mv, ma);
                                }
                                2 => {
                                    s.pdu.power_valid[1] = [x.mv.is_some(), x.ma.is_some()];
                                    rail_set(&mut s.pdu.rails[1], mv, ma);
                                }
                                3 => {
                                    s.pdu.power_valid[3] = [x.mv.is_some(), x.ma.is_some()];
                                    rail_set(&mut s.pdu.rails[3], mv, ma);
                                }
                                _ => {}
                            }
                        }
                        (
                            Level::Info,
                            format!(
                                "VOUT {} TRANS {}",
                                s.pdu.vout_en as u8, s.pdu.trans_en as u8
                            ),
                        )
                    }
                    None => bad("pwr_stat"),
                };
                if result.0 == Level::Err {
                    break;
                }
            }
            result
        }
        (1, 0x37) => {
            if p.as_slice() == [1] {
                (
                    Level::Ok,
                    "OBC reboot accepted; connection will drop while Linux restarts".into(),
                )
            } else {
                bad("sys_reboot")
            }
        }
        (1, 3) => {
            let Ok(bytes) = p.as_slice().try_into() else { return bad("pwr_en"); };
            let word = u16::from_le_bytes(bytes);
            if word & 0x2000 != 0 {
                s.obc.ai_efuse = word & 1 != 0;
                s.obc.fpga_efuse = word & 2 != 0;
                s.obc.usb = std::array::from_fn(|i| word & (1 << (2 + i)) != 0);
                s.obc.mipi = [word & 0x40 != 0, word & 0x80 != 0];
                if s.obc.mipi_route.is_some_and(|(board, _)| !s.obc.mipi[board]) {
                    s.obc.mipi_route = None;
                }
            }
            if word & 0x4000 != 0 {
                s.exp.exp12v = word & 0x100 != 0;
                s.exp.sln = word & 0x200 != 0;
                s.exp.motor = word & 0x400 != 0;
                if !s.exp.motor {
                    s.exp.drv.inited = false;
                }
            }
            if word & 0x8000 != 0 {
                s.pdu.vout_en = word & 0x0800 != 0;
                s.pdu.trans_en = word & 0x1000 != 0;
            }
            (Level::Ok, format!("power status 0x{word:04X}"))
        }
        (1, 2) => match proto::dec_pdu_vout(p) {
            Some(v) => {
                if let Some(sp) = v.set_mv {
                    s.pdu.vout_set = sp as i32;
                }
                if v.vout_known {
                    s.pdu.vout_en = v.vout_on;
                }
                s.pdu.trans_en = v.trans_on;
                (
                    Level::Info,
                    format!(
                        "setpoint {:?} mV, measured {:?} mV {:?} mA",
                        v.set_mv, v.mv, v.ma
                    ),
                )
            }
            None => bad("pwr_adj_cfg"),
        },
        (1, 0x1c) if p.as_slice() == [0] => {
            s.pdu.latched = false;
            (Level::Ok, "PDU fault latch cleared".into())
        }
        (1, 0x1d) if p.len() == 9 => {
            s.pdu.heartbeat = p[0] != 0;
            s.pdu.led_on = u32::from_le_bytes(p[1..5].try_into().unwrap()) as i32;
            s.pdu.led_off = u32::from_le_bytes(p[5..9].try_into().unwrap()) as i32;
            (
                Level::Info,
                format!(
                    "heartbeat {} on={} ms off={} ms",
                    if s.pdu.heartbeat { "on" } else { "off" },
                    s.pdu.led_on,
                    s.pdu.led_off
                ),
            )
        }
        (1, 0x1e) if p.as_slice() == [1] => (
            Level::Warn,
            "PDU accepted bootloader request; Modbus may go offline".into(),
        ),
        (1, 0x13) if cmd.payload.get(2)==Some(&1) && cmd.payload.first()==Some(&3) => {
            if p.len()!=32 || p[..3]!=cmd.payload[..3] || !(1..=2).contains(&p[1]) ||
                p[3]>4 || p[4]>1 || p[5]>=32 || p[6]>=24 {
                return bad("IR profile sample");
            }
            let camera=&mut s.exp.camera[usize::from(p[1]-1)];
            let active=matches!(p[3],1..=3);
            camera.profile_sample=if active && p[4]==1 {
                Some((p[5],p[6],i32::from_le_bytes(p[7..11].try_into().unwrap())))
            } else {None};
            if let Some(state)=camera.profile_state.as_mut() {
                *state=(*state & !7) | p[3];
            }
            (Level::Info,format!("IR profile {} feedback sample",p[1]))
        }
        (1, 0x13) if p.len() == 32 && matches!(p[0], 1 | 2) && p[1] == 0x3f => {
            for i in 0..4 {
                let o = 2 + 4 * i;
                let hp = &mut s.exp.ht_profile[i];
                hp.max_duty = p[o] as i32;
                hp.manual_slew = p[o + 1] as i32;
                hp.max_on = u16::from_le_bytes([p[o + 2], p[o + 3]]) as i32 * 10;
            }
            for (i, r) in p[18..].chunks_exact(7).enumerate() {
                if p[0] == 2 {
                    s.exp.ir_limits[i] = None;
                    s.exp.ir_applied[i] = Some(crate::sim::IrSetup {
                        max_duty: i32::from(r[0]), duty: i32::from(r[1]),
                        pwm_hz: i32::from_le_bytes([r[2], r[3], r[4], 0]),
                        on_ms: i32::from(u16::from_le_bytes([r[5], r[6]])),
                    });
                } else if cmd.payload.is_empty() || cmd.payload[1] & (0x10 << i) != 0 || s.exp.ir_applied[i].is_none() {
                    s.exp.ir_applied[i] = None;
                    s.exp.ir_limits[i] = r.try_into().ok();
                }
            }
            (Level::Info, "Thermal limits received".into())
        }
        (1, 0x14) if p.len() == 4 => (Level::Ok, "thermal control accepted".into()),
        (2, 0x03 | 0x10) if p.len() == 32 && p[1] == 0 && p[2] < 4 => {
            let i = p[2] as usize;
            let hp = &mut s.exp.ht_profile[i];
            hp.main_ntc = p[3] as usize;
            hp.sec_ntc = p[4] as usize;
            hp.target = i16::from_le_bytes([p[5], p[6]]) as i32;
            hp.delta = i16::from_le_bytes([p[7], p[8]]) as i32;
            hp.cutoff = i16::from_le_bytes([p[9], p[10]]) as i32;
            hp.timeout = u16::from_le_bytes([p[11], p[12]]) as i32;
            hp.resume_boot = p[13] != 0;
            hp.slew_up = p[14] as i32;
            hp.slew_down = p[15] as i32;
            hp.kp = (f32::from_le_bytes(p[16..20].try_into().unwrap()) * 1000.0).round() as i32;
            hp.ki = (f32::from_le_bytes(p[20..24].try_into().unwrap()) * 1000.0).round() as i32;
            hp.kd = (f32::from_le_bytes(p[24..28].try_into().unwrap()) * 1000.0).round() as i32;
            s.exp.ht_loaded[i] = true;
            s.exp.ht_main_temp[i] = s.exp.ntc.get(hp.main_ntc).copied().unwrap_or(f32::NAN);
            s.exp.ht_sec_temp[i] = s.exp.ntc.get(hp.sec_ntc).copied().unwrap_or(f32::NAN);
            (Level::Info, format!("heater {i} profile read from EXP"))
        }
        (2, 3) | (1, 0x13) if p.len()==32 && ((cmd.ty==2 && p[1]==1 && p[2]<2 && p[3]==p[2])
            || (cmd.ty==1 && p[0]==3 && (1..=2).contains(&p[1]) && p[3]==p[1]-1 && cmd.payload.get(1)==Some(&p[1]))) => {
            let state=s.exp.camera[p[3] as usize].pi_status.get_or_insert_with(Default::default);
            state.configured=true;
            state.point_feedback=p[6]==1 && p[7]==1;
            state.x=i32::from(p[4]); state.y=i32::from(p[5]);
            state.target_centi=i16::from_le_bytes([p[8],p[9]]) as i32;
            state.cutoff_centi=i16::from_le_bytes([p[10],p[11]]) as i32;
            state.max_duty=p[18] as i32; state.slew=p[19] as i32;
            state.timeout_ms=u16::from_le_bytes([p[16],p[17]]) as u32;
            state.kp=(f32::from_le_bytes(p[20..24].try_into().unwrap())*1000.0).round() as i32;
            state.ki=(f32::from_le_bytes(p[24..28].try_into().unwrap())*1000.0).round() as i32;
            (Level::Ok,format!("IR {} point profile confirmed",p[3]))
        }
        (2, 4) if p.len()==1 && cmd.payload.first().is_some_and(|b| b&4!=0) => {
            let i=(cmd.payload[0]&1) as usize;
            let state=s.exp.camera[i].pi_status.get_or_insert_with(Default::default);
            state.configured=p[0]&0x40!=0;
            state.phase=p[0]&7;
            state.reason=format!("code {}",(p[0]>>3)&7);
            let summary=format!("IR {i} phase {} reason {}",state.phase,state.reason);
            s.exp.camera[i].pi_watch = matches!(state.phase, 1..=3);
            (Level::Info,summary)
        }
        (2, 0x04) if p.len() == 1 => {
            let i = (cmd.payload.first().copied().unwrap_or(0) & 3) as usize;
            s.exp.ht_native_seen_at[i] = Some(s.t);
            s.exp.ht_status_seen[i] = true;
            s.exp.ht_phase[i] = p[0] & 7;
            s.exp.ht_reason[i] = (p[0] >> 3) & 7;
            s.exp.ht_configured[i] = p[0] & 0x40 != 0;
            s.exp.ht_running[i] = p[0] & 0x80 != 0;
            let level = if s.exp.ht_phase[i] == 2 {
                Level::Warn
            } else {
                Level::Info
            };
            (
                level,
                format!(
                    "heater {i} phase={} reason={} configured={} running={}",
                    s.exp.ht_phase[i],
                    s.exp.ht_reason[i],
                    s.exp.ht_configured[i],
                    s.exp.ht_running[i]
                ),
            )
        }
        (1, 0x15) => match proto::dec_thm_stat(p) {
            Some(t) => {
                for i in 0..4 {
                    let measured = if t[i].0 { t[i].1 } else { 0 };
                    if let Some((expected, sent_at)) = s.live.heater_pending[i] {
                        if measured == expected || s.t - sent_at >= 3.0 {
                            s.live.heater_pending[i] = None;
                        } else {
                            continue;
                        }
                    }
                    s.exp.heater[i] = measured as i32;
                }
                for i in 0..2 {
                    let camera=&mut s.exp.camera[i];
                    let value=p[6+i];
                    if value==0xff || !matches!(value&7,1..=3) || camera.profile_state.is_none_or(|old| !matches!(old&7,1..=3)) {
                        camera.profile_sample=None;
                    }
                    camera.profile_state=(value!=0xff).then_some(value);
                    if value != 0xff {
                        let state = camera.pi_status.get_or_insert_with(Default::default);
                        state.configured=value&0x80!=0;
                        state.phase=value&7;
                        state.reason = proto::ir_profile_reason(value).into();
                        camera.pi_watch = matches!(state.phase, 1..=3);
                    }
                }
                s.exp.ir_status_seen = [true; 2];
                s.exp.ir = [t[4].0, t[5].0];
                s.exp.ir_actual_duty = [
                    if t[4].0 { t[4].1 as i32 } else { 0 },
                    if t[5].0 { t[5].1 as i32 } else { 0 },
                ];
                (
                    Level::Info,
                    format!(
                        "heaters {}/{}/{}/{} %, IR {}/{}",
                        t[0].1, t[1].1, t[2].1, t[3].1, t[4].0 as u8, t[5].0 as u8
                    ),
                )
            }
            None => bad("thm_stat"),
        },
        (1, 0x18) => match proto::dec_fld_stat(p) {
            Some(f) => {
                for i in 0..2 { s.exp.flows.summary(i,p[13+i]); }
                s.exp.pc_manual_actual = f.valves & 0x0f;
                s.exp.pc_manual_valid = f.valves_valid & 0x0f;
                let staged = s
                    .exp
                    .pc_manual_valves
                    .iter()
                    .enumerate()
                    .fold(0u8, |bits, (i, &v)| bits | ((v as u8) << i));
                if s.exp.pc_manual_edited
                    && s.exp.pc_manual_valid == 0x0f
                    && staged == s.exp.pc_manual_actual
                {
                    s.exp.pc_manual_edited = false;
                }
                if !s.exp.pc_manual_edited {
                    for i in 0..4 {
                        if s.exp.pc_manual_valid & (1 << i) != 0 {
                            s.exp.pc_manual_valves[i] =
                                ((s.exp.pc_manual_actual >> i) & 1) as usize;
                        }
                    }
                }
                let u = &mut s.exp.u11;
                if f.u11_type != 0 {
                    let actual = (f.u11_type - 1).min(1) as usize;
                    if u.ptype_staged == u.ptype {
                        u.ptype_staged = actual;
                    }
                    u.ptype = actual;
                }
                u.ptype_configured = f.u11_type != 0;
                u.inited = f.u11_init;
                u.detected |= f.u11_init;
                u.en = f.u11_en;
                u.freq = f.u11_hz as i32;
                u.volt = f.u11_vpp as i32;
                let u = &mut s.exp.u15;
                u.inited = f.u15_init;
                u.detected |= f.u15_init;
                u.en = f.u15_en;
                u.freq = f.u15_hz as i32;
                for c in 0..4 {
                    u.volt[c] = f.u15_vpp[c] as i32;
                }
                (
                    Level::Info,
                    format!(
                        "U11 init {} en {} {} Hz {} Vpp | U15 init {} en {}",
                        f.u11_init as u8,
                        f.u11_en as u8,
                        f.u11_hz,
                        f.u11_vpp,
                        f.u15_init as u8,
                        f.u15_en as u8
                    ),
                )
            }
            None => bad("fld_stat"),
        },
        (1, 0x1B) => match proto::dec_rba_stat(p) {
            Some(m) => {
                if p[3] & 0x80 != 0 {
                    let phase = (p[3] >> 4) & 3;
                    let wire = ((p[3] >> 6) & 1) as usize;
                    let outcomes = ["UNKNOWN","COMPLETED","CONFIRMED","OPEN_AT_START","OVERCURRENT","TIMEOUT","SENSOR_FAULT","ABORTED"];
                    for i in 0..2 {
                        s.exp.burn_last[i] = outcomes.get((p[1+i] >> 4) as usize).unwrap_or(&"UNKNOWN").to_string();
                    }
                    s.exp.burn_state = ["IDLE","ARMED","FIRING","POST_MONITOR"][phase as usize].into();
                    s.exp.burn_active_wire = (phase != 0).then_some(wire);
                    if phase != 1 { s.exp.burn_armed_until = None; }
                    if phase == 0 && s.live.burn_verify_until.is_some() {
                        s.live.burn_verify_until = None;
                        s.live.send(proto::rba_cfg_get(), Why::Refresh);
                    }
                }
                s.exp.drv.inited = m.drv_init;
                s.exp.drv.fault = m.drv_fault;
                for i in 0..2 {
                    let mo = &mut s.exp.motors[i];
                    mo.running = matches!(m.state[i], 1..=3);
                    mo.homing = m.state[i] == 3;
                    mo.holding = m.state[i] == 4;
                    mo.pos = m.pos[i] as f32;
                    mo.dir = if m.reverse[i] { -1 } else { 1 };
                    mo.sps = m.sps[i] as i32;
                }
                (
                    Level::Info,
                    format!(
                        "driver init {} fault {} | m0 st{} pos {} | m1 st{} pos {}",
                        m.drv_init as u8,
                        m.drv_fault as u8,
                        m.state[0],
                        m.pos[0],
                        m.state[1],
                        m.pos[1]
                    ),
                )
            }
            None => bad("rba_stat"),
        },
        (2, 1) if cmd.text=="exp_cfg pc status" => {
            if p.len()!=32 || p[..3]!=[2,1,12] {return bad("PC status");}
            let bits=p[3];
            (Level::Info,format!("PC state {} activated {} fault {} case {} circulation pump {} settling {}",
                bits&7,(bits>>3)&1,(bits>>4)&1,if (1..=3).contains(&(bits&7)) {
                    if bits&32!=0 {"B"} else {"A"}
                } else {"-"},(bits>>6)&1,bits>>7))
        }
        (2, 1) if cmd.payload.first()==Some(&1) => {
            if s.exp.dose.receive_record(cmd.payload[2],p,s.t) {(Level::Ok,"Dosing record received".into())}
            else {bad("Dosing record")}
        }
        (2, 0) => match proto::dec_pc_stat(p) {
            Some((st, act, err)) => {
                s.exp.pc_running = (1..=4).contains(&st);
                s.exp.pc_state = [
                    "STANDBY",
                    "TEST",
                    "REPLACE",
                    "CIRCULATION",
                    "STOPPING",
                    "ERROR",
                    "ONGROUND", "UNKNOWN",
                ][st as usize]
                .into();
                s.exp.pc_activated = act;
                s.exp.pc_error = if err { "flagged" } else { "NONE" }.into();
                (
                    Level::Info,
                    format!("PC state {st} activated {} error {}; Dosing {}", act as u8, err as u8, ["idle","B1","B2","B3","done","fault","busy","unknown"][(p[0]>>5) as usize]),
                )
            }
            None => bad("exp_stat"),
        },
        (1, 0x11) => {
            if p.len() == 4 { (Level::Ok, "capture accepted".into()) } else { bad("uvc_ctl") }
        }
        (1, 0x12) => {
            if p.len() != 6 { return bad("uvc_stat"); }
            let states = u16::from_le_bytes([p[0], p[1]]);
            let mipi = u16::from_le_bytes([p[2], p[3]]);
            for cam in 0..4 {
                if s.live.uvc[cam].is_none() { continue; }
                let shot = &mut s.obc.usb_shot[cam];
                match (states >> (4 * cam)) & 15 {
                    1 | 2 => shot.state = ShotState::Capturing,
                    3 => {
                        shot.state = ShotState::Saved;
                        shot.path.clear();
                        shot.note = "Latest camera capture saved".into();
                        s.live.uvc[cam] = None;
                    }
                    4 | 5 => {
                        shot.state = ShotState::Failed;
                        shot.note = format!("Latest camera error {}", ((states >> (4 * cam)) & 15)-3);
                        s.live.uvc[cam] = None;
                    }
                    _ => {}
                }
            }
            for (i,&status) in p[4..].iter().enumerate() {
                let c=&mut s.exp.camera[i];
                c.buffer_enabled = (status & 0x80 != 0).then_some(status & 0x40 != 0);
                let phase=status & 7;
                if phase==0 { continue; }
                let label=["idle","capturing","captured on EXP","saved on OBC","failed","initializing","initialized","unconfirmed"][phase as usize];
                c.result=label.into();
                if matches!(phase,1..=4) { c.image_result=Some(label.into()); }
                if matches!(phase,2|3|6) { c.initialized=true; }
                if matches!(phase,2|3) { c.data_exist=true; }
                if !matches!(phase,1|5) { s.live.cam_wait[i]=None; }
                if matches!(phase,3|4|7) { s.live.cam_download_wait[i]=None; }
            }
            update_mipi_summary(s, mipi)
        }
        (1, 0x16) if cmd.payload.first()==Some(&4) && matches!(cmd.payload.get(2),Some(3..=6)) => {
            if s.exp.flows.read_record(cmd,p,s.t) {(Level::Ok,"Flow sensor readback".into())}
            else {bad("flow sensor record")}
        }
        (1, 0x16) => match proto::dec_pump_req(p) {
            Some((target, state, id)) => {
                let name = proto::PUMP_STATES[(state as usize).min(11)];
                let unit = if target == 0xFF {
                    s.live.pump_req.map_or(0, |x| x.1)
                } else {
                    target
                };
                if state < 2 {
                    s.live.pump_req = Some((id, unit, s.t));
                } else {
                    s.live.pump_req = None;
                    if state == 2 {
                        if unit == 0 {
                            s.exp.u11.detected = true;
                        } else {
                            s.exp.u15.detected = true;
                        }
                    }
                }
                (
                    if state <= 2 { Level::Ok } else { Level::Warn },
                    format!(
                        "pump {} request {id}: {name}",
                        if unit == 0 { "U11" } else { "U15" }
                    ),
                )
            }
            None => (Level::Ok, "configuration accepted".into()),
        },
        (1, 0x17 | 0x1a) => {
            if p.len() == 4 {
                (Level::Ok, "request accepted".into())
            } else {
                bad("actuator ACK")
            }
        }
        (1, 0x19) => {
            if p.len() != 32 {
                return bad("rba_cfg");
            }
            for motor in 0..2 {
                let d = &p[12 + 4*motor..16 + 4*motor];
                if d == [0; 4] { continue; }
                if !(1..=2).contains(&d[0]) || d[1..].iter().any(|&input|
                    input != 0 && !(1..=4).contains(&(input & 0x7f))) {
                    s.exp.motor_mode_verified = [false; 2];
                    s.exp.motor_limits_verified = [false; 2];
                    return bad("rba_cfg mode/limits");
                }
            }
            for (motor, record) in p[..12].chunks_exact(6).enumerate() {
                let d = &p[12 + 4*motor..16 + 4*motor];
                if d[0] == 0 {
                    s.exp.motor_mode_verified[motor] = false;
                    s.exp.motor_limits_verified[motor] = false;
                    continue;
                }
                let mode = (d[0]-1) as usize;
                if !s.exp.motor_mode_verified[motor] || s.exp.motor_mode_draft[motor] == s.exp.motor_mode[motor] {
                    s.exp.motor_mode_draft[motor] = mode;
                }
                s.exp.motor_mode[motor] = mode;
                s.exp.motor_mode_verified[motor] = true;
                let (home, min, max) = (d[1], d[2] & 0x7f, d[3] & 0x7f);
                let valid = min != 0 && max != 0 && min != max && (min-1)/2 == (max-1)/2
                    && (home == d[2] || home == d[3]);
                s.exp.motor_limits_verified[motor] = valid;
                if valid {
                    s.exp.motor_bank[motor] = ((min-1)/2) as usize;
                    s.exp.motor_min[motor] = ((min-1)%2) as usize;
                    s.exp.motor_max[motor] = ((max-1)%2) as usize;
                    s.exp.motor_min_level[motor] = (d[2] >> 7) as usize;
                    s.exp.motor_max_level[motor] = (d[3] >> 7) as usize;
                    s.exp.motor_home_end[motor] = usize::from(home == d[3]);
                }
                s.exp.motor_max_sps[motor] = u16::from_le_bytes([record[0], record[1]]) as i32;
                let duty = u16::from_le_bytes([record[2], record[3]]) as i32;
                s.exp.motor_drive_applied_pct[motor] = duty;
                if !s.exp.motor_drive_dirty[motor] || s.exp.motor_drive_pct[motor] == duty {
                    s.exp.motor_drive_pct[motor] = duty;
                    s.exp.motor_drive_dirty[motor] = false;
                }
                let hz = u16::from_le_bytes([record[4], record[5]]);
                if let Some(index) = [80, 100, 200, 2000].iter().position(|v| *v == hz) {
                    s.exp.motor_pwm[motor] = index;
                }
            }
            for (i, bytes) in p[20..].chunks_exact(6).enumerate() {
                let ms = u16::from_le_bytes([bytes[0],bytes[1]]) as i32;
                if !(50..=30000).contains(&ms) { s.exp.burn_status_seen[i] = false; continue; }
                let draft = &mut s.exp.burn_setup[i].burn_time_ms;
                if *draft == s.exp.burn_applied_ms[i] { *draft = ms; }
                s.exp.burn_applied_ms[i] = ms;
                s.exp.burn_configured[i] = *draft == ms;
                s.exp.burn_status_seen[i] = true;
                s.exp.burn_attempt[i] = u16::from_le_bytes([bytes[2],bytes[3]]) as u32;
                s.exp.burn_peak_ma[i] = u16::from_le_bytes([bytes[4],bytes[5]]) as u32;
            }
            (Level::Ok, "RBA configuration read back".into())
        }
        (2, 0x0A..=0x0C) => match proto::dec_exp_text(p) {
            Some((st, text)) => {
                let echoed = cmd.text.strip_prefix("exp_run ").unwrap_or("");
                let detail = text
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty() && *line != echoed && !line.starts_with("DEBUG@"))
                    .unwrap_or("");
                let refused = detail.contains("REFUSED")
                    || detail.starts_with("ERROR")
                    || detail.starts_with("Error:");
                (
                    if st == 0 && !refused {
                        Level::Ok
                    } else {
                        Level::Warn
                    },
                    format!("EXP status {st}: {}", first_line(detail)),
                )
            }
            None => bad("exp gateway"),
        },
        _ => (Level::Info, first_line(&r.text)),
    }
}

#[cfg(test)]
mod power_reply_tests {
    use super::*;

    #[test]
    fn exp_all_rails_on_targets_exp_on_both_transports() {
        for mode in [Mode::Console, Mode::Rs422] {
            let mut sim = Sim::new();
            sim.live.mode = mode;
            let commands = plan(&mut sim, "exp.power_all_on", &Act::Run).unwrap();
            assert_eq!(commands.len(), 1);
            let c = &commands[0];
            assert_eq!(c.text, "pwr_en on 0x700");
            assert_eq!((c.ty, c.addr, c.payload.as_slice()), (1, 3, &[0x00, 0x27][..]));
        }
    }

    #[test]
    fn exp_power_reply_updates_known_rail_states() {
        let mut sim = Sim::new();
        sim.exp.sln = true;
        let cmd = proto::pwr_en_mask(Board::Exp, 7, true, false);
        let reply = Reply {
            ack: 1,
            code: 3,
            payload: vec![0, 0x45],
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 1,
        };
        let (level, _) = decode(&mut sim, &cmd, &reply);
        assert_eq!(level, Level::Ok);
        assert!(sim.exp.exp12v);
        assert!(!sim.exp.sln);
        assert!(sim.exp.motor);
    }
}

#[cfg(test)]
mod heater_reply_tests {
    use super::*;

    #[test]
    fn ir_status_reads_both_profiles_and_preserves_monitor_off_fault() {
        let mut sim = Sim::new();
        let command = plan(&mut sim, "exp.cam_pi_status", &Act::Run).unwrap().remove(0);
        assert_eq!(command.text, "thm_stat");
        let reply = Reply { ack: 3, code: command.addr, text: String::new(), ok: true, tx: String::new(), rx: String::new(), ms: 1,
            payload: vec![0, 0, 0, 0, 0, 0, 0xc4, 0x83] };
        decode(&mut sim, &command, &reply);
        assert_eq!(sim.exp.camera[0].pi_status.as_ref().unwrap().reason, "Monitor off");
        assert_eq!(sim.exp.camera[1].pi_status.as_ref().unwrap().phase, 3);
    }

    #[test]
    fn profile_owner_blocks_manual_heater_commands() {
        let mut sim = Sim::new();
        sim.exp.ht_status_seen = [true; 4];
        sim.exp.ht_phase[0] = 1;
        assert!(plan(&mut sim, "exp.ht_manual_set", &Act::Run)
            .unwrap_err()
            .contains("stop the profile"));
        assert!(plan(&mut sim, "exp.ht_manual_off", &Act::Run)
            .unwrap_err()
            .contains("stop the profile"));
        sim.exp.ht_phase[0] = 0;
        assert_eq!(
            plan(&mut sim, "exp.ht_manual_set", &Act::Run).unwrap()[0].text,
            "thm_ctl heater 1 set 10 1000"
        );
    }

    #[test]
    fn housekeeping_round_includes_all_heater_profiles() {
        let commands = poll_set();
        assert!(commands.iter().all(Cmd::implemented_in_v12));
        for i in 0..4 {
            assert!(commands.iter().any(|cmd| cmd.text == format!("thp_en heater {i} status")));
        }
        assert!(commands.iter().any(|cmd| cmd.text == "thm_stat"));
    }

    #[test]
    fn profile_buttons_address_each_heater_and_require_fresh_status() {
        let mut sim = Sim::new();
        sim.exp.ht_sel = 0;
        sim.exp.ht_status_seen = [true; 4];
        assert!(plan(&mut sim, "exp.ht_toggle3", &Act::Run)
            .unwrap_err()
            .contains("EXP 12 V is OFF"));
        sim.exp.exp12v = true;
        sim.exp.ht_configured[3] = true;
        assert_eq!(
            plan(&mut sim, "exp.ht_toggle3", &Act::Run).unwrap()[0].text,
            "thp_en heater 3 start"
        );
        sim.exp.ht_running[3] = true;
        assert_eq!(
            plan(&mut sim, "exp.ht_toggle3", &Act::Run).unwrap()[0].text,
            "thp_en heater 3 stop"
        );
        sim.exp.ht_status_seen[3] = false;
        assert!(plan(&mut sim, "exp.ht_toggle3", &Act::Run).is_err());
    }

    #[test]
    fn mipi_power_uses_native_mask_on_both_transports() {
        for mode in [Mode::Console, Mode::Rs422] {
            let mut s = Sim::new();
            s.live.mode = mode;
            s.obc.mipi_sel = 1;
            let cmd = plan(&mut s, "obc.mipi_power", &Act::Bool(true)).unwrap().remove(0);
            assert_eq!((cmd.ty, cmd.addr), (1, 3));
            assert_eq!(cmd.payload, 0x2080u16.to_le_bytes());
        }
    }

    #[test]
    fn thermal_snapshot_updates_profiles_and_rejects_stale_data() {
        let mut sim = Sim::new();
        sim.enter_live();
        let data = r#"{"table":3,"fresh":true,"age_ms":150,"data":{"schema":6,"seq":53,"state":[5,0,8,0],"fault":[0,0,3,0],"configured":[1,1,1,1],"enabled":[1,0,0,0],"sensors_valid":[1,1,0,1],"main_mC":[24500,25000,0,26000],"sec_mC":[24700,25200,0,26200],"setpoint_mC":[30000,30000,30000,30000],"request_pct":[20,0,0,0],"applied_pct":[18,0,0,0],"limit_pct":[80,80,80,80]}}"#;
        let cmd = proto::exp_csp_snapshot(3);
        let reply = Reply {
            ack: 2,
            code: 15,
            payload: data.as_bytes().to_vec(),
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 1,
        };
        let (level, _) = decode(&mut sim, &cmd, &reply);
        assert_eq!(level, Level::Info);
        assert_eq!(sim.exp.ht_phase, [1, 0, 2, 0]);
        assert_eq!(sim.exp.ht_applied[0], 18);
        assert_eq!(sim.exp.ht_main_temp[0], 24.5);
        assert!(sim.exp.ht_main_temp[2].is_nan());
        assert!(sim.exp.ht_status_seen[0]);
        sim.live_tick(3.1);
        assert!(!sim.exp.ht_status_seen[0]);
        sim.exp.exp12v = true;
        assert!(sim.live_action("exp.ht_toggle0", Act::Run));
        assert_eq!(sim.live.heater_preflight.as_deref(), Some("exp.ht_toggle0"));
        let status=proto::thp_en(0,0);
        apply(&mut sim, Done {deferred:false, cmd:Some(status), why:Why::Action("heater.preflight.0".into()), result:Ok(Reply {ack:2,code:4,payload:vec![0xc1],..reply.clone()}), state:None});
        assert!(sim.live.heater_preflight.is_none());
        assert!(sim.live.thermal_verify_at.is_some());
        let stale = Reply {
            payload: br#"{"table":3,"fresh":false,"age_ms":4000,"data":null}"#.to_vec(),
            ..reply
        };
        let (level, _) = decode(&mut sim, &cmd, &stale);
        assert_eq!(level, Level::Warn);
        assert!(!sim.exp.ht_status_seen[0]);
        assert_eq!(sim.exp.ht_applied[0], 18);
        assert!(sim.exp.ht_status_at.is_some());
        assert_eq!(
            plan(&mut sim, "exp.ht_status", &Act::Run).unwrap()[0].text,
            "thp_en heater 0 status"
        );
    }

    #[test]
    fn confirmed_duty_survives_old_table_12_reply_until_telemetry_catches_up() {
        let mut sim = Sim::new();
        sim.exp.heater[0] = 5;
        sim.live.heater_pending[0] = Some((5, sim.t));
        let cmd = proto::thm_stat();
        let mut reply = Reply {
            ack: 1,
            code: 0x15,
            payload: vec![0; 8],
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 1,
        };
        decode(&mut sim, &cmd, &reply);
        assert_eq!(sim.exp.heater[0], 5);
        reply.payload[0] = 0x85;
        decode(&mut sim, &cmd, &reply);
        assert_eq!(sim.exp.heater[0], 5);
        assert!(sim.live.heater_pending[0].is_none());
        assert_eq!(
            heater_applied("--> OK: Heater[0] Duty = 5% (requested 10%)", 0),
            Some(5)
        );
    }
}

#[cfg(test)]
mod exp_config_command_tests {
    use super::*;

    #[test]
    fn ir_field_set_targets_one_channel_and_one_field() {
        let mut s = Sim::new();
        s.live.mode = Mode::Rs422;
        s.exp.ir_setup[1].pwm_hz = 12000;
        for (field, selector, value) in [("set_pwm",5,12000i32), ("set_duty",4,87), ("set_time",6,5000), ("set_max",1,100)] {
            s.exp.ir_setup[1].duty=87;
            s.exp.ir_setup[1].on_ms=5000;
            let cmds=plan(&mut s,&format!("exp.ir1.{field}"),&Act::Run).unwrap();
            let cmd=&cmds[0];
            assert_eq!((cmd.ty,cmd.addr,cmd.payload.len()),(1,0x13,32));
            assert_eq!(&cmd.payload[..3], &[2,2,selector]);
            assert_eq!(&cmd.payload[3..7],&value.to_le_bytes());
            assert_eq!(cmds[1].addr,0x15);
        }
        let all=plan(&mut s,"exp.ir1.set_all",&Act::Run).unwrap();
        assert_eq!(&all[0].payload[..10], &[0xa2,2,100,87,0xe0,0x2e,0,0,0x88,0x13]);
        assert_eq!(all[0].text,"thm_cfg ir 2 set max_duty 100 duty 87 pwm_hz 12000 on_ms 5000");
        let cmds=plan(&mut s,"exp.ir1.on",&Act::Run).unwrap();
        assert_eq!(cmds[0].text,"thm_ctl ir 2 on");
        assert_eq!(cmds[0].payload,[2,2,3,0,0,0,0,0]);
    }

    #[test]
    fn ir_status_separates_applied_settings_live_output_and_draft() {
        let mut s=Sim::new();
        let mut reply=Reply { ack:1, code:0x13, payload:vec![0;32],
            text:String::new(), ok:true, tx:String::new(), rx:String::new(), ms:1 };
        reply.payload[..2].copy_from_slice(&[2,0x3f]);
        reply.payload[25..].copy_from_slice(&[100,80,0xa0,0x86,1,0x88,0x13]);
        s.exp.ir_setup[1].duty=9;
        decode(&mut s,&proto::thm_cfg_get(),&reply);
        let config=s.exp.ir_applied[1].unwrap();
        assert_eq!((config.max_duty,config.duty,config.pwm_hz,config.on_ms),(100,80,100000,5000));
        assert_eq!(s.exp.ir_setup[1].duty,9);
        reply.code=0x15;
        reply.payload=vec![0,0,0,0,0x80,0,0,0];
        decode(&mut s,&proto::thm_stat(),&reply);
        assert_eq!(s.exp.ir,[true,false]);
        assert_eq!(s.exp.ir_actual_duty,[0,0]);
    }

    #[test]
    fn v12_rejects_ir_apply() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            for id in ["exp.ir_apply"] {
                assert!(unwired_in(mode, id).is_some(), "{id}");
                assert!(plan(&mut s, id, &Act::Run).is_err());
                assert_eq!(s.live.pending, 0);
            }
        }
    }

    #[test]
    fn burn_wire_buttons_use_native_commands_on_both_links() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut sim = Sim::new();
            sim.live.mode = mode;
            sim.exp.burn_sel = 1;
            for (button, bytes) in [
                ("exp.burn_arm", [2,2,1,0,0,0,0,0]), ("exp.burn",[2,2,2,0,0,0,0,0]),
                ("exp.burn_abort",[0xa2,1,6,0,0,0,0,0]),
            ] {
                let request = plan(&mut sim, button, &Act::Run).unwrap();
                assert_eq!(request[0].payload, bytes);
                assert_eq!((request[0].ty, request[0].addr), (1, 0x1a));
            }
            let request = plan(&mut sim, "exp.burn_apply", &Act::Run).unwrap();
            assert_eq!(&request[0].payload[..5], &[2,2,1,0x88,0x13]);
            assert!(proto::burn_time(1, 30001).is_err());
        }
    }

    #[test]
    fn rba_cfg_decodes_both_records_and_preserves_unsent_duty() {
        let mut sim = Sim::new();
        sim.exp.motor_drive_dirty[1] = true;
        sim.exp.motor_drive_pct[1] = 38;
        let cmd = proto::rba_cfg_set(0, 3, 2000);
        assert_eq!(&cmd.payload[..5], &[1, 1, 3, 0xd0, 7]);
        assert_eq!(&cmd.payload[5..], &[0; 27]);
        let mut payload = vec![0; 32];
        for (pair, value) in payload.chunks_exact_mut(2).zip([450u16, 15, 2000, 320, 20, 80]) {
            pair.copy_from_slice(&value.to_le_bytes());
        }
        payload[12..20].copy_from_slice(&[1, 1, 1, 2, 2, 0x84, 3, 0x84]);
        let reply = Reply { ack: 1, code: 0x19, payload, text: String::new(),
            ok: true, tx: String::new(), rx: String::new(), ms: 0 };
        decode(&mut sim, &cmd, &reply);
        assert_eq!(sim.exp.motor_mode, [0, 1]);
        assert_eq!(sim.exp.motor_limits_verified, [true, true]);
        assert_eq!(sim.exp.motor_max_sps, [450, 320]);
        assert_eq!(sim.exp.motor_drive_applied_pct, [15, 20]);
        assert_eq!(sim.exp.motor_drive_pct, [15, 38]);
        assert_eq!(sim.exp.motor_pwm, [3, 0]);
    }

    #[test]
    fn motor_settings_use_mcu_commands_for_each_motor() {
        let mut sim = Sim::new();
        sim.exp.mc = 1;
        sim.exp.map_motor = 1;
        sim.exp.motor_max_sps[1] = 500;
        sim.exp.motor_drive_pct[1] = 35;
        sim.exp.motor_pwm[1] = 2;
        sim.live.mode = Mode::Console;
        assert!(is_local("exp.mdrive_pct"));
        assert!(!sim.live_action("exp.mdrive_pct", Act::Run));
        assert_eq!(
            plan(&mut sim, "exp.mmax_apply", &Act::Run).unwrap()[0].text,
            "rba_cfg set 1 max_speed_sps 500"
        );
        assert_eq!(
            plan(&mut sim, "exp.mdrive_apply", &Act::Run).unwrap()[0].text,
            "rba_cfg set 1 drive_pct 35"
        );
        assert_eq!(
            plan(&mut sim, "exp.mpwm_apply", &Act::Run).unwrap()[0].text,
            "rba_cfg set 1 pwm_freq_hz 200"
        );
        assert_eq!(
            plan(&mut sim, "exp.mstop", &Act::Run).unwrap()[0].text,
            "rba_ctl stop_hold 1"
        );
        for mode in [Mode::Console, Mode::Rs422] {
            assert!(unwired_in(mode, "exp.drv_fault_clear").is_none());
        }
        let clear = plan(&mut sim, "exp.drv_fault_clear", &Act::Run).unwrap();
        assert_eq!(clear[0].text, "rba_ctl clear_faults");
        assert_eq!(clear[0].payload, [0xA1, 1, 8, 0, 0, 0, 0, 0]);
        sim.exp.motors[1].holding = true;
        assert_eq!(
            plan(&mut sim, "exp.mstop", &Act::Run).unwrap()[0].text,
            "rba_ctl stop 1"
        );
        sim.exp.motors[1].holding = false;
        sim.exp.msps = 500;
        assert!(plan(&mut sim, "exp.mjog", &Act::Run).is_err());
        sim.exp.msps = 180;
        assert_eq!(
            plan(&mut sim, "exp.mjog", &Act::Run).unwrap()[0].text,
            "rba_ctl jog 1 cw 180"
        );
        sim.exp.move_steps[1] = 250;
        assert_eq!(
            plan(&mut sim, "exp.mmove", &Act::Run).unwrap()[0].text,
            "rba_ctl move 1 250 180"
        );
        sim.exp.mdir = 1;
        assert_eq!(
            plan(&mut sim, "exp.mmove", &Act::Run).unwrap()[0].text,
            "rba_ctl move 1 -250 180"
        );
        sim.exp.motor_mode_draft[1] = 1;
        assert_eq!(plan(&mut sim, "exp.mmode_apply", &Act::Run).unwrap()[0].payload[..5], [1,2,4,1,0]);
        sim.exp.motor_mode[1] = 1;
        assert!(plan(&mut sim, "exp.mmove", &Act::Run).is_err());
        assert!(plan(&mut sim, "exp.mmove_op", &Act::Run).is_err());
        sim.exp.motor_limits_verified[1] = true;
        assert_eq!(
            plan(&mut sim, "exp.mmove_op", &Act::Run).unwrap()[0].text,
            "rba_ctl move_limits 1 -250 180"
        );
        assert!(plan(&mut sim, "exp.mlimits_apply", &Act::Run).is_err());
        assert!(plan(&mut sim, "exp.mlevels_apply", &Act::Run).is_err());
        sim.exp.motor_max[1] = 0;
        assert!(plan(&mut sim, "exp.mlimits_apply", &Act::Run).is_err());
    }

    #[test]
    fn motor_settings_readback_updates_selected_motor() {
        let mut sim = Sim::new();
        apply_motor_settings(
            &mut sim,
            "exp_run motor5_cfg_get 1",
            "MOTOR1 mode=MANUAL STOPPED\r\nmax_speed_sps=500 accel_sps2=100 drive_pct=35",
        );
        apply_motor_settings(
            &mut sim,
            "exp_run motor5_pwm_freq_get 1",
            "motor=1 pwm_freq_hz=200 initialized=1",
        );
        apply_motor_settings(&mut sim, "exp_run motor5_limit_get 1",
            "MOTOR1 home=pml1 Light-ON active_HIGH\r\nMOTOR1 min=pml0 Light-ON active_LOW\r\nMOTOR1 max=pml1 Light-ON active_HIGH");
        assert_eq!(sim.exp.motor_max_sps[1], 500);
        assert_eq!(sim.exp.motor_drive_pct[1], 35);
        assert_eq!(sim.exp.motor_mode[1], 0);
        assert!(sim.exp.motor_mode_verified[1]);
        assert_eq!(sim.exp.motor_pwm[1], 2);
        assert_eq!(sim.exp.motor_bank[1], 1);
        assert_eq!(sim.exp.motor_home_end[1], 1);
        assert_eq!(sim.exp.motor_max_level[1], 1);
        assert!(sim.exp.motor_limits_verified[1]);
        assert_eq!(sim.exp.motor_max_sps[0], 100);
        assert_eq!(sim.exp.motor_drive_pct[0], 20);
        sim.exp.motor_mode_draft[1] = 1;
        apply_motor_settings(
            &mut sim,
            "exp_run motor5_cfg_get 1",
            "MOTOR1 mode=OPERATION STOPPED position=0 reference_valid=0",
        );
        assert_eq!(sim.exp.motor_mode[1], 1);
        assert_eq!(sim.exp.motor_mode_draft[1], 1);
    }

    #[test]
    fn motor_duty_draft_does_not_change_display_until_readback() {
        let mut sim = Sim::new();
        sim.exp.mc = 1;
        sim.set_num("exp.mdrive_pct", 35);
        assert_eq!(sim.exp.motor_drive_pct[1], 35);
        assert_eq!(sim.exp.motor_drive_applied_pct[1], 20);
        assert!(sim.exp.motor_drive_dirty[1]);

        apply_motor_settings(
            &mut sim,
            "exp_run motor5_cfg_get 1",
            "MOTOR1 mode=MANUAL STOPPED\r\nmax_speed_sps=100 drive_pct=20",
        );
        assert_eq!(sim.exp.motor_drive_pct[1], 35);
        assert_eq!(sim.exp.motor_drive_applied_pct[1], 20);
        assert!(sim.exp.motor_drive_dirty[1]);

        apply_motor_settings(
            &mut sim,
            "exp_run motor5_cfg_get 1",
            "MOTOR1 mode=MANUAL STOPPED\r\nmax_speed_sps=100 drive_pct=35",
        );
        assert_eq!(sim.exp.motor_drive_pct[1], 35);
        assert_eq!(sim.exp.motor_drive_applied_pct[1], 35);
        assert!(!sim.exp.motor_drive_dirty[1]);
        assert_eq!(sim.exp.motor_drive_applied_pct[0], 20);
    }

    #[test]
    fn v12_rejects_mlimits_apply() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            for id in ["exp.mlimits_apply", "exp.mlevels_apply"] {
                assert!(unwired_in(mode, id).is_some(), "{id}");
                assert!(plan(&mut s, id, &Act::Run).is_err());
                assert_eq!(s.live.pending, 0);
            }
        }
    }

    #[test]
    fn ir_status_updates_output_and_configuration_status() {
        let mut sim = Sim::new();
        let text =
            "IR0 active=1 duty_pct=10 remaining_ms=0 pwm_hz=100000 max_duty_pct=20 on_ms=50 set_duty_pct=10\r\n";
        let mut payload = vec![0];
        payload.extend_from_slice(&(text.len() as u16).to_le_bytes());
        payload.extend_from_slice(text.as_bytes());
        apply_exp_config_status(&mut sim, "exp_run ir_status", &payload);
        assert!(sim.exp.ir[0]);
        assert_eq!(sim.exp.ir_actual_duty[0], 10);
        assert!(sim.exp.ir_status_seen[0]);
        assert!(sim.exp.ir_configured[0]);
    }

    #[test]
    fn ir_status_keeps_staged_limits_until_mcu_confirms_them() {
        let mut sim = Sim::new();
        sim.exp.ir_setup[0].max_duty = 20;
        sim.exp.ir_setup[0].on_ms = 50;
        sim.exp.ir_setup[0].pwm_hz = 12345;
        sim.exp.ir_config_pending[0] = Some(0.0);
        let payload = |text: &str| {
            let mut p = vec![0];
            p.extend_from_slice(&(text.len() as u16).to_le_bytes());
            p.extend_from_slice(text.as_bytes());
            p
        };
        let old = payload(
            "IR0 active=0 duty_pct=0 pwm_hz=100000 max_duty_pct=0 on_ms=0 set_duty_pct=0\r\n",
        );
        apply_exp_config_status(&mut sim, "exp_run ir_status", &old);
        assert_eq!(sim.exp.ir_setup[0].pwm_hz, 12345);
        assert!(!sim.exp.ir_configured[0]);
        assert!(sim.exp.ir_config_pending[0].is_some());
        let applied = payload(
            "IR0 active=0 duty_pct=0 pwm_hz=12345 max_duty_pct=20 on_ms=50 set_duty_pct=10\r\n",
        );
        apply_exp_config_status(&mut sim, "exp_run ir_status", &applied);
        assert!(sim.exp.ir_configured[0]);
        assert!(sim.exp.ir_config_pending[0].is_none());
    }
}

#[cfg(test)]
mod exp_snapshot_tests {
    use super::*;

    #[test]
    fn console_snapshot_maps_valid_exp_temperature_and_flow_groups() {
        let mut sim = Sim::new();
        sim.enter_live();
        let sample = Json::parse(
            r#"{"exp":{"online":1,"data_valid":1,
            "sensor_valid_mask":1023,"sensor_status":[2,2,2,2,2,2,2,2,2,2],
            "sensor_age_ms":[1,1,1,1,1,1,1,1,1,1],
            "ntc_c":[25,26,27,28],"board_temp_c":30,"bme_temp_c":23,
            "bme_press_pa":100000,"bme_hum_rh":45,"flow_ul_min":[1234,5678]}}"#,
        )
        .unwrap();
        apply_state(&mut sim, &sample);
        assert_eq!(sim.exp.ntc, [25.0, 26.0, 27.0, 28.0]);
        assert_eq!(sim.exp.board_t, 30.0);
        assert_eq!(sim.exp.bme_t, 23.0);
        assert!((sim.exp.flow[0] - 1.234).abs() < 0.0001);
        assert!((sim.exp.flow[1] - 5.678).abs() < 0.0001);

        let stale = Json::parse(
            r#"{"exp":{"online":1,"data_valid":1,
            "sensor_valid_mask":1023,"sensor_status":[2,2,2,2,2,2,2,2,2,3],
            "sensor_age_ms":[1,1,1,1,1,1,1,1,30001,1],
            "ntc_c":[25,26,27,28],"board_temp_c":30,"bme_temp_c":23,
            "flow_ul_min":[1234,5678]}}"#,
        )
        .unwrap();
        apply_state(&mut sim, &stale);
        assert!(sim.exp.flow[0].is_nan());
        assert!(sim.exp.flow[1].is_nan());
        assert_eq!(sim.exp.ntc[0], 25.0);
        apply_state(&mut sim, &Json::parse(r#"{"exp":null}"#).unwrap());
        assert!(sim.exp.ntc.iter().all(|v| v.is_nan()));
        assert!(sim.exp.board_t.is_nan());
        assert!(sim.exp.bme_t.is_nan());
    }
}

/// Clear only the EXP measurements supplied by native ICD 04/00.
fn clear_exp_payload(s: &mut Sim) {
    s.exp.ntc = [f32::NAN; 4];
    s.exp.board_t = f32::NAN;
    s.exp.bme_t = f32::NAN;
    s.exp.flow = [f32::NAN; 2];
}

fn exp_group_valid(exp: &Json, group: usize) -> bool {
    let valid = exp.get("sensor_valid_mask").i64().unwrap_or(0);
    valid & (1 << group) != 0
        && exp.get("sensor_status").at(group).i64() == Some(2)
        && exp
            .get("sensor_age_ms")
            .at(group)
            .i64()
            .is_some_and(|age| (0..=30_000).contains(&age))
}

/// `gui_state` (console only): cached EXP sensors and board data.
fn apply_state(s: &mut Sim, j: &Json) {
    s.live.gui_state_age = 0.0;
    s.obc.fsw_up = true;
    let exp = j.get("exp");
    let available =
        exp.get("online").bool() == Some(true) && exp.get("data_valid").bool() == Some(true);
    for i in 0..4 {
        s.exp.ntc[i] = if available && exp_group_valid(exp, i) {
            exp.get("ntc_c").at(i).f64().map_or(f32::NAN, |v| v as f32)
        } else {
            f32::NAN
        };
    }
    s.exp.board_t = if available && exp_group_valid(exp, 4) {
        exp.get("board_temp_c").f64().map_or(f32::NAN, |v| v as f32)
    } else {
        f32::NAN
    };
    if available && exp_group_valid(exp, 5) {
        s.exp.bme_t = exp.get("bme_temp_c").f64().map_or(f32::NAN, |v| v as f32);
        s.exp.bme_p_pa = exp.get("bme_press_pa").i64().unwrap_or(0) as i32;
        s.exp.bme_rh = exp.get("bme_hum_rh").f64().unwrap_or(0.0) as f32;
    } else {
        s.exp.bme_t = f32::NAN;
    }
    for i in 0..2 {
        s.exp.flow[i] = if available && exp_group_valid(exp, i + 8) {
            exp.get("flow_ul_min")
                .at(i)
                .f64()
                .map_or(f32::NAN, |v| (v / 1000.0) as f32)
        } else {
            f32::NAN
        };
    }
    let source_age = exp
        .get("obc_timestamp")
        .i64()
        .and_then(|epoch| unix_now().checked_sub(epoch))
        .filter(|age| *age >= 0)
        .map(|age| (age as u64).saturating_mul(1000).min(u32::MAX as u64) as u32)
        .unwrap_or(u32::MAX);
    s.exp
        .flows
        .snapshot(exp, available && source_age <= 3000, source_age, s.t);
    let pdu = j.get("pdu");
    if !pdu.is_null() && s.pdu.status.is_none() {
        if let Some(t) = pdu.get("board_temp_c").f64() {
            s.pdu.temp = t as f32;
        }
        s.pdu.mode = match pdu.get("mode").str() {
            Some("NORMAL") => 0,
            Some("MANUAL") => 1,
            Some("WARNING") => 2,
            Some("ERROR") => 3,
            _ => s.pdu.mode,
        };
        s.pdu.mcu_fault = pdu.get("status_flags").i64().unwrap_or(0) != 0;
    }
    if let Some(d) = j.get("camera_led_duty_pct").f64() {
        s.obc.led_pwm = d as i32;
    }
    let m = j.get("mipi");
    if let (Some(b), Some(sn)) = (m.get("board").i64(), m.get("sensor").i64()) {
        s.obc.mipi_route = Some(((b.max(1) as usize - 1).min(1), (sn.max(0) as usize).min(3)));
    }
}

pub fn apply(s: &mut Sim, d: Done) {
    let clock = s.rtc_now();
    // gui_state
    if let Some(st) = d.state {
        match st {
            Ok(j) => {
                apply_state(s, &j);
                s.live.connected = true;
                s.live.record(Txn {
                    clock,
                    why: "poll".into(),
                    cmd: "gui_state".into(),
                    ty: 0,
                    addr: 0,
                    tx: "gui_state".into(),
                    rx: format!(
                        "pdu={} obc={}",
                        if j.get("pdu").is_null() { "null" } else { "ok" },
                        if j.get("obc").is_null() { "null" } else { "ok" }
                    ),
                    ms: 0,
                    ok: true,
                    summary: "JSON snapshot".into(),
                });
            }
            Err(e) => note_link_error(s, "gui_state", &e),
        }
        return;
    }
    let cmd = match d.cmd {
        Some(c) => c,
        None => return,
    };
    if matches!(&d.why, Why::Action(id) if id == "system.power_on") {
        s.live.power_supply_pending = false;
        s.live.power_supply_note = match &d.result {
            Ok(r) if r.ok && !r.is_err() && r.payload.as_slice() == [0xff, 0xff] =>
                "13/13 rails confirmed ON".into(),
            _ => "Power unconfirmed; check OBC / EXP / PDU".into(),
        };
    }
    if (cmd.ty,cmd.addr)==(1,0) && !cmd.payload.is_empty() &&
        !d.result.as_ref().is_ok_and(|r| r.ok && !r.is_err()) {
        s.live.self_test_note = "Reply unavailable; use Read status".into();
        s.live.self_test_poll = None;
    }
    if (cmd.ty, cmd.addr) == (1, 0x15) {
        let fresh = d.result.as_ref().is_ok_and(|r|
            r.ok && !r.is_err() && proto::dec_thm_stat(&r.payload).is_some());
        if !fresh {
            for camera in &mut s.exp.camera {
                camera.profile_state = None;
                camera.profile_sample = None;
            }
        }
    }
    if (cmd.ty,cmd.addr)==(1,0x13) && cmd.payload.len()==32 &&
        cmd.payload[0]==3 && cmd.payload[2]==1 && (1..=2).contains(&cmd.payload[1]) {
        // An invalid or missing reply must clear the previous reading too.
        s.exp.camera[usize::from(cmd.payload[1]-1)].profile_sample=None;
    }
    let why = match &d.why {
        Why::Poll => "poll".to_string(),
        Why::Refresh => "refresh".to_string(),
        Why::Action(id) => id.clone(),
    };
    if (cmd.ty, cmd.addr) == (1, 0x11) && cmd.payload.first() == Some(&1) {
        let failed = match &d.result {
            Ok(reply) => reply.is_err() || !reply.ok || reply.payload.len() != 4,
            Err(_) => true,
        };
        if failed {
            if let Some(cam @ 1..=4) = cmd.payload.get(1).copied() {
                let i = usize::from(cam - 1);
                s.live.uvc[i] = None;
                s.obc.usb_shot[i].state = ShotState::Failed;
                s.obc.usb_shot[i].note = "Capture acceptance unconfirmed".into();
            }
        }
    }
    match d.result {
        Err(e) => {
            if why == "obc.mipi_result" {
                s.live.mipi_request_pending = false; // retry the status read on the next tick
            } else if why == "obc.mipi_capture" {
                s.live.finish_mipi();
            }
            s.exp.flows.failed(&cmd, &e);
            if cmd.ty == 2 && cmd.addr == 0x0f && cmd.payload == [2] {
                s.exp.flows.snapshot(&Json::Null, false, 0, s.t);
            }
            if (cmd.ty, cmd.addr) == (4, 0) {
                clear_exp_payload(s);
            }
            if cmd.ty == 3 {
                s.transfer.fail(&e);
            }
            if matches!(&d.why, Why::Action(id) if matches!(id.as_str(), "exp.cam_capture" | "exp.cam_init" | "exp.cam_detect" | "exp.cam_address_set"))
            {
                let camera = cmd.payload.get(1).copied().unwrap_or(0).min(1) as usize;
                s.live.cam_wait[camera] = None;
                s.live.cam_download_wait[camera] = None;
                s.exp.camera[camera].result = e.clone();
                if why=="exp.cam_capture" { s.exp.camera[camera].image_result=Some("failed".into()); }
            }
            if matches!(&d.why, Why::Action(id) if id.starts_with("heater.preflight.")) {
                s.exp.ht_status_seen = [false; 4];
                if let Some(id) = s.live.heater_preflight.take() {
                    s.log(
                        Sub::Exp,
                        Level::Err,
                        format!("{id}: heater status refresh failed"),
                    );
                }
            }
            if matches!(&d.why, Why::Action(id) if id == "obc.mipi_capture") {
                s.obc.mipi_shot.state = ShotState::Failed;
                s.obc.mipi_shot.note = e.clone();
            }
            s.live.record(Txn {
                clock,
                why,
                cmd: cmd.text.clone(),
                ty: cmd.ty,
                addr: cmd.addr,
                tx: String::new(),
                rx: String::new(),
                ms: 0,
                ok: false,
                summary: e.clone(),
            });
            if let Why::Action(id) = &d.why {
                s.log(sub_of(id), Level::Err, format!("{}: {e}", cmd.text));
            }
            note_link_error(s, &cmd.text, &e);
        }
        Ok(r) => {
            if r.is_err() {
                s.exp.flows.failed(&cmd, "Flight command error");
            }
            inspect_exp_power_off(s, &cmd, &d.why, &r);
            if r.is_err()
                && matches!(&d.why, Why::Action(id) if matches!(id.as_str(), "exp.cam_capture" | "exp.cam_init" | "exp.cam_detect" | "exp.cam_address_set"))
            {
                let camera = cmd.payload.get(1).copied().unwrap_or(0).min(1) as usize;
                s.live.cam_wait[camera] = None;
                s.live.cam_download_wait[camera] = None;
                s.exp.camera[camera].result = format!("flight error 0x{:02X}", r.code);
                if why=="exp.cam_capture" { s.exp.camera[camera].image_result=Some("failed".into()); }
            }
            s.live.connected = true;
            s.live.last_err.clear();
            if matches!(&d.why, Why::Action(id) if id.starts_with("heater.preflight.")) && r.is_err() {
                s.exp.ht_status_seen = [false; 4];
            }
            if cmd.ty == 3 {
                let outcome = if r.is_err() || !r.ok {
                    Err(format!("Flight error 0x{:02X}", r.code))
                } else if r.ack != 3 || r.code != cmd.addr {
                    Err("Unexpected data-transfer reply".into())
                } else {
                    s.transfer.reply(&cmd, &r.payload)
                };
                match outcome {
                    Ok(Some(next)) => {
                        s.live.send(next, Why::Action("obc.dat_download".into()));
                    }
                    Ok(None) => {}
                    Err(e) => s.transfer.fail(&e),
                }
            }
            if why == "obc.mipi_result" { s.live.mipi_request_pending = false; }
            let mut mcu_error = false;
            let (mut lvl, mut summary) = if why == "obc.mipi_capture" {
                apply_mipi_ack(s, &cmd, &r)
            } else if r.is_err() {
                (Level::Err, format!("flight error 0x{:02X}", r.code))
            } else if cmd.ty == 0xFE {
                apply_gui_hw(s, &d.why, &cmd, &r)
            } else {
                decode(s, &cmd, &r)
            };
            if r.is_err() && matches!(&d.why, Why::Action(id) if id == "exp.pc_activate") {
                summary.push_str("; check U11 pump type (Pump U11 → Set type) and MCU [PC] log");
            }
            if r.is_err() && r.code == 1 && cmd.ty == 2 && cmd.addr == 4 {
                let selector = cmd.payload.first().copied().unwrap_or(0);
                summary.push_str(if selector >> 3 == 0 {
                    "; profile status unavailable: invalid or missing EXP status reply"
                } else {
                    "; profile control unconfirmed: read status and check the EXP log"
                });
            }
            if r.is_err() && r.code == 1 && cmd.ty == 1 && cmd.addr == 0x14 && cmd.payload.first() == Some(&1) {
                summary.push_str(
                    "; MCU refused manual heater control: check profile ownership and heater limits",
                );
            }
            if !r.is_err() && cmd.text == "sys_rtc_cfg exp reset" {
                if r.payload.len() == 4 {
                    lvl = Level::Info;
                    summary =
                        "EXP reset command sent; reboot not confirmed. Read status after startup."
                            .into();
                    s.exp.sensor_actual = None;
                    s.exp.sensor_readings = [None, None];
                    s.live.cam_wait = [None; 2];
                    s.live.cam_download_wait = [None; 2];
                    for camera in &mut s.exp.camera {
                        camera.initialized = false;
                        camera.confirmed = false;
                        camera.buffer_enabled = None;
                        camera.monitor = None;
                        camera.monitor_enabled = None;
                        camera.monitor_running = false;
                        camera.monitor_period_ms = None;
                        camera.pi_status = None;
                        camera.profile_sample = None;
                        camera.profile_state = None;
                        camera.pi_watch = false;
                        camera.peak = None;
                        camera.temp_centi = None;
                        camera.mean_centi = None;
                        camera.point_max_centi = None;
                        camera.point_request_id = 0;
                        camera.point_coords = None;
                        camera.frame_mean_centi = None;
                        camera.result = "reset sent; read status".into();
                    }
                }
            }
            if !r.is_err() && cmd.text == "exp_run pc_status" {
                if let Some((0, report)) = proto::dec_exp_text(&r.payload) {
                    for line in report.lines() {
                        let Some((key, value)) = line.trim().split_once(':') else {
                            continue;
                        };
                        let value = value.trim();
                        match key.trim() {
                            "state" => s.exp.pc_state = value.into(),
                            "error" => s.exp.pc_error = value.into(),
                            "activated" => s.exp.pc_activated = value == "YES",
                            "datalog" => s.exp.pc_datalog = value == "ON",
                            "auto_resume" => s.exp.pc_resume = value == "ON",
                            "log_every" => {
                                if let Some(ms) =
                                    value.split_whitespace().next().and_then(|x| x.parse().ok())
                                {
                                    s.exp.pc_log_ms = ms;
                                }
                            }
                            "case_mode" => {
                                s.exp.pc_case = match value.to_ascii_uppercase().as_str() {
                                    "A" => 1,
                                    "B" => 2,
                                    _ => 0,
                                }
                            }
                            "meas_flow" => {
                                if let Some(flow) =
                                    value.split_whitespace().next().and_then(|x| x.parse().ok())
                                {
                                    s.exp.flow[s.exp.pc_flow_ch] = flow;
                                }
                            }
                            "run_mode" => s.exp.pc_run_mode = value.into(),
                            "volume" => s.exp.pc_volume = value.into(),
                            "remaining" => s.exp.pc_remaining = value.into(),
                            "pump_on" => s.exp.pc_detail = format!("pump_on: {value}"),
                            _ => {}
                        }
                    }
                }
            }
            if !r.is_err() && cmd.text == "exp_run pc_profile_show" {
                if let Some((0, report)) = proto::dec_exp_text(&r.payload) {
                    let mut section = "";
                    for line in report.lines() {
                        let line = line.trim();
                        if line.starts_with('[') && line.ends_with(']') {
                            section = line;
                            continue;
                        }
                        let Some((key, raw)) = line.split_once(':') else {
                            continue;
                        };
                        let key = key.trim();
                        let value = raw.trim();
                        if key == "Name" {
                            s.exp.pc_profile_name = value.into();
                            s.exp.pc_name_applied = Some(value.into());
                            if s.exp.pc_name_dirty {
                                s.exp.pc_name_dirty = s.exp.pc_name_draft != value;
                            } else {
                                s.exp.pc_name_draft = value.into();
                            }
                        }
                        let op = match section {
                            "[Test]" => Some(0),
                            "[Replace]" => Some(1),
                            "[Circulation]" => Some(2),
                            _ => None,
                        };
                        let target = match section {
                            "[Global]" => Some(0),
                            "[Test]" => Some(1),
                            "[Replace]" => Some(2),
                            "[Circulation]" => Some(3),
                            _ => None,
                        };
                        if let Some(target) = target {
                            if let Some(index) =
                                crate::sim::PC_FIELDS.iter().position(|field| *field == key)
                            {
                                let first = value.split_whitespace().next().unwrap_or("");
                                let parsed = match index {
                                    1 | 5 => first
                                        .parse::<f64>()
                                        .ok()
                                        .map(|n| (n * 1000.0).round() as i32),
                                    2 => match first.to_ascii_uppercase().as_str() {
                                        "NONE" => Some(0),
                                        "WARN" | "WARNING" => Some(1),
                                        "STOP" => Some(2),
                                        _ => None,
                                    },
                                    10 => match first.to_ascii_uppercase().as_str() {
                                        "TIME" => Some(0),
                                        "VOLUME" => Some(1),
                                        _ => None,
                                    },
                                    12 | 15 => match first.to_ascii_lowercase().as_str() {
                                        "enabled" | "on" | "yes" => Some(1),
                                        "disabled" | "off" | "no" => Some(0),
                                        _ => first.parse::<i32>().ok(),
                                    },
                                    _ => first.parse::<i32>().ok(),
                                };
                                if let Some(v) = parsed {
                                    sync_pc_field(&mut s.exp, target, index, v);
                                }
                            }
                        }
                        if let Some(i) = op {
                            if key == "minflow" {
                                if let Some(flow) = value
                                    .split_whitespace()
                                    .next()
                                    .and_then(|x| x.parse::<f32>().ok())
                                {
                                    s.exp.pc_minflow_milli[i] = (flow * 1000.0).round() as i32;
                                }
                            } else if key == "flow_chk" {
                                s.exp.pc_flow_check[i] = value.starts_with("enabled");
                                sync_pc_field(
                                    &mut s.exp,
                                    i + 1,
                                    12,
                                    value.starts_with("enabled") as i32,
                                );
                                for token in value.split_whitespace() {
                                    if let Some(v) = token
                                        .strip_prefix("delay=")
                                        .and_then(|x| x.strip_suffix("ms"))
                                        .and_then(|x| x.parse::<i32>().ok())
                                    {
                                        s.exp.pc_flow_delay_ms[i] = v;
                                        sync_pc_field(&mut s.exp, i + 1, 13, v);
                                    } else if let Some(v) = token.strip_prefix("samples=") {
                                        if i < 2 {
                                            if let Ok(n) = v.parse::<i32>() {
                                                s.exp.pc_fail_samples[i] = n;
                                                sync_pc_field(&mut s.exp, i + 1, 14, n);
                                            }
                                        }
                                    } else if let Some(v) = token.strip_prefix("action=") {
                                        s.exp.pc_flow_action[i] = match v {
                                            "NONE" => 0,
                                            "WARNING" => 1,
                                            "STOP" => 2,
                                            _ => s.exp.pc_flow_action[i],
                                        };
                                        let action = s.exp.pc_flow_action[i] as i32;
                                        sync_pc_field(&mut s.exp, i + 1, 2, action);
                                    }
                                }
                            }
                        }
                        match (section, key) {
                            ("[Valve]", "channels") => {
                                let v: Vec<_> = value
                                    .split_whitespace()
                                    .take(4)
                                    .filter_map(|x| x.parse::<usize>().ok())
                                    .collect();
                                if v.len() == 4 {
                                    s.exp.pc_valves.copy_from_slice(&v);
                                }
                            }
                            ("[Valve]", "time delay") => {
                                if let Some(v) =
                                    value.split_whitespace().next().and_then(|x| x.parse().ok())
                                {
                                    s.exp.pc_pulse = v;
                                }
                            }
                            ("[Flow]", "channel") => {
                                if let Some(v) = value.parse::<usize>().ok().filter(|v| *v < 2) {
                                    s.exp.pc_flow_ch = v;
                                }
                            }
                            ("[Global]", "log_every") => {
                                if let Some(v) =
                                    value.split_whitespace().next().and_then(|x| x.parse().ok())
                                {
                                    s.exp.pc_log_ms = v;
                                }
                            }
                            ("[Global]", "run_mode") => s.exp.pc_run_mode = value.into(),
                            ("[Global]", "datalog/resume") => {
                                let flags: Vec<_> = value.split('/').collect();
                                if flags.len() == 2 {
                                    s.exp.pc_datalog = flags[0] == "ON";
                                    s.exp.pc_resume = flags[1] == "ON";
                                }
                            }
                            _ => {}
                        }
                    }
                    s.exp.pc_config_seen = true;
                }
            }
            if !r.is_err()
                && (cmd.text == "exp_run ir_status"
                    || cmd.text.starts_with("exp_run dose_"))
            {
                apply_exp_config_status(s, &cmd.text, &r.payload);
            }
            if !r.is_err() {
                if let Some((0, text)) = proto::dec_exp_text(&r.payload) {
                    apply_ir_pi_reply(s, &cmd.text, &text);
                    if cmd.text == "exp_run pump_type_get" {
                        if text.contains("Pump type: lowdriver") {
                            s.exp.u11.ptype = 0;
                            s.exp.u11.ptype_configured = true;
                        } else if text.contains("Pump type: highdriver") {
                            s.exp.u11.ptype = 1;
                            s.exp.u11.ptype_configured = true;
                        } else if text.contains("Pump type: unconfigured") {
                            s.exp.u11.ptype_configured = false;
                        }
                    }
                    if !text.contains("ERROR") {
                        apply_motor_settings(s, &cmd.text, &text);
                    }
                    if !text.contains("ERROR") || cmd.text.starts_with("exp_run camera_status ") {
                        apply_camera_reply(s, &cmd.text, &text);
                    }
                    if matches!(d.why, Why::Action(_)) {
                        if let Some(error) = text
                            .lines()
                            .map(str::trim)
                            .find(|line| line.starts_with("ERROR"))
                        {
                            mcu_error = true;
                            lvl = Level::Warn;
                            summary = error.to_string();
                            if cmd.text.starts_with("exp_run camera_capture ")
                                || cmd.text.starts_with("exp_run camera_init ")
                                || cmd.text.starts_with("exp_run camera_detect ")
                                || cmd.text.starts_with("exp_run camera_address_set ")
                            {
                                let camera = cmd
                                    .text
                                    .split_whitespace()
                                    .last()
                                    .and_then(|v| v.parse::<usize>().ok())
                                    .unwrap_or(0)
                                    .min(1);
                                s.live.cam_wait[camera] = None;
                                s.exp.camera[camera].result = error.to_string();
                            }
                        }
                        if [
                            "camera_capture",
                            "camera_init",
                            "camera_detect",
                            "camera_status",
                            "camera_address_set",
                        ]
                        .iter()
                        .any(|op| cmd.text.starts_with(&format!("exp_run {op} ")))
                        {
                            if let Some(result) =
                                text.lines().find_map(|line| status_word(line, "result"))
                            {
                                if !matches!(result, "OK" | "QUEUED" | "RUNNING") {
                                    mcu_error = true;
                                    lvl = Level::Warn;
                                    summary = format!("EXP camera {result}");
                                }
                            }
                        }
                    }
                }
            }
            if let Why::Action(id) = &d.why {
                if id.starts_with("exp.heater")
                    && id != "exp.heater_stop"
                    && (cmd.ty, cmd.addr) == (2, 0x0C)
                    && !r.is_err()
                {
                    let channel = idx(id);
                    let confirmed = proto::dec_exp_text(&r.payload).and_then(|(status, text)| {
                        if status == 0 {
                            heater_applied(&text, channel)
                        } else {
                            None
                        }
                    });
                    if let Some(duty) = confirmed {
                        s.exp.heater[channel] = duty as i32;
                        s.live.heater_pending[channel] = Some((duty, s.t));
                    } else {
                        lvl = Level::Warn;
                        summary = format!("heater {channel} duty not confirmed by EXP");
                    }
                }
            }
            if r.is_err() && cmd.ty==2 && cmd.addr==1 && cmd.payload.first()==Some(&1) {
                if cmd.payload[2]==2 {s.exp.dose.actual=None;}
                if cmd.payload[2]==3 {s.exp.dose.seen=None; s.exp.dose.status=None;}
                s.exp.dose.message="EXP rejected the Dosing request or its reply was unavailable".into();
            }
            if r.is_err() && cmd.text.starts_with("rba_ctl burn_") {
                s.exp.burn_armed_until = None;
                s.live.send(proto::rba_stat(), Why::Refresh);
            }
            if r.is_err() && (cmd.ty, cmd.addr) == (1, 0x19) {
                s.exp.motor_mode_verified = [false; 2];
                s.exp.motor_limits_verified = [false; 2];
            }
            if r.is_err() && (cmd.ty, cmd.addr) == (4, 0) {
                clear_exp_payload(s);
            }
            if r.is_err() && (cmd.ty, cmd.addr) == (4, 2) {
                // Stale or missing housekeeping snapshot: show n/a rather than the last value.
                let o = &mut s.obc;
                o.temp_onboard = f32::NAN;
                o.ntc = [f32::NAN; 4];
                o.bme_t = f32::NAN;
            }
            if !r.text.is_empty() && matches!(d.why, Why::Action(_)) && !r.is_err() && cmd.ty == 2 {
                summary = format!(
                    "{} | {}",
                    summary,
                    first_line(r.text.split_once('\n').map_or("", |x| x.1))
                );
            }
            if matches!(d.why, Why::Action(_)) && !r.ok && !r.is_err() {
                lvl = Level::Warn;
            }
            s.live.record(Txn {
                clock,
                why: why.clone(),
                cmd: cmd.text.clone(),
                ty: cmd.ty,
                addr: cmd.addr,
                tx: r.tx.clone(),
                rx: r.rx.clone(),
                ms: r.ms,
                ok: !r.is_err() && !mcu_error,
                summary: summary.clone(),
            });
            if !r.is_err() && !mcu_error {
                if let Why::Action(id) = &d.why {
                    match id.as_str() {
                        "exp.pc_datalog" => s.exp.pc_datalog = cmd.payload.get(5) == Some(&1),
                        "exp.pc_resume" => s.exp.pc_resume = cmd.payload.get(5) == Some(&1),
                        _ => {}
                    }
                    if cmd.ty == 1 && cmd.addr == 0x1a && r.payload.len() == 4 {
                        match cmd.payload.as_slice() {
                            [2, ch @ 1..=2, 1, ..] => {
                                let wire = (*ch - 1) as usize;
                                s.exp.burn_armed_until = Some((wire, s.t + 5.0));
                                s.exp.burn_state = "ARMED".into();
                                s.exp.burn_active_wire = Some(wire);
                            }
                            [2, ch @ 1..=2, 2, ..] => {
                                s.exp.burn_armed_until = None;
                                s.exp.burn_state = "FIRING".into();
                                s.exp.burn_active_wire = Some((*ch-1) as usize);
                                s.live.burn_verify_until = Some(s.t + 35.0);
                                s.live.burn_verify_at = s.t + 0.5;
                            }
                            [0xA2, 1, 6, ..] => {
                                s.exp.burn_armed_until = None;
                                s.exp.burn_state = "IDLE".into();
                                s.exp.burn_active_wire = None;
                            }
                            _ => {}
                        }
                        if id != "exp.burn_arm" {
                            s.live.send(proto::rba_stat(), Why::Refresh);
                        }
                    }
                    if cmd.ty == 1 && cmd.addr == 0x17 && r.payload.len() == 4 {
                        if cmd.payload[0]==4 {
                            let i=(cmd.payload[1]-1) as usize;
                            s.live.send(proto::fld_flow(i,0x16,4,0), Why::Refresh);
                            if cmd.payload[2]==3 { s.live.send(proto::fld_flow(i,0x16,5,0), Why::Refresh); }
                        } else {
                            s.live.send(proto::fld_stat(), Why::Action("exp.fluidic_readback".into()));
                        }
                    }
                    if cmd.ty==2 && cmd.payload.first()==Some(&1) && (cmd.addr==2 || (cmd.addr==1 && cmd.payload[2]==1)) {
                        if cmd.addr==1 {s.live.send(proto::dosing_cfg(2,&s.exp.dose).unwrap(),Why::Refresh);}
                        s.exp.dose.watch=true;
                        s.exp.dose.queried=s.t;
                        s.live.send(proto::dosing_cfg(3,&s.exp.dose).unwrap(),Why::Refresh);
                    } else if cmd.ty == 2 && cmd.addr == 2 {
                        s.live.send(proto::exp_stat(), Why::Refresh);
                    } else if cmd.ty == 2
                        && cmd.addr == 1 && cmd.payload.first()==Some(&2) && cmd.payload.get(2)!=Some(&12)
                        && !matches!(
                            id.as_str(),
                            "exp.pc_flow_policy_apply" | "exp.pc_profile_apply"
                        )
                    {
                        s.live.send(proto::exp_stat(), Why::Refresh);
                    }
                }
            }
            if let Why::Action(id) = &d.why {
                if id == "exp.pc_profile_apply" {
                    if !r.is_err() && !mcu_error && cmd.payload.len() == 32 && cmd.payload[2] == 6 {
                        let target = cmd.payload[3] as usize;
                        let index = cmd.payload[4].saturating_sub(1) as usize;
                        if target == 0 && index == 16 {
                            let bytes = &cmd.payload[5..28];
                            let len = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
                            if let Ok(name) = std::str::from_utf8(&bytes[..len]) {
                                s.exp.pc_name_applied = Some(name.into());
                                s.exp.pc_name_dirty = s.exp.pc_name_draft != name;
                            }
                        } else if target < 4 && index < 16 {
                            let value = i32::from_le_bytes(cmd.payload[5..9].try_into().unwrap());
                            sync_pc_field(&mut s.exp, target, index, value);
                        }
                    }
                    s.exp.pc_apply_pending = s.exp.pc_apply_pending.saturating_sub(1);
                    if s.exp.pc_apply_pending == 0 {
                        s.live.send(proto::exp_stat(), Why::Refresh);
                    }
                }
            }
            if let Why::Action(id) = &d.why {
                s.log(
                    sub_of(id),
                    lvl,
                    format!("{} -> {summary} ({} ms)", cmd.text, r.ms),
                );
            }
            if matches!(&d.why, Why::Action(id) if id.starts_with("heater.preflight.")) {
                if let Some(id) = s.live.heater_preflight.take() {
                    let i = (cmd.payload[0] & 3) as usize;
                    if !r.is_err() && r.payload.len() == 1 && s.exp.ht_status_seen[i] {
                        s.live_action(&id, Act::Run);
                    } else {
                        s.log(
                            Sub::Exp,
                            Level::Err,
                            format!("{id}: heater status unavailable"),
                        );
                    }
                }
            }
        }
    }
}

fn apply_mipi_ack(s: &mut Sim, cmd: &Cmd, reply: &Reply) -> (Level, String) {
    s.live.mipi_request_pending = false;
    let capture = cmd.addr == 0x11;
    if !reply.ok || reply.ack != 1 || reply.code != cmd.addr || (capture && reply.payload.len()!=4) || (!capture && reply.payload!=cmd.payload) {
        s.live.finish_mipi();
        let note = format!("MIPI request refused or unconfirmed (code 0x{:02X})", reply.code);
        if capture {
            s.obc.mipi_shot.state = ShotState::Failed;
            s.obc.mipi_shot.note = note.clone();
        }
        return (Level::Err, note);
    }
    let target = u32::from(capture) | (u32::from(cmd.payload[1]-1) << 1)
        | (u32::from(cmd.payload[2]) << 2) | (u32::from(cmd.payload[4] & 63) << 4);
    s.live.mipi_job = Some((target, s.t, s.t, capture));
    if capture {
        s.obc.mipi_shot.state = ShotState::Capturing;
        s.obc.mipi_shot.path.clear();
        s.obc.mipi_shot.bytes = 0;
        s.obc.mipi_shot.note = "MIPI capture accepted".into();
    }
    (Level::Info, "MIPI request accepted".into())
}

fn update_mipi_summary(s: &mut Sim, word: u16) -> (Level, String) {
    let state = (word >> 4) & 3;
    let target = u32::from(word >> 6);
    if let Some((expected, _, _, capture)) = s.live.mipi_job {
        if state == 0 || target != expected {
            s.live.finish_mipi();
            let note = "MIPI request no longer present in OBC status";
            if capture {
                s.obc.mipi_shot.state = ShotState::Failed;
                s.obc.mipi_shot.note = note.into();
            }
            return (Level::Warn, note.into());
        }
        if state != 1 { s.live.finish_mipi(); }
    } else if s.live.mipi_request_pending || s.live.last_mipi_summary == Some(word >> 4) {
        return (Level::Info, "Camera status updated".into());
    }
    s.live.last_mipi_summary = Some(word >> 4);
    if state == 0 {
        return (Level::Info, "Camera status updated".into());
    }
    let board = ((word >> 7) & 1) as usize;
    let sensor = ((word >> 8) & 3) as usize;
    let capture = word & 64 != 0;
    let operation = if capture { "capture" } else { "route" };
    let phase = ["idle","running","done","failed"][state as usize];
    let note = format!("MIPI {} sensor {sensor}: {operation} {phase}", board + 1);
    if state == 2 { s.obc.mipi_route = Some((board, sensor)); }
    if capture {
        s.obc.mipi_shot.state = match state {
            1 => ShotState::Capturing,
            2 => ShotState::Saved,
            _ => ShotState::Failed,
        };
        s.obc.mipi_shot.path.clear();
        s.obc.mipi_shot.bytes = 0;
        s.obc.mipi_shot.note = note.clone();
    }
    (if state == 3 { Level::Err } else { Level::Info }, note)
}

fn apply_gui_hw(s: &mut Sim, why: &Why, cmd: &Cmd, r: &Reply) -> (Level, String) {
    let id = match why {
        Why::Action(id) => id.as_str(),
        _ => "",
    };
    if id == "obc.mipi_capture" && !r.ok {
        s.obc.mipi_shot.state = ShotState::Failed;
        s.obc.mipi_shot.note = first_line(&r.text);
        return (Level::Err, "MIPI capture or PNG conversion failed".into());
    }
    match id {
        "obc.mipi_capture" => {
            let mut args = cmd.text.split_whitespace().rev();
            let sn = args
                .next()
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|&v| v < 4)
                .unwrap_or(0);
            let c = args
                .next()
                .and_then(|v| v.parse::<usize>().ok())
                .and_then(|v| v.checked_sub(1))
                .filter(|&v| v < 2)
                .unwrap_or(0);
            s.obc.mipi[c] = true;
            s.obc.mipi_route = Some((c, sn));
            if id == "obc.mipi_capture" {
                let sh = &mut s.obc.mipi_shot;
                if let Some(saved) = r.text.rsplit_once("Saved ").map(|(_, tail)| tail.trim()) {
                    let (path, size) = saved.split_once(" (").unwrap_or((saved, ""));
                    sh.path = path.to_string();
                    sh.bytes = size
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    sh.state = ShotState::Saved;
                    sh.note = format!("camera {} sensor {}, PNG from BG10 RAW", c + 1, sn);
                } else {
                    sh.state = ShotState::Failed;
                    sh.note = "capture returned no saved file path".into();
                    return (Level::Err, sh.note.clone());
                }
            }
        }
        _ => {}
    }
    (Level::Ok, first_line(&r.text))
}

fn note_link_error(s: &mut Sim, what: &str, e: &str) {
    s.exp.motor_mode_verified = [false; 2];
    s.exp.motor_limits_verified = [false; 2];
    s.exp.power_off_request = None;
    s.live.power_owner_check = None;
    s.live.power_intent = None;
    s.live.power_generation = s.live.power_generation.wrapping_add(1);
    let first = s.live.connected || s.live.last_err.is_empty();
    s.live.connected = false;
    if s.live.last_err != e {
        s.live.last_err = e.to_string();
        if first {
            s.log(Sub::Obc, Level::Err, format!("{what}: {e}"));
        }
    }
    s.obc.fsw_up = false;
    s.obc.bme_gas = None;
    s.exp.link = false;
    s.pdu.online = false;
    s.pdu.status = None;
    s.pdu.power_valid = [[false; 2]; 4];
    s.pdu.temp = f32::NAN;
    s.pdu.poll_age = f64::NAN;
}

pub fn default_target(mode: Mode) -> String {
    match mode {
        Mode::Rs422 => {
            std::env::var("DAL_OBC_RS422_SOCKET").unwrap_or_else(|_| DEFAULT_RS422.into())
        }
        _ => std::env::var("DAL_FLIGHT_CONSOLE_SOCKET").unwrap_or_else(|_| DEFAULT_CONSOLE.into()),
    }
}

#[cfg(test)]
mod pc_panel_tests {
    use super::*;
    #[test]
    fn pc_controls_use_native_icd_frames() {
        let mut s = Sim::new();
        s.live.mode = Mode::Rs422;
        let map = plan(&mut s, "exp.pc_map_apply", &Act::Run)
            .unwrap()
            .remove(0);
        assert_eq!((map.ty, map.addr, map.payload.len()), (2, 1, 32));
        assert_eq!(&map.payload[..7], &[2, 1, 1, 0, 1, 2, 3]);
        s.exp.pc_case = 2;
        let run = plan(&mut s, "exp.pc_test", &Act::Run).unwrap().remove(0);
        assert_eq!((run.ty, run.addr), (2, 2));
        assert_eq!(&run.payload[..4], &[2, 1, 3, 2]);
    }
    #[test]
    fn flow_policy_encodes_threshold_action_and_grace_in_exp_cfg() {
        let mut s = Sim::new();
        s.exp.pc_target = 1;
        s.exp.pc_minflow_milli[0] = 12_500;
        s.exp.pc_flow_delay_ms[0] = 800;
        s.exp.pc_fail_samples[0] = 3;
        s.exp.pc_flow_action[0] = 1;
        let cmds = plan(&mut s, "exp.pc_flow_policy_apply", &Act::Run).unwrap();
        assert_eq!(cmds.len(), 5);
        assert_eq!(
            cmds.iter().map(|c| c.payload[4]).collect::<Vec<_>>(),
            [2, 14, 15, 3, 13]
        );
        assert!(cmds
            .iter()
            .all(|c| (c.ty, c.addr, c.payload[3]) == (2, 1, 1)));
        assert_eq!(&cmds[0].payload[5..9], &12500u32.to_le_bytes());
        assert_eq!(cmds[0].text, "exp_cfg profile test minflow 12.500");
        assert_eq!(cmds[3].text, "exp_cfg profile test flow_action warn");
        s.exp.pc_target = 3;
        assert_eq!(
            plan(&mut s, "exp.pc_flow_policy_apply", &Act::Run)
                .unwrap()
                .len(),
            4
        );
        s.exp.pc_target = 0;
        assert!(plan(&mut s, "exp.pc_flow_policy_apply", &Act::Run).is_err());
    }

    #[test]
    fn invalid_pc_map_and_profile_are_rejected_before_send() {
        let mut s = Sim::new();
        s.exp.pc_valves = [0, 0, 2, 3];
        assert!(plan(&mut s, "exp.pc_map_apply", &Act::Run).is_err());
        s.exp.pc_target = 0;
        s.exp.pc_field = 0;
        assert!(plan(&mut s, "exp.pc_profile_apply", &Act::Run).is_err());
    }

    #[test]
    fn profile_apply_sends_only_changed_fields_for_selected_profile() {
        let mut s = Sim::new();
        s.exp.pc_target = 1;
        s.set_num("exp.pc_duration", 12_000);
        s.set_num("exp.pc_minflow", 12_500);
        s.set_idx("exp.pc_flow_action", 1);
        let cmds = plan(&mut s, "exp.pc_profile_apply", &Act::Run).unwrap();
        assert_eq!(
            cmds.iter().map(|c| c.payload[4]).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(cmds[1].text, "exp_cfg profile test minflow 12.500");
        sync_pc_field(&mut s.exp, 1, 0, 12_000);
        sync_pc_field(&mut s.exp, 1, 1, 12_500);
        let cmds = plan(&mut s, "exp.pc_profile_apply", &Act::Run).unwrap();
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].text, "exp_cfg profile test flow_action warn");
        s.exp.pc_target = 2;
        assert!(plan(&mut s, "exp.pc_profile_apply", &Act::Run).is_err());
    }

    #[test]
    fn profile_readback_preserves_unapplied_draft() {
        let mut s = Sim::new();
        s.exp.pc_target = 1;
        sync_pc_field(&mut s.exp, 1, 13, 500);
        s.set_num("exp.pc_flow_delay", 800);
        sync_pc_field(&mut s.exp, 1, 13, 500);
        assert_eq!(s.exp.pc_fields[1][13], 800);
        assert!(s.exp.pc_dirty[1][13]);
        sync_pc_field(&mut s.exp, 1, 13, 800);
        assert!(!s.exp.pc_dirty[1][13]);
    }

    #[test]
    fn global_profile_name_is_sent_after_changed_numeric_fields() {
        let mut s = Sim::new();
        s.exp.pc_target = 0;
        s.set_num("exp.pc_pump_off_settle", 800);
        s.stage_pc_name("MISSION_A".into());
        let cmds = plan(&mut s, "exp.pc_profile_apply", &Act::Run).unwrap();
        assert_eq!(
            cmds.iter().map(|c| c.payload[4]).collect::<Vec<_>>(),
            [10, 17]
        );
        assert_eq!(cmds[1].text, "exp_cfg profile global name MISSION_A");
        assert_eq!(&cmds[1].payload[5..15], b"MISSION_A\0");
        s.stage_pc_name("bad name".into());
        assert!(plan(&mut s, "exp.pc_profile_apply", &Act::Run).is_err());
    }

    #[test]
    fn pump_and_volume_settings_are_configurable_for_each_pc_run() {
        let mut s = Sim::new();
        for (target, name) in [(1, "test"), (2, "replace"), (3, "circulation")] {
            s.exp.pc_target = target;
            s.set_num("exp.pc_pump_freq", 240);
            s.set_num("exp.pc_pump_volt", 110);
            s.set_num("exp.pc_volume", 1_500_250);
            let cmds = plan(&mut s, "exp.pc_profile_apply", &Act::Run).unwrap();
            assert_eq!(
                cmds.iter().map(|c| c.payload[4]).collect::<Vec<_>>(),
                [4, 5, 6]
            );
            assert!(cmds
                .iter()
                .all(|c| (c.ty, c.addr, c.payload[3]) == (2, 1, target as u8)));
            assert_eq!(cmds[0].text, format!("exp_cfg profile {name} pump_freq 240"));
            assert_eq!(cmds[1].text, format!("exp_cfg profile {name} pump_volt 110"));
            assert_eq!(
                cmds[2].text,
                format!("exp_cfg profile {name} volume 1500.250")
            );
            assert_eq!(&cmds[2].payload[5..9], &1_500_250u32.to_le_bytes());
        }
        s.exp.pc_target = 1;
        s.set_num("exp.pc_pump_freq", 2_000);
        assert!(plan(&mut s, "exp.pc_profile_apply", &Act::Run).is_err());
    }
}

#[cfg(test)]
mod exp_reset_tests {
    use super::*;
    #[test]
    fn reset_uses_system_command() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            for (id, object, action) in [("exp.reset",3,1)] {
                assert!(unwired_in(mode, id).is_none(), "{id}");
                let c = plan(&mut s, id, &Act::Run).unwrap().remove(0);
                assert_eq!((c.ty, c.addr, c.payload), (1, 1, vec![object,action,0,0,0,0,0,0]));
                assert_eq!(s.live.pending, 0);
            }
        }
    }
}

#[cfg(test)]
mod sensor_action_tests {
    use super::*;
    #[test]
    fn edits_stay_local_and_set_targets_only_one_sensor() {
        let mut s = Sim::new();
        assert!(is_local("exp.sensor_filter"));
        s.set_idx("exp.sensor_filter", 7);
        assert!(s.exp.sensor_actual.is_none());
        let commands = plan(&mut s, "exp.sensor_set_bme", &Act::Run).unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].payload, vec![1, 0, 2, 3, 1, 7, 0, 0]);
        assert_eq!(
            plan(&mut s, "exp.sensor_get", &Act::Run).unwrap()[0]
                .payload
                .len(),
            0
        );
        assert_eq!(
            plan(&mut s, "exp.sensor_imu_read", &Act::Run).unwrap()[0].payload,
            vec![3]
        );
    }
}

#[cfg(test)]
mod pdu_status_tests {
    use super::*;
    fn reply(valid: u16, tps: u8, age: u32) -> Reply {
        let mut p = vec![0, 2, 4, 0, 0, 128];
        for i in 0..4u16 {
            let f = if valid == 0 {
                0
            } else if i == 0 {
                0x1c
            } else if i == 1 {
                0x1d
            } else {
                0x14
            };
            p.extend_from_slice(&(i | 5 << 4 | f << 7).to_le_bytes());
            p.extend_from_slice(&12000u16.to_le_bytes());
            p.extend_from_slice(&10i16.to_le_bytes());
        }
        p.extend_from_slice(&valid.to_le_bytes());
        p.extend_from_slice(&0u16.to_le_bytes());
        p.extend_from_slice(&[2, tps]);
        p.extend_from_slice(&251i16.to_le_bytes());
        p.extend_from_slice(&age.to_le_bytes());
        p.extend_from_slice(&12000u16.to_le_bytes());
        p.extend_from_slice(&0u16.to_le_bytes());
        Reply {
            ack: 1,
            code: 4,
            payload: p,
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 1,
        }
    }
    #[test]
    fn rs422_applies_pdu_temperature_mode_and_validity() {
        let mut s = Sim::new();
        s.live.mode = Mode::Rs422;
        let r = reply(1 | 2 | 4 | 8 | 64, 1, 3000);
        assert_ne!(decode(&mut s, &proto::pwr_stat(), &r).0, Level::Err);
        assert!(s.pdu.online);
        assert_eq!(s.pdu.temp, 25.1);
        assert_eq!(s.pdu.mode, 2);
        assert_eq!(s.pdu.status.unwrap().tps, 1);
        assert_eq!(s.pdu.poll_age, 3.0);
        assert!(s.pdu.power_valid[0][0]);
        assert!(!s.pdu.power_valid[1][1]);
        let r = reply(0, 0, u32::MAX);
        decode(&mut s, &proto::pwr_stat(), &r);
        assert!(!s.pdu.online);
        assert!(s.pdu.temp.is_nan());
        assert!(s.pdu.poll_age.is_nan());
        assert_eq!(s.pdu.power_valid, [[false; 2]; 4]);
    }
    #[test]
    fn old_payload_and_invalid_trailer_are_rejected() {
        let mut s = Sim::new();
        let mut r = reply(0, 0, u32::MAX);
        r.payload[1] = 1;
        assert_eq!(decode(&mut s, &proto::pwr_stat(), &r).0, Level::Err);
        r.payload[1] = 2;
        let n = r.payload.len();
        r.payload[n - 1] = 1;
        assert_eq!(decode(&mut s, &proto::pwr_stat(), &r).0, Level::Err);
    }
}

#[cfg(test)]
mod heating_pi_tests {
    use super::*;
    #[test]
    fn ir_temp_panel_routes_both_profile_indices() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut sim = Sim::new();
            sim.live.mode = mode;
            sim.enter_live();
            for channel in 0..2 {
                sim.exp.cam_sel = channel;
                sim.exp.camera[channel].pi_draft.max_duty = 80;
                for (id,object,addr) in [("exp.profile_read",3,0x13),("exp.profile_set",0xa3,0x13),
                                          ("exp.profile_start",3,0x14),("exp.profile_stop",3,0x14)] {
                    let cmds=plan(&mut sim,id,&Act::Run).unwrap();
                    assert_eq!((cmds[0].ty,cmds[0].addr),(1,addr));
                    assert_eq!(&cmds[0].payload[..2], &[object,channel as u8+1]);
                    if object==0xa3 { assert_eq!(cmds[0].payload[18],80); }
                    assert_eq!((cmds[1].ty,cmds[1].addr),(1,0x15));
                    assert!(cmds[1].payload.is_empty());
                }
            }
        }
    }

    #[test]
    fn heating_settings_and_commands_are_independent_per_camera_in_live_mode() {
        for mode in [Mode::Console, Mode::Rs422] {
            let mut s=Sim::new(); s.live.mode=mode; s.enter_live();
            for i in 0..2 {
                s.exp.cam_sel=i; s.exp.camera[i].pi_draft.x=10+i as i32;
                let config=plan(&mut s,"exp.cam_pi_set",&Act::Run).unwrap().remove(0);
                assert_eq!((config.ty,config.addr,config.payload.len()),(1,0x13,32));
                assert_eq!(&config.payload[..8], &[0xa3,i as u8+1,0,i as u8,10+i as u8,12,1,1]);
                assert!(plan(&mut s,"exp.cam_pi_start",&Act::Run).is_ok());
                let mut applied=config.payload.clone(); applied[0]=3;
                let reply=Reply { ack:2,code:0x13,payload:applied,text:String::new(),ok:true,tx:String::new(),rx:String::new(),ms:1 };
                decode(&mut s,&config,&reply);
                for (id, action) in [("exp.cam_pi_start",1),("exp.cam_pi_stop",0)] {
                    let commands=plan(&mut s,id,&Act::Run).unwrap();
                    assert_eq!(commands.len(),2);
                    assert_eq!((commands[0].ty,commands[0].addr),(1,0x14));
                    assert_eq!(commands[0].payload,[3,i as u8+1,action,0,0,0,0,0]);
                    assert_eq!((commands[1].ty,commands[1].addr),(1,0x15));
                }
            }
        }
    }
}

#[cfg(test)]
mod exp_native_telemetry_tests {
    use super::*;
    fn reply() -> Reply {
        let mut payload = vec![0; 57];
        payload[4] = 1; // Other groups can be missing without hiding valid NTCs.
        for at in (9..57).step_by(2) {
            payload[at..at + 2].copy_from_slice(&i16::MIN.to_le_bytes());
        }
        for at in [27, 29, 53, 55] {
            payload[at..at + 2].copy_from_slice(&u16::MAX.to_le_bytes());
        }
        for (at, n) in [
            (9, 1200i16),
            (11, -1234),
            (13, 5000),
            (15, -6038),
            (17, -5982),
            (19, 0),
            (21, 2510),
            (25, 2222),
            (27, 10132),
            (29, 4850),
            (45, 1925),
            (47, -123),
            (49, 2150),
            (51, 234),
        ] {
            payload[at..at + 2].copy_from_slice(&n.to_le_bytes());
        }
        Reply {
            ack: 4,
            code: 0,
            payload,
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 1,
        }
    }
    fn receive(s: &mut Sim, result: Result<Reply, String>) {
        apply(
            s,
            Done {
                deferred: false,
                cmd: Some(proto::tm_get()),
                why: Why::Poll,
                state: None,
                result,
            },
        );
    }
    #[test]
    fn native_ntcs_arrive_in_both_modes_and_do_not_use_obc_temperatures() {
        let commands = poll_set();
        let cmd = commands.iter().find(|c| c.text == "tm_get").unwrap();
        assert_eq!((cmd.ty, cmd.addr, cmd.payload.len()), (4, 0, 0));
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            s.enter_live();
            s.obc.ntc = [10.0, 20.0, 30.0, 40.0];
            receive(&mut s, Ok(reply()));
            assert_eq!(s.exp.ntc, [-60.38, -59.82, 0.0, 25.1]);
            assert_eq!(s.exp.board_t, -12.34);
            assert_eq!(s.obc.ntc, [10.0, 20.0, 30.0, 40.0]);
            assert_eq!(
                (s.exp.bme_t, s.exp.bme_p_pa, s.exp.bme_rh),
                (22.22, 101320, 48.5)
            );
            assert_eq!(s.exp.flow, [-0.123, 0.234]);
            let mut missing = reply();
            missing.payload[17..19].copy_from_slice(&i16::MIN.to_le_bytes());
            receive(&mut s, Ok(missing));
            assert_eq!(s.exp.ntc[0], -60.38);
            assert!(s.exp.ntc[1].is_nan());
            assert_eq!(s.exp.ntc[2], 0.0);
        }
    }
    #[test]
    fn tm_get_updates_obc_boot_count_in_both_live_modes() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            s.enter_live();
            assert_eq!(s.obc.boot_count, None);
            for count in [0_u32, 21, 0x12345678] {
                let mut tm = reply();
                tm.payload[5..9].copy_from_slice(&count.to_le_bytes());
                receive(&mut s, Ok(tm));
                assert_eq!(s.obc.boot_count, Some(count));
            }
        }
    }

    #[test]
    fn malformed_or_failed_tm_get_clears_old_exp_measurements() {
        let mut s = Sim::new();
        s.live.mode = Mode::Rs422;
        s.enter_live();
        let mut short = reply();
        short.payload.pop();
        let mut err = reply();
        err.ack = 0xff;
        err.code = 1;
        err.payload.clear();
        err.ok = false;
        for failure in [Ok(short), Ok(err), Err("UART timeout".into())] {
            receive(&mut s, Ok(reply()));
            assert!(s.exp.ntc[0].is_finite());
            receive(&mut s, failure);
            assert!(s.exp.ntc.iter().all(|v| v.is_nan()));
            assert!(s.exp.board_t.is_nan() && s.exp.bme_t.is_nan());
            assert!(s.exp.flow.iter().all(|v| v.is_nan()));
        }
    }
}

#[cfg(test)]
mod power_off_confirmation_tests {
    use super::*;
    fn native(on: u16, known: u16, failed: u16) -> Reply {
        let mut payload = vec![4];
        for n in [on, known, failed] {
            payload.extend_from_slice(&n.to_le_bytes());
        }
        Reply {
            ack: if failed != 0 && known == 7 { 0xff } else { 1 },
            code: if failed != 0 && known == 7 { 1 } else { 3 },
            payload,
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 1,
        }
    }
    fn text_reply(text: &str) -> Reply {
        let mut r = native(0, 0, 0);
        r.ack = 2;
        r.code = 0x0c;
        r.payload = vec![0];
        r.payload
            .extend_from_slice(&(text.len() as u16).to_le_bytes());
        r.payload.extend_from_slice(text.as_bytes());
        r
    }
    fn owner_reply(s: &mut Sim, text: &str) {
        let (generation, mask) = s.live.power_owner_check.unwrap();
        inspect_exp_power_off(
            s,
            &proto::exp_run("power_all_get"),
            &Why::Action(format!("exp.power_owner_check:{generation}:{mask}")),
            &text_reply(text),
        );
    }
    const OWNED:&str="Power 12V_EXP requested=ON observed=UNKNOWN phase=ON_REQUESTED last=OK seq=1\n  owners=1 epoch=0 forced_off=0\nPower SLN HD requested=ON observed=UNKNOWN phase=ON_REQUESTED last=OK seq=1\n  owners=1 epoch=0 forced_off=0\nPower MOTOR requested=ON observed=UNKNOWN phase=ON_REQUESTED last=REFUSED seq=1\n  owners=2 epoch=0 forced_off=0\n";
    #[test]
    fn both_modes_verify_ownership_before_offering_force_and_confirm_only_failed_rails() {
        for mode in [Mode::Console, Mode::Rs422] {
            let mut s = Sim::new();
            s.live.mode = mode;
            s.live.connected = true;
            let cmd = proto::pwr_en_mask(Board::Exp, 7, false, false);
            note_exp_power_intent(&mut s, &cmd);
            let mut reply = native(4, 7, 4);
            reply.ok = mode != Mode::Console;
            inspect_exp_power_off(
                &mut s,
                &cmd,
                &Why::Action("exp.power_all_off".into()),
                &reply,
            );
            assert!(s.exp.power_off_request.is_none());
            assert!(s.live.power_owner_check.is_none());
            assert!(s.exp.power_off_request.is_none());
        }
    }
    #[test]
    fn errors_unknown_readback_on_and_forced_requests_never_offer_force() {
        for (cmd, reply) in [
            (proto::pwr_en(Board::Exp, 2, false, false), native(0, 7, 0)),
            (proto::pwr_en(Board::Exp, 2, false, false), native(4, 0, 4)),
            (proto::pwr_en(Board::Exp, 2, true, false), native(0, 7, 4)),
            (proto::pwr_en(Board::Exp, 2, false, true), native(4, 7, 4)),
            (proto::pwr_en(Board::Pdu, 1, false, false), native(4, 7, 4)),
        ] {
            let mut s = Sim::new();
            note_exp_power_intent(&mut s, &cmd);
            inspect_exp_power_off(&mut s, &cmd, &Why::Action("exp.motor".into()), &reply);
            assert!(s.live.power_owner_check.is_none() && s.exp.power_off_request.is_none());
        }
        let mut s = Sim::new();
        let cmd = proto::pwr_en(Board::Exp, 2, false, false);
        note_exp_power_intent(&mut s, &cmd);
        let mut r = native(4, 7, 4);
        r.ack = 0xff;
        r.code = 3;
        inspect_exp_power_off(&mut s, &cmd, &Why::Action("exp.motor".into()), &r);
        assert!(s.live.power_owner_check.is_none());
    }
    #[test]
    fn owner_check_is_strict_scoped_and_invalidated_by_new_intent_or_link_failure() {
        let command = proto::pwr_en(Board::Exp, 0, false, false);
        for text in [
            "Power 12V_EXP requested=ON last=OK\n owners=2",
            "Power 12V_EXP requested=ON last=REFUSED\n owners=0",
            "Power 12V_EXP requested=OFF last=REFUSED\n owners=2",
            "Power 12V_EXP requested=ON last=REFUSED\nPower MOTOR requested=ON last=REFUSED\n owners=2",
        ] {
            let mut s=Sim::new();note_exp_power_intent(&mut s,&command);
            inspect_exp_power_off(&mut s,&command,&Why::Action("exp.exp12v".into()),&native(1,7,1));
            owner_reply(&mut s,text);assert!(s.exp.power_off_request.is_none());
        }
        let command = proto::pwr_en(Board::Exp, 2, false, false);
        let mut s = Sim::new();
        note_exp_power_intent(&mut s, &command);
        inspect_exp_power_off(
            &mut s,
            &command,
            &Why::Action("exp.motor".into()),
            &native(4, 7, 4),
        );
        let (generation, mask) = s.live.power_owner_check.unwrap();
        note_exp_power_intent(&mut s, &proto::pwr_en(Board::Exp, 2, true, false));
        inspect_exp_power_off(
            &mut s,
            &proto::exp_run("power_all_get"),
            &Why::Action(format!("exp.power_owner_check:{generation}:{mask}")),
            &text_reply(OWNED),
        );
        assert!(s.exp.power_off_request.is_none());
        s.exp.power_off_request = Some(crate::sim::PowerOffRequest {
            mask: 4,
            confirm_selected: true,
        });
        note_link_error(&mut s, "UART", "timeout");
        assert!(s.exp.power_off_request.is_none() && s.live.power_owner_check.is_none());
    }
}

#[cfg(test)]
mod motor_init_tests {
    use super::*;

    #[test]
    fn init_requires_only_motor_power_in_both_live_modes() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut sim = Sim::new();
            sim.live.mode = mode;
            sim.exp.motor = false;
            assert!(plan(&mut sim, "exp.drv_init", &Act::Run).is_err());
            sim.exp.motor = true;
            let commands = plan(&mut sim, "exp.drv_init", &Act::Run).unwrap();
            assert_eq!(commands.len(), 1);
            assert_eq!(commands[0].text, proto::rba_init().text);
            assert_eq!(commands[0].payload, proto::rba_init().payload);
        }
    }
}

#[cfg(test)]
mod obc_gas_tests {
    use super::*;
    #[test]
    fn gas_is_unsigned_ohms_and_requires_bme_and_gas_validity() {
        let mut s = Sim::new();
        let cmd = proto::tm_obc_get();
        let mut r = Reply {
            ack: 4,
            code: 2,
            payload: vec![0; 64],
            text: String::new(),
            ok: true,
            tx: String::new(),
            rx: String::new(),
            ms: 0,
        };
        for (valid, gas, expected) in [
            (0x60u16, 123456u32, Some(123456)),
            (0x60, u32::MAX, Some(u32::MAX)),
            (0x20, 123456, None),
            (0x40, 123456, None),
            (0x60, 0, None),
        ] {
            r.payload[0..2].copy_from_slice(&valid.to_le_bytes());
            r.payload[28..32].copy_from_slice(&gas.to_le_bytes());
            decode(&mut s, &cmd, &r);
            assert_eq!(s.obc.bme_gas, expected);
        }
        s.obc.bme_gas = Some(123456);
        note_link_error(&mut s, "test", "disconnected");
        assert_eq!(s.obc.bme_gas, None);
    }
}

#[cfg(test)]
mod obc_reboot_command_tests {
    use super::*;
    #[test]
    fn board_actions_use_system_command() {
        for mode in [Mode::Rs422, Mode::Console] {
            let mut s = Sim::new();
            s.live.mode = mode;
            for (id, object, action) in [("obc.reboot",2,1), ("pdu.reset",4,1)] {
                assert!(unwired_in(mode, id).is_none(), "{id}");
                let c = plan(&mut s, id, &Act::Run).unwrap().remove(0);
                assert_eq!((c.ty, c.addr, c.payload), (1, 1, vec![object,action,0,0,0,0,0,0]));
                assert_eq!(s.live.pending, 0);
            }
        }
    }
}

#[cfg(test)]
mod dose_control_tests {
    use super::*;
    #[test]
    fn dose_live_actions_use_native_frames() {
        let mut s=Sim::new();
        for mode in [Mode::Console,Mode::Rs422] {
            s.live.mode=mode;
            for id in ["exp.dose_apply","exp.dose_stop","exp.dose_status"] {
                assert!(unwired_in(mode,id).is_none());
                for cmd in plan(&mut s,id,&Act::Run).unwrap() {
                    assert_eq!((cmd.ty,cmd.payload[0]),(2,1));
                }
            }
        }
        let set=plan(&mut s,"exp.dose_apply",&Act::Run).unwrap().remove(0);
        let mut actual=set.payload.clone();
        actual[2]=2;
        assert!(s.exp.dose.receive_record(2,&actual,s.t));
        let mut status=[0;32];
        status[..6].copy_from_slice(&[1,1,3,0,0,4]);
        assert!(s.exp.dose.receive_record(3,&status,s.t));
        for (id,step) in [("exp.dose_all",0),("exp.dose_b1",1),("exp.dose_b2",2),("exp.dose_b3",3)] {
            let run=plan(&mut s,id,&Act::Run).unwrap().remove(0);
            assert_eq!(run.payload,[1,1,1,step,0,0,0,0]);
        }
    }
}

#[cfg(test)]
mod flow_readback_tests {
    use super::*;
    #[test]
    fn old_gui_snapshot_cannot_refresh_flow_validity_indefinitely() {
        let mut s = Sim::new();
        let old=Json::parse(r#"{"exp":{"online":true,"data_valid":true,"obc_timestamp":1,"sensor_valid_mask":1023,"sensor_status":[2,2,2,2,2,2,2,2,2,2],"sensor_age_ms":[0,0,0,0,0,0,0,0,0,0],"flow_ul_min":[1,2],"flow_temp_c":[20,21]}}"#).unwrap();
        apply_state(&mut s, &old);
        assert!(s.exp.flows.channels[0].current(s.t).is_none());
        assert_eq!(s.exp.flows.channels[0].health, "EXP link unavailable");
    }

}

#[cfg(test)]
mod mipi_rs422_tests {
    use super::*;
    #[test]
    fn capture_tracks_native_summary_without_overwriting_usb_or_accepting_another_target() {
        let mut s = Sim::new();
        let command=proto::mipi_capture(2, 3, 71);
        let ack=Reply { ack:1, code:0x11, ok:true, payload:vec![0;4], text:String::new(),
                        tx:String::new(), rx:String::new(), ms:1 };
        apply_mipi_ack(&mut s,&command,&ack);
        assert!(s.live.mipi_active());
        let identity=(7 << 10) | (3 << 8) | (1 << 7) | (1 << 6);
        update_mipi_summary(&mut s,identity | 0x10 | 3);
        assert_eq!(s.obc.mipi_shot.state,ShotState::Capturing);
        update_mipi_summary(&mut s,identity | 0x20 | 3);
        assert_eq!(s.obc.mipi_shot.state,ShotState::Saved);
        assert_eq!(s.obc.mipi_route,Some((1,3)));
        assert!(!s.live.mipi_active());
        s.obc.mipi_route = None; // Rail was switched off after capture.
        update_mipi_summary(&mut s, identity | 0x20);
        assert_eq!(s.obc.mipi_route, None);
        apply_mipi_ack(&mut s,&command,&ack);
        assert_eq!(update_mipi_summary(&mut s,(identity ^ 1024) | 0x20).0, Level::Warn);
        assert_eq!(s.obc.mipi_shot.state,ShotState::Failed);
    }

    #[test]
    fn deferred_housekeeping_is_excluded_from_round_errors() {
        let mut s = Sim::new();
        s.live.round = Some(Round {
            sent: 2,
            done: 0,
            ok: 0,
            manual: false,
            t0: Instant::now(),
        });
        s.round_progress(false, true);
        assert_eq!(s.live.round.as_ref().unwrap().sent, 1);
        s.round_progress(true, false);
        assert!(s.live.round.is_none());
        let update = s.live.last_update.as_ref().unwrap();
        assert_eq!((update.sent, update.ok), (1, 1));
    }
}
