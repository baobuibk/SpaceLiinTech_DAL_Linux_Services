//! Standalone dose draft and EXP-owned status. No optimistic hardware state.
use crate::controls::{Control, Kind};

pub const IDS: [&str; 13] = [
    "v1", "v2", "pump", "air", "flow", "", "", "prime", "drop", "delivery", "timeout", "delay", "p4",
];
pub fn field(id: &str) -> Option<usize> {
    let name = id.strip_prefix("exp.dose_")?;
    IDS.iter().position(|x| !x.is_empty() && *x == name)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub id: u32,
    pub step: u32,
    pub measuring: bool,
    pub steps: [String; 3],
    pub next: u32,
    pub state: String,
    pub busy: bool,
    pub error: String,
    pub elapsed_ms: u32,
    pub volume_ul: f64,
    pub flow: f64,
    pub valid: bool,
    pub configured: bool,
    pub medium: String,
    pub detection_valid: bool,
    pub flow_flags: Option<u16>,
}

pub struct Dose {
    pub draft: [i32; 13],
    pub actual: Option<[i32; 13]>,
    pub status: Option<Status>,
    pub seen: Option<f64>,
    pub message: String,
    pub watch: bool,
    pub queried: f64,
}
impl Default for Dose {
    fn default() -> Self {
        Self {
            draft: [0, 1, 0, 1, 0, 0, 0, 100, 23, 1000, 3000, 10, 4],
            actual: None,
            status: None,
            seen: None,
            message: "Read MCU status or edit and Apply configuration".into(),
            watch: false,
            queried: 0.0,
        }
    }
}

fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|part| {
        let (k, v) = part.split_once('=')?;
        (k == key).then_some(v)
    })
}
fn uint(line: &str, key: &str) -> Option<u32> {
    value(line, key)?.parse().ok()
}
fn boolean(line: &str, key: &str) -> Option<bool> {
    match uint(line, key)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

impl Dose {
    pub fn validate(&self) -> Result<(), String> {
        let d = self.draft;
        if !(0..4).contains(&d[0])
            || !(0..4).contains(&d[1])
            || d[0] == d[1]
            || !(0..=4).contains(&d[2])
            || !(0..=4).contains(&d[3])
            || d[2] == d[3]
            || !(0..=4).contains(&d[12])
            || d[12] == d[2] || d[12] == d[3]
            || !(0..2).contains(&d[4])
            || d[7] <= 0
            || d[8] <= 0
            || !(1..=86400000).contains(&d[10])
            || !(0..=86400000).contains(&d[11])
            || d[9] <= 0
            || d[9] >= d[10]
        {
            return Err("Use distinct valves/pumps, positive volumes, and delivery time shorter than Timeout".into());
        }
        Ok(())
    }
    pub fn config_command(&self) -> Result<String, String> {
        self.validate()?;
        let mut d = self.draft;
        d[0] += 1;
        d[1] += 1;
        d[4] += 1;
        let command = format!(
            "dose_config {}",
            d.iter().map(i32::to_string).collect::<Vec<_>>().join(" ")
        );
        if command.len() > 95 {
            return Err("Dose configuration exceeds EXP command limit".into());
        }
        Ok(command)
    }
    pub fn receive_record(&mut self, op: u8, p: &[u8], now: f64) -> bool {
        if p.len() != 32 || p[..3] != [1, 1, op] {
            return false;
        }
        let u32_at = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        if op == 1 {
            self.actual = None;
            return true;
        }
        if op == 2 {
            let mut v = [0; 13];
            if p[31] > 5 { return false; }
            v[12] = i32::from(p[31]) - 1;
            for i in 0..5 {
                v[i] = i32::from(p[i + 3]);
            }
            for i in [0, 1, 4] {
                v[i] -= 1;
            }
            v[5] = u16::from_le_bytes([p[8], p[9]]) as i32;
            v[6] = i32::from(p[10]);
            for i in 0..5 {
                let Ok(value) = i32::try_from(u32_at(11 + 4 * i)) else {
                    return false;
                };
                v[7 + i] = value;
            }
            self.actual = Some(v);
            return true;
        }
        const STATES: [&str; 15] = [
            "IDLE",
            "PREPARING",
            "WAIT_FLOW",
            "OPEN_1",
            "OPEN_2",
            "START_PUMP",
            "RUNNING",
            "STOP_PUMP",
            "SETTLE",
            "CLOSE_1",
            "CLOSE_2",
            "DONE",
            "STOPPED",
            "FAULT",
            "STEP_DELAY",
        ];
        const ERRORS: [&str; 7] = ["NONE", "BUSY", "POWER", "FLOW", "IO", "TIMEOUT", "MAX_RUN"];
        const STEPS: [&str; 5] = ["WAITING", "RUNNING", "DONE", "ERROR", "STOPPED"];
        const MEDIA: [&str; 3] = ["UNKNOWN", "AIR_DETECTED", "NO_AIR_DETECTED"];
        if op != 3 || p[3] >= 15 || p[4] >= 7 || p[8] >= 3 || p[9..12].iter().any(|v| *v >= 5) {
            return false;
        }
        self.status = Some(Status {
            id: u32_at(13),
            state: STATES[p[3] as usize].into(),
            error: ERRORS[p[4] as usize].into(),
            busy: p[5] & 1 != 0,
            valid: p[5] & 2 != 0,
            configured: p[5] & 4 != 0,
            measuring: p[5] & 8 != 0,
            detection_valid: p[5] & 16 != 0,
            step: p[6].into(),
            next: p[7].into(),
            medium: MEDIA[p[8] as usize].into(),
            steps: std::array::from_fn(|i| STEPS[p[9 + i] as usize].into()),
            elapsed_ms: u32_at(17),
            volume_ul: f32::from_bits(u32_at(21)).into(),
            flow: f32::from_bits(u32_at(25)).into(),
            flow_flags: Some(u16::from_le_bytes([p[29], p[30]])),
        });
        self.seen = Some(now);
        self.watch = p[5] & 1 != 0;
        self.message = "Delivery status received from EXP".into();
        true
    }
    pub fn matches_actual(&self) -> bool {
        self.actual == Some(self.draft) && self.status.as_ref().is_some_and(|s| s.configured)
    }

    pub fn receive(&mut self, command: &str, payload: &[u8], now: f64) {
        if !command.starts_with("exp_run dose_") {
            return;
        }
        let Some((code, text)) = crate::proto::dec_exp_text(payload) else {
            self.message = "Invalid EXP reply; state unknown".into();
            self.seen = None;
            self.watch = false;
            return;
        };
        if code != 0
            || text
                .lines()
                .any(|l| l.trim().starts_with("ERROR") || l.trim().starts_with("Usage:"))
        {
            self.message = text.trim().to_string();
            self.watch = false;
            if command.starts_with("exp_run dose_config") {
                self.actual = None;
            }
            if command == "exp_run dose_status" {
                self.seen = None;
            }
            return;
        }
        if command.starts_with("exp_run dose_start ") || command == "exp_run dose_stop" {
            self.message = text.trim().to_string();
            self.watch = true;
            self.queried = now - 1.0;
        }
        if command.starts_with("exp_run dose_config") {
            self.actual = None;
            self.message = "Configuration sent; read status to verify".into();
        }
        if command != "exp_run dose_status" {
            return;
        }
        if let Some((status, actual)) = Self::parse(&text) {
            self.watch = status.busy;
            self.status = Some(status);
            self.actual = Some(actual);
            self.seen = Some(now);
            self.message =
                "MCU status received (DONE confirms electrical commands, not valve position)"
                    .into();
        } else {
            self.message = "Unrecognized dose_status; check EXP firmware version".into();
            self.seen = None;
            self.watch = false;
        }
    }
    fn parse(text: &str) -> Option<(Status, [i32; 13])> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("dose id="))?;
        let flow: f64 = value(line, "flow_uL_min")?.parse().ok()?;
        let volume: f64 = value(line, "volume_uL")?.parse().ok()?;
        if !flow.is_finite() || !volume.is_finite() || volume < 0.0 {
            return None;
        }
        let detection = text
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("flow_medium="));
        let medium = detection.and_then(|l| value(l, "flow_medium"));
        let detection_valid = detection.and_then(|l| boolean(l, "detection_valid")) == Some(true)
            && matches!(medium, Some("AIR_DETECTED" | "NO_AIR_DETECTED"));
        let flow_flags = detection
            .and_then(|l| value(l, "flow_flags"))
            .and_then(|v| v.strip_prefix("0x"))
            .and_then(|v| u16::from_str_radix(v, 16).ok());
        let status = Status {
            id: uint(line, "id")?,
            step: uint(line, "step")?,
            measuring: boolean(line, "measuring")?,
            steps: {
                let steps = text.lines().find(|l| l.starts_with("steps "))?;
                [
                    value(steps, "B1")?.into(),
                    value(steps, "B2")?.into(),
                    value(steps, "B3")?.into(),
                ]
            },
            next: uint(text.lines().find(|l| l.starts_with("steps "))?, "next")?,
            state: value(line, "state")?.into(),
            busy: boolean(line, "busy")?,
            error: value(line, "error")?.into(),
            elapsed_ms: uint(line, "elapsed_ms")?,
            volume_ul: volume,
            flow,
            valid: boolean(line, "valid")?,
            configured: boolean(line, "configured")?,
            medium: if detection_valid {
                medium.unwrap().into()
            } else {
                "UNKNOWN".into()
            },
            detection_valid,
            flow_flags,
        };
        let cfg = text.lines().find(|l| l.starts_with("v1="))?;
        let mut d = [0i32; 13];
        for (i, key) in [
            "v1",
            "v2",
            "pump",
            "air",
            "flow",
            "Hz",
            "Vpp",
            "prime",
            "drop",
            "delivery_ms",
            "timeout_ms",
            "delay_ms",
        ]
        .iter()
        .enumerate()
        {
            d[i] = i32::try_from(uint(cfg, key)?).ok()?;
        }
        d[12] = uint(cfg, "p4").and_then(|p| i32::try_from(p).ok()).unwrap_or(-1);
        d[0] -= 1;
        d[1] -= 1;
        d[4] -= 1;
        Some((status, d))
    }
}

pub static CONTROLS: &[Control] = &[
    Control { group:"Hardware", id:"exp.dose_v1", label:"Valve 1", kind:Kind::Choice(&["V1","V2","V3","V4"]), hint:"Select distinct physical valve outputs." },
    Control { group:"Hardware", id:"exp.dose_v2", label:"Valve 2", kind:Kind::Choice(&["V1","V2","V3","V4"]), hint:"Select distinct physical valve outputs." },
    Control { group:"Hardware", id:"exp.dose_pump", label:"Pump 1 (water pump)", kind:Kind::Choice(&["U11","U15 ch1","U15 ch2","U15 ch3","U15 ch4"]), hint:"Select the water pump output; distinct from the air pump." },
    Control { group:"Hardware", id:"exp.dose_air", label:"Pump 2 (air pump)", kind:Kind::Choice(&["U11","U15 ch1","U15 ch2","U15 ch3","U15 ch4"]), hint:"Select the air pump output. Configure the U11 driver type first if used." },
    Control { group:"Hardware", id:"exp.dose_p4", label:"Pump 4 (air pump)", kind:Kind::Choice(&["U11","U15 ch1","U15 ch2","U15 ch3","U15 ch4"]), hint:"Runs with Pump 1 during B1/B2. Select an output distinct from Pump 1 and Pump 2." },
    Control { group:"Hardware", id:"exp.dose_flow", label:"Flow sensor", kind:Kind::Choice(&["Flow 1","Flow 2"]), hint:"Required for B1 and B2; B3 does not read flow." },

    Control {group:"Process parameters",id:"exp.dose_prime",label:"Vprime",kind:Kind::Step{min:1,max:2147483647,_step:1,unit:"uL"},hint:"B1: volume after Flow 1 detects liquid. Default 100 uL."},
    Control {group:"Process parameters",id:"exp.dose_drop",label:"Vdrop",kind:Kind::Step{min:1,max:2147483647,_step:1,unit:"uL"},hint:"B2: deliver exactly this integrated volume, with no added offset. Default 23 uL."},
    Control {group:"Process parameters",id:"exp.dose_delivery",label:"Delivery time",kind:Kind::Step{min:1,max:86400000,_step:1,unit:"ms"},hint:"B3: P2 ON duration after both valves close."},
    Control {group:"Process parameters",id:"exp.dose_timeout",label:"Timeout (all steps)",kind:Kind::Step{min:1,max:86400000,_step:1,unit:"ms"},hint:"Common per-step deadline including preparation, valve operations and water detection. Default 3000 ms."},
    Control {group:"Process parameters",id:"exp.dose_delay",label:"Inter-step delay",kind:Kind::Step{min:0,max:86400000,_step:1,unit:"ms"},hint:"Minimum wait after both valves close, before the next automatic step. Default 10 ms."},
    Control { group:"Config", id:"exp.dose_apply", label:"Apply configuration", kind:Kind::Action, hint:"Send and verify configuration; resets sequence to B1." },
    Control { group:"Manual run", id:"exp.dose_all", label:"Run all steps", kind:Kind::Danger, hint:"EXP runs B1, B2 and B3 in order. STOP or a fault ends the sequence." },
    Control { group:"Manual run", id:"exp.dose_b1", label:"Start B1 - primer", kind:Kind::Danger, hint:"Run priming; complete then wait for the user to start B2." },
    Control { group:"Manual run", id:"exp.dose_b2", label:"Start B2 - dose", kind:Kind::Danger, hint:"Requires B1 DONE. Complete then wait for the user to start B3." },
    Control { group:"Manual run", id:"exp.dose_b3", label:"Start B3 - delivery", kind:Kind::Danger, hint:"Requires B2 DONE. Close both valves, run P2 for Delivery time." },
    Control { group:"Manual run", id:"exp.dose_stop", label:"STOP experiment", kind:Kind::Action, hint:"Stop the active pump, close both valves and reset sequence to B1." },
    Control { group:"Manual run", id:"exp.dose_status", label:"Read status", kind:Kind::Action, hint:"Read EXP step states and actual applied settings." },

];

#[cfg(test)]
pub const TEST_STATUS: &str = "dose id=7 state=RUNNING busy=1 error=NONE elapsed_ms=100 volume_uL=12.500 flow_uL_min=6000.000 valid=1 configured=1 step=1 measuring=1\nv1=1 v2=2 pump=0 air=1 flow=1 Hz=0 Vpp=0 prime=100 drop=23 delivery_ms=1000 timeout_ms=3000 delay_ms=10 p4=4\nsteps B1=RUNNING B2=WAITING B3=WAITING next=1";
#[cfg(test)]
mod tests {
    use super::*;
    fn payload(text: &str) -> Vec<u8> {
        let mut p = vec![0];
        p.extend_from_slice(&(text.len() as u16).to_le_bytes());
        p.extend_from_slice(text.as_bytes());
        p
    }
    #[test]
    fn four_parameters_defaults_and_roundtrip() {
        let mut d = Dose::default();
        assert_eq!(&d.draft[7..12], &[100, 23, 1000, 3000, 10]);
        assert_eq!(
            d.config_command().unwrap(),
            "dose_config 1 2 0 1 1 0 0 100 23 1000 3000 10 4"
        );
        assert!(!d.matches_actual());
        d.receive("exp_run dose_status", &payload(TEST_STATUS), 1.0);
        assert!(d.matches_actual() && d.watch);
        let status = d.status.as_ref().unwrap();
        assert_eq!(
            (status.step, status.measuring, status.volume_ul),
            (1, true, 12.5)
        );
        d.draft[8] = 50;
        assert!(!d.matches_actual());
        assert!(d.config_command().unwrap().contains("100 50 1000 3000"));
    }
    #[test]
    fn invalid_inputs_and_unapplied_configuration() {
        let mut d = Dose::default();
        d.receive(
            "exp_run dose_status",
            &payload(&TEST_STATUS.replace("configured=1", "configured=0")),
            1.0,
        );
        assert!(!d.matches_actual());
        for (index, value) in [(0, 1), (3, 0), (7, 0), (8, 0), (9, 3000), (10, 0)] {
            let mut d = Dose::default();
            d.draft[index] = value;
            assert!(d.config_command().is_err());
        }
    }
    #[test]
    fn liquid_detection_is_not_inferred_from_flow() {
        let mut d = Dose::default();
        d.receive("exp_run dose_status", &payload(TEST_STATUS), 1.0);
        assert_eq!(d.status.as_ref().unwrap().medium, "UNKNOWN");
        for medium in ["AIR_DETECTED", "NO_AIR_DETECTED"] {
            let text =
                format!("{TEST_STATUS}\nflow_medium={medium} flow_flags=0x0000 detection_valid=1");
            d.receive("exp_run dose_status", &payload(&text), 1.0);
            assert_eq!(d.status.as_ref().unwrap().medium, medium);
        }
    }
    #[test]
    fn failed_config_never_becomes_applied_and_done_stops_polling() {
        let mut d = Dose::default();
        d.receive("exp_run dose_status", &payload(TEST_STATUS), 1.0);
        d.receive("exp_run dose_config ...", &payload("ERROR dose BUSY"), 2.0);
        assert!(d.actual.is_none());
        d.receive(
            "exp_run dose_status",
            &payload(&TEST_STATUS.replace("state=RUNNING busy=1", "state=DONE busy=0")),
            3.0,
        );
        assert!(!d.watch);
        d.receive("exp_run dose_status", &payload("Unknown command"), 4.0);
        assert!(d.seen.is_none());
    }
}
