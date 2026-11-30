use super::*;
fn yn(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "YES",
        Some(false) => "NO",
        None => "n/a",
    }
}
pub fn draw(f: &mut Frame, st: &State, area: Rect) {
    let cols =
        Layout::horizontal([Constraint::Percentage(56), Constraint::Percentage(44)]).split(area);
    let rows =
        Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).split(cols[0]);
    for (i, area) in rows.iter().enumerate() {
        let c = &st.sim.exp.flows.channels[i];
        let sample = c.current(st.sim.t);
        let heading =
            |s: &str| Line::styled(format!("─ {s}"), Style::default().fg(Color::DarkGray));
        let mut lines = vec![
            heading("Sensor"),
            Line::raw(format!("Address: 0x{:02X} | {}", 10 + i, c.health)),
            Line::raw(format!(
                "Enabled: desired {} / applied {}",
                yn(c.desired),
                yn(c.applied)
            )),
            Line::raw(format!(
                "MCU state: {} | configured {}",
                c.state,
                yn(c.configured)
            )),
            Line::raw(format!(
                "Calibration: {} | desired {}",
                c.mode, c.desired_mode
            )),
            Line::raw(format!(
                "Product: {}",
                c.product.as_deref().unwrap_or("n/a")
            )),
            heading("Measurement"),
        ];
        if let Some(s) = sample {
            lines.extend([
                Line::raw(format!("{:<13}{:.3} uL/min", "Flow:", s.flow)),
                Line::raw(format!("{:<13}{:.2} °C", "Temperature:", s.temp)),
                Line::raw(format!(
                    "Sample: {} | age {:.0} ms",
                    s.sequence,
                    s.age_ms as f64 + (st.sim.t - s.seen).max(0.0) * 1000.0
                )),
            ]);
        } else if let Some((flow, temp)) = c.reported {
            lines.push(Line::raw(format!("{:<13}{}", "Flow:", flow.map_or("n/a".into(), |v| format!("{v} uL/min")))));
            lines.push(Line::raw(format!("{:<13}{}", "Temperature:", temp.map_or("n/a".into(), |v| format!("{:.2} °C", v as f32 / 100.0)))));
            lines.push(Line::raw("Source: sen_stat flow"));
        } else {
            lines.extend([
                Line::raw(format!("{:<13}n/a", "Flow:")),
                Line::raw(format!("{:<13}n/a", "Temperature:")),
                Line::raw("No current valid sample"),
            ]);
        }
        let flags = c
            .flags
            .filter(|(_, seq)| sample.is_some_and(|s| s.sequence == *seq));
        if let Some((flags, _)) = flags {
            lines.push(Line::raw(format!("Flags: 0x{flags:04X} | {}", c.medium)));
            lines.push(Line::styled(
                format!(
                    "Air in line: {} | high flow: {} | smoothing: {}",
                    flags & 1 != 0,
                    flags & 2 != 0,
                    flags & 32 != 0
                ),
                Style::default().fg(if flags & 3 != 0 {
                    Color::Yellow
                } else {
                    Color::White
                }),
            ));
        } else {
            lines.push(Line::raw("Flags / liquid: n/a (Read cached sample)"));
        }
        lines.extend([
            Line::raw(format!(
                "Error: {} | total {}",
                c.error.map_or("n/a".into(), |e| e.to_string()),
                c.errors.map_or("n/a".into(), |e| e.to_string())
            )),
            Line::raw(c.message.clone()),
        ]);
        panel(
            f,
            *area,
            &format!("EXP FLOW SENSOR {i}"),
            STATUS_COLOR,
            lines,
        );
    }
    controls::draw_flow(f, st, cols[1]);
}
