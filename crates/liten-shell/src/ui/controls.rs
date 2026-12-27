use liten_draw::{alpha, arc, icon, image_cover, theme, Weight};
use liten_win::{
    widgets::{button, toggle, Style},
    Rect,
};

use super::{bar::volume_icon, outlined, Canvas, EDGE};
use crate::{
    model::{Act, Kind, Model, Page, Slider},
    sys::Link,
};

pub const WIDTH: f32 = 372.0;
const PAD: f32 = 14.0;
const ITEM: f32 = 46.0;

pub fn draw(v: &mut Canvas, m: &mut Model) -> f32 {
    // The background needs the height, so lay out once without showing it.
    let height = layout(v, m, false);
    let c = theme();
    v.areas.clear();
    tiny_clear(v);
    v.panel(Rect::new(EDGE, EDGE, WIDTH, height), 18.0);
    layout(v, m, true);
    if let Some(trouble) = &m.trouble {
        // Over the bottom, so that nothing jumps.
        let lines = v.t.wrap(trouble, 12.0, WIDTH - 80.0, 2);
        let h = 20.0 + lines.len() as f32 * 16.0;
        let r = Rect::new(EDGE + PAD, EDGE + height - h - PAD, WIDTH - PAD * 2.0, h);
        r.fill(v.p, 10.0, alpha(c.solid, 255));
        r.fill(v.p, 10.0, alpha(c.danger, 50));
        r.outline(v.p, 10.0, 1.0, c.danger);
        icon(v.p, "warning", r.x + 20.0, r.mid().1, 16.0, c.danger);
        for (i, text) in lines.iter().enumerate() {
            v.t.draw(v.p, text, r.x + 38.0, r.y + 18.0 + i as f32 * 16.0, 12.0, c.text);
        }
    }
    height + EDGE * 2.0
}

fn tiny_clear(v: &mut Canvas) {
    v.p.pixels().data_mut().fill(0);
}

/// Draws the page and returns how tall it is. The panel's top left corner is at (EDGE, EDGE).
fn layout(v: &mut Canvas, m: &mut Model, real: bool) -> f32 {
    match m.page {
        Page::Main => main(v, m, real),
        page => sub(v, m, page),
    }
}

/// A tile that turns something on or off. With `more`, only its icon does; the rest opens a page.
fn tile(v: &mut Canvas, r: Rect, name: &str, label: &str, detail: &str, on: bool, act: Act, more: Option<Page>) {
    let c = theme();
    let t = v.t;
    let hot = v.put(r, more.map_or(act.clone(), Act::Page));
    r.fill(v.p, 13.0, if hot { c.hover } else { c.raised });
    let disc = Rect::new(r.x + 10.0, r.y + 10.0, 36.0, 36.0);
    let lit = more.is_some() && v.put(Rect::new(r.x, r.y, 52.0, r.h), act);
    disc.fill(v.p, 18.0, if on { c.accent } else { c.hover });
    if lit {
        disc.outline(v.p, 18.0, 2.0, alpha(c.text, 120));
    }
    icon(v.p, name, disc.mid().0, disc.mid().1, 18.0, if on { c.ink } else { c.text });
    let room = r.w - 62.0 - if more.is_some() { 18.0 } else { 0.0 };
    t.bold(v.p, &t.fit(label, 13.0, room), r.x + 56.0, r.y + 20.0, 13.0, c.text);
    t.draw(v.p, &t.fit(detail, 11.5, room), r.x + 56.0, r.y + 37.0, 11.5, c.muted);
    if more.is_some() {
        icon(v.p, "right", r.right() - 14.0, r.mid().1, 14.0, c.muted);
    }
}

fn slider_card(v: &mut Canvas, r: Rect, name: &str, value: f32, dim: bool, mute: Act, act: Act, more: Option<Page>) {
    let c = theme();
    r.fill(v.p, 13.0, c.raised);
    let b = Rect::new(r.x + 7.0, r.y + 6.0, 34.0, r.h - 12.0);
    if mute != Act::Nothing && v.put(b, mute) {
        b.fill(v.p, 9.0, c.hover);
    }
    icon(v.p, name, b.mid().0, b.mid().1, 18.0, if dim { c.muted } else { c.text });
    let tail = if more.is_some() { 78.0 } else { 52.0 };
    v.slider(Rect::new(r.x + 48.0, r.mid().1 - 10.0, r.w - 48.0 - tail, 20.0), value, dim, act);
    let end = r.right() - tail + 44.0;
    v.t.right(v.p, &format!("{}%", (value * 100.0).round()), end, r.mid().1, 12.0, c.muted);
    if let Some(page) = more {
        let b = Rect::new(r.right() - 32.0, r.y + 6.0, 27.0, r.h - 12.0);
        if v.put(b, Act::Page(page)) {
            b.fill(v.p, 9.0, c.hover);
        }
        icon(v.p, "right", b.mid().0, b.mid().1, 14.0, c.muted);
    }
}

fn main(v: &mut Canvas, m: &mut Model, real: bool) -> f32 {
    let c = theme();
    let t = v.t;
    let (x, w) = (EDGE + PAD, WIDTH - PAD * 2.0);
    let mut y = EDGE + PAD;

    // Who we are, how long the battery lasts, and the way out
    let (title, detail) = match m.status.battery {
        Some(b) => {
            let time = b.minutes.map(|n| if n >= 60 { format!("{} h {} min", n / 60, n % 60) } else { format!("{n} min") });
            let detail = match (b.charging, time) {
                (true, Some(time)) => format!("Full in {time}"),
                (true, None) => "Plugged in".into(),
                (false, Some(time)) => format!("{time} left"),
                _ => "On battery".into(),
            };
            (format!("Battery {}%", b.percent), detail)
        }
        None => (m.status.clock.split("   ").next().unwrap_or("").to_string(), String::new()),
    };
    if detail.is_empty() {
        t.bold(v.p, &title, x + 4.0, y + 18.0, 15.0, c.text);
    } else {
        t.bold(v.p, &title, x + 4.0, y + 11.0, 14.0, c.text);
        t.draw(v.p, &detail, x + 4.0, y + 28.0, 11.5, c.muted);
    }
    for (i, (name, act)) in [("power", Act::Open(Kind::Power)), ("lock", Act::Lock), ("gear", Act::Settings("")), ("camera", Act::Screenshot(""))].into_iter().enumerate() {
        v.round_button(x + w - 18.0 - i as f32 * 42.0, y + 18.0, 17.0, name, act);
    }
    y += 50.0;

    let half = (w - 10.0) / 2.0;
    let mut tiles: Vec<(&str, String, String, bool, Act, Option<Page>)> = Vec::new();
    match m.radios.wifi {
        Some(on) => {
            let detail = match (&m.radios.network, on) {
                (Some(name), true) => name.clone(),
                (_, true) => "Not connected".into(),
                _ => "Off".into(),
            };
            tiles.push((if on { "wifi" } else { "wifi-off" }, "Wi‑Fi".into(), detail, on, Act::Wifi, Some(Page::Wifi)));
        }
        None => {
            let on = m.status.link != Link::Down;
            let detail = m.radios.network.clone().unwrap_or_else(|| if on { "Connected".into() } else { "Not connected".into() });
            tiles.push(("wired", "Network".into(), detail, on, Act::Nothing, None));
        }
    }
    if let Some(on) = m.radios.bluetooth {
        let detail = if on { m.radios.device.clone().unwrap_or_else(|| "On".into()) } else { "Off".into() };
        tiles.push(("bluetooth", "Bluetooth".into(), detail, on, Act::Bluetooth, Some(Page::Bluetooth)));
    }
    let word = |on: bool| if on { "On".to_string() } else { "Off".into() };
    let (quiet, night, dark) = (m.config.on("dnd"), m.config.on("night_light"), m.config.get("theme") != "light");
    tiles.push((if quiet { "bell-off" } else { "bell" }, "Do not disturb".into(), word(quiet), quiet, Act::Quiet, None));
    tiles.push(("sun", "Night light".into(), word(night), night, Act::NightLight, None));
    tiles.push(("moon", "Dark mode".into(), word(dark), dark, Act::Dark, None));
    tiles.push(("tiling", "Tiling".into(), word(m.tiling), m.tiling, Act::Tiling, None));
    if m.may_sleep() {
        tiles.push(("cup", "Caffeine".into(), if m.caffeine { "Staying awake".into() } else { "Off".into() }, m.caffeine, Act::Caffeine, None));
    }
    if let Some(profile) = &m.radios.profile {
        let (name, on) = match profile.as_str() {
            "performance" => ("Performance", true),
            "power-saver" => ("Saving power", true),
            _ => ("Balanced", false),
        };
        tiles.push(("gauge", "Power mode".into(), name.into(), on, Act::Profile, None));
    }
    // An odd one out would leave a hole.
    let lone = tiles.len() % 2 == 1;
    let last = tiles.len() - 1;
    for (i, (name, label, detail, on, act, more)) in tiles.into_iter().enumerate() {
        let wide = lone && i == last;
        let r = Rect::new(x + (i % 2) as f32 * (half + 10.0), y + (i / 2) as f32 * 66.0, if wide { w } else { half }, 56.0);
        tile(v, r, name, &label, &detail, on, act, more);
    }
    y += last.div_euclid(2) as f32 * 66.0 + 66.0;

    if let Some(volume) = m.sound.volume {
        let r = Rect::new(x, y, w, ITEM);
        slider_card(v, r, volume_icon(volume, m.sound.muted), volume, m.sound.muted, Act::Mute, Act::Slide(Slider::Volume), Some(Page::Sound));
        y += ITEM + 10.0;
    }
    if let Some(value) = m.brightness {
        slider_card(v, Rect::new(x, y, w, ITEM), "sun", value, false, Act::Nothing, Act::Slide(Slider::Brightness), None);
        y += ITEM + 10.0;
    }

    if let Some(track) = &m.track {
        let r = Rect::new(x, y, w, 70.0);
        r.fill(v.p, 13.0, c.raised);
        let art = Rect::new(x + 10.0, y + 10.0, 50.0, 50.0);
        match &track.art {
            Some(img) if real => image_cover(v.p, img, art.x, art.y, art.w, art.h, 8.0),
            _ => {
                art.fill(v.p, 8.0, c.hover);
                icon(v.p, "music", art.mid().0, art.mid().1, 22.0, c.muted);
            }
        }
        let room = w - 70.0 - 116.0;
        t.bold(v.p, &t.fit(&track.title, 13.0, room), x + 70.0, y + 26.0, 13.0, c.text);
        let by = if track.artist.is_empty() { &track.player } else { &track.artist };
        t.draw(v.p, &t.fit(by, 11.5, room), x + 70.0, y + 45.0, 11.5, c.muted);
        for (i, (name, act)) in [("previous", "Previous"), (if track.playing { "pause" } else { "play" }, "PlayPause"), ("next", "Next")].into_iter().enumerate() {
            let b = Rect::new(x + w - 112.0 + i as f32 * 35.0, y + 18.0, 34.0, 34.0);
            if v.put(b, Act::Media(act)) {
                b.fill(v.p, 17.0, c.hover);
            }
            icon(v.p, name, b.mid().0, b.mid().1, 18.0, c.text);
        }
        y += 80.0;
    }

    // Load
    let r = Rect::new(x, y, w, 62.0);
    r.fill(v.p, 13.0, c.raised);
    let mut meters = vec![("Processor", m.stats.cpu, format!("{}%", (m.stats.cpu * 100.0).round())), ("Memory", m.stats.memory, format!("{}%", (m.stats.memory * 100.0).round())), ("Disk", m.stats.disk, format!("{}%", (m.stats.disk * 100.0).round()))];
    if let Some(heat) = m.stats.temperature {
        meters.push(("Heat", (heat - 20.0) / 80.0, format!("{}°", heat.round())));
    }
    let each = w / meters.len() as f32;
    for (i, (name, value, text)) in meters.iter().enumerate() {
        let left = x + i as f32 * each + 10.0;
        let tint = if *value > 0.9 { c.danger } else if *value > 0.75 { c.warning } else { c.accent };
        t.draw(v.p, name, left, y + 17.0, 11.0, c.muted);
        t.bold(v.p, text, left, y + 34.0, 13.5, c.text);
        Rect::new(left, y + 48.0, each - 20.0, 4.0).fill(v.p, 2.0, c.hover);
        Rect::new(left, y + 48.0, ((each - 20.0) * value.clamp(0.0, 1.0)).max(4.0), 4.0).fill(v.p, 2.0, tint);
    }
    y + 62.0 + PAD - EDGE
}

/// The bars of a wireless signal, as an arc that fills up.
fn signal(v: &mut Canvas, x: f32, y: f32, value: f32, on: bool) {
    let c = theme();
    icon(v.p, "wifi", x, y, 18.0, alpha(c.muted, 90));
    let tint = if on { c.accent } else { c.text };
    icon(v.p, "wifi", x, y, 18.0, alpha(tint, (90.0 + 165.0 * value.clamp(0.0, 1.0)) as u8));
}

fn sub(v: &mut Canvas, m: &mut Model, page: Page) -> f32 {
    let c = theme();
    let t = v.t;
    let (x, w) = (EDGE + PAD, WIDTH - PAD * 2.0);
    let mut y = EDGE + PAD;
    v.round_button(x + 17.0, y + 17.0, 17.0, "left", Act::Page(Page::Main));
    let (title, on, act) = match page {
        Page::Wifi => ("Wi‑Fi", m.radios.wifi, Act::Wifi),
        Page::Bluetooth => ("Bluetooth", m.radios.bluetooth, Act::Bluetooth),
        _ => ("Sound", None, Act::Nothing),
    };
    t.bold(v.p, title, x + 46.0, y + 17.0, 15.0, c.text);
    if let Some(on) = on {
        let r = Rect::new(x + w - 44.0, y + 6.0, 44.0, 24.0);
        v.put(r, act);
        toggle(v.p, r.x + 2.0, r.y, on);
    }
    y += 48.0;

    if page == Page::Sound {
        if let Some(volume) = m.sound.volume {
            slider_card(v, Rect::new(x, y, w, ITEM), volume_icon(volume, m.sound.muted), volume, m.sound.muted, Act::Mute, Act::Slide(Slider::Volume), None);
            y += ITEM + 14.0;
        }
        t.bold(v.p, "Play through", x + 4.0, y + 8.0, 12.0, c.muted);
        y += 24.0;
        for i in 0..m.sinks.len() {
            let sink = m.sinks[i].clone();
            let r = Rect::new(x, y, w, 40.0);
            let hot = v.put(r, Act::Sink(sink.id));
            if sink.active || hot {
                r.fill(v.p, 10.0, if sink.active { c.selected() } else { c.raised });
            }
            icon(v.p, "headphones", x + 20.0, r.mid().1, 17.0, if sink.active { c.accent } else { c.text });
            t.draw(v.p, &t.fit(&sink.name, 13.0, w - 80.0), x + 40.0, r.mid().1, 13.0, c.text);
            if sink.active {
                icon(v.p, "check", r.right() - 20.0, r.mid().1, 16.0, c.accent);
            }
            y += 42.0;
        }
        if let Some(mic) = m.sound.mic {
            y += 8.0;
            t.bold(v.p, "Microphone", x + 4.0, y + 8.0, 12.0, c.muted);
            y += 24.0;
            slider_card(v, Rect::new(x, y, w, ITEM), if m.sound.mic_muted { "mic-off" } else { "mic" }, mic, m.sound.mic_muted, Act::MuteMic, Act::Slide(Slider::Mic), None);
            y += ITEM;
        }
        return y + PAD - EDGE;
    }

    // A list of networks or devices
    struct Item {
        name: String,
        detail: String,
        active: bool,
        signal: Option<f32>,
        locked: bool,
    }
    let busy = |name: &str| m.busy.as_deref() == Some(name);
    let items: Option<Vec<Item>> = match page {
        Page::Wifi => m.networks.as_ref().map(|list| {
            let item = |n: &crate::sys::Network| Item {
                name: n.name.clone(),
                detail: match () {
                    _ if busy(&n.name) => if n.active { "Leaving…" } else { "Connecting…" },
                    _ if n.active => "Connected",
                    _ if n.saved => "Saved",
                    _ => "",
                }
                .into(),
                active: n.active,
                signal: Some(n.signal),
                locked: n.secure && !n.saved,
            };
            list.iter().map(item).collect()
        }),
        _ => m.devices.as_ref().map(|list| {
            let item = |d: &crate::sys::Device| Item {
                name: d.name.clone(),
                detail: match () {
                    _ if busy(&d.address) => "One moment…",
                    _ if d.connected => "Connected",
                    _ if !d.paired => "New. Click to pair",
                    _ => "",
                }
                .into(),
                active: d.connected,
                signal: None,
                locked: false,
            };
            list.iter().map(item).collect()
        }),
    };
    let rows = 7.0f32.min(((m.screen.1 - 250.0) / ITEM).floor()).max(3.0);
    let view = Rect::new(x, y, w, rows * ITEM);
    let message = |v: &mut Canvas, text: &str| t.centre(v.p, text, view.mid().0, view.mid().1, 13.0, c.muted, Weight::Regular);
    match &items {
        _ if on == Some(false) => message(v, "Turned off"),
        None => message(v, "Looking around…"),
        Some(list) if list.is_empty() => message(v, if page == Page::Wifi { "No networks found" } else { "No devices are paired yet" }),
        Some(list) => {
            let asking = |name: &str| page == Page::Wifi && m.joining.as_deref() == Some(name);
            let extra = if m.joining.is_some() { 46.0 } else { 0.0 };
            m.scroll.fit(view, list.len() as f32 * ITEM + extra);
            let wide = if list.len() as f32 * ITEM + extra > view.h { view.w - 12.0 } else { view.w };
            let mut at = view.y - m.scroll.offset;
            v.clip(view, |v| {
            for (i, item) in list.iter().enumerate() {
                let open = asking(&item.name);
                let r = Rect::new(view.x, at, wide, ITEM - 2.0 + if open { 46.0 } else { 0.0 });
                at = r.bottom() + 2.0;
                if r.bottom() < view.y || r.y > view.bottom() {
                    continue;
                }
                let head = Rect::new(r.x, r.y, r.w, ITEM - 2.0);
                let hot = v.put_in(view, head, if page == Page::Wifi { Act::Network(i) } else { Act::Device(i) });
                if item.active || hot || open {
                    r.fill(v.p, 10.0, if item.active { c.selected() } else { c.raised });
                }
                let mid = head.mid().1;
                match item.signal {
                    Some(value) => signal(v, x + 20.0, mid, value, item.active),
                    None => icon(v.p, "headphones", x + 20.0, mid, 17.0, if item.active { c.accent } else { c.text }),
                }
                let room = w - 90.0;
                if item.detail.is_empty() {
                    t.draw(v.p, &t.fit(&item.name, 13.0, room), x + 40.0, mid, 13.0, c.text);
                } else {
                    t.draw(v.p, &t.fit(&item.name, 13.0, room), x + 40.0, mid - 8.0, 13.0, c.text);
                    t.draw(v.p, &item.detail, x + 40.0, mid + 9.0, 11.0, c.muted);
                }
                if item.active {
                    icon(v.p, "check", r.right() - 24.0, mid, 16.0, c.accent);
                } else if item.locked {
                    icon(v.p, "lock", r.right() - 24.0, mid, 14.0, c.muted);
                }
                if open {
                    let f = Rect::new(x + 10.0, head.bottom() - 2.0, r.w - 108.0, 34.0);
                    v.put_in(view, f, Act::Field);
                    m.field.draw_boxed(v.p, t, f, 13.0, "Password", true);
                    let b = Rect::new(r.right() - 90.0, f.y, 80.0, 34.0);
                    let hot = v.put_in(view, b, Act::Join);
                    button(v.p, t, b, "Join", Style::Primary, hot);
                }
            }
            });
            m.scroll.draw(v.p);
        }
    }
    y = view.bottom() + 8.0;
    let r = Rect::new(x, y, w, 34.0);
    if page == Page::Wifi {
        t.draw(v.p, if m.radios.network.is_some() { "Click the network in use to leave it" } else { "" }, r.x + 4.0, r.mid().1, 11.5, c.muted);
    } else {
        outlined(v.p, Rect::new(r.x, r.y, r.w, r.h), 9.0, c.raised);
        v.put(r, Act::Scan);
        t.centre(v.p, if m.scanning { "Looking for devices…" } else { "Look for new devices" }, r.mid().0, r.mid().1, 12.5, c.text, Weight::Regular);
    }
    r.bottom() + PAD - EDGE
}

/// A ring with a figure in it, for the desktop.
pub fn ring(v: &mut Canvas, x: f32, y: f32, r: f32, value: f32, text: &str) {
    let c = theme();
    arc(v.p, x, y, r, 5.0, 1.0, alpha(c.text, 30));
    arc(v.p, x, y, r, 5.0, value, if value > 0.9 { c.danger } else { c.accent });
    v.t.centre(v.p, text, x, y, 12.5, c.text, Weight::Bold);
}
