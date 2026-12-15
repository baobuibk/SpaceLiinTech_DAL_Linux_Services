//! OBC USB camera controls and capture results.

use super::*;
use crate::controls::Sub;
use crate::sim::{Shot, ShotState};

pub fn draw(f: &mut Frame, st: &State, area: Rect) {
    let columns = Layout::horizontal([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(area);
    f.render_widget(
        Paragraph::new(status_lines(usb_status(st)))
            .wrap(Wrap { trim: false })
            .block(panel_frame("USB Camera Status", STATUS_COLOR)),
        columns[0],
    );
    controls::draw_filtered(f, st, Sub::Obc, columns[1], "USB Camera Control", |_| true);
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
