//! SYSTEM experiment drafts and the asynchronous OBC job protocol.
use crate::{controls, link::Why, proto, sim::Sim};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

// Keep the entered millimetres to micron precision until each actuator is encoded.
type Point = [i32; 3];
const RBA_HOME_UM: i32 = 42_435;
const RBA_LIMIT_UM: i32 = 26_285;
const RBA_Z_RANGE: &str = "Nozzle Z must be 26.285–42.435 mm (HOME 42.435)";

fn nozzle_steps(z_um: i32) -> Result<u16, &'static str> {
    if !(RBA_LIMIT_UM..=RBA_HOME_UM).contains(&z_um) {
        return Err(RBA_Z_RANGE);
    }
    let travel = RBA_HOME_UM - RBA_LIMIT_UM;
    Ok((((RBA_HOME_UM - z_um) * controls::MOTOR_TRAVEL_STEPS + travel / 2) / travel) as u16)
}

fn mm_label(um: i32) -> String {
    format!("{:.3}", f64::from(um) / 1000.)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn parse_um(text: &str) -> Option<i32> {
    let (_, fraction) = text.split_once('.').unwrap_or((text, ""));
    if fraction.len() > 3
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'.'))
    {
        return None;
    }
    let mm = text.parse::<f64>().ok()?;
    (-3276.8..=3276.7)
        .contains(&mm)
        .then(|| (mm * 1000.).round() as i32)
}

fn lev_deci_mm(um: i32) -> i16 {
    ((um + 50 * um.signum()) / 100) as i16
}
const STATE: &[&str] = &[
    "Idle", "Running", "Complete", "Stopping", "Stopped", "Failed",
];
const PHASE: &[&str] = &[
    "—",
    "Check HOME and hardware",
    "RBA to position",
    "Static trap",
    "Fluid delivery B1–B3",
    "RBA to HOME",
    "Move and hold trap",
    "Start collection",
    "Collect Time",
    "Stop and park fluid path",
    "MOTOR ON, init M1, check HOME/MAX (≤5 s)",
    "Burn wire 1 · 30 s",
    "Switch off burn wire 1",
    "After burn · MOTOR ON, init M1, check HOME/MAX (≤5 s)",
    "CCW (-Z) to MAX · 1000 steps / 100 s",
    "CW (+Z) to HOME (MIN) · 1000 steps / 100 s",
];
const ERROR: &[&str] = &[
    "None",
    "Communication",
    "RBA position / driver",
    "LEV trap / position",
    "Fluid path / configuration",
    "Step timed out",
    "Stop unconfirmed",
    "MOTOR ON command failed",
    "Check HOME, MAX and EXP 511+ firmware",
    "Burn wire 1 start or shutdown failed",
    "Motor driver not ready or command refused",
    "Legacy EXP · HOME active for 5 s",
    "MAX limit not confirmed",
    "HOME limit not confirmed",
];

#[derive(Default)]
pub struct Experiment {
    pub commission_row: usize,
    pub commission_confirm: Option<u32>,
    pub column: usize,
    pub row: usize,
    pub edit: Option<FieldEdit>,
    pub confirm: bool,
    starts: Option<Point>,
    ends: [Option<Point>; 2],
    dwell: Option<u32>,
    pub report: Option<([u8; 32], f64)>,
    pub note: String,
    pub poll_at: f64,
    pending: Option<(u8, u32)>,
}

pub enum FieldEdit {
    Position(NumberEditor<3>),
    Value(NumberEditor<1>),
}

pub const POSITION_LABELS: [&str; 2] = [
    "LEV starting Position (X Y Z:mm)",
    "LEV ending Position (X Y Z:mm)",
];
pub const AXES: [&str; 3] = ["X", "Y", "Z"];

pub const COLLECT_TIME_LABEL: &str = "Collect Time (0 = Unlimited / ms)";

pub struct NumberEditor<const N: usize> {
    pub values: [String; N],
    pub axis: usize,
    pub error: Option<String>,
    replace: bool,
}

impl<const N: usize> NumberEditor<N> {
    fn new(values: [String; N]) -> Self {
        Self {
            values,
            axis: 0,
            error: None,
            replace: true,
        }
    }

    fn focus(&mut self, axis: usize) {
        self.axis = axis;
        self.replace = true;
    }

    fn key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Right | KeyCode::Tab if N > 1 => self.focus((self.axis + 1) % N),
            KeyCode::Left | KeyCode::BackTab if N > 1 => self.focus((self.axis + N - 1) % N),
            KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.values[self.axis].clear();
                self.error = None;
                self.replace = false;
            }
            KeyCode::Backspace => {
                self.values[self.axis].pop();
                self.replace = false;
                self.error = None;
            }
            KeyCode::Char(c)
                if c.is_ascii_digit()
                    || matches!(c, '-' | '.')
                    || (N == 1 && matches!(c, ' ' | ',')) =>
            {
                let value = &mut self.values[self.axis];
                if self.replace {
                    value.clear();
                    self.replace = false;
                }
                if N == 1 || value.len() < 12 {
                    value.push(c);
                }
                self.error = None;
            }
            _ => {}
        }
    }
}

impl NumberEditor<3> {
    fn from_point(point: Option<Point>) -> Self {
        Self::new(point.map(|p| p.map(mm_label)).unwrap_or_default())
    }

    fn position(&mut self, nozzle: bool) -> Option<Point> {
        let mut point = [0; 3];
        for (axis, value) in self.values.iter().enumerate() {
            let parsed = parse_um(value);
            let error = match parsed {
                Some(v) if axis == 1 && !(-29_900..=29_900).contains(&v) => {
                    "Y must be between -29.9 and 29.9 mm".to_owned()
                }
                Some(v) if axis == 2 && nozzle && nozzle_steps(v).is_err() => {
                    RBA_Z_RANGE.to_owned()
                }
                Some(v) => {
                    point[axis] = v;
                    continue;
                }
                None => format!(
                    "{}: enter a value in mm with up to three decimals",
                    AXES[axis]
                ),
            };
            self.focus(axis);
            self.error = Some(error);
            return None;
        }
        Some(point)
    }
}

fn point(p: Point) -> String {
    p.map(mm_label).join("  ")
}
fn get32(p: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(p[offset..offset + 4].try_into().unwrap())
}
fn wire(addr: u8, data: Vec<u8>) -> proto::Cmd {
    let name = if addr == 1 { "exp_cfg" } else { "exp_ctl" };
    proto::cmd(
        format!("{name} system {}", proto::to_hex(&data)),
        2,
        addr,
        data,
        5,
    )
}
fn request(sim: &mut Sim, cmd: proto::Cmd) {
    sim.live.send(cmd, Why::Action("system.experiment".into()));
}
pub fn read(sim: &mut Sim) {
    let mut data = vec![0; 32];
    data[..3].copy_from_slice(&[3, 1, 3]);
    sim.experiment.poll_at = sim.t + 2.0;
    request(sim, wire(1, data));
}
fn control(obj: u8, op: u8, token: u32) -> proto::Cmd {
    let mut p = vec![obj, 1, op, 0];
    p.extend(token.to_le_bytes());
    wire(2, p)
}
impl Experiment {
    pub fn select_column(&mut self, column: usize) {
        if self.column == column {
            return;
        }
        // Keep Start and Stop aligned across the extra Collect dwell field.
        if self.row >= 2 + self.column {
            self.row = self.row - self.column + column;
        } else if self.row == 2 {
            self.row = 1;
        }
        self.column = column;
    }

    fn held(&self) -> Option<Point> {
        let (r, _) = self.report.as_ref()?;
        (r[6] == 1).then(|| {
            std::array::from_fn(|i| {
                i32::from(i16::from_le_bytes([r[16 + 2 * i], r[17 + 2 * i]])) * 100
            })
        })
    }
    pub fn status(&self, now: f64) -> Vec<String> {
        let Some((r, t)) = self.report else {
            return vec!["Awaiting OBC status".into(), self.note.clone()];
        };
        let kind = match r[7] {
            3 => "Delivery",
            4 => "Collect",
            6 => "RBA Commission",
            _ => "No run",
        };
        let mut lines = vec![
            format!(
                "{kind}   {}   ·   {}",
                STATE[r[3] as usize], PHASE[r[4] as usize]
            ),
            format!(
                "Run {}   ·   {:.1} s   ·   Error: {}",
                get32(&r, 8),
                get32(&r, 12) as f64 / 1000.,
                ERROR[r[5] as usize]
            ),
        ];
        if r[0] == 6 && r[7] == 6 {
            let mut missing = Vec::new();
            for (bit, label) in [(1, "ABORT"), (2, "DISABLE"), (4, "MOTOR OFF")] {
                if r[26] & bit != 0 {
                    missing.push(label);
                }
            }
            if !missing.is_empty() {
                lines.push(format!("{} unconfirmed", missing.join(", ")));
            } else if r[26] & 8 != 0 {
                lines.push("EXP CAN status unavailable · M1 may still be moving".into());
            }
        }
        lines.push(format!(
            "Updated {:.1} s ago    {}",
            (now - t).max(0.),
            self.note
        ));
        lines
    }
    pub fn fields(&self, col: usize) -> Vec<String> {
        let pos = |p: Option<Point>| p.map(point).unwrap_or_else(|| "—".into());
        let mut rows = vec![
            format!(
                "{}   {}",
                POSITION_LABELS[0],
                pos(if col == 0 { self.starts } else { self.held() })
            ),
            format!("{}   {}", POSITION_LABELS[1], pos(self.ends[col])),
        ];
        if col == 1 {
            rows.push(format!(
                "{COLLECT_TIME_LABEL}   {}",
                self.dwell
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "—".into())
            ));
        }
        rows.extend(["Start".into(), "Stop".into()]);
        rows
    }
    fn plan(&self, timing: (u8, u16, u16), token: u32) -> Result<Vec<u8>, String> {
        let col = self.column;
        let start = if col == 0 {
            self.starts.ok_or("Enter Delivery starting position")?
        } else {
            self.held()
                .ok_or("Complete Delivery first; read OBC status")?
        };
        let end = self.ends[col].ok_or("Enter ending position")?;
        let rba = nozzle_steps(if col == 0 { start[2] } else { end[2] })?;
        let dwell = if col == 1 {
            self.dwell.ok_or("Enter Collect Time in milliseconds")?
        } else {
            0
        };
        let mut p = vec![3 + col as u8, 1, 1, timing.0];
        for v in start.into_iter().chain(end) {
            p.extend(lev_deci_mm(v).to_le_bytes());
        }
        for v in [rba, timing.1, timing.2] {
            p.extend(v.to_le_bytes());
        }
        p.extend(dwell.to_le_bytes());
        p.extend(token.to_le_bytes());
        p.extend([0, 0]);
        Ok(p)
    }
    fn save_field(&mut self, text: &str) -> Result<(), String> {
        self.dwell = Some(
            text.parse::<u32>()
                .ok()
                .filter(|v| *v <= 86_400_000)
                .ok_or("Enter 0–86400000 ms (0 = unlimited)")?,
        );
        Ok(())
    }
}

pub fn key(sim: &mut Sim, k: KeyEvent) {
    let e = &mut sim.experiment;
    if let Some(FieldEdit::Position(editor)) = e.edit.as_mut() {
        match k.code {
            KeyCode::Esc => e.edit = None,
            KeyCode::Enter => {
                if let Some(point) = editor.position(e.row == e.column) {
                    if e.row == 0 {
                        e.starts = Some(point);
                    } else {
                        e.ends[e.column] = Some(point);
                    }
                    e.edit = None;
                }
            }
            _ => editor.key(k),
        }
        return;
    }
    if let Some(FieldEdit::Value(mut editor)) = e.edit.take() {
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Enter => match e.save_field(&editor.values[0]) {
                Ok(()) => return,
                Err(error) => {
                    editor.error = Some(error);
                    editor.focus(0);
                }
            },
            _ => editor.key(k),
        }
        e.edit = Some(FieldEdit::Value(editor));
        return;
    }
    if e.confirm {
        e.confirm = false;
        if k.code != KeyCode::Enter {
            return;
        }
        if sim.live.link.is_none() {
            e.note = "Connect to OBC to start".into();
            return;
        }
        sim.live.next_req = sim.live.next_req.wrapping_add(1).max(1);
        let token = sim.live.next_req;
        match e.plan(sim.lev.experiment_timing(), token) {
            Ok(p) => {
                e.pending = Some((3 + e.column as u8, token));
                e.note = "Sending plan to OBC".into();
                request(sim, wire(1, p));
            }
            Err(err) => e.note = err,
        }
        return;
    }
    let col = e.column;
    let last = 3 + col;
    match k.code {
        KeyCode::Char('<' | '>') => e.select_column(1 - col),
        KeyCode::Up | KeyCode::Char('k') => e.row = e.row.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => e.row = (e.row + 1).min(last),
        KeyCode::Char('r') => read(sim),
        KeyCode::Enter if e.row == last => {
            if let Some((obj, token)) = e.pending {
                if obj != 3 + col as u8 {
                    e.note = "Select the pending experiment to stop it".into();
                    return;
                }
                e.pending = None;
                request(sim, control(3 + col as u8, 2, token));
            } else if let Some((r, _)) = e.report {
                if r[7] == 3 + col as u8 && matches!(r[3], 1 | 3) {
                    request(sim, control(r[7], 2, get32(&r, 8)));
                } else {
                    e.note = "No active run in this column".into();
                }
            } else {
                read(sim);
            }
        }
        KeyCode::Enter if e.row == last - 1 => {
            if e.pending.is_some() || e.report.is_some_and(|(r, _)| matches!(r[3], 1 | 3)) {
                e.note = "A run is already pending or active".into();
            } else if let Err(msg) = e.plan(sim.lev.experiment_timing(), 1) {
                e.note = msg;
            } else {
                e.confirm = true;
                e.note.clear();
            }
        }
        KeyCode::Enter if col == 1 && e.row == 0 => {
            e.note = "Start comes from the last completed Delivery".into();
            read(sim);
        }
        KeyCode::Enter => {
            e.edit = Some(match e.row {
                0 => FieldEdit::Position(NumberEditor::from_point(e.starts)),
                1 => FieldEdit::Position(NumberEditor::from_point(e.ends[col])),
                _ => FieldEdit::Value(NumberEditor::new([e
                    .dwell
                    .map(|ms| ms.to_string())
                    .unwrap_or_default()])),
            });
            e.note.clear();
        }
        _ => {}
    }
}
pub fn read_commission(sim: &mut Sim) {
    let mut data = vec![0; 32];
    data[..3].copy_from_slice(&[6, 1, 3]);
    sim.experiment.poll_at = sim.t + 1.0;
    request(sim, wire(1, data));
}

fn start_token(e: &Experiment, now: f64) -> Option<u32> {
    let (r, at) = e.report?;
    let token = get32(&r, 22);
    (r[0] == 6
        && now - at <= 5.0
        && !matches!(r[3], 1 | 3)
        && r[6] == 0
        && token != 0
        && e.pending.is_none())
    .then_some(token)
}

pub fn commission_key(sim: &mut Sim, code: KeyCode) {
    let e = &mut sim.experiment;
    if let Some(token) = e.commission_confirm.take() {
        if matches!(code, KeyCode::Char('Y' | 'y'))
            && sim.live.link.is_some()
            && start_token(e, sim.t) == Some(token)
        {
            e.pending = Some((6, token));
            e.commission_row = 1;
            e.note = "Requesting RBA commissioning".into();
            request(sim, control(6, 1, token));
        } else {
            e.note = "Start cancelled or status changed".into();
        }
        return;
    }
    match code {
        KeyCode::Down | KeyCode::Char('j') => e.commission_row = (e.commission_row + 1) % 3,
        KeyCode::Up | KeyCode::Char('k') => e.commission_row = (e.commission_row + 2) % 3,
        KeyCode::Enter | KeyCode::Char('r' | 's') => {
            if sim.live.link.is_none() {
                e.note = "Connect to the OBC first".into();
                return;
            }
            if code == KeyCode::Char('s') || (code == KeyCode::Enter && e.commission_row == 1) {
                let active = e.report.filter(|(r, _)| r[7] == 6 && matches!(r[3], 1 | 3));
                let token = e
                    .pending
                    .filter(|p| p.0 == 6)
                    .map(|p| p.1)
                    .or_else(|| active.map(|(r, _)| get32(&r, 8)));
                if let Some(id) = token {
                    request(sim, control(6, 2, id));
                } else {
                    e.note = "No confirmed RBA run. Refreshing status".into();
                    read_commission(sim);
                }
            } else if code == KeyCode::Enter && e.commission_row == 0 {
                e.commission_confirm = start_token(e, sim.t);
                if e.commission_confirm.is_none() {
                    e.note = "Check OBC status, active runs and held droplet before Start".into();
                    read_commission(sim);
                }
            } else {
                read_commission(sim);
            }
        }
        _ => {}
    }
}

pub fn matches(cmd: &proto::Cmd) -> bool {
    cmd.ty == 2 && matches!(cmd.addr, 1 | 2) && matches!(cmd.payload.first(), Some(3 | 4 | 6))
}
pub fn receive(sim: &mut Sim, c: &proto::Cmd, p: Option<&[u8]>) {
    let e = &mut sim.experiment;
    let op = c.payload[2];
    if c.addr == 1 && op == 3 {
        if let Some(r) = p.filter(|v| {
            v.len() == 32
                && v[..3] == c.payload[..3]
                && (v[3] as usize) < STATE.len()
                && (v[4] as usize) < PHASE.len()
                && (v[5] as usize) < ERROR.len()
                && v[6] <= 1
                && matches!(v[7], 0 | 3 | 4 | 6)
        }) {
            e.report = Some((r.try_into().unwrap(), sim.t));
            if r[0] == 6 {
                if matches!(e.pending, Some((6, _))) {
                    e.pending = None;
                }
                e.note = match (r[7], r[3]) {
                    (6, 2) => "MAX and HOME verified".into(),
                    (6, 5) => ERROR[r[5] as usize].into(),
                    (6, 1 | 3) => PHASE[r[4] as usize].into(),
                    (6, 4) => "Commission stopped".into(),
                    _ if r[6] != 0 => "Delivery endpoint retained".into(),
                    _ if get32(r, 22) != 0 => "Ready for preflight".into(),
                    _ => "Start unavailable".into(),
                };
            }
        } else {
            if c.payload[0] == 6 {
                e.commission_confirm = None;
                e.report = None;
            }
            e.note = "Status unavailable; press r to read again".into();
        }
        return;
    }
    if c.addr == 1 {
        let token = get32(&c.payload, 26);
        if e.pending != Some((c.payload[0], token)) {
            return;
        }
        if p == Some(&c.payload) {
            e.note = "Plan verified; sending Start".into();
            request(sim, control(c.payload[0], 1, token));
        } else {
            e.pending = None;
            e.note = "Plan was not confirmed".into();
        }
    } else {
        // Keep STOP available until the first status after the commissioning ACK.
        if c.payload[0] != 6 {
            e.pending = None;
        }
        e.note = if p.is_some_and(|v| v.len() == 4) {
            "OBC accepted control"
        } else {
            "Control unconfirmed; check status"
        }
        .into();
        if c.payload[0] == 6 {
            read_commission(sim);
        } else {
            read(sim);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::State;

    fn press(st: &mut State, code: KeyCode) {
        st.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn type_value(st: &mut State, text: &str) {
        for c in text.chars() {
            press(st, KeyCode::Char(c));
        }
    }

    #[test]
    fn commission_warnings_preserve_the_primary_error() {
        let mut experiment = Experiment::default();
        let mut report = [0; 32];
        report[..8].copy_from_slice(&[6, 1, 3, 5, 15, 13, 0, 6]);
        report[26] = 4;
        experiment.report = Some((report, 0.0));
        let lines = experiment.status(0.0);
        assert!(lines[1].contains("HOME limit not confirmed"));
        assert_eq!(lines[2], "MOTOR OFF unconfirmed");
        report[26] = 8;
        experiment.report = Some((report, 0.0));
        assert!(experiment.status(0.0)[2].contains("M1 may still be moving"));
    }

    #[test]
    fn commission_status_shows_both_initializations_and_stroke_directions() {
        let mut experiment = Experiment::default();
        for (phase, description) in [
            (10, "MOTOR ON, init M1, check HOME/MAX (≤5 s)"),
            (11, "Burn wire 1 · 30 s"),
            (12, "Switch off burn wire 1"),
            (13, "After burn · MOTOR ON, init M1, check HOME/MAX (≤5 s)"),
            (14, "CCW (-Z) to MAX · 1000 steps / 100 s"),
            (15, "CW (+Z) to HOME (MIN) · 1000 steps / 100 s"),
        ] {
            let mut report = [0; 32];
            report[..8].copy_from_slice(&[6, 1, 3, 1, phase, 0, 0, 6]);
            experiment.report = Some((report, 0.0));
            assert!(experiment.status(0.0)[0].contains(description));
        }
    }

    #[test]
    fn commission_requires_live_status_and_uses_the_obc_token() {
        let mut st = State::new();
        press(&mut st, KeyCode::Right);
        assert_eq!(st.system_page, crate::app::SystemPage::Commission);
        press(&mut st, KeyCode::Enter);
        assert!(st.sim.experiment.commission_confirm.is_none());
        let mut status = vec![0; 32];
        status[..3].copy_from_slice(&[6, 1, 3]);
        let query = wire(1, status.clone());
        assert!(matches(&query));
        status[22..26].copy_from_slice(&1234u32.to_le_bytes());
        receive(&mut st.sim, &query, Some(&status));
        let token = start_token(&st.sim.experiment, st.sim.t).unwrap();
        assert_eq!(token, 1234);
        assert_eq!(start_token(&st.sim.experiment, st.sim.t + 6.), None);
        for op in [1, 2] {
            let cmd = control(6, op, token);
            assert!(matches(&cmd) && cmd.implemented_in_v12());
            assert_eq!(cmd.payload, [6, 1, op, 0, 0xd2, 4, 0, 0]);
        }
        status[3..8].copy_from_slice(&[5, 14, 11, 0, 6]);
        receive(&mut st.sim, &query, Some(&status));
        assert!(st.sim.experiment.status(st.sim.t)[1].contains("HOME active for 5 s"));
        status[3] = 1;
        receive(&mut st.sim, &query, Some(&status));
        assert_eq!(start_token(&st.sim.experiment, st.sim.t), None);
    }

    #[test]
    fn switching_columns_keeps_start_and_stop_on_the_same_action() {
        let mut e = Experiment::default();
        for row in [2, 3] {
            e.row = row;
            e.select_column(1);
            assert_eq!(e.row, row + 1);
            e.select_column(0);
            assert_eq!(e.row, row);
        }
        e.select_column(1);
        e.row = 2; // Collect dwell
        e.select_column(0);
        assert_eq!(e.row, 1);
    }

    #[test]
    fn position_dialog_validates_then_saves_all_axes_and_cancels_edits() {
        let mut st = State::new();
        press(&mut st, KeyCode::Right);
        press(&mut st, KeyCode::Right);
        press(&mut st, KeyCode::Enter);
        type_value(&mut st, "-1.2");
        press(&mut st, KeyCode::Tab);
        type_value(&mut st, "30");
        press(&mut st, KeyCode::Right);
        type_value(&mut st, "35.125");
        press(&mut st, KeyCode::Enter);
        let Some(FieldEdit::Position(editor)) = &st.sim.experiment.edit else {
            panic!("expected open position editor");
        };
        assert_eq!(editor.axis, 1);
        assert!(editor.error.is_some());
        assert_eq!(st.sim.experiment.starts, None);
        type_value(&mut st, "29.9");
        press(&mut st, KeyCode::Enter);
        assert!(st.sim.experiment.edit.is_none());
        assert_eq!(st.sim.experiment.starts, Some([-1200, 29900, 35125]));
        press(&mut st, KeyCode::Enter);
        let Some(FieldEdit::Position(editor)) = &st.sim.experiment.edit else {
            panic!("expected saved coordinates");
        };
        assert_eq!(editor.values, ["-1.2", "29.9", "35.125"]);
        type_value(&mut st, "0");
        press(&mut st, KeyCode::Esc);
        assert_eq!(st.sim.experiment.starts, Some([-1200, 29900, 35125]));
    }

    #[test]
    fn ending_positions_are_independent_and_collect_start_is_read_only() {
        let mut st = State::new();
        press(&mut st, KeyCode::Right);
        press(&mut st, KeyCode::Right);
        press(&mut st, KeyCode::Down);
        for z in ["2", "26.285"] {
            press(&mut st, KeyCode::Enter);
            type_value(&mut st, "0");
            press(&mut st, KeyCode::Tab);
            type_value(&mut st, "-1");
            press(&mut st, KeyCode::Tab);
            type_value(&mut st, z);
            press(&mut st, KeyCode::Enter);
            press(&mut st, KeyCode::Char('>'));
        }
        assert_eq!(
            st.sim.experiment.ends,
            [Some([0, -1000, 2000]), Some([0, -1000, 26285])]
        );
        press(&mut st, KeyCode::Char('>'));
        press(&mut st, KeyCode::Up);
        press(&mut st, KeyCode::Enter);
        assert!(st.sim.experiment.edit.is_none());
        assert!(st.sim.experiment.note.contains("last completed Delivery"));
    }

    #[test]
    fn nozzle_range_and_precision_on_delivery_wire() {
        let mut e = Experiment {
            ends: [Some([0, 0, -5000]), None],
            ..Default::default()
        };
        for (z, steps, lev_z) in [(42435, 0, 424i16), (34360, 340, 344), (26285, 680, 263)] {
            e.starts = Some([11025, -1550, z]);
            let p = e.plan((0, 2, 10), 1).unwrap();
            assert_eq!(u16::from_le_bytes([p[16], p[17]]), steps);
            assert_eq!(i16::from_le_bytes([p[8], p[9]]), lev_z);
            assert_eq!(&p[4..8], &[110, 0, 240, 255]);
        }
        for z in [26284, 42436] {
            e.starts = Some([0, 0, z]);
            assert!(e.plan((0, 2, 10), 1).is_err());
        }
        let mut dialog = NumberEditor::new(["0".into(), "0".into(), "42.436".into()]);
        assert!(dialog.position(true).is_none());
        assert_eq!(dialog.axis, 2);
        assert!(dialog.position(false).is_some());
    }

    #[test]
    fn collect_time_dialog_keeps_zero_and_reports_invalid_input_in_place() {
        let mut st = State::new();
        press(&mut st, KeyCode::Left);
        for _ in 0..2 {
            press(&mut st, KeyCode::Down);
        }
        press(&mut st, KeyCode::Enter);
        type_value(&mut st, "2.5");
        press(&mut st, KeyCode::Enter);
        let Some(FieldEdit::Value(editor)) = &st.sim.experiment.edit else {
            panic!("expected time dialog");
        };
        assert!(editor.error.is_some());
        assert_eq!(st.sim.experiment.dwell, None);
        type_value(&mut st, "0");
        press(&mut st, KeyCode::Enter);
        assert_eq!(st.sim.experiment.dwell, Some(0));
        press(&mut st, KeyCode::Enter);
        let Some(FieldEdit::Value(editor)) = &st.sim.experiment.edit else {
            panic!("expected saved time");
        };
        assert_eq!(editor.values, ["0"]);
        type_value(&mut st, "250");
        press(&mut st, KeyCode::Enter);
        assert_eq!(st.sim.experiment.dwell, Some(250));
    }

    #[test]
    fn collect_time_requires_explicit_zero_for_unlimited() {
        let mut e = Experiment {
            column: 1,
            row: 2,
            ..Default::default()
        };
        assert!(e.save_field("").is_err());
        assert_eq!(e.dwell, None);
        e.save_field("0").unwrap();
        assert_eq!(e.dwell, Some(0));
        e.save_field("86400000").unwrap();
        assert!(e.save_field("86400001").is_err());
        assert_eq!(e.dwell, Some(86_400_000));
    }

    #[test]
    fn collect_uses_delivery_readback_and_end_z_for_motor() {
        let mut e = Experiment {
            column: 1,
            ..Default::default()
        };
        e.ends[1] = Some([2000, -3000, 34360]);
        e.dwell = Some(750);
        assert!(e.plan((1, 50, 10), 17).is_err());
        let mut report = [0; 32];
        report[6] = 1;
        report[16..22].copy_from_slice(&[0xf6, 0xff, 5, 0, 0, 0]);
        e.report = Some((report, 1.));
        let p = e.plan((1, 50, 10), 17).unwrap();
        assert_eq!(p.len(), 32);
        assert_eq!(&p[..10], &[4, 1, 1, 1, 0xf6, 0xff, 5, 0, 0, 0]);
        assert_eq!(&p[16..22], &[84, 1, 50, 0, 10, 0]);
        assert_eq!(get32(&p, 22), 750);
        assert_eq!(get32(&p, 26), 17);
    }
}
