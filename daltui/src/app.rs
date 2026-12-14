//! UI state and key handling. No drawing here.

use crate::controls::{Kind, Sub};
use crate::link::Mode;
use crate::sim::{Level, Sim, Val};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Home,
    Obc,
    Exp,
    Pdu,
    Log,
    Cfg,
}

#[cfg(test)]
mod pwm_editor_tests {
    use super::*;

    #[test]
    fn enter_edits_frequency_and_rejects_out_of_range_value() {
        for id in ["exp.ir0.pwm", "exp.ir1.pwm"] {
            let mut st = State::new();
            st.tab = Tab::Exp;
            st.page[Sub::Exp.idx()] = 4;
            let i = Sub::Exp
                .controls(4)
                .iter()
                .position(|c| c.id == id)
                .unwrap();
            st.activate(Sub::Exp, i, 0, false);
            for c in "12345".chars() {
                st.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            }
            st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(st.num_edit.is_none());
            assert!(matches!(st.sim.value(id), Val::Num(12345)));
            st.activate(Sub::Exp, i, 0, false);
            for c in "99".chars() {
                st.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            }
            st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(st.num_edit.is_some());
            assert!(matches!(st.sim.value(id), Val::Num(12345)));
        }
    }
}

#[cfg(test)]
mod motor_number_editor_tests {
    use super::*;

    #[test]
    fn step_count_and_speed_accept_direct_numeric_input() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 3;
        for (id, value, expected) in [("exp.msteps", "16,15", 680), ("exp.msteps", "8.075", 340), ("exp.msps", "150", 150)] {
            let i = Sub::Exp
                .controls(3)
                .iter()
                .position(|c| c.id == id)
                .unwrap();
            st.activate(Sub::Exp, i, 0, false);
            st.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            for c in value.chars() {
                st.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            }
            st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(st.num_edit.is_none());
            assert!(matches!(st.sim.value(id), Val::Num(n) if n == expected));
        }
    }

    #[test]
    fn motor_distance_respects_calibrated_travel() {
        use crate::controls::{motor_distance_steps, motor_mm, MOTOR_TRAVEL_STEPS};
        for steps in 1..=MOTOR_TRAVEL_STEPS {
            assert_eq!(motor_distance_steps(&motor_mm(steps)), Some(steps));
        }
        for invalid in ["0", "-1", "0.001", "16.15001"] {
            assert_eq!(motor_distance_steps(invalid), None);
        }
        let mut motor = State::new().sim.exp.motors[1];
        motor.referenced = true;
        motor.pos = 340.0;
        for steps in [-340, 340] { assert!(motor.check_move(steps).is_ok()); }
        for steps in [-341, 341] { assert!(motor.check_move(steps).is_err()); }
    }

    #[test]
    fn duty_cycle_typing_replaces_current_value_for_selected_motor() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 3;
        st.sim.exp.mc = 1;
        let i = Sub::Exp
            .controls(3)
            .iter()
            .position(|c| c.id == "exp.mdrive_pct")
            .unwrap();
        st.activate(Sub::Exp, i, 0, false);
        assert_eq!(
            st.num_edit.as_ref().map(|(_, value)| value.as_str()),
            Some("20")
        );
        for c in "35".chars() {
            st.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(st.num_edit.is_none());
        assert!(matches!(st.sim.value("exp.mdrive_pct"), Val::Num(35)));
        assert_eq!(st.sim.exp.motor_drive_pct, [20, 35]);
        assert_eq!(st.sim.exp.motor_drive_applied_pct, [20, 20]);
        assert!(st.sim.exp.motor_drive_dirty[1]);
    }

    #[test]
    fn inactive_motor_command_panel_blocks_action() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 3;
        st.sim.exp.motor_mode[1] = 1;
        let jog = Sub::Exp
            .controls(3)
            .iter()
            .position(|c| c.id == "exp.mjog")
            .unwrap();
        st.activate(Sub::Exp, jog, 0, false);
        assert!(!st.sim.exp.motors[1].running);
        assert!(st
            .log
            .last()
            .is_some_and(|line| line.text.contains("MANUAL")));
    }
}

impl Tab {
    pub const ALL: &'static [Tab] = &[Tab::Home, Tab::Obc, Tab::Exp, Tab::Pdu, Tab::Log, Tab::Cfg];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Home => "SYSTEM",
            Tab::Obc => "OBC",
            Tab::Exp => "EXP",
            Tab::Pdu => "PDU",
            Tab::Log => "LOG",
            Tab::Cfg => "CFG",
        }
    }
    pub fn sub(self) -> Option<Sub> {
        match self {
            Tab::Obc => Some(Sub::Obc),
            Tab::Exp => Some(Sub::Exp),
            Tab::Pdu => Some(Sub::Pdu),
            _ => None,
        }
    }
    fn step(self, d: isize) -> Tab {
        let n = Tab::ALL.len() as isize;
        let i = Tab::ALL.iter().position(|&t| t == self).unwrap_or(0) as isize;
        Tab::ALL[((i + d).rem_euclid(n)) as usize]
    }
}

pub struct LogLine {
    pub clock: String,
    pub sub: Sub,
    pub level: Level,
    pub text: String,
}

pub struct BurnRequest {
    pub wire: usize,
    pub deadline: Instant,
    pub fire_selected: bool,
}

pub struct ActionRequest {
    pub sub: Sub,
    pub id: &'static str,
    pub label: &'static str,
    pub confirm_selected: bool,
}

pub struct State {
    pub tab: Tab,
    pub sim: Sim,
    /// Current page per subsystem.
    pub page: [usize; 3],
    /// Selected control per subsystem and page (index into `Sub::controls`).
    pub sel: [[usize; 14]; 3],
    /// Last selected control in each of the two visible control panels.
    pub panel_sel: [[[usize; 3]; 14]; 3],
    pub burn_request: Option<BurnRequest>,
    pub action_request: Option<ActionRequest>,
    pub log: Vec<LogLine>,
    pub log_scroll: usize,
    pub cfg_sel: usize,
    pub cfg_ports: bool,
    pub experiment_page: bool,
    /// Overview row: 0 = housekeeping mode, 1 = UPDATE (manual only).
    pub home_sel: usize,
    pub cfg_edit: Option<String>,
    pub rtc_edit: Option<String>,
    pub pwm_edit: Option<String>,
    pub point_edit: Option<(usize, String, bool)>,
    pub offset_edit: Option<crate::offset_editor::Editor>,
    pub num_edit: Option<(&'static str, String)>,
    pub num_edit_replace: bool,
    pub choice_edit: Option<(&'static str, usize)>,
    pub cfg_scroll: usize,
    pub quit: bool,
    pub last_area: Rect,
    pub started: Instant,
}

#[cfg(test)]
mod burn_request_tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn ready() -> State {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 5;
        st.sim.exp.burn_sel = 1;
        st.sim.exp.motor = true;
        st.sim.exp.burn_configured[1] = true;
        st.sim.exp.burn_setup[1].burn_time_ms = 100;
        st.sel[Sub::Exp.idx()][5] = Sub::Exp.controls(5).len() - 1;
        st.on_key(key(KeyCode::Enter));
        st
    }

    #[test]
    fn burn_columns_toggle_shared_motor_power_without_arming_or_firing() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 5;
        st.sim.exp.motor = false;
        let row = Sub::Exp
            .controls(5)
            .iter()
            .position(|c| c.id == "exp.motor")
            .unwrap();
        assert_eq!(row, 1); // First visible row after the hidden wire selector.
        st.sel[Sub::Exp.idx()][5] = row;
        st.on_key(key(KeyCode::Enter));
        assert!(st.sim.exp.motor);
        assert!(st.burn_request.is_none() && st.sim.exp.burn_armed_until.is_none());
        assert_eq!(st.sim.exp.burn_count, 0);
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.sim.exp.burn_sel, 1);
        st.on_key(key(KeyCode::Enter));
        assert!(!st.sim.exp.motor);
        assert!(st.burn_request.is_none() && st.sim.exp.burn_armed_until.is_none());
        assert_eq!(st.sim.exp.burn_count, 0);
        for mode in [crate::link::Mode::Console, crate::link::Mode::Rs422] {
            st.sim.live.mode = mode;
            for on in [true, false] {
                let commands =
                    crate::live::plan(&mut st.sim, "exp.motor", &crate::live::Act::Bool(on))
                        .unwrap();
                let expected = crate::proto::pwr_en(crate::proto::Board::Exp, 2, on, false);
                assert_eq!(commands.len(), 1);
                assert_eq!(
                    (commands[0].ty, commands[0].addr, &commands[0].payload),
                    (expected.ty, expected.addr, &expected.payload)
                );
            }
        }
    }

    #[test]
    fn default_enter_cancels_without_firing() {
        let mut st = ready();
        assert!(!st.burn_request.as_ref().unwrap().fire_selected);
        st.on_key(key(KeyCode::Enter));
        assert!(st.burn_request.is_none());
        assert!(st.sim.exp.burn_armed_until.is_none());
        assert_eq!(st.sim.exp.burn_count, 0);
    }

    #[test]
    fn explicit_fire_uses_requested_wire_once() {
        let mut st = ready();
        st.on_key(key(KeyCode::Right));
        st.on_key(key(KeyCode::Enter));
        assert!(st.burn_request.is_none());
        assert_eq!(st.sim.exp.burn_active_wire, Some(1));
        assert_eq!(st.sim.exp.burn_count, 1);
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.sim.exp.burn_count, 1);
        assert!(st.burn_request.is_none());
    }

    #[test]
    fn timeout_cancels_even_when_simulation_is_paused() {
        let mut st = ready();
        st.sim.paused = true;
        st.burn_request.as_mut().unwrap().deadline = Instant::now() - Duration::from_millis(1);
        st.tick(0.0);
        assert!(st.burn_request.is_none());
        assert!(st.sim.exp.burn_armed_until.is_none());
        assert_eq!(st.sim.exp.burn_count, 0);
    }

    #[test]
    fn enter_after_deadline_cannot_fire() {
        let mut st = ready();
        st.burn_request.as_mut().unwrap().fire_selected = true;
        st.burn_request.as_mut().unwrap().deadline = Instant::now() - Duration::from_millis(1);
        st.on_key(key(KeyCode::Enter));
        assert!(st.burn_request.is_none());
        assert_eq!(st.sim.exp.burn_count, 0);
    }

    #[test]
    fn fire_requires_matching_arm_and_dialog_blocks_navigation() {
        let mut st = ready();
        st.on_key(key(KeyCode::Char('.')));
        st.on_key(key(KeyCode::Char('3')));
        assert_eq!(st.page[Sub::Exp.idx()], 5);
        assert_eq!(st.sim.exp.burn_sel, 1);
        st.sim.exp.burn_armed_until = Some((0, st.sim.t + 5.0));
        st.on_key(key(KeyCode::Right));
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.sim.exp.burn_count, 0);
        assert!(st.burn_request.is_some());
        st.on_key(key(KeyCode::Esc));
        assert!(st.burn_request.is_none());
    }
}

const LOG_CAP: usize = 500;

#[cfg(test)]
mod panel_navigation_tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn system_navigation_cycles_through_both_experiments_and_overview() {
        let mut st = State::new();
        assert!(st.sim.live.auto);
        st.on_key(key(KeyCode::Enter));
        assert!(!st.sim.live.auto);
        for (forward, back) in [
            (KeyCode::Right, KeyCode::Left),
            (KeyCode::Char('.'), KeyCode::Char(',')),
        ] {
            for (code, column) in [
                (forward, Some(0)),
                (forward, Some(1)),
                (back, Some(0)),
                (back, None),
                (back, Some(1)),
                (forward, None),
            ] {
                st.on_key(key(code));
                assert_eq!(
                    st.experiment_page.then_some(st.sim.experiment.column),
                    column
                );
            }
        }
        assert!(!st.sim.live.auto);
        st.on_key(key(KeyCode::Enter));
        assert!(st.sim.live.auto);
    }

    #[test]
    fn explicit_mode_toggle_enables_polling_after_control_only_start() {
        let mut st = State::new();
        st.sim.live.auto = false;
        st.sim.live.control_only = true;
        st.on_key(key(KeyCode::Enter));
        assert!(st.sim.live.auto);
        assert!(!st.sim.live.control_only);
        assert_eq!(st.sim.live.poll_clock, st.sim.live.poll_every);
    }

    #[test]
    fn burn_panels_select_their_wire_and_exit_at_edges() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 5;
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.sim.exp.burn_sel, 1);
        assert_eq!(st.page[Sub::Exp.idx()], 5);
        st.on_key(key(KeyCode::Down));
        let wire1_selection = st.sel[Sub::Exp.idx()][5];
        st.sim.set_num("exp.burn_time", 750);
        st.on_key(key(KeyCode::Char('<')));
        assert_eq!(st.sim.exp.burn_sel, 0);
        assert_eq!(st.sel[Sub::Exp.idx()][5], 1);
        assert_eq!(st.sim.exp.burn_setup[1].burn_time_ms, 750);
        assert_ne!(st.sim.exp.burn_setup[0].burn_time_ms, 750);
        st.on_key(key(KeyCode::Char('<')));
        assert_eq!(st.page[Sub::Exp.idx()], 12);
        st.page[Sub::Exp.idx()] = 5;
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.sel[Sub::Exp.idx()][5], wire1_selection);
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.page[Sub::Exp.idx()], 7);
    }

    #[test]
    fn exp_page_keys_visit_the_operator_tabs_in_order() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        let order = ["Overview", "Pump U11", "Pump U15", "Flow sensors", "Motor", "Delivery_cfg",
                     "Collection_cfg", "IR LEDs", "IR Camera", "IR Temp", "Burn wire", "Heater", "Sensor"];
        for expected in order {
            let page = st.page[Sub::Exp.idx()];
            assert!(Sub::Exp.pages().contains(&(page, expected)));
            st.on_key(key(KeyCode::Char('.')));
        }
        assert_eq!(st.page[Sub::Exp.idx()], 0);
        st.on_key(key(KeyCode::Char(',')));
        assert_eq!(st.page[Sub::Exp.idx()], 9);
    }

    #[test]
    fn ir_camera_edges_navigate_to_adjacent_pages() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 8;
        for camera in &st.sim.exp.camera {
            assert_eq!(camera.model, 0);
            assert_eq!(camera.address, 51);
        }
        st.on_key(key(KeyCode::Char('<')));
        assert_eq!(st.page[Sub::Exp.idx()], 4);
        st.page[Sub::Exp.idx()] = 8;
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.page[Sub::Exp.idx()], 8);
        assert_eq!(st.sim.exp.cam_sel, 1);
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.page[Sub::Exp.idx()], 12);
        assert_eq!(st.sim.exp.cam_sel, 0);
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.sim.exp.cam_sel, 1);
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.page[Sub::Exp.idx()], 5);
    }

    #[test]
    fn ir_camera_focus_keeps_drafts_and_selection_separate() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 8;
        st.on_key(key(KeyCode::Down));
        let first = st.sel[Sub::Exp.idx()][8];
        st.sim.exp.camera[0].address = 51;
        st.sim.exp.camera[1].address = 102;
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.sim.exp.cam_sel, 1);
        assert_eq!(st.page[Sub::Exp.idx()], 8);
        st.on_key(key(KeyCode::Down));
        st.on_key(key(KeyCode::Down));
        let second = st.sel[Sub::Exp.idx()][8];
        st.on_key(key(KeyCode::Char('<')));
        assert_eq!(st.sim.exp.cam_sel, 0);
        assert_eq!(st.sel[Sub::Exp.idx()][8], first);
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.sel[Sub::Exp.idx()][8], second);
        assert_eq!(st.sim.exp.camera[0].address, 51);
        assert_eq!(st.sim.exp.camera[1].address, 102);
    }

    #[test]
    fn camera_and_motor_panels_use_the_same_focus_keys() {
        let mut st = State::new();
        st.tab = Tab::Obc;
        st.page[Sub::Obc.idx()] = 1;
        st.on_key(key(KeyCode::Char('>')));
        assert!(st.sel[Sub::Obc.idx()][1] >= crate::controls::mipi_controls_start());
        st.on_key(key(KeyCode::Char('<')));
        assert!(st.sel[Sub::Obc.idx()][1] < crate::controls::mipi_controls_start());
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 3;
        st.on_key(key(KeyCode::Char('>')));
        assert_eq!(st.page[Sub::Exp.idx()], 10);
        assert_eq!(st.sim.exp.mc, 1);
    }

    #[test]
    fn enter_edits_frequency_without_changing_panel() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 1;
        st.sel[Sub::Exp.idx()][1] = Sub::Exp
            .controls(1)
            .iter()
            .position(|c| c.id == "exp.u11_freq")
            .unwrap();
        st.on_key(key(KeyCode::Enter));
        assert_eq!(
            st.num_edit.as_ref().map(|(id, _)| *id),
            Some("exp.u11_freq")
        );
        st.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in "432".chars() {
            st.on_key(key(KeyCode::Char(c)));
        }
        st.on_key(key(KeyCode::Enter));
        assert!(st.num_edit.is_none());
        assert!(matches!(st.sim.value("exp.u11_freq"), Val::Num(432)));
    }

    #[test]
    fn periodic_capture_requires_explicit_enable_after_setting_interval() {
        let mut st = State::new();
        st.tab = Tab::Obc;
        st.page[Sub::Obc.idx()] = 1;
        st.sel[Sub::Obc.idx()][1] = Sub::Obc.controls(1).iter()
            .position(|c| c.id == "obc.auto_interval").unwrap();
        st.on_key(key(KeyCode::Enter));
        st.on_key(key(KeyCode::Char('2')));
        st.on_key(key(KeyCode::Enter));
        st.tick(3.0);
        assert_eq!(st.sim.live.auto_intervals[0], Some(2));
        assert_eq!(st.sim.live.auto_mask, Some(0));
        assert_eq!(st.sim.obc.usb_shot[0].state, crate::sim::ShotState::Idle);
        st.on_key(key(KeyCode::Down));
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.sim.live.auto_mask, Some(1));
        st.tick(1.0);
        assert_eq!(st.sim.obc.usb_shot[0].state, crate::sim::ShotState::Idle);
        st.tick(1.0);
        assert_eq!(st.sim.obc.usb_shot[0].state, crate::sim::ShotState::Capturing);
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.sim.live.auto_mask, Some(0));
        st.tick(3.0);
        assert_eq!(st.sim.obc.usb_shot[0].state, crate::sim::ShotState::Saved);
    }

    #[test]
    fn first_usb_capture_uses_the_default_mode_without_setup() {
        let mut st = State::new();
        st.sim.run("obc.capture");
        assert_eq!(st.sim.obc.usb, [true, false, false, false]);
        assert_eq!(st.sim.obc.usb_shot[0].state, crate::sim::ShotState::Capturing);
        assert_eq!(st.sim.obc.usb_shot[0].note, "1920x1080 MJPG");
    }

    #[test]
    fn usb_fps_picker_starts_unconfirmed_and_applies_on_enter() {
        let mut st = State::new();
        st.tab = Tab::Obc;
        st.page[Sub::Obc.idx()] = 1;
        st.sel[Sub::Obc.idx()][1] = Sub::Obc.controls(1).iter()
            .position(|c| c.id == "obc.usb_fps").unwrap();
        st.sim.obc.usb_sel = 2;
        st.on_key(key(KeyCode::Enter));
        st.on_key(key(KeyCode::Up));
        st.on_key(key(KeyCode::Esc));
        assert_eq!(st.sim.live.usb_fps, [None; 4]);
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.choice_edit, Some(("obc.usb_fps", 2)));
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.sim.live.usb_fps, [None, None, Some(2), None]);
    }

    #[test]
    fn usb_resolution_picker_applies_only_on_confirm() {
        let mut st = State::new();
        st.tab = Tab::Obc;
        st.page[Sub::Obc.idx()] = 1;
        st.sel[Sub::Obc.idx()][1] = Sub::Obc
            .controls(1)
            .iter()
            .position(|c| c.id == "obc.usb_resolution")
            .unwrap();
        st.sim.obc.usb_sel = 3;
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.choice_edit, Some(("obc.usb_resolution", 3)));
        st.on_key(key(KeyCode::Down));
        st.on_key(key(KeyCode::Esc));
        assert_eq!(st.sim.live.usb_resolution, [None; 4]);
        st.on_key(key(KeyCode::Enter));
        st.on_key(key(KeyCode::Down));
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.choice_edit, None);
        assert_eq!(st.sim.live.usb_resolution, [None, None, None, Some(4)]);
        st.sim.obc.usb[3] = true;
        st.sim.run("obc.capture");
        assert_eq!(st.sim.obc.usb_shot[3].note, "1280x720 MJPG");
    }

    #[test]
    fn enter_opens_a_choice_picker() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 1;
        st.sel[Sub::Exp.idx()][1] = Sub::Exp
            .controls(1)
            .iter()
            .position(|c| c.id == "exp.u11_type")
            .unwrap();
        st.on_key(key(KeyCode::Enter));
        assert!(st.choice_edit.is_some());
        st.on_key(key(KeyCode::Down));
        st.on_key(key(KeyCode::Enter));
        assert!(st.choice_edit.is_none());
        assert!(matches!(st.sim.value("exp.u11_type"), Val::Idx(1)));
    }

    #[test]
    fn numeric_editor_accepts_negative_values_within_control_bounds() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 7;
        st.sel[Sub::Exp.idx()][7] = Sub::Exp
            .controls(7)
            .iter()
            .position(|c| c.id == "exp.ht_target")
            .unwrap();
        st.on_key(key(KeyCode::Enter));
        st.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in "-20".chars() {
            st.on_key(key(KeyCode::Char(c)));
        }
        st.on_key(key(KeyCode::Enter));
        assert!(matches!(st.sim.value("exp.ht_target"), Val::Num(-20)));
    }

    #[test]
    fn cfg_edits_each_csv_interval_independently() {
        let mut st = State::new();
        st.tab = Tab::Cfg;
        st.cfg_sel = 4;
        assert_eq!(st.sim.live.hk_intervals, Some([60, 60]));
        st.on_key(key(KeyCode::Enter));
        st.on_key(key(KeyCode::Char('7')));
        st.on_key(key(KeyCode::Enter));
        st.on_key(key(KeyCode::Down));
        st.on_key(key(KeyCode::Enter));
        st.on_key(key(KeyCode::Char('0')));
        st.on_key(key(KeyCode::Enter));
        assert!(st.cfg_edit.is_some());
        assert_eq!(st.sim.live.hk_intervals, Some([7, 60]));
        st.on_key(key(KeyCode::Backspace));
        st.on_key(key(KeyCode::Char('3')));
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.sim.live.hk_intervals, Some([7, 3]));
        assert_eq!(st.sim.live.poll_every, 2.0);
    }

    #[test]
    fn cfg_poll_interval_uses_enter_and_sections_use_arrows() {
        let mut st = State::new();
        st.tab = Tab::Cfg;
        st.cfg_sel = 3;
        st.on_key(key(KeyCode::Enter));
        st.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in "1.5".chars() {
            st.on_key(key(KeyCode::Char(c)));
        }
        st.on_key(key(KeyCode::Enter));
        assert_eq!(st.sim.live.poll_every, 1.5);
        st.on_key(key(KeyCode::Char('>')));
        assert!(st.cfg_ports);
        st.on_key(key(KeyCode::Char('<')));
        assert!(!st.cfg_ports);
    }
}

pub(crate) fn control_by_id(id: &str) -> Option<&'static crate::controls::Control> {
    for sub in Sub::ALL {
        for &(page, _) in sub.pages() {
            if let Some(control) = sub.controls(page).iter().find(|c| c.id == id) {
                return Some(control);
            }
        }
    }
    None
}

fn panel_count(sub: Sub, page: usize) -> usize {
    if (sub, page) == (Sub::Obc, 3) {
        return 3;
    }
    if matches!(
        (sub, page),
        (Sub::Obc, 1) | (Sub::Exp, 7)
    ) {
        2
    } else {
        1
    }
}

fn panel_of(sub: Sub, page: usize, index: usize) -> usize {
    match (sub, page) {
        (Sub::Obc, 3) => crate::controls::lev_panel(&sub.controls(page)[index]),
        (Sub::Obc, 1) => usize::from(index >= crate::controls::mipi_controls_start()),
        (Sub::Exp, 7) => usize::from(sub.controls(page)[index].group != "Heater manual"),
        _ => 0,
    }
}

fn panel_indices(sub: Sub, page: usize, panel: usize) -> Vec<usize> {
    (0..sub.controls(page).len())
        .filter(|&i| !(sub == Sub::Exp && matches!(page, 5 | 8 | 12) && i == 0))
        .filter(|&i| panel_of(sub, page, i) == panel)
        .collect()
}

impl State {
    pub fn new() -> State {
        let mut st = State {
            tab: Tab::Home,
            sim: Sim::new(),
            page: [0; 3],
            sel: [[0; 14]; 3],
            panel_sel: [[[0; 3]; 14]; 3],
            burn_request: None,
            action_request: None,
            log: Vec::new(),
            log_scroll: 0,
            cfg_sel: 0,
            cfg_ports: false,
            experiment_page: false,
            home_sel: 0,
            cfg_edit: None,
            rtc_edit: None,
            pwm_edit: None,
            point_edit: None,
            offset_edit: None,
            num_edit: None,
            num_edit_replace: false,
            choice_edit: None,
            cfg_scroll: 0,
            quit: false,
            last_area: Rect::default(),
            started: Instant::now(),
        };
        st.pump_logs();
        st
    }

    pub fn tick(&mut self, dt: f64) {
        self.sim.tick(dt);
        if self.tab == Tab::Home && self.experiment_page && self.sim.live.link.is_some() &&
            self.sim.live.pending == 0 && self.sim.t >= self.sim.experiment.poll_at {
            crate::system_experiment::read(&mut self.sim);
        }
        self.expire_burn_request();
        self.pump_logs();
    }

    fn cancel_burn_request(&mut self, message: &str) {
        if self.burn_request.take().is_some() {
            // Disarm even if the ARM response is still in flight. Commands are serialized.
            self.sim.run("exp.burn_abort");
            self.push_local(Sub::Exp, Level::Info, message);
        }
    }

    fn expire_burn_request(&mut self) -> bool {
        if self
            .burn_request
            .as_ref()
            .is_some_and(|r| Instant::now() >= r.deadline)
        {
            self.cancel_burn_request("Burn request expired; cancelled");
            return true;
        }
        false
    }

    fn begin_burn_request(&mut self) {
        if self.burn_request.is_some() {
            return;
        }
        if matches!(
            self.sim.exp.burn_state.as_str(),
            "FIRING" | "POST_MONITOR" | "ARMED"
        ) {
            self.push_local(
                Sub::Exp,
                Level::Warn,
                "Burn request refused: burn operation already active",
            );
            return;
        }
        self.sim.exp.burn_armed_until = None;
        self.burn_request = Some(BurnRequest {
            wire: self.sim.exp.burn_sel,
            deadline: Instant::now() + Duration::from_secs(5),
            fire_selected: false,
        });
        self.sim.run("exp.burn_arm");
    }

    fn burn_request_key(&mut self, k: KeyEvent) {
        if self.expire_burn_request() {
            return;
        }
        let Some(request) = self.burn_request.as_mut() else {
            return;
        };
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => self.cancel_burn_request("Burn request cancelled"),
            KeyCode::Left
            | KeyCode::Up
            | KeyCode::Char('<')
            | KeyCode::Char('h')
            | KeyCode::Char('k') => request.fire_selected = false,
            KeyCode::Right
            | KeyCode::Down
            | KeyCode::Char('>')
            | KeyCode::Char('l')
            | KeyCode::Char('j') => request.fire_selected = true,
            KeyCode::Tab | KeyCode::BackTab => request.fire_selected = !request.fire_selected,
            KeyCode::Enter | KeyCode::Char(' ') => {
                if !request.fire_selected {
                    self.cancel_burn_request("Burn request cancelled");
                } else if self.sim.exp.burn_sel != request.wire
                    || !self
                        .sim
                        .exp
                        .burn_armed_until
                        .is_some_and(|(wire, until)| wire == request.wire && self.sim.t < until)
                {
                    self.push_local(
                        Sub::Exp,
                        Level::Warn,
                        "FIRE unavailable: waiting for a valid arm confirmation",
                    );
                } else {
                    // Consume the dialog before dispatch, so repeat keys cannot fire twice.
                    self.burn_request = None;
                    self.sim.run("exp.burn");
                }
            }
            _ => {}
        }
        self.pump_logs();
    }

    fn pump_logs(&mut self) {
        let clock = crate::ui::hms(self.sim.rtc_now());
        for m in self.sim.take_logs() {
            self.log.push(LogLine {
                clock: clock.clone(),
                sub: m.sub,
                level: m.level,
                text: m.text,
            });
        }
        if self.log.len() > LOG_CAP {
            self.log.drain(..self.log.len() - LOG_CAP);
        }
    }

    pub fn status_line(&self) -> (Level, String) {
        match self.log.last() {
            Some(l) => (l.level, format!("[{}] {}", l.sub.name(), l.text)),
            None => (Level::Info, String::new()),
        }
    }

    // ── keys ─────────────────────────────────────────────────────────────────

    /// Switch the data source. Leaving SIM discards the simulated state.
    pub fn set_mode(&mut self, mode: Mode) {
        if mode == self.sim.live.mode {
            return;
        }
        if mode == Mode::Sim {
            let old = &self.sim.live;
            let (c, r, b, p, a, control_only) = (
                old.console_path.clone(),
                old.rs422_path.clone(),
                old.baud,
                old.poll_every,
                old.auto,
                old.control_only,
            );
            self.sim = Sim::new();
            self.sim.live.console_path = c;
            self.sim.live.rs422_path = r;
            self.sim.live.baud = b;
            self.sim.live.poll_every = p;
            self.sim.live.auto = a;
            self.sim.live.control_only = control_only;
        } else if self.sim.live.mode == Mode::Sim {
            self.sim.enter_live();
            self.log.clear();
        }
        self.sim.exp.power_off_request = None;
        self.sim.transfer = crate::data_transfer::Transfer::default();
        self.sim.experiment = Default::default();
        self.sim.live.set_mode(mode);
        if mode != Mode::Sim {
            self.sim.exp.motor_mode_verified = [false; 2];
            self.sim.exp.motor_limits_verified = [false; 2];
        }
        let what = if mode == Mode::Sim {
            "simulation".to_string()
        } else {
            format!("{} -> {}", mode.label(), self.sim.live.target())
        };
        self.push_local(Sub::Obc, Level::Info, &format!("data source: {what}"));
    }

    fn read_hk_intervals(&mut self) {
        if self.sim.live.mode != Mode::Sim {
            self.sim.live.send(crate::proto::tm_cfg_get(), crate::link::Why::Action("cfg.hk_read".into()));
        }
    }

    fn cfg_key(&mut self, k: KeyEvent) {
        if self.cfg_ports {
            return self.cfg_port_key(k);
        }
        if let Some(buf) = self.cfg_edit.as_mut() {
            match k.code {
                KeyCode::Esc => self.cfg_edit = None,
                KeyCode::Enter => {
                    let v = self.cfg_edit.take().unwrap_or_default();
                    let v = v.trim().to_string();
                    if !v.is_empty() {
                        if self.cfg_sel == 1 {
                            self.sim.live.console_path = v;
                            self.sim.transfer = crate::data_transfer::Transfer::default();
                            self.sim.experiment = Default::default();
                            self.sim.live.reconnect();
                        } else if self.cfg_sel == 2 {
                            self.sim.live.rs422_path = v;
                            self.sim.transfer = crate::data_transfer::Transfer::default();
                            self.sim.experiment = Default::default();
                            self.sim.live.reconnect();
                        } else if matches!(self.cfg_sel, 4 | 5) {
                            let Ok(seconds) = v.parse::<u32>() else {
                                self.cfg_edit = Some(v);
                                self.push_local(Sub::Obc, Level::Err, "Enter whole seconds from 1 to 4294967295");
                                return;
                            };
                            if seconds == 0 {
                                self.cfg_edit = Some(v);
                                self.push_local(Sub::Obc, Level::Err, "Interval must be at least 1 second");
                                return;
                            }
                            let index = self.cfg_sel - 4;
                            if self.sim.live.mode == Mode::Sim {
                                self.sim.live.hk_intervals.get_or_insert([60, 60])[index] = seconds;
                            } else {
                                let mut update = [0, 0];
                                update[index] = seconds;
                                self.sim.live.send(crate::proto::tm_cfg_set(update),
                                    crate::link::Why::Action("cfg.hk_set".into()));
                            }
                        } else if self.cfg_sel == 3 {
                            match v.parse::<f64>() {
                                Ok(seconds) if (0.5..=10.0).contains(&seconds) => {
                                    self.sim.live.poll_every = seconds
                                }
                                _ => {
                                    self.cfg_edit = Some(v);
                                    self.push_local(
                                        Sub::Obc,
                                        Level::Err,
                                        "Poll interval must be 0.5–10 seconds",
                                    );
                                }
                            }
                        }
                    }
                }
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => buf.clear(),
                KeyCode::Char(c) => buf.push(c),
                _ => {}
            }
            return;
        }
        let count = crate::ui::cfg::ROWS.len();
        let step = |m: Mode, d: isize| {
            Mode::ALL[((Mode::ALL.iter().position(|&x| x == m).unwrap_or(0) as isize + d)
                .rem_euclid(3)) as usize]
        };
        match k.code {
            KeyCode::Char('p')
            | KeyCode::Char('>')
            | KeyCode::Char('<')
            | KeyCode::Right
            | KeyCode::Left
            | KeyCode::Char('h')
            | KeyCode::Char('l') => {
                self.cfg_ports = true;
            }
            KeyCode::Up | KeyCode::Char('k') => self.cfg_sel = (self.cfg_sel + count - 1) % count,
            KeyCode::Down | KeyCode::Char('j') => self.cfg_sel = (self.cfg_sel + 1) % count,
            KeyCode::PageUp => {
                self.cfg_scroll =
                    (self.cfg_scroll + 5).min(self.sim.live.hist.len().saturating_sub(1))
            }
            KeyCode::Char('r' | 'R') if matches!(self.cfg_sel, 4 | 5) => self.read_hk_intervals(),
            KeyCode::PageDown => self.cfg_scroll = self.cfg_scroll.saturating_sub(5),
            KeyCode::Enter | KeyCode::Char(' ') => match self.cfg_sel {
                0 => self.set_mode(step(self.sim.live.mode, 1)),
                1 | 2 => {
                    self.cfg_edit = Some(if self.cfg_sel == 1 {
                        self.sim.live.console_path.clone()
                    } else {
                        self.sim.live.rs422_path.clone()
                    });
                }
                3 => self.cfg_edit = Some(format!("{:.1}", self.sim.live.poll_every)),
                4 | 5 => {
                    self.read_hk_intervals();
                    self.cfg_edit = Some(String::new());
                }
                6 => {
                    self.sim.transfer = crate::data_transfer::Transfer::default();
                    self.sim.experiment = Default::default();
                    self.sim.live.reconnect();
                    self.push_local(Sub::Obc, Level::Info, "link re-opened");
                }
                7 => {
                    self.sim.live.hist.clear();
                    self.cfg_scroll = 0;
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn cfg_port_key(&mut self, k: KeyEvent) {
        if matches!(k.code, KeyCode::Esc | KeyCode::Left | KeyCode::Right |
                KeyCode::Char('<' | '>' | 'p' | 'h' | 'l')) {
            self.cfg_ports = false;
        }
    }

    pub fn update_now(&mut self) {
        if self.sim.live.control_only && self.sim.live.mode != Mode::Sim {
            self.push_local(
                Sub::Obc,
                Level::Info,
                "control-only mode: housekeeping reads are disabled",
            );
        } else if self.sim.live.mode == Mode::Sim {
            self.push_local(
                Sub::Obc,
                Level::Info,
                "simulator: nothing to update, pick CONSOLE or RS-422 on CFG",
            );
        } else {
            self.sim.live.request_update();
            self.push_local(Sub::Obc, Level::Info, "housekeeping update requested");
        }
    }

    fn toggle_housekeeping_mode(&mut self) {
        let live = &mut self.sim.live;
        let auto = !live.auto;
        live.control_only = false;
        live.set_auto(auto);
        self.push_local(
            Sub::Obc,
            Level::Info,
            if auto {
                "housekeeping update: AUTO"
            } else {
                "housekeeping update: MANUAL (press UPDATE or u)"
            },
        );
    }

    fn home_key(&mut self, code: KeyCode) {
        let next_column = match code {
            KeyCode::Right | KeyCode::Char('.') => Some(1),
            KeyCode::Left | KeyCode::Char(',') => Some(0),
            _ => None,
        };
        if let Some(column) = next_column {
            if !self.experiment_page {
                self.experiment_page = true;
                self.sim.experiment.select_column(1 - column);
                if self.sim.live.link.is_some() {
                    crate::system_experiment::read(&mut self.sim);
                }
            } else if self.sim.experiment.column == column {
                self.experiment_page = false;
            } else {
                self.sim.experiment.select_column(column);
            }
            return;
        }
        if self.experiment_page {
            crate::system_experiment::key(&mut self.sim, KeyEvent::new(code,KeyModifiers::NONE));
            return;
        }
        let rows: &[usize] = if self.sim.live.auto || self.sim.live.control_only {
            &[0, 2, 3, 4]
        } else {
            &[0, 1, 2, 3, 4]
        };
        let index = rows.iter().position(|&r| r == self.home_sel).unwrap_or(0);
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.home_sel = rows[(index + rows.len() - 1) % rows.len()],
            KeyCode::Down | KeyCode::Char('j') => self.home_sel = rows[(index + 1) % rows.len()],
            KeyCode::Enter | KeyCode::Char(' ') if self.home_sel == 2 => {
                let live = &mut self.sim.live;
                if live.mode == crate::link::Mode::Sim || live.link.is_none() {
                    live.power_supply_note = "Connect to FSW to supply power".into();
                } else if !live.power_supply_pending {
                    live.power_supply_pending = true;
                    live.power_supply_note = "Waiting for FSW".into();
                    live.send(crate::proto::system_power_on(), crate::link::Why::Action("system.power_on".into()));
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') if self.home_sel == 4 && self.sim.live.mode == Mode::Rs422 => {
                self.tab = Tab::Obc;
                self.page[Sub::Obc.idx()] = 2;
                self.sel[Sub::Obc.idx()][2] = 1; // List files
            }
            KeyCode::Enter | KeyCode::Char(' ') if self.home_sel >= 3 && !self.sim.live.power_supply_pending => {
                if self.sim.live.mode == crate::link::Mode::Sim {
                    self.sim.live.self_test_note = "Connect to FSW to test hardware".into();
                } else if self.sim.live.self_test_note != "Waiting for FSW" {
                    let start = self.home_sel == 3;
                    self.sim.live.self_test_note = "Waiting for FSW".into();
                    self.sim.live.send(crate::proto::self_test(start), crate::link::Why::Action("system.self_test".into()));
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') if self.home_sel == 0 => {
                self.toggle_housekeeping_mode();
            }
            KeyCode::Enter | KeyCode::Char(' ') if self.home_sel == 1 => self.update_now(),
            _ => {}
        }
    }

    pub fn power_off_confirmation_visible(&self) -> bool {
        self.sim.exp.power_off_request.is_some()
            && self.burn_request.is_none()
            && self.action_request.is_none()
            && self.num_edit.is_none()
            && self.choice_edit.is_none()
            && self.point_edit.is_none()
            && self.pwm_edit.is_none()
            && self.rtc_edit.is_none()
            && self.cfg_edit.is_none()
    }

    fn power_off_request_key(&mut self, k: KeyEvent) {
        let Some(request) = self.sim.exp.power_off_request.as_mut() else {
            return;
        };
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.sim.exp.power_off_request = None;
                self.push_local(
                    Sub::Exp,
                    Level::Info,
                    "Force OFF cancelled; no forced command sent",
                );
            }
            KeyCode::Left
            | KeyCode::Up
            | KeyCode::Char('<')
            | KeyCode::Char('h')
            | KeyCode::Char('k') => request.confirm_selected = false,
            KeyCode::Right
            | KeyCode::Down
            | KeyCode::Char('>')
            | KeyCode::Char('l')
            | KeyCode::Char('j') => request.confirm_selected = true,
            KeyCode::Tab | KeyCode::BackTab => request.confirm_selected = !request.confirm_selected,
            KeyCode::Enter | KeyCode::Char(' ') => {
                if request.confirm_selected {
                    self.sim.confirm_power_off();
                    self.pump_logs();
                } else {
                    self.sim.exp.power_off_request = None;
                    self.push_local(Sub::Exp, Level::Info, "Force OFF cancelled");
                }
            }
            _ => {}
        }
    }

    fn action_request_key(&mut self, k: KeyEvent) {
        let Some(request) = self.action_request.as_mut() else {
            return;
        };
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                let sub = request.sub;
                self.action_request = None;
                self.push_local(sub, Level::Info, "Action cancelled");
            }
            KeyCode::Left
            | KeyCode::Up
            | KeyCode::Char('<')
            | KeyCode::Char('h')
            | KeyCode::Char('k') => request.confirm_selected = false,
            KeyCode::Right
            | KeyCode::Down
            | KeyCode::Char('>')
            | KeyCode::Char('l')
            | KeyCode::Char('j') => request.confirm_selected = true,
            KeyCode::Tab | KeyCode::BackTab => request.confirm_selected = !request.confirm_selected,
            KeyCode::Enter | KeyCode::Char(' ') => {
                let request = self.action_request.take().unwrap();
                if request.confirm_selected {
                    self.sim.run(request.id);
                    self.pump_logs();
                } else {
                    self.push_local(request.sub, Level::Info, "Action cancelled");
                }
            }
            _ => {} // Keep focus in the dialog; letters never bypass CANCEL.
        }
    }

    pub fn on_key(&mut self, k: KeyEvent) {
        if self.tab==Tab::Home && self.experiment_page &&
            (self.sim.experiment.edit.is_some() || self.sim.experiment.confirm) {
            crate::system_experiment::key(&mut self.sim,k);
            return;
        }
        if let Some(editor) = self.offset_edit.as_mut() {
            match editor.key(k.code) {
                crate::offset_editor::Outcome::Save => {
                    self.sim.lev.offsets = editor.values.map(Some);
                    self.offset_edit = None;
                    self.push_local(Sub::Obc, Level::Info, "Draft saved. Select Config offset to write it to the OBC.");
                }
                crate::offset_editor::Outcome::Cancel => self.offset_edit = None,
                crate::offset_editor::Outcome::Editing => {}
            }
            return;
        }
        if self.power_off_confirmation_visible() {
            self.power_off_request_key(k);
            return;
        }
        if self.action_request.is_some() {
            self.action_request_key(k);
            return;
        }
        if self.burn_request.is_some() {
            self.burn_request_key(k);
            return;
        }
        if let Some((camera, buf, replace)) = self.point_edit.as_mut() {
            let camera = *camera;
            match k.code {
                KeyCode::Esc => self.point_edit = None,
                KeyCode::Enter => {
                    let values: Option<Vec<i32>> = buf
                        .split(|ch: char| {
                            ch == ',' || ch == ';' || ch == '(' || ch == ')' || ch.is_whitespace()
                        })
                        .filter(|v| !v.is_empty())
                        .map(|v| v.parse::<i32>().ok())
                        .collect();
                    if let Some(v) = values.filter(|v| {
                        v.len() == 2 && (0..32).contains(&v[0]) && (0..24).contains(&v[1])
                    }) {
                        self.sim.exp.camera[camera].pi_draft.x = v[0];
                        self.sim.exp.camera[camera].pi_draft.y = v[1];
                        self.point_edit = None;
                    } else {
                        self.push_local(Sub::Exp, Level::Err, "Enter x,y with x=0-31 and y=0-23");
                    }
                }
                KeyCode::Backspace => {
                    if *replace {
                        buf.clear();
                        *replace = false;
                    } else {
                        buf.pop();
                    }
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    buf.clear();
                    *replace = false;
                }
                KeyCode::Char(ch)
                    if (ch.is_ascii_digit() || ",; ()-.".contains(ch)) && buf.len() < 24 =>
                {
                    if *replace {
                        buf.clear();
                        *replace = false;
                    }
                    buf.push(ch);
                }
                _ => {}
            }
            return;
        }
        if let Some((id, buf)) = self.num_edit.as_mut() {
            let id = *id;
            match k.code {
                KeyCode::Esc => self.num_edit = None,
                KeyCode::Enter => {
                    let (min, max) = match control_by_id(id).map(|c| &c.kind) {
                        Some(Kind::Step { min, max, .. }) => (*min as i64, *max as i64),
                        Some(Kind::Unsigned) if id == "obc.auto_interval" => (1, u32::MAX as i64),
                        Some(Kind::Unsigned) => (0, u32::MAX as i64),
                        _ => return,
                    };
                    let parsed = if crate::lev::experiment_axis(id).is_some() {
                        crate::lev::parse_mm(buf)
                    } else if id == "exp.msteps" {
                        crate::controls::motor_distance_steps(buf).map(i64::from)
                    } else {
                        buf.parse::<i64>().ok()
                    };
                    match parsed {
                        Some(value) if (min..=max).contains(&value) => {
                            self.num_edit = None;
                            if self.sim.lev.edit(id, value) {
                                // The LEV draft retains the full unsigned wire value.
                            } else if id == "obc.auto_interval" {
                                self.sim.set_auto_interval(value as u32);
                            } else if id == "obc.dat_index" {
                                self.sim.transfer.index = value as u32;
                            } else {
                                self.sim.set_num(id, value as i32);
                            }
                            self.pump_logs();
                        }
                        _ => self.push_local(
                            self.tab.sub().unwrap_or(Sub::Exp),
                            Level::Err,
                            &if crate::lev::experiment_axis(id).is_some() { "Enter millimetres with up to one decimal place (-3276.8 to 3276.7)".into() } else if id == "exp.msteps" { "Enter a distance up to 16.15 mm that rounds to at least one step".into() } else { format!("enter a value from {min} to {max}") },
                        ),
                    }
                }
                KeyCode::Backspace => {
                    if self.num_edit_replace {
                        buf.clear();
                        self.num_edit_replace = false;
                    } else {
                        buf.pop();
                    }
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    buf.clear();
                    self.num_edit_replace = false;
                }
                KeyCode::Char('-') if buf.is_empty() || self.num_edit_replace => {
                    if self.num_edit_replace {
                        buf.clear();
                        self.num_edit_replace = false;
                    }
                    buf.push('-');
                }
                KeyCode::Char(mut c) if c.is_ascii_digit() || ((id == "exp.msteps" || crate::lev::experiment_axis(id).is_some()) && matches!(c, '.' | ',')) => {
                    if c == ',' { c = '.'; }
                    if self.num_edit_replace {
                        buf.clear();
                        self.num_edit_replace = false;
                    }
                    if buf.len() < 11 {
                        buf.push(c);
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some((id, draft)) = self.choice_edit.as_mut() {
            let id = *id;
            let options = match control_by_id(id).map(|c| &c.kind) {
                Some(Kind::Choice(options)) => *options,
                _ => return,
            };
            match k.code {
                KeyCode::Esc => self.choice_edit = None,
                KeyCode::Up | KeyCode::Char('k') | KeyCode::Left | KeyCode::Char('h') => {
                    *draft = (*draft + options.len() - 1) % options.len()
                }
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Right | KeyCode::Char('l') => {
                    *draft = (*draft + 1) % options.len()
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let value = *draft;
                    self.choice_edit = None;
                    self.sim.set_idx(id, value);
                    self.pump_logs();
                }
                _ => {}
            }
            return;
        }
        if let Some(buf) = self.pwm_edit.as_mut() {
            match k.code {
                KeyCode::Esc => self.pwm_edit = None,
                KeyCode::Enter => match buf.parse::<i32>() {
                    Ok(hz) if (100..=100_000).contains(&hz) => {
                        self.pwm_edit = None;
                        self.sim.set_num("exp.ir0.pwm", hz);
                        self.pump_logs();
                    }
                    _ => {
                        self.push_local(Sub::Exp, Level::Err, "PWM frequency must be 100–100000 Hz")
                    }
                },
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => buf.clear(),
                KeyCode::Char(c) if c.is_ascii_digit() && buf.len() < 6 => buf.push(c),
                _ => {}
            }
            return;
        }
        if let Some(buf) = self.rtc_edit.as_mut() {
            match k.code {
                KeyCode::Esc => self.rtc_edit = None,
                KeyCode::Enter => match crate::sim::parse_utc(buf) {
                    Ok(epoch) => {
                        self.rtc_edit = None;
                        self.sim.set_rtc(epoch);
                        self.pump_logs();
                    }
                    Err(reason) => self.push_local(Sub::Obc, Level::Err, reason),
                },
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => buf.clear(),
                KeyCode::Char(c) if c.is_ascii_digit() || matches!(c, '-' | ':' | ' ') => {
                    if buf.len() < 19 {
                        buf.push(c);
                    }
                }
                _ => {}
            }
            return;
        }
        if self.tab == Tab::Cfg && self.cfg_edit.is_some() {
            return self.cfg_key(k);
        }
        let previous_tab = self.tab;
        let coarse = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => self.quit = true,
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => self.quit = true,
            KeyCode::Tab | KeyCode::Char(']') => self.tab = self.tab.step(1),
            KeyCode::BackTab | KeyCode::Char('[') => self.tab = self.tab.step(-1),
            KeyCode::Char(c @ '1'..='6') => self.tab = Tab::ALL[c as usize - '1' as usize],
            KeyCode::Char('u') | KeyCode::Char('U') => self.update_now(),
            KeyCode::Char('p') if self.sim.live.mode == Mode::Sim && self.tab != Tab::Cfg => {
                self.sim.paused = !self.sim.paused;
                let msg = if self.sim.paused {
                    "simulation paused"
                } else {
                    "simulation resumed"
                };
                self.push_local(Sub::Obc, Level::Info, msg);
            }
            _ => match self.tab {
                Tab::Log => self.log_key(k.code),
                Tab::Cfg => self.cfg_key(k),
                Tab::Home => self.home_key(k.code),
                _ => self.control_key(k.code, coarse),
            },
        }
        if previous_tab != Tab::Cfg && self.tab == Tab::Cfg && !self.sim.live.control_only {
            self.read_hk_intervals();
        }
    }

    pub fn note(&mut self, text: &str) {
        self.push_local(Sub::Obc, Level::Info, text);
    }

    fn push_local(&mut self, sub: Sub, level: Level, text: &str) {
        let clock = crate::ui::hms(self.sim.rtc_now());
        self.log.push(LogLine {
            clock,
            sub,
            level,
            text: text.into(),
        });
    }

    fn log_key(&mut self, code: KeyCode) {
        let max = self.log.len().saturating_sub(1);
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.log_scroll = (self.log_scroll + 1).min(max),
            KeyCode::Down | KeyCode::Char('j') => {
                self.log_scroll = self.log_scroll.saturating_sub(1)
            }
            KeyCode::PageUp => self.log_scroll = (self.log_scroll + 10).min(max),
            KeyCode::PageDown => self.log_scroll = self.log_scroll.saturating_sub(10),
            KeyCode::Char('g') | KeyCode::Home => self.log_scroll = max,
            KeyCode::Char('G') | KeyCode::End => self.log_scroll = 0,
            KeyCode::Char('c') => {
                self.log.clear();
                self.log_scroll = 0;
            }
            _ => {}
        }
    }

    fn control_key(&mut self, code: KeyCode, _coarse: bool) {
        let Some(sub) = self.tab.sub() else { return };
        let si = sub.idx();
        let pg = self.page[si];
        if sub == Sub::Exp && matches!(pg, 5 | 8 | 12) {
            self.sel[si][pg] = self.sel[si][pg].max(1);
        }
        let cur = self.sel[si][pg];
        let panel = panel_of(sub, pg, cur);
        let indices = panel_indices(sub, pg, panel);
        let pos = indices.iter().position(|&i| i == cur).unwrap_or(0);
        match code {
            KeyCode::Char('.') => self.page[si] = sub.adjacent_page(pg, 1),
            KeyCode::Char(',') => self.page[si] = sub.adjacent_page(pg, -1),
            KeyCode::Char('>') | KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('L') => {
                self.move_panel(sub, 1)
            }
            KeyCode::Char('<') | KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('H') => {
                self.move_panel(sub, -1)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.sel[si][pg] = indices[(pos + indices.len() - 1) % indices.len()]
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.sel[si][pg] = indices[(pos + 1) % indices.len()]
            }
            KeyCode::Home | KeyCode::Char('g') => self.sel[si][pg] = indices[0],
            KeyCode::End | KeyCode::Char('G') => self.sel[si][pg] = *indices.last().unwrap(),
            KeyCode::Char('f') | KeyCode::Char('F') => {
                let on = !self.sim.inject[si];
                self.sim.inject[si] = on;
                let what = match sub {
                    Sub::Obc => "over-temperature on NTC1",
                    Sub::Exp => "CAN link loss",
                    Sub::Pdu => "TRANS eFuse fault",
                };
                let msg = format!("fault injection {}: {what}", if on { "ON" } else { "OFF" });
                self.push_local(sub, Level::Warn, &msg);
            }
            KeyCode::Enter | KeyCode::Char(' ') => self.activate(sub, cur, 0, false),
            _ => return,
        }
        let new_page = self.page[si];
        if sub==Sub::Exp && new_page==12 && pg!=12 {
            if self.sim.live.mode==Mode::Sim {
                for camera in &mut self.sim.exp.camera {
                    camera.pi_status.get_or_insert_with(|| crate::sim::IrPiStatus::from_draft(&crate::sim::IrPiDraft::default()));
                }
            }
            self.sim.exp.cam_sel=0;
            self.sel[si][12]=self.panel_sel[si][12][0].max(1);
        }
        if new_page == pg {
            let selected = self.sel[si][pg];
            let selected_panel = if sub == Sub::Exp && matches!(pg, 8 | 12) {
                self.sim.exp.cam_sel
            } else if sub == Sub::Exp && pg == 5 {
                self.sim.exp.burn_sel
            } else {
                panel_of(sub, pg, selected)
            };
            self.panel_sel[si][pg][selected_panel] = selected;
        }
        if sub == Sub::Exp && self.page[si] != pg && self.sim.live.mode != Mode::Sim {
            let commands = match self.page[si] {
                3 => vec![crate::proto::rba_cfg_get(), crate::proto::rba_stat()],
                4 => vec![crate::proto::thm_cfg_get(), crate::proto::thm_stat()],
                12 => vec![crate::proto::thermal_profile_get(0), crate::proto::thermal_profile_get(1), crate::proto::thm_stat()],
                8 => vec![crate::proto::thm_stat()],
                _ => Vec::new(),
            };
            for cmd in commands { self.sim.live.send(cmd, crate::link::Why::Refresh); }
        }
        self.pump_logs();
    }

    fn move_panel(&mut self, sub: Sub, direction: isize) {
        let si = sub.idx();
        let page = self.page[si];
        if sub == Sub::Exp && matches!(page, 5 | 8 | 12) {
            let current = if matches!(page, 8 | 12) {
                self.sim.exp.cam_sel
            } else {
                self.sim.exp.burn_sel
            };
            self.panel_sel[si][page][current] = self.sel[si][page].max(1);
            let next = current as isize + direction;
            if !(0..2).contains(&next) {
                self.page[si] =
                    sub.adjacent_page(page, direction);
                return;
            }
            let next = next as usize;
            if matches!(page, 8 | 12) {
                self.sim.exp.cam_sel = next;
            } else {
                self.sim.exp.burn_sel = next;
            }
            self.sel[si][page] = self.panel_sel[si][page][next].max(1);
            return;
        }
        let count = panel_count(sub, page);
        let current = panel_of(sub, page, self.sel[si][page]);
        let next = current as isize + direction;
        if next < 0 || next >= count as isize {
            self.page[si] =
                sub.adjacent_page(page, direction);
            return;
        }
        self.panel_sel[si][page][current] = self.sel[si][page];
        let next = next as usize;
        let indices = panel_indices(sub, page, next);
        let saved = self.panel_sel[si][page][next];
        self.sel[si][page] = if indices.contains(&saved) {
            saved
        } else {
            indices[0]
        };
    }

    /// Enter or Space activates the selected control; navigation never edits it.
    fn activate(&mut self, sub: Sub, i: usize, _dir: i32, _coarse: bool) {
        let c = &sub.controls(self.page[sub.idx()])[i];
        if self.sim.live.mode != Mode::Sim {
            if let Some(reason) = crate::live::unwired_in(self.sim.live.mode, c.id) {
                self.push_local(sub, Level::Warn, reason);
                return;
            }
        }
        if let Some(reason) = crate::live::motor_group_reason(&self.sim, c.group) {
            self.push_local(Sub::Exp, Level::Warn, reason);
            return;
        }
        if self.sim.lev.reading_offsets && matches!(c.id, "obc.lev_cal_edit" | "obc.lev_cal_get" | "obc.lev_cal_set") {
            self.push_local(sub, Level::Info, "Waiting for offset readback");
            return;
        }
        if c.id == "obc.lev_cal_edit" {
            self.offset_edit = Some(crate::offset_editor::Editor::new(self.sim.lev.offsets));
            return;
        }
        match &c.kind {
            Kind::Unsigned => {
                if let Val::Unsigned(v) = self.sim.value(c.id) {
                    self.num_edit = Some((c.id, v.to_string()));
                    self.num_edit_replace = true;
                } else if c.id == "obc.auto_interval" {
                    self.num_edit = Some((c.id, String::new()));
                    self.num_edit_replace = false;
                }
            }
            Kind::Toggle => {
                if let Val::Bool(b) = self.sim.value(c.id) {
                    self.sim.set_bool(c.id, !b);
                } else if matches!(c.id, "obc.fpga_power" | "obc.auto_capture") {
                    self.sim.run(c.id);
                }
            }
            Kind::Step { .. } => {
                if let Val::Num(v) = self.sim.value(c.id) {
                    let text = if crate::lev::experiment_axis(c.id).is_some() { crate::lev::millimetres(v) } else if c.id == "exp.msteps" { crate::controls::motor_mm(v) } else { v.to_string() };
                    self.num_edit = Some((c.id, text));
                    self.num_edit_replace = true;
                }
            }
            Kind::Choice(_) => {
                if let Val::Idx(v) = self.sim.value(c.id) {
                    self.choice_edit = Some((c.id, v));
                } else if c.id == "obc.usb_fps" {
                    self.choice_edit = Some((c.id, crate::controls::USB_DEFAULT_FPS_INDEX));
                }
            }
            Kind::Action => {
                if c.id == "exp.cam_pi_point" {
                    let camera = self.sim.exp.cam_sel;
                    let p = &self.sim.exp.camera[camera].pi_draft;
                    self.point_edit = Some((camera, format!("{},{}", p.x, p.y), true));
                } else if c.id == "exp.burn_request" {
                    self.begin_burn_request();
                } else if c.id == "obc.rtc_set" {
                    self.rtc_edit = Some(crate::sim::civil(self.sim.rtc_now()));
                } else {
                    self.sim.run(c.id);
                }
            }
            Kind::Danger => {
                self.action_request = Some(ActionRequest {
                    sub,
                    id: c.id,
                    label: c.label,
                    confirm_selected: false,
                });
            }
        }
    }
}

#[cfg(test)]
mod data_transfer_editor_tests {
    use super::*;
    #[test]
    fn file_index_accepts_full_u32_and_stages_without_sending() {
        let mut st = State::new();
        st.tab = Tab::Obc;
        st.page[Sub::Obc.idx()] = 2;
        let i = Sub::Obc
            .controls(2)
            .iter()
            .position(|c| c.id == "obc.dat_index")
            .unwrap();
        for (text, valid) in [("4294967295", true), ("4294967296", false)] {
            st.activate(Sub::Obc, i, 0, false);
            for c in text.chars() {
                st.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            }
            st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert_eq!(st.num_edit.is_none(), valid);
            assert_eq!(st.sim.transfer.index, u32::MAX);
            assert!(!st.sim.transfer.busy);
            assert!(st.sim.transfer.selected.is_none());
        }
    }
}

#[cfg(test)]
mod camera_point_editor_tests {
    use super::*;
    #[test]
    fn point_editor_stages_coordinates_per_camera_without_sending() {
        for mode in [Mode::Console, Mode::Rs422] {
            let mut st = State::new();
            st.tab = Tab::Exp;
            st.page[Sub::Exp.idx()] = 8;
            st.sim.live.mode = mode;
            st.sim.enter_live();
            let i = Sub::Exp
                .controls(8)
                .iter()
                .position(|c| c.id == "exp.cam_pi_point")
                .unwrap();
            for (camera, text, expected) in [(0, "10,12", (10, 12)), (1, "31,23", (31, 23))] {
                st.sim.exp.cam_sel = camera;
                st.activate(Sub::Exp, i, 0, false);
                for ch in text.chars() {
                    st.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
                }
                st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                assert!(st.point_edit.is_none());
                let d = &st.sim.exp.camera[camera].pi_draft;
                assert_eq!((d.x, d.y), expected);
                assert!(st.sim.exp.camera[camera].pi_status.is_none());
                assert_eq!(st.sim.live.pending, 0);
                assert!(
                    crate::live::plan(&mut st.sim, "exp.cam_pi_start", &crate::live::Act::Run)
                        .is_ok()
                );
                st.activate(Sub::Exp, i, 0, false);
                for ch in "32,0".chars() {
                    st.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
                }
                st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                assert!(st.point_edit.is_some());
                st.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                let d = &st.sim.exp.camera[camera].pi_draft;
                assert_eq!((d.x, d.y), expected);
            }
        }
    }
}

#[cfg(test)]
mod heating_pi_editor_tests {
    use super::*;
    #[test]
    fn keyboard_edits_pi_settings_offline_in_each_camera_column() {
        for mode in [Mode::Console, Mode::Rs422] {
            let mut st = State::new();
            st.tab = Tab::Exp;
            st.page[Sub::Exp.idx()] = 8;
            st.sim.live.mode = mode;
            st.sim.enter_live();
            for camera in 0..2 {
                st.sim.exp.cam_sel = camera;
                for (id, value) in [
                    ("exp.cam_pi_target", "45"),
                    ("exp.cam_pi_ki", "50"),
                    ("exp.cam_pi_cutoff", "65"),
                ] {
                    let i = Sub::Exp
                        .controls(8)
                        .iter()
                        .position(|c| c.id == id)
                        .unwrap();
                    st.activate(Sub::Exp, i, 0, false);
                    for ch in value.chars() {
                        st.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
                    }
                    st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                    assert!(st.num_edit.is_none());
                    assert!(
                        matches!(st.sim.value(id),Val::Num(v) if v==value.parse::<i32>().unwrap())
                    );
                    assert!(st.sim.exp.camera[camera].pi_status.is_none());
                    assert_eq!(st.sim.live.pending, 0);
                }
            }
        }
    }
}

#[cfg(test)]
mod reset_confirmation_tests {
    use super::*;
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn ready(id: &str) -> State {
        let mut st = State::new();
        let sub = if id == "exp.reset" {
            Sub::Exp
        } else {
            Sub::Pdu
        };
        st.tab = if sub == Sub::Exp { Tab::Exp } else { Tab::Pdu };
        st.page[sub.idx()] = 0;
        st.sim.exp.uptime = 123.0;
        st.sim.pdu.boot_count = 9;
        let row = sub.controls(0).iter().position(|c| c.id == id).unwrap();
        st.sel[sub.idx()][0] = row;
        st.on_key(key(KeyCode::Enter));
        assert!(st.action_request.is_some());
        st
    }
    #[test]
    fn obc_reboot_defaults_to_cancel_and_requires_explicit_selection() {
        let open = || {
            let mut st = State::new();
            st.tab = Tab::Obc;
            st.sel[Sub::Obc.idx()][0] = Sub::Obc
                .controls(0)
                .iter()
                .position(|c| c.id == "obc.reboot")
                .unwrap();
            st.on_key(key(KeyCode::Enter));
            assert!(st.action_request.is_some());
            st
        };
        for cancel in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('q')] {
            let mut st = open();
            let boot = st.sim.obc.boot_count;
            for code in [KeyCode::Char('y'), KeyCode::Char('Y')] {
                st.on_key(key(code));
            }
            st.tick(60.0);
            assert!(!st.action_request.as_ref().unwrap().confirm_selected);
            st.on_key(key(cancel));
            assert!(st.action_request.is_none() && !st.quit);
            assert_eq!(st.sim.obc.boot_count, boot);
        }
        let mut st = open();
        let boot = st.sim.obc.boot_count;
        st.on_key(key(KeyCode::Tab));
        st.on_key(key(KeyCode::Enter));
        assert!(st.action_request.is_none());
        assert_eq!(st.sim.obc.boot_count, Some(boot.unwrap() + 1));
        assert_eq!(st.sim.obc.uptime, 0.0);
        // Live mode sends one confirmed request; it does not simulate a reboot.
        for mode in [Mode::Console, Mode::Rs422] {
            let mut st = open();
            let boot = st.sim.obc.boot_count;
            st.sim.live.mode = mode;
            st.on_key(key(KeyCode::Right));
            st.on_key(key(KeyCode::Enter));
            assert_eq!(st.sim.obc.boot_count, boot);
            assert_eq!(st.sim.live.pending, 0);
            assert_eq!(st.log.iter().any(|line| line.text.contains("send: sys_rtc_cfg obc reboot")), mode == Mode::Console);
        }
    }

    #[test]
    fn reset_default_enter_cancel_and_escape_never_send_the_action() {
        for id in ["exp.reset", "pdu.reset"] {
            for cancel in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('q')] {
                let mut st = ready(id);
                assert!(!st.action_request.as_ref().unwrap().confirm_selected);
                st.on_key(key(cancel));
                assert!(st.action_request.is_none() && !st.quit);
                assert_eq!((st.sim.exp.uptime, st.sim.pdu.boot_count), (123.0, 9));
            }
        }
    }
    #[test]
    fn reset_modal_keeps_focus_has_no_expiry_and_y_cannot_bypass_cancel() {
        for id in ["exp.reset", "pdu.reset"] {
            let mut st = ready(id);
            let tab = st.tab;
            let page = st.page;
            for code in [
                KeyCode::Char('y'),
                KeyCode::Char('Y'),
                KeyCode::Char('3'),
                KeyCode::Char('.'),
            ] {
                st.on_key(key(code));
            }
            st.tick(60.0);
            assert!(st.tab == tab);
            assert_eq!(st.page, page);
            assert!(!st.action_request.as_ref().unwrap().confirm_selected);
            st.on_key(key(KeyCode::Tab));
            assert!(st.action_request.as_ref().unwrap().confirm_selected);
            st.on_key(key(KeyCode::Left));
            assert!(!st.action_request.as_ref().unwrap().confirm_selected);
            st.on_key(key(KeyCode::Right));
            st.on_key(key(KeyCode::Esc));
            assert!(st.action_request.is_none());
            assert!(st.sim.exp.uptime >= 123.0);
            assert_eq!(st.sim.pdu.boot_count, 9);
        }
    }
    #[test]
    fn reset_runs_the_captured_action_once_after_explicit_selection() {
        for id in ["exp.reset", "pdu.reset"] {
            let mut st = ready(id);
            st.on_key(key(KeyCode::Right));
            st.on_key(key(KeyCode::Enter));
            assert!(st.action_request.is_none());
            let marker = if id == "exp.reset" {
                assert_eq!(st.sim.exp.uptime, 0.0);
                assert_eq!(st.sim.pdu.boot_count, 9);
                "EXP MCU reset"
            } else {
                assert_eq!(st.sim.exp.uptime, 123.0);
                assert_eq!(st.sim.pdu.boot_count, 10);
                "PDU application restarted"
            };
            assert_eq!(st.log.iter().filter(|l| l.text.contains(marker)).count(), 1);
            st.on_key(key(KeyCode::Enter)); // Reopening starts at CANCEL again.
            assert!(!st.action_request.as_ref().unwrap().confirm_selected);
            st.on_key(key(KeyCode::Enter));
            assert_eq!(st.log.iter().filter(|l| l.text.contains(marker)).count(), 1);
        }
    }
}

#[cfg(test)]
mod force_power_off_dialog_tests {
    use super::*;
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn ready() -> State {
        let mut s = State::new();
        s.tab = Tab::Exp;
        s.sim.exp.motor = true;
        s.sim.exp.drv.inited = true;
        s.sim.set_bool("exp.motor", false);
        assert!(s.sim.exp.motor && s.power_off_confirmation_visible());
        s
    }
    #[test]
    fn cancel_and_escape_keep_owned_power_on_and_do_not_time_out() {
        for code in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('q')] {
            let mut s = ready();
            s.tick(60.0);
            assert!(
                !s.sim
                    .exp
                    .power_off_request
                    .as_ref()
                    .unwrap()
                    .confirm_selected
            );
            s.on_key(key(KeyCode::Char('y')));
            s.on_key(key(KeyCode::Char('Y')));
            assert!(
                !s.sim
                    .exp
                    .power_off_request
                    .as_ref()
                    .unwrap()
                    .confirm_selected
            );
            s.on_key(key(code));
            assert!(s.sim.exp.motor && s.sim.exp.drv.inited && !s.quit);
            assert!(s.sim.exp.power_off_request.is_none());
        }
    }
    #[test]
    fn explicit_force_cuts_power_and_stops_consumers_of_only_the_confirmed_rails() {
        let mut s = ready();
        s.sim.exp.exp12v = true;
        s.sim.exp.sln = true;
        s.sim.exp.motors[0].running = true;
        s.sim.exp.motors[1].holding = true;
        s.sim.exp.burn_left = 1.0;
        s.sim.exp.burn_active_wire = Some(0);
        s.on_key(key(KeyCode::Tab));
        s.on_key(key(KeyCode::Enter));
        assert!(!s.sim.exp.motor && !s.sim.exp.drv.inited && s.sim.exp.burn_left == 0.0);
        assert!(s.sim.exp.motors.iter().all(|m| !m.running && !m.holding));
        assert!(s.sim.exp.exp12v && s.sim.exp.sln);
        assert!(s.sim.exp.power_off_request.is_none());
        assert_eq!(s.sim.exp.burn_count, 0); // Force cannot arm/fire a wire.
    }
    #[test]
    fn all_off_handles_partial_success_and_other_dialogs_without_losing_confirmation() {
        let mut s = ready();
        s.sim.exp.power_off_request = None;
        s.sim.exp.exp12v = true;
        s.sim.exp.sln = true;
        s.sim.exp.heater[0] = 50;
        s.sim.run("exp.power_all_off");
        assert!(!s.sim.exp.sln && s.sim.exp.motor && s.sim.exp.exp12v);
        assert_eq!(s.sim.exp.power_off_request.as_ref().unwrap().mask, 5);
        s.num_edit = Some(("exp.ht_target", "3000".into()));
        assert!(!s.power_off_confirmation_visible());
        s.on_key(key(KeyCode::Esc));
        assert!(s.power_off_confirmation_visible());
        s.on_key(key(KeyCode::Right));
        s.on_key(key(KeyCode::Enter));
        assert!(!s.sim.exp.exp12v && !s.sim.exp.motor && !s.sim.exp.sln);
        assert!(s.sim.exp.heater.iter().all(|&n| n == 0));
    }
}

#[cfg(test)]
mod flow_visibility_tests {
    use super::*;
    #[test]
    fn both_actions_remain_selectable_after_applied_state_changes() {
        let mut st = State::new();
        st.tab = Tab::Exp;
        st.page[Sub::Exp.idx()] = 11;
        for applied in [Some(true), Some(false), None] {
            st.sim.exp.flows.channels[0].applied = applied;
            st.control_key(KeyCode::Home, false);
            st.control_key(KeyCode::Down, false);
            assert_eq!(
                Sub::Exp.controls(11)[st.sel[Sub::Exp.idx()][11]].id,
                "exp.flow_enable"
            );
            st.control_key(KeyCode::Down, false);
            assert_eq!(
                Sub::Exp.controls(11)[st.sel[Sub::Exp.idx()][11]].id,
                "exp.flow_disable"
            );
        }
    }
}

#[cfg(test)]
mod lev_navigation_tests {
    use super::*;

    #[test]
    fn offset_draft_and_simulated_obc_are_independent() {
        let mut st = State::new();
        st.tab = Tab::Obc;
        st.page[Sub::Obc.idx()] = 3;
        let edit = Sub::Obc.controls(3).iter().position(|c| c.id == "obc.lev_cal_edit").unwrap();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        st.activate(Sub::Obc, edit, 0, false);
        st.on_key(key(KeyCode::Char('7')));
        st.on_key(key(KeyCode::Esc));
        assert_eq!(st.sim.lev.offsets[0], None);
        st.activate(Sub::Obc, edit, 0, false);
        st.on_key(key(KeyCode::Char('7')));
        st.on_key(key(KeyCode::Tab));
        st.on_key(key(KeyCode::Enter));
        st.sim.run("obc.lev_cal_get");
        assert_eq!(st.sim.lev.offset_status, "NULL");
        assert_eq!(st.sim.lev.offsets[0], Some(7));
        st.sim.run("obc.lev_cal_set");
        st.sim.lev.offsets[0] = Some(3);
        st.sim.run("obc.lev_cal_get");
        assert_eq!(st.sim.lev.offsets[0], Some(7));
    }

    #[test]
    fn lev_visits_settings_trap_and_move_and_restores_each_selection() {
        let mut st = State::new();
        st.tab = Tab::Obc;
        let sub = Sub::Obc;
        let si = sub.idx();
        st.page[si] = 3;
        for (key, expected) in [
            (KeyCode::Down, "obc.lev_stat"),
            (KeyCode::Right, "obc.lev_trap_x"),
            (KeyCode::End, "obc.lev_trap_start"),
            (KeyCode::Right, "obc.lev_move_x"),
            (KeyCode::End, "obc.lev_move_start"),
            (KeyCode::Left, "obc.lev_trap_start"),
            (KeyCode::Left, "obc.lev_stat"),
        ] {
            st.control_key(key, false);
            assert_eq!(sub.controls(3)[st.sel[si][3]].id, expected);
        }
        assert_eq!(sub.adjacent_page(3, 1), 0);
    }
}
