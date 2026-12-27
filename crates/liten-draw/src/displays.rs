//! How the displays are set up: shared by the compositor, which does it, and Settings, which asks.
//!
//! The choices are kept in `~/.config/liten/displays`, a section for each display that was ever
//! connected. A new arrangement is first put in `displays.trial`. The compositor uses that one
//! while it is there and fresh, and Settings renames it once somebody has said that they can still
//! see something. So nothing has to work for the old arrangement to come back.

use std::{fmt, fs, path::PathBuf, str::FromStr, time::Duration};

use crate::config;

/// How long there is to say that a new arrangement works.
pub const TRIAL: Duration = Duration::from_secs(15);

/// Plain white on a display in HDR mode, in candela per square metre, unless told otherwise.
pub const WHITE: u32 = 203;

/// Refresh rate in thousandths of a hertz, as displays have ones like 59.94.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, PartialOrd, Ord)]
pub struct Mode {
    pub w: i32,
    pub h: i32,
    pub rate: i32,
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}x{}@{}", self.w, self.h, self.rate as f64 / 1000.0)
    }
}

impl FromStr for Mode {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        let (size, rate) = s.trim().split_once('@').unwrap_or((s.trim(), "0"));
        let (w, h) = pair(size, 'x').ok_or(())?;
        let rate: f64 = rate.parse().map_err(|_| ())?;
        Ok(Self { w, h, rate: (rate * 1000.0).round() as i32 })
    }
}

fn pair(s: &str, between: char) -> Option<(i32, i32)> {
    let (a, b) = s.split_once(between)?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// What can be chosen for one display. `None` leaves it to the compositor.
#[derive(Clone, PartialEq, Debug)]
pub struct Setup {
    pub on: bool,
    pub primary: bool,
    pub mode: Option<Mode>,
    pub scale: Option<f64>,
    /// Quarter turns clockwise.
    pub turns: u8,
    /// Top left corner, in the units windows are measured in.
    pub at: Option<(i32, i32)>,
    /// The display waits for frames instead of the other way round.
    pub adaptive: bool,
    pub hdr: bool,
    /// How bright plain white is in HDR.
    pub white: u32,
}

impl Default for Setup {
    fn default() -> Self {
        Self { on: true, primary: false, mode: None, scale: None, turns: 0, at: None, adaptive: false, hdr: false, white: WHITE }
    }
}

/// One display: what it is, what it can do and how it is set up.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Display {
    /// Make and model, which stay the same whatever it is plugged into.
    pub id: String,
    pub setup: Setup,
    pub port: String,
    pub modes: Vec<Mode>,
    pub preferred: Mode,
    /// In millimetres; zero if it does not say.
    pub size: (i32, i32),
    pub can_adapt: bool,
    pub can_hdr: bool,
    /// The brightest it says it gets.
    pub peak: u32,
}

impl Display {
    pub fn mode(&self) -> Mode {
        self.setup.mode.unwrap_or(self.preferred)
    }

    pub fn scale(&self) -> f64 {
        self.setup.scale.unwrap_or_else(|| natural_scale(self.mode(), self.size))
    }

    /// How much room it has for windows.
    pub fn room(&self) -> (i32, i32) {
        let m = self.mode();
        let (w, h) = if self.setup.turns % 2 == 1 { (m.h, m.w) } else { (m.w, m.h) };
        let fit = |v: i32| (v as f64 / self.scale()).ceil() as i32;
        (fit(w), fit(h))
    }

    /// The scales worth offering: everything has to stay a usable size.
    pub fn scales(&self) -> Vec<f64> {
        let m = self.mode();
        let fits = |s: &f64| *s == 1.0 || *s == self.scale() || (m.w.max(m.h) as f64 / s >= 960.0 && m.w.min(m.h) as f64 / s >= 540.0);
        let mut out: Vec<f64> = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0].into_iter().filter(fits).collect();
        if !out.contains(&self.scale()) {
            out.push(self.scale());
            out.sort_by(f64::total_cmp);
        }
        out
    }

    /// The mode of this size whose rate is closest to `rate`.
    pub fn nearest(&self, w: i32, h: i32, rate: i32) -> Option<Mode> {
        self.modes.iter().filter(|m| (m.w, m.h) == (w, h)).min_by_key(|m| (m.rate - rate).abs()).copied()
    }
}

/// A scale at which text is about as large as on an ordinary desktop display.
pub fn natural_scale(mode: Mode, size: (i32, i32)) -> f64 {
    // Projectors and some televisions make something up, such as 16 by 9 cm.
    if size.0 < 100 || size.1 < 60 || mode.w == 0 {
        return 1.0;
    }
    let dpi = mode.w as f64 / (size.0 as f64 / 25.4);
    let wanted = (dpi / 108.0 * 4.0).round() / 4.0;
    // Never so much that a window no longer fits.
    let most = (mode.w.min(mode.h) as f64 / 800.0 * 4.0).floor() / 4.0;
    wanted.min(most).clamp(1.0, 3.0)
}

// Files

pub fn saved_file() -> PathBuf {
    config::dir().join("displays")
}

pub fn trial_file() -> PathBuf {
    config::dir().join("displays.trial")
}

/// Where the compositor says what is connected, for the session on this socket.
pub fn state_file(socket: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    dir.join(format!("liten-displays-{}", socket.replace('/', "_")))
}

/// Reads any of the files. Unknown lines are skipped, so that older versions can read newer files.
pub fn parse(text: &str) -> Vec<Display> {
    let mut out: Vec<Display> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(id) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push(Display { id: id.trim().into(), ..Display::default() });
            continue;
        }
        let (Some(d), Some((key, value))) = (out.last_mut(), line.split_once('=')) else { continue };
        let value = value.trim();
        let on = value == "on";
        let s = &mut d.setup;
        match key.trim() {
            "enabled" => s.on = on,
            "primary" => s.primary = on,
            "mode" => s.mode = value.parse().ok(),
            "scale" => s.scale = value.parse().ok().filter(|v: &f64| (0.5..=4.0).contains(v)),
            "rotation" => s.turns = (value.parse::<u32>().unwrap_or(0) / 90 % 4) as u8,
            "position" => s.at = pair(value, ','),
            "adaptive_sync" => s.adaptive = on,
            "hdr" => s.hdr = on,
            "hdr_white" => s.white = value.parse().unwrap_or(WHITE).clamp(40, 1000),
            "port" => d.port = value.into(),
            "modes" => d.modes = value.split(' ').filter_map(|m| m.parse().ok()).collect(),
            "preferred" => d.preferred = value.parse().unwrap_or_default(),
            "size" => d.size = pair(value, 'x').unwrap_or_default(),
            "can_adapt" => d.can_adapt = on,
            "can_hdr" => d.can_hdr = on,
            "peak" => d.peak = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    out
}

/// The other way round. `facts` adds what the display can do, which is not for the settings file.
pub fn write(displays: &[Display], facts: bool) -> String {
    use fmt::Write;
    let word = |on: bool| if on { "on" } else { "off" };
    let mut out = String::new();
    for d in displays {
        let s = &d.setup;
        let _ = write!(out, "[{}]\nenabled = {}\nprimary = {}\n", d.id, word(s.on), word(s.primary));
        if let Some(mode) = s.mode {
            let _ = writeln!(out, "mode = {mode}");
        }
        if let Some(scale) = s.scale {
            let _ = writeln!(out, "scale = {scale}");
        }
        if let Some((x, y)) = s.at {
            let _ = writeln!(out, "position = {x},{y}");
        }
        let _ = writeln!(out, "rotation = {}\nadaptive_sync = {}\nhdr = {}\nhdr_white = {}", s.turns as u32 * 90, word(s.adaptive), word(s.hdr), s.white);
        if facts {
            let modes: Vec<String> = d.modes.iter().map(Mode::to_string).collect();
            let _ = writeln!(out, "port = {}\npreferred = {}\nsize = {}x{}\nmodes = {}", d.port, d.preferred, d.size.0, d.size.1, modes.join(" "));
            let _ = writeln!(out, "can_adapt = {}\ncan_hdr = {}\npeak = {}", word(d.can_adapt), word(d.can_hdr), d.peak);
        }
        out.push('\n');
    }
    out
}

/// What the compositor should use now: the arrangement on trial, unless its time is up.
pub fn wanted() -> Vec<Display> {
    let trial = trial_file();
    let age = fs::metadata(&trial).and_then(|m| m.modified()).ok().map(|t| t.elapsed().unwrap_or_default());
    // A little longer than Settings waits, which normally puts things back itself.
    if age.is_some_and(|age| age < TRIAL + Duration::from_secs(3)) {
        return parse(&fs::read_to_string(trial).unwrap_or_default());
    }
    if age.is_some() {
        let _ = fs::remove_file(trial);
    }
    parse(&fs::read_to_string(saved_file()).unwrap_or_default())
}

/// Puts an arrangement on trial, keeping what is known about displays that are not connected.
pub fn try_out(displays: &[Display]) -> std::io::Result<()> {
    let mut all = parse(&fs::read_to_string(saved_file()).unwrap_or_default());
    all.retain(|d| displays.iter().all(|n| n.id != d.id));
    // Only one can be the main one, connected or not.
    if displays.iter().any(|d| d.setup.primary) {
        all.iter_mut().for_each(|d| d.setup.primary = false);
    }
    all.splice(0..0, displays.iter().cloned());
    config::write_atomic(&trial_file(), &write(&all, false))
}

pub fn keep() -> std::io::Result<()> {
    // The saved file may be a link into a folder of dotfiles, so it is written and not replaced.
    config::write_atomic(&saved_file(), &fs::read_to_string(trial_file())?)?;
    fs::remove_file(trial_file())
}

pub fn undo() {
    let _ = fs::remove_file(trial_file());
}

// Arrangement

/// Position and size.
pub type Place = (i32, i32, i32, i32);

fn overlaps(a: Place, b: Place) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Whether the pointer can get from one to the other: they share part of an edge.
fn touches(a: Place, b: Place) -> bool {
    let along = |a: i32, aw: i32, b: i32, bw: i32| a < b + bw && b < a + aw;
    let beside = (a.0 + a.2 == b.0 || b.0 + b.2 == a.0) && along(a.1, a.3, b.1, b.3);
    let above = (a.1 + a.3 == b.1 || b.1 + b.3 == a.1) && along(a.0, a.2, b.0, b.2);
    beside || above
}

/// The nearest spot to `at` where a display of this size touches one of `others` and covers none.
/// Within `pull` its edges and middle line up with theirs.
pub fn snap(at: (i32, i32), size: (i32, i32), others: &[Place], pull: i32) -> (i32, i32) {
    let line_up = |v: i32, len: i32, o: i32, olen: i32| {
        let ends = [o, o + olen - len, o + (olen - len) / 2];
        let near = ends.into_iter().min_by_key(|e| (e - v).abs()).filter(|e| (e - v).abs() <= pull);
        // At least a tenth of an edge has to meet, or the way across would be hard to find.
        let share = (len.min(olen) / 10).max(1);
        near.unwrap_or(v).clamp(o - len + share, o + olen - share)
    };
    let mut spots: Vec<(i32, i32)> = Vec::new();
    for o in others {
        let (x, y) = (line_up(at.0, size.0, o.0, o.2), line_up(at.1, size.1, o.1, o.3));
        spots.extend([(o.0 - size.0, y), (o.0 + o.2, y), (x, o.1 - size.1), (x, o.1 + o.3)]);
    }
    // Next to one may be on top of another; then the corners between them are left.
    for a in others {
        for b in others {
            for x in [a.0 - size.0, a.0 + a.2, a.0] {
                spots.extend([(x, b.1 - size.1), (x, b.1 + b.3), (x, b.1)]);
            }
        }
    }
    let far = |s: &(i32, i32)| (s.0 - at.0) as i64 * (s.0 - at.0) as i64 + (s.1 - at.1) as i64 * (s.1 - at.1) as i64;
    let place = |s: &(i32, i32)| (s.0, s.1, size.0, size.1);
    let fits = |s: &(i32, i32)| others.iter().all(|o| !overlaps(place(s), *o)) && others.iter().any(|o| touches(place(s), *o));
    spots.into_iter().filter(fits).min_by_key(far).unwrap_or(at)
}

/// Turns the wanted positions into ones that work: no gaps, nothing on top of anything else, and
/// nothing left of or above zero. The first display stays put; ones without a position go to the
/// right.
pub fn arrange(wanted: &[(Option<(i32, i32)>, (i32, i32))]) -> Vec<(i32, i32)> {
    let mut out = vec![(0, 0); wanted.len()];
    let mut placed: Vec<Place> = Vec::new();
    let centre = |i: usize| wanted[i].0.map(|at| (at.0 + wanted[i].1 .0 / 2, at.1 + wanted[i].1 .1 / 2));
    let first = if wanted.is_empty() { None } else { centre(0) };
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    // From the middle outwards, so that a row of three does not depend on their order.
    order.sort_by_key(|&i| match (i, centre(i), first) {
        (0, ..) => (0, 0),
        (_, Some(c), Some(f)) => (1, (c.0 - f.0).abs().max((c.1 - f.1).abs())),
        _ => (2, 0),
    });
    for i in order {
        let size = wanted[i].1;
        let right = placed.iter().map(|p| p.0 + p.2).max().unwrap_or(0);
        let at = wanted[i].0.unwrap_or((right, placed.iter().find(|p| p.0 + p.2 == right).map_or(0, |p| p.1)));
        let here = (at.0, at.1, size.0, size.1);
        let fine = placed.is_empty() || placed.iter().all(|p| !overlaps(here, *p)) && placed.iter().any(|p| touches(here, *p));
        out[i] = if fine { at } else { snap(at, size, &placed, 0) };
        placed.push((out[i].0, out[i].1, size.0, size.1));
    }
    let (left, top) = (out.iter().map(|p| p.0).min().unwrap_or(0), out.iter().map(|p| p.1).min().unwrap_or(0));
    out.iter().map(|p| (p.0 - left, p.1 - top)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_survive_a_round_trip() {
        let full = Display {
            id: "MSI MAG 242C".into(),
            setup: Setup { on: true, primary: true, mode: "1920x1080@179.998".parse().ok(), scale: Some(1.25), turns: 3, at: Some((-5, 7)), adaptive: true, hdr: true, white: 250 },
            port: "DP-2".into(),
            modes: vec!["1920x1080@179.998".parse().unwrap(), "1280x720@60".parse().unwrap()],
            preferred: Mode { w: 1920, h: 1080, rate: 60000 },
            size: (527, 296),
            can_adapt: true,
            can_hdr: true,
            peak: 302,
        };
        let plain = Display { id: "DP-1".into(), ..Display::default() };
        assert_eq!(parse(&write(&[full.clone(), plain.clone()], true)), [full.clone(), plain]);
        let saved = parse(&write(&[full.clone()], false)).remove(0);
        assert_eq!(saved.setup, full.setup);
        assert!(saved.modes.is_empty());
        assert!(parse("mode = 1x1\n# x\n[a]\njunk\nscale = 99\nrotation = 450\n")[0].setup == Setup { turns: 1, ..Setup::default() });
    }

    fn check(sizes: &[(i32, i32)], at: &[(i32, i32)]) {
        let places: Vec<Place> = at.iter().zip(sizes).map(|(p, s)| (p.0, p.1, s.0, s.1)).collect();
        assert!(places.iter().all(|p| p.0 >= 0 && p.1 >= 0), "{places:?}");
        assert!(places.iter().any(|p| p.0 == 0) && places.iter().any(|p| p.1 == 0), "{places:?}");
        for (i, a) in places.iter().enumerate() {
            assert!(places.iter().enumerate().all(|(j, b)| i == j || !overlaps(*a, *b)), "{places:?}");
            assert!(places.len() == 1 || places.iter().enumerate().any(|(j, b)| i != j && touches(*a, *b)), "{places:?}");
        }
    }

    #[test]
    fn any_arrangement_ends_up_without_gaps() {
        let (hd, small) = ((1920, 1080), (1280, 800));
        // Good ones stay as they are.
        assert_eq!(arrange(&[(Some((0, 0)), hd), (Some((1920, 140)), hd)]), [(0, 0), (1920, 140)]);
        assert_eq!(arrange(&[(Some((1920, 0)), hd), (Some((0, 0)), hd), (Some((3840, 0)), hd)]), [(1920, 0), (0, 0), (3840, 0)]);
        assert_eq!(arrange(&[(None, hd), (None, small)]), [(0, 0), (1920, 0)]);
        assert_eq!(arrange(&[]), []);
        let mut seed = 7u32;
        let mut random = |n: i32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as i32 % n
        };
        for _ in 0..500 {
            let count = 1 + random(5) as usize;
            let list: Vec<_> = (0..count).map(|_| ((random(4) > 0).then(|| (random(6000) - 3000, random(4000) - 2000)), (600 + random(3000), 500 + random(2000)))).collect();
            check(&list.iter().map(|l| l.1).collect::<Vec<_>>(), &arrange(&list));
        }
    }

    #[test]
    fn dragging_lines_displays_up() {
        let other = [(0, 0, 1920, 1080)];
        assert_eq!(snap((1950, 30), (1920, 1080), &other, 60), (1920, 0));
        assert_eq!(snap((1950, 300), (1280, 720), &other, 60), (1920, 360));
        assert_eq!(snap((1950, 200), (1280, 720), &other, 10), (1920, 200));
        assert_eq!(snap((300, -900), (1920, 1080), &other, 60), (300, -1080));
    }

    #[test]
    fn scales_suit_the_display() {
        let mode = |w, h| Mode { w, h, rate: 60000 };
        assert_eq!(natural_scale(mode(1920, 1080), (527, 296)), 1.0);
        assert_eq!(natural_scale(mode(3840, 2160), (597, 336)), 1.5);
        assert_eq!(natural_scale(mode(2880, 1800), (302, 189)), 2.25);
        assert_eq!(natural_scale(mode(1920, 1080), (309, 174)), 1.25);
        assert_eq!(natural_scale(mode(1920, 1080), (16, 9)), 1.0);
        let d = Display { preferred: mode(1920, 1080), ..Display::default() };
        assert_eq!(d.scales(), [1.0, 1.25, 1.5, 1.75, 2.0]);
        let turned = Display { setup: Setup { turns: 1, scale: Some(1.5), ..Setup::default() }, ..d };
        assert_eq!(turned.room(), (720, 1280));
    }
}
