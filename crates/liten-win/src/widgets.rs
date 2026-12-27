//! Controls drawn with `liten_draw`. Each one is a plain value that an app stores, draws and
//! passes events to; nothing here keeps hidden state.

use std::time::{Duration, Instant};

use liten_draw::{alpha, border, circle, icon, mix, round_rect, shadow, theme, Rgba, Text, Weight};
use liten_draw::Sheet;

use crate::{typed, KeyEvent, Keysym, Modifiers};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    /// The rectangle with two opposite corners.
    pub fn span(a: (f32, f32), b: (f32, f32)) -> Self {
        Rect::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs())
    }
    pub fn meets(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
    pub fn inset(&self, by: f32) -> Self {
        Rect::new(self.x + by, self.y + by, self.w - by * 2.0, self.h - by * 2.0)
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn mid(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn fill(&self, p: &mut Sheet, radius: f32, color: Rgba) {
        round_rect(p, self.x, self.y, self.w, self.h, radius, color);
    }
    pub fn outline(&self, p: &mut Sheet, radius: f32, width: f32, color: Rgba) {
        border(p, self.x, self.y, self.w, self.h, radius, width, color);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Normal,
    Primary,
    Danger,
    /// No background until the pointer is over it.
    Flat,
}

pub fn button(p: &mut Sheet, t: &Text, r: Rect, label: &str, style: Style, hover: bool) {
    let c = theme();
    let (back, ink) = match style {
        Style::Normal => (if hover { c.hover } else { c.raised }, c.text),
        Style::Flat => (if hover { c.raised } else { alpha(c.raised, 0) }, c.text),
        Style::Primary => (if hover { mix(c.accent, c.text, 0.18) } else { c.accent }, c.ink),
        Style::Danger => (if hover { mix(c.danger, c.text, 0.18) } else { c.danger }, c.ink),
    };
    r.fill(p, 8.0, back);
    t.centre(p, label, r.mid().0, r.mid().1, 13.0, ink, if style == Style::Normal || style == Style::Flat { Weight::Regular } else { Weight::Bold });
}

pub fn icon_button(p: &mut Sheet, r: Rect, name: &str, enabled: bool, active: bool, hover: bool) {
    let c = theme();
    if active {
        r.fill(p, 8.0, c.selected());
    } else if hover && enabled {
        r.fill(p, 8.0, c.hover);
    }
    let color = if !enabled { alpha(c.muted, 110) } else if active { c.accent } else { c.text };
    icon(p, name, r.mid().0, r.mid().1, 18.0, color);
}

/// A 40 by 22 switch with its top left corner at (x, y).
pub fn toggle(p: &mut Sheet, x: f32, y: f32, on: bool) {
    let c = theme();
    round_rect(p, x, y, 40.0, 22.0, 11.0, if on { c.accent } else { c.hover });
    circle(p, if on { x + 29.0 } else { x + 11.0 }, y + 11.0, 8.0, if on { c.ink } else { c.text });
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edit {
    /// The key means nothing to a text field.
    Ignored,
    Moved,
    Changed,
    Submit,
    Cancel,
}

/// One line of editable text with a cursor, a selection and the usual shortcuts.
#[derive(Clone, Default)]
pub struct Field {
    chars: Vec<char>,
    cursor: usize,
    anchor: usize,
    scroll: f32,
    pub secret: bool,
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The next word boundary from `at`, going back or forward.
pub fn jump(chars: &[char], mut at: usize, forward: bool) -> usize {
    if forward {
        while at < chars.len() && !word(chars[at]) {
            at += 1;
        }
        while at < chars.len() && word(chars[at]) {
            at += 1;
        }
    } else {
        while at > 0 && !word(chars[at - 1]) {
            at -= 1;
        }
        while at > 0 && word(chars[at - 1]) {
            at -= 1;
        }
    }
    at
}

/// The word around `at`, or the single character there.
pub fn word_at(chars: &[char], at: usize) -> (usize, usize) {
    if chars.is_empty() {
        return (0, 0);
    }
    let at = at.min(chars.len() - 1);
    if !word(chars[at]) {
        return (at, at + 1);
    }
    let start = chars[..at].iter().rposition(|c| !word(*c)).map_or(0, |i| i + 1);
    let end = chars[at..].iter().position(|c| !word(*c)).map_or(chars.len(), |i| at + i);
    (start, end)
}

impl Field {
    /// Starts with everything selected, so that typing replaces it.
    pub fn new(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        Field { cursor: chars.len(), chars, ..Self::default() }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn set(&mut self, text: &str) {
        *self = Field { secret: self.secret, ..Field::new(text) };
        self.anchor = self.cursor;
    }

    pub fn select(&mut self, from: usize, to: usize) {
        self.anchor = from.min(self.chars.len());
        self.cursor = to.min(self.chars.len());
    }

    fn range(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    pub fn insert(&mut self, text: &str) {
        let (from, to) = self.range();
        let new: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        self.cursor = from + new.len();
        self.anchor = self.cursor;
        self.chars.splice(from..to, new);
    }

    fn selection(&self) -> String {
        let (from, to) = self.range();
        self.chars[from..to].iter().collect()
    }

    pub fn key(&mut self, key: &KeyEvent, mods: Modifiers) -> Edit {
        let (from, to) = self.range();
        let picked = from != to;
        let step = |at: usize, forward: bool, chars: &[char]| match (mods.ctrl, forward) {
            (true, _) => jump(chars, at, forward),
            (_, true) => (at + 1).min(chars.len()),
            _ => at.saturating_sub(1),
        };
        let target = match key.keysym {
            Keysym::Return | Keysym::KP_Enter => return Edit::Submit,
            Keysym::Escape => return Edit::Cancel,
            Keysym::Left if picked && !mods.shift && !mods.ctrl => from,
            Keysym::Right if picked && !mods.shift && !mods.ctrl => to,
            Keysym::Left if !mods.alt => step(self.cursor, false, &self.chars),
            Keysym::Right if !mods.alt => step(self.cursor, true, &self.chars),
            Keysym::Home => 0,
            Keysym::End => self.chars.len(),
            Keysym::BackSpace | Keysym::Delete => {
                if !picked {
                    self.anchor = step(self.cursor, key.keysym == Keysym::Delete, &self.chars);
                }
                self.insert("");
                return Edit::Changed;
            }
            Keysym::a if mods.ctrl => {
                self.select(0, self.chars.len());
                return Edit::Moved;
            }
            Keysym::c | Keysym::x if mods.ctrl => {
                if picked && !self.secret {
                    crate::copy(&self.selection());
                    if key.keysym == Keysym::x {
                        self.insert("");
                        return Edit::Changed;
                    }
                }
                return Edit::Moved;
            }
            Keysym::v if mods.ctrl => {
                if let Some(text) = crate::paste() {
                    self.insert(text.lines().next().unwrap_or(""));
                }
                return Edit::Changed;
            }
            _ => {
                let text = typed(key, mods);
                if text.is_empty() {
                    return Edit::Ignored;
                }
                self.insert(&text);
                return Edit::Changed;
            }
        };
        self.cursor = target;
        if !mods.shift {
            self.anchor = target;
        }
        Edit::Moved
    }

    fn shown(&self) -> Vec<char> {
        if self.secret { vec!['•'; self.chars.len()] } else { self.chars.clone() }
    }

    /// The gap between characters nearest to `x`, measured from where the text starts.
    fn at(&self, t: &Text, x: f32, px: f32) -> usize {
        let mut pen = -self.scroll;
        for (i, c) in self.shown().into_iter().enumerate() {
            let w = t.char_width(c, px);
            if x < pen + w / 2.0 {
                return i;
            }
            pen += w;
        }
        self.chars.len()
    }

    /// `r` must be the rectangle that was passed to `draw`.
    pub fn press(&mut self, t: &Text, r: Rect, px: f32, x: f32, clicks: u8, extend: bool) {
        let at = self.at(t, x - r.x - 10.0, px);
        match clicks {
            1 => {
                self.cursor = at;
                if !extend {
                    self.anchor = at;
                }
            }
            2 => (self.anchor, self.cursor) = word_at(&self.chars, at),
            _ => self.select(0, self.chars.len()),
        }
    }

    pub fn drag(&mut self, t: &Text, r: Rect, px: f32, x: f32) {
        self.cursor = self.at(t, x - r.x - 10.0, px);
    }

    /// Draws the text and cursor inside `r`. The caller draws the box.
    pub fn draw(&mut self, p: &mut Sheet, t: &Text, r: Rect, px: f32, hint: &str, focused: bool) {
        let c = theme();
        let (left, room, mid) = (r.x + 10.0, r.w - 20.0, r.mid().1);
        if self.chars.is_empty() {
            t.draw(p, &t.fit(hint, px, room), left, mid, px, alpha(c.muted, 190));
        }
        let shown = self.shown();
        let to = |n: usize| shown[..n].iter().map(|c| t.char_width(*c, px)).sum::<f32>();
        let caret = to(self.cursor);
        if caret - self.scroll > room {
            self.scroll = caret - room;
        }
        self.scroll = self.scroll.min(caret).min((to(shown.len()) - room + 2.0).max(0.0));
        let clip = (left - 1.0, left + room + 1.0);
        let (from, end) = self.range();
        if focused && from != end {
            let (a, b) = ((left + to(from) - self.scroll).max(clip.0), (left + to(end) - self.scroll).min(clip.1));
            round_rect(p, a, mid - px * 0.8, b - a, px * 1.6, 3.0, alpha(c.accent, 90));
        }
        let text: String = shown.iter().collect();
        t.paint(p, &text, left - self.scroll, mid, px, c.text, Weight::Regular, clip);
        if focused {
            round_rect(p, left + caret - self.scroll - 0.5, mid - px * 0.72, 1.6, px * 1.44, 0.5, c.accent);
        }
    }

    /// A field with its usual box.
    pub fn draw_boxed(&mut self, p: &mut Sheet, t: &Text, r: Rect, px: f32, hint: &str, focused: bool) {
        let c = theme();
        r.fill(p, 8.0, if c.light { c.window } else { mix(c.window, [0, 0, 0, 255], 0.25) });
        r.outline(p, 8.0, if focused { 1.6 } else { 1.0 }, if focused { c.accent } else { c.border });
        self.draw(p, t, r, px, hint, focused);
    }
}

/// A context menu. `A` is whatever the app wants back.
#[derive(Clone)]
pub struct Menu<A> {
    pub items: Vec<Item<A>>,
    rect: Rect,
    hover: Option<usize>,
}

#[derive(Clone)]
pub struct Item<A> {
    pub action: Option<A>,
    pub label: String,
    pub icon: &'static str,
    pub hint: String,
    pub enabled: bool,
    pub danger: bool,
}

pub enum Picked<A> {
    /// Still open. True if it needs drawing again.
    Open(bool),
    Closed,
    Action(A),
}

impl<A> Item<A> {
    pub fn new(action: A, icon: &'static str, label: impl Into<String>, hint: &str) -> Self {
        Item { action: Some(action), label: label.into(), icon, hint: hint.into(), enabled: true, danger: false }
    }
    pub fn line() -> Self {
        Item { action: None, label: String::new(), icon: "", hint: String::new(), enabled: false, danger: false }
    }
    pub fn when(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    fn height(&self) -> f32 {
        if self.action.is_some() { 30.0 } else { 9.0 }
    }
}

impl<A: Clone> Menu<A> {
    /// Opens at (x, y), moved as needed to fit a window of `size`.
    pub fn new(t: &Text, items: Vec<Item<A>>, x: f32, y: f32, size: (f32, f32)) -> Self {
        let w = items.iter().map(|i| t.width(&i.label, 13.0) + t.width(&i.hint, 11.5) + 84.0).fold(180.0, f32::max).min(size.0 - 8.0);
        let h = items.iter().map(Item::height).sum::<f32>() + 12.0;
        let y = if y + h > size.1 - 4.0 && y - h > 4.0 { y - h } else { y.min(size.1 - h - 4.0).max(4.0) };
        Menu { items, rect: Rect::new(x.min(size.0 - w - 4.0).max(4.0), y, w, h), hover: None }
    }

    /// Width and height, for menus that get a surface of their own.
    pub fn size(&self) -> (f32, f32) {
        (self.rect.w, self.rect.h)
    }

    fn at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.rect.has(x, y) {
            return None;
        }
        let mut top = self.rect.y + 6.0;
        self.items.iter().position(|i| {
            let hit = y >= top && y < top + i.height();
            top += i.height();
            hit && i.enabled
        })
    }

    pub fn draw(&self, p: &mut Sheet, t: &Text) {
        let c = theme();
        let r = self.rect;
        shadow(p, r.x, r.y, r.w, r.h, 12.0, 18.0);
        r.fill(p, 12.0, alpha(c.solid, 255));
        r.outline(p, 12.0, 1.0, c.border);
        let mut y = r.y + 6.0;
        for (i, item) in self.items.iter().enumerate() {
            let h = item.height();
            if item.action.is_none() {
                round_rect(p, r.x + 10.0, y + 4.0, r.w - 20.0, 1.0, 0.0, c.border);
            } else {
                let hot = self.hover == Some(i);
                if hot {
                    round_rect(p, r.x + 6.0, y, r.w - 12.0, h, 7.0, if item.danger { c.danger } else { c.accent });
                }
                let ink = match (item.enabled, hot, item.danger) {
                    (false, ..) => alpha(c.muted, 120),
                    (_, true, _) => c.ink,
                    (_, _, true) => c.danger,
                    _ => c.text,
                };
                icon(p, item.icon, r.x + 24.0, y + h / 2.0, 16.0, ink);
                t.draw(p, &t.fit(&item.label, 13.0, r.w - 56.0), r.x + 42.0, y + h / 2.0, 13.0, ink);
                t.right(p, &item.hint, r.right() - 16.0, y + h / 2.0, 11.5, if hot { c.ink } else { alpha(c.muted, 200) });
            }
            y += h;
        }
    }

    pub fn moved(&mut self, x: f32, y: f32) -> bool {
        let hover = self.at(x, y);
        std::mem::replace(&mut self.hover, hover) != hover
    }

    pub fn press(&self, x: f32, y: f32) -> Picked<A> {
        match self.at(x, y).and_then(|i| self.items[i].action.clone()) {
            Some(action) => Picked::Action(action),
            None if self.rect.has(x, y) => Picked::Open(false),
            None => Picked::Closed,
        }
    }

    pub fn key(&mut self, key: &KeyEvent) -> Picked<A> {
        let n = self.items.len();
        let forward = match key.keysym {
            Keysym::Down | Keysym::Tab => true,
            Keysym::Up => false,
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                return self.hover.and_then(|i| self.items[i].action.clone()).map_or(Picked::Closed, Picked::Action)
            }
            _ => return Picked::Closed,
        };
        let mut at = self.hover.unwrap_or(if forward { n - 1 } else { 0 });
        for _ in 0..n {
            at = if forward { (at + 1) % n } else { (at + n - 1) % n };
            if self.items[at].enabled {
                self.hover = Some(at);
                break;
            }
        }
        Picked::Open(true)
    }
}

/// How far a list is scrolled, with a bar that can be dragged.
#[derive(Clone, Copy, Default, Debug)]
pub struct Scroll {
    pub offset: f32,
    content: f32,
    view: Rect,
    grab: Option<f32>,
}

impl Scroll {
    /// Call while drawing, once the content's height is known.
    pub fn fit(&mut self, view: Rect, content: f32) {
        self.view = view;
        self.content = content;
        self.offset = self.offset.clamp(0.0, self.limit());
    }

    fn limit(&self) -> f32 {
        (self.content - self.view.h).max(0.0)
    }

    pub fn by(&mut self, amount: f32) -> bool {
        let before = self.offset;
        self.offset = (self.offset + amount).clamp(0.0, self.limit());
        self.offset != before
    }

    /// Scrolls just enough to show from `top` to `bottom`, in content coordinates.
    pub fn show(&mut self, top: f32, bottom: f32) {
        if top < self.offset {
            self.offset = top;
        } else if bottom > self.offset + self.view.h {
            self.offset = bottom - self.view.h;
        }
        self.offset = self.offset.max(0.0);
    }

    fn thumb(&self) -> Option<Rect> {
        if self.limit() < 1.0 {
            return None;
        }
        let h = (self.view.h * self.view.h / self.content).clamp(28.0, self.view.h.max(28.0));
        let y = self.view.y + (self.view.h - h) * self.offset / self.limit();
        Some(Rect::new(self.view.right() - 9.0, y, 7.0, h))
    }

    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }

    /// Returns true if the press landed on the bar.
    pub fn press(&mut self, x: f32, y: f32) -> bool {
        let Some(thumb) = self.thumb().filter(|_| x >= self.view.right() - 12.0 && self.view.has(x, y)) else { return false };
        // Pressing the track jumps there.
        self.grab = Some(if thumb.y <= y && y < thumb.bottom() { y - thumb.y } else { thumb.h / 2.0 });
        self.drag(y);
        true
    }

    pub fn drag(&mut self, y: f32) -> bool {
        let (Some(grab), Some(thumb)) = (self.grab, self.thumb()) else { return false };
        let room = (self.view.h - thumb.h).max(1.0);
        self.offset = ((y - grab - self.view.y) / room * self.limit()).clamp(0.0, self.limit());
        true
    }

    pub fn release(&mut self) -> bool {
        self.grab.take().is_some()
    }

    pub fn draw(&self, p: &mut Sheet) {
        if let Some(thumb) = self.thumb() {
            let c = theme();
            thumb.fill(p, 3.5, if self.grab.is_some() { c.accent } else { alpha(c.muted, 120) });
        }
    }
}

/// A question over the window, with an optional text field.
pub struct Dialog<A> {
    pub title: String,
    pub body: String,
    pub field: Option<Field>,
    pub hint: String,
    /// Left to right. The last one is chosen by Enter.
    pub buttons: Vec<(String, Style, Option<A>)>,
    rect: Rect,
    hover: Option<usize>,
}

pub enum Answer<A> {
    Open(bool),
    Cancelled,
    /// The action and what was typed.
    Given(A, String),
}

impl<A: Clone> Dialog<A> {
    pub fn new(title: impl Into<String>, body: impl Into<String>, action: A, label: &str, style: Style) -> Self {
        Dialog {
            title: title.into(),
            body: body.into(),
            field: None,
            hint: String::new(),
            buttons: vec![("Cancel".into(), Style::Normal, None), (label.into(), style, Some(action))],
            rect: Rect::default(),
            hover: None,
        }
    }

    pub fn ask(mut self, field: Field, hint: &str) -> Self {
        self.field = Some(field);
        self.hint = hint.into();
        self
    }

    fn button_rect(&self, i: usize) -> Rect {
        let n = self.buttons.len() as f32;
        let w = ((self.rect.w - 40.0 - (n - 1.0) * 10.0) / n).min(150.0);
        let x = self.rect.right() - 20.0 - (n - i as f32) * w - (n - 1.0 - i as f32) * 10.0;
        Rect::new(x, self.rect.bottom() - 54.0, w, 34.0)
    }

    fn field_rect(&self) -> Rect {
        Rect::new(self.rect.x + 20.0, self.rect.bottom() - 104.0, self.rect.w - 40.0, 36.0)
    }

    pub fn draw(&mut self, p: &mut Sheet, t: &Text) {
        let c = theme();
        let (w, h) = (p.width(), p.height());
        round_rect(p, 0.0, 0.0, w, h, 0.0, [0, 0, 0, 110]);
        let width = 400.0f32.min(w - 24.0);
        let lines = t.wrap(&self.body, 13.0, width - 40.0, 8);
        let height = 118.0 + lines.len() as f32 * 19.0 + if self.field.is_some() { 48.0 } else { 0.0 };
        self.rect = Rect::new(((w - width) / 2.0).round(), ((h - height) / 2.0).round().max(4.0), width, height);
        let r = self.rect;
        shadow(p, r.x, r.y, r.w, r.h, 16.0, 26.0);
        r.fill(p, 16.0, alpha(c.solid, 255));
        r.outline(p, 16.0, 1.0, c.border);
        t.bold(p, &t.fit(&self.title, 15.0, r.w - 40.0), r.x + 20.0, r.y + 28.0, 15.0, c.text);
        for (i, line) in lines.iter().enumerate() {
            t.draw(p, line, r.x + 20.0, r.y + 56.0 + i as f32 * 19.0, 13.0, c.muted);
        }
        let at = self.field_rect();
        let hint = self.hint.clone();
        if let Some(field) = &mut self.field {
            field.draw_boxed(p, t, at, 13.5, &hint, true);
        }
        for i in 0..self.buttons.len() {
            button(p, t, self.button_rect(i), &self.buttons[i].0, self.buttons[i].1, self.hover == Some(i));
        }
    }

    fn give(&self, i: usize) -> Answer<A> {
        match &self.buttons[i].2 {
            Some(action) => Answer::Given(action.clone(), self.field.as_ref().map_or_else(String::new, Field::text)),
            None => Answer::Cancelled,
        }
    }

    pub fn key(&mut self, key: &KeyEvent, mods: Modifiers) -> Answer<A> {
        match key.keysym {
            Keysym::Escape => return Answer::Cancelled,
            Keysym::Return | Keysym::KP_Enter => return self.give(self.buttons.len() - 1),
            _ => {}
        }
        Answer::Open(self.field.as_mut().is_some_and(|f| f.key(key, mods) != Edit::Ignored))
    }

    pub fn moved(&mut self, t: &Text, x: f32, y: f32, held: bool) -> bool {
        let r = self.field_rect();
        if let Some(field) = self.field.as_mut().filter(|_| held && r.has(x.clamp(r.x, r.right() - 1.0), y)) {
            field.drag(t, r, 13.5, x);
            return true;
        }
        let hover = (0..self.buttons.len()).find(|&i| self.button_rect(i).has(x, y));
        std::mem::replace(&mut self.hover, hover) != hover
    }

    pub fn press(&mut self, t: &Text, x: f32, y: f32, clicks: u8) -> Answer<A> {
        if let Some(i) = (0..self.buttons.len()).find(|&i| self.button_rect(i).has(x, y)) {
            return self.give(i);
        }
        let r = self.field_rect();
        if let Some(field) = self.field.as_mut().filter(|_| r.has(x, y)) {
            field.press(t, r, 13.5, x, clicks, false);
        }
        Answer::Open(true)
    }
}

/// A short message near the bottom of the window that goes away by itself.
pub struct Toast {
    pub text: String,
    pub error: bool,
    until: Instant,
}

impl Toast {
    pub fn new(text: impl Into<String>, error: bool) -> Self {
        Toast { text: text.into(), error, until: Instant::now() + Duration::from_secs(if error { 6 } else { 3 }) }
    }
    pub fn over(&self) -> bool {
        Instant::now() >= self.until
    }
    pub fn draw(&self, p: &mut Sheet, t: &Text, middle: f32, bottom: f32) {
        let c = theme();
        let text = t.fit(&self.text, 13.0, (p.width() - 80.0).max(60.0));
        let w = t.width(&text, 13.0) + 50.0;
        let x = (middle - w / 2.0).max(6.0);
        shadow(p, x, bottom - 38.0, w, 36.0, 18.0, 14.0);
        round_rect(p, x, bottom - 38.0, w, 36.0, 18.0, alpha(c.solid, 255));
        border(p, x, bottom - 38.0, w, 36.0, 18.0, 1.0, c.border);
        let (name, tint) = if self.error { ("warning", c.danger) } else { ("check", c.success) };
        icon(p, name, x + 21.0, bottom - 20.0, 16.0, tint);
        t.draw(p, &text, x + 36.0, bottom - 20.0, 13.0, c.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(field: &mut Field, keysym: Keysym, mods: Modifiers) -> Edit {
        let utf8 = keysym.key_char().map(String::from);
        field.key(&KeyEvent { time: 0, raw_code: 0, keysym, utf8 }, mods)
    }

    #[test]
    fn fields_edit_by_character_and_word() {
        let (none, ctrl) = (Modifiers::default(), Modifiers { ctrl: true, ..Default::default() });
        let mut f = Field::default();
        f.insert("één two-three");
        press(&mut f, Keysym::BackSpace, ctrl);
        assert_eq!(f.text(), "één two-");
        press(&mut f, Keysym::Home, none);
        press(&mut f, Keysym::Delete, none);
        assert_eq!(f.text(), "én two-");
        press(&mut f, Keysym::a, ctrl);
        assert_eq!(press(&mut f, Keysym::x, none), Edit::Changed);
        assert_eq!(f.text(), "x");
        assert_eq!(press(&mut f, Keysym::Return, none), Edit::Submit);
    }

    #[test]
    fn scrolling_stays_within_the_content() {
        let mut s = Scroll::default();
        s.fit(Rect::new(0.0, 0.0, 100.0, 100.0), 300.0);
        s.by(1000.0);
        assert_eq!(s.offset, 200.0);
        s.show(20.0, 40.0);
        assert_eq!(s.offset, 20.0);
        assert!(s.press(95.0, 99.0));
        s.drag(500.0);
        assert_eq!(s.offset, 200.0);
        s.fit(Rect::new(0.0, 0.0, 100.0, 100.0), 50.0);
        assert_eq!(s.offset, 0.0);
    }
}
