use chrono::{Datelike, Duration, Local, Months, NaiveDate};
use liten_draw::{icon, image, theme, Weight};
use liten_win::{widgets::toggle, Rect};

use super::{line, Canvas, EDGE};
use crate::{
    model::{Act, Model},
    notify::Note,
};

const NOTES: f32 = 372.0;
const MONTH: f32 = 292.0;
pub const WIDTH: f32 = NOTES + MONTH;
const HEIGHT: f32 = 404.0;

/// How tall a card is, and the lines of its body.
pub fn measure(v: &Canvas, note: &Note, w: f32, most: usize) -> (f32, Vec<String>) {
    let lines = if note.body.is_empty() { Vec::new() } else { v.t.wrap(&note.body, 12.5, w - 72.0, most) };
    let h = 40.0 + lines.len() as f32 * 17.0 + if lines.is_empty() { 0.0 } else { 4.0 } + if buttons(note).next().is_some() { 36.0 } else { 0.0 };
    (h.max(54.0), lines)
}

/// The default action belongs to the whole card rather than to a button.
fn buttons(note: &Note) -> impl Iterator<Item = &(String, String)> {
    note.actions.iter().filter(|(key, label)| key != "default" && !label.is_empty())
}

/// One notification, for the list and for the corner of the screen.
pub fn card(v: &mut Canvas, view: Rect, r: Rect, note: &Note, lines: &[String]) {
    let c = theme();
    let t = v.t;
    let hot = v.put_in(view, r, Act::Note(note.id));
    match (&note.icon, note.critical) {
        (Some(img), _) => image(v.p, img, r.x + 14.0, r.y + 13.0, 32.0),
        (None, critical) => {
            let tint = if critical { c.danger } else { c.accent };
            Rect::new(r.x + 14.0, r.y + 13.0, 32.0, 32.0).fill(v.p, 10.0, c.hover);
            icon(v.p, note.symbol, r.x + 30.0, r.y + 29.0, 17.0, tint);
        }
    }
    let left = r.x + 58.0;
    let close = Rect::new(r.right() - 32.0, r.y + 8.0, 24.0, 24.0);
    let closing = v.put_in(view, close, Act::Dismiss(note.id));
    let from = if note.foreign && !note.app.is_empty() && note.app != "notify-send" { format!("{}  {}", t.fit(&note.app, 11.0, 90.0), note.time) } else { note.time.clone() };
    let tw = t.width(&from, 11.0);
    let mid = if lines.is_empty() && buttons(note).next().is_none() { r.y + r.h / 2.0 } else { r.y + 21.0 };
    t.bold(v.p, &t.fit(&note.summary, 13.0, r.w - 58.0 - 26.0 - tw - 12.0), left, mid, 13.0, c.text);
    if hot || closing {
        if closing {
            close.fill(v.p, 12.0, c.hover);
        }
        icon(v.p, "close", close.mid().0, close.mid().1, 13.0, c.muted);
    } else {
        t.right(v.p, &from, r.right() - 14.0, mid, 11.0, c.muted);
    }
    for (i, text) in lines.iter().enumerate() {
        t.draw(v.p, text, left, r.y + 42.0 + i as f32 * 17.0, 12.5, c.muted);
    }
    let mut x = left;
    for (key, label) in buttons(note) {
        let w = t.width(label, 12.5) + 24.0;
        if x + w > r.right() - 10.0 {
            break;
        }
        let b = Rect::new(x, r.bottom() - 38.0, w, 28.0);
        let hot = v.put_in(view, b, Act::NoteAction(note.id, key.clone()));
        b.fill(v.p, 8.0, if hot { c.selected() } else { c.hover });
        t.centre(v.p, label, b.mid().0, b.mid().1, 12.5, c.text, Weight::Regular);
        x += w + 8.0;
    }
}

fn notes(v: &mut Canvas, m: &mut Model) {
    let c = theme();
    let t = v.t;
    let (x, y) = (EDGE + 14.0, EDGE + 14.0);
    let w = NOTES - 28.0;
    t.bold(v.p, "Notifications", x + 4.0, y + 14.0, 15.0, c.text);
    if !m.notes.is_empty() {
        v.link(x + w, y + 14.0, "Clear all", Act::ClearNotes);
    }
    let view = Rect::new(x, y + 38.0, w, HEIGHT - 14.0 - 38.0 - 46.0);
    if m.notes.is_empty() {
        icon(v.p, "bell", view.mid().0, view.mid().1 - 18.0, 30.0, c.hover);
        t.centre(v.p, "Nothing new", view.mid().0, view.mid().1 + 16.0, 13.0, c.muted, Weight::Regular);
    } else {
        // Newest first
        let sizes: Vec<(f32, Vec<String>)> = m.notes.iter().rev().map(|n| measure(v, n, w, 4)).collect();
        m.scroll.fit(view, sizes.iter().map(|s| s.0 + 8.0).sum());
        let mut at = view.y - m.scroll.offset;
        v.clip(view, |v| {
            for (note, (h, lines)) in m.notes.iter().rev().zip(&sizes) {
                let r = Rect::new(view.x, at, view.w, *h);
                at += h + 8.0;
                if r.bottom() > view.y && r.y < view.bottom() {
                    r.fill(v.p, 13.0, c.raised);
                    card(v, view, r, note, lines);
                }
            }
        });
        m.scroll.draw(v.p);
    }
    let low = EDGE + HEIGHT - 40.0;
    line(v.p, EDGE, low - 6.0, NOTES);
    let mut switches = vec![("bell-off", "Do not disturb", m.config.on("dnd"), Act::Quiet)];
    if m.may_sleep() {
        switches.push(("cup", "Caffeine", m.caffeine, Act::Caffeine));
    }
    let each = (w + 18.0) / switches.len() as f32;
    for (i, (picture, name, on, act)) in switches.into_iter().enumerate() {
        let r = Rect::new(x + i as f32 * each, low, each - 18.0, 34.0);
        v.put(r, act);
        icon(v.p, picture, r.x + 11.0, r.mid().1 - 2.0, 15.0, if on { c.accent } else { c.muted });
        t.draw(v.p, name, r.x + 26.0, r.mid().1 - 2.0, 13.0, c.text);
        toggle(v.p, r.right() - 42.0, r.y + 4.0, on);
    }
}

/// The first day of the month `step` months from the one `day` is in.
fn month(day: NaiveDate, step: i32) -> NaiveDate {
    let first = day.with_day(1).unwrap_or(day);
    let by = Months::new(step.unsigned_abs());
    if step < 0 { first.checked_sub_months(by) } else { first.checked_add_months(by) }.unwrap_or(first)
}

pub fn draw(v: &mut Canvas, m: &mut Model) -> f32 {
    let c = theme();
    let t = v.t;
    v.panel(Rect::new(EDGE, EDGE, WIDTH, HEIGHT), 18.0);
    notes(v, m);
    Rect::new(EDGE + NOTES, EDGE + 1.0, 1.0, HEIGHT - 2.0).fill(v.p, 0.0, c.border);

    let today = Local::now().date_naive();
    let first = month(today, m.month);
    let (x, w) = (EDGE + NOTES + 16.0, MONTH - 32.0);
    let mut y = EDGE + 14.0;
    t.bold(v.p, &today.format("%A").to_string(), x + 4.0, y + 12.0, 13.0, c.accent);
    t.bold(v.p, &today.format("%-d %B %Y").to_string(), x + 4.0, y + 36.0, 20.0, c.text);
    y += 66.0;
    line(v.p, EDGE + NOTES + 1.0, y - 4.0, MONTH - 2.0);
    y += 10.0;
    let name = Rect::new(x, y, w - 72.0, 28.0);
    // Back to this month
    if v.put(name, Act::Month(0)) && m.month != 0 {
        name.fill(v.p, 8.0, c.raised);
    }
    t.bold(v.p, &first.format("%B %Y").to_string(), x + 6.0, name.mid().1, 13.5, c.text);
    for (i, (picture, step)) in [("left", -1), ("right", 1)].into_iter().enumerate() {
        let r = Rect::new(x + w - 64.0 + i as f32 * 32.0, y, 30.0, 28.0);
        if v.put(r, Act::Month(step)) {
            r.fill(v.p, 8.0, c.raised);
        }
        icon(v.p, picture, r.mid().0, r.mid().1, 15.0, c.text);
    }
    y += 36.0;
    let cell = w / 7.0;
    for (i, day) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        t.centre(v.p, day, x + (i as f32 + 0.5) * cell, y + 10.0, 11.0, c.muted, Weight::Bold);
    }
    y += 24.0;
    let start = first - Duration::days(first.weekday().num_days_from_monday() as i64);
    for i in 0..42 {
        let day = start + Duration::days(i);
        let (cx, cy) = (x + ((i % 7) as f32 + 0.5) * cell, y + (i / 7) as f32 * 34.0 + 16.0);
        let ink = if day == today {
            Rect::new(cx - 15.0, cy - 15.0, 30.0, 30.0).fill(v.p, 15.0, c.accent);
            c.ink
        } else if day.month() != first.month() {
            liten_draw::alpha(c.muted, 90)
        } else if i % 7 > 4 {
            c.muted
        } else {
            c.text
        };
        t.centre(v.p, &day.day().to_string(), cx, cy, 13.0, ink, if day == today { Weight::Bold } else { Weight::Regular });
    }
    HEIGHT + EDGE * 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_step_over_years() {
        let day = NaiveDate::from_ymd_opt(2024, 1, 31).unwrap();
        assert_eq!(month(day, 0).to_string(), "2024-01-01");
        assert_eq!(month(day, 1).to_string(), "2024-02-01");
        assert_eq!(month(day, -1).to_string(), "2023-12-01");
        assert_eq!(month(day, 13).to_string(), "2025-02-01");
    }
}
