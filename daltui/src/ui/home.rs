//! SYSTEM tab: housekeeping, power, self-test and subsystem cards.

use super::*;
use crate::sim::Sim;
use crate::system_experiment::{FieldEdit, NumberEditor, AXES, COLLECT_TIME_LABEL, POSITION_LABELS};

pub fn draw(f: &mut Frame, st: &State, area: Rect) {
    let [tabs,area]=Layout::vertical([Constraint::Length(1),Constraint::Min(1)]).areas(area);
    f.render_widget(Tabs::new(["Overview","Commission","Experiment"]).select(st.system_page as usize)
        .highlight_style(control_focus_style()),tabs);
    if st.system_page == SystemPage::Commission {
        let e = &st.sim.experiment;
        let [status, controls] = Layout::vertical([Constraint::Length(6), Constraint::Min(1)]).areas(area);
        let lines = e.status(st.sim.t).into_iter().map(Line::raw).collect::<Vec<_>>();
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false })
            .block(panel_frame("SYSTEM status", STATUS_COLOR)), status);
        let mut lines = vec![
            Line::raw("  1   Turn MOTOR ON, initialize M1, verify HOME/MAX (up to 5 s)"),
            Line::raw("  2   Burn wire 1 for 30 s, then switch it off"),
            Line::raw("  3   Repeat step 1, then move CCW (-Z) to MAX · up to 100 s"),
            Line::raw("  4   Move CW (+Z) to MIN (HOME) · up to 100 s"),
            Line::raw(""),
            Line::raw("  1000 steps per stroke. Return to MIN even if MAX stays active."),
            Line::raw("  CAN monitors M1. UART carries commands, including STOP."),
            Line::raw(""),
        ];
        for (i, label) in ["Start RBA commissioning", "Stop", "Read status"].iter().enumerate() {
            lines.push(if i == e.commission_row {
                Line::styled(format!("▶ {label}"), control_focus_style())
            } else {
                Line::raw(format!("  {label}"))
            });
        }
        if e.commission_confirm.is_some() {
            lines.push(Line::styled("  Fire burn wire 1 and move M1?  Y to confirm  ·  Esc to cancel", Style::default().fg(Color::Yellow)));
        } else if st.sim.live.link.is_none() {
            lines.push(Line::raw("  Connect to the OBC to commission M1."));
        }
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false })
            .block(panel_frame("RBA commissioning", control_color(true))), controls);
        return;
    }
    if st.system_page == SystemPage::Experiment {
        let e=&st.sim.experiment;
        let [status,controls]=Layout::vertical([Constraint::Length(5),Constraint::Min(1)]).areas(area);
        panel(f,status,"Experiment status",STATUS_COLOR,e.status(st.sim.t).into_iter().map(Line::raw).collect());
        let cols: [Rect;2]=Layout::horizontal([Constraint::Ratio(1,2);2]).areas(controls);
        for (col,title) in ["Delivery Experiment","Collect Experiment"].into_iter().enumerate() {
            let mut lines=Vec::new();
            for (idx,label) in e.fields(col).into_iter().enumerate() {
                if e.column==col && idx==e.row {
                    lines.push(Line::styled(format!("▶ {label}"),control_focus_style()));
                } else { lines.push(Line::raw(format!("  {label}"))); }
            }
            if e.column == col && e.confirm {
                lines.push(Line::raw("Enter: confirm Start  ·  Esc: cancel"));
            }
            let panel = Paragraph::new(lines)
                .block(panel_frame(title, control_color(e.column == col)))
                .wrap(Wrap { trim: false });
            f.render_widget(panel, cols[col]);
        }
        if let Some(edit) = &e.edit {
            let experiment = if e.column == 0 { "Delivery" } else { "Collect" };
            match edit {
                FieldEdit::Position(editor) => draw_number_fields(
                    f, area, &format!("{experiment} · {}", POSITION_LABELS[e.row]),
                    if e.row == e.column { ["X", "Y", "Z: 26.285–42.435"] } else { AXES }, editor,
                ),
                FieldEdit::Value(editor) => draw_number_fields(
                    f, area, COLLECT_TIME_LABEL, ["Time (ms)"], editor,
                ),
            }
        }
        return;
    }
    let live = &st.sim.live;
    let extra_note = live.self_test_summary.is_some() && !live.self_test_note.is_empty();
    let split = Layout::vertical([
        Constraint::Length(6),
        Constraint::Length(3),
        Constraint::Length(if live.self_test_summary.is_some() { 8 + u16::from(extra_note) } else { 4 }),
        Constraint::Min(0),
    ]).split(area);
    housekeeping(f, st, split[0]);

    let [power_status, power_control] = system_columns(split[1]);
    let power = if live.power_supply_note.is_empty() {
        "All 13 rails (OBC, EXP, PDU) · No request yet"
    } else {
        &live.power_supply_note
    };
    let tone = if power.starts_with("13/13") { Color::Green }
        else if power.starts_with("Power unconfirmed") { Color::Yellow }
        else { Color::White };
    panel(f, power_status, "Power Supply Status", STATUS_COLOR, vec![Line::from(txt(power.to_owned(), tone))]);
    framed_panel(f, power_control, "Power Supply Control", control_color(st.home_sel == 2),
        vec![system_button(st, 2, "Power Supply [ON]")]);

    let [test_status, test_control] = system_columns(split[2]);
    self_test_status(f, st, test_status);
    framed_panel(f, test_control, "Self-test Control", control_color(matches!(st.home_sel, 3 | 4)),
        vec![system_button(st, 3, "Run self-test [RUN]"), system_button(st, 4,
            if live.mode == crate::link::Mode::Rs422 { "Result CSV [Data transfer]" } else { "Read status [RUN]" })]);
    let area = split[3];
    let rects = if area.width >= 96 {
        system_thirds(area)
    } else {
        Layout::vertical([Constraint::Ratio(1, 3); 3]).areas(area)
    };
    for (i, sub) in Sub::ALL.into_iter().enumerate() {
        card(f, st, sub, rects[i]);
    }
}

fn draw_number_fields<const N: usize>(
    f: &mut Frame,
    area: Rect,
    title: &str,
    labels: [&str; N],
    editor: &NumberEditor<N>,
) {
    let width = area.width.min(62);
    let height = area.height.min(8);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let block = Block::bordered()
        .title(format!(" {title} "))
        .border_style(Style::default().fg(Color::Green))
        .padding(Padding::horizontal(1));
    let inner = block.inner(rect);
    f.render_widget(Clear, rect);
    f.render_widget(block, rect);
    let [fields, message, keys] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let cells: [Rect; N] = Layout::horizontal([Constraint::Ratio(1, N as u32); N]).areas(fields);
    for (i, cell) in cells.into_iter().enumerate() {
        let focused = i == editor.axis;
        let border = if focused {
            control_focus_style()
        } else {
            dim()
        };
        let value = if focused {
            format!("{}▏", editor.values[i])
        } else {
            editor.values[i].clone()
        };
        let field = Block::bordered().title(labels[i]).border_style(border);
        f.render_widget(Paragraph::new(value).centered().block(field), cell);
    }
    if let Some(error) = &editor.error {
        f.render_widget(
            Paragraph::new(error.as_str()).style(Style::default().fg(Color::Yellow)),
            message,
        );
    }
    f.render_widget(
        Paragraph::new(if N > 1 {
            "←/→ or Tab: axis   Enter: save   Esc: cancel"
        } else {
            "Enter: save   Esc: cancel"
        }),
        keys,
    );
}

fn system_thirds(area: Rect) -> [Rect; 3] {
    Layout::horizontal([Constraint::Ratio(1, 3); 3]).areas(area)
}

fn system_columns(area: Rect) -> [Rect; 2] {
    let [first, second, control] = system_thirds(area);
    [first.union(second), control]
}

fn system_button(st: &State, row: usize, label: &str) -> Line<'static> {
    if st.home_sel == row {
        Line::styled(format!("▶ {label}"), control_focus_style())
    } else {
        Line::styled(format!("  {label}"), Style::default().fg(Color::Green))
    }
}

fn self_test_status(f: &mut Frame, st: &State, area: Rect) {
    let live = &st.sim.live;
    let mut lines = Vec::new();
    if !live.self_test_note.is_empty() {
        lines.push(Line::from(txt(live.self_test_note.clone(), Color::Yellow)));
    }
    if let Some(p) = &live.self_test_summary {
        let field = |bytes: &[u8]| String::from_utf8_lossy(bytes.split(|&b| b == 0).next().unwrap_or_default()).into_owned();
        let states = ["IDLE","RUN","PASS","FAIL","INCOMPLETE"];
        let csv = ["none","writing","saved","write failed"];
        let state_color = match p[1] {
            1 => Color::Magenta, 2 => Color::Indexed(153), 3 => Color::Red,
            4 => Color::Yellow, _ => Color::White,
        };
        lines.push(Line::from(vec![
            txt(states[p[1] as usize].to_owned(), state_color),
            Span::raw(format!("  {} {}", ["","OBC","EXP","PDU"][p[2] as usize], field(&p[69..89]))),
        ]));
        lines.push(Line::raw(format!("CSV  {} {}", field(&p[48..68]), csv[p[68] as usize])));
        lines.push(Line::raw("Board  Done   OK Fail Miss Block Unsup"));
        for (board, r) in ["OBC","EXP","PDU"].iter().zip(p[12..36].chunks_exact(8)) {
            lines.push(Line::raw(format!("{board}   {:>2}/{:<2}  {:>2} {:>4} {:>4} {:>5} {:>5}",
                r[1], r[0], r[2], r[3], r[4], r[5], r[6])));
        }
    } else if lines.is_empty() {
        lines.push(Line::raw("No self-test status received"));
    }
    framed_panel(f, area, "Self-test Status", STATUS_COLOR, lines);
}

fn housekeeping(f: &mut Frame, st: &State, area: Rect) {
    let l = &st.sim.live;
    let live = l.mode != crate::link::Mode::Sim;
    let [status_area, control_area] = system_columns(area);
    let mode = if l.control_only {
        "CONTROL ONLY".to_owned()
    } else if l.auto {
        format!("AUTO · every {:.1} s", l.poll_every)
    } else {
        "MANUAL · update on request".to_owned()
    };
    let status = if l.control_only && live {
        txt("operator commands only".to_string(), Color::DarkGray)
    } else if !live {
        txt("simulator: no flight link".to_string(), Color::DarkGray)
    } else if let Some(r) = &l.round {
        txt(
            format!("waiting for replies {}/{}", r.done, r.sent),
            Color::Yellow,
        )
    } else if l.update_req {
        txt("queued, waiting for the link".to_string(), Color::Yellow)
    } else if let Some(u) = &l.last_update {
        let c = if u.ok == u.sent {
            Color::Green
        } else {
            Color::Yellow
        };
        txt(
            format!(
                "last {}  {}/{} replies OK  {} ms",
                hms(u.clock),
                u.ok,
                u.sent,
                u.ms
            ),
            c,
        )
    } else {
        txt("no update yet".to_string(), Color::DarkGray)
    };
    panel(f, status_area, "Housekeeping Status", STATUS_COLOR,
        vec![Line::raw(mode), Line::from(status), Line::raw(format!("Boot: {}   HK writes: {}", st.sim.obc.boot_medium, st.sim.obc.hk_storage.status)),
             Line::raw(format!("HK folder: {}", st.sim.obc.hk_storage.folder))]);
    let mode_control = system_button(st, 0, if l.auto { "Mode [AUTO]" } else { "Mode [MANUAL]" });
    let update = if !live || l.auto || l.control_only {
        Line::styled(if st.home_sel == 1 { "▶ UPDATE" } else { "  UPDATE" }, dim())
    } else {
        system_button(st, 1, "UPDATE")
    };
    framed_panel(f, control_area, "Housekeeping Control", control_color(st.home_sel < 2),
        vec![mode_control, update]);
}

fn card(f: &mut Frame, st: &State, sub: Sub, area: Rect) {
    let color = STATUS_COLOR;
    let s = &st.sim;
    let block = Block::bordered()
        .border_style(Style::default().fg(color))
        .title(Span::styled(
            format!(" {} ", sub.name()),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ))
        .title(Line::from(health_span(health(st, sub))).right_aligned());
    let lines = match sub {
        Sub::Obc => obc(s),
        Sub::Exp => exp(s),
        Sub::Pdu => pdu(s),
    };
    f.render_widget(Paragraph::new(status_lines(lines)).block(block), area);
}

fn sw(label: &str, on: bool) -> Vec<Span<'static>> {
    vec![
        txt(format!("{label} "), Color::Gray),
        onoff(on),
        txt("  ", Color::Gray),
    ]
}

fn join(parts: Vec<Vec<Span<'static>>>) -> Vec<Span<'static>> {
    parts.into_iter().flatten().collect()
}

fn obc(s: &Sim) -> Vec<Line<'static>> {
    let o = &s.obc;
    let hot = o.ntc.iter().cloned().fold(0.0, f32::max);
    let usb = o.usb.iter().filter(|&&b| b).count();
    let mipi = o.mipi.iter().filter(|&&b| b).count();
    vec![
        kv(
            "RS-422",
            9,
            vec![
                if o.rs422_up {
                    txt("UP", Color::Green)
                } else {
                    txt("DOWN", Color::Red)
                },
                txt(format!("  rx {}", cnt(o.rx_frames)), Color::DarkGray),
            ],
        ),
        kv1("Uptime", 9, fmt_uptime(o.uptime), Color::White),
        kv1("Boots", 9, o.boot_count.map_or_else(|| "n/a".into(), |n| n.to_string()), Color::White),
        bar_line("CPU", o.cpu_pct, 12, ""),
        bar_line("Memory", o.mem_pct, 12, ""),
        Line::raw(""),
        kv1(
            "Onboard",
            9,
            format!("{:.1} °C", o.temp_onboard),
            temp_color(o.temp_onboard, 50.0, 70.0),
        ),
        kv1(
            "NTC max",
            9,
            format!("{hot:.1} °C"),
            temp_color(hot, 50.0, 70.0),
        ),
        kv1(
            "BME",
            9,
            format!(
                "{:.1} °C {:.0} hPa {:.0}%",
                o.bme_t,
                o.bme_p_pa as f32 / 100.0,
                o.bme_rh
            ),
            Color::White,
        ),
        Line::raw(""),
        kv1(
            "Power",
            9,
            format!("{:.2} W", rails_total(&o.u6) + rails_total(&o.u2)),
            Color::White,
        ),
        Line::from(join(vec![
            vec![Span::raw(" ")],
            sw("5V_AI", o.ai_efuse),
            sw("FPGA", o.fpga_efuse),
        ])),
        kv1(
            "Cameras",
            9,
            format!("USB {usb}/4  MIPI {mipi}/2  LED {}%", o.led_pwm),
            Color::White,
        ),
    ]
}

fn exp(s: &Sim) -> Vec<Line<'static>> {
    let e = &s.exp;
    let hot = e.ntc.iter().cloned().fold(0.0, f32::max);
    let mut l = vec![
        kv(
            "Link",
            9,
            vec![
                if e.link {
                    txt("ONLINE", Color::Green)
                } else {
                    txt("LOST", Color::Red)
                },
                txt(format!("  CAN node {}", e.node), Color::DarkGray),
            ],
        ),
        kv1(
            "Age",
            9,
            format!("{:.1} s", e.age),
            if e.age > 5.0 {
                Color::Red
            } else {
                Color::White
            },
        ),
        kv1("Uptime", 9, fmt_uptime(e.uptime), Color::White),
        kv1(
            "Faults",
            9,
            if e.faults.is_empty() {
                "none".into()
            } else {
                e.faults.join(" ")
            },
            if e.faults.is_empty() {
                Color::Green
            } else {
                Color::Red
            },
        ),
        Line::raw(""),
        Line::from(join(vec![
            vec![Span::raw(" ")],
            sw("SLN/HD", e.sln),
            sw("MOTOR", e.motor),
            sw("12V", e.exp12v),
        ])),
        kv1(
            "Power",
            9,
            format!("{:.2} W", rails_total(&e.pac)),
            Color::White,
        ),
        Line::raw(""),
        kv1(
            "NTC max",
            9,
            format!("{hot:.1} °C"),
            temp_color(hot, 45.0, 60.0),
        ),
        kv1(
            "Heaters",
            9,
            format!(
                "{} {} {} {} %",
                e.heater[0], e.heater[1], e.heater[2], e.heater[3]
            ),
            Color::White,
        ),
        kv1(
            "Pumps",
            9,
            format!(
                "U11 {}  U15 {}",
                if e.u11.en { "ON" } else { "off" },
                if e.u15.en { "ON" } else { "off" }
            ),
            Color::White,
        ),
        kv1(
            "Flow",
            9,
            format!(
                "{} / {}",
                nv(e.flow[0], 2, "mL/min"),
                nv(e.flow[1], 2, "mL/min")
            ),
            Color::White,
        ),
        kv1(
            "Motors",
            9,
            format!(
                "{:.0} / {:.0} st{}",
                e.motors[0].pos,
                e.motors[1].pos,
                if e.motors.iter().any(|m| m.running) {
                    "  RUN"
                } else {
                    ""
                }
            ),
            Color::White,
        ),
    ];
    if e.burn_left > 0.0 {
        l.push(kv1("Burn", 9, "FIRING", Color::Red));
    }
    l
}

fn pdu(s: &Sim) -> Vec<Line<'static>> {
    let d = &s.pdu;
    let mode = ["NORMAL", "MANUAL", "WARNING", "ERROR"][d.mode.min(3)];
    let mode_c = [Color::Green, Color::Cyan, Color::Yellow, Color::Red][d.mode.min(3)];
    let mut l = vec![
        kv(
            "Link",
            9,
            vec![
                if d.online {
                    txt("ONLINE", Color::Green)
                } else {
                    txt("OFFLINE", Color::Red)
                },
                txt("  Modbus unit 1", Color::DarkGray),
            ],
        ),
        kv(
            "Mode",
            9,
            vec![Span::styled(
                mode,
                Style::default().fg(mode_c).add_modifier(Modifier::BOLD),
            )],
        ),
        kv1(
            "Temp",
            9,
            nv(d.temp, 1, "°C"),
            temp_color(d.temp, d.temp_limit as f32 - 15.0, d.temp_limit as f32),
        ),
        Line::raw(""),
        Line::from(join(vec![
            vec![Span::raw(" ")],
            sw("VOUT", d.vout_en),
            sw("TRANS", d.trans_en),
        ])),
        kv1("Setpoint", 9, format!("{} mV", d.vout_set), Color::White),
        Line::raw(""),
    ];
    for r in &d.rails {
        l.push(rail_line_c(r, 10));
    }
    l.push(Line::raw(""));
    l.push(kv1(
        "Faults",
        9,
        if d.latched { "LATCHED" } else { "none" },
        if d.latched { Color::Red } else { Color::Green },
    ));
    l.push(kv1("Last evt", 9, d.last_event.clone(), Color::White));
    l
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    #[test]
    fn system_summary_and_controls_fit_side_by_side() {
        let mut state = State::new();
        state.home_sel = 4;
        let mut summary = [0; 96];
        summary[1] = 4;
        summary[48..62].copy_from_slice(b"ST00000012.csv");
        summary[68] = 2;
        state.sim.live.self_test_summary = Some(summary);
        state.sim.live.power_supply_note = "13/13 rails confirmed ON".into();
        for width in [80, 96, 101, 120, 181] {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            terminal.draw(|f| draw(f, &state, f.area())).unwrap();
            let buffer = terminal.backend().buffer();
            let [status, control] = system_columns(buffer.area);
            let contents = |area: Rect| (0..24).map(|y|
                (area.x..area.right()).map(|x| buffer[(x,y)].symbol()).collect::<String>()
            ).collect::<Vec<_>>().join("\n");
            let left = contents(status);
            let right = contents(control);
            assert!(control.width.abs_diff(width / 3) <= 1);
            if width >= 96 {
                let pdu = buffer.content().chunks(width as usize)
                    .find(|row| row[control.x as usize..].iter().map(|cell| cell.symbol())
                          .collect::<String>().starts_with("┌ PDU "));
                assert!(pdu.is_some(), "PDU alignment at {width}");
            }
            for text in ["Housekeeping Status", "Power Supply Status", "13/13 rails confirmed ON", "Self-test Status",
                         "INCOMPLETE", "ST00000012.csv saved", "Unsup", "PDU"] {
                assert!(left.contains(text), "{width}: {text}");
            }
            for text in ["Housekeeping Control", "Mode [AUTO]", "UPDATE", "Power Supply Control", "Power Supply [ON]", "Self-test Control",
                         "Run self-test [RUN]", "▶ Read status [RUN]"] {
                assert!(right.contains(text), "{width}: {text}");
            }
        }
    }
}
