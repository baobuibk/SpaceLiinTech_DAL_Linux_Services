use super::*;

pub fn draw(f: &mut Frame, st: &State, area: Rect) {
    let cols =
        Layout::horizontal([Constraint::Percentage(52), Constraint::Percentage(48)]).split(area);
    let d = &st.sim.exp.dose;
    let heading = |text: &'static str| Line::styled(text, Style::default().fg(Color::DarkGray));
    let mut lines = vec![heading("Hardware")];
    if let Some(a) = d.actual {
        let pump = |n| {
            if n == 0 {
                "U11".into()
            } else {
                format!("U15 ch{n}")
            }
        };
        lines.extend([
            Line::from(format!("Valve 1: V{}   Valve 2: V{}", a[0] + 1, a[1] + 1)),
            Line::from(format!(
                "Water pump: {}   Air pump: {}",
                pump(a[2]),
                pump(a[3])
            )),
            Line::from(format!("Pump 4 (air pump): {}",
                if a[12] < 0 { "not reported".into() } else { pump(a[12]) })),
            Line::from(format!("Flow sensor: {}", a[4] + 1)),
            heading("Process parameters"),
            Line::from(format!("Vprime: {} uL   Vdrop: {} uL", a[7], a[8])),
            Line::from(format!("Inter-step delay: {} ms", a[11])),
            Line::from(format!("Delivery time: {} ms", a[9])),
            Line::from(format!("Timeout (each step): {} ms", a[10])),
        ]);
    } else {
        lines.push(Line::from("Applied configuration: not read"));
    }
    lines.push(heading("Run"));
    if let Some(s) = &d.status {
        for (i, state) in s.steps.iter().enumerate() {
            let color = match state.as_str() {
                "DONE" => Color::LightBlue,
                "RUNNING" => Color::Green,
                "ERROR" => Color::Red,
                "STOPPED" => Color::Yellow,
                _ => Color::Magenta,
            };
            lines.push(Line::styled(
                format!("B{}: {}", i + 1, state),
                Style::default().fg(color),
            ));
        }
        lines.extend([
            Line::styled(
                format!(
                    "Current step: B{} - {}",
                    s.step,
                    match s.step {
                        1 => "Primer",
                        2 => "Dose",
                        3 => "Delivery",
                        _ => "None",
                    }
                ),
                Style::default().fg(if s.busy {
                    Color::Green
                } else {
                    Color::LightBlue
                }),
            ),
            Line::from(format!(
                "Run {} | {}",
                s.id,
                match s.state.as_str() {
                    "RUNNING" if s.step == 1 && !s.measuring => "Waiting for water",
                    "RUNNING" if s.step == 1 => "Measuring Vprime",
                    "RUNNING" if s.step == 2 => "Measuring Vdrop",
                    "RUNNING" if s.step == 3 => "Delivery timer - P2 ON",
                    "CLOSE_1" => "Closing V1",
                    "CLOSE_2" => "Closing V2",
                    "OPEN_1" if s.step == 3 => "Closing V1",
                    "OPEN_2" if s.step == 3 => "Closing V2",
                    "STEP_DELAY" => "Waiting between steps",
                    other => other,
                }
            )),
            Line::from(format!(
                "{} | next: B{}",
                if s.busy {
                    "Running / shutting down"
                } else {
                    "Waiting for user"
                },
                s.next
            )),
            Line::styled(
                format!("Error: {}", s.error),
                Style::default().fg(if s.error == "NONE" {
                    Color::LightBlue
                } else {
                    Color::Red
                }),
            ),
            Line::from(format!(
                "Elapsed: {} ms | Volume: {:.3} uL",
                s.elapsed_ms, s.volume_ul
            )),
            Line::from(format!("Flow: {:.3} uL/min | valid {}", s.flow, s.valid)),
            Line::from(format!("Liquid / air: {}", s.medium)),
        ]);
    } else {
        lines.push(Line::from("MCU state: not read"));
    }
    lines.extend([
        Line::from(""),
        Line::from(if d.matches_actual() {
            "Draft matches applied configuration"
        } else {
            "Draft changed / configuration unverified"
        }),
        Line::from("Apply → Run all steps or start each step manually"),
        Line::from("B1: detect water → measure Vprime → P1 OFF → close V1/V2."),
        Line::from("B2: measure Vdrop → P1 OFF → V1/V2 closed."),
        Line::from("B3: V1 and V2 closed → P2 timer."),
        Line::from("STOP / failure resets order to B1."),
        Line::from(d.message.as_str()),
    ]);
    f.render_widget(
        Paragraph::new(lines)
            .style(Style::default().fg(Color::White))
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .title(" DELIVERY — MCU STATUS ")
                    .border_style(Style::default().fg(Color::LightBlue))
                    .borders(Borders::ALL),
            ),
        cols[0],
    );
    controls::draw_dose(f, st, cols[1]);
}
