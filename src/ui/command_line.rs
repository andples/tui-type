//! Bottom `:` line with a suggestion popup stacked above it.

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::style::{Palette, content_column};
use super::widgets::cursor;
use crate::app::App;

/// First row the command line and its suggestions occupy.
pub fn popup_top(app: &App, area: Rect) -> u16 {
    let bottom = area.bottom().saturating_sub(1);
    bottom - app.cmdline.visible().1.len().min(bottom as usize) as u16
}

pub fn render(frame: &mut Frame, app: &App, area: Rect, p: &Palette) {
    let col = content_column(area, app.screen_width());
    let bottom = Rect::new(col.x, area.bottom().saturating_sub(1), col.width, 1);
    let cl = &app.cmdline;

    // Suggestions grow upward from the input line.
    let (first, shown) = cl.visible();
    let n = shown.len().min(bottom.y as usize);
    let label_w = shown
        .iter()
        .map(|s| s.label.chars().count())
        .max()
        .unwrap_or(0);
    for (i, s) in shown.iter().take(n).enumerate() {
        let y = bottom.y - n as u16 + i as u16;
        let selected = first + i == cl.selected;
        let line = Line::from(vec![
            cursor::lead(p, selected),
            Span::styled(
                format!("{:<label_w$}", s.label),
                cursor::style(p, selected, p.fg()),
            ),
            Span::styled(
                format!("   {}", s.detail),
                cursor::style(p, selected, p.sub()),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(bottom.x, y, bottom.width, 1),
        );
    }

    let line = Line::from(vec![
        Span::styled(":", p.main()),
        Span::styled(cl.input.clone(), p.fg()),
    ]);
    frame.render_widget(Paragraph::new(line), bottom);
    // Where the highlight is when the list runs past the popup.
    if cl.suggestions.len() > shown.len() {
        let pos = format!("{}/{}", cl.selected + 1, cl.suggestions.len());
        frame.render_widget(
            Paragraph::new(pos)
                .style(p.sub())
                .alignment(ratatui::layout::Alignment::Right),
            bottom,
        );
    }
    let cursor_x = bottom.x + 1 + cl.cursor as u16;
    frame.set_cursor_position(Position::new(
        cursor_x.min(bottom.right().saturating_sub(1)),
        bottom.y,
    ));
}
