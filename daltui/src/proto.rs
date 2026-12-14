//! BEE-DAL wire protocol: RS-422 frames, command builders and payload decoders.
//!
//! Every `Cmd` carries both forms of one request: the flight-console text line
//! and the binary `(type, addr, payload)` triple. The console translates the
//! text into the same triple (`parse_command` in flight_console_service.c), and
//! its `json` reply returns the TM payload as `payload_hex`. Both transports
//! therefore feed the same decoders below.

use std::time::Duration;

pub const START: u8 = 0xA5;
pub const ERR_MARK: u8 = 0xFF;
/// Maximum elapsed time from START to the last CRC byte.
pub const PACKAGE_TIMEOUT_MS: u64 = 2000;


// ── CRC-16/CCSDS ──────────────────────────────────────────────────────────────

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

// ── Framing ───────────────────────────────────────────────────────────────────

/// `A5 TYPE ADDR LEN_LO LEN_HI PAYLOAD CRC_LO CRC_HI`.
pub fn encode_tc(ty: u8, addr: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(payload.len() + 7);
    f.push(START);
    f.push(ty);
    f.push(addr);
    f.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    f.extend_from_slice(payload);
    f.extend_from_slice(&crc16(payload).to_le_bytes());
    f
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tm {
    /// Echoed TYPE, or 0xFF for an error frame.
    pub ack: u8,
    /// Echoed ADDR, or the error code when `ack == 0xFF`.
    pub code: u8,
    pub payload: Vec<u8>,
}

impl Tm {
    pub fn is_err(&self) -> bool {
        self.ack == ERR_MARK
    }
}

#[derive(Debug, PartialEq)]
pub enum Fed {
    More,
    Frame(Tm),
    CrcError,
}

/// Byte-at-a-time TM decoder, same state machine as the flight and Python ones.
#[derive(Default)]
pub struct Decoder {
    state: u8,
    ack: u8,
    code: u8,
    len: usize,
    payload: Vec<u8>,
    crc_rx: u16,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    pub fn reset(&mut self) {
        *self = Decoder::default();
    }

    /// True while a frame is partly received (the idle timeout applies).
    pub fn busy(&self) -> bool {
        self.state != 0
    }

    pub fn feed(&mut self, b: u8) -> Fed {
        match self.state {
            0 => {
                if b == START {
                    self.state = 1;
                }
            }
            1 => {
                self.ack = b;
                self.state = 2;
            }
            2 => {
                self.code = b;
                self.state = 3;
            }
            3 => {
                self.len = b as usize;
                self.state = 4;
            }
            4 => {
                self.len |= (b as usize) << 8;
                self.payload = Vec::with_capacity(self.len);
                self.state = if self.len == 0 { 6 } else { 5 };
            }
            5 => {
                self.payload.push(b);
                if self.payload.len() >= self.len {
                    self.state = 6;
                }
            }
            6 => {
                self.crc_rx = b as u16;
                self.state = 7;
            }
            _ => {
                self.crc_rx |= (b as u16) << 8;
                let ok = self.crc_rx == crc16(&self.payload);
                let tm = Tm {
                    ack: self.ack,
                    code: self.code,
                    payload: std::mem::take(&mut self.payload),
                };
                self.reset();
                return if ok { Fed::Frame(tm) } else { Fed::CrcError };
            }
        }
        Fed::More
    }
}

// ── Commands ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Board {
    Obc = 3,
    Exp = 4,
    Pdu = 5,
}

impl Board {
    pub fn name(self) -> &'static str {
        match self {
            Board::Obc => "OBC",
            Board::Exp => "EXP",
            Board::Pdu => "PDU",
        }
    }
    /// Switchable outputs, bit order of `pwr_en`.
    pub fn outputs(self) -> &'static [&'static str] {
        match self {
            Board::Obc => &[
                "AI_power",
                "FPGA_power",
                "USB1_power",
                "USB2_power",
                "USB3_power",
                "USB4_power",
                "MIPI1_power",
                "MIPI2_power",
            ],
            Board::Exp => &["EXP12V", "SLN_HD", "MOTOR"],
            Board::Pdu => &["VOUT", "TRANS"],
        }
    }
}

#[derive(Debug, Clone)]
pub struct Cmd {
    /// Console form, without the `json ` prefix.
    pub text: String,
    pub ty: u8,
    pub addr: u8,
    pub payload: Vec<u8>,
    pub timeout: Duration,
}

impl Cmd {
    pub fn native_tc_valid(&self) -> bool {
        let n = self.payload.len();
        match (self.ty, self.addr) {
            (0, 0) | (1, 0x12 | 0x15 | 0x18 | 0x1b | 0x23) | (2, 0) | (3, 3) | (4, 0) => n == 0,
            (1, 0) => matches!(self.payload.as_slice(), [] | [1]),
            (1, 1) => matches!(n, 0 | 4),
            (1, 2 | 5) | (4, 1) => matches!(n, 0 | 8),
            (1, 3) => matches!(n, 0 | 2),
            (1, 4) => matches!(self.payload.as_slice(), [0..=3]),
            (1, 6) => matches!(self.payload.as_slice(), [0..=4]),
            (3, 0 | 5) => n == 1,
            (1, 0x10 | 0x13 | 0x16 | 0x19 | 0x21) | (2, 1 | 3 | 5 | 9) => matches!(n, 0 | 32),
            (1, 0x11 | 0x14 | 0x17 | 0x1a | 0x22) | (2, 2) => n == 8,
            (1, 0x20) => matches!(n, 0 | 130),
            (2, 4 | 6) => n <= 1,
            (2, 7 | 8) => n == 32,
            (3, 1) => matches!(self.payload.as_slice(), [0..=2, _, _, _, _, lo, hi]
                if (1..=32768).contains(&u16::from_le_bytes([*lo, *hi]))),
            (3, 2) => n == 4,
            (3, 4) => matches!(self.payload.as_slice(), [0..=2, _, _, _, _]),
            _ => false,
        }
    }

    pub fn native_reply_valid(&self, n: usize) -> bool {
        match (self.ty, self.addr) {
            (0, 0) | (1, 1 | 0x11 | 0x14 | 0x17 | 0x1a | 0x22) |
            (2, 2 | 7) | (3, 3 | 5) => n == 4,
            (1, 0) => n == 96,
            (1, 2 | 5 | 0x15) | (4, 1) => n == 8,
            (1, 3) => n == 2,
            (1, 4 | 6) => n <= 200 && n % 2 == 0,
            (1, 0x10 | 0x13 | 0x16 | 0x19 | 0x21) | (2, 1 | 3 | 5 | 8 | 9) => n == 32,
            (1, 0x12) => n == 6,
            (1, 0x18 | 0x1b | 0x23) => n == 16,
            (1, 0x20) => n == 130,
            (2, 0 | 4 | 6) => n == 1,
            (3, 0 | 4) => n == 12,
            (3, 1) => n == 41,
            (3, 2) => n <= 32768,
            (4, 0) => n == 57,
            _ => false,
        }
    }

    pub fn implemented_in_v12(&self) -> bool {
        matches!((self.ty, self.addr), (0, 0) | (1, 0..=6 | 0x10..=0x1b | 0x20..=0x23) |
            (2, 0..=4) | (3, 0..=5) | (4, 0..=1))
    }
}

pub fn sen_temperature() -> Cmd {
    cmd("sen_stat temperature", 1, 6, vec![1], 5)
}

pub fn fld_flow(channel: usize, addr: u8, action: u8, mode: u8) -> Cmd {
    let (name, arg, len) = if addr == 0x17 {
        ("fld_ctl", ["disable", "enable", "init", "sample"][action as usize], 8)
    } else {
        let arg = match action {
            3 if mode == 1 => "mode ipa", 3 => "mode water",
            4 => "status", 5 => "get", 6 => "id", _ => unreachable!(),
        };
        ("fld_cfg", arg, 32)
    };
    let mut p = vec![0; len];
    p[..4].copy_from_slice(&[4, channel as u8 + 1, action, mode]);
    cmd(format!("{name} flow {channel} {arg}"), 1, addr, p, 15)
}

pub fn sen_flow() -> Cmd {
    cmd("sen_stat flow", 1, 6, vec![4], 5)
}

pub(crate) fn cmd(text: impl Into<String>, ty: u8, addr: u8, payload: Vec<u8>, secs: u64) -> Cmd {
    Cmd {
        text: text.into(),
        ty,
        addr,
        payload,
        timeout: Duration::from_secs(secs),
    }
}

pub fn ping() -> Cmd {
    cmd("ping", 0, 0, vec![], 3)
}
pub fn sys_info() -> Cmd {
    cmd("sys_info", 1, 0, vec![], 3)
}
pub fn self_test(start: bool) -> Cmd {
    let text = if start { "sys_info self_test" } else { "sys_info self_test status" };
    cmd(text, 1, 0, vec![if start { 1 } else { 2 }], 3)
}

fn system_command(text: String, object: u8, action: u8, epoch: u32) -> Cmd {
    let mut payload = vec![object, action, 0, 0];
    payload.extend_from_slice(&epoch.to_le_bytes());
    cmd(format!("sys_rtc_cfg {text}"), 1, 1, payload, 3)
}
pub fn sys_rtc_get() -> Cmd {
    cmd("sys_rtc_cfg rtc get", 1, 1, vec![], 3)
}
pub fn sys_rtc_set(epoch: u32) -> Cmd {
    cmd(format!("sys_rtc_cfg rtc set {epoch}"), 1, 1, epoch.to_le_bytes().to_vec(), 3)
}
pub fn obc_reboot() -> Cmd {
    system_command("obc reboot".into(), 2, 1, 0)
}
pub fn exp_reset() -> Cmd {
    system_command("exp reset".into(), 3, 1, 0)
}
pub fn pdu_reset() -> Cmd {
    system_command("pdu reset".into(), 4, 1, 0)
}
pub fn pdu_vout_get() -> Cmd {
    cmd("pwr_adj_cfg get", 1, 2, vec![], 3)
}
pub fn pdu_vout_set(mv: u16) -> Cmd {
    cmd(
        format!("pwr_adj_cfg set {mv}"),
        1,
        2,
        [mv.to_le_bytes().as_slice(), &[0; 6]].concat(),
        3,
    )
}
pub fn pdu_fault_clear() -> Cmd {
    cmd("pdu_fault_clear", 1, 0x1c, vec![], 3)
}
pub fn pdu_heartbeat_get() -> Cmd {
    cmd("pdu_heartbeat get", 1, 0x1d, vec![], 3)
}
pub fn pdu_heartbeat_set(action: u8, value: u32) -> Cmd {
    let text = match action {
        1 => format!(
            "pdu_heartbeat enable {}",
            if value != 0 { "on" } else { "off" }
        ),
        2 => format!("pdu_heartbeat on {value}"),
        3 => format!("pdu_heartbeat off {value}"),
        _ => unreachable!("invalid PDU heartbeat action"),
    };
    let mut payload = vec![action];
    payload.extend_from_slice(&value.to_le_bytes());
    cmd(text, 1, 0x1d, payload, 3)
}
/// ICD v1.2 payload telemetry: empty TC 04/00, fixed 57-byte TM payload.
pub fn tm_get() -> Cmd {
    cmd("tm_get", 4, 0, vec![], 3)
}
pub fn tm_cfg_get() -> Cmd {
    cmd("tm_cfg get", 4, 1, vec![], 3)
}

pub fn tm_cfg_set(intervals: [u32; 2]) -> Cmd {
    let [obc, exp] = intervals;
    let mut payload = obc.to_le_bytes().to_vec();
    payload.extend_from_slice(&exp.to_le_bytes());
    cmd(format!("tm_cfg set {obc} {exp}"), 4, 1, payload, 3)
}

pub fn tm_obc_get() -> Cmd {
    cmd("tm_obc_get", 4, 2, vec![], 3)
}
pub fn thm_cfg_get() -> Cmd {
    cmd("thm_cfg get", 1, 0x13, vec![], 20)
}
pub fn thm_cfg_set(i: u8, p: &crate::sim::HeaterProfile) -> Cmd {
    let mut b = vec![0u8; 32];
    let index = i + 1;
    b[..4].copy_from_slice(&[0xa1, index, p.max_duty as u8, p.manual_slew as u8]);
    b[4..8].copy_from_slice(&(p.max_on as u32).to_le_bytes());
    cmd(
        format!(
            "thm_cfg heater {index} set max_duty {} slew {} max_on_ms {}",
            p.max_duty, p.manual_slew, p.max_on
        ),
        1,
        0x13,
        b,
        20,
    )
}
pub fn thm_ctl(i: u8, duty: u8, duration: u32) -> Cmd {
    let mut b = vec![0u8; 8];
    let index = i + 1;
    b[0] = 1;
    b[1] = index;
    if duty != 0 {
        b[2] = 1;
        b[3] = duty;
        b[4..8].copy_from_slice(&duration.to_le_bytes());
    }
    let text = if duty == 0 {
        format!("thm_ctl heater {index} off")
    } else {
        format!("thm_ctl heater {index} set {duty} {duration}")
    };
    cmd(text, 1, 0x14, b, 20)
}
/// IR manual control on 01/14 supports OFF and duty values 1..100.
pub fn ir_manual(channel: usize, duty: Option<i32>) -> Result<Cmd, String> {
    let mut payload = vec![0; 8];
    let index = channel + 1;
    payload[0] = 2;
    payload[1] = index as u8;
    let text = match duty {
        None => format!("thm_ctl ir {index} off"),
        Some(value @ 1..=100) => {
            payload[2] = 1;
            payload[3] = value as u8;
            format!("thm_ctl ir {index} set {value}")
        }
        Some(_) => return Err("Manual IR duty must be 1..100%".into()),
    };
    Ok(cmd(text, 1, 0x14, payload, 20))
}

pub fn ir_on(channel: usize) -> Cmd {
    let index = channel + 1;
    cmd(format!("thm_ctl ir {index} on"), 1, 0x14,
        vec![2, index as u8, 3, 0, 0, 0, 0, 0], 20)
}

pub fn ir_setting(channel: usize, field: &str, draft: &crate::sim::IrSetup) -> Result<Cmd, String> {
    let (key, name, value, range) = match field {
        "set_max" => (1, "max_duty", draft.max_duty, 0..=100),
        "set_duty" => (4, "duty", draft.duty, 0..=100),
        "set_pwm" => (5, "pwm_hz", draft.pwm_hz, 100..=100000),
        "set_time" => (6, "on_ms", draft.on_ms, 0..=5000),
        _ => return Err("Unknown IR setting".into()),
    };
    if channel > 1 || !range.contains(&value) { return Err("Invalid IR configuration".into()); }
    let mut payload = vec![0; 32];
    payload[0] = 2;
    let index = channel + 1;
    payload[1] = index as u8;
    payload[2] = key;
    payload[3..7].copy_from_slice(&value.to_le_bytes());
    Ok(cmd(format!("thm_cfg ir {index} set {name} {value}"), 1, 0x13, payload, 20))
}

pub fn ir_config_all(channel: usize, draft: &crate::sim::IrSetup) -> Result<Cmd, String> {
    if channel > 1 || !(0..=100).contains(&draft.max_duty) || !(0..=draft.max_duty).contains(&draft.duty)
        || !(100..=100000).contains(&draft.pwm_hz) || !(0..=5000).contains(&draft.on_ms) {
        return Err("Invalid IR settings: check max duty, duty, PWM and on time".into());
    }
    let index = channel + 1;
    let mut payload = vec![0;32];
    payload[..4].copy_from_slice(&[0xa2,index as u8,draft.max_duty as u8,draft.duty as u8]);
    payload[4..8].copy_from_slice(&draft.pwm_hz.to_le_bytes());
    payload[8..10].copy_from_slice(&(draft.on_ms as u16).to_le_bytes());
    Ok(cmd(format!("thm_cfg ir {index} set max_duty {} duty {} pwm_hz {} on_ms {}",
        draft.max_duty,draft.duty,draft.pwm_hz,draft.on_ms),1,0x13,payload,20))
}

pub fn thermal_profile_sample(i: usize) -> Cmd {
    let mut payload=vec![0;32];
    payload[..3].copy_from_slice(&[3,i as u8+1,1]);
    cmd(format!("thm_cfg profile {} sample",i+1),1,0x13,payload,5)
}

pub fn thermal_profile_get(i: usize) -> Cmd {
    let mut b=vec![0;32];
    b[..2].copy_from_slice(&[3,i as u8+1]);
    cmd(format!("thm_cfg profile {} get",i+1),1,0x13,b,20)
}

pub fn thermal_profile_set(i: usize,p: &crate::sim::IrPiDraft) -> Result<Cmd,String> {
    let mut b=thermal_profile_get(i).payload;
    if p.target>=p.cutoff || (p.kp==0 && p.ki==0) {
        return Err("Set cutoff above target and at least one positive PI gain".into());
    }
    b[0]=0xa3;
    b[3..8].copy_from_slice(&[i as u8,p.x as u8,p.y as u8,1,1]);
    let target=p.target*100;
    let cutoff=p.cutoff*100;
    let timeout=p.timeout*1000;
    for (offset,value) in [(8,target),(10,cutoff),(12,32767),(16,timeout)] {
        b[offset..offset+2].copy_from_slice(&(value as u16).to_le_bytes());
    }
    b[18]=p.max_duty as u8;
    b[19]=p.slew as u8;
    let kp=p.kp as f32/1000.;
    let ki=p.ki as f32/1000.;
    b[20..24].copy_from_slice(&kp.to_le_bytes());
    b[24..28].copy_from_slice(&ki.to_le_bytes());
    Ok(cmd(format!("thm_cfg profile {} set {} {} {target} {cutoff} {timeout} {} {} {kp:.3} {ki:.3}",
        i+1,p.x,p.y,p.max_duty,p.slew),1,0x13,b,20))
}

pub fn thermal_profile_control(i:usize,start:bool) -> Cmd {
    let verb=if start {"start"} else {"stop"};
    cmd(format!("thm_ctl profile {} {verb}",i+1),1,0x14,vec![3,i as u8+1,start as u8,0,0,0,0,0],20)
}

pub fn exp_csp_snapshot(table: u8) -> Cmd {
    cmd(format!("exp_csp_snapshot {table}"), 2, 0x0f, vec![table], 3)
}

pub fn thp_cfg_set(i: u8, p: &crate::sim::HeaterProfile) -> Cmd {
    let mut b = vec![0u8; 32];
    b[0] = 1;
    b[2] = i;
    b[3] = p.main_ntc as u8;
    b[4] = p.sec_ntc as u8;
    b[5..7].copy_from_slice(&(p.target as i16).to_le_bytes());
    b[7..9].copy_from_slice(&(p.delta as i16).to_le_bytes());
    b[9..11].copy_from_slice(&(p.cutoff as i16).to_le_bytes());
    b[11..13].copy_from_slice(&(p.timeout as u16).to_le_bytes());
    b[13] = u8::from(p.resume_boot);
    b[14] = p.slew_up as u8;
    b[15] = p.slew_down as u8;
    for (o, v) in [(16, p.kp), (20, p.ki), (24, p.kd)] {
        b[o..o + 4].copy_from_slice(&((v as f32) / 1000.0).to_le_bytes());
    }
    cmd(
        format!(
            "thp_cfg heater set {i} {} {} {} {} {} {} {} {} {} {:.3} {:.3} {:.3}",
            p.main_ntc,
            p.sec_ntc,
            p.target,
            p.delta,
            p.cutoff,
            p.timeout,
            u8::from(p.resume_boot),
            p.slew_up,
            p.slew_down,
            p.kp as f32 / 1000.0,
            p.ki as f32 / 1000.0,
            p.kd as f32 / 1000.0
        ),
        2,
        0x03,
        b,
        20,
    )
}
pub fn thp_en(i: u8, action: u8) -> Cmd {
    let name = ["status", "start", "stop", "resume"][action as usize];
    cmd(
        format!("thp_en heater {i} {name}"),
        2,
        0x04,
        vec![i | (action << 3)],
        20,
    )
}



pub fn thm_stat() -> Cmd {
    cmd("thm_stat", 1, 0x15, vec![], 20)
}
pub fn fld_stat() -> Cmd {
    cmd("fld_stat", 1, 0x18, vec![], 20)
}
pub fn rba_stat() -> Cmd {
    cmd("rba_stat", 1, 0x1B, vec![], 20)
}
pub fn exp_stat() -> Cmd {
    cmd("exp_stat", 2, 0x00, vec![], 20)
}
pub fn pwr_stat() -> Cmd {
    cmd("pwr_stat all", 1, 4, vec![0], 20)
}

/// Switch one output. `force` is only valid for EXP off.
pub fn pwr_en(board: Board, output: usize, on: bool, force: bool) -> Cmd {
    pwr_en_mask(board, 1 << output, on, force)
}

pub fn pwr_en_mask(board: Board, select: u16, on: bool, force: bool) -> Cmd {
    let shift = match board { Board::Obc => 0, Board::Exp => 8, Board::Pdu => 11 };
    power_command(select << shift, on, force)
}

pub fn system_power_on() -> Cmd {
    power_command(0x1fff, true, false)
}

fn power_command(mask: u16, on: bool, force: bool) -> Cmd {
    let word = mask | ((on as u16) << 13) | ((force as u16) << 14);
    let action = if on { "on" } else { "off" };
    let suffix = if force { " force" } else { "" };
    cmd(format!("pwr_en {action} 0x{mask:x}{suffix}"), 1, 3, word.to_le_bytes().to_vec(),
        15 * (1 + u64::from(mask.count_ones())))
}

pub fn uvc_capture(camera: u8, id: u32) -> Cmd {
    let mut p = vec![1, camera, 0, 1];
    p.extend_from_slice(&id.to_le_bytes());
    cmd(format!("uvc_ctl {camera} capture {id}"), 1, 0x11, p, 5)
}

pub fn uvc_auto_interval(camera: u8, seconds: u32) -> Cmd {
    let mut payload = vec![0; 32];
    payload[..4].copy_from_slice(&[1, camera, 0, 2]);
    payload[4..8].copy_from_slice(&seconds.to_le_bytes());
    cmd(format!("uvc_cfg usb {camera} set auto_interval {seconds}"), 1, 0x10, payload, 5)
}

pub fn uvc_auto_control(camera: u8, enable: bool, id: u32) -> Cmd {
    let action = if enable { "auto_enable" } else { "auto_disable" };
    let mut payload = vec![1, camera, 0, if enable { 4 } else { 5 }];
    payload.extend_from_slice(&id.to_le_bytes());
    cmd(format!("uvc_ctl usb {camera} {action} {id}"), 1, 0x11, payload, 5)
}

pub fn uvc_video(camera: u8, seconds: Option<u8>, id: u32) -> Cmd {
    let (op, action) = match seconds {
        Some(sec) => (2, format!("record {sec}")),
        None => (3, "stop".to_string()),
    };
    let mut payload = vec![1, camera, seconds.unwrap_or(0), op];
    payload.extend_from_slice(&id.to_le_bytes());
    cmd(format!("uvc_ctl usb {camera} {action} {id}"), 1, 0x11, payload, 5)
}

pub fn uvc_led_pwm(camera: u8, duty: u8) -> Cmd {
    let mut p = vec![0; 32];
    p[0] = 1;
    p[1] = camera;
    p[3] = 1;
    p[5] = 0x10; // field mask bit 12
    p[31] = duty;
    cmd(
        format!("uvc_cfg {camera} set led_pwm {duty}"),
        1,
        0x10,
        p,
        5,
    )
}

pub fn uvc_fps(camera: u8, fps: u16) -> Cmd {
    let mut p = vec![0; 32];
    p[..6].copy_from_slice(&[1, camera, 0, 1, 1 << 3, 0]);
    p[12..14].copy_from_slice(&fps.to_le_bytes());
    p[14..16].copy_from_slice(&1u16.to_le_bytes());
    cmd(format!("uvc_cfg usb {camera} set fps {fps}"), 1, 0x10, p, 45)
}

pub fn uvc_resolution(camera: u8, size: &str) -> Result<Cmd, String> {
    let dimensions = size.split_once('x').and_then(|(w, h)| {
        Some((w.parse::<u16>().ok()?, h.parse::<u16>().ok()?))
    });
    let (width, height) = dimensions.ok_or_else(|| format!("Invalid USB resolution {size}"))?;
    let mut p = vec![0; 32];
    p[..8].copy_from_slice(&[1, camera, 0, 1, 7, 0, 1, 0]); // Format, width and height
    p[8..10].copy_from_slice(&width.to_le_bytes());
    p[10..12].copy_from_slice(&height.to_le_bytes());
    Ok(cmd(
        format!("uvc_cfg usb {camera} set format MJPG resolution {size}"),
        1,
        0x10,
        p,
        45,
    ))
}

pub fn uvc_manual_params(camera: u8, exposure: u32, focus: u16) -> Cmd {
    let mut p = vec![0; 32];
    p[..6].copy_from_slice(&[1, camera, 0, 1, 0xb0, 1]); // Exposure mode/time and autofocus/position
    p[16] = 1; // Manual exposure. Autofocus at byte 23 stays off.
    p[17..21].copy_from_slice(&exposure.to_le_bytes());
    p[24..26].copy_from_slice(&focus.to_le_bytes());
    cmd(format!("uvc_cfg usb {camera} set exposure manual exposure_time {exposure} autofocus off focus {focus}"), 1, 0x10, p, 45)
}

pub fn uvc_cfg_get() -> Cmd {
    cmd("uvc_cfg get", 1, 0x10, vec![], 5)
}

pub fn mipi_capture(board: u8, sensor: u8, id: u32) -> Cmd {
    let mut payload = vec![2, board, sensor, 1];
    payload.extend(id.to_le_bytes());
    cmd(format!("uvc_ctl mipi {board} {sensor} capture {id}"), 1, 0x11, payload, 5)
}

pub fn ir_camera_control(camera: usize, action: u8, id: u32) -> Cmd {
    let verb = ["", "capture", "init", "buffer_on", "buffer_off"][action as usize];
    let mut payload = vec![3, camera as u8, 0, action];
    payload.extend(id.to_le_bytes());
    cmd(format!("uvc_ctl ir {camera} {verb} {id}"), 1, 0x11, payload, 5)
}

pub fn ir_camera_config(camera: usize, c: &crate::sim::IrCamera) -> Cmd {
    let hz = [2, 4, 8, 16][c.hz];
    let model = ["mlx90640", "mlx90642"][c.model];
    let format = ["int16", "float32"][c.format];
    let mut p = vec![0; 32];
    p[..8].copy_from_slice(&[3, camera as u8, 0, 1, 1+c.model as u8, c.address as u8, 1+c.format as u8, hz]);
    p[8..10].copy_from_slice(&(c.emissivity as u16).to_le_bytes());
    cmd(format!("uvc_cfg ir {camera} set {model} {} {format} {hz} {}",c.address,c.emissivity),1,0x10,p,5)
}

pub fn uvc_stat() -> Cmd {
    cmd("uvc_stat", 1, 0x12, vec![], 5)
}

/// `fld_ctl pump <u11|u15> ...` (01/17). `dev` 1 = U11, 2 = U15.
/// `op`: 0 off, 1 on, 2 frequency (Hz), 3 voltage (Vpp; `ch` selects the U15 channel).
pub fn fld_pump(dev: u8, op: u8, ch: u8, value: u32) -> Cmd {
    let mut p = vec![dev + 1, ch + 1, op, 0];
    p.extend_from_slice(&value.to_le_bytes());
    let unit = if dev == 1 { "u11" } else { "u15" };
    let tail = match (op, dev) {
        (0, _) => "off".to_string(),
        (1, _) => "on".to_string(),
        (2, _) => format!("frequency {value}"),
        (_, 1) => format!("voltage {value}"),
        _ => format!("voltage {ch} {value}"),
    };
    cmd(format!("fld_ctl pump {unit} {tail}"), 1, 0x17, p, 20)
}

/// `fld_cfg pump detect <u11|u15>` (01/16, asynchronous: replies with a request id).
pub fn fld_pump_detect(unit: u8) -> Cmd {
    let mut p = vec![0u8; 32];
    p[..3].copy_from_slice(&[2 + unit, 1, 2]);
    cmd(
        format!(
            "fld_cfg pump detect {}",
            if unit == 0 { "u11" } else { "u15" }
        ),
        1,
        0x16,
        p,
        20,
    )
}

/// `fld_cfg pump result <id>`.
pub fn fld_pump_result(id: u32) -> Cmd {
    let mut p = vec![0u8; 32];
    p[..3].copy_from_slice(&[8, 1, 1]);
    p[3..7].copy_from_slice(&id.to_le_bytes());
    cmd(format!("fld_cfg pump result {id}"), 1, 0x16, p, 20)
}

/// `fld_cfg pump_type <lowdriver|highdriver>`.
pub fn fld_pump_type(high: bool) -> Cmd {
    let mut p = vec![0u8; 32];
    p[..4].copy_from_slice(&[2, 1, 1, high as u8]);
    cmd(
        format!(
            "fld_cfg pump_type {}",
            if high { "highdriver" } else { "lowdriver" }
        ),
        1,
        0x16,
        p,
        20,
    )
}

/// `rba_ctl` (01/1A), fixed 8-byte request: object, channel, action, speed, value.
fn rba(action: u8, motor: u8, speed: u8, value: u32, text: String) -> Cmd {
    let (object, channel) = if motor == 2 { (0xA1, 1) } else { (1, motor + 1) };
    let mut p = vec![object, channel, action, speed];
    p.extend_from_slice(&value.to_le_bytes());
    cmd(text, 1, 0x1a, p, 20)
}
pub fn burn_time(wire: usize, ms: i32) -> Result<Cmd, String> {
    if wire > 1 || !(50..=30000).contains(&ms) { return Err("Burn time must be 50–30000 ms".into()); }
    let mut p = vec![0; 32];
    p[..3].copy_from_slice(&[2, wire as u8 + 1, 1]);
    p[3..5].copy_from_slice(&(ms as u16).to_le_bytes());
    Ok(cmd(format!("rba_cfg set {wire} burn_time_ms {ms}"), 1, 0x19, p, 20))
}

pub fn burn_control(wire: usize, action: u8) -> Cmd {
    let (object, channel, text) = match action {
        1 => (2, wire as u8 + 1, format!("rba_ctl burn_arm {wire}")),
        2 => (2, wire as u8 + 1, format!("rba_ctl burn_fire {wire}")),
        6 => (0xA2, 1, "rba_ctl burn_abort".into()),
        _ => unreachable!(),
    };
    cmd(text, 1, 0x1A, vec![object, channel, action, 0, 0, 0, 0, 0], 20)
}

pub fn rba_cfg_get() -> Cmd {
    cmd("rba_cfg get", 1, 0x19, vec![], 20)
}

pub fn rba_cfg_set(motor: usize, field: u8, value: u16) -> Cmd {
    let key = match field {
        1 => "max_speed_sps",
        2 => "drive_pct",
        3 => "pwm_freq_hz",
        4 => "mode",
        _ => unreachable!(),
    };
    let mut p = vec![0; 32];
    p[0] = 1;
    p[1] = motor as u8 + 1;
    p[2] = field;
    p[3..5].copy_from_slice(&value.to_le_bytes());
    cmd(format!("rba_cfg set {motor} {key} {value}"), 1, 0x19, p, 20)
}
pub fn rba_motion(motor: usize, steps: Option<i32>, clockwise: bool, speed: i32, with_limits: bool) -> Result<Cmd, String> {
    if !(1..=200).contains(&speed) {
        return Err("rba_ctl speed must be 1–200 steps/s".into());
    }
    let (action, value, tail) = if let Some(steps) = steps {
        if with_limits { (10, steps, format!("move_limits {motor} {steps}")) }
        else { (2, steps, format!("move {motor} {steps}")) }
    } else if clockwise {
        (4, 1, format!("jog {motor} cw"))
    } else {
        (4, -1, format!("jog {motor} ccw"))
    };
    Ok(rba(action, motor as u8, speed as u8, value as u32, format!("rba_ctl {tail} {speed}")))
}
pub fn rba_clear_faults() -> Cmd {
    rba(8, 2, 0, 0, "rba_ctl clear_faults".into())
}
pub fn rba_init() -> Cmd {
    rba(1, 2, 0, 0, "rba_ctl init".into())
}
pub fn rba_stop(motor: Option<u8>) -> Cmd {
    match motor {
        Some(m) => rba(6, m, 0, 0, format!("rba_ctl stop {m}")),
        None => rba(6, 2, 0, 0, "rba_ctl stop all".into()),
    }
}
pub fn rba_stop_hold(motor: u8) -> Cmd {
    rba(9, motor, 0, 0, format!("rba_ctl stop_hold {motor}"))
}
pub fn rba_home(motor: u8) -> Cmd {
    rba(5, motor, 0, 0, format!("rba_ctl home {motor}"))
}


pub const PUMP_STATES: [&str; 12] = [
    "queued",
    "accepted",
    "done",
    "refused",
    "io_error",
    "power_lost",
    "cancelled",
    "busy",
    "interlocked",
    "not_ready",
    "invalid",
    "unknown",
];

/// `fld_cfg pump detect|result` reply: (target 0 u11 / 1 u15 / 0xFF unspecified, state index, request id).
pub fn dec_pump_req(p: &[u8]) -> Option<(u8, u8, u32)> {
    if p.len() != 32 || p[1] != 1 { return None; }
    let target = match (p[0], p[2]) {
        (2, 2) => 0,
        (3, 2) => 1,
        (8, 1) => 0xff,
        _ => return None,
    };
    Some((target, p[8], u32le(p, 4)))
}

/// EXP UART0 CLI command (`exp_run`, TYPE 02 / ADDR 0C). Limit 95 bytes.
pub fn exp_run(command: &str) -> Cmd {
    cmd(
        format!("exp_run {command}"),
        2,
        0x0C,
        command.as_bytes().to_vec(),
        30,
    )
}



// ── Decoders ──────────────────────────────────────────────────────────────────

fn u16le(p: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([p[o], p[o + 1]])
}
fn u32le(p: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([p[o], p[o + 1], p[o + 2], p[o + 3]])
}
fn i16le(p: &[u8], o: usize) -> i16 {
    u16le(p, o) as i16
}
fn i32le(p: &[u8], o: usize) -> i32 {
    u32le(p, o) as i32
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// ICD v1.2 04/00. Offsets are relative to the 57-byte payload, not the frame.
/// Temperatures are centi-°C; pressure is 10 Pa; humidity is centi-%RH.
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadTelemetry {
    pub epoch: u32,
    pub system_status: i8,
    pub boot: u32,
    pub board_centi: [Option<i16>; 3], // PDU, EXP, OBC
    pub ntc_centi: [Option<i16>; 4],   // EXP only; not the OBC NTCs
    pub mlx_mean_centi: Option<i16>,
    pub bme_centi: Option<i16>,
    pub pressure_10pa: Option<u16>,
    pub humidity_centi: Option<u16>,
    pub imu: [Option<i16>; 7], // temperature, ax/ay/az (mg), gx/gy/gz (dps)
    pub flow: [[Option<i16>; 2]; 2], // [temperature cC, flow uL/min]
    pub rba: Option<u16>,
    pub ta: Option<u16>,
}

pub fn dec_payload_telemetry(p: &[u8]) -> Option<PayloadTelemetry> {
    if p.len() != 57 {
        return None;
    }
    let signed = |at| {
        let n = i16le(p, at);
        (n != i16::MIN).then_some(n)
    };
    let unsigned = |at| {
        let n = u16le(p, at);
        (n != u16::MAX).then_some(n)
    };
    Some(PayloadTelemetry {
        epoch: u32le(p, 0),
        system_status: p[4] as i8,
        boot: u32le(p, 5),
        board_centi: std::array::from_fn(|i| signed(9 + 2 * i)),
        ntc_centi: std::array::from_fn(|i| signed(15 + 2 * i)),
        mlx_mean_centi: signed(23),
        bme_centi: signed(25),
        pressure_10pa: unsigned(27),
        humidity_centi: unsigned(29),
        imu: std::array::from_fn(|i| signed(31 + 2 * i)),
        flow: std::array::from_fn(|i| [signed(45 + 4 * i), signed(47 + 4 * i)]),
        rba: unsigned(53),
        ta: unsigned(55),
    })
}

/// `tm_obc_get`, 64 bytes (type 04 / addr 02).
#[derive(Debug, Clone, PartialEq)]
pub struct ObcHk {
    pub valid: u16,
    pub epoch: u32,
    pub boot: u32,
    pub onboard_c: f32,
    pub ntc_c: [f32; 4],
    pub bme_c: f32,
    pub press_pa: u32,
    pub rh: f32,
    pub gas_ohm: u32,
    /// PAC1934 U6 ch1-4 then U2 ch1-4.
    pub mv: [u16; 8],
    pub ma: [i16; 8],
}

pub fn dec_obc_hk(p: &[u8]) -> Option<ObcHk> {
    if p.len() != 64 {
        return None;
    }
    let mut ntc_c = [0.0; 4];
    for (i, v) in ntc_c.iter_mut().enumerate() {
        *v = i16le(p, 12 + 2 * i) as f32 / 100.0;
    }
    let mut mv = [0u16; 8];
    let mut ma = [0i16; 8];
    for i in 0..8 {
        mv[i] = u16le(p, 32 + 2 * i);
        ma[i] = i16le(p, 48 + 2 * i);
    }
    Some(ObcHk {
        valid: u16le(p, 0),
        epoch: u32le(p, 2),
        boot: u32le(p, 6),
        onboard_c: i16le(p, 10) as f32 / 100.0,
        ntc_c,
        bme_c: i16le(p, 20) as f32 / 100.0,
        press_pa: u32le(p, 22),
        rh: u16le(p, 26) as f32 / 100.0,
        gas_ohm: u32le(p, 28),
        mv,
        ma,
    })
}

/// One `pwr_stat` record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PwrRec {
    pub bit: u8,
    pub state_known: bool,
    pub on: bool,
    pub mv: Option<u32>,
    pub ma: Option<i32>,
    /// u16::MAX = unknown.
    pub age_ms: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PduStatus {
    pub valid: u16,
    pub flags: u16,
    pub mode: u8,
    pub tps: u8,
    pub temp: i16,
    pub age_ms: u32,
    pub setpoint: u16,
}
pub fn dec_pdu_status(p: &[u8]) -> Option<PduStatus> {
    if p.len() < 22
        || p.len() > 200
        || p[0] > 3
        || p[1] != 2
        || p.len() != 22 + 6 * u16le(p, 2) as usize
    {
        return None;
    }
    let at = p.len() - 16;
    let x = PduStatus {
        valid: u16le(p, at),
        flags: u16le(p, at + 2),
        mode: p[at + 4],
        tps: p[at + 5],
        temp: i16le(p, at + 6),
        age_ms: u32le(p, at + 8),
        setpoint: u16le(p, at + 12),
    };
    if x.valid & !127 != 0
        || x.tps > 4
        || u16le(p, at + 14) != 0
        || (x.valid & 2 != 0 && x.mode > 3)
        || (x.valid == 0 && (x.tps != 0 || x.age_ms != u32::MAX))
    {
        return None;
    }
    Some(x)
}

pub fn dec_pwr_stat(p: &[u8], selected: Board) -> Option<(Board, u32, Vec<PwrRec>)> {
    dec_pdu_status(p)?;
    if p.len() < 6
        || p.len() > 200
        || p[0] > 3
        || p[1] != 2
        || p.len() != 22 + 6 * u16le(p, 2) as usize
        || u16le(p, 4) & !0x8007 != 0
    {
        return None;
    }
    let mut seen = Vec::new();
    let mut recs = Vec::new();
    for at in (6..p.len() - 16).step_by(6) {
        let d = u16le(p, at);
        let board = (d >> 4) & 7;
        let bit = (d & 15) as u8;
        let f = (d >> 7) & 31;
        let count = match board {
            3 => 16,
            4 => 7,
            5 => 4,
            _ => return None,
        };
        if d & 0xf000 != 0
            || bit >= count
            || seen.contains(&(board, bit))
            || (f & 2 != 0 && f & 1 == 0)
        {
            return None;
        }
        seen.push((board, bit));
        if board != selected as u16 {
            continue;
        }
        recs.push(PwrRec {
            bit,
            state_known: f & 1 != 0,
            on: f & 2 != 0,
            mv: (f & 4 != 0).then(|| u16le(p, at + 2) as u32),
            ma: (f & 8 != 0).then(|| i16le(p, at + 4) as i32),
            age_ms: if f & 16 != 0 { 0 } else { u16::MAX },
        });
    }
    Some((selected, 0, recs))
}


#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PduVout {
    pub set_mv: Option<u16>,
    pub mv: Option<u16>,
    pub ma: Option<u16>,
    pub trans_on: bool,
    pub vout_on: bool,
    pub vout_known: bool,
}

pub fn dec_pdu_vout(p: &[u8]) -> Option<PduVout> {
    if p.len() != 8 {
        return None;
    }
    let f = u16le(p, 6);
    Some(PduVout {
        set_mv: (f & 4 != 0).then(|| u16le(p, 0)),
        mv: (f & 8 != 0).then(|| u16le(p, 2)),
        ma: (f & 16 != 0).then(|| u16le(p, 4)),
        trans_on: f & 1 != 0,
        vout_on: f & 2 != 0,
        vout_known: f & 32 != 0,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardInfo {
    pub online: bool,
    pub hw: [u8; 3],
    pub fw: [u8; 3],
    pub build: String,
}

pub fn dec_sd_usage(p: &[u8]) -> Option<(u64, u64)> {
    if p.len() != 96 || p[0] != 1 || p[1] != 3 || !(1..=49).contains(&p[3]) {
        return None;
    }
    let shift = p[3] - 1;
    let used = u16::from_le_bytes([p[8], p[9]]) as u64;
    let size = u16::from_le_bytes([p[10], p[11]]) as u64;
    (size > 0 && used <= size).then_some((used << shift, size << shift))
}

/// `sys_info`: 12-byte header then PDU, EXP, OBC records of 28 bytes.
pub fn dec_sys_info(p: &[u8]) -> Option<[BoardInfo; 3]> {
    if p.len() != 96 || p[0] != 1 || p[1] != 3 {
        return None;
    }
    let rec = |i: usize| {
        let r = &p[12 + 28 * i..12 + 28 * (i + 1)];
        BoardInfo {
            online: r[1] != 0,
            hw: [r[2], r[3], r[4]],
            fw: [r[5], r[6], r[7]],
            build: String::from_utf8_lossy(&r[8..28])
                .trim_end_matches('\0')
                .to_string(),
        }
    };
    Some([rec(0), rec(1), rec(2)])
}

pub fn ir_profile_reason(state: u8) -> &'static str {
    let fault = state & 7 == 4;
    match (state >> 3) & 15 {
        0 => "None", 1 => "Config", 2 => "Owner", 3 => "Camera",
        4 => "Stale feedback", 5 => "Overtemp", 6 => "Rise limit",
        7 => "IR service", 8 => "Monitor off",
        9 => if fault { "EXP power unavailable" } else { "Enabling EXP power" },
        10 => if fault { "I2C buffer unavailable" } else { "Enabling I2C buffer" },
        11 => if fault { "Camera busy timeout" } else { "Waiting for camera" },
        12 => if fault { "Camera init failed" } else { "Initializing camera" },
        13 => "Monitor setup failed", _ => "Unknown",
    }
}

/// `thm_stat`: heater 0-3 then IR 0-1, bit 7 running, bits 0-6 duty %.
pub fn dec_thm_stat(p: &[u8]) -> Option<[(bool, u8); 6]> {
    if p.len() != 8
        || p[6..].iter().any(|&v| v != 0xff && ((v & 7)>4 || ((v>>3)&15)>13))
        || p[..6]
            .iter()
            .enumerate().any(|(i,v)| v & 0x7f > 100 || i < 4 && v & 0x80 != 0 && v & 0x7f == 0)
    {
        return None;
    }
    let mut o = [(false, 0); 6];
    for (i, v) in o.iter_mut().enumerate() {
        *v = (p[i] & 0x80 != 0, p[i] & 0x7F);
    }
    Some(o)
}

#[derive(Debug, Clone, PartialEq)]
pub struct FldStat {
    pub u11_rail: bool,
    pub u11_init: bool,
    pub u11_en: bool,
    pub u11_type: u8,
    pub u11_hz: u16,
    pub u11_vpp: u8,
    pub u15_init: bool,
    pub u15_en: bool,
    pub u15_hz: u16,
    pub u15_vpp: [u8; 4],
    pub valves: u8,
    pub valves_valid: u8,
}

pub fn dec_fld_stat(p: &[u8]) -> Option<FldStat> {
    if p.len() != 16 {
        return None;
    }
    let f = p[2];
    Some(FldStat {
        u11_rail: f & 1 != 0,
        u11_init: f & 2 != 0,
        u11_en: f & 4 != 0,
        u11_type: p[3],
        u11_hz: u16le(p, 4),
        u11_vpp: p[6],
        u15_init: f & 8 != 0,
        u15_en: f & 16 != 0,
        u15_hz: u16le(p, 7),
        u15_vpp: [p[9], p[10], p[11], p[12]],
        valves: p[0],
        valves_valid: p[1],
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct RbaStat {
    pub limit_touched: [Option<bool>; 4],
    pub drv_init: bool,
    pub drv_fault: bool,
    /// 0 stopped 1 moving 2 jogging 3 homing 4 holding 5 error.
    pub state: [u8; 2],
    pub pos: [i32; 2],
    pub reverse: [bool; 2],
    pub sps: [u8; 2],
}

pub fn dec_rba_stat(p: &[u8]) -> Option<RbaStat> {
    if p.len() != 16 {
        return None;
    }
    Some(RbaStat {
        limit_touched: std::array::from_fn(|i| {
            let bit = 1 << i;
            (p[2] & bit != 0).then_some(p[1] & bit != 0)
        }),
        drv_init: p[0] & 1 != 0,
        drv_fault: p[0] & 4 != 0,
        state: [p[4], p[5]],
        pos: [i32le(p, 6), i32le(p, 10)],
        reverse: [p[3] & 4 != 0, p[3] & 8 != 0],
        sps: [p[14], p[15]],
    })
}


/// `exp_run` / `exp_tlm` gateway reply: (status, text).
pub fn dec_exp_text(p: &[u8]) -> Option<(u8, String)> {
    if p.len() < 3 {
        return None;
    }
    let n = (u16le(p, 1) as usize).min(p.len() - 3);
    Some((p[0], String::from_utf8_lossy(&p[3..3 + n]).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_tc_checks_enumerated_fields_before_transmitting() {
        assert!(sys_info().native_tc_valid());
        for selector in 0..=255 {
            assert_eq!(cmd("", 1, 0, vec![selector], 1).native_tc_valid(), selector == 1);
        }
        for (addr, last) in [(4, 3), (6, 4)] {
            for selector in 0..=255 {
                assert_eq!(cmd("", 1, addr, vec![selector], 1).native_tc_valid(), selector <= last);
            }
        }
        for kind in [0, 1, 2, 3, 255] {
            for chunk in [0u16, 1, 257, 32768, 32769, 65535] {
                let mut payload = vec![kind, 0xff, 0xff, 0xff, 0xff];
                assert_eq!(cmd("", 3, 4, payload.clone(), 1).native_tc_valid(), kind <= 2);
                payload.extend_from_slice(&chunk.to_le_bytes());
                assert_eq!(cmd("", 3, 1, payload, 1).native_tc_valid(),
                    kind <= 2 && (1..=32768).contains(&chunk));
            }
        }
    }

    #[test]
    fn motor_limits_use_only_valid_optical_channels() {
        let mut payload = [0; 16];
        payload[1] = 0xa5;
        payload[2] = 0x3f;
        assert_eq!(dec_rba_stat(&payload).unwrap().limit_touched,
                   [Some(true), Some(false), Some(true), Some(false)]);
        payload[2] = 0xf0;
        assert_eq!(dec_rba_stat(&payload).unwrap().limit_touched, [None; 4]);
    }

    // Captured from the host dal_obc_fsw build (sandbox rig), `json <cmd>` -> payload_hex.
    const OBC_HK: &str = "ff01f70ee66a03000000dd09d204ea0bb80ba00f6009cd8b0100f21240e2010092138813e40c8813e40c46057e047e0483ffc8002c0190016400c8002c019001";
    const PDU_STAT: &str = "000104000080d00e00000000d10e00000000520a7c2e0000530a92130000";
    const SYS_INFO: &str = "010307005d0fe66a00000000010101000000010030314132423343340000000000000000000000000201010000010203346463376262622d64697274790000000000000003010100000001000000000000000000000000000000000000000000";

    #[test]
    fn icd12_fixed_payloads_and_job_extensions_are_distinct() {
        assert_eq!(pdu_vout_set(12000).payload.len(), 8);
        assert_eq!(uvc_capture(2, 19).addr, 0x11);
        assert_eq!(uvc_cfg_get().addr, 0x10);
        assert!(uvc_cfg_get().payload.is_empty());
        assert_eq!(uvc_stat().addr, 0x12);
        assert_eq!(pwr_en(Board::Obc, 2, true, false).addr, 3);
        assert_eq!(rba_init().addr, 0x1a);
        assert_eq!(rba_init().payload, [0xA1, 1, 1, 0, 0, 0, 0, 0]);
        assert_eq!(rba_stop(None).payload, [0xA1, 1, 6, 0, 0, 0, 0, 0]);
        assert_eq!(fld_pump(1, 1, 0, 0).addr, 0x17);
        assert!(rba_init().text.starts_with("rba_ctl "));
        assert!(uvc_capture(2, 19).text.starts_with("uvc_ctl "));
    }

    #[test]
    fn camera_capture_selectors_are_ordered_from_family_to_action() {
        let request_id = 0x12345678;
        for (command, selectors) in [
            (uvc_capture(4, request_id), [1, 4, 0, 1]),
            (mipi_capture(2, 3, request_id), [2, 2, 3, 1]),
            (ir_camera_control(1, 1, request_id), [3, 1, 0, 1]),
            (ir_camera_control(0, 4, request_id), [3, 0, 0, 4]),
        ] {
            assert_eq!((command.ty, command.addr), (1, 0x11));
            assert_eq!(command.payload[..4], selectors);
            assert_eq!(command.payload[4..], request_id.to_le_bytes());
        }

    }

    #[test]
    fn crc_matches_ccsds_check_value() {
        assert_eq!(crc16(b"123456789"), 0x29B1);
        assert_eq!(crc16(&[]), 0xFFFF);
    }

    #[test]
    fn frame_round_trip_and_ping() {
        let f = encode_tc(0, 0, &[]);
        assert_eq!(f, vec![0xA5, 0, 0, 0, 0, 0xFF, 0xFF]);
        let mut d = Decoder::new();
        let mut got = None;
        for b in encode_tc(1, 3, &[1, 2, 3]) {
            if let Fed::Frame(t) = d.feed(b) {
                got = Some(t);
            }
        }
        assert_eq!(got.unwrap().payload, vec![1, 2, 3]);
    }

    #[test]
    fn bad_crc_is_reported_and_decoder_recovers() {
        let mut f = encode_tc(0, 0, &[9]);
        let n = f.len();
        f[n - 1] ^= 1;
        let mut d = Decoder::new();
        let mut last = Fed::More;
        for b in f {
            last = d.feed(b);
        }
        assert_eq!(last, Fed::CrcError);
        assert!(!d.busy());
    }

    #[test]
    fn decodes_obc_hk() {
        let h = dec_obc_hk(&from_hex(OBC_HK).unwrap()).unwrap();
        assert_eq!(h.valid, 0x01FF);
        assert_eq!(h.boot, 3);
        assert_eq!(h.onboard_c, 25.25);
        assert_eq!(h.ntc_c, [12.34, 30.5, 30.0, 40.0]);
        assert_eq!((h.press_pa, h.gas_ohm), (101325, 123456));
        assert_eq!(h.mv[0], 5010);
        assert_eq!(h.ma[0], -125);
    }

    #[test]
    fn decodes_pdu_power_status() {
        let mut p = from_hex(PDU_STAT).unwrap();
        p[1] = 2;
        p.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 128, 255, 255, 255, 255, 255, 255, 0, 0]);
        let (b, _, r) = dec_pwr_stat(&p, Board::Pdu).unwrap();
        assert_eq!(b, Board::Pdu);
        assert_eq!(r.len(), 4);
        assert!(r[0].state_known && !r[0].on);
        assert_eq!(r[2].mv, Some(11900));
        assert_eq!(r[2].ma, None);
    }

    #[test]
    fn decodes_sd_usage_only_when_available() {
        let mut p = from_hex(SYS_INFO).unwrap();
        assert_eq!(dec_sd_usage(&p), None);
        p[3] = 21;
        p[8..12].copy_from_slice(&[0, 4, 0, 128]);
        assert_eq!(dec_sd_usage(&p), Some((1 << 30, 32 << 30)));
        p[0] = 2;
        assert_eq!(dec_sd_usage(&p), None);
    }

    #[test]
    fn decodes_sys_info() {
        let i = dec_sys_info(&from_hex(SYS_INFO).unwrap()).unwrap();
        assert!(i[0].online && i[1].online && i[2].online);
        assert_eq!(i[0].build, "01A2B3C4");
        assert_eq!(i[1].fw, [1, 2, 3]);
    }

    #[test]
    fn heater_commands_match_icd_frames() {
        let p = crate::sim::HeaterProfile {
            target: 4500,
            cutoff: 9000,
            kp: 1750,
            ..Default::default()
        };
        let limits = thm_cfg_set(2, &p);
        assert_eq!((limits.ty, limits.addr, limits.payload[1]), (1, 0x13, 3));
        assert_eq!(&limits.payload[..8], &[0xa1, 3, 100, 10, 0x60, 0xea, 0, 0]);
        assert_eq!(
            thm_ctl(2, 50, 1500).payload,
            vec![1, 3, 1, 50, 0xDC, 5, 0, 0]
        );
    }

    #[test]
    fn builders_match_console_text() {
        let all = system_power_on();
        assert_eq!((all.ty, all.addr, all.payload.as_slice()), (1, 3, &[0xff, 0x3f][..]));
        assert_eq!(all.text, "pwr_en on 0x1fff");
        let c = pwr_en(Board::Obc, 2, true, false);
        assert_eq!(c.text, "pwr_en on 0x4");
        assert_eq!(c.payload, vec![4, 32]);
        let c = pwr_en(Board::Exp, 1, false, true);
        assert_eq!(c.text, "pwr_en off 0x200 force");
        assert_eq!(c.payload, vec![0, 0x42]);
        assert_eq!(uvc_capture(2, 7).payload, vec![1, 2, 0, 1, 7, 0, 0, 0]);
        assert_eq!(
            pdu_vout_set(12000).payload,
            vec![0xE0, 0x2E, 0, 0, 0, 0, 0, 0]
        );
        let hb = pdu_heartbeat_set(2, 1500);
        assert_eq!(hb.text, "pdu_heartbeat on 1500");
        assert_eq!(
            (hb.ty, hb.addr, hb.payload),
            (1, 0x1d, vec![2, 220, 5, 0, 0])
        );
        assert_eq!(pdu_heartbeat_get().payload, Vec::<u8>::new());
        let clear = pdu_fault_clear();
        assert_eq!(
            (
                clear.text.as_str(),
                clear.ty,
                clear.addr,
                clear.payload.as_slice()
            ),
            ("pdu_fault_clear", 1, 0x1c, &[][..])
        );
        let c = fld_pump(2, 3, 1, 40);
        assert_eq!(c.text, "fld_ctl pump u15 voltage 1 40");
        assert_eq!(c.payload, vec![3, 2, 3, 0, 40, 0, 0, 0]);
        assert_eq!(rba_stop(None).text, "rba_ctl stop all");
        assert_eq!(rba_stop_hold(1).payload, vec![1, 2, 9, 0, 0, 0, 0, 0]);
        assert_eq!(fld_pump_detect(1).payload[..4], [3, 1, 2, 0]);
    }
}


pub fn delivery_cfg(op: u8, dose: &crate::dose::Dose) -> Result<Cmd, String> {
    let mut p = [0u8; 32];
    p[0] = 1;
    p[1] = 1;
    p[2] = op;
    let text = match op {
        1 => {
            dose.validate()?;
            let mut values = dose.draft;
            for i in [0, 1, 4] {
                values[i] += 1;
            }
            for i in 0..5 {
                p[3 + i] = values[i] as u8;
            }
            p[8..10].copy_from_slice(&(values[5] as u16).to_le_bytes());
            p[10] = values[6] as u8;
            for (bytes, v) in p[11..31].chunks_exact_mut(4).zip(&values[7..]) {
                bytes.copy_from_slice(&v.to_le_bytes());
            }
            p[31] = values[12] as u8 + 1;
            format!(
                "exp_cfg delivery set {}",
                values.map(|v| v.to_string()).join(" ")
            )
        }
        2 => "exp_cfg delivery get".into(),
        3 => "exp_cfg delivery status".into(),
        _ => return Err("Invalid delivery configuration operation".into()),
    };
    Ok(cmd(text, 2, 1, if op == 2 { vec![] } else { p.to_vec() }, 30))
}

pub fn delivery_ctl(op: u8, step: u8) -> Cmd {
    let text = if op == 2 {
        "stop".into()
    } else if step == 0 {
        "start all".into()
    } else {
        format!("start {step}")
    };
    cmd(
        format!("exp_ctl delivery {text}"),
        2,
        2,
        vec![1, 1, op, step, 0, 0, 0, 0],
        30,
    )
}

// Native ICD v1.2 EXP sensor commands. SET affects one sensor/sub-operation.
pub fn sen_cfg_get() -> Cmd {
    cmd("sen_cfg get", 1, 5, vec![], 20)
}
pub fn sen_cfg_set(d: &[u8; 12], operation: usize) -> Cmd {
    let mut p = vec![0; 8];
    let text = if operation == 0 {
        p[0] = 1;
        p[2..6].copy_from_slice(&d[..4]);
        let os = ["skip", "1x", "2x", "4x", "8x", "16x"];
        let filter = ["off", "1", "3", "7", "15", "31", "63", "127"];
        format!(
            "sen_cfg set bme {} {} {} {}",
            os[d[0] as usize], os[d[1] as usize], os[d[2] as usize], filter[d[3] as usize]
        )
    } else {
        p[0] = 2;
        p[1] = (operation - 1) as u8;
        let at = 4 + 2 * (operation - 1);
        p[2] = d[at];
        p[3] = d[at + 1];
        let op = ["accel", "gyro", "freefall", "wakeup"][operation - 1];
        if operation <= 2 {
            let odr = [
                "off", "12.5Hz", "26Hz", "52Hz", "104Hz", "208Hz", "416Hz", "833Hz",
            ];
            let scale = if operation == 1 {
                ["2g", "16g", "4g", "8g", "invalid"]
            } else {
                ["125dps", "250dps", "500dps", "1000dps", "2000dps"]
            };
            format!(
                "sen_cfg set imu {op} {} {}",
                odr[p[2] as usize], scale[p[3] as usize]
            )
        } else {
            format!("sen_cfg set imu {op} {} {}", p[2], p[3])
        }
    };
    cmd(text, 1, 5, p, 20)
}
pub fn sen_stat(imu: bool) -> Cmd {
    cmd(
        if imu { "sen_stat imu" } else { "sen_stat bme" },
        1,
        6,
        vec![if imu { 3 } else { 2 }],
        5,
    )
}
/// Returns actual field codes and per-sensor validity; rejects reserved bits.
pub fn dec_sen_cfg(p: &[u8]) -> Option<([u8; 12], [bool; 2])> {
    if p.len() != 8
        || p[0] & 0x80 != 0
        || p[1] & 0xc0 != 0
        || p[3] & 0xf8 != 0
        || p[5] & 0xc0 != 0
        || p[6] & 0xd8 != 0
        || p[7] != 0
    {
        return None;
    }
    let d = [
        p[0] & 7,
        (p[0] >> 3) & 7,
        p[1] & 7,
        (p[1] >> 3) & 7,
        p[2] & 7,
        (p[2] >> 3) & 3,
        p[2] >> 5,
        p[3] & 7,
        p[6] & 7,
        p[4] & 63,
        p[5] & 63,
        p[4] >> 6,
    ];
    if d[..3].iter().any(|v| *v > 5) || d[7] > 4 {
        return None;
    }
    Some((d, [p[0] & 0x40 != 0, p[6] & 0x20 != 0]))
}
pub fn dec_sen_stat(p: &[u8]) -> Option<Vec<Option<i16>>> {
    let count = match p.len() {
        8 => 3,
        10 => 4,
        16 => 7,
        24 => 11,
        _ => return None,
    };
    let mask = u16::from_le_bytes([p[0], p[1]]);
    if mask >> count != 0 {
        return None;
    }
    Some(
        (0..count)
            .map(|i| {
                if mask & (1 << i) != 0 {
                    Some(i16::from_le_bytes([p[2 + 2 * i], p[3 + 2 * i]]))
                } else {
                    None
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod sensor_v12_tests {
    use super::*;
    #[test]
    fn config_and_reports_match_v12_envelopes() {
        let get = sen_cfg_get();
        assert_eq!((get.ty, get.addr, get.payload.len()), (1, 5, 0));
        let d = [2, 3, 1, 2, 5, 3, 4, 4, 3, 20, 20, 2];
        let bme = sen_cfg_set(&d, 0);
        assert_eq!(bme.payload, vec![1, 0, 2, 3, 1, 2, 0, 0]);
        assert_eq!(bme.text, "sen_cfg set bme 2x 4x 1x 3");
        let imu = sen_cfg_set(&d, 2);
        assert_eq!(imu.payload, vec![2, 1, 4, 4, 0, 0, 0, 0]);
        assert_eq!(imu.text, "sen_cfg set imu gyro 104Hz 2000dps");
        assert_eq!(sen_stat(false).payload, vec![2]);
        assert_eq!(sen_stat(true).addr, 6);
        let decoded = dec_sen_cfg(&[0x5a, 0x11, 0x9d, 4, 0x94, 20, 0x23, 0]).unwrap();
        assert_eq!(decoded, (d, [true, true]));
        assert!(dec_sen_cfg(&[0; 7]).is_none());
        assert!(dec_sen_cfg(&[0, 0, 0, 0, 0, 0, 0, 1]).is_none());
        assert_eq!(dec_sen_cfg(&[0; 8]).unwrap().1, [false, false]);
        assert_eq!(
            dec_sen_stat(&[1, 0, 0xc4, 9, 0, 0, 0, 0]).unwrap(),
            vec![Some(2500), None, None]
        );
        assert!(dec_sen_stat(&[8, 0, 0, 0, 0, 0, 0, 0]).is_none());
    }
}

#[cfg(test)]
mod power_thermal_v12_tests {
    use super::*;
    #[test]
    fn one_selector_and_aggregate_records_are_strict() {
        let tc = pwr_stat();
        assert_eq!((tc.ty, tc.addr, tc.payload.clone()), (1, 4, vec![0]));
        assert_eq!(tc.text, "pwr_stat all");
        assert_eq!(encode_tc(1, 4, &tc.payload).len(), 8);
        let mut p = vec![0, 2, 1, 0, 0, 0x80];
        p.extend_from_slice(&(0x40u16 | (0x1c << 7)).to_le_bytes());
        p.extend_from_slice(&12000u16.to_le_bytes());
        p.extend_from_slice(&(-25i16).to_le_bytes());
        p.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 128, 255, 255, 255, 255, 255, 255, 0, 0]);
        let (_, _, r) = dec_pwr_stat(&p, Board::Exp).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].mv, Some(12000));
        assert_eq!(r[0].ma, Some(-25));
        assert!(!r[0].state_known);
        assert!(dec_pwr_stat(&p, Board::Pdu).unwrap().2.is_empty());
        let mut bad = p.clone();
        bad[3] = 1;
        assert!(dec_pwr_stat(&bad, Board::Exp).is_none());
        let mut bad = p.clone();
        bad[7] |= 0x80;
        assert!(dec_pwr_stat(&bad, Board::Exp).is_none());
        let mut bad = p.clone();
        bad.extend_from_slice(&p[6..]);
        bad[2] = 2;
        assert!(dec_pwr_stat(&bad, Board::Exp).is_none());
        assert!(dec_pwr_stat(&vec![0; 201], Board::Exp).is_none());
    }
    #[test]
    fn thermal_is_eight_bytes_with_six_channel_states() {
        let p = [0xa8, 0, 1, 0, 0x8a, 100, 0, 0];
        let v = dec_thm_stat(&p).unwrap();
        assert_eq!(v[0], (true, 40));
        assert_eq!(v[4], (true, 10));
        assert!(dec_thm_stat(&p[..6]).is_none());
        let mut bad = p;
        bad[6] = 5;
        assert!(dec_thm_stat(&bad).is_none());
        let mut bad = p;
        bad[0] = 0x80;
        assert!(dec_thm_stat(&bad).is_none());
        let mut bad = p;
        bad[0] = 101;
        assert!(dec_thm_stat(&bad).is_none());
    }
}

#[cfg(test)]
mod payload_telemetry_v12_tests {
    use super::*;

    #[test]
    fn tm_get_matches_pdf_offsets_and_empty_tc_without_extensions() {
        let cmd = tm_get();
        assert_eq!(cmd.text, "tm_get");
        assert_eq!(
            encode_tc(cmd.ty, cmd.addr, &cmd.payload),
            [0xA5, 4, 0, 0, 0, 0xFF, 0xFF]
        );
        let mut p = vec![0; 57];
        p[0..4].copy_from_slice(&1736378103u32.to_le_bytes());
        p[4] = 1; // Partial is expected when MLX average is unavailable.
        p[5..9].copy_from_slice(&120u32.to_le_bytes());
        let words: [i32; 24] = [
            2510, -1234, 3025, -6038, -5982, 0, 2510, -32768, 2222, 10132, 4850, 2625, -100, 200,
            1000, -12, 0, 99, 1925, -123, 2150, 234, 0x0402, 0x0021,
        ];
        for (i, n) in words.iter().enumerate() {
            p[9 + 2 * i..11 + 2 * i].copy_from_slice(&(*n as u16).to_le_bytes());
        }
        let d = dec_payload_telemetry(&p).unwrap();
        assert_eq!((d.epoch, d.system_status, d.boot), (1736378103, 1, 120));
        assert_eq!(d.board_centi, [Some(2510), Some(-1234), Some(3025)]);
        assert_eq!(d.ntc_centi, [Some(-6038), Some(-5982), Some(0), Some(2510)]);
        assert_eq!(d.mlx_mean_centi, None);
        assert_eq!(
            (d.bme_centi, d.pressure_10pa, d.humidity_centi),
            (Some(2222), Some(10132), Some(4850))
        );
        assert_eq!(
            d.imu,
            [
                Some(2625),
                Some(-100),
                Some(200),
                Some(1000),
                Some(-12),
                Some(0),
                Some(99)
            ]
        );
        assert_eq!(d.flow, [[Some(1925), Some(-123)], [Some(2150), Some(234)]]);
        assert_eq!((d.rba, d.ta), (Some(0x0402), Some(0x0021)));
        let frame = encode_tc(4, 0, &p);
        assert_eq!(frame.len(), 64);
        assert_eq!(&frame[..5], &[0xA5, 4, 0, 57, 0]);
        assert_eq!(&frame[62..64], &crc16(&p).to_le_bytes());
        let mut decoder = Decoder::new();
        let mut result = None;
        for byte in frame {
            if let Fed::Frame(tm) = decoder.feed(byte) {
                result = Some(tm);
            }
        }
        let tm = result.unwrap();
        assert_eq!((tm.ack, tm.code), (4, 0));
        assert_eq!(dec_payload_telemetry(&tm.payload), Some(d));
    }

    #[test]
    fn tm_get_reserved_sentinels_and_lengths_are_strict() {
        for n in [0, 56, 58, 64] {
            assert!(dec_payload_telemetry(&vec![0; n]).is_none());
        }
        let mut p = vec![0; 57];
        for at in (9..57).step_by(2) {
            p[at..at + 2].copy_from_slice(&i16::MIN.to_le_bytes());
        }
        for at in [27, 29, 53, 55] {
            p[at..at + 2].copy_from_slice(&u16::MAX.to_le_bytes());
        }
        let d = dec_payload_telemetry(&p).unwrap();
        assert_eq!(d.ntc_centi, [None; 4]);
        assert_eq!(d.board_centi, [None; 3]);
        assert_eq!(
            (d.bme_centi, d.pressure_10pa, d.humidity_centi),
            (None, None, None)
        );
        assert_eq!(d.imu, [None; 7]);
        assert_eq!(d.flow, [[None; 2]; 2]);
        assert_eq!((d.rba, d.ta), (None, None));
        let d = dec_payload_telemetry(&[0; 57]).unwrap();
        assert_eq!(d.ntc_centi, [Some(0); 4]); // A real 0 °C is valid.
    }
}
