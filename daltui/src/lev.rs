//! LEV operator draft and native BEE-DAL payloads.
use crate::{
    proto::{self, Cmd},
    sim::Val,
};

pub struct Lev {
    mode: usize,
    geometry: usize,
    use_cal: usize,
    xyz: [i16; 3],
    preset: u16,
    points_per_segment: u16,
    interval_ms: u16,
    experiment_points: [[i16; 3]; 2],
    id: u32,
    channel: usize,
    pub offsets: [Option<u8>; 128],
    pub offset_status: String,
    pub reading_offsets: bool,
    pub simulated_offsets: Option<[u8; 128]>,
    phase: u8,
    duration: u32,
    reference: usize,
    status: Option<([u8; 16], f64)>,
}

impl Default for Lev {
    fn default() -> Self {
        Self {
            mode: 0,
            geometry: 0,
            use_cal: 0,
            xyz: [0, 300, 0],
            preset: 0,
            points_per_segment: 401,
            interval_ms: 40,
            experiment_points: [[0; 3]; 2],
            id: 1,
            channel: 0,
            offsets: [None; 128],
            offset_status: "Not read".into(),
            reading_offsets: false,
            simulated_offsets: None,
            phase: 0,
            duration: 1000,
            reference: 0,
            status: None,
        }
    }
}

fn word(p: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(p[i..i + 4].try_into().unwrap())
}

pub fn experiment_axis(id: &str) -> Option<(usize, usize)> {
    let (side, axis) = id.strip_prefix("obc.lev_")?.split_once('_')?;
    let side = match side {
        "trap" => 0,
        "move" => 1,
        _ => return None,
    };
    let axis = match axis {
        "x" => 0,
        "y" => 1,
        "z" => 2,
        _ => return None,
    };
    Some((side, axis))
}

pub fn millimetres(value: i32) -> String {
    format!("{:.1}", f64::from(value) / 10.0)
}

pub fn parse_mm(text: &str) -> Option<i64> {
    let negative = text.starts_with('-');
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if fraction.len() > 1 || (whole.is_empty() && fraction.is_empty()) {
        return None;
    }
    let units = if whole.is_empty() {
        0
    } else {
        whole.parse::<u32>().ok()?
    };
    let tenth = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u8>().ok()?
    };
    let value = i64::from(units) * 10 + i64::from(tenth);
    Some(if negative { -value } else { value })
}

impl Lev {
    pub fn experiment_timing(&self) -> (u8,u16,u16) { (self.use_cal as u8,self.points_per_segment,self.interval_ms) }
    pub fn static_position_mm(&self) -> [String; 3] {
        self.experiment_points[0].map(|v| millimetres(i32::from(v)))
    }

    pub fn value(&self, id: &str) -> Option<Val> {
        if let Some((side, axis)) = experiment_axis(id) {
            return Some(Val::Num(self.experiment_points[side][axis].into()));
        }
        Some(match id.strip_prefix("obc.lev_")? {
            "points" => Val::Num(self.points_per_segment.into()),
            "interval" => Val::Num(self.interval_ms.into()),
            "mode" => Val::Idx(self.mode),
            "geometry" => Val::Idx(self.geometry),
            "use_cal" => Val::Idx(self.use_cal),
            "x" => Val::Num(self.xyz[0].into()),
            "y" => Val::Num(self.xyz[1].into()),
            "z" => Val::Num(self.xyz[2].into()),
            "preset" => Val::Num(self.preset.into()),
            "id" => Val::Unsigned(self.id),
            "channel" => Val::Num(self.channel as i32),
            "phase" => Val::Num(self.phase.into()),
            "duration" => Val::Unsigned(self.duration),
            "ref" => Val::Idx(self.reference),
            _ => return None,
        })
    }
    pub fn edit(&mut self, id: &str, v: i64) -> bool {
        if let Some((side, axis)) = experiment_axis(id) {
            self.experiment_points[side][axis] = v as i16;
            return true;
        }
        match id.strip_prefix("obc.lev_") {
            Some("points") => self.points_per_segment = v.clamp(2, 500) as u16,
            Some("interval") => self.interval_ms = v.clamp(10, 5000) as u16,
            Some("mode") => self.mode = v as usize,
            Some("geometry") => self.geometry = v as usize,
            Some("use_cal") => self.use_cal = v as usize,
            Some("x") => self.xyz[0] = v as i16,
            Some("y") => self.xyz[1] = v as i16,
            Some("z") => self.xyz[2] = v as i16,
            Some("preset") => self.preset = v as u16,
            Some("id") => self.id = v as u32,
            Some("channel") => self.channel = v as usize,
            Some("phase") => self.phase = v as u8,
            Some("duration") => self.duration = v as u32,
            Some("ref") => self.reference = v as usize,
            _ => return false,
        }
        true
    }
    pub fn command(&self, action: &str) -> Result<Cmd, String> {
        let mut p = Vec::new();
        let (addr, text) = match action {
            "trap_start" => {
                let [x, y, z] = self.experiment_points[0];
                let flags = self.use_cal as u8;
                p.extend([9, flags]);
                for v in [x, y, z] { p.extend(v.to_le_bytes()); }
                (0x22, format!("lev_ctl trap_at {flags} {x} {y} {z}"))
            }
            "move_setup" | "move_start" => {
                let mut config = vec![2, 10];
                for v in self.experiment_points[1] { config.extend(v.to_le_bytes()); }
                config.extend(self.points_per_segment.to_le_bytes());
                config.extend(self.interval_ms.to_le_bytes());
                let id = !crate::data_transfer::crc_update(!0, &config);
                if action == "move_setup" {
                    p = config;
                    p.resize(32, 0);
                    (0x21, format!("lev_cfg set {}", proto::to_hex(&p)))
                } else {
                    p.extend([11, 0, 0, 0]);
                    p.extend(id.to_le_bytes());
                    (0x22, format!("lev_ctl move_configured {id}"))
                }
            }
            "stat" => (0x23, "lev_stat".into()),
            "cfg_get" => (0x21, "lev_cfg get".into()),
            "cal_get" => (0x20, "lev_calib get".into()),
            "cal_set" => {
                p.extend([1, 0]);
                for v in self.offsets {
                    p.push(v.ok_or("Read calibration or enter all 128 offsets before writing")?);
                }
                (0x20, format!("lev_calib set {}", proto::to_hex(&p)))
            }
            "cfg_set" => {
                if self.id == 0 {
                    return Err("Config ID must be nonzero".into());
                }
                p.resize(32, 0);
                p[..4].copy_from_slice(&[
                    1,
                    self.mode as u8 + 1,
                    self.use_cal as u8,
                    self.geometry as u8,
                ]);
                if self.mode < 2 {
                    for (chunk, v) in p[4..10].chunks_exact_mut(2).zip(self.xyz) {
                        chunk.copy_from_slice(&v.to_le_bytes());
                    }
                } else {
                    if self.preset == 0 {
                        return Err("Select a trajectory preset ID".into());
                    }
                    p[10..12].copy_from_slice(&self.preset.to_le_bytes());
                }
                p[16..20].copy_from_slice(&self.id.to_le_bytes());
                (0x21, format!("lev_cfg set {}", proto::to_hex(&p)))
            }
            _ => {
                let ops = [
                    "apply_static",
                    "hold_start",
                    "play",
                    "step_next",
                    "step_back",
                    "stop_off",
                    "drive_one",
                    "ref_set",
                ];
                let op = ops
                    .iter()
                    .position(|&s| s == action)
                    .ok_or("Unknown LEV control")?
                    + 1;
                let (ch, val, arg, suffix) = match op {
                    1..=5 if self.id != 0 => (0, 0, self.id, format!(" {}", self.id)),
                    6 => (0, 0, 0, String::new()),
                    7 if self.duration != 0 => (
                        self.channel as u8,
                        self.phase,
                        self.duration,
                        format!(" {} {} {}", self.channel, self.phase, self.duration),
                    ),
                    8 => (0, self.reference as u8, 0, format!(" {}", self.reference)),
                    _ => return Err("A nonzero config ID or drive duration is required".into()),
                };
                p.extend([op as u8, ch, val, 0]);
                p.extend(arg.to_le_bytes());
                (0x22, format!("lev_ctl {action}{suffix}"))
            }
        };
        Ok(proto::cmd(text, 1, addr, p, 5))
    }
    pub fn reply(&mut self, c: &Cmd, p: &[u8], now: f64) -> Result<String, String> {
        if matches!(c.addr, 0x20 | 0x21) && c.payload.len() > 1 && p != c.payload {
            return Err("LEV readback differs from the submitted values".into());
        }
        match c.addr {
            0x20 if c.payload.is_empty() && p == [0; 130] => {
                self.offset_status = "NULL".into();
                Ok("OBC offsets: NULL".into())
            }
            0x20 if p.len() == 130 && p[..2] == [1, 0] && p[2..].iter().all(|&v| v < 32) => {
                self.offset_status = "128 offsets confirmed".into();
                if c.payload.len() <= 1 {
                    for (slot, v) in self.offsets.iter_mut().zip(&p[2..]) {
                        *slot = Some(*v);
                    }
                }
                Ok("128 calibration offsets confirmed".into())
            }
            0x21 if p.len() == 32 && p[..2] == [2, 10] => Ok("Move parameters confirmed".into()),
            0x21 if p.len() == 32
                && p[0] == 1
                && (1..=4).contains(&p[1])
                && p[2] <= 1
                && p[3] <= 1
                && word(p, 16) != 0 =>
            {
                if c.payload.is_empty() {
                    self.mode = usize::from(p[1] - 1);
                    self.use_cal = p[2].into();
                    self.geometry = p[3].into();
                    for (v, bytes) in self.xyz.iter_mut().zip(p[4..10].chunks_exact(2)) {
                        *v = i16::from_le_bytes([bytes[0], bytes[1]]);
                    }
                    self.preset = u16::from_le_bytes([p[10], p[11]]);
                    self.id = word(p, 16);
                }
                Ok(format!("Configuration {} confirmed", word(p, 16)))
            }
            0x22 if p.len() == 4 => Ok(format!(
                "Control accepted at OBC uptime {} s. Read status for result.",
                word(p, 0)
            )),
            0x23 if p.len() == 16 && p[0] < 8 => {
                self.status = Some((p.try_into().unwrap(), now));
                Ok(self.lines(now)[0].clone())
            }
            _ => Err(format!(
                "Invalid LEV reply for 01/{:02X} ({} bytes)",
                c.addr,
                p.len()
            )),
        }
    }
    pub fn lines(&self, now: f64) -> Vec<String> {
        let mut lines = if let Some((p, t)) = self.status {
            let state = [
                "IDLE", "READY", "APPLYING", "ACTIVE", "HOLDING", "PLAYING", "STOPPING", "FAULT",
            ][p[0] as usize];
            let frame = u16::from_le_bytes([p[4], p[5]]);
            let age = u16::from_le_bytes([p[6], p[7]]);
            vec![
                format!("{state}   Last status {:.0} s ago", now - t),
                format!(
                    "Online {}   Valid {}   Calibrated {}   M1 {}",
                    p[1] & 1,
                    p[1] >> 1 & 1,
                    p[1] >> 2 & 1,
                    p[1] >> 3 & 1
                ),
                format!(
                    "Channels {}   Frame {}   Error {}",
                    if p[1] & 2 == 0 || p[3] == 255 {
                        "--".into()
                    } else {
                        p[3].to_string()
                    },
                    if frame == 65535 {
                        "--".into()
                    } else {
                        frame.to_string()
                    },
                    p[2]
                ),
                format!("Commits {}   Config ID {}", word(&p, 8), word(&p, 12)),
                format!(
                    "FPGA read age at sample: {}",
                    if age == 65535 {
                        "unknown / >=65535 ms".into()
                    } else {
                        format!("{age} ms")
                    }
                ),
            ]
        } else {
            vec!["Select Read status to query FSW".into()]
        };
        lines.push(format!("OBC offsets: {}", self.offset_status));
        lines.push(format!(
            "Local offsets: {}/128",
            self.offsets.iter().flatten().count()
        ));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn experiment_buttons_use_independent_centered_mm_coordinates() {
        let mut lev = Lev::default();
        lev.edit("obc.lev_points", 500);
        lev.edit("obc.lev_interval", 5000);
        lev.edit("obc.lev_use_cal", 1);
        lev.edit("obc.lev_trap_x", parse_mm("-1.2").unwrap());
        lev.edit("obc.lev_move_z", parse_mm("19").unwrap());
        assert!(parse_mm("1.25").is_none());
        let trap = lev.command("trap_start").unwrap();
        assert_eq!(trap.payload, [9, 1, 244, 255, 0, 0, 0, 0]);
        assert_eq!(trap.text, "lev_ctl trap_at 1 -12 0 0");
        let dest = lev.command("move_start").unwrap();
        let cfg = lev.command("move_setup").unwrap();
        assert_eq!(&cfg.payload[..12], &[2, 10, 0, 0, 0, 0, 190, 0, 244, 1, 136, 19]);
        let id = !crate::data_transfer::crc_update(!0, &cfg.payload[..12]);
        assert_eq!(dest.payload, [[11, 0, 0, 0], id.to_le_bytes()].concat());
        assert!(cfg.native_tc_valid() && dest.native_tc_valid());
    }

    #[test]
    fn lev_wire_contract() {
        let mut l = Lev::default();
        l.id = 42;
        let cfg = l.command("cfg_set").unwrap();
        assert_eq!(
            proto::to_hex(&cfg.payload),
            "0101000000002c0100000000000000002a000000000000000000000000000000"
        );
        for (i, name) in [
            "apply_static",
            "hold_start",
            "play",
            "step_next",
            "step_back",
            "stop_off",
            "drive_one",
            "ref_set",
        ]
        .iter()
        .enumerate()
        {
            let c = l.command(name).unwrap();
            assert_eq!(
                (c.addr, c.payload.len(), c.payload[0]),
                (0x22, 8, i as u8 + 1)
            );
            assert!(c.implemented_in_v12());
        }
        assert!(l.command("cal_set").is_err());
        let get = l.command("cal_get").unwrap();
        let mut p = vec![1, 0];
        p.extend((0..128).map(|i| i % 32));
        l.reply(&get, &p, 0.).unwrap();
        assert_eq!(l.command("cal_set").unwrap().payload, p);
        let stat = l.command("stat").unwrap();
        assert!(l.reply(&stat, &[0; 15], 0.).is_err());
        l.reply(
            &stat,
            &proto::from_hex("00030000ffffde010000000000000000").unwrap(),
            1.,
        )
        .unwrap();
        assert!(l.lines(2.)[0].contains("IDLE"));
        assert!(l.lines(2.)[4].contains("478 ms"));
    }
}
