use liten_win::Rect;

use super::{calendar, Canvas, EDGE};
use crate::model::Model;

/// Recent notifications in the corner of the screen, newest at the top.
pub fn draw(v: &mut Canvas, m: &mut Model) -> f32 {
    let w = v.p.width() as f32 - EDGE * 2.0;
    let limit = v.p.height() as f32 - EDGE;
    let all = Rect::new(0.0, 0.0, v.p.width() as f32, v.p.height() as f32);
    let mut y = EDGE;
    for toast in m.toasts.iter().rev() {
        let (h, lines) = calendar::measure(v, &toast.note, w, 5);
        if y + h > limit {
            break;
        }
        // New ones slide in from the side.
        let age = if m.config.on("animations") { (toast.born.elapsed().as_secs_f32() / 0.18).min(1.0) } else { 1.0 };
        let r = Rect::new(EDGE + (1.0 - age).powi(2) * 60.0, y, w, h);
        v.panel(r, 14.0);
        if toast.note.critical {
            r.outline(v.p, 14.0, 1.6, liten_draw::theme().danger);
        }
        calendar::card(v, all, r, &toast.note, &lines);
        y += h + 10.0;
    }
    y - 10.0 + EDGE
}
