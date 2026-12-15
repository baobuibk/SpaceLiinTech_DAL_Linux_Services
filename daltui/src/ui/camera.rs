//! OBC USB camera controls and capture results.

use super::*;
use crate::controls::Sub;
use crate::sim::{Shot, ShotState};

pub fn draw(f: &mut Frame, st: &State, area: Rect) {
    let selected = st.sel[Sub::Obc.idx()][1];
    let ctrls = Sub::Obc.controls(1);
    let panel_color = control_color(true);
    let block = Block::bordered()
        .border_style(Style::default().fg(panel_color))
        .title(Span::styled(
            " USB cameras ",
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
        Constraint::Length(ctrls.len() as u16 + 2),
        Constraint::Min(3),
        Constraint::Length(4),
    ])
    .split(inner);
    let focus = control_focus_style();
    let mut controls = Vec::new();
    let mut cursor_row = 0;
    for (i, control) in ctrls.iter().enumerate() {
        let group = control.group;
        if i == 0 || group != ctrls[i - 1].group {
            let header = format!("─ {group} ");
            let remaining = usize::from(parts[0].width).saturating_sub(header.chars().count());
            controls.push(Line::styled(header + &"─".repeat(remaining), dim()));
        }
        if i == selected {
            cursor_row = controls.len();
        }
        controls.push(super::controls::row(
            st,
            control,
            i == selected,
            parts[0].width as usize,
            focus,
        ));
    }
    f.render_widget(Paragraph::new(controls).scroll(((cursor_row + 1).saturating_sub(parts[0].height as usize) as u16, 0)), parts[0]);
    f.render_widget(
        Paragraph::new(status_lines(usb_status(st)))
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::TOP).border_style(dim())),
        parts[1],
    );
    if let Some(control) = ctrls.get(selected) {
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
