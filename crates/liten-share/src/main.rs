//! Asks what to share when a program wants to see the screen. The desktop portal starts it with
//! one choice on each line of its input and reads the line that was picked. No answer means no.

mod look;

use std::{collections::HashMap, io::BufRead, path::PathBuf, time::Duration};

use liten_draw::{alpha, clear, icon, image_in, theme, Text, Weight};
use liten_win::{
    channel,
    widgets::{button, Scroll, Style},
    Button, CursorIcon, KeyEvent, Keysym, Modifiers, Pointer, Rect, Sheet,
};
use tiny_skia::Pixmap;

const PAD: f32 = 22.0;
const TOP: f32 = 76.0;
const FOOT: f32 = 62.0;
const GAP: f32 = 14.0;
const PICTURE: f32 = 124.0;
const CARD: f32 = PICTURE + 38.0;
const HEADING: f32 = 30.0;

#[derive(Debug, PartialEq)]
struct Choice {
    /// The line itself, which is also the answer.
    line: String,
    /// The name of a display or the identifier of a window.
    name: String,
    label: String,
    window: bool,
}

/// `Monitor: DP-1 Dell U2720Q` or `Window: Title (identifier)`.
fn parse(line: &str) -> Option<Choice> {
    let (kind, rest) = line.split_once(": ")?;
    let (name, label, window) = match kind {
        "Monitor" => {
            let (name, about) = rest.split_once(' ').unwrap_or((rest, ""));
            (name, if about.trim().is_empty() { name } else { about.trim() }, false)
        }
        "Window" => {
            // The title may have brackets of its own.
            let (title, id) = rest.strip_suffix(')')?.rsplit_once('(')?;
            (id, if title.trim().is_empty() { "Untitled window" } else { title.trim() }, true)
        }
        _ => return None,
    };
    Some(Choice { line: line.into(), name: name.into(), label: label.into(), window })
}

/// Where the last answer is kept until logging out.
fn note() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("liten-share"))
}

/// What was picked a moment ago, if it is still there. Browsers and Discord ask once to show a preview of
/// a window and once more to share it. It is not shared unasked: it may be another program this time.
fn just_picked(choices: &[Choice]) -> Option<usize> {
    let note = note()?;
    let age = note.metadata().ok()?.modified().ok()?.elapsed().ok()?;
    let name = std::fs::read_to_string(&note).ok().filter(|_| age < Duration::from_secs(120))?;
    choices.iter().position(|c| c.name == name)
}

#[derive(Clone, Copy, PartialEq)]
enum Hot {
    Card(usize),
    Share,
    Cancel,
}

struct Picker {
    text: Text,
    choices: Vec<Choice>,
    seen: HashMap<String, Pixmap>,
    picked: Option<usize>,
    /// Asked for a second time in a row.
    again: bool,
    hover: Option<Hot>,
    hot: Vec<(Rect, Hot)>,
    scroll: Scroll,
    columns: usize,
    over: bool,
}

impl Picker {
    fn share(&mut self) {
        if let Some(i) = self.picked {
            println!("{}", self.choices[i].line);
            if let Some(note) = note() {
                let _ = std::fs::write(note, &self.choices[i].name);
            }
            self.over = true;
        }
    }

    /// Where each card and heading goes, from the top of the list, and how long that is.
    fn places(&self, width: f32) -> (Vec<(f32, &'static str)>, Vec<Rect>, f32) {
        let columns = self.columns as f32;
        let w = (width - GAP * (columns - 1.0)) / columns;
        let (mut headings, mut cards, mut y) = (Vec::new(), Vec::new(), 0.0);
        for window in [false, true] {
            let count = self.choices.iter().filter(|c| c.window == window).count();
            if count == 0 {
                continue;
            }
            headings.push((y, if window { "Windows" } else { "Displays" }));
            y += HEADING;
            for i in 0..count {
                let (row, column) = ((i / self.columns) as f32, (i % self.columns) as f32);
                cards.push(Rect::new(column * (w + GAP), y + row * (CARD + GAP), w, CARD));
            }
            y += count.div_ceil(self.columns) as f32 * (CARD + GAP);
        }
        (headings, cards, y)
    }

    fn step(&mut self, by: isize) {
        let last = self.choices.len().saturating_sub(1);
        let next = self.picked.map_or(0, |i| i.saturating_add_signed(by).min(last));
        if self.choices.is_empty() {
            return;
        }
        self.picked = Some(next);
        let card = self.places(100.0).1[next];
        self.scroll.show(card.y - HEADING, card.bottom() + GAP);
    }

    fn draw_card(&self, p: &mut Sheet, r: Rect, i: usize) {
        let t = theme();
        let choice = &self.choices[i];
        let (picked, hover) = (self.picked == Some(i), self.hover == Some(Hot::Card(i)));
        r.fill(p, 12.0, if picked { t.selected() } else if hover { t.hover } else { t.raised });
        if picked {
            r.outline(p, 12.0, 2.0, t.accent);
        }
        let frame = Rect::new(r.x + 8.0, r.y + 8.0, r.w - 16.0, PICTURE - 8.0);
        match self.seen.get(&choice.name) {
            Some(picture) => {
                let (w, h) = (picture.width() as f32, picture.height() as f32);
                let zoom = (frame.w / w).min(frame.h / h);
                let (w, h) = (w * zoom, h * zoom);
                image_in(p, picture, frame.mid().0 - w / 2.0, frame.mid().1 - h / 2.0, w, h, 1.0);
            }
            None => icon(p, if choice.window { "window" } else { "displays" }, frame.mid().0, frame.mid().1, 34.0, alpha(t.muted, 150)),
        }
        let label = self.text.fit(&choice.label, 13.0, r.w - 20.0);
        let weight = if picked { Weight::Bold } else { Weight::Regular };
        self.text.centre(p, &label, r.mid().0, r.bottom() - 17.0, 13.0, t.text, weight);
    }
}

impl liten_win::App for Picker {
    type Message = look::Seen;

    fn title(&self) -> String {
        "Share your screen".into()
    }

    fn message(&mut self, (name, picture): look::Seen) {
        self.seen.insert(name, picture);
    }

    fn finished(&self) -> bool {
        self.over
    }

    fn cursor(&self) -> CursorIcon {
        if self.hover.is_some() { CursorIcon::Pointer } else { CursorIcon::Default }
    }

    fn draw(&mut self, p: &mut Sheet) {
        let t = theme();
        let (w, h) = (p.width(), p.height());
        clear(p, t.window);
        self.hot.clear();
        let list = Rect::new(PAD, TOP, w - PAD * 2.0, h - TOP - FOOT);
        self.columns = ((list.w / 220.0) as usize).clamp(1, 6);
        let (headings, cards, length) = self.places(list.w);
        self.scroll.fit(list, length);
        let up = TOP - self.scroll.offset;
        for (y, name) in headings {
            self.text.bold(p, name, PAD, up + y + 12.0, 13.0, t.muted);
        }
        for (i, card) in cards.into_iter().enumerate() {
            let r = Rect::new(PAD + card.x, up + card.y, card.w, card.h);
            if r.meets(&list) {
                self.draw_card(p, r, i);
                // What is under the header or the buttons can not be clicked.
                let top = r.y.max(list.y);
                self.hot.push((Rect::new(r.x, top, r.w, r.bottom().min(list.bottom()) - top), Hot::Card(i)));
            }
        }
        self.scroll.draw(p);

        Rect::new(0.0, 0.0, w, TOP - 6.0).fill(p, 0.0, t.window);
        self.text.bold(p, "What do you want to share?", PAD, 28.0, 18.0, t.text);
        let hint = match self.again {
            true => "Asked again, as some programs do after a preview. Press Enter to share the same thing.",
            false => "A program has asked to see your screen. It sees only what you pick here.",
        };
        self.text.draw(p, &self.text.fit(hint, 13.0, w - PAD * 2.0), PAD, 52.0, 13.0, t.muted);

        Rect::new(0.0, h - FOOT, w, FOOT).fill(p, 0.0, t.window);
        Rect::new(0.0, h - FOOT, w, 1.0).fill(p, 0.0, t.border);
        let share = Rect::new(w - PAD - 100.0, h - FOOT + 14.0, 100.0, 34.0);
        let cancel = Rect::new(share.x - 110.0, share.y, 100.0, 34.0);
        button(p, &self.text, cancel, "Cancel", Style::Normal, self.hover == Some(Hot::Cancel));
        let style = if self.picked.is_some() { Style::Primary } else { Style::Normal };
        button(p, &self.text, share, "Share", style, self.picked.is_some() && self.hover == Some(Hot::Share));
        self.hot.extend([(share, Hot::Share), (cancel, Hot::Cancel)]);
    }

    fn key(&mut self, key: &KeyEvent, _: Modifiers) {
        match key.keysym {
            Keysym::Escape => self.over = true,
            Keysym::Return | Keysym::KP_Enter => self.share(),
            Keysym::Right | Keysym::Tab => self.step(1),
            Keysym::Left | Keysym::ISO_Left_Tab => self.step(-1),
            Keysym::Down => self.step(self.columns as isize),
            Keysym::Up => self.step(-(self.columns as isize)),
            _ => {}
        }
    }

    fn pointer(&mut self, event: Pointer, _: Modifiers) -> bool {
        let at = |x: f32, y: f32| self.hot.iter().rev().find(|(r, _)| r.has(x, y)).map(|(_, hot)| *hot);
        match event {
            Pointer::Move { y, held: true, .. } if self.scroll.dragging() => self.scroll.drag(y),
            Pointer::Move { x, y, .. } => {
                let hover = at(x, y);
                std::mem::replace(&mut self.hover, hover) != hover
            }
            Pointer::Leave => self.hover.take().is_some(),
            Pointer::Press { x, y, button: Button::Left, clicks } => {
                if self.scroll.press(x, y) {
                    return true;
                }
                match at(x, y) {
                    Some(Hot::Card(i)) => {
                        let again = self.picked == Some(i) && clicks == 2;
                        self.picked = Some(i);
                        if again {
                            self.share();
                        }
                    }
                    Some(Hot::Share) => self.share(),
                    Some(Hot::Cancel) => self.over = true,
                    None => return false,
                }
                true
            }
            Pointer::Release { .. } => self.scroll.release(),
            Pointer::Scroll { dy, .. } => self.scroll.by(dy),
            _ => false,
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    liten_win::settings();
    let mut choices: Vec<Choice> = std::io::stdin().lock().lines().map_while(Result::ok).filter_map(|l| parse(&l)).collect();
    // Displays by name. Windows stay as they come, the latest first.
    choices.sort_by(|a, b| a.window.cmp(&b.window).then_with(|| if a.window { std::cmp::Ordering::Equal } else { a.name.cmp(&b.name) }));
    let (sender, messages) = channel();
    let names: Vec<String> = choices.iter().map(|c| c.name.clone()).collect();
    std::thread::spawn(move || {
        if let Err(err) = look::look(names, sender) {
            eprintln!("no pictures of what there is to share: {err}");
        }
    });
    let again = just_picked(&choices);
    let app = Picker {
        text: Text::load()?,
        // Nothing to think about with a single display and nothing else.
        picked: again.or((choices.len() == 1).then_some(0)),
        again: again.is_some(),
        choices,
        seen: HashMap::new(),
        hover: None,
        hot: Vec::new(),
        scroll: Scroll::default(),
        columns: 3,
        over: false,
    };
    liten_win::run("liten-share", (760, 580), app, messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_read_as_the_portal_writes_them() {
        let choice = parse("Monitor: DP-1 Dell U2720Q (DP-1)").unwrap();
        assert_eq!((choice.name.as_str(), choice.label.as_str(), choice.window), ("DP-1", "Dell U2720Q (DP-1)", false));
        assert_eq!(parse("Monitor: HDMI-A-1").unwrap().label, "HDMI-A-1");
        let choice = parse("Window: a (b) c: d (Kx93)").unwrap();
        assert_eq!((choice.name.as_str(), choice.label.as_str(), choice.window), ("Kx93", "a (b) c: d", true));
        assert_eq!(choice.line, "Window: a (b) c: d (Kx93)");
        assert_eq!(parse("Window:  (Kx93)").unwrap().label, "Untitled window");
        assert_eq!(parse("Window: broken"), None);
        assert_eq!(parse("hello"), None);
    }
}
