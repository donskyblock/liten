use liten_draw::{alpha, battery_icon, icon, image, mix, round_rect, theme, Weight};
use liten_win::Rect;

use super::Canvas;
use crate::{
    model::{Act, Kind, Model},
    sys::Link,
};

pub const BAR_H: u32 = 42;
const TOP: f32 = 6.0;
const TALL: f32 = 32.0;
const MID: f32 = TOP + TALL / 2.0;

/// The volume icon that suits a level.
pub fn volume_icon(level: f32, muted: bool) -> &'static str {
    match level {
        _ if muted => "volume-off",
        l if l <= 0.0 => "volume-off",
        l if l < 0.4 => "volume-low",
        _ => "volume",
    }
}

pub fn draw(v: &mut Canvas, m: &mut Model) {
    let c = theme();
    let t = v.t;
    let w = v.p.width() as f32;
    let solid = m.config.get("bar_style") == "solid";
    if solid {
        round_rect(v.p, 0.0, 0.0, w, BAR_H as f32, 0.0, c.base);
    }
    let island = |v: &mut Canvas, x: f32, w: f32| {
        if !solid {
            Rect::new(x, TOP, w, TALL).fill(v.p, 11.0, c.base);
            Rect::new(x, TOP, w, TALL).outline(v.p, 11.0, 1.0, c.border);
        }
    };
    let glow = |v: &mut Canvas, r: Rect| r.fill(v.p, 9.0, alpha(c.text, 26));

    // Menu, workspaces and tiling
    let spaces = 5.0 * 26.0;
    island(v, 8.0, 38.0 + spaces + 42.0);
    let r = Rect::new(11.0, TOP + 3.0, 32.0, TALL - 6.0);
    // Reaching into the corner of the screen is easy to hit.
    if v.put(Rect::new(0.0, 0.0, 44.0, BAR_H as f32), Act::Open(Kind::Launcher)) {
        glow(v, r);
    }
    icon(v.p, "leaf", r.mid().0, MID, 18.0, c.accent);
    for n in 1..=5u8 {
        let r = Rect::new(46.0 + 26.0 * (n - 1) as f32, TOP + 4.0, 24.0, TALL - 8.0);
        let hot = v.put(Rect::new(r.x - 1.0, 0.0, 26.0, BAR_H as f32), Act::Workspace(n));
        let here = n == m.active;
        let urgent = m.windows.iter().any(|w| w.workspace == n && w.urgent);
        if here {
            r.fill(v.p, 8.0, c.accent);
        } else if hot {
            glow(v, r);
        }
        let ink = match (here, urgent, m.occupied.contains(&n)) {
            (true, ..) => c.ink,
            (_, true, _) => c.danger,
            (_, _, true) => c.text,
            _ => alpha(c.muted, 130),
        };
        t.centre(v.p, &n.to_string(), r.mid().0, MID, 13.0, ink, if here { Weight::Bold } else { Weight::Regular });
    }
    let r = Rect::new(48.0 + spaces, TOP + 3.0, 32.0, TALL - 6.0);
    if v.put(r, Act::Tiling) {
        glow(v, r);
    }
    icon(v.p, if m.tiling { "tiling" } else { "floating" }, r.mid().0, MID, 17.0, if m.tiling { c.accent } else { c.muted });
    let left = 8.0 + 38.0 + spaces + 42.0 + 8.0;

    // Clock, with what is waiting next to it
    let quiet = m.config.on("dnd");
    let text = m.status.clock.clone();
    let tw = t.measure(&text, 13.5, Weight::Bold);
    let extra = if m.unread > 0 { 26.0 } else { 0.0 } + if quiet { 24.0 } else { 0.0 } + if m.caffeine { 24.0 } else { 0.0 };
    let cw = tw + 30.0 + extra;
    // In the middle, unless a narrow display has no room for that.
    let r = Rect::new(((w - cw) / 2.0).round().max(left), TOP, cw, TALL);
    island(v, r.x, r.w);
    if v.put(Rect::new(r.x, 0.0, r.w, BAR_H as f32), Act::Open(Kind::Calendar)) {
        glow(v, r.inset(3.0));
    }
    t.bold(v.p, &text, r.x + 15.0, MID, 13.5, c.text);
    let mut x = r.x + 15.0 + tw + 6.0;
    if quiet {
        icon(v.p, "bell-off", x + 10.0, MID, 15.0, c.muted);
        x += 24.0;
    }
    if m.caffeine {
        icon(v.p, "cup", x + 10.0, MID, 15.0, c.accent);
        x += 24.0;
    }
    if m.unread > 0 {
        round_rect(v.p, x + 1.0, MID - 9.0, 19.0, 18.0, 9.0, c.accent);
        let n = if m.unread > 9 { "9+".into() } else { m.unread.to_string() };
        t.centre(v.p, &n, x + 10.5, MID, 11.0, c.ink, Weight::Bold);
    }
    let clock = r;

    // What is in front
    if let Some(window) = m.focused() {
        let app = m.app_of(&window.app_id);
        let name = app.map_or(window.app_id.as_str(), |a| a.name.as_str());
        let title = if window.title.is_empty() { name } else { window.title.as_str() };
        let room = (clock.x - left - 60.0).min(340.0);
        if room > 80.0 {
            let title = t.fit(title, 13.0, room);
            let r = Rect::new(left, TOP, t.width(&title, 13.0) + 46.0, TALL);
            island(v, r.x, r.w);
            if v.put(r, Act::Overview) {
                glow(v, r.inset(3.0));
            }
            match app.and_then(|a| a.icon.as_ref()) {
                Some(img) => image(v.p, img, left + 10.0, MID - 9.0, 18.0),
                None => icon(v.p, "window", left + 19.0, MID, 16.0, c.muted),
            }
            t.draw(v.p, &title, left + 35.0, MID, 13.0, c.text);
        }
    }

    // Network, sound and power, from the right
    let percent = m.status.battery.map(|b| format!("{}%", b.percent));
    let bluetooth = m.radios.device.is_some();
    let sw = 74.0 + if bluetooth { 26.0 } else { 0.0 } + percent.as_ref().map_or(0.0, |p| t.width(p, 12.5) + 40.0);
    let r = Rect::new(w - 8.0 - sw, TOP, sw, TALL);
    island(v, r.x, r.w);
    if v.put(Rect::new(r.x, 0.0, w - r.x, BAR_H as f32), Act::Open(Kind::Controls)) {
        glow(v, r.inset(3.0));
    }
    let mut x = r.x + 23.0;
    let (name, ink) = match m.status.link {
        Link::Down => ("wifi-off", c.muted),
        Link::Wired => ("wired", c.text),
        Link::Wifi(_) => ("wifi", c.text),
    };
    icon(v.p, name, x, MID, 17.0, ink);
    if bluetooth {
        x += 26.0;
        icon(v.p, "bluetooth", x, MID, 16.0, c.text);
    }
    x += 28.0;
    let level = m.sound.volume.unwrap_or(0.0);
    let off = m.sound.muted || m.sound.volume.is_none();
    icon(v.p, volume_icon(level, off), x, MID, 17.0, if off { c.muted } else { c.text });
    if let (Some(battery), Some(percent)) = (m.status.battery, percent) {
        x += 32.0;
        let tint = match battery.percent {
            _ if battery.charging => c.success,
            0..=15 => c.danger,
            _ => c.text,
        };
        battery_icon(v.p, x, MID, battery.percent, battery.charging, tint);
        t.draw(v.p, &percent, x + 17.0, MID, 12.5, c.text);
    }

    // Impossible to miss, and a click ends it
    let mut edge = r.x - 8.0;
    if m.sharing {
        let long = t.measure("Sharing", 12.5, Weight::Bold) + 62.0;
        // Without the word on a narrow display.
        let (label, sw) = if edge - long < clock.right() + 8.0 { ("", 56.0) } else { ("Sharing", long) };
        let r = Rect::new(edge - sw, TOP, sw, TALL);
        let hot = v.put(Rect::new(r.x, 0.0, r.w, BAR_H as f32), Act::StopSharing);
        r.fill(v.p, 11.0, if hot { mix(c.danger, c.text, 0.18) } else { c.danger });
        icon(v.p, "displays", r.x + 18.0, MID, 16.0, c.ink);
        t.bold(v.p, label, r.x + 32.0, MID, 12.5, c.ink);
        icon(v.p, "close", r.right() - 15.0, MID, 14.0, c.ink);
        edge = r.x - 8.0;
    }

    // Programs that sit in the tray
    if !m.tray.is_empty() {
        let tw = m.tray.len() as f32 * 28.0 + 8.0;
        let left = edge - tw;
        island(v, left, tw);
        for (i, item) in m.tray.iter().enumerate() {
            let r = Rect::new(left + 4.0 + 28.0 * i as f32, TOP + 3.0, 28.0, TALL - 6.0);
            if v.put(r, Act::Tray(item.key.clone())) {
                glow(v, r);
            }
            match &item.icon {
                Some(img) => image(v.p, img, r.mid().0 - 9.0, MID - 9.0, 18.0),
                None => {
                    let letter: String = item.title.chars().next().unwrap_or('?').to_uppercase().collect();
                    t.centre(v.p, &letter, r.mid().0, MID, 13.0, c.text, Weight::Bold);
                }
            }
        }
    }
}
