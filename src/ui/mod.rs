//! Rendering. `render` paints the background, dispatches to the active
//! screen, then overlays the command line or a transient notice.

pub mod bigtext;
pub mod catalog;
pub mod command_line;
pub mod custom;
pub mod font;
pub mod graph;
pub mod help;
pub mod hud;
pub mod leaderboard;
pub mod login;
pub mod missed;
pub mod modules;
pub mod players;
pub mod profiles;
pub mod results;
pub mod slider;
pub mod splash;
pub mod stats;
pub mod style;
pub mod typing;
pub mod user;
pub mod widgets;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use crate::app::{App, Screen};
use crate::gfx::ImageLine;
use style::{Palette, content_column};

/// Draws a frame. Returns the text lines to overlay as real-font images.
pub fn render(frame: &mut Frame, app: &App) -> Vec<ImageLine> {
    let p = Palette::from_theme(app.theme());
    let area = frame.area();
    frame.render_widget(Block::default().style(p.base()), area);

    // Brand mark, top-left of the content column (hidden in zen and
    // fullscreen, and on the landing screen, which draws it big).
    let col = content_column(area, app.screen_width());
    let bare = app.config.zen || app.config.fullscreen;
    if !(bare && app.screen == Screen::Typing) && app.screen != Screen::Splash {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("t", p.main_bold()),
                Span::styled("typ", p.sub()),
            ])),
            Rect::new(col.x, area.y, col.width, 1),
        );
    }

    // Reserve the bottom row for the command line / notice.
    let body = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
    let mut images = Vec::new();
    match app.screen {
        Screen::Typing => images = typing::render(frame, app, body, &p),
        Screen::Results => results::render(frame, app, body, &p),
        Screen::Stats => stats::render(frame, app, body, &p),
        Screen::Missed => missed::render(frame, app, body, &p),
        Screen::Help => help::render(frame, app, body, &p),
        Screen::Profiles => profiles::render(frame, app, body, &p),
        Screen::Catalog => images = catalog::render(frame, app, body, &p),
        Screen::Modules => modules::render(frame, app, body, &p),
        Screen::Hud => hud::render(frame, app, body, &p),
        Screen::Login => login::render(frame, app, body, &p),
        Screen::Leaderboard => leaderboard::render(frame, app, body, &p),
        Screen::Graph => graph::render(frame, app, body, &p),
        Screen::User => user::render(frame, app, body, &p),
        Screen::Players => players::render(frame, app, body, &p),
        Screen::Custom => custom::render(frame, app, body, &p),
        Screen::CustomEdit => custom::render_edit(frame, app, body, &p),
        Screen::Splash => images = splash::render(frame, app, body, &p),
    }

    if app.slider.is_some() {
        slider::render(frame, app, area, &p);
    } else if app.cmd_open {
        command_line::render(frame, app, area, &p);
        // Images sit above text, so drop any the suggestion popup overlaps.
        let popup_top = command_line::popup_top(app, area);
        images.retain(|l| l.area.bottom() <= popup_top);
        if images.is_empty() && app.gfx.previewing() {
            images.extend(palette_sample(frame, app, area, popup_top, &p));
        }
    } else if let Some(msg) = app.notice_text() {
        let bottom = Rect::new(col.x, area.bottom().saturating_sub(1), col.width, 1);
        frame.render_widget(Paragraph::new(msg).style(p.sub()), bottom);
    }
    images
}

/// Words shown in a hovered font when the screen has no real-font text of
/// its own (the terminal font size, or a screen without images).
const FONT_SAMPLE: &str = "the quick brown fox jumps over the lazy dog 0123456789";

/// The size `font_sample` draws at; its rows are `SAMPLE_ROWS`.
const SAMPLE_LEVEL: u8 = 2;
pub const SAMPLE_ROWS: u16 = 2;

/// A line of `FONT_SAMPLE` in the hovered font just above the palette.
fn palette_sample(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    popup_top: u16,
    p: &Palette,
) -> Option<ImageLine> {
    // Lined up with the palette, running on to the right gutter.
    let list = content_column(area, app.screen_width());
    let wide = content_column(area, u16::MAX);
    // A blank row between the sample and the list.
    let y = popup_top.checked_sub(SAMPLE_ROWS + 1)?;
    let rect = Rect::new(list.x, y, wide.right().saturating_sub(list.x), SAMPLE_ROWS);
    frame.render_widget(Block::default().style(p.base()), rect);
    font_sample(app, rect, p)
}

/// `FONT_SAMPLE` in the font being drawn with, cut to fit `rect` (its
/// height is `SAMPLE_ROWS`); `None` without real-font text.
pub fn font_sample(app: &App, rect: Rect, p: &Palette) -> Option<ImageLine> {
    let size = crate::config::FontSize::from_level(SAMPLE_LEVEL);
    debug_assert_eq!(size.cell_dims().1, SAMPLE_ROWS);
    let m = app.gfx.metrics(size)?;
    let adv = app.gfx.advancer(m.geom.px)?;
    let room = rect.width as f32 * m.cell_w as f32;
    let mut pen = 0.0;
    let glyphs = FONT_SAMPLE
        .chars()
        .take_while(|&c| {
            pen += adv.advance(c);
            pen <= room
        })
        .map(|c| typing::to_glyph((c, p.fg()), p))
        .collect();
    Some(ImageLine {
        area: Rect::new(rect.x, rect.y, rect.width, SAMPLE_ROWS),
        glyphs,
    })
}
