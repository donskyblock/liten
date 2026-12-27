use liten_draw::{icon, image, theme, Weight};
use liten_win::{Keysym, Rect};

use super::{line, Canvas, EDGE};
use crate::{
    find::{has_often, Pic, COLUMNS},
    model::{Act, Model},
};

const CELL: f32 = 104.0;
const ROW: f32 = 50.0;
const HEAD: f32 = 30.0;

/// Moves the selection with the arrow keys. Returns false for other keys.
pub fn move_selection(m: &mut Model, key: Keysym, list: bool) -> bool {
    let n = m.rows.len();
    if n == 0 {
        return false;
    }
    let step = if list { 1 } else { COLUMNS };
    let at = m.selected.min(n - 1);
    m.selected = match key {
        Keysym::Down if at + step < n => at + step,
        // The last line may be short.
        Keysym::Down if !list && at / COLUMNS < (n - 1) / COLUMNS => n - 1,
        Keysym::Down => at,
        Keysym::Up => at.checked_sub(step).unwrap_or(at),
        Keysym::Tab => (at + 1) % n,
        Keysym::ISO_Left_Tab => (at + n - 1) % n,
        Keysym::Right if !list => (at + 1).min(n - 1),
        Keysym::Left if !list => at.saturating_sub(1),
        Keysym::Page_Down => (at + step * 4).min(n - 1),
        Keysym::Page_Up => at.saturating_sub(step * 4),
        _ => return false,
    };
    true
}

/// Offset of the grid line that holds entry `i`, with headings if there are any.
fn grid_top(i: usize, often: bool) -> f32 {
    let head = match (often, i < COLUMNS) {
        (false, _) => 0.0,
        (_, true) => HEAD,
        _ => HEAD * 2.0,
    };
    (i / COLUMNS) as f32 * CELL + head
}

pub fn draw(v: &mut Canvas, m: &mut Model) {
    let c = theme();
    let t = v.t;
    let body = Rect::new(EDGE, EDGE, v.p.width() as f32 - EDGE * 2.0, v.p.height() as f32 - EDGE * 2.0);
    v.panel(body, 18.0);
    let grid = m.field.is_empty();
    let view = Rect::new(body.x + 12.0, body.y + 66.0, body.w - 24.0, body.h - 66.0 - 38.0);
    let often = grid && has_often(&m.rows);
    let cell = view.w / COLUMNS as f32;
    let n = m.rows.len();
    let content = match (grid, n) {
        (_, 0) => 0.0,
        (true, _) => grid_top(n - 1, often) + CELL,
        _ => n as f32 * ROW,
    };
    m.selected = m.selected.min(n.saturating_sub(1));
    m.scroll.fit(view, content);
    let offset = m.scroll.offset;

    v.clip(view, |v| {
    if often {
        for (at, name) in [(0.0, "Used most"), (HEAD + CELL, "All programs")] {
            let y = view.y + at - offset + 16.0;
            if y > view.y - 20.0 && y < view.bottom() + 10.0 {
                t.bold(v.p, name, view.x + 12.0, y, 12.0, c.muted);
            }
        }
    }
    for i in 0..n {
        let r = if grid {
            Rect::new(view.x + (i % COLUMNS) as f32 * cell, view.y + grid_top(i, often) - offset, cell, CELL)
        } else {
            Rect::new(view.x, view.y + i as f32 * ROW - offset, view.w, ROW)
        };
        if r.bottom() < view.y || r.y > view.bottom() {
            continue;
        }
        let hot = v.put_in(view, r, Act::Row(i));
        let row = &m.rows[i];
        let picked = m.selected == i;
        if picked || hot {
            r.inset(2.0).fill(v.p, 12.0, if picked { c.selected() } else { c.raised });
        }
        let picture = |v: &mut Canvas, x: f32, y: f32, size: f32| match row.pic {
            Pic::App(a) => match m.apps.get(a).and_then(|a| a.icon.as_ref()) {
                Some(img) => image(v.p, img, x, y, size),
                None => {
                    Rect::new(x, y, size, size).fill(v.p, size * 0.24, c.hover);
                    let letter: String = row.label.chars().next().map(|l| l.to_uppercase().collect()).unwrap_or_default();
                    t.centre(v.p, &letter, x + size / 2.0, y + size / 2.0, size * 0.5, c.text, Weight::Bold);
                }
            },
            Pic::Icon(name) => {
                Rect::new(x, y, size, size).fill(v.p, 9.0, c.hover);
                icon(v.p, name, x + size / 2.0, y + size / 2.0, size * 0.56, c.accent);
            }
        };
        if grid {
            picture(v, r.mid().0 - 24.0, r.y + 13.0, 48.0);
            t.centre(v.p, &t.fit(&row.label, 12.5, cell - 14.0), r.mid().0, r.y + 80.0, 12.5, c.text, Weight::Regular);
        } else {
            picture(v, r.x + 12.0, r.y + 9.0, 32.0);
            let hint = if picked { "Enter" } else { "" };
            let room = r.w - 80.0 - if picked { 60.0 } else { 0.0 };
            if row.detail.is_empty() {
                t.draw(v.p, &t.fit(&row.label, 14.0, room), r.x + 58.0, r.mid().1, 14.0, c.text);
            } else {
                t.draw(v.p, &t.fit(&row.label, 14.0, room), r.x + 58.0, r.y + 17.0, 14.0, c.text);
                t.draw(v.p, &t.fit(&row.detail, 11.5, room), r.x + 58.0, r.y + 35.0, 11.5, c.muted);
            }
            t.right(v.p, hint, r.right() - 18.0, r.mid().1, 11.5, c.muted);
        }
    }
    if n == 0 {
        t.centre(v.p, "Loading programs…", view.mid().0, view.mid().1, 14.0, c.muted, Weight::Regular);
    }
    });
    let field = Rect::new(body.x + 14.0, body.y + 14.0, body.w - 28.0, 44.0);
    v.put(field, Act::Field);
    field.fill(v.p, 12.0, c.raised);
    icon(v.p, "search", field.x + 22.0, field.mid().1, 18.0, c.muted);
    m.field.draw(v.p, t, Rect::new(field.x + 32.0, field.y, field.w - 40.0, field.h), 16.0, "Search programs, files and settings, or type a sum", true);
    m.scroll.draw(v.p);

    line(v.p, body.x, body.bottom() - 36.0, body.w);
    let hint = if grid { "Arrow keys to move, Enter to open" } else { "Start with > to run a command" };
    t.draw(v.p, hint, body.x + 20.0, body.bottom() - 18.0, 11.5, c.muted);
    if grid {
        t.right(v.p, &super::count(n - if often { COLUMNS } else { 0 }, "program"), body.right() - 20.0, body.bottom() - 18.0, 11.5, c.muted);
    }
}

/// Keeps the selected entry in view after a key press.
pub fn follow(m: &mut Model) {
    let grid = m.field.is_empty();
    let often = grid && has_often(&m.rows);
    if grid {
        let top = grid_top(m.selected, often);
        let above = if often && m.selected < COLUMNS * 2 { HEAD } else { 0.0 };
        m.scroll.show(top - above, top + CELL);
    } else {
        m.scroll.show(m.selected as f32 * ROW, (m.selected + 1) as f32 * ROW);
    }
}
