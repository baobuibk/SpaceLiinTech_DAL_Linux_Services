use super::*;

pub(super) fn draw(f: &mut Frame, st: &State, area: Rect) {
    let rows = Layout::vertical([Constraint::Ratio(1, 2); 2]).split(area);
    for (i, row) in rows.iter().enumerate() {
        let cols = Layout::horizontal([Constraint::Percentage(48), Constraint::Percentage(52)])
            .split(*row);
        let exp = &st.sim.exp;
        let camera = &exp.camera[i];
        let mut lines = vec![Line::raw(format!("Camera {i} / IR LED {i}"))];
        let sim = st.sim.live.mode == crate::link::Mode::Sim;
        let phase = if sim {
            camera.pi_status.as_ref().map(|s| s.phase)
        } else {
            camera.profile_state
        };
        if let Some(value) = phase {
            let name = ["Idle", "Starting", "Waiting for sample", "Running", "Fault"]
                [(value & 7) as usize];
            let reason = crate::proto::ir_profile_reason(value);
            lines.push(Line::from(txt(
                format!("State  {name}    Reason  {reason}"),
                match value & 7 {
                    4 => Color::Red,
                    1 | 2 => Color::Magenta,
                    _ => Color::LightBlue,
                },
            )));
        } else {
            lines.push(Line::from(txt(
                if exp.ir_status_seen[i] {
                    "State  Unavailable"
                } else {
                    "State  Waiting for EXP"
                },
                Color::Magenta,
            )));
        }
        let active = phase.is_some_and(|v| matches!(v & 7, 1..=3));
        let measured = if sim {
            camera.pi_status.as_ref().and_then(|p| p.reference)
        } else {
            camera.profile_sample.map(|(_,_,temp)| temp)
        };
        let feedback = match (active, measured) {
            (true, Some(value)) => format!("{:.2} °C", f64::from(value)/100.0),
            (true, None) => "Waiting for sample".into(),
            (false, _) => "—".into(),
        };
        lines.push(Line::raw(format!("Feedback temperature  {feedback}")));
        if exp.ir_status_seen[i] || sim {
            lines.push(Line::raw(format!("LED duty  {}%", exp.ir_actual_duty[i])));
        }
        if let Some(p) = camera.pi_status.as_ref().filter(|p| p.point_feedback) {
            lines.extend([
                Line::raw(format!("Feedback point  ({}, {})", p.x, p.y)),
                Line::raw(format!(
                    "Target  {:.2} °C    Cutoff  {:.2} °C",
                    p.target_centi as f32 / 100.,
                    p.cutoff_centi as f32 / 100.
                )),
                Line::raw(format!("Max duty  {}%    Rise  {}%/s", p.max_duty, p.slew)),
                Line::raw(format!("Feedback timeout  {} ms", p.timeout_ms)),
                Line::raw(format!(
                    "Kp  {:.3}    Ki  {:.3}",
                    p.kp as f32 / 1000.,
                    p.ki as f32 / 1000.
                )),
            ]);
        } else {
            lines.push(Line::from(txt(
                "Applied config  Waiting for profile",
                Color::Magenta,
            )));
        }
        f.render_widget(
            Paragraph::new(lines).block(
                Block::bordered()
                    .border_style(Style::default().fg(Color::LightBlue))
                    .title(format!("IR PROFILE {} STATUS", i + 1)),
            ),
            cols[0],
        );
        controls::draw_profile(f, st, cols[1], i);
    }
}
