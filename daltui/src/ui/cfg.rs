//! CFG tab: data-source selection, link status and the command/response history.

use super::*;
use crate::link::Mode;

pub const ROWS: [&str; 8] = [
    "Data source",
    "Console socket",
    "RS-422 target",
    "Poll interval",
    "HK0 interval",
    "HK1 interval",
    "Reconnect",
    "Clear history",
];

pub fn draw(f: &mut Frame, st: &State, area: Rect) {
    if st.cfg_ports {
        return draw_ports(f, st, area);
    }
    let cols = Layout::horizontal([
        Constraint::Length(58.min(area.width / 2)),
        Constraint::Min(30),
    ])
    .split(area);
    let left = Layout::vertical([
        Constraint::Length(13),
        Constraint::Length(8),
        Constraint::Min(3),
    ])
    .split(cols[0]);
    draw_config(f, st, left[0]);
    draw_status(f, st, left[1]);
    draw_sources(f, st, left[2]);
    draw_history(f, st, cols[1]);
}

fn draw_ports(f: &mut Frame, _st: &State, area: Rect) {
    panel(f, area, "Flight software serial ports", Color::Blue, vec![
        Line::raw("Port administration is unavailable through ICD v1.2."),
        Line::raw("On the OBC, inspect /etc/default/dal-obc-fsw."),
        Line::raw("Press Esc or < to return to link settings."),
    ]);
}

fn draw_config(f: &mut Frame, st: &State, area: Rect) {
    let l = &st.sim.live;
    let mut lines = Vec::new();
    for (i, name) in ROWS.iter().enumerate() {
        let sel = i == st.cfg_sel;
        let editing = sel && st.cfg_edit.is_some();
        let value: Vec<Span> = match i {
            0 => Mode::ALL
                .iter()
                .flat_map(|&m| {
                    let on = m == l.mode;
                    let style = if on {
                        Style::default()
                            .bg(mode_color(m))
                            .fg(Color::Black)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        dim()
                    };
                    [
                        Span::styled(format!(" {} ", m.label()), style),
                        Span::raw(" "),
                    ]
                })
                .collect(),
            1 | 2 => {
                let v = if editing {
                    format!("{}_", st.cfg_edit.as_deref().unwrap_or(""))
                } else if i == 1 {
                    l.console_path.clone()
                } else {
                    l.rs422_path.clone()
                };
                let c = if editing { Color::Green } else { Color::Green };
                vec![txt(v, c)]
            }
            3 => vec![txt(
                if editing {
                    format!("{}_ s", st.cfg_edit.as_deref().unwrap_or(""))
                } else {
                    format!("{:.1} s [ EDIT ]", l.poll_every)
                },
                Color::Green,
            )],
            4 | 5 => {
                let value = if let Some(buf) = st.cfg_edit.as_ref().filter(|_| sel) {
                    match l.hk_intervals {
                        Some(v) => format!("{buf}_ s (current {} s)", v[i - 4]),
                        None => format!("{buf}_ s"),
                    }
                } else if let Some(intervals) = l.hk_intervals {
                    format!("{} s [ EDIT ]", intervals[i - 4])
                } else {
                    "— [ EDIT ]".into()
                };
                vec![txt(value, Color::Green)]
            }
            _ => vec![txt("press Enter", Color::DarkGray)],
        };
        let mark = if sel {
            Span::styled("▶", Style::default().fg(Color::Green))
        } else {
            Span::raw(" ")
        };
        let mut spans = vec![
            mark,
            Span::styled(
                format!(" {name:<14} "),
                if sel {
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD)
                } else {
                    lbl()
                },
            ),
        ];
        spans.extend(value);
        lines.push(Line::from(spans));
    }
    lines.push(Line::raw(""));
    let hint = match st.cfg_sel {
        0 => "Enter: cycle Sim / Console (text commands) / RS-422 (binary frames).",
        1 => "Enter to edit. Unix socket of the flight console (root only).",
        2 => "Enter to edit. rs422.sock (DAL_OBC_RS422_SOCKET) or a serial device, e.g. /dev/ttyUSB0.",
        3 => "Enter: edit 0.5–10 s. A new round starts only when the previous one is complete.",
        4 | 5 => "Seconds. Enter: edit/save. Ctrl+U: clear. R: read.",
        6 => "Closes the socket and opens it again (the flight RS-422 socket serves one client).",
        _ => "Empties the history list below.",
    };
    lines.push(Line::from(txt(format!(" {hint}"), Color::DarkGray)));
    lines.push(Line::from(txt(
        " < > or p: flight software port settings",
        Color::Cyan,
    )));
    control_panel(f, area, "Configuration", lines);
}

fn draw_status(f: &mut Frame, st: &State, area: Rect) {
    let l = &st.sim.live;
    let (state, c) = match (l.mode, l.connected) {
        (Mode::Sim, _) => ("simulation, no link", Color::Yellow),
        (_, true) => ("connected", Color::Green),
        (_, false) => ("NOT CONNECTED", Color::Red),
    };
    let proto = match l.mode {
        Mode::Sim => "-",
        Mode::Console => "text line `json <cmd>` -> JSON {type,addr,ack,code,text,payload_hex}",
        Mode::Rs422 => "A5 TYPE ADDR LEN CRC16 frames, one TM frame per TC",
    };
    let lines = vec![
        kv("State", 9, vec![txt(state, c)]),
        kv1(
            "Target",
            9,
            if l.mode == Mode::Sim {
                "-".to_string()
            } else {
                l.target().to_string()
            },
            Color::White,
        ),
        kv1("Protocol", 9, proto, Color::Gray),
        kv1(
            "Traffic",
            9,
            format!(
                "{} ok  {} failed  {} in flight",
                l.ok_count, l.err_count, l.pending
            ),
            if l.err_count > 0 {
                Color::Red
            } else {
                Color::White
            },
        ),
        kv1(
            "Last error",
            9,
            if l.last_err.is_empty() {
                "-".to_string()
            } else {
                l.last_err.clone()
            },
            if l.last_err.is_empty() {
                Color::DarkGray
            } else {
                Color::Red
            },
        ),
    ];
    panel(f, area, "Link status", mode_color(l.mode), lines);
}

fn draw_sources(f: &mut Frame, st: &State, area: Rect) {
    let _ = st;
    let rows = [
        ("OBC board and NTCs", "sen_stat temperature 01/06"),
        ("EXP NTC0-3, board, BME, flow", "tm_get 04/00 (57 B)"),
        ("OBC/EXP/PDU switches", "pwr_stat 01/04, pwr_en 01/03"),
        ("PDU VOUT, TRANS, inputs", "pwr_stat PDU, pwr_adj_cfg 01/02"),
        ("PDU temp, mode, TPS", "pwr_stat 01/04 (binary)"),
        ("Board online, versions", "sys_info 01/00 (96 B)"),
        ("Heaters", "thm_stat 01/15"),
        ("IR Temp", "thm_cfg 01/13, thm_ctl 01/14, thm_stat 01/15"),
        ("Pumps U11/U15", "fld_stat 01/18"),
        ("DRV8910, motors", "rba_stat 01/1B, rba_cfg 01/19"),
        ("USB camera capture", "uvc_ctl 01/11, uvc_stat 01/12"),
    ];
    let lines: Vec<Line> = rows
        .iter()
        .map(|(a, b)| {
            Line::from(vec![
                txt(format!(" {a:<24}"), Color::Cyan),
                txt(*b, Color::Gray),
            ])
        })
        .collect();
    panel(f, area, "Data sources", Color::Blue, lines);
}

fn draw_history(f: &mut Frame, st: &State, area: Rect) {
    let l = &st.sim.live;
    let rows = Layout::vertical([Constraint::Min(4), Constraint::Length(8)]).split(area);

    let h = rows[0].height.saturating_sub(2) as usize;
    let n = l.hist.len();
    let end = n.saturating_sub(st.cfg_scroll);
    let start = end.saturating_sub(h);
    let w = rows[0].width.saturating_sub(2) as usize;
    let lines: Vec<Line> = l
        .hist
        .iter()
        .skip(start)
        .take(end - start)
        .map(|t| {
            let c = if t.ok {
                Color::Indexed(153)
            } else {
                Color::Red
            };
            let fixed = 9 + 3 + 6 + 7;
            let room = w.saturating_sub(fixed + 22);
            let text: String = format!("{} {}", t.cmd, t.summary)
                .chars()
                .take(room.max(10))
                .collect();
            Line::from(vec![
                txt(format!(" {} ", hms(t.clock)), Color::DarkGray),
                txt(if t.ok { "✓ " } else { "✗ " }, c),
                txt(format!("{:02X}/{:02X} ", t.ty, t.addr), Color::DarkGray),
                txt(format!("{:>5}ms ", t.ms), Color::DarkGray),
                txt(
                    format!("{:<8}", t.why.chars().take(8).collect::<String>()),
                    Color::Magenta,
                ),
                txt(
                    text,
                    if t.ok {
                        status_value_color(&t.summary, Some(Color::White))
                    } else {
                        Color::Red
                    },
                ),
            ])
        })
        .collect();
    framed_panel(
        f,
        rows[0],
        &format!("Command history ({n})  k/j scroll"),
        STATUS_COLOR,
        lines,
    );

    let detail = match l.hist.iter().rev().nth(st.cfg_scroll) {
        Some(t) => {
            let cut = |s: &str| -> String { s.chars().take(w.saturating_sub(7)).collect() };
            vec![
                kv1("Command", 8, t.cmd.clone(), Color::White),
                kv1("TC", 8, cut(&t.tx), Color::Yellow),
                kv1("TM", 8, cut(&t.rx), Color::Cyan),
                kv1(
                    "Decoded",
                    8,
                    cut(&t.summary),
                    if t.ok {
                        status_value_color(&t.summary, Some(Color::Green))
                    } else {
                        Color::Red
                    },
                ),
            ]
        }
        None => vec![txt(" no traffic yet", Color::DarkGray).into()],
    };
    let detail = detail
        .into_iter()
        .map(|mut line| {
            if let Some(label) = line.spans.first_mut() {
                label.style = label.style.fg(Color::White);
            }
            line
        })
        .collect();
    // Command names and raw bytes are not status values. Preserve the colors
    // derived from transaction success and the decoded response only.
    framed_panel(f, rows[1], "Selected transaction", STATUS_COLOR, detail);
}

pub fn mode_color(m: Mode) -> Color {
    match m {
        Mode::Sim => Color::Yellow,
        Mode::Console => Color::Green,
        Mode::Rs422 => Color::Cyan,
    }
}

#[cfg(test)]
mod history_color_tests {
    use super::*;
    use crate::live::Txn;
    use ratatui::backend::TestBackend;

    #[test]
    fn traffic_zero_failures_is_not_red_with_a_request_in_flight() {
        for failures in [0, 2] {
            let mut st = State::new();
            st.sim.live.mode = Mode::Rs422;
            st.sim.live.connected = true;
            st.sim.live.ok_count = 547;
            st.sim.live.err_count = failures;
            st.sim.live.pending = 1;
            let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
            terminal.draw(|f| draw_status(f, &st, f.area())).unwrap();
            let buffer = terminal.backend().buffer();
            let row = (0..12)
                .find(|&y| {
                    (0..100)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                        .contains("Traffic")
                })
                .unwrap();
            let text: String = (0..100).map(|x| buffer[(x, row)].symbol()).collect();
            assert!(text.contains(&format!("547 ok  {failures} failed  1 in flight")));
            let offset = text.find("547 ok").unwrap();
            let column = text[..offset].chars().count() as u16;
            assert_eq!(
                buffer[(column, row)].fg,
                if failures == 0 {
                    Color::White
                } else {
                    Color::Red
                }
            );
        }
    }

    #[test]
    fn history_colors_follow_response_flags_and_transport_result_not_command_names() {
        let cases = [
            (
                "rba_stat",
                "driver init 0 fault 0 | m0 st0 pos 0 | m1 st0 pos 0",
                true,
                Color::White,
            ),
            ("exp_stat", "Delivery idle error 0", true, Color::White),
            ("delivery_status", "done", true, Color::Indexed(153)),
            ("rba_stat", "driver init 1 fault 1", true, Color::Red),
            ("exp_stat", "Delivery fault error 1", true, Color::Red),
            ("exp_stat", "Delivery idle error 0", false, Color::Red),
        ];
        for (command, summary, ok, expected) in cases {
            let mut st = State::new();
            st.sim.live.hist.clear();
            st.sim.live.hist.push_back(Txn {
                clock: 0,
                why: "poll".into(),
                cmd: command.into(),
                ty: 1,
                addr: 0,
                tx: "00".into(),
                rx: "00".into(),
                ms: 15,
                ok,
                summary: summary.into(),
            });
            let mut terminal = Terminal::new(TestBackend::new(180, 24)).unwrap();
            terminal.draw(|f| draw_history(f, &st, f.area())).unwrap();
            let buffer = terminal.backend().buffer();
            let row: String = (0..180).map(|x| buffer[(x, 1)].symbol()).collect();
            let start = row.find(command).unwrap();
            let column = row[..start].chars().count() as u16;
            assert_eq!(buffer[(column, 1)].fg, expected, "{row}");
            // Selected transaction's command field must never interpret the name.
            assert_eq!(buffer[(12, 17)].fg, Color::White);
        }
    }
}
