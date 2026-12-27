//! The smaller surfaces: desktop widgets, the level pill, clipboard, shortcuts and power.

use liten_draw::{icon, shortcuts, theme, Weight};
use liten_win::Rect;

use super::{controls::ring, count, line, Canvas, EDGE};
use crate::model::{Act, Model, POWER};

pub fn clock(v: &mut Canvas, m: &Model) {
    let now = chrono::Local::now();
    let time = now.format(if m.config.get("clock") == "12h" { "%-I:%M" } else { "%H:%M" }).to_string();
    let day = now.format("%A, %-d %B").to_string();
    let mid = v.p.width() as f32 / 2.0;
    // A soft shadow keeps white text readable on any picture.
    for (dy, a) in [(3.0, 40), (1.5, 70)] {
        v.t.centre(v.p, &time, mid, 52.0 + dy, 84.0, [0, 0, 0, a], Weight::Bold);
        v.t.centre(v.p, &day, mid, 112.0 + dy, 19.0, [0, 0, 0, a], Weight::Regular);
    }
    v.t.centre(v.p, &time, mid, 52.0, 84.0, [255, 255, 255, 240], Weight::Bold);
    v.t.centre(v.p, &day, mid, 112.0, 19.0, [255, 255, 255, 225], Weight::Regular);
}

pub fn stats(v: &mut Canvas, m: &Model) {
    let c = theme();
    let (w, h) = (v.p.width() as f32, v.p.height() as f32);
    let r = Rect::new(0.0, 0.0, w, h);
    r.fill(v.p, 18.0, c.base);
    r.outline(v.p, 18.0, 1.0, c.border);
    let s = &m.stats;
    for (i, (name, value)) in [("CPU", s.cpu), ("Memory", s.memory), ("Disk", s.disk)].into_iter().enumerate() {
        let x = w / 6.0 * (i as f32 * 2.0 + 1.0);
        ring(v, x, 50.0, 26.0, value, &format!("{}%", (value * 100.0).round()));
        v.t.centre(v.p, name, x, 94.0, 11.5, c.muted, Weight::Regular);
    }
    line(v.p, 16.0, 112.0, w - 32.0);
    let heat = s.temperature.map_or(String::new(), |t| format!("{}°C", t.round()));
    icon(v.p, "gauge", 28.0, 135.0, 16.0, c.muted);
    v.t.draw(v.p, &count(m.windows.len(), "window"), 44.0, 135.0, 12.5, c.text);
    v.t.right(v.p, &heat, w - 20.0, 135.0, 12.5, c.text);
}

pub fn osd(v: &mut Canvas, m: &Model) {
    let c = theme();
    let Some(osd) = &m.osd else { return };
    let r = Rect::new(EDGE, EDGE, v.p.width() as f32 - EDGE * 2.0, 52.0);
    v.panel(r, 26.0);
    v.areas.clear();
    icon(v.p, osd.icon, r.x + 30.0, r.mid().1, 20.0, c.text);
    match osd.level {
        Some(level) => {
            let bar = Rect::new(r.x + 54.0, r.mid().1 - 3.0, r.w - 54.0 - 60.0, 6.0);
            bar.fill(v.p, 3.0, c.hover);
            let w = (bar.w * level.clamp(0.0, 1.0)).max(6.0);
            Rect::new(bar.x, bar.y, w, 6.0).fill(v.p, 3.0, if osd.text == "Off" { c.muted } else { c.accent });
            v.t.right(v.p, &osd.text, r.right() - 20.0, r.mid().1, 13.0, c.text);
        }
        None => v.t.draw(v.p, &v.t.fit(&osd.text, 13.0, r.w - 74.0), r.x + 54.0, r.mid().1, 13.0, c.text),
    }
}

/// The clips that match what was typed, as positions in the whole list.
pub fn matching(m: &Model) -> Vec<usize> {
    let query = m.field.text().to_lowercase();
    (0..m.clips.len()).filter(|&i| query.is_empty() || m.clips[i].to_lowercase().contains(&query)).collect()
}

pub const CLIP: f32 = 48.0;

pub fn clipboard(v: &mut Canvas, m: &mut Model) {
    let c = theme();
    let t = v.t;
    let body = Rect::new(EDGE, EDGE, v.p.width() as f32 - EDGE * 2.0, v.p.height() as f32 - EDGE * 2.0);
    v.panel(body, 18.0);
    t.bold(v.p, "Clipboard", body.x + 18.0, body.y + 28.0, 15.0, c.text);
    if !m.clips.is_empty() {
        v.link(body.right() - 12.0, body.y + 28.0, "Clear", Act::ClearClips);
    }
    let field = Rect::new(body.x + 14.0, body.y + 50.0, body.w - 28.0, 36.0);
    v.put(field, Act::Field);
    m.field.draw_boxed(v.p, t, field, 13.0, "Type to search", true);
    let view = Rect::new(body.x + 10.0, field.bottom() + 8.0, body.w - 20.0, body.bottom() - field.bottom() - 50.0);
    let shown = matching(m);
    m.selected = m.selected.min(shown.len().saturating_sub(1));
    if shown.is_empty() {
        let text = match (m.config.on("clipboard_history"), m.clips.is_empty()) {
            (false, _) => "Remembering copied text is turned off in Settings",
            (_, true) => "What you copy shows up here",
            _ => "Nothing matches",
        };
        t.centre(v.p, text, view.mid().0, view.mid().1, 13.0, c.muted, Weight::Regular);
    }
    m.scroll.fit(view, shown.len() as f32 * CLIP);
    let offset = m.scroll.offset;
    v.clip(view, |v| {
        for (row, &i) in shown.iter().enumerate() {
            let r = Rect::new(view.x, view.y + row as f32 * CLIP - offset, view.w - 6.0, CLIP);
            if r.bottom() < view.y || r.y > view.bottom() {
                continue;
            }
            let hot = v.put_in(view, r, Act::Clip(i));
            let drop = Rect::new(r.right() - 34.0, r.y + 10.0, 28.0, 28.0);
            let dropping = v.put_in(view, drop, Act::Forget(i));
            if row == m.selected || hot || dropping {
                r.inset(2.0).fill(v.p, 10.0, if row == m.selected { c.selected() } else { c.raised });
            }
            let text = &m.clips[i];
            let lines = text.trim().lines().count();
            let first = text.trim().lines().next().unwrap_or("").trim();
            let detail = if lines > 1 { count(lines, "line") } else { String::new() };
            // Only what fits is worth measuring; clips can be very long.
            let start: String = first.chars().take(160).collect();
            let y = if detail.is_empty() { r.mid().1 } else { r.mid().1 - 8.0 };
            t.draw(v.p, &t.fit(&start, 13.0, r.w - 60.0), r.x + 14.0, y, 13.0, c.text);
            t.draw(v.p, &detail, r.x + 14.0, r.mid().1 + 10.0, 11.0, c.muted);
            if row == m.selected || hot || dropping {
                if dropping {
                    drop.fill(v.p, 8.0, c.hover);
                }
                icon(v.p, "close", drop.mid().0, drop.mid().1, 13.0, c.muted);
            }
        }
    });
    m.scroll.draw(v.p);
    line(v.p, body.x, body.bottom() - 36.0, body.w);
    t.draw(v.p, "Enter copies it again. Then paste as usual.", body.x + 18.0, body.bottom() - 18.0, 11.5, c.muted);
}

pub fn help(v: &mut Canvas, m: &mut Model) -> f32 {
    let c = theme();
    let t = v.t;
    let w = v.p.width() as f32 - EDGE * 2.0;
    let modifier = shortcuts::modifier(&m.config, !m.nested);
    let rows = shortcuts::list(&shortcuts::custom(), modifier);
    let mut groups: Vec<(&str, Vec<(&str, &str)>)> = Vec::new();
    for (group, keys, what) in &rows {
        match groups.iter_mut().find(|g| g.0 == group) {
            Some(g) => g.1.push((keys, what)),
            None => groups.push((group, vec![(keys, what)])),
        }
    }
    // Fill the shorter of two columns each time.
    const LINE: f32 = 25.0;
    let tall = |g: &(&str, Vec<_>)| 44.0 + g.1.len() as f32 * LINE;
    let mut columns: [(f32, Vec<usize>); 2] = Default::default();
    for (i, group) in groups.iter().enumerate() {
        let at = usize::from(columns[1].0 < columns[0].0);
        columns[at].0 += tall(group);
        columns[at].1.push(i);
    }
    let content = columns[0].0.max(columns[1].0);
    let height = (content + 72.0).min(v.p.height() as f32 - EDGE * 2.0);
    let body = Rect::new(EDGE, EDGE, w, height);
    v.panel(body, 18.0);
    t.bold(v.p, "Keyboard shortcuts", body.x + 24.0, body.y + 31.0, 16.0, c.text);
    v.link(body.right() - 18.0, body.y + 31.0, "Change them", Act::Settings("Shortcuts"));
    let view = Rect::new(body.x + 12.0, body.y + 54.0, w - 24.0, height - 66.0);
    m.scroll.fit(view, content);
    let offset = m.scroll.offset;
    let half = view.w / 2.0;
    v.clip(view, |v| {
        for (side, (_, list)) in columns.iter().enumerate() {
            let x = view.x + side as f32 * half + 12.0;
            let mut y = view.y - offset;
            for &g in list {
                let (name, rows) = &groups[g];
                t.bold(v.p, name, x, y + 18.0, 12.5, c.accent);
                y += 34.0;
                for (keys, what) in rows {
                    let mut right = x + 164.0;
                    // Each key looks like a key.
                    for key in keys.rsplit(" + ") {
                        let kw = t.width(key, 11.0) + 13.0;
                        right -= kw;
                        let r = Rect::new(right, y + 2.0, kw, 20.0);
                        r.fill(v.p, 5.0, c.raised);
                        r.outline(v.p, 5.0, 1.0, c.border);
                        t.centre(v.p, key, r.mid().0, r.mid().1, 11.0, c.text, Weight::Regular);
                        right -= 4.0;
                    }
                    t.draw(v.p, &t.fit(what, 12.5, half - 200.0), x + 178.0, y + 12.0, 12.5, c.text);
                    y += LINE;
                }
                y += 10.0;
            }
        }
    });
    m.scroll.draw(v.p);
    height + EDGE * 2.0
}

pub fn power(v: &mut Canvas, m: &Model) {
    let c = theme();
    let t = v.t;
    let body = Rect::new(EDGE, EDGE, v.p.width() as f32 - EDGE * 2.0, v.p.height() as f32 - EDGE * 2.0);
    v.panel(body, 22.0);
    let open = m.windows.len();
    let text = match open {
        0 => "What would you like to do?".to_string(),
        n => format!("What would you like to do? {} still open.", if n == 1 { "1 window is".into() } else { format!("{n} windows are") }),
    };
    t.centre(v.p, &text, body.mid().0, body.y + 28.0, 13.5, c.muted, Weight::Regular);
    let cell = (body.w - 40.0) / POWER.len() as f32;
    for (i, (what, name, label)) in POWER.iter().enumerate() {
        let r = Rect::new(body.x + 20.0 + i as f32 * cell, body.y + 52.0, cell, 118.0);
        let hot = v.put(r, Act::Power(*what));
        let picked = m.selected == i;
        if picked || hot {
            r.inset(3.0).fill(v.p, 16.0, if picked { c.selected() } else { c.raised });
        }
        let disc = Rect::new(r.mid().0 - 27.0, r.y + 15.0, 54.0, 54.0);
        disc.fill(v.p, 27.0, if picked { c.accent } else { c.hover });
        icon(v.p, name, disc.mid().0, disc.mid().1, 24.0, if picked { c.ink } else { c.text });
        t.centre(v.p, label, r.mid().0, r.y + 90.0, 13.0, c.text, if picked { Weight::Bold } else { Weight::Regular });
    }
}
