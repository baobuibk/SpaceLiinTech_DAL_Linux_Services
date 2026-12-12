//! OBC camera controls and capture results, split by camera interface.

use super::*;
use crate::controls::Sub;
use crate::sim::{Shot, ShotState};

pub fn draw(f: &mut Frame, st: &State, area: Rect) {
    let cols =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).split(area);
    let split = crate::controls::mipi_controls_start();
    draw_side(f, st, cols[0], 0..split, "USB cameras", usb_status(st));
    draw_side(f, st, cols[1], split..Sub::Obc.controls(1).len(), "MIPI cameras", mipi_status(st));
}

fn draw_side(
    f: &mut Frame,
    st: &State,
    area: Rect,
    range: std::ops::Range<usize>,
    title: &str,
    status: Vec<Line<'static>>,
) {
    let selected = st.sel[Sub::Obc.idx()][1];
    let panel_color = control_color(range.contains(&selected));
    let block = Block::bordered()
        .border_style(Style::default().fg(panel_color))
        .title(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(panel_color)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height < 6 {
        return;
    }
    let parts = Layout::vertical([
        Constraint::Length(range.len() as u16 + if range.start == 0 { 2 } else { 1 }),
        Constraint::Min(3),
        Constraint::Length(4),
    ])
    .split(inner);
    let ctrls = Sub::Obc.controls(1);
    let focus = control_focus_style();
    let mut controls = Vec::new();
    let mut cursor_row = 0;
    for i in range.clone() {
        let group = ctrls[i].group;
        if range.start == 0 && (i == range.start || group != ctrls[i - 1].group) {
            let header = format!("─ {group} ");
            let remaining = usize::from(parts[0].width).saturating_sub(header.chars().count());
            controls.push(Line::styled(header + &"─".repeat(remaining), dim()));
        }
        if i == selected {
            cursor_row = controls.len();
        }
        controls.push(super::controls::row(
            st,
            &ctrls[i],
            i == selected,
            parts[0].width as usize,
            focus,
        ));
    }
    f.render_widget(Paragraph::new(controls).scroll(((cursor_row + 1).saturating_sub(parts[0].height as usize) as u16, 0)), parts[0]);
    f.render_widget(
        Paragraph::new(status_lines(status))
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::TOP).border_style(dim())),
        parts[1],
    );
    if range.contains(&selected) {
        let control = &ctrls[selected];
        let hint = if st.sim.live.mode == crate::link::Mode::Sim {
            None
        } else {
            crate::live::unwired_in(st.sim.live.mode, control.id)
        };
        f.render_widget(
            Paragraph::new(hint.unwrap_or(control.hint))
                .wrap(Wrap { trim: true })
                .style(dim())
                .block(Block::default().borders(Borders::TOP).border_style(dim())),
            parts[2],
        );
    }
}

fn shot_status(shot: &Shot) -> (&'static str, Color) {
    match shot.state {
        ShotState::Idle => ("idle", Color::DarkGray),
        ShotState::Capturing => ("capturing", Color::Yellow),
        ShotState::VideoStarting => ("starting video", Color::Yellow),
        ShotState::Recording => ("recording", Color::Yellow),
        ShotState::Finalizing => ("finalizing / encrypting", Color::Yellow),
        ShotState::Saved => ("saved", Color::Green),
        ShotState::Failed => ("failed", Color::Red),
    }
}

fn usb_status(st: &State) -> Vec<Line<'static>> {
    let o = &st.sim.obc;
    let mut rows = vec![Line::from(txt(" Capture status", Color::Cyan))];
    for i in std::iter::once(o.usb_sel).chain((0..4).filter(|&i| i != o.usb_sel)) {
        let (state, color) = shot_status(&o.usb_shot[i]);
        rows.push(Line::from(vec![
            txt(
                format!(
                    " {} USB {}: ",
                    if i == o.usb_sel { '▶' } else { ' ' },
                    i + 1
                ),
                Color::White,
            ),
            txt(
                if o.usb[i] { "ON  " } else { "OFF " },
                if o.usb[i] { Color::Green } else { Color::Red },
            ),
            txt(state, color),
        ]));
    }
    let params = o.usb_params_actual[o.usb_sel].map_or_else(
        || "not read".to_string(),
        |(exposure, focus)| format!("{:.1} ms / {focus}", f64::from(exposure) / 10.0),
    );
    rows.push(Line::from(txt(format!(" USB {} exposure / focus: {params}", o.usb_sel + 1), Color::White)));
    rows.push(Line::from(txt(
        " JPEG / AVI storage: /home/bee/data",
        Color::DarkGray,
    )));
    let shot = &o.usb_shot[o.usb_sel];
    if !shot.path.is_empty() {
        rows.push(Line::from(txt(
            format!(" Last file: {}", shot.path),
            Color::White,
        )));
    }
    if shot.bytes > 0 {
        rows.push(Line::from(txt(
            format!(" Size: {} bytes", shot.bytes),
            Color::White,
        )));
    }
    if !shot.note.is_empty() {
        rows.push(Line::from(txt(
            format!(" Result: {}", shot.note),
            Color::Gray,
        )));
    }
    rows
}

fn mipi_status(st: &State) -> Vec<Line<'static>> {
    let o = &st.sim.obc;
    let mut rows = vec![Line::from(txt(" Camera / sensor status", Color::Cyan))];
    for i in 0..2 {
        let sensor = o.mipi_sensor[i];
        let routed = o.mipi_route == Some((i, sensor));
        rows.push(Line::from(vec![
            txt(
                format!(
                    " {} MIPI {}: ",
                    if i == o.mipi_sel { '▶' } else { ' ' },
                    i + 1
                ),
                Color::White,
            ),
            txt(
                if o.mipi[i] { "ON  " } else { "OFF " },
                if o.mipi[i] { Color::Green } else { Color::Red },
            ),
            txt(
                format!("sensor {sensor}"),
                if routed { Color::Green } else { Color::Cyan },
            ),
        ]));
        let mut sensors = vec![txt("     sensors: ", Color::DarkGray)];
        for sn in 0..4 {
            let style = if o.mipi_route == Some((i, sn)) {
                Style::default().fg(Color::Black).bg(Color::Green)
            } else if sensor == sn {
                Style::default().fg(Color::Black).bg(Color::Green)
            } else {
                dim()
            };
            sensors.push(Span::styled(format!(" {sn} "), style));
            sensors.push(Span::raw(" "));
        }
        rows.push(Line::from(sensors));
    }
    rows.push(Line::raw(""));
    rows.push(Line::from(txt(
        " RAW + PNG: /home/bee/data",
        Color::DarkGray,
    )));
    let (state, color) = shot_status(&o.mipi_shot);
    rows.push(Line::from(vec![
        txt(" Last capture: ", Color::White),
        txt(state, color),
    ]));
    if !o.mipi_shot.path.is_empty() {
        rows.push(Line::from(txt(
            format!(" File: {}", o.mipi_shot.path),
            Color::White,
        )));
    }
    if o.mipi_shot.bytes > 0 {
        rows.push(Line::from(txt(
            format!(" Size: {} bytes", o.mipi_shot.bytes),
            Color::White,
        )));
    }
    if !o.mipi_shot.note.is_empty() {
        rows.push(Line::from(txt(
            format!(" Result: {}", o.mipi_shot.note),
            Color::Gray,
        )));
    }
    rows
}
