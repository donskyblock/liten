//! Liten Calculator: type a sum and see the answer as you go.

use liten_draw::{calc, clear, mix, round_rect, theme, Text, Weight};
use liten_win::{
    channel,
    widgets::{Edit, Field},
    Button, CursorIcon, KeyEvent, Keysym, Modifiers, Sheet, Pointer, Rect,
};

const FUNCTIONS: [[&str; 5]; 2] = [["sin", "cos", "tan", "√", "^"], ["ln", "log", "π", "!", "Deg"]];
const KEYS: [[&str; 4]; 5] = [["C", "( )", "%", "÷"], ["7", "8", "9", "×"], ["4", "5", "6", "−"], ["1", "2", "3", "+"], ["0", ".", "⌫", "="]];
const PAD: f32 = 10.0;

#[derive(Clone, PartialEq)]
enum Hot {
    Key(&'static str),
    /// Puts a sum or its answer from the history back into the line.
    Past(usize, bool),
}

struct Calculator {
    text: Text,
    field: Field,
    line: Rect,
    /// Sums and their answers, oldest first.
    past: Vec<(String, f64)>,
    /// Which of them the up and down keys have reached.
    at: Option<usize>,
    degrees: bool,
    error: bool,
    /// The line shows an answer, so typing a digit starts over.
    fresh: bool,
    hot: Vec<(Rect, Hot)>,
    hover: Option<Hot>,
    pressed: Option<&'static str>,
}

impl Calculator {
    fn ans(&self) -> f64 {
        self.past.last().map_or(0.0, |p| p.1)
    }

    fn value(&self) -> Option<f64> {
        calc::evaluate(&self.field.text(), self.ans(), self.degrees)
    }

    fn insert(&mut self, text: &str) {
        self.error = false;
        // Carry on with an answer after an operator, or else replace it.
        if std::mem::take(&mut self.fresh) && !"+−×÷^!%".contains(text) {
            self.field.set("");
        }
        self.field.insert(text);
    }

    fn press(&mut self, key: &str) {
        match key {
            "C" => {
                self.field.set("");
                self.error = false;
            }
            "⌫" => {
                let mut text = self.field.text();
                text.pop();
                self.field.set(&text);
                (self.error, self.fresh) = (false, false);
            }
            "=" => self.finish(),
            "Deg" => self.degrees = !self.degrees,
            "( )" => {
                let text = self.field.text();
                let open = text.matches('(').count() > text.matches(')').count();
                let ready = text.ends_with(|c: char| c.is_alphanumeric() || ")!%π".contains(c));
                self.insert(if open && ready { ")" } else { "(" });
            }
            "sin" | "cos" | "tan" | "ln" | "log" => self.insert(&format!("{key}(")),
            "√" => self.insert("√("),
            _ => self.insert(key),
        }
        self.at = None;
    }

    fn finish(&mut self) {
        if self.field.is_empty() {
            return;
        }
        match self.value() {
            Some(value) => {
                let sum = self.field.text();
                let shown = calc::format(value).replace('-', "−");
                // Pressing Enter on an answer should not fill the history with it.
                if sum != shown {
                    self.past.push((sum, value));
                    if self.past.len() > 200 {
                        self.past.remove(0);
                    }
                }
                self.field.set(&shown);
                self.fresh = true;
            }
            None => self.error = true,
        }
    }

    fn recall(&mut self, back: bool) {
        let n = self.past.len();
        self.at = match (self.at, back) {
            (None, true) => n.checked_sub(1),
            (None, false) => None,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) => Some(i + 1).filter(|&i| i < n),
        };
        let text = self.at.map_or(String::new(), |i| self.past[i].0.clone());
        self.field.set(&text);
        (self.fresh, self.error) = (false, false);
    }
}

impl liten_win::App for Calculator {
    type Message = ();

    fn draw(&mut self, p: &mut Sheet) {
        let (w, h) = (p.width(), p.height());
        let c = theme();
        clear(p, c.window);
        self.hot.clear();

        // The keys take the lower part, and the history whatever is left above.
        let keys = (h * 0.66).min(430.0);
        let small = (keys * 0.1).round();
        let big = ((keys - 2.0 * small - PAD) / 5.0).floor();
        let top = h - keys - PAD * 0.4;
        let answer = Rect::new(PAD, top - 40.0, w - 2.0 * PAD, 34.0);
        self.line = Rect::new(PAD, answer.y - 46.0, w - 2.0 * PAD, 46.0);

        let mut y = self.line.y - 16.0;
        for (i, (sum, value)) in self.past.iter().enumerate().rev() {
            if y < 12.0 {
                break;
            }
            let result = calc::grouped(*value);
            let split = w - PAD - self.text.width(&result, 13.0) - 14.0;
            for (r, answer) in [(Rect::new(PAD, y - 12.0, split - PAD - 18.0, 24.0), false), (Rect::new(split, y - 12.0, w - PAD - split, 24.0), true)] {
                let hot = Hot::Past(i, answer);
                if self.hover.as_ref() == Some(&hot) {
                    r.fill(p, 6.0, c.raised);
                }
                self.hot.push((r, hot));
            }
            self.text.draw(p, &self.text.fit(sum, 13.0, split - 44.0), PAD + 8.0, y, 13.0, c.muted);
            self.text.draw(p, "=", split - 11.0, y, 13.0, c.muted);
            self.text.right(p, &result, w - PAD - 6.0, y, 13.0, c.text);
            y -= 25.0;
        }

        // Long sums get smaller letters before they start to scroll.
        let shown = self.field.text();
        let px = (30.0 * (self.line.w - 24.0) / self.text.width(&shown, 30.0).max(1.0)).clamp(17.0, 30.0);
        self.field.draw(p, &self.text, self.line, px, "0", true);
        let (note, color) = match self.value() {
            _ if self.error => ("That does not work out".into(), c.danger),
            Some(_) if self.fresh => (String::new(), c.muted),
            Some(v) => (format!("= {}", calc::grouped(v)), c.muted),
            None => (String::new(), c.muted),
        };
        self.text.right(p, &note, answer.right() - 10.0, answer.mid().1, 17.0, color);

        let mut row = |p: &mut Sheet, labels: &[&'static str], y: f32, height: f32, large: bool| {
            let each = (w - 2.0 * PAD + 6.0) / labels.len() as f32;
            for (i, &label) in labels.iter().enumerate() {
                let r = Rect::new(PAD + i as f32 * each, y, each - 6.0, height - 6.0);
                let hot = Hot::Key(label);
                let (hover, down) = (self.hover.as_ref() == Some(&hot), self.pressed == Some(label));
                let (mut face, ink) = match label {
                    "=" => (c.accent, c.ink),
                    "÷" | "×" | "−" | "+" => (mix(c.raised, c.accent, 0.24), c.text),
                    _ if !large => (c.window, c.muted),
                    "C" | "( )" | "%" | "⌫" => (mix(c.window, c.raised, 0.55), c.text),
                    _ => (c.raised, c.text),
                };
                if hover {
                    face = mix(face, c.text, 0.1);
                }
                if down {
                    face = mix(face, c.text, 0.2);
                }
                r.fill(p, if large { 12.0 } else { 8.0 }, face);
                let label = if label == "Deg" && !self.degrees { "Rad" } else { label };
                match label {
                    "⌫" => {
                        // Not every font has this sign.
                        liten_draw::icon(p, "arrow-left", r.mid().0, r.mid().1, 20.0, ink);
                    }
                    _ => self.text.centre(p, label, r.mid().0, r.mid().1, if large { 20.0 } else { 14.0 }, ink, if label == "=" { Weight::Bold } else { Weight::Regular }),
                }
                self.hot.push((r, hot));
            }
        };
        for (i, labels) in FUNCTIONS.iter().enumerate() {
            row(p, labels, top + i as f32 * small, small, false);
        }
        for (i, labels) in KEYS.iter().enumerate() {
            row(p, labels, top + 2.0 * small + 4.0 + i as f32 * big, big, true);
        }
        round_rect(p, PAD, top - 3.0, w - 2.0 * PAD, 1.0, 0.0, c.border);
    }

    fn key(&mut self, key: &KeyEvent, mods: Modifiers) {
        match key.keysym {
            Keysym::Up => return self.recall(true),
            Keysym::Down => return self.recall(false),
            Keysym::Escape => return self.press("C"),
            Keysym::equal if !mods.ctrl => return self.press("="),
            Keysym::c if mods.ctrl => {
                // Without a selection, copy the answer.
                if let Some(v) = self.value() {
                    return liten_win::copy(&calc::format(v));
                }
            }
            _ => {}
        }
        let typed = liten_win::typed(key, mods);
        if !typed.is_empty() {
            for c in typed.chars() {
                let c = match c {
                    '*' => '×',
                    '/' => '÷',
                    '-' => '−',
                    c => c,
                };
                if c.is_alphanumeric() || "+−×÷^!%().,π√ ".contains(c) {
                    self.insert(&c.to_string());
                }
            }
            self.at = None;
            return;
        }
        match self.field.key(key, mods) {
            Edit::Submit => self.finish(),
            Edit::Changed | Edit::Moved => (self.error, self.fresh) = (false, false),
            _ => {}
        }
    }

    fn pointer(&mut self, event: Pointer, mods: Modifiers) -> bool {
        let px = 30.0;
        match event {
            Pointer::Press { x, y, button: Button::Left, clicks } => {
                if self.line.has(x, y) {
                    self.field.press(&self.text, self.line, px, x, clicks, mods.shift);
                    return true;
                }
                match self.hot.iter().find(|(r, _)| r.has(x, y)).map(|(_, h)| h.clone()) {
                    Some(Hot::Key(key)) => {
                        self.pressed = Some(key);
                        self.press(key);
                    }
                    Some(Hot::Past(i, answer)) => {
                        let (sum, value) = self.past[i].clone();
                        if answer {
                            self.insert(&calc::format(value).replace('-', "−"));
                        } else {
                            self.field.set(&sum);
                            self.fresh = false;
                        }
                    }
                    None => return false,
                }
                true
            }
            Pointer::Move { x, y, .. } => {
                let hover = self.hot.iter().find(|(r, _)| r.has(x, y)).map(|(_, h)| h.clone());
                let changed = hover != self.hover;
                self.hover = hover;
                changed
            }
            Pointer::Release { .. } => self.pressed.take().is_some(),
            Pointer::Leave => self.hover.take().is_some(),
            _ => false,
        }
    }

    fn title(&self) -> String {
        "Calculator".into()
    }

    fn cursor(&self) -> CursorIcon {
        CursorIcon::Default
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    liten_win::settings();
    let app = Calculator {
        text: Text::load()?,
        field: Field::default(),
        line: Rect::default(),
        past: Vec::new(),
        at: None,
        degrees: true,
        error: false,
        fresh: false,
        hot: Vec::new(),
        hover: None,
        pressed: None,
    };
    let (_sender, messages) = channel();
    liten_win::run("liten-calc", (360, 600), app, messages)
}
