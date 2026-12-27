//! Liten Editor: a text editor with tabs, colours and the shortcuts everybody knows.

mod buffer;
mod doc;
mod syntax;

use std::path::{Path, PathBuf};

use buffer::Pos;
use doc::Doc;
use liten_draw::{alpha, circle, icon, mix, round_rect, shadow, theme, Rgba, Text, Weight};
use liten_win::{
    channel,
    widgets::{button, icon_button, Answer, Dialog, Edit, Field, Item, Menu, Picked, Style, Toast},
    Button, CursorIcon, KeyEvent, Keysym, Modifiers, Sheet, Pointer, Rect,
};
use syntax::Kind;

const BAR: f32 = 42.0;
const STATUS: f32 = 27.0;

#[derive(Clone, PartialEq)]
enum Act {
    New,
    Open,
    Save,
    SaveAs,
    Close(usize),
    Show(usize),
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    Replace,
    Goto,
    Next,
    Previous,
    ReplaceOne,
    ReplaceAll,
    Exact,
    Wrap,
    Comment,
    Menu,
    Bigger,
    Smaller,
    Reload,
    CloseWindow,
    CloseBar,
    Suggest(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Find,
    Goto,
    Open,
    SaveAs,
}

/// The strip under the tabs that asks for something.
struct Bar {
    mode: Mode,
    field: Field,
    /// The second field when replacing.
    with: Option<Field>,
    second: bool,
    /// File names that fit what has been typed so far.
    names: Vec<String>,
    at: Option<usize>,
}

#[derive(PartialEq)]
enum Drag {
    None,
    Text,
    /// Selecting whole words or lines, starting from this one.
    Words(Pos, Pos),
    Lines(usize),
    Field(bool),
}

struct Editor {
    docs: Vec<Doc>,
    doc: usize,
    mono: Text,
    text: Text,
    px: f32,
    usual: f32,
    /// Size of a character and height of a row.
    cell: (f32, f32),
    window: (f32, f32),
    focused: bool,
    bar: Option<Bar>,
    /// What is being searched for, with capitals mattering or not, and where it was found.
    exact: bool,
    found: Vec<(Pos, Pos)>,
    searched: (usize, u64, String, bool),
    menu: Option<Menu<Act>>,
    dialog: Option<Dialog<Act>>,
    toast: Option<Toast>,
    drag: Drag,
    pointer: (f32, f32),
    hot: Vec<(Rect, Act)>,
    hover: Option<Act>,
    fields: (Rect, Rect),
    /// Set after closing a file with changes was agreed to for the whole window.
    closed: bool,
}

fn home() -> PathBuf {
    liten_draw::config::home()
}

/// What was typed as a path, with ~ and relative names understood.
fn full(text: &str, folder: &Path) -> PathBuf {
    match text.trim().strip_prefix('~') {
        Some(rest) => home().join(rest.trim_start_matches('/')),
        None => folder.join(text.trim()),
    }
}

fn short(path: &Path) -> String {
    match path.strip_prefix(home()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

fn ink(kind: Kind) -> Rgba {
    let c = theme();
    let pick = |dark: [u8; 3], light: [u8; 3]| {
        let [r, g, b] = if c.light { light } else { dark };
        [r, g, b, 255]
    };
    match kind {
        Kind::Plain => c.text,
        Kind::Keyword => pick([203, 166, 247], [136, 57, 239]),
        Kind::Type => pick([249, 226, 175], [168, 104, 8]),
        Kind::Text | Kind::Added => pick([166, 227, 161], [46, 134, 36]),
        Kind::Number => pick([250, 179, 135], [208, 80, 10]),
        Kind::Comment => pick([127, 132, 156], [124, 127, 147]),
        Kind::Call => pick([137, 180, 250], [30, 102, 245]),
        Kind::Key => pick([148, 226, 213], [16, 124, 130]),
        Kind::Removed => pick([243, 139, 168], [200, 20, 56]),
    }
}

impl Editor {
    fn d(&self) -> &Doc {
        &self.docs[self.doc]
    }

    fn dm(&mut self) -> &mut Doc {
        &mut self.docs[self.doc]
    }

    fn zoom(&mut self, px: f32) {
        self.px = px.clamp(7.0, 40.0);
        self.cell = (self.mono.width("M", self.px).round().max(1.0), (self.px * 1.45).round());
    }

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast::new(text, error));
    }

    fn bar_height(&self) -> f32 {
        match &self.bar {
            None => 0.0,
            Some(b) if b.with.is_some() => 80.0,
            Some(_) => 44.0,
        }
    }

    /// Where the text goes, without the line numbers.
    fn view(&self) -> Rect {
        let digits = self.d().text.lines.len().to_string().len().max(3) as f32;
        let left = (digits * self.cell.0 * 0.86 + 26.0).round();
        let top = BAR + self.bar_height();
        Rect::new(left, top, self.window.0 - left, (self.window.1 - top - STATUS).max(1.0))
    }

    fn columns(&self) -> usize {
        ((self.view().w - 18.0) / self.cell.0).max(8.0) as usize
    }

    /// Scrolls so that the cursor can be seen.
    fn follow(&mut self) {
        let (columns, height) = (self.columns(), self.cell.1);
        let view = self.view();
        let d = self.dm();
        d.lay(columns);
        let (row, cell) = d.place(d.text.cursor);
        d.scroll.fit(view, d.rows() as f32 * height + view.h * 0.4);
        let (top, seen) = (row as f32 * height, d.scroll.offset);
        if top < seen - view.h * 0.3 || top > seen + view.h * 1.3 {
            // After a long jump, show what is around the place as well.
            d.scroll.offset = (top - view.h * 0.4).max(0.0);
        }
        // Keep a line of context in view above and below.
        d.scroll.show((row as f32 - 1.0).max(0.0) * height, (row + 2) as f32 * height);
        if d.wrap || cell < d.side {
            d.side = if d.wrap { 0 } else { cell.saturating_sub(8) };
        } else if cell + 4 > d.side + columns {
            d.side = cell + 8 - columns;
        }
    }

    fn at(&self, x: f32, y: f32) -> Pos {
        let (view, d) = (self.view(), self.d());
        let row = ((y - view.y - 6.0 + d.scroll.offset) / self.cell.1).max(0.0) as usize;
        d.position(row.min(d.rows() - 1), (x - view.x) / self.cell.0 + d.side as f32)
    }

    fn open(&mut self, path: &Path) {
        // Going back to a file that is already open beats having it twice.
        let same = |d: &Doc| d.path.as_deref().is_some_and(|p| p == path || (path.exists() && p.canonicalize().ok() == path.canonicalize().ok()));
        if let Some(i) = self.docs.iter().position(same) {
            return self.show(i);
        }
        match Doc::open(path) {
            Ok(doc) => {
                if self.d().blank() {
                    self.docs[self.doc] = doc;
                } else {
                    self.docs.push(doc);
                    self.show(self.docs.len() - 1);
                }
            }
            Err(err) => self.say(err, true),
        }
    }

    fn show(&mut self, i: usize) {
        self.doc = i;
        self.drag = Drag::None;
    }

    fn close(&mut self, i: usize) {
        self.docs.remove(i);
        if self.docs.is_empty() {
            self.closed = true;
            self.docs.push(Doc::new());
        }
        let next = if i < self.doc { self.doc - 1 } else { self.doc };
        self.show(next.min(self.docs.len() - 1));
    }

    fn save(&mut self) {
        if self.d().path.is_none() {
            return self.act(Act::SaveAs);
        }
        // Someone else's changes would be lost without a word.
        if self.d().stale() {
            return self.ask_reload();
        }
        self.write();
    }

    fn write(&mut self) {
        match self.dm().save() {
            Ok(()) => {
                let name = self.d().name();
                self.say(format!("Saved {name}"), false);
            }
            Err(err) => self.say(format!("Not saved: {err}"), true),
        }
    }

    fn ask_reload(&mut self) {
        if self.dialog.is_none() {
            let body = format!("Another program changed “{}”. Your own changes would be lost by loading it.", self.d().name());
            self.dialog = Some(Dialog::new("The file has changed", body, Act::Reload, "Load it", Style::Danger));
        }
    }

    fn open_bar(&mut self, mode: Mode, text: &str, with: bool) {
        self.bar = Some(Bar { mode, field: Field::new(text), with: with.then(Field::default), second: false, names: Vec::new(), at: None });
        self.suggest();
        self.follow();
    }

    /// The folder that file names are relative to.
    fn folder(&self) -> PathBuf {
        let dir = self.d().path.as_ref().and_then(|p| p.parent().map(PathBuf::from));
        dir.unwrap_or_else(|| Some(home().join("Documents")).filter(|d| d.is_dir()).unwrap_or(home()))
    }

    /// Lists the files that what has been typed could be the start of.
    fn suggest(&mut self) {
        let folder = self.folder();
        let Some(bar) = self.bar.as_mut().filter(|b| matches!(b.mode, Mode::Open | Mode::SaveAs)) else { return };
        let typed = bar.field.text();
        let (dir, start) = match typed.rfind('/') {
            Some(i) => (full(&typed[..=i], &folder), typed[i + 1..].to_lowercase()),
            None => (folder, typed.to_lowercase()),
        };
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let fits = name.to_lowercase().starts_with(&start) && (!name.starts_with('.') || start.starts_with('.'));
                fits.then(|| if e.path().is_dir() { name + "/" } else { name })
            })
            .collect();
        names.sort_by_key(|n| (!n.ends_with('/'), n.to_lowercase()));
        names.truncate(9);
        bar.names = names;
        bar.at = None;
    }

    fn complete(&mut self, i: usize) {
        let Some(bar) = &mut self.bar else { return };
        let Some(name) = bar.names.get(i) else { return };
        let typed = bar.field.text();
        let text = format!("{}{name}", &typed[..typed.rfind('/').map_or(0, |i| i + 1)]);
        bar.field.set(&text);
        self.suggest();
    }

    /// Enter in the bar.
    fn submit(&mut self, backwards: bool) {
        let folder = self.folder();
        let Some(bar) = &mut self.bar else { return };
        let text = bar.field.text();
        match bar.mode {
            Mode::Find if bar.second => self.act(Act::ReplaceOne),
            Mode::Find => self.act(if backwards { Act::Previous } else { Act::Next }),
            Mode::Goto => {
                let mut parts = text.split([':', ',', ' ']).map(|n| n.trim().parse::<usize>().ok());
                if let Some(Some(line)) = parts.next() {
                    let column = parts.next().flatten().unwrap_or(1);
                    self.bar = None;
                    self.dm().text.go((line.max(1) - 1, column.max(1) - 1), false);
                    self.follow();
                }
            }
            Mode::Open | Mode::SaveAs => {
                if let Some(i) = bar.at {
                    self.complete(i);
                    // A file is final, a folder is on the way to one.
                    if self.bar.as_ref().is_some_and(|b| b.field.text().ends_with('/')) {
                        return;
                    }
                }
                let Some(bar) = &self.bar else { return };
                let path = full(&bar.field.text(), &folder);
                if path.is_dir() || path.file_name().is_none() {
                    return;
                }
                if bar.mode == Mode::Open {
                    self.bar = None;
                    return self.open(&path);
                }
                let taken = path.exists() && self.d().path.as_ref() != Some(&path);
                if taken && self.dialog.is_none() {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.dialog = Some(Dialog::new("Replace this file?", format!("“{name}” already exists. Saving will replace what is in it."), Act::SaveAs, "Replace", Style::Danger));
                    return;
                }
                self.save_as(path);
            }
        }
    }

    fn save_as(&mut self, path: PathBuf) {
        self.bar = None;
        let old = self.dm().path.replace(path);
        if let Err(err) = self.dm().save() {
            self.dm().path = old;
            return self.say(format!("Not saved: {err}"), true);
        }
        let name = self.d().name();
        self.say(format!("Saved {name}"), false);
    }

    /// Looks for the text in the find box again if anything about it changed.
    fn search(&mut self) {
        let Some(bar) = self.bar.as_ref().filter(|b| b.mode == Mode::Find) else {
            self.found.clear();
            self.searched.1 = u64::MAX;
            return;
        };
        let key = (self.doc, self.d().text.version, bar.field.text(), self.exact);
        if key != self.searched {
            self.found = self.d().text.find(&key.2, self.exact);
            self.searched = key;
        }
    }

    fn seek(&mut self, forward: bool, from: Pos) {
        self.search();
        let next = if forward {
            self.found.iter().find(|f| f.0 >= from).or(self.found.first())
        } else {
            self.found.iter().rev().find(|f| f.1 <= from).or(self.found.last())
        };
        if let Some(&(a, b)) = next {
            self.dm().text.go(a, false);
            self.dm().text.go(b, true);
            self.follow();
        }
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::New => {
                self.docs.push(Doc::new());
                self.show(self.docs.len() - 1);
            }
            Act::Open => self.open_bar(Mode::Open, "", false),
            Act::Save => self.save(),
            Act::SaveAs => {
                let name = self.d().path.as_ref().map_or("untitled.txt".into(), |p| short(p));
                self.open_bar(Mode::SaveAs, &name, false);
                if let Some(bar) = &mut self.bar {
                    let start = name.rfind('/').map_or(0, |i| name[..=i].chars().count());
                    let end = name.rfind('.').filter(|&i| i > start).map_or(name.chars().count(), |i| name[..i].chars().count());
                    bar.field.select(start, end);
                    bar.names.clear();
                }
            }
            Act::Close(i) => {
                if self.docs[i].text.changed() {
                    self.show(i);
                    let body = format!("“{}” has changes that were not saved.", self.docs[i].name());
                    self.dialog = Some(Dialog::new("Close without saving?", body, Act::Close(i), "Discard", Style::Danger));
                } else {
                    self.close(i);
                }
            }
            Act::Show(i) => self.show(i),
            Act::Undo => {
                self.dm().text.step_back();
                self.follow();
            }
            Act::Redo => {
                self.dm().text.step_forward();
                self.follow();
            }
            Act::Cut | Act::Copy => {
                let t = &mut self.dm().text;
                let line = !t.picked();
                let text = if line { t.lines[t.cursor.0].clone() + "\n" } else { t.selected() };
                liten_win::copy(&text);
                if act == Act::Cut {
                    if line { t.delete_lines() } else { t.insert("") }
                    self.follow();
                }
            }
            Act::Paste => {
                if let Some(text) = liten_win::paste() {
                    let text = text.replace("\r\n", "\n");
                    let t = &mut self.dm().text;
                    // A whole copied line goes above this one instead of into it.
                    if !t.picked() && text.ends_with('\n') && text.matches('\n').count() == 1 {
                        let (l, c) = t.cursor;
                        t.replace((l, 0), (l, 0), &text);
                        t.settle((l + 1, c), (l + 1, c));
                    } else {
                        t.insert(&text);
                    }
                    self.follow();
                }
            }
            Act::SelectAll => {
                let end = self.d().text.end();
                self.dm().text.go((0, 0), false);
                self.dm().text.go(end, true);
            }
            Act::Find | Act::Replace => {
                let picked = Some(self.d().text.selected()).filter(|s| !s.is_empty() && !s.contains('\n'));
                let before = self.bar.as_ref().filter(|b| b.mode == Mode::Find).map(|b| b.field.text());
                let text = picked.or(before).unwrap_or_else(|| self.searched.2.clone());
                self.open_bar(Mode::Find, &text, act == Act::Replace);
            }
            Act::Goto => self.open_bar(Mode::Goto, "", false),
            Act::Next => {
                let from = self.d().text.selection();
                self.seek(true, if self.d().text.picked() { from.1 } else { from.0 });
            }
            Act::Previous => self.seek(false, self.d().text.selection().0),
            Act::ReplaceOne => {
                self.search();
                let Some(with) = self.bar.as_ref().and_then(|b| b.with.as_ref()).map(Field::text) else { return };
                let here = self.d().text.selection();
                if self.found.contains(&here) {
                    self.dm().text.replace(here.0, here.1, &with);
                }
                let from = self.d().text.cursor;
                self.seek(true, from);
            }
            Act::ReplaceAll => {
                self.search();
                let Some(with) = self.bar.as_ref().and_then(|b| b.with.as_ref()).map(Field::text) else { return };
                let found = std::mem::take(&mut self.found);
                let cursor = self.d().text.cursor;
                let text = &mut self.dm().text;
                // From the end, so that the places still to come do not move.
                text.together(|t| found.iter().rev().for_each(|f| t.replace(f.0, f.1, &with)));
                if !found.is_empty() {
                    text.settle(cursor, cursor);
                }
                self.say(format!("Replaced {}", found.len()), false);
            }
            Act::Exact => self.exact = !self.exact,
            Act::Wrap => {
                let d = self.dm();
                d.wrap = !d.wrap;
                self.follow();
            }
            Act::Comment => {
                let mark = self.d().language.comment;
                if !mark.is_empty() {
                    self.dm().text.comment(mark);
                }
            }
            Act::Menu => self.open_menu(self.window.0, BAR),
            Act::Bigger => self.zoom(self.px + 1.0),
            Act::Smaller => self.zoom(self.px - 1.0),
            Act::Reload => {
                if let Err(err) = self.dm().reload() {
                    self.say(err, true);
                }
                self.follow();
            }
            Act::CloseWindow => self.closed = true,
            Act::CloseBar => self.bar = None,
            Act::Suggest(i) => {
                if let Some(bar) = &mut self.bar {
                    bar.at = Some(i);
                }
                self.submit(false);
            }
        }
    }

    fn open_menu(&mut self, x: f32, y: f32) {
        let d = self.d();
        let picked = d.text.picked();
        let items = vec![
            Item::new(Act::Cut, "cut", "Cut", "Ctrl+X").when(picked),
            Item::new(Act::Copy, "copy", "Copy", "Ctrl+C").when(picked),
            Item::new(Act::Paste, "paste", "Paste", "Ctrl+V"),
            Item::new(Act::SelectAll, "expand", "Select all", "Ctrl+A"),
            Item::line(),
            Item::new(Act::Find, "search", "Find", "Ctrl+F"),
            Item::new(Act::Replace, "replace", "Replace", "Ctrl+H"),
            Item::new(Act::Goto, "right", "Go to line", "Ctrl+G"),
            Item::new(Act::Comment, "code", "Comment out", "Ctrl+/").when(!d.language.comment.is_empty()),
            Item::line(),
            Item::new(Act::Wrap, if d.wrap { "check" } else { "sort" }, "Wrap long lines", "Alt+Z"),
            Item::new(Act::Bigger, "zoom-in", "Larger text", "Ctrl++"),
            Item::new(Act::Smaller, "zoom-out", "Smaller text", "Ctrl+-"),
            Item::line(),
            Item::new(Act::New, "file-plus", "New file", "Ctrl+N"),
            Item::new(Act::Open, "folder", "Open…", "Ctrl+O"),
            Item::new(Act::SaveAs, "save", "Save as…", "Ctrl+Shift+S"),
        ];
        self.menu = Some(Menu::new(&self.text, items, x, y, self.window));
    }

    // ---- drawing ----

    fn paint_text(&mut self, p: &mut Sheet) {
        let c = theme();
        let (view, (cw, ch), columns) = (self.view(), self.cell, self.columns());
        self.search();
        let focused = self.focused && self.bar.is_none();
        let Editor { docs, doc, mono, found, px, .. } = self;
        let d = &mut docs[*doc];
        d.lay(columns);
        d.scroll.fit(view, d.rows() as f32 * ch + view.h * 0.4);
        let offset = d.scroll.offset.round();
        let first = d.line_at((offset / ch) as usize);
        let (from, to) = d.text.selection();
        let cursor = d.text.cursor;
        let partner = if focused { d.text.partner() } else { None };
        let side = d.side;
        let mut row = d.first_row(first);
        let mut line = first;
        let mut glyph = [0u8; 4];
        let mut hits = found.partition_point(|f| f.0 .0 < first);
        while line < d.text.lines.len() {
            let top = view.y + 6.0 + row as f32 * ch - offset;
            if top > view.bottom() {
                break;
            }
            let starts = d.row_starts(line);
            let height = starts.len() as f32 * ch;
            if line == cursor.0 && from == to {
                round_rect(p, 0.0, top, view.right(), height, 0.0, mix(c.window, c.raised, 0.55));
            }
            // Line numbers, a little smaller than the text.
            let number = (line + 1).to_string();
            let small = *px * 0.86;
            mono.right(p, &number, view.x - 14.0, top + ch / 2.0, small, if line == cursor.0 { c.text } else { alpha(c.muted, 170) });

            let kinds = d.kinds(line);
            let text = &d.text.lines[line];
            let here: Vec<(usize, usize)> = {
                while found.get(hits).is_some_and(|f| f.0 .0 < line) {
                    hits += 1;
                }
                found[hits..].iter().take_while(|f| f.0 .0 == line).map(|f| (f.0 .1, f.1 .1)).collect()
            };
            let (mut cell, mut k) = (0, 0);
            let mut caret = None;
            let total = kinds.len();
            // One step past the end draws the cursor and the selected line break.
            for (i, letter) in text.chars().map(Some).chain([None]).enumerate() {
                if starts.get(k + 1).is_some_and(|s| s.0 <= i) {
                    k += 1;
                }
                let y = top + k as f32 * ch;
                let w = letter.map_or(1, |l| doc::width(l, cell));
                let place = cell - starts[k].1;
                let x = view.x + (place as f32 - side as f32) * cw;
                cell += w;
                if (line, i) == cursor {
                    caret = Some((x, y));
                }
                if place + w <= side && i < total {
                    continue;
                }
                if x > view.right() {
                    if i > cursor.1 || line != cursor.0 {
                        break;
                    }
                    continue;
                }
                if y > view.bottom() || y + ch < view.y {
                    continue;
                }
                let wide = w as f32 * cw;
                if (line, i) >= from && (line, i) < to {
                    let w = if letter.is_none() { cw * 0.5 } else { wide };
                    round_rect(p, x, y, w.round(), ch, 0.0, mix(c.window, c.accent, if c.light { 0.3 } else { 0.36 }));
                } else if here.iter().any(|h| (h.0..h.1).contains(&i)) {
                    round_rect(p, x, y, wide, ch, 0.0, mix(c.window, c.warning, 0.4));
                }
                if partner.is_some_and(|(a, b)| (line, i) == a || (line, i) == b) {
                    Rect::new(x, y + 1.0, wide, ch - 2.0).outline(p, 3.0, 1.0, c.accent);
                }
                match letter {
                    Some('\t' | ' ') | None => {}
                    Some(l) => mono.paint(p, l.encode_utf8(&mut glyph), x, y + ch / 2.0, *px, ink(kinds[i]), Weight::Regular, (view.x - 1.0, view.right())),
                }
            }
            if let Some((x, y)) = caret.filter(|(x, _)| *x >= view.x - 1.0) {
                round_rect(p, x - 1.0, y + 1.0, 2.0, ch - 2.0, 0.0, if focused { c.accent } else { c.muted });
            }
            row += starts.len();
            line += 1;
        }
        d.scroll.draw(p);
    }

    fn paint_bar(&mut self, p: &mut Sheet) {
        let c = theme();
        let w = self.window.0;
        round_rect(p, 0.0, 0.0, w, BAR, 0.0, c.sidebar);
        round_rect(p, 0.0, BAR - 1.0, w, 1.0, 0.0, c.border);
        let tools = [
            ("folder", Act::Open, true),
            ("save", Act::Save, self.d().text.changed() || self.d().path.is_none()),
            ("undo", Act::Undo, true),
            ("redo", Act::Redo, true),
            ("search", Act::Find, true),
            ("menu", Act::Menu, true),
        ];
        let left = w - 8.0 - tools.len() as f32 * 34.0;
        for (i, (name, act, enabled)) in tools.into_iter().enumerate() {
            let r = Rect::new(left + i as f32 * 34.0, 5.0, 32.0, 32.0);
            icon_button(p, r, name, enabled, false, self.hover.as_ref() == Some(&act));
            self.hot.push((r, act));
        }
        let each = ((left - 52.0) / self.docs.len() as f32).clamp(30.0, 190.0);
        for (i, d) in self.docs.iter().enumerate() {
            let r = Rect::new((8.0 + i as f32 * each).round(), 6.0, (each - 4.0).round(), BAR - 12.0);
            if r.right() > left {
                break;
            }
            let (show, close) = (Act::Show(i), Act::Close(i));
            let hover = self.hover.as_ref() == Some(&show) || self.hover.as_ref() == Some(&close);
            let on = i == self.doc;
            if on || hover {
                r.fill(p, 8.0, if on { c.raised } else { mix(c.sidebar, c.raised, 0.6) });
            }
            let label = self.text.fit(&d.name(), 12.5, r.w - 40.0);
            self.text.draw(p, &label, r.x + 11.0, r.mid().1, 12.5, if on { c.text } else { c.muted });
            self.hot.push((r, show));
            let x = Rect::new(r.right() - 25.0, r.y + 5.0, 20.0, 20.0);
            if hover {
                if self.hover.as_ref() == Some(&close) {
                    x.fill(p, 6.0, c.hover);
                }
                icon(p, "close", x.mid().0, x.mid().1, 13.0, c.muted);
            } else if d.text.changed() {
                circle(p, x.mid().0, x.mid().1, 4.0, c.accent);
            } else if on {
                icon(p, "close", x.mid().0, x.mid().1, 13.0, alpha(c.muted, 140));
            }
            self.hot.push((x, close));
        }
        let plus = Rect::new(10.0 + each * self.docs.len() as f32, 6.0, 30.0, 30.0);
        if plus.right() < left {
            icon_button(p, plus, "plus", true, false, self.hover == Some(Act::New));
            self.hot.push((plus, Act::New));
        }
    }

    fn paint_ask(&mut self, p: &mut Sheet) {
        let height = self.bar_height();
        let c = theme();
        let w = self.window.0;
        let hover = self.hover.clone();
        let count = (self.found.len(), self.found.iter().position(|f| *f == self.d().text.selection()));
        let exact = self.exact;
        let Editor { bar, text, hot, fields, .. } = self;
        let Some(bar) = bar else { return };
        round_rect(p, 0.0, BAR, w, height, 0.0, c.sidebar);
        round_rect(p, 0.0, BAR + height - 1.0, w, 1.0, 0.0, c.border);
        let finding = bar.mode == Mode::Find;
        let mut x = w - 10.0;
        let mut tool = |p: &mut Sheet, name: &str, act: Act, active: bool, y: f32| {
            x -= 34.0;
            let r = Rect::new(x, y, 32.0, 32.0);
            icon_button(p, r, name, true, active, hover.as_ref() == Some(&act));
            hot.push((r, act));
            x
        };
        let mut end = tool(p, "close", Act::CloseBar, false, BAR + 6.0);
        if finding {
            tool(p, "down", Act::Next, false, BAR + 6.0);
            tool(p, "up", Act::Previous, false, BAR + 6.0);
            end = tool(p, "", Act::Exact, exact, BAR + 6.0);
            text.centre(p, "Aa", end + 16.0, BAR + 22.0, 13.0, if exact { c.text } else { c.muted }, Weight::Bold);
            let label = if bar.field.is_empty() { String::new() } else { count.1.map_or(format!("{} found", count.0), |i| format!("{} of {}", i + 1, count.0)) };
            text.right(p, &label, end - 10.0, BAR + 22.0, 12.0, if count.0 == 0 { c.danger } else { c.muted });
            end -= 86.0;
        }
        fields.0 = Rect::new(12.0, BAR + 6.0, (end - 20.0).min(560.0), 32.0);
        let hint = match bar.mode {
            Mode::Find => "Find",
            Mode::Goto => "Line number, or line:column",
            Mode::Open => "Name of the file to open",
            Mode::SaveAs => "Save as",
        };
        bar.field.draw_boxed(p, text, fields.0, 13.5, hint, !bar.second);
        if let Some(with) = &mut bar.with {
            fields.1 = Rect::new(12.0, BAR + 42.0, fields.0.w, 32.0);
            with.draw_boxed(p, text, fields.1, 13.5, "Replace with", bar.second);
            for (i, (label, act)) in [("Replace", Act::ReplaceOne), ("All", Act::ReplaceAll)].into_iter().enumerate() {
                let r = Rect::new(fields.1.right() + 8.0 + i as f32 * 88.0, BAR + 43.0, if i == 0 { 82.0 } else { 52.0 }, 30.0);
                button(p, text, r, label, Style::Normal, hover.as_ref() == Some(&act));
                hot.push((r, act));
            }
        }
        if !bar.names.is_empty() {
            let r = Rect::new(fields.0.x, fields.0.bottom() + 4.0, fields.0.w, bar.names.len() as f32 * 28.0 + 10.0);
            shadow(p, r.x, r.y, r.w, r.h, 10.0, 16.0);
            r.fill(p, 10.0, alpha(c.solid, 255));
            r.outline(p, 10.0, 1.0, c.border);
            for (i, name) in bar.names.iter().enumerate() {
                let row = Rect::new(r.x + 5.0, r.y + 5.0 + i as f32 * 28.0, r.w - 10.0, 28.0);
                let act = Act::Suggest(i);
                if bar.at == Some(i) || hover.as_ref() == Some(&act) {
                    row.fill(p, 7.0, if bar.at == Some(i) { c.selected() } else { c.raised });
                }
                icon(p, if name.ends_with('/') { "folder" } else { "document" }, row.x + 15.0, row.mid().1, 15.0, c.muted);
                text.draw(p, &text.fit(name, 13.0, row.w - 44.0), row.x + 32.0, row.mid().1, 13.0, c.text);
                hot.push((row, act));
            }
        }
    }

    fn paint_status(&mut self, p: &mut Sheet) {
        let c = theme();
        let (w, y) = (self.window.0, self.window.1 - STATUS);
        round_rect(p, 0.0, y, w, STATUS, 0.0, c.sidebar);
        round_rect(p, 0.0, y, w, 1.0, 0.0, c.border);
        let d = self.d();
        let mid = y + STATUS / 2.0;
        let mut left = format!("Line {}, column {}", d.text.cursor.0 + 1, d.text.cursor.1 + 1);
        if d.text.picked() {
            let picked = d.text.selected();
            let (letters, words) = (picked.chars().count(), picked.split_whitespace().count());
            let plural = |n: usize| if n == 1 { "" } else { "s" };
            left += &format!("   {letters} character{}, {words} word{} selected", plural(letters), plural(words));
        }
        let left = self.text.fit(&left, 12.0, w - 24.0);
        self.text.draw(p, &left, 14.0, mid, 12.0, c.muted);
        let unit = if d.unit == "\t" { "Tabs".into() } else { format!("{} spaces", d.unit.len()) };
        let mut right = format!("{unit}   {}{}", if d.crlf { "Windows line ends   " } else { "" }, d.language.name);
        if d.wrap {
            right.insert_str(0, "Wrapped   ");
        }
        if self.text.width(&left, 12.0) + self.text.width(&right, 12.0) + 60.0 < w {
            self.text.right(p, &right, w - 14.0, mid, 12.0, c.muted);
        }
    }

    /// A key meant for the text itself.
    fn edit(&mut self, key: &KeyEvent, mods: Modifiers) {
        let page = ((self.view().h / self.cell.1) as isize - 1).max(1);
        let columns = self.columns();
        let d = self.dm();
        d.lay(columns);
        let (extend, word) = (mods.shift, mods.ctrl);
        let (l, col) = d.text.cursor;
        let vertical = matches!(key.keysym, Keysym::Up | Keysym::Down | Keysym::Page_Up | Keysym::Page_Down);
        if !vertical {
            d.goal = None;
        }
        match key.keysym {
            Keysym::Left | Keysym::Right => {
                let forward = key.keysym == Keysym::Right;
                let (from, to) = d.text.selection();
                let at = if d.text.picked() && !extend && !word { if forward { to } else { from } } else { d.text.moved(d.text.cursor, forward, word) };
                d.text.go(at, extend);
            }
            Keysym::Up if mods.alt => d.text.move_lines(false),
            Keysym::Down if mods.alt => d.text.move_lines(true),
            Keysym::Up if word => {
                d.scroll.by(-20.0);
                return;
            }
            Keysym::Down if word => {
                d.scroll.by(20.0);
                return;
            }
            Keysym::Up => d.step(-1, extend),
            Keysym::Down => d.step(1, extend),
            Keysym::Page_Up => d.step(-page, extend),
            Keysym::Page_Down => d.step(page, extend),
            Keysym::Home if word => d.text.go((0, 0), extend),
            Keysym::End if word => d.text.go(d.text.end(), extend),
            Keysym::Home => {
                // First to where the text starts, then to the edge.
                let indent = d.text.lines[l].chars().take_while(|c| c.is_whitespace()).count();
                d.text.go((l, if col == indent { 0 } else { indent }), extend);
            }
            Keysym::End => d.text.go((l, usize::MAX), extend),
            Keysym::BackSpace => {
                // Inside the indentation, take away a whole step of it.
                let before: String = d.text.lines[l].chars().take(col).collect();
                let step = d.unit.len();
                if !d.text.picked() && !word && step > 1 && col > 0 && col % step == 0 && before.chars().all(|c| c == ' ') {
                    d.text.replace((l, col - step), (l, col), "");
                } else {
                    d.text.delete(false, word);
                }
            }
            Keysym::Delete => d.text.delete(true, word),
            Keysym::Return | Keysym::KP_Enter => {
                let unit = d.unit.clone();
                d.text.newline(&unit);
            }
            Keysym::ISO_Left_Tab => {
                let width = d.unit.len().max(if d.unit == "\t" { 4 } else { 1 });
                d.text.unindent(width);
            }
            Keysym::Tab if !mods.ctrl && !mods.alt => {
                let unit = d.unit.clone();
                if d.text.cursor.0 != d.text.anchor.0 {
                    d.text.indent(&unit);
                } else if unit == "\t" {
                    d.text.insert("\t");
                } else {
                    // Up to the next stop.
                    let at = d.text.selection().0 .1;
                    d.text.insert(&" ".repeat(unit.len() - at % unit.len()));
                }
            }
            _ => {
                let text = liten_win::typed(key, mods);
                if text.is_empty() {
                    return;
                }
                d.text.insert(&text);
            }
        }
        self.follow();
    }

    fn bar_key(&mut self, key: &KeyEvent, mods: Modifiers) -> bool {
        let Some(bar) = &mut self.bar else { return false };
        let n = bar.names.len();
        match key.keysym {
            Keysym::Tab | Keysym::ISO_Left_Tab if bar.with.is_some() => bar.second = !bar.second,
            Keysym::Tab if n > 0 => {
                let i = bar.at.unwrap_or(0);
                self.complete(i);
            }
            Keysym::Tab | Keysym::ISO_Left_Tab => {}
            Keysym::Down if n > 0 => bar.at = Some(bar.at.map_or(0, |i| (i + 1) % n)),
            Keysym::Up if n > 0 => bar.at = Some(bar.at.map_or(n - 1, |i| (i + n - 1) % n)),
            Keysym::Down if bar.mode == Mode::Find => self.act(Act::Next),
            Keysym::Up if bar.mode == Mode::Find => self.act(Act::Previous),
            _ => {
                let field = match &mut bar.with {
                    Some(with) if bar.second => with,
                    _ => &mut bar.field,
                };
                match field.key(key, mods) {
                    Edit::Changed => {
                        if bar.mode == Mode::Find && !bar.second {
                            let from = self.d().text.selection().0;
                            self.seek(true, from);
                        }
                        self.suggest();
                    }
                    Edit::Submit => self.submit(mods.shift),
                    Edit::Cancel => self.bar = None,
                    Edit::Ignored => return false,
                    Edit::Moved => {}
                }
            }
        }
        true
    }

    /// The answer to a question that was asked before doing something.
    fn confirmed(&mut self, act: Act) {
        match act {
            Act::Close(i) if i < self.docs.len() => self.close(i),
            Act::SaveAs => {
                let folder = self.folder();
                if let Some(bar) = &self.bar {
                    self.save_as(full(&bar.field.text(), &folder));
                }
            }
            act => self.act(act),
        }
    }

    fn refused(&mut self, act: Option<Act>) {
        if act == Some(Act::Reload) {
            self.dm().ignore();
        }
    }
}

impl liten_win::App for Editor {
    type Message = ();

    fn draw(&mut self, p: &mut Sheet) {
        self.window = (p.width(), p.height());
        self.hot.clear();
        liten_draw::clear(p, theme().window);
        self.paint_text(p);
        self.paint_bar(p);
        self.paint_status(p);
        self.paint_ask(p);
        if let Some(menu) = &self.menu {
            menu.draw(p, &self.text);
        }
        if let Some(dialog) = &mut self.dialog {
            dialog.draw(p, &self.text);
        }
        if let Some(toast) = &self.toast {
            toast.draw(p, &self.text, self.window.0 / 2.0, self.window.1 - STATUS - 12.0);
        }
    }

    fn key(&mut self, key: &KeyEvent, mods: Modifiers) {
        if let Some(mut dialog) = self.dialog.take() {
            let act = dialog.buttons.last().and_then(|b| b.2.clone());
            match dialog.key(key, mods) {
                Answer::Open(_) => self.dialog = Some(dialog),
                Answer::Cancelled => self.refused(act),
                Answer::Given(act, _) => self.confirmed(act),
            }
            return;
        }
        if let Some(menu) = &mut self.menu {
            match menu.key(key) {
                Picked::Open(_) => {}
                Picked::Closed => self.menu = None,
                Picked::Action(act) => {
                    self.menu = None;
                    self.act(act);
                }
            }
            return;
        }
        let n = self.docs.len();
        let act = match key.keysym {
            Keysym::S if mods.ctrl => Some(Act::SaveAs),
            Keysym::s if mods.ctrl => Some(if mods.shift { Act::SaveAs } else { Act::Save }),
            Keysym::o if mods.ctrl => Some(Act::Open),
            Keysym::n | Keysym::t if mods.ctrl => Some(Act::New),
            Keysym::w if mods.ctrl => Some(Act::Close(self.doc)),
            Keysym::f if mods.ctrl => Some(Act::Find),
            Keysym::h | Keysym::r if mods.ctrl => Some(Act::Replace),
            Keysym::g | Keysym::l if mods.ctrl => Some(Act::Goto),
            Keysym::F3 => Some(if mods.shift { Act::Previous } else { Act::Next }),
            Keysym::plus | Keysym::equal | Keysym::KP_Add if mods.ctrl => Some(Act::Bigger),
            Keysym::minus | Keysym::KP_Subtract if mods.ctrl => Some(Act::Smaller),
            Keysym::_0 | Keysym::KP_0 if mods.ctrl => return self.zoom(self.usual),
            Keysym::z if mods.alt => Some(Act::Wrap),
            Keysym::Tab | Keysym::Page_Down if mods.ctrl => Some(Act::Show((self.doc + 1) % n)),
            Keysym::ISO_Left_Tab | Keysym::Page_Up if mods.ctrl => Some(Act::Show((self.doc + n - 1) % n)),
            _ => None,
        };
        if let Some(act) = act {
            return self.act(act);
        }
        if self.bar.is_some() {
            self.bar_key(key, mods);
            return;
        }
        let act = match key.keysym {
            Keysym::Z if mods.ctrl => Some(Act::Redo),
            Keysym::z if mods.ctrl => Some(if mods.shift { Act::Redo } else { Act::Undo }),
            Keysym::y if mods.ctrl => Some(Act::Redo),
            Keysym::x if mods.ctrl => Some(Act::Cut),
            Keysym::c if mods.ctrl => Some(Act::Copy),
            Keysym::v if mods.ctrl => Some(Act::Paste),
            Keysym::a if mods.ctrl => Some(Act::SelectAll),
            Keysym::slash if mods.ctrl => Some(Act::Comment),
            Keysym::Menu => return self.open_menu(self.view().x + 40.0, self.view().y + 40.0),
            _ => None,
        };
        if let Some(act) = act {
            return self.act(act);
        }
        match key.keysym {
            Keysym::d if mods.ctrl => {
                self.dm().text.duplicate();
                self.follow();
            }
            Keysym::K | Keysym::k if mods.ctrl && mods.shift => {
                self.dm().text.delete_lines();
                self.follow();
            }
            _ => self.edit(key, mods),
        }
    }

    fn pointer(&mut self, event: Pointer, mods: Modifiers) -> bool {
        if let Some(mut dialog) = self.dialog.take() {
            let act = dialog.buttons.last().and_then(|b| b.2.clone());
            let answer = match event {
                Pointer::Move { x, y, held } => Answer::Open(dialog.moved(&self.text, x, y, held)),
                Pointer::Press { x, y, clicks, .. } => dialog.press(&self.text, x, y, clicks),
                _ => Answer::Open(false),
            };
            match answer {
                Answer::Open(dirty) => {
                    self.dialog = Some(dialog);
                    return dirty;
                }
                Answer::Cancelled => self.refused(act),
                Answer::Given(act, _) => self.confirmed(act),
            }
            return true;
        }
        if let Some(menu) = &mut self.menu {
            match event {
                Pointer::Move { x, y, .. } => return menu.moved(x, y),
                Pointer::Press { x, y, .. } => match menu.press(x, y) {
                    Picked::Open(dirty) => return dirty,
                    Picked::Closed => self.menu = None,
                    Picked::Action(act) => {
                        self.menu = None;
                        self.act(act);
                    }
                },
                _ => return false,
            }
            return true;
        }
        match event {
            Pointer::Scroll { dx, dy, .. } => {
                if mods.ctrl {
                    self.zoom(self.px - dy.signum());
                    return true;
                }
                let step = dx / self.cell.0;
                let d = self.dm();
                if !d.wrap && step != 0.0 {
                    let longest = d.text.lines.iter().map(String::len).max().unwrap_or(0);
                    d.side = d.side.saturating_add_signed(step as isize + step.signum() as isize).min(longest);
                    return true;
                }
                d.scroll.by(dy)
            }
            Pointer::Press { x, y, button, clicks } => {
                if let Some((_, act)) = self.hot.iter().rev().find(|(r, _)| r.has(x, y)).cloned() {
                    match (act, button) {
                        (Act::Show(i) | Act::Close(i), Button::Middle) => self.act(Act::Close(i)),
                        (act, Button::Left) => self.act(act),
                        _ => {}
                    }
                    return true;
                }
                let (view, fields) = (self.view(), self.fields);
                if let Some(bar) = self.bar.as_mut().filter(|_| y >= BAR && y < view.y) {
                    let second = bar.with.is_some() && fields.1.has(x, y);
                    if second || fields.0.has(x, y) {
                        bar.second = second;
                        let (field, r) = match &mut bar.with {
                            Some(with) if second => (with, fields.1),
                            _ => (&mut bar.field, fields.0),
                        };
                        field.press(&self.text, r, 13.5, x, clicks, mods.shift);
                        self.drag = Drag::Field(second);
                    }
                    return true;
                }
                if y < view.y || y > view.bottom() {
                    return false;
                }
                // Clicking in the text ends asking for a name, but searching goes on.
                if self.bar.as_ref().is_some_and(|b| b.mode != Mode::Find) {
                    self.bar = None;
                }
                if button == Button::Left && self.dm().scroll.press(x, y) {
                    return true;
                }
                let at = self.at(x, y);
                let d = self.dm();
                d.goal = None;
                match button {
                    Button::Left if x < view.x - 8.0 || clicks % 3 == 0 => {
                        d.text.go((at.0, 0), mods.shift);
                        let next = if at.0 + 1 < d.text.lines.len() { (at.0 + 1, 0) } else { d.text.end() };
                        d.text.go(next, true);
                        self.drag = Drag::Lines(at.0);
                    }
                    Button::Left if clicks % 3 == 2 => {
                        let (a, b) = d.text.word(at);
                        d.text.go(a, false);
                        d.text.go(b, true);
                        self.drag = Drag::Words(a, b);
                    }
                    Button::Left => {
                        d.text.go(at, mods.shift);
                        self.drag = Drag::Text;
                    }
                    Button::Middle => {
                        d.text.go(at, false);
                        if let Some(text) = liten_win::paste_primary() {
                            self.dm().text.insert(&text.replace("\r\n", "\n"));
                        }
                    }
                    Button::Right => {
                        let (from, to) = d.text.selection();
                        if !(from..to).contains(&at) {
                            d.text.go(at, false);
                        }
                        self.open_menu(x, y);
                    }
                    _ => return false,
                }
                true
            }
            Pointer::Move { x, y, held } => {
                self.pointer = (x, y);
                if held && self.dm().scroll.drag(y) {
                    return true;
                }
                if held && self.drag != Drag::None {
                    if let Drag::Field(second) = self.drag {
                        let fields = self.fields;
                        if let Some(bar) = &mut self.bar {
                            match &mut bar.with {
                                Some(with) if second => with.drag(&self.text, fields.1, 13.5, x),
                                _ => bar.field.drag(&self.text, fields.0, 13.5, x),
                            }
                        }
                        return true;
                    }
                    let view = self.view();
                    if y < view.y || y > view.bottom() {
                        let step = if y < view.y { -self.cell.1 } else { self.cell.1 };
                        self.dm().scroll.by(step);
                    }
                    let at = self.at(x, y.clamp(view.y, view.bottom() - 1.0));
                    let (from, to) = match self.drag {
                        Drag::Words(a, b) => {
                            let (c, d) = self.d().text.word(at);
                            if at < a { (b, c) } else { (a, d.max(b)) }
                        }
                        Drag::Lines(l) if at.0 < l => ((l + 1, 0), (at.0, 0)),
                        Drag::Lines(l) => ((l, 0), (at.0 + 1, 0)),
                        _ => (self.d().text.anchor, at),
                    };
                    let text = &mut self.dm().text;
                    text.go(from, false);
                    text.go(to, true);
                    return true;
                }
                let hover = self.hot.iter().rev().find(|(r, _)| r.has(x, y)).map(|(_, a)| a.clone());
                let changed = hover != self.hover;
                self.hover = hover;
                changed
            }
            Pointer::Release { button: Button::Left, .. } => {
                let scrolled = self.dm().scroll.release();
                if !matches!(std::mem::replace(&mut self.drag, Drag::None), Drag::None | Drag::Field(_)) && self.d().text.picked() {
                    liten_win::select(&self.d().text.selected());
                }
                scrolled
            }
            Pointer::Release { .. } => false,
            Pointer::Leave => {
                self.pointer = (-1.0, -1.0);
                self.hover.take().is_some()
            }
        }
    }

    fn tick(&mut self) -> bool {
        let mut dirty = false;
        if self.toast.as_ref().is_some_and(Toast::over) {
            self.toast = None;
            dirty = true;
        }
        if self.d().stale() && self.dialog.is_none() {
            dirty = true;
            if self.d().text.changed() {
                self.ask_reload();
            } else if self.dm().reload().is_ok() {
                self.say("Another program changed the file, so it was loaded again", false);
            } else {
                self.dm().ignore();
            }
        }
        dirty
    }

    fn title(&self) -> String {
        format!("{}{}", if self.d().text.changed() { "• " } else { "" }, self.d().name())
    }

    fn cursor(&self) -> CursorIcon {
        let (view, (x, y)) = (self.view(), self.pointer);
        let field = self.bar.is_some() && (self.fields.0.has(x, y) || self.fields.1.has(x, y));
        let text = x >= view.x - 8.0 && y >= view.y && y < view.bottom() && x < view.right() - 12.0;
        if self.menu.is_none() && self.dialog.is_none() && self.hover.is_none() && (field || text) { CursorIcon::Text } else { CursorIcon::Default }
    }

    fn focus(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn settings(&mut self, config: &liten_draw::config::Config) {
        let px = config.number("edit_size");
        if px != self.usual {
            self.usual = px;
            self.zoom(px);
        }
    }

    fn finished(&self) -> bool {
        self.closed
    }

    fn can_close(&mut self) -> bool {
        let unsaved: Vec<usize> = (0..self.docs.len()).filter(|&i| self.docs[i].text.changed()).collect();
        let body = match &unsaved[..] {
            [] => return true,
            [one] => {
                self.show(*one);
                format!("“{}” has changes that were not saved.", self.docs[*one].name())
            }
            many => format!("{} files have changes that were not saved.", many.len()),
        };
        self.dialog = Some(Dialog::new("Close without saving?", body, Act::CloseWindow, "Discard", Style::Danger));
        false
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = liten_win::settings();
    let px = config.number("edit_size");
    let mut app = Editor {
        docs: vec![Doc::new()],
        doc: 0,
        mono: Text::mono()?,
        text: Text::load()?,
        px,
        usual: px,
        cell: (8.0, 20.0),
        window: (900.0, 620.0),
        focused: true,
        bar: None,
        exact: false,
        found: Vec::new(),
        searched: (0, u64::MAX, String::new(), false),
        menu: None,
        dialog: None,
        toast: None,
        drag: Drag::None,
        pointer: (-1.0, -1.0),
        hot: Vec::new(),
        hover: None,
        fields: Default::default(),
        closed: false,
    };
    app.zoom(px);
    // file, or file:line as compilers and grep print it.
    for arg in std::env::args().skip(1) {
        let path = Path::new(&arg);
        match arg.rsplit_once(':').and_then(|(file, line)| Some((file, line.parse::<usize>().ok()?))) {
            Some((file, line)) if !path.exists() && Path::new(file).exists() => {
                app.open(Path::new(file));
                app.dm().text.go((line.max(1) - 1, 0), false);
                app.follow();
            }
            _ => app.open(path),
        }
    }
    app.doc = 0;
    let (_sender, messages) = channel();
    liten_win::run("liten-edit", (900, 620), app, messages)
}
