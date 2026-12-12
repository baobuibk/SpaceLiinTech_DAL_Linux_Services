use crate::controls::{Control, Kind};
use crate::proto::{cmd, Cmd};

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

const DEVICE: u8 = 0x09;

pub fn matches(cmd: &Cmd) -> bool {
    matches!((cmd.ty, cmd.addr), (1, 0x16 | 0x17)) && cmd.payload.first() == Some(&DEVICE)
}

const DEFAULTS: [i32; 7] = [2, 3, 1, 2, 0, 0, 0];
const VALVES: &[&str] = &["V1", "V2", "V3", "V4"];
const PUMPS: &[&str] = &["U15 ch1", "U15 ch2", "U15 ch3", "U15 ch4"];

pub fn field(id: &str) -> Option<usize> {
    [
        "exp.collect_v1",
        "exp.collect_v2",
        "exp.collect_p3",
        "exp.collect_p5",
        "",
        "",
        "exp.collect_duration",
    ]
    .iter()
    .position(|&field| !field.is_empty() && field == id)
}

fn config_wire(v: [i32; 7]) -> Option<[u8; 11]> {
    if v[..4].iter().any(|n| !(0..=3).contains(n))
        || v[0] == v[1]
        || v[2] == v[3]
        || ((v[4] != 0 || v[5] != 0) && (!(50..=800).contains(&v[4]) || !(1..=250).contains(&v[5])))
        || !(0..=86400).contains(&v[6])
    {
        return None;
    }
    let mut out = [0; 11];
    for (byte, number) in out[..4].iter_mut().zip(&v[..4]) {
        *byte = *number as u8 + 1;
    }
    out[4..6].copy_from_slice(&(v[4] as u16).to_le_bytes());
    out[6] = v[5] as u8;
    out[7..].copy_from_slice(&(v[6] as u32).to_le_bytes());
    Some(out)
}

fn decode_config(detail: &str) -> Option<[i32; 7]> {
    let (_, values) = detail.split_once(" config=")?;
    let mut values = values.split_whitespace();
    let mut config = [0; 7];
    for (i, number) in config.iter_mut().enumerate() {
        let parsed: i32 = values.next()?.parse().ok()?;
        *number = if i < 4 {
            parsed.checked_sub(1)?
        } else {
            parsed
        };
    }
    if values.next().is_some() {
        return None;
    }
    config_wire(config)?;
    Some(config)
}

pub static CONTROLS: &[Control] = &[
    Control {
        group: "Hardware",
        id: "exp.collect_v1",
        label: "Valve 3",
        kind: Kind::Choice(VALVES),
        hint: "Select a physical output distinct from the second valve.",
    },
    Control {
        group: "Hardware",
        id: "exp.collect_v2",
        label: "Valve 4",
        kind: Kind::Choice(VALVES),
        hint: "Select a physical output distinct from the first valve.",
    },
    Control {
        group: "Hardware",
        id: "exp.collect_p3",
        label: "Pump 3 (water pump)",
        kind: Kind::Choice(PUMPS),
        hint: "Select a U15 output distinct from P5.",
    },
    Control {
        group: "Hardware",
        id: "exp.collect_p5",
        label: "Pump 5 (air pump)",
        kind: Kind::Choice(PUMPS),
        hint: "Select a U15 output distinct from P3.",
    },
    Control {
        group: "Settings",
        id: "exp.collect_duration",
        label: "Auto-stop after",
        kind: Kind::Step {
            min: 0,
            max: 86400,
            _step: 1,
            unit: "s",
        },
        hint: "Counts from COLLECTING. Zero means manual stop only.",
    },
    Control {
        group: "Config",
        id: "exp.collect_config_apply",
        label: "Apply configuration",
        kind: Kind::Action,
        hint: "Requires EXP standby and Delivery idle. Does not start Collect.",
    },
    Control {
        group: "Config",
        id: "exp.collect_config_read",
        label: "Read configuration",
        kind: Kind::Action,
        hint: "Read applied EXP values without altering this draft.",
    },
    Control {
        group: "Manual run",
        id: "exp.collect_status",
        label: "Read status",
        kind: Kind::Action,
        hint: "Read the current EXP phase, error and transport.",
    },
    Control {
        group: "Manual run",
        id: "exp.collect_start",
        label: "Start collection",
        kind: Kind::Danger,
        hint: "EXP opens the applied valve pair, arms F2 and starts the applied pump pair.",
    },
    Control {
        group: "Manual run",
        id: "exp.collect_stop",
        label: "Stop collection",
        kind: Kind::Action,
        hint: "Ask EXP to stop and park the collection path.",
    },
];

fn request(op: u8, token: u32, offset: u8) -> Cmd {
    let (name, addr, len) = match op {
        0 => ("fld_cfg collect status", 0x16, 32),
        1 => ("fld_ctl collect start", 0x17, 8),
        2 => ("fld_ctl collect stop", 0x17, 8),
        4 => ("fld_cfg collect config get", 0x16, 32),
        5 => ("fld_cfg collect config set", 0x16, 32),
        _ => ("fld_cfg collect result", 0x16, 32),
    };
    let mut payload = vec![0; len];
    payload[..3].copy_from_slice(&[DEVICE, 1, op]);
    payload[3..7].copy_from_slice(&token.to_le_bytes());
    payload[7] = offset;
    cmd(name, 1, addr, payload, 2)
}

fn new_token() -> u32 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u8(DEVICE);
    (hasher.finish() as u32).max(1)
}

pub struct Collect {
    pending: Option<(u8, u32, f64)>,
    submitted: bool,
    setup: [u8; 11],
    pub draft: [i32; 7],
    pub actual: Option<[i32; 7]>,
    detail: Vec<u8>,
    record: Option<(u8, u8)>,
    next_poll: Option<f64>,
    pub status: Option<(String, f64)>,
    pub message: String,
    pub action_result: String,
}

impl Default for Collect {
    fn default() -> Self {
        Self {
            pending: None,
            submitted: false,
            setup: [0; 11],
            draft: DEFAULTS,
            actual: None,
            detail: Vec::new(),
            record: None,
            next_poll: None,
            status: None,
            message: String::new(),
            action_result: String::new(),
        }
    }
}

impl Collect {
    pub fn plan(&self, id: &str) -> Result<Vec<Cmd>, String> {
        if self
            .pending
            .is_some_and(|(op, _, _)| op != 0 || id != "exp.collect_stop")
        {
            return Err("Collect request already pending".into());
        }
        let op = match id {
            "exp.collect_status" => 0,
            "exp.collect_start" => 1,
            "exp.collect_stop" => 2,
            "exp.collect_config_read" => 4,
            "exp.collect_config_apply" => 5,
            _ => return Err("Unknown Collect operation".into()),
        };
        let mut cmd = request(op, new_token(), 0);
        if op == 5 {
            let config = config_wire(self.draft).ok_or(
                "Select distinct valves and distinct U15 outputs, and check the setting ranges",
            )?;
            cmd.payload[8..19].copy_from_slice(&config);
        }
        Ok(vec![cmd])
    }

    pub fn begin(&mut self, cmd: &Cmd, now: f64) {
        let op = cmd.payload[2];
        let token = u32::from_le_bytes(cmd.payload[3..7].try_into().unwrap());
        self.pending = Some((op, token, now + 55.0));
        self.submitted = false;
        if op == 5 {
            self.setup.copy_from_slice(&cmd.payload[8..19]);
        }
        self.detail.clear();
        self.record = None;
        self.next_poll = None;
        self.message = "Submitting to OBC…".into();
        if matches!(op, 1 | 2) {
            self.status = None;
            self.action_result.clear();
        }
    }

    pub fn poll(&mut self, now: f64) -> Option<Cmd> {
        if let Some((op, token, deadline)) = self.pending {
            if now >= deadline {
                self.fail("Result timed out", op);
                return None;
            }
            if self.submitted && self.next_poll.is_some_and(|at| now >= at) {
                self.next_poll = None;
                return Some(request(3, token, self.detail.len() as u8));
            }
        } else if self.next_poll.is_some_and(|at| now >= at) {
            let cmd = request(0, new_token(), 0);
            self.begin(&cmd, now);
            return Some(cmd);
        }
        None
    }

    fn fail(&mut self, detail: &str, op: u8) {
        self.pending = None;
        self.next_poll = None;
        self.status = None;
        if matches!(op, 0 | 4 | 5) {
            if matches!(op, 4 | 5) {
                self.actual = None;
            }
            self.message = detail.into();
        } else {
            self.action_result = format!("{detail}; read status before retrying");
            self.message = "EXP phase unconfirmed".into();
        }
    }

    /// Returns true when a fresh phase has been received.
    pub fn receive(&mut self, sent: &Cmd, reply: Option<&[u8]>, now: f64) -> bool {
        let Some((op, token, _)) = self.pending else {
            return false;
        };
        let mut expected = request(
            if self.submitted { 3 } else { op },
            token,
            self.detail.len() as u8,
        );
        if !self.submitted && op == 5 {
            expected.payload[8..19].copy_from_slice(&self.setup);
        }
        if sent.payload != expected.payload || sent.addr != expected.addr {
            return false;
        }
        let Some(payload) = reply else {
            self.fail("Collect request or result unavailable", op);
            return false;
        };
        if !self.submitted {
            if (!matches!(op, 1 | 2) && payload == [0; 32])
                || (matches!(op, 1 | 2) && payload.len() == 4)
            {
                self.submitted = true;
                self.next_poll = Some(now + 0.2);
                self.message = "OBC queued request".into();
                return false;
            }
        } else if payload.len() == 32 {
            let (state, length, offset) = (payload[0], payload[1], payload[2]);
            if matches!(state, 1 | 2) && payload[1..] == [0; 31] && self.record.is_none() {
                self.next_poll = Some(now + 0.5);
                self.message = "Waiting for EXP…".into();
                return false;
            }
            if matches!(state, 3 | 4)
                && length <= 127
                && usize::from(offset) == self.detail.len()
                && offset <= length
                && self.record.is_none_or(|record| record == (state, length))
            {
                self.record = Some((state, length));
                let count = usize::from(length - offset).min(29);
                self.detail.extend_from_slice(&payload[3..3 + count]);
                if self.detail.len() < usize::from(length) {
                    self.next_poll = Some(now);
                    return false;
                }
                if let Ok(detail) = String::from_utf8(std::mem::take(&mut self.detail)) {
                    self.pending = None;
                    self.next_poll = None;
                    if matches!(op, 4 | 5) {
                        if state == 3 {
                            let actual = decode_config(&detail);
                            if actual.is_none()
                                || (op == 5 && actual.and_then(config_wire) != Some(self.setup))
                            {
                                self.fail("Invalid Collect configuration reply", op);
                            } else {
                                self.actual = actual;
                                self.message = if op == 5 {
                                    "Collect configuration applied"
                                } else {
                                    "Collect configuration received"
                                }
                                .into();
                            }
                        } else {
                            self.fail(&detail, op);
                        }
                        return false;
                    }
                    if op != 0 {
                        self.action_result = detail;
                        self.message = "Reading EXP phase…".into();
                        self.next_poll = Some(now);
                    } else if state == 3 {
                        if let Some(phase) = detail.split_whitespace().nth(1) {
                            if !matches!(phase, "state=STANDBY" | "state=FAULT" | "state=OFFLINE") {
                                self.next_poll = Some(now + 2.0);
                            }
                        }
                        self.status = Some((detail, now));
                        self.message = "Status received".into();
                        return true;
                    } else {
                        self.fail(&detail, op);
                    }
                    return false;
                }
            }
        }
        self.fail("Invalid Collect reply", op);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(state: u8, text: &[u8], offset: usize) -> [u8; 32] {
        let mut out = [0; 32];
        out[..3].copy_from_slice(&[state, text.len() as u8, offset as u8]);
        let count = (text.len() - offset).min(29);
        out[3..3 + count].copy_from_slice(&text[offset..offset + count]);
        out
    }

    #[test]
    fn collects_chunked_result_without_replaying_start() {
        let mut c = Collect::default();
        let start = request(1, 42, 0);
        assert_eq!((start.ty, start.addr), (1, 0x17));
        assert_eq!(start.payload, [9, 1, 1, 42, 0, 0, 0, 0]);
        c.begin(&start, 0.0);
        c.receive(&start, Some(&42u32.to_le_bytes()), 0.0);
        assert!(c.plan("exp.collect_stop").is_err());
        let poll = c.poll(0.3).unwrap();
        assert_eq!(poll.payload.len(), 32);
        assert_eq!(&poll.payload[..8], &[9, 1, 3, 42, 0, 0, 0, 0]);
        let detail = b"CAN outcome unconfirmed; read status before retrying";
        c.receive(&poll, Some(&record(4, detail, 0)), 0.5);
        let next = c.poll(0.5).unwrap();
        assert_eq!(next.payload[7], 29);
        c.receive(&next, Some(&record(4, detail, 29)), 0.7);
        assert_eq!(c.action_result.as_bytes(), detail);
        let status = c.poll(0.7).unwrap();
        assert_eq!((status.ty, status.addr, status.payload[2]), (1, 0x16, 0));
    }

    #[test]
    fn status_uses_binary_fluidics_and_reports_fresh_phase() {
        use crate::link::Mode;
        use crate::live::unwired_in;

        assert!(unwired_in(Mode::Console, "exp.collect_status").is_some());
        assert!(unwired_in(Mode::Rs422, "exp.collect_status").is_none());

        let mut c = Collect::default();
        let status = request(0, 42, 0);
        c.begin(&status, 0.0);
        assert_eq!(
            crate::proto::encode_tc(1, 0x18, &[]),
            [0xa5, 1, 0x18, 0, 0, 0xff, 0xff]
        );
        c.receive(&status, Some(&[0; 32]), 0.1);
        let poll = c.poll(0.4).unwrap();
        let detail = b"CAN state=STANDBY error=NONE";
        assert!(c.receive(&poll, Some(&record(3, detail, 0)), 0.5));
        assert_eq!(c.status.unwrap().0.as_bytes(), detail);
    }

    #[test]
    fn applies_distinct_hardware_and_duration_without_rewriting_draft() {
        let mut c = Collect::default();
        c.draft = [1, 0, 3, 0, 0, 0, 120];
        let apply = c.plan("exp.collect_config_apply").unwrap().remove(0);
        assert_eq!(&apply.payload[8..19], &[2, 1, 4, 1, 0, 0, 0, 120, 0, 0, 0]);
        c.begin(&apply, 0.0);
        c.receive(&apply, Some(&[0; 32]), 0.1);
        let expected = c.draft;
        c.draft[6] = 130;
        let poll = c.poll(0.4).unwrap();
        let detail = b"CAN config=2 1 4 1 0 0 120";
        c.receive(&poll, Some(&record(3, detail, 0)), 0.5);
        assert_eq!(c.actual, Some(expected));
        assert_eq!(c.draft[6], 130);
        c.draft[0] = c.draft[1];
        assert!(c.plan("exp.collect_config_apply").is_err());
    }

    #[test]
    fn failed_control_does_not_retry_and_can_be_read_back() {
        let mut c = Collect::default();
        let stop = request(2, 42, 0);
        c.begin(&stop, 0.0);
        assert!(!c.receive(&stop, None, 1.0));
        assert!(c.action_result.contains("read status"));
        assert!(c.poll(10.0).is_none());
        assert!(c.plan("exp.collect_status").is_ok());
    }
}
