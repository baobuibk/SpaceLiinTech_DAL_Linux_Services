//! EXP-owned flow snapshots and asynchronous CLI requests; no hardware state is inferred from a draft.
use crate::{
    controls::{Control, Kind},
    json::Json,
    proto,
};

#[derive(Clone, Debug)]
pub struct Sample {
    pub flow: f64,
    pub temp: f64,
    pub sequence: u32,
    pub age_ms: u32,
    pub valid: bool,
    pub seen: f64,
}
#[derive(Clone, Debug)]
pub struct Channel {
    pub sample: Option<Sample>,
    pub reported: Option<(Option<i16>, Option<i16>)>,
    pub health: String,
    pub state: String,
    pub desired: Option<bool>,
    pub applied: Option<bool>,
    pub configured: Option<bool>,
    pub mode: String,
    pub desired_mode: String,
    pub product: Option<String>,
    pub error: Option<u32>,
    pub errors: Option<u32>,
    pub flags: Option<(u16, u32)>,
    pub medium: String,
    pub message: String,
}
impl Default for Channel {
    fn default() -> Self {
        Self {
            sample: None,
            reported: None,
            health: "Not read".into(),
            state: "Not read".into(),
            desired: None,
            applied: None,
            configured: None,
            mode: "n/a".into(),
            desired_mode: "n/a".into(),
            product: None,
            error: None,
            errors: None,
            flags: None,
            medium: "UNKNOWN".into(),
            message: "Read status or enable the sensor to begin".into(),
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Flow {
    pub selected: usize,
    pub mode_draft: [usize; 2],
    pub channels: [Channel; 2],
}
fn health(code: i64) -> &'static str {
    match code {
        0 => "Not initialized",
        1 => "Initializing",
        2 => "OK",
        3 => "No recent sample",
        4 => "Sensor error",
        5 => "Disabled",
        _ => "Unavailable",
    }
}
impl Channel {
    pub fn current(&self, now: f64) -> Option<&Sample> {
        self.sample
            .as_ref()
            .filter(|s| s.valid && s.age_ms as f64 + (now - s.seen).max(0.0) * 1000.0 <= 3000.0)
    }
}
impl Flow {
    /// Dim only the action redundant with the MCU-confirmed applied state.
    /// A draft or pending desired state never stands in for confirmation.
    pub fn control_redundant(&self, id: &str) -> bool {
        match (id, self.channels[self.selected].applied) {
            ("exp.flow_enable", Some(true)) | ("exp.flow_disable", Some(false)) => true,
            _ => false,
        }
    }
    pub fn snapshot(&mut self, data: &Json, fresh: bool, outer_age: u32, now: f64) {
        for i in 0..2 {
            let c = &mut self.channels[i];
            let group = 8 + i;
            let x = data.get("flow_channels").at(i);
            let normalized = !x.is_null();
            let code = if normalized {
                x.get("status").i64()
            } else {
                data.get("sensor_status").at(group).i64()
            };
            c.health = if fresh {
                health(code.unwrap_or(-1))
            } else {
                "Flow data unavailable"
            }
            .into();
            let get = |key: &str| {
                if normalized {
                    x.get(key).i64()
                } else {
                    data.get(match key {
                        "desired" => "sensor_desired",
                        "applied" => "sensor_applied",
                        "error" => "sensor_last_error",
                        "sequence" => "sensor_sample_seq",
                        _ => "sensor_age_ms",
                    })
                    .at(group)
                    .i64()
                }
            };
            c.desired = get("desired").map(|n| n != 0);
            c.applied = get("applied").map(|n| n != 0);
            c.error = get("error").map(|n| n as u32);
            let age = get("age_ms")
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(u32::MAX)
                .saturating_add(outer_age);
            let valid = fresh
                && code == Some(2)
                && age <= 3000
                && c.desired != Some(false)
                && c.applied != Some(false)
                && if normalized {
                    x.get("valid").bool() == Some(true)
                } else {
                    data.get("sensor_valid_mask")
                        .i64()
                        .is_some_and(|m| m & (1 << group) != 0)
                };
            let flow = if normalized {
                x.get("flow_ul_min").f64()
            } else {
                data.get("flow_ul_min").at(i).f64()
            };
            let temp = if normalized {
                x.get("temp_c").f64()
            } else {
                data.get("flow_temp_c").at(i).f64()
            };
            if let (Some(flow), Some(temp)) = (flow, temp) {
                if flow.is_finite() && temp.is_finite() {
                    c.sample = Some(Sample {
                        flow,
                        temp,
                        sequence: get("sequence").unwrap_or(0) as u32,
                        age_ms: age,
                        valid,
                        seen: now,
                    });
                    continue;
                }
            }
            if let Some(sample) = &mut c.sample {
                sample.valid = false;
            }
        }
    }
    pub fn plan(&self, id: &str) -> Result<Vec<proto::Cmd>, String> {
        let i = self.selected;
        let cfg = |op| proto::fld_flow(i,0x16,op,0);
        let cmd = match id {
            "exp.flow_enable" => proto::fld_flow(i,0x17,1,0),
            "exp.flow_disable" => proto::fld_flow(i,0x17,0,0),
            "exp.flow_init" => proto::fld_flow(i,0x17,2,0),
            "exp.flow_sample" => proto::fld_flow(i,0x17,3,0),
            "exp.flow_mode_set" => proto::fld_flow(i,0x16,3,self.mode_draft[i] as u8),
            "exp.flow_status" => return Ok(vec![cfg(4), cfg(5)]),
            "exp.flow_get" => cfg(5),
            "exp.flow_id" => cfg(6),
            _ => return Err("Unknown flow action".into()),
        };
        Ok(vec![cmd])
    }

    pub fn summary(&mut self, i: usize, flags: u8) {
        let c = &mut self.channels[i];
        let known = flags & 0x80 != 0;
        c.desired = known.then_some(flags & 1 != 0);
        c.applied = known.then_some(flags & 2 != 0);
        c.health = if known {health(((flags >> 3) & 7) as i64)} else {"Unavailable"}.into();
        if !known || flags & 7 != 7 {
            c.sample = None;
            c.flags = None;
            c.reported = None;
        }
    }

    pub fn failed(&mut self, cmd: &proto::Cmd, error: &str) {
        if cmd.ty != 1 || !matches!(cmd.addr,0x16|0x17) || cmd.payload.first()!=Some(&4) {return;}
        if let Some(&ch @ 1..=2) = cmd.payload.get(1) {
            let c = &mut self.channels[ch as usize-1];
            c.message = format!("Error: {error}");
            if cmd.addr==0x16 && cmd.payload[2]==5 {
                c.sample = None; c.flags = None; c.reported = None;
            }
        }
    }

    pub fn read_record(&mut self, cmd: &proto::Cmd, p: &[u8], now: f64) -> bool {
        if p.len()!=32 || p[..3]!=cmd.payload[..3] || !(1..=2).contains(&p[1]) {return false;}
        let i = (p[1]-1) as usize;
        let word = |o: usize| u32::from_le_bytes(p[o..o+4].try_into().unwrap());
        match p[2] {
            3 | 4 => {
                let Some(state) = ["disabled","initializing","ready","backoff","suspended"].get(p[4] as usize) else {return false;};
                if p[3]&0x80==0 || p[5]>1 || p[6]>1 || p[7]>1 {return false;}
                self.summary(i,p[3]);
                let c = &mut self.channels[i];
                c.state = (*state).into();
                c.mode = ["water","ipa"][p[5] as usize].into();
                c.desired_mode = ["water","ipa"][p[6] as usize].into();
                c.configured = Some(p[7]!=0); c.error = Some(p[8] as u32);
                c.product = (word(9)!=0).then(||format!("0x{:08X}",word(9)));
                c.errors = Some(word(17));
            }
            5 => {
                let flow = f32::from_bits(word(3)) as f64;
                let temp = f32::from_bits(word(7)) as f64;
                let Some(medium) = ["UNKNOWN","AIR_DETECTED","NO_AIR_DETECTED"].get(p[21] as usize) else {return false;};
                if !flow.is_finite() || !temp.is_finite() {return false;}
                let c = &mut self.channels[i];
                let sequence = word(13);
                c.sample = Some(Sample{flow,temp,sequence,age_ms:word(17),valid:true,seen:now});
                c.flags = Some((u16::from_le_bytes([p[11],p[12]]),sequence));
                c.medium = (*medium).into(); c.reported = None;
            }
            6 if word(3)!=0 => self.channels[i].product = Some(format!("0x{:08X}",word(3))),
            _ => return false,
        }
        self.channels[i].message = "OK: EXP readback".into();
        true
    }
}
pub const CONTROLS: &[Control] = &[
    Control {
        group: "Channel",
        id: "exp.flow_channel",
        label: "Flow channel",
        kind: Kind::Choice(&["Flow 0 / 0x0A", "Flow 1 / 0x0B"]),
        hint: "Zero-based EXP flow sensor channel.",
    },
    Control {
        group: "1. Sensor",
        id: "exp.flow_enable",
        label: "Enable sensor",
        kind: Kind::Action,
        hint: "Queue sensor_enable; wait for Sensor Manager result.",
    },
    Control {
        group: "1. Sensor",
        id: "exp.flow_disable",
        label: "Disable sensor",
        kind: Kind::Action,
        hint: "Queue sensor_disable; may be refused while Delivery or Collect owns flow.",
    },
    Control {
        group: "1. Sensor",
        id: "exp.flow_init",
        label: "Initialize sensor",
        kind: Kind::Action,
        hint: "Queues shared buffer/address/identity initialization; no immediate completion.",
    },
    Control {
        group: "2. Calibration",
        id: "exp.flow_mode",
        label: "Calibration",
        kind: Kind::Choice(&["water", "ipa"]),
        hint: "Local draft only; use Set calibration to send.",
    },
    Control {
        group: "2. Calibration",
        id: "exp.flow_mode_set",
        label: "Set calibration",
        kind: Kind::Action,
        hint: "Queue mode change; effective calibration changes only after DONE.",
    },
    Control {
        group: "3. Read",
        id: "exp.flow_status",
        label: "Read status + data",
        kind: Kind::Action,
        hint: "Read published state and cached sample; no new I2C acquisition.",
    },
    Control {
        group: "3. Read",
        id: "exp.flow_get",
        label: "Read cached sample",
        kind: Kind::Action,
        hint: "Flow, temperature, flags and medium from the last valid sample.",
    },
    Control {
        group: "3. Read",
        id: "exp.flow_sample",
        label: "Acquire sample",
        kind: Kind::Action,
        hint: "Queue one diagnostic acquisition; BUSY during experiment leases.",
    },
    Control {
        group: "3. Read",
        id: "exp.flow_id",
        label: "Read identity",
        kind: Kind::Action,
        hint: "Cached product ID; this does not scan/reset hardware.",
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channel_one_commands_and_signed_sample() {
        let mut f=Flow::default();
        f.selected=1; f.mode_draft[1]=1;
        let mode=&f.plan("exp.flow_mode_set").unwrap()[0];
        assert_eq!(&mode.payload[..4], &[4,2,3,1]);
        let op=&f.plan("exp.flow_sample").unwrap()[0];
        assert_eq!(op.payload,[4,2,3,0,0,0,0,0]);
        let cmd=&f.plan("exp.flow_get").unwrap()[0];
        let mut p=cmd.payload.clone();
        p[3..7].copy_from_slice(&(-12.375f32).to_le_bytes());
        p[7..11].copy_from_slice(&24.5f32.to_le_bytes());
        p[11]=0x21; p[13]=9; p[21]=1;
        assert!(f.read_record(cmd,&p,1.0));
        assert_eq!(f.channels[1].current(1.1).unwrap().flow,-12.375);
        assert_eq!(f.channels[1].flags,Some((0x21,9)));
        p[1]=1;
        assert!(!f.read_record(cmd,&p,1.0));
        f.failed(cmd,"timeout");
        assert!(f.channels[1].sample.is_none());
    }
    #[test]
    fn csp_health_invalidates_readings_and_preserves_fractional_flow() {
        let mut f = Flow::default();
        let j=Json::parse(r#"{"flow_channels":[{"valid":true,"sensor":0,"status":2,"desired":1,"applied":1,"age_ms":10,"sequence":55,"error":0,"flow_ul_min":-12.34,"temp_c":25.125},{"valid":false,"sensor":1,"status":5,"desired":0,"applied":0,"age_ms":4294967295,"flow_ul_min":null,"temp_c":null}]}"#).unwrap();
        f.snapshot(&j, true, 100, 1.0);
        assert_eq!(f.channels[0].current(1.0).unwrap().flow, -12.34);
        assert_eq!(f.channels[1].health, "Disabled");
        assert!(f.channels[1].current(1.0).is_none());
        f.snapshot(&j, false, 4000, 2.0);
        assert!(f.channels[0].current(2.0).is_none());
        assert_eq!(f.channels[0].health, "Flow data unavailable");
    }
}
