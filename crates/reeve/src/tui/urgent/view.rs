//! The urgent slice's prompts, one input row each like the override prompt's: the mark's reason and the promise's date.
use super::{Kind, State};
use crate::tui::board;
use crate::tui::moves::view::tagged;
use crate::tui::view::centred;
use ratatui::{
    Frame,
    layout::Rect,
    widgets::{Block, Clear, Paragraph},
};

pub fn draw(f: &mut Frame, area: Rect, u: &State, board: &board::State) {
    let Some(p) = &u.prompt else { return };
    let r = centred(area, 64, 3);
    let inner_w = r.width.saturating_sub(2) as usize;
    let tag = tagged(board, &p.key);
    let (label, title) = match p.kind {
        Kind::Reason => ("reason (optional): ", format!(" mark {tag} urgent ")),
        Kind::Promise => (
            "promise by (this-sprint, next-sprint, YYYY-MM-DD): ",
            format!(" promise {tag} "),
        ),
    };
    f.render_widget(Clear, r);
    f.render_widget(
        Paragraph::new(format!(
            "{label}{}",
            p.line.window(inner_w.saturating_sub(label.chars().count()))
        ))
        .block(Block::bordered().title(title)),
        r,
    );
}
