//! Local LEV calibration draft. Only Config offset sends it to the OBC.
use crossterm::event::KeyCode;
use ratatui::{prelude::*, widgets::*};

const SAVE: usize = 128;
const CLEAR: usize = 129;
const CANCEL: usize = 130;

pub struct Editor {
    pub values: [u8; 128],
    focus: usize,
    columns: usize,
    input: Option<String>,
    error: bool,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Editing,
    Save,
    Cancel,
}

impl Editor {
    pub fn new(offsets: [Option<u8>; 128]) -> Self {
        Self {
            values: offsets.map(|v| v.unwrap_or(0)),
            focus: 0,
            columns: 8,
            input: None,
            error: false,
        }
    }

    pub fn key(&mut self, key: KeyCode) -> Outcome {
        if key == KeyCode::Esc {
            return Outcome::Cancel;
        }
        if self.focus < SAVE {
            match key {
                KeyCode::Char(c) if c.is_ascii_digit() => {
                    let input = self.input.get_or_insert_with(String::new);
                    if input.len() < 3 {
                        input.push(c);
                    }
                    self.error = input.parse::<u8>().map_or(true, |v| v > 31);
                    return Outcome::Editing;
                }
                KeyCode::Backspace => {
                    self.input
                        .get_or_insert_with(|| self.values[self.focus].to_string())
                        .pop();
                    self.error = false;
                    return Outcome::Editing;
                }
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Enter
                | KeyCode::Tab
                | KeyCode::BackTab => {}
                _ => return Outcome::Editing,
            }
            if let Some(input) = &self.input {
                let Some(v) = input.parse::<u8>().ok().filter(|&v| v <= 31) else {
                    self.error = true;
                    return Outcome::Editing;
                };
                self.values[self.focus] = v;
                self.input = None;
            }
        }
        self.focus = match (key, self.focus) {
            (KeyCode::Enter, SAVE) => return Outcome::Save,
            (KeyCode::Enter, CLEAR) => {
                self.values.fill(0);
                return Outcome::Editing;
            }
            (KeyCode::Enter, CANCEL) => return Outcome::Cancel,
            (KeyCode::Tab, SAVE) | (KeyCode::BackTab, CANCEL) => CLEAR,
            (KeyCode::Tab, CLEAR) | (KeyCode::BackTab, 0) => CANCEL,
            (KeyCode::Tab, CANCEL) | (KeyCode::BackTab, SAVE) => 0,
            (KeyCode::Tab, _) => SAVE,
            (KeyCode::BackTab, i) => i - 1,
            (KeyCode::Right | KeyCode::Enter, i) => (i + 1).min(CANCEL),
            (KeyCode::Left, i) => i.saturating_sub(1),
            (KeyCode::Down, i) => (i + self.columns).min(SAVE),
            (KeyCode::Up, SAVE | CLEAR | CANCEL) => 127,
            (KeyCode::Up, i) => i.saturating_sub(self.columns),
            (_, i) => i,
        };
        Outcome::Editing
    }
}

pub fn draw(f: &mut Frame, area: Rect, e: &mut Editor) {
    let width = area.width.saturating_sub(2).max(1).min(area.width);
    let height = area.height.saturating_sub(2).max(1).min(area.height);
    let box_area = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, box_area);
    let border = Block::bordered()
        .title(" Edit offset ")
        .border_style(Style::default().fg(Color::Cyan));
    let inner = border.inner(box_area);
    f.render_widget(border, box_area);
    let rows = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    let grid_width = usize::from(rows[0].width);
    let columns = (grid_width / 12).clamp(1, 8);
    let pitch = (grid_width / columns).clamp(12, 20);
    let inset = grid_width.saturating_sub(columns * pitch) / 2;
    let row_count = 64_usize.div_ceil(columns);
    let spaced_rows = usize::from(rows[0].height) >= row_count * 4 + 2;
    e.columns = columns;
    let mut lines = Vec::new();
    let mut focus_row = 0;
    let selected = Style::default().fg(Color::Black).bg(Color::Cyan);
    for (block, name) in ["A", "B"].iter().enumerate() {
        if block > 0 {
            lines.push(Line::default());
        }
        lines.push(Line::styled(
            format!("{:inset$}Array {name}", ""),
            Style::default().fg(Color::Yellow),
        ));
        for first in (0..64).step_by(columns) {
            let mut cells = vec![Span::raw(" ".repeat(inset))];
            for ch in first..(first + columns).min(64) {
                let i = block * 64 + ch;
                let mut value = e.values[i].to_string();
                if i == e.focus {
                    focus_row = lines.len();
                    if let Some(text) = &e.input {
                        value = text.clone();
                    }
                }
                let color = match value.parse::<u8>() {
                    Ok(1..=31) => Color::Green,
                    Ok(0) => Color::White,
                    _ => Color::Red,
                };
                let mut style = Style::default().fg(color);
                if i == e.focus {
                    style = style
                        .bg(Color::DarkGray)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
                }
                cells.push(Span::styled(
                    format!("{name}-L{:<2} ", ch + 1),
                    Style::default().fg(Color::Gray),
                ));
                cells.push(Span::styled(format!("[{value:>2}]"), style));
                cells.push(Span::raw(" ".repeat(pitch - 10)));
            }
            lines.push(Line::from(cells));
            if spaced_rows && first + columns < 64 {
                lines.push(Line::default());
            }
        }
    }
    let scroll = if e.focus >= SAVE {
        0
    } else {
        (focus_row + 1_usize).saturating_sub(rows[0].height as usize)
    };
    f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), rows[0]);
    let hint = if e.error {
        "Enter 0-31. Backspace to correct, Esc to cancel."
    } else {
        "Arrows select | Type 0-31 | Enter next | Tab buttons | Esc cancel"
    };
    f.render_widget(Paragraph::new(hint), rows[1]);
    let buttons = [
        ("  Save  ", SAVE),
        ("  Clear  ", CLEAR),
        ("  Cancel  ", CANCEL),
    ]
    .map(|(name, i)| {
        Span::styled(
            name,
            if e.focus == i {
                selected
            } else {
                Style::default().fg(Color::Green)
            },
        )
    });
    f.render_widget(
        Paragraph::new(Line::from(buttons.to_vec())).centered(),
        rows[2],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    #[test]
    fn grid_colors_follow_live_input_and_keep_labels_gray() {
        let mut editor = Editor::new([Some(0); 128]);
        editor.key(KeyCode::Char('7'));
        for (w, h) in [(100, 35), (120, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| draw(frame, frame.area(), &mut editor))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let cells = &buffer.content;
            let count = |symbol: &str, color| {
                cells
                    .iter()
                    .filter(|cell| cell.symbol() == symbol && cell.fg == color)
                    .count()
            };
            assert_eq!(count("L", Color::Gray), 128);
            assert_eq!(count("7", Color::Green), 1);
            assert_eq!(count("0", Color::White), 127);
        }
    }

    #[test]
    fn edits_both_arrays_and_validates_before_save() {
        let mut e = Editor::new([None; 128]);
        e.key(KeyCode::Char('9'));
        e.key(KeyCode::Char('9'));
        e.key(KeyCode::Tab);
        assert!(e.error);
        e.key(KeyCode::Backspace);
        for _ in 0..8 {
            e.key(KeyCode::Down);
        }
        assert_eq!(e.focus, 64);
        e.key(KeyCode::Char('3'));
        e.key(KeyCode::Char('1'));
        e.key(KeyCode::Tab);
        assert_eq!(e.key(KeyCode::Enter), Outcome::Save);
        assert_eq!((e.values[0], e.values[64]), (9, 31));
        e.key(KeyCode::Tab);
        assert_eq!(e.key(KeyCode::Enter), Outcome::Editing);
        assert_eq!(e.values, [0; 128]);
        e.key(KeyCode::Tab);
        assert_eq!(e.key(KeyCode::Enter), Outcome::Cancel);
    }
}
