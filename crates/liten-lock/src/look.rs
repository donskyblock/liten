//! What is on the lock screen, and how it is drawn: the clock with what is new, and the password.

use std::time::Instant;

use liten_draw::{
    alpha, arc, battery_icon, circle, glass, gradient_rect, icon, image_cover, image_in,
    lock::{Notice, Notices, User},
    mix, theme, Rgba, Sheet, Text, Weight,
};
use liten_win::{KeyEvent, Keysym, Modifiers, Rect};
use tiny_skia::Pixmap;

use crate::{back::Back, pam::Secret};

pub const WHITE: Rgba = [255, 255, 255, 255];
const WRONG: Rgba = [255, 150, 160, 255];
/// Seconds for going from the clock to the password.
const RAISE: f32 = 0.26;
const SHAKE: f32 = 0.45;

/// What can be clicked.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Submit,
    Reveal,
    Sleep,
}

/// A value on its way to 0 or 1.
#[derive(Clone, Copy)]
pub struct Slide {
    from: f32,
    to: f32,
    since: Instant,
    seconds: f32,
}

impl Slide {
    pub fn new(seconds: f32) -> Self {
        Self { from: 0.0, to: 0.0, since: Instant::now(), seconds }
    }

    fn done(&self) -> f32 {
        if self.seconds <= 0.0 { 1.0 } else { (self.since.elapsed().as_secs_f32() / self.seconds).min(1.0) }
    }

    pub fn value(&self) -> f32 {
        if !self.moving() {
            return self.to;
        }
        let ease = 1.0 - (1.0 - self.done()).powi(3);
        self.from + (self.to - self.from) * ease
    }

    pub fn moving(&self) -> bool {
        self.from != self.to && self.done() < 1.0
    }

    pub fn go(&mut self, on: bool) {
        let to = f32::from(on);
        if to != self.to {
            *self = Self { from: self.value(), to, since: Instant::now(), ..*self };
        }
    }
}

pub struct Look {
    pub text: Text,
    pub user: User,
    pub face: Option<Pixmap>,
    pub clock: String,
    pub date: String,
    pub notices: Vec<(Notice, Option<Pixmap>)>,
    pub private: usize,
    pub battery: Option<(u8, bool)>,
    pub can_sleep: bool,
    /// Whether the password is being asked for, 0 to 1 while it slides in.
    pub raised: bool,
    pub slide: Slide,
    pub password: Secret,
    /// What is asked for, and whether that is nobody else's business.
    pub prompt: String,
    pub hidden: bool,
    /// What the clock says to do.
    pub hint: &'static str,
    pub reveal: bool,
    pub caps: bool,
    pub checking: Option<Instant>,
    /// What went wrong, and what else there is to say.
    pub message: Option<String>,
    pub say: Option<String>,
    /// When the last wrong password was, for the shake.
    pub wrong: Option<Instant>,
    pub hits: Vec<(Rect, Hit)>,
    pub hover: Option<Hit>,
    pub animated: bool,
}

/// Battery level, and whether it is charging.
pub fn battery() -> Option<(u8, bool)> {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default().trim().to_string();
    std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().map(|e| e.path()).find_map(|dir| {
        // Mice and headphones have one as well.
        if read(dir.join("type")) != "Battery" || read(dir.join("scope")) == "Device" {
            return None;
        }
        Some((read(dir.join("capacity")).parse().ok()?, read(dir.join("status")) != "Discharging"))
    })
}

pub fn faded(c: Rgba, opacity: f32) -> Rgba {
    alpha(c, (c[3] as f32 * opacity.clamp(0.0, 1.0)).round() as u8)
}

impl Look {
    pub fn new(text: Text, user: User, face: Option<Pixmap>, animated: bool) -> Self {
        Self {
            text,
            user,
            face,
            clock: String::new(),
            date: String::new(),
            notices: Vec::new(),
            private: 0,
            battery: battery(),
            can_sleep: std::env::var_os("LITEN_NESTED").is_none(),
            raised: false,
            slide: Slide::new(if animated { RAISE } else { 0.0 }),
            password: Secret::default(),
            prompt: "Password".into(),
            hidden: true,
            hint: "Press any key to unlock",
            reveal: false,
            caps: false,
            checking: None,
            message: None,
            say: None,
            wrong: None,
            hits: Vec::new(),
            hover: None,
            animated,
        }
    }

    pub fn moving(&self) -> bool {
        self.slide.moving() || self.checking.is_some() || self.shaking().is_some()
    }

    fn shaking(&self) -> Option<f32> {
        self.wrong.filter(|_| self.animated).map(|w| w.elapsed().as_secs_f32() / SHAKE).filter(|t| *t < 1.0)
    }

    pub fn raise(&mut self, up: bool) {
        self.raised = up;
        self.slide.go(up);
        if !up {
            self.password = Secret::default();
            self.reveal = false;
            self.message = None;
            self.say = None;
            self.hover = None;
        }
    }

    /// Something was typed. Everything that is not text or editing is left alone.
    pub fn typed(&mut self, key: &KeyEvent, held: &Modifiers) {
        let text = key.utf8.as_deref().filter(|t| !held.ctrl && !held.logo && !t.chars().any(char::is_control));
        match key.keysym {
            Keysym::Escape => self.password = Secret::default(),
            Keysym::BackSpace | Keysym::u | Keysym::U if held.ctrl => self.password = Secret::default(),
            Keysym::BackSpace => self.password.pop(),
            _ => {
                // Most people start typing before they look. A space is more likely just a key.
                if let Some(text) = text.filter(|t| self.raised || *t != " ") {
                    self.password.push(text);
                    self.message = None;
                }
            }
        }
    }

    /// Takes what was typed and waits for an answer. Dots stay on show, but the password itself
    /// need not.
    pub fn hand_in(&mut self) -> Secret {
        self.checking = Some(Instant::now());
        self.message = None;
        self.wrong = None;
        self.reveal = false;
        let typed = std::mem::take(&mut self.password);
        if self.hidden {
            self.password.push(&"•".repeat(typed.text().chars().count()));
        } else {
            self.password.push(typed.text());
        }
        typed
    }

    /// Says what is wrong, with a shake.
    pub fn refuse(&mut self, message: String) {
        self.checking = None;
        self.password = Secret::default();
        self.message = Some(message);
        self.wrong = Some(Instant::now());
    }

    /// The clock and the battery. Returns whether there is something new to see.
    pub fn tell_time(&mut self, half_days: bool) -> bool {
        let now = chrono::Local::now();
        let clock = now.format(if half_days { "%-I:%M" } else { "%H:%M" }).to_string();
        if clock == self.clock {
            return false;
        }
        self.clock = clock;
        self.date = now.format("%A, %-d %B").to_string();
        self.battery = battery();
        true
    }

    /// Takes over what the shell has to say. Returns whether it is news.
    pub fn notices(&mut self, new: Notices, dir: &std::path::Path) -> bool {
        let same = self.private == new.private && self.notices.iter().map(|n| &n.0).eq(new.list.iter());
        if !same {
            self.private = new.private;
            let picture = |n: &Notice| n.picture.as_ref().filter(|p| !p.contains('/')).and_then(|p| Pixmap::load_png(dir.join(p)).ok());
            self.notices = new.list.into_iter().map(|n| (n.clone(), picture(&n))).collect();
        }
        !same
    }

    /// White text with a hint of a shadow, for any wallpaper.
    #[allow(clippy::too_many_arguments)]
    pub fn line(&self, p: &mut Sheet, s: &str, x: f32, y: f32, px: f32, color: Rgba, weight: Weight, opacity: f32) {
        let drop = (px * 0.03).max(1.0);
        self.text.centre(p, s, x, y + drop, px, faded([0, 0, 0, 80], opacity), weight);
        self.text.centre(p, s, x, y, px, faded(color, opacity), weight);
    }

    /// Everything in front of the wallpaper. Called with the pictures that are behind it, unless
    /// a live wallpaper is. `t` is the value of the slide for this frame.
    pub fn draw(&mut self, p: &mut Sheet, back: Option<&Back>, t: f32) {
        self.hits.clear();
        if t < 1.0 {
            self.draw_clock(p, back, 1.0 - t, -36.0 * t);
        }
        if t > 0.0 {
            self.draw_login(p, t, 28.0 * (1.0 - t), back.is_none());
        }
        self.draw_battery(p);
    }

    pub fn draw_battery(&self, p: &mut Sheet) {
        if let Some((level, charging)) = self.battery {
            let (x, y) = (p.width() - 40.0, 30.0);
            let color = if level <= 15 && !charging { theme().danger } else { WHITE };
            battery_icon(p, x, y, level, charging, color);
            self.text.right(p, &format!("{level}%"), x - 18.0, y, 12.5, faded(WHITE, 0.9));
        }
    }

    pub fn draw_clock(&self, p: &mut Sheet, back: Option<&Back>, opacity: f32, dy: f32) {
        let (w, h) = (p.width(), p.height());
        let x = w / 2.0;
        // Large on a large display, and never wider than a small one.
        let k = (h / 1080.0).clamp(0.6, 1.25).min(w / 620.0);
        let mut y = h * 0.17 + dy;
        self.line(p, &self.date, x, y, 24.0 * k.max(0.75), faded(WHITE, 0.95), Weight::Bold, opacity);
        y += 92.0 * k;
        self.line(p, &self.clock, x, y, 128.0 * k, WHITE, Weight::Bold, opacity);
        y += 104.0 * k;

        let wide = 420.0f32.min(w - 48.0);
        let limit = h - 76.0;
        let mut left = self.notices.len();
        for (notice, picture) in &self.notices {
            let lines = if notice.text.is_empty() { Vec::new() } else { self.text.wrap(&notice.text, 12.5, wide - 76.0, 2) };
            let tall = if lines.is_empty() { 56.0 } else { 46.0 + lines.len() as f32 * 17.0 };
            // Room for the line below that says how many more there are.
            if y + tall > limit - 26.0 || self.notices.len() - left == 5 {
                break;
            }
            let r = Rect::new(x - wide / 2.0, y, wide, tall);
            self.card(p, back, r, notice, picture.as_ref(), &lines, opacity);
            y += tall + 8.0;
            left -= 1;
        }
        let more = match left {
            0 => None,
            n if n == self.notices.len() => Some(format!("{n} notification{}", if n == 1 { "" } else { "s" })),
            n => Some(format!("{n} more")),
        };
        let private = match self.private {
            0 => None,
            1 => Some("1 private notification".to_string()),
            n => Some(format!("{n} private notifications")),
        };
        let rest: Vec<String> = more.into_iter().chain(private).collect();
        if !rest.is_empty() && y + 26.0 < limit {
            let rest = rest.join("  ·  ");
            let wide = self.text.width(&rest, 12.5) + 28.0;
            self.sheet(p, back, Rect::new(x - wide / 2.0, y, wide, 26.0), 13.0, opacity);
            self.text.centre(p, &rest, x, y + 13.0, 12.5, faded(WHITE, 0.9 * opacity), Weight::Regular);
        }
        self.line(p, self.hint, x, h - 38.0, 13.0, faded(WHITE, 0.7), Weight::Regular, opacity);
    }

    /// Something like frosted glass, dark enough for white text on any wallpaper.
    pub fn sheet(&self, p: &mut Sheet, back: Option<&Back>, r: Rect, round: f32, opacity: f32) {
        match back {
            Some(back) => glass(p, &back.soft, r.x, r.y, r.w, r.h, round, opacity),
            None => r.fill(p, round, faded([16, 17, 24, 120], opacity)),
        }
        r.fill(p, round, faded([24, 25, 34, 90], opacity));
        r.outline(p, round, 1.0, faded(alpha(WHITE, 34), opacity));
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&self, p: &mut Sheet, back: Option<&Back>, r: Rect, notice: &Notice, picture: Option<&Pixmap>, lines: &[String], opacity: f32) {
        self.sheet(p, back, r, 16.0, opacity);
        let tile = Rect::new(r.x + 14.0, r.y + 12.0, 32.0, 32.0);
        match picture {
            Some(picture) => image_in(p, picture, tile.x, tile.y, tile.w, tile.h, opacity),
            None => {
                tile.fill(p, 10.0, faded(alpha(WHITE, 34), opacity));
                icon(p, &notice.symbol, tile.mid().0, tile.mid().1, 17.0, faded(WHITE, opacity));
            }
        }
        let t = &self.text;
        let x = r.x + 60.0;
        let y = if lines.is_empty() { r.mid().1 } else { r.y + 21.0 };
        let from = if notice.app.is_empty() { notice.time.clone() } else { format!("{}  {}", t.fit(&notice.app, 11.0, 100.0), notice.time) };
        let side = t.width(&from, 11.0);
        t.right(p, &from, r.right() - 16.0, y, 11.0, faded(WHITE, 0.6 * opacity));
        t.bold(p, &t.fit(&notice.title, 13.5, r.right() - 28.0 - side - x), x, y, 13.5, faded(WHITE, opacity));
        for (i, line) in lines.iter().enumerate() {
            t.draw(p, line, x, r.y + 41.0 + i as f32 * 17.0, 12.5, faded(WHITE, 0.78 * opacity));
        }
    }

    /// A round picture of somebody, or their first letter.
    pub fn portrait(&self, p: &mut Sheet, name: &str, face: Option<&Pixmap>, (x, y): (f32, f32), radius: f32, opacity: f32) {
        let c = theme();
        circle(p, x, y, radius + radius / 20.0, faded(alpha(WHITE, 60), opacity));
        let box_ = Rect::new(x - radius, y - radius, radius * 2.0, radius * 2.0);
        match face {
            Some(face) => {
                // Drawn aside at its real size, so that it can fade as a whole.
                let side = ((radius * 2.0 * p.scale()).round() as u32).max(1);
                if let Some(mut round) = Pixmap::new(side, side) {
                    let s = side as f32;
                    image_cover(&mut round.as_mut().into(), face, 0.0, 0.0, s, s, s / 2.0);
                    image_in(p, &round, box_.x, box_.y, box_.w, box_.h, opacity);
                }
            }
            None => {
                let shade = |to, by| faded(mix(c.accent, to, by), opacity);
                gradient_rect(p, box_.x, box_.y, box_.w, box_.h, radius, shade(WHITE, 0.2), shade([0, 0, 0, 255], 0.25));
                let letter: String = name.chars().next().unwrap_or('?').to_uppercase().collect();
                self.text.centre(p, &letter, x, y, radius * 0.95, faded(c.ink, opacity), Weight::Bold);
            }
        }
    }

    /// The clock while there are more important things.
    pub fn draw_top(&self, p: &mut Sheet, opacity: f32) {
        self.line(p, &format!("{}   {}", self.date, self.clock), p.width() / 2.0, 30.0, 13.5, faded(WHITE, 0.9), Weight::Bold, opacity);
    }

    /// Over a `live` wallpaper, which can not be blurred, the field needs more of its own. Returns
    /// where there is room for more.
    pub fn draw_login(&mut self, p: &mut Sheet, opacity: f32, dy: f32, live: bool) -> f32 {
        let (w, h) = (p.width(), p.height());
        let x = w / 2.0;
        self.draw_top(p, opacity);

        // The whole group sits a little above the middle.
        let radius = 60.0f32.min(h * 0.14);
        let mut y = (h * 0.46 - 100.0).max(radius + 50.0) + dy;
        let known = if self.user.login.is_empty() { "?" } else { &self.user.name };
        self.portrait(p, known, self.face.as_ref(), (x, y), radius, opacity);
        y += radius + 32.0;
        self.line(p, &self.text.fit(&self.user.name, 23.0, w - 60.0), x, y, 23.0, WHITE, Weight::Bold, opacity);
        y += 32.0;

        let shake = self.shaking().map_or(0.0, |t| (t * 26.0).sin() * 11.0 * (1.0 - t));
        let wide = 300.0f32.min(w - 48.0);
        let field = Rect::new(x - wide / 2.0 + shake, y, wide, 46.0);
        if live {
            field.fill(p, 23.0, faded([16, 17, 24, 150], opacity));
        }
        self.draw_field(p, field, opacity);

        self.draw_sleep(p, opacity);
        let mut y = field.bottom() + 26.0;
        let (say, color) = match (&self.message, &self.say) {
            (Some(message), _) => (message, WRONG),
            (None, Some(say)) => (say, faded(WHITE, 0.9)),
            (None, None) if self.caps => (&"Caps Lock is on".to_string(), [255, 220, 150, 255]),
            _ => return y,
        };
        for line in self.text.wrap(say, 13.0, (w - 60.0).min(460.0), 3) {
            self.line(p, &line, x, y, 13.0, color, Weight::Regular, opacity);
            y += 19.0;
        }
        y
    }

    fn draw_field(&mut self, p: &mut Sheet, r: Rect, opacity: f32) {
        let c = theme();
        let t = &self.text;
        let mid = r.mid().1;
        let wrong = self.message.is_some() && self.password.is_empty() && self.checking.is_none();
        r.fill(p, 23.0, faded(alpha(WHITE, 38), opacity));
        r.outline(p, 23.0, 1.5, faded(if wrong { WRONG } else { alpha(WHITE, 80) }, opacity));

        let go = Rect::new(r.right() - 41.0, r.y + 5.0, 36.0, 36.0);
        if self.checking.is_some() {
            let turn = self.checking.map_or(0.0, |s| s.elapsed().as_secs_f32() * if self.animated { 5.5 } else { 0.0 });
            arc(p, go.mid().0, mid, 10.0, 2.2, 1.0, faded(alpha(WHITE, 60), opacity));
            // A piece of a ring, going round.
            for i in 0..14 {
                let a = turn + i as f32 * 0.11;
                circle(p, go.mid().0 + 10.0 * a.sin(), mid - 10.0 * a.cos(), 1.2, faded(WHITE, opacity));
            }
        } else {
            let ready = !self.password.is_empty();
            let hot = self.hover == Some(Hit::Submit);
            let fill = if ready { mix(c.accent, WHITE, if hot { 0.25 } else { 0.0 }) } else { alpha(WHITE, if hot { 70 } else { 40 }) };
            go.fill(p, 18.0, faded(fill, opacity));
            icon(p, "arrow-right", go.mid().0, mid, 18.0, faded(if ready { c.ink } else { WHITE }, opacity));
            self.hits.push((go, Hit::Submit));
        }

        if self.password.is_empty() {
            let caret = r.x + 24.0;
            if self.checking.is_none() {
                Rect::new(caret, mid - 9.0, 1.5, 18.0).fill(p, 0.0, faded(WHITE, 0.9 * opacity));
            }
            return t.draw(p, &t.fit(&self.prompt, 14.0, go.x - caret - 14.0), caret + 7.0, mid, 14.0, faded(WHITE, 0.6 * opacity));
        }
        let eye = Rect::new(go.x - 34.0, r.y + 7.0, 32.0, 32.0);
        let hot = self.hover == Some(Hit::Reveal);
        if self.checking.is_none() && self.hidden {
            icon(p, if self.reveal { "eye-off" } else { "eye" }, eye.mid().0, mid, 17.0, faded(WHITE, opacity * if hot { 1.0 } else { 0.7 }));
            self.hits.push((eye, Hit::Reveal));
        }

        // The end is what matters when it does not all fit.
        let (from, to) = (r.x + 24.0, eye.x - 6.0);
        let end = if self.reveal || !self.hidden {
            let text = self.password.text();
            let wide = t.width(text, 14.5);
            let at = from.min(to - 4.0 - wide);
            t.paint(p, text, at, mid, 14.5, faded(WHITE, opacity), Weight::Regular, (from, to));
            at + wide
        } else {
            let fits = ((to - from - 8.0) / 13.0) as usize;
            let n = self.password.text().chars().count().min(fits);
            (0..n).for_each(|i| circle(p, from + 4.0 + i as f32 * 13.0, mid, 4.0, faded(WHITE, opacity)));
            from + n as f32 * 13.0 - 3.0
        };
        if self.checking.is_none() {
            Rect::new(end + 3.0, mid - 9.0, 1.5, 18.0).fill(p, 0.0, faded(WHITE, 0.9 * opacity));
        }
    }

    fn draw_sleep(&mut self, p: &mut Sheet, opacity: f32) {
        if !self.can_sleep {
            return;
        }
        let r = Rect::new(p.width() - 66.0, p.height() - 66.0, 42.0, 42.0);
        let hot = self.hover == Some(Hit::Sleep);
        r.fill(p, 21.0, faded(alpha(WHITE, if hot { 70 } else { 36 }), opacity));
        icon(p, "moon", r.mid().0, r.mid().1, 19.0, faded(WHITE, opacity));
        if hot {
            self.text.right(p, "Sleep", r.x - 12.0, r.mid().1, 13.0, faded(WHITE, opacity));
        }
        self.hits.push((r, Hit::Sleep));
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| r.has(x, y)).map(|h| h.1).filter(|_| self.raised && self.checking.is_none())
    }
}
