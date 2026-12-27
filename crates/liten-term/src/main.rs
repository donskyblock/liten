//! Liten Terminal: alacritty_terminal does the emulation, we do the window and drawing.

mod boxes;
mod keys;

use std::{
    path::PathBuf,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::{Event, EventListener, Notify, OnResize, WindowSize},
    event_loop::{EventLoop, Msg, Notifier},
    grid::{Dimensions, Scroll as Move},
    index::{Column, Direction, Line, Point, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{
        cell::Flags,
        color::Colors,
        search::{RegexIter, RegexSearch},
        ClipboardType, Config, TermMode,
    },
    tty::{self, Shell},
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
    Term,
};
use keys::Mouse;
use liten_draw::{icon, mix, round_rect, theme, Rgba, Text, Weight};
use liten_win::{
    channel,
    widgets::{Dialog, Answer, Edit, Field, Item, Menu, Picked, Scroll, Style},
    Button, CursorIcon, KeyEvent, Keysym, Modifiers, Sheet, Pointer, Rect, Sender,
};

const PAD: f32 = 8.0;
const STRIP: f32 = 36.0;
const DARK: [[u8; 3]; 16] = [
    [69, 71, 90], [243, 139, 168], [166, 227, 161], [249, 226, 175], [137, 180, 250], [203, 166, 247], [148, 226, 213], [186, 194, 222],
    [98, 101, 124], [255, 160, 186], [186, 242, 181], [255, 238, 196], [165, 200, 255], [221, 190, 255], [174, 240, 229], [235, 238, 250],
];
const LIGHT: [[u8; 3]; 16] = [
    [76, 79, 105], [200, 20, 56], [46, 134, 36], [170, 106, 10], [30, 102, 245], [136, 57, 239], [16, 124, 130], [140, 143, 161],
    [108, 111, 133], [222, 40, 78], [58, 152, 46], [190, 124, 20], [66, 126, 250], [156, 84, 245], [24, 142, 148], [60, 62, 84],
];

/// Passes a tab's events on along with which tab they are for.
#[derive(Clone)]
struct Proxy(Sender<(usize, Event)>, usize);

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.send((self.1, event));
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

fn window_size(size: Size, cell: (f32, f32)) -> WindowSize {
    WindowSize { num_lines: size.rows as u16, num_cols: size.cols as u16, cell_width: cell.0 as u16, cell_height: cell.1 as u16 }
}

fn palette() -> &'static [[u8; 3]; 16] {
    if theme().light { &LIGHT } else { &DARK }
}

/// xterm's 256 colour table beyond the first 16.
fn indexed(i: u8) -> [u8; 3] {
    match i {
        0..=15 => palette()[i as usize],
        16..=231 => {
            let n = i - 16;
            [n / 36, n / 6 % 6, n % 6].map(|v| if v == 0 { 0 } else { 55 + v * 40 })
        }
        _ => [8 + (i - 232) * 10; 3],
    }
}

/// The colour with this number in the terminal's table, which programs may have changed.
fn numbered(i: usize, changed: &Colors) -> Rgba {
    let c = theme();
    if let Some(Rgb { r, g, b }) = changed[i] {
        return [r, g, b, 255];
    }
    let rgb = |[r, g, b]: [u8; 3]| [r, g, b, 255];
    match i {
        0..=255 => rgb(indexed(i as u8)),
        257 => c.window,
        259..=266 => mix(rgb(palette()[i - 259]), c.window, 0.35),
        268 => mix(c.text, c.window, 0.35),
        _ => c.text,
    }
}

fn rgba(color: Color, changed: &Colors) -> Rgba {
    match color {
        Color::Spec(Rgb { r, g, b }) => [r, g, b, 255],
        Color::Indexed(i) => numbered(i as usize, changed),
        Color::Named(n) => numbered(n as usize, changed),
    }
}

/// Finds a web address in a line of text around `at`, as character positions.
fn url_at(line: &[char], at: usize) -> Option<(usize, usize)> {
    let word = |c: &char| !c.is_whitespace() && !"\"'<>|`{}│".contains(*c) && !c.is_control();
    if !line.get(at).is_some_and(word) {
        return None;
    }
    let start = line[..at].iter().rposition(|c| !word(c)).map_or(0, |i| i + 1);
    let mut end = line[at..].iter().position(|c| !word(c)).map_or(line.len(), |i| at + i);
    // Something may be stuck to the front, as in (https://…).
    let start = (start..=at).rev().chain(at + 1..end).find(|&i| {
        let rest: String = line[i..end].iter().take(8).collect();
        ["https://", "http://", "file://", "ftp://", "mailto:"].iter().any(|s| rest.starts_with(s))
    })?;
    // Nor is the end of a sentence part of an address.
    while let Some(&c) = line[start..end].last() {
        let text = &line[start..end];
        let open = |o: char| text.iter().filter(|&&x| x == o).count();
        let unmatched = (c == ')' && open(')') > open('(')) || (c == ']' && open(']') > open('['));
        if !(".,;:!?".contains(c) || unmatched) {
            break;
        }
        end -= 1;
    }
    (start <= at && at < end && end - start > 8).then_some((start, end))
}

/// The address of a link and where it is: line, first column and the one past the last.
type Link = (String, i32, usize, usize);

struct Tab {
    id: usize,
    term: Arc<FairMutex<Term<Proxy>>>,
    pty: Notifier,
    pid: u32,
    title: String,
    /// The bell rang while another tab was showing.
    bell: bool,
    /// The program is over and its output is left to read.
    over: bool,
}

impl Tab {
    fn open(id: usize, size: Size, cell: (f32, f32), sender: &Sender<(usize, Event)>, dir: Option<PathBuf>, command: Option<Vec<String>>) -> std::io::Result<Self> {
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "liten-term")];
        let options = tty::Options {
            shell: command.map(|mut c| {
                let program = c.remove(0);
                Shell::new(program, c)
            }),
            working_directory: dir.or_else(|| std::env::current_dir().ok()),
            drain_on_exit: true,
            env: env.map(|(k, v)| (k.to_string(), v.to_string())).into(),
        };
        let pty = tty::new(&options, window_size(size, cell), id as u64)?;
        let pid = pty.child().id();
        let proxy = Proxy(sender.clone(), id);
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &size, proxy.clone())));
        let io = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let notifier = Notifier(io.channel());
        io.spawn();
        Ok(Self { id, term, pty: notifier, pid, title: "Terminal".into(), bell: false, over: false })
    }

    fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    fn dir(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.pid)).ok().filter(|d| d.is_dir())
    }

    /// The name of a program running in the shell, if there is one.
    fn busy(&self) -> Option<String> {
        if self.over {
            return None;
        }
        let children = std::fs::read_to_string(format!("/proc/{0}/task/{0}/children", self.pid)).ok()?;
        let child = children.split_whitespace().next()?;
        std::fs::read_to_string(format!("/proc/{child}/comm")).ok().map(|n| n.trim().to_string())
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = self.pty.0.send(Msg::Shutdown);
    }
}

#[derive(Clone, PartialEq)]
enum Act {
    Copy,
    Paste,
    SelectAll,
    Clear,
    Find,
    NewTab,
    NewWindow,
    CloseTab(usize),
    CloseWindow,
    OpenLink(String),
    CopyLink(String),
}

#[derive(Clone, PartialEq)]
enum Hot {
    Tab(usize),
    Act(Act),
}

struct Terminal {
    tabs: Vec<Tab>,
    tab: usize,
    next: usize,
    sender: Sender<(usize, Event)>,
    mono: Text,
    text: Text,
    px: f32,
    /// The size from the settings, for Ctrl+0.
    usual: f32,
    cell: (f32, f32),
    size: Size,
    window: (f32, f32),
    opacity: f32,
    focused: bool,
    pointer: (f32, f32),
    mods: Modifiers,
    link: Option<Link>,
    selecting: bool,
    /// A button whose press the program was told about.
    reported: Option<(usize, usize)>,
    wheel: f32,
    scroll: Scroll,
    menu: Option<Menu<Act>>,
    dialog: Option<Dialog<Act>>,
    find: Option<Field>,
    search: Option<RegexSearch>,
    hot: Vec<(Rect, Hot)>,
    hover: Option<Hot>,
    started: Instant,
    /// Set when showing one command instead of a shell.
    single: bool,
    closed: bool,
}

impl Terminal {
    fn measure(&mut self) {
        self.cell = (self.mono.width("M", self.px).round().max(1.0), (self.px * 1.36).round());
    }

    fn top(&self) -> f32 {
        if self.tabs.len() > 1 { STRIP } else { 0.0 }
    }

    /// Fits the grid to the window and tells every program about it.
    fn fit(&mut self) {
        let size = Size {
            cols: ((self.window.0 - 2.0 * PAD) / self.cell.0).max(2.0) as usize,
            rows: ((self.window.1 - 2.0 * PAD - self.top()) / self.cell.1).max(1.0) as usize,
        };
        if size != self.size {
            self.size = size;
            for tab in &mut self.tabs {
                tab.term.lock().resize(size);
                tab.pty.on_resize(window_size(size, self.cell));
            }
        }
    }

    fn zoom(&mut self, px: f32) {
        self.px = px.clamp(6.0, 48.0);
        self.measure();
    }

    fn send(&self, bytes: Vec<u8>) {
        self.tabs[self.tab].pty.notify(bytes);
    }

    fn scroll_by(&self, movement: Move) {
        self.tabs[self.tab].term.lock().scroll_display(movement);
    }

    /// The grid cell under a pixel, and which half of it.
    fn point(&self, x: f32, y: f32) -> (Point, Side) {
        let column = ((x - PAD) / self.cell.0).max(0.0);
        let line = (((y - PAD - self.top()) / self.cell.1).max(0.0) as usize).min(self.size.rows - 1);
        let offset = self.tabs[self.tab].term.lock().grid().display_offset() as i32;
        let side = if column.fract() < 0.5 { Side::Left } else { Side::Right };
        (Point::new(Line(line as i32 - offset), Column((column as usize).min(self.size.cols - 1))), side)
    }

    fn seen_cell(&self, x: f32, y: f32) -> (usize, usize) {
        let at = |v: f32, size: f32, count: usize| ((v / size).max(0.0) as usize).min(count - 1);
        (at(x - PAD, self.cell.0, self.size.cols), at(y - PAD - self.top(), self.cell.1, self.size.rows))
    }

    fn link_at(&self, x: f32, y: f32) -> Option<Link> {
        if x < 0.0 || y < self.top() || self.tabs.is_empty() {
            return None;
        }
        let (point, _) = self.point(x, y);
        let term = self.tabs[self.tab].term.lock();
        let row = &term.grid()[point.line];
        if let Some(link) = row[point.column].hyperlink() {
            let same = |c: usize| row[Column(c)].hyperlink().as_ref() == Some(&link);
            let start = (0..=point.column.0).rev().take_while(|&c| same(c)).last()?;
            let end = (point.column.0..self.size.cols).take_while(|&c| same(c)).last()? + 1;
            return Some((link.uri().to_string(), point.line.0, start, end));
        }
        let mut chars: Vec<char> = (0..row.len()).map(|c| row[Column(c)].c).collect();
        // A long address goes on in the lines below.
        let mut line = point.line;
        while chars.len() < 4096 && line.0 + 1 < self.size.rows as i32 && term.grid()[line].last().is_some_and(|c| c.flags.contains(Flags::WRAPLINE)) {
            line += 1;
            let row = &term.grid()[line];
            chars.extend((0..row.len()).map(|c| row[Column(c)].c));
        }
        let (start, end) = url_at(&chars, point.column.0)?;
        Some((chars[start..end].iter().collect(), point.line.0, start, end.min(self.size.cols)))
    }

    fn paste(&self, text: Option<String>) {
        let Some(text) = text else { return };
        let bytes = if self.tabs[self.tab].mode().contains(TermMode::BRACKETED_PASTE) {
            // Strip escapes so pasted text cannot end the paste early and run commands.
            format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r")
        };
        self.scroll_by(Move::Bottom);
        self.send(bytes.into_bytes());
    }

    fn selected(&self) -> Option<String> {
        self.tabs[self.tab].term.lock().selection_to_string().filter(|s| !s.is_empty())
    }

    fn open_tab(&mut self) {
        let dir = self.tabs[self.tab].dir();
        if let Ok(tab) = Tab::open(self.next, self.size, self.cell, &self.sender, dir, None) {
            self.next += 1;
            self.tabs.insert(self.tab + 1, tab);
            self.show(self.tab + 1);
        }
    }

    fn show(&mut self, i: usize) {
        self.tab = i;
        self.tabs[i].bell = false;
        self.link = None;
        self.selecting = false;
    }

    fn close_tab(&mut self, i: usize) {
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.closed = true;
            return;
        }
        let next = if i < self.tab { self.tab - 1 } else { self.tab };
        self.show(next.min(self.tabs.len() - 1));
    }

    fn step(&mut self, by: isize) {
        self.show((self.tab as isize + by).rem_euclid(self.tabs.len() as isize) as usize);
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Copy => {
                if let Some(text) = self.selected() {
                    liten_win::copy(&text);
                }
            }
            Act::Paste => self.paste(liten_win::paste()),
            Act::SelectAll => {
                let mut term = self.tabs[self.tab].term.lock();
                let (top, bottom, last) = (term.topmost_line(), term.bottommost_line(), term.last_column());
                let mut all = Selection::new(SelectionType::Simple, Point::new(top, Column(0)), Side::Left);
                all.update(Point::new(bottom, last), Side::Right);
                term.selection = Some(all);
            }
            Act::Clear => {
                self.tabs[self.tab].term.lock().grid_mut().clear_history();
                // The shell redraws its prompt on Ctrl+L.
                self.send(vec![0x0c]);
            }
            Act::Find => {
                let text = self.selected().filter(|s| !s.contains('\n')).unwrap_or_default();
                self.find = Some(Field::new(&text));
                self.search = None;
                self.look();
            }
            Act::NewTab => self.open_tab(),
            Act::NewWindow => {
                let mut command = Command::new(std::env::current_exe().unwrap_or("liten-term".into()));
                command.args(self.tabs[self.tab].dir());
                let _ = liten_win::spawn(&mut command);
            }
            Act::CloseTab(id) => {
                let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
                match self.tabs[i].busy() {
                    Some(name) if self.dialog.is_none() => {
                        self.dialog = Some(Dialog::new("Close this tab?", format!("“{name}” is still running and will be stopped."), Act::CloseTab(id), "Close", Style::Danger));
                    }
                    _ => self.close_tab(i),
                }
            }
            Act::CloseWindow => self.closed = true,
            Act::OpenLink(link) => {
                let _ = liten_win::spawn(Command::new("xdg-open").arg(link));
            }
            Act::CopyLink(link) => liten_win::copy(&link),
        }
    }

    /// Prepares the search for what is in the find box and jumps to the nearest result above.
    fn look(&mut self) {
        let text = self.find.as_ref().map(Field::text).unwrap_or_default();
        let plain: String = text.chars().flat_map(|c| if c.is_alphanumeric() || c == ' ' { vec![c] } else { vec!['\\', c] }).collect();
        self.search = if text.is_empty() { None } else { RegexSearch::new(&plain).ok() };
        let mut term = self.tabs[self.tab].term.lock();
        term.selection = None;
        drop(term);
        self.seek(Direction::Left);
    }

    /// Goes to the next result and selects it.
    fn seek(&mut self, direction: Direction) {
        let Some(search) = self.search.as_mut() else { return };
        let mut term = self.tabs[self.tab].term.lock();
        let range = term.selection.as_ref().and_then(|s| s.to_range(&term));
        let bottom = Point::new(term.bottommost_line(), term.last_column());
        let origin = match (range, direction) {
            (Some(r), Direction::Left) => r.start.sub(&*term, alacritty_terminal::index::Boundary::None, 1),
            (Some(r), Direction::Right) => r.end.add(&*term, alacritty_terminal::index::Boundary::None, 1),
            (None, _) => bottom,
        };
        let side = if direction == Direction::Left { Side::Right } else { Side::Left };
        if let Some(found) = term.search_next(search, origin, direction, side, None) {
            let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
            selection.update(*found.end(), Side::Right);
            term.selection = Some(selection);
            term.scroll_to_point(*found.start());
        }
    }

    fn open_menu(&mut self, x: f32, y: f32) {
        let mut items = Vec::new();
        if let Some((link, ..)) = self.link_at(x, y) {
            items.push(Item::new(Act::OpenLink(link.clone()), "external", "Open link", "Ctrl+Click"));
            items.push(Item::new(Act::CopyLink(link), "link", "Copy link", ""));
            items.push(Item::line());
        }
        items.push(Item::new(Act::Copy, "copy", "Copy", "Ctrl+Shift+C").when(self.selected().is_some()));
        items.push(Item::new(Act::Paste, "paste", "Paste", "Ctrl+Shift+V"));
        items.push(Item::new(Act::SelectAll, "expand", "Select all", "Ctrl+Shift+A"));
        items.push(Item::line());
        items.push(Item::new(Act::Find, "search", "Find", "Ctrl+Shift+F"));
        items.push(Item::new(Act::Clear, "eye-off", "Clear", "Ctrl+Shift+K"));
        items.push(Item::line());
        items.push(Item::new(Act::NewTab, "tab", "New tab", "Ctrl+Shift+T"));
        items.push(Item::new(Act::NewWindow, "window", "New window", "Ctrl+Shift+N"));
        items.push(Item::new(Act::CloseTab(self.tabs[self.tab].id), "close", "Close tab", "Ctrl+Shift+W"));
        self.menu = Some(Menu::new(&self.text, items, x, y, self.window));
    }

    fn paint_grid(&mut self, p: &mut Sheet) {
        let c = theme();
        let top = self.top();
        let (cw, ch) = self.cell;
        let term = self.tabs[self.tab].term.lock();
        // Every visible search result, so they can be tinted.
        let offset = term.grid().display_offset() as i32;
        let found: Vec<_> = match self.search.as_mut() {
            Some(search) => {
                let start = Point::new(Line(-offset), Column(0));
                let end = Point::new(Line(self.size.rows as i32 - 1 - offset), term.last_column());
                RegexIter::new(start, end, Direction::Right, &term, search).take(500).collect()
            }
            None => Vec::new(),
        };
        let content = term.renderable_content();
        let colors = content.colors;
        let backdrop = numbered(257, colors);
        let cursor = content.cursor;
        let mut glyph = [0u8; 4];
        // Backgrounds are drawn in runs of one colour, under the text so wide glyphs stay whole.
        let mut run: Option<(f32, f32, f32, Rgba)> = None;
        let mut letters: Vec<(f32, f32, char, Rgba, Flags, Option<Rgba>)> = Vec::with_capacity(self.size.cols * self.size.rows);
        for cell in content.display_iter {
            let x = PAD + cell.point.column.0 as f32 * cw;
            let y = top + PAD + (cell.point.line.0 + offset) as f32 * ch;
            let flags = cell.flags;
            let (mut fg, mut bg) = (rgba(cell.fg, colors), rgba(cell.bg, colors));
            if flags.contains(Flags::DIM) {
                fg = mix(fg, bg, 0.4);
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if found.iter().any(|m| m.contains(&cell.point)) {
                bg = mix(c.window, c.warning, 0.4);
                fg = c.text;
            }
            if content.selection.is_some_and(|s| s.contains(cell.point)) {
                (fg, bg) = (c.text, mix(c.window, c.accent, 0.42));
            }
            let block = cell.point == cursor.point && cursor.shape == CursorShape::Block && self.focused;
            if block {
                (fg, bg) = (backdrop, colors[NamedColor::Cursor].map_or(c.text, |Rgb { r, g, b }| [r, g, b, 255]));
            }
            if bg != backdrop {
                run = match run {
                    Some((rx, ry, w, color)) if color == bg && ry == y && rx + w == x => Some((rx, ry, w + cw, color)),
                    old => {
                        if let Some((rx, ry, w, color)) = old {
                            round_rect(p, rx, ry, w, ch, 0.0, color);
                        }
                        Some((x, y, cw, bg))
                    }
                };
            }
            if flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let link = self.link.as_ref().is_some_and(|l| l.1 == cell.point.line.0 && (l.2..l.3).contains(&cell.point.column.0));
            let line = (flags.intersects(Flags::ALL_UNDERLINES) || link || cell.hyperlink().is_some()).then(|| cell.underline_color().map_or(if link { c.accent } else { fg }, |u| rgba(u, colors)));
            if (cell.c != ' ' && !flags.contains(Flags::HIDDEN)) || line.is_some() || flags.contains(Flags::STRIKEOUT) {
                letters.push((x, y, if flags.contains(Flags::HIDDEN) { ' ' } else { cell.c }, fg, flags, line));
            }
        }
        if let Some((rx, ry, w, color)) = run {
            round_rect(p, rx, ry, w, ch, 0.0, color);
        }
        let thin = (self.px / 14.0).round().max(1.0);
        for (x, y, letter, fg, flags, line) in letters {
            let w = if flags.contains(Flags::WIDE_CHAR) { cw * 2.0 } else { cw };
            if letter != ' ' && !boxes::draw(p, letter, x, y, w, ch, fg) {
                let weight = if flags.contains(Flags::BOLD) { Weight::Bold } else { Weight::Regular };
                self.mono.paint(p, letter.encode_utf8(&mut glyph), x, y + ch / 2.0, self.px, fg, weight, (0.0, self.window.0));
            }
            if let Some(color) = line {
                let base = y + ch - thin * 2.0;
                round_rect(p, x, base, w, thin, 0.0, color);
                if flags.contains(Flags::DOUBLE_UNDERLINE) {
                    round_rect(p, x, base - thin * 2.0, w, thin, 0.0, color);
                }
            }
            if flags.contains(Flags::STRIKEOUT) {
                round_rect(p, x, y + (ch / 2.0).round(), w, thin, 0.0, fg);
            }
        }

        // The cursor's other shapes; a window without the keyboard gets an outline.
        let (x, y) = (PAD + cursor.point.column.0 as f32 * cw, top + PAD + (cursor.point.line.0 + offset) as f32 * ch);
        if cursor.point.line.0 + offset < self.size.rows as i32 {
            match cursor.shape {
                CursorShape::Hidden => {}
                CursorShape::Beam if self.focused => round_rect(p, x, y, 2.0, ch, 0.0, c.text),
                CursorShape::Underline if self.focused => round_rect(p, x, y + ch - 3.0, cw, 3.0, 0.0, c.text),
                CursorShape::Block if self.focused => {}
                _ => Rect::new(x, y, cw, ch).outline(p, 0.0, 1.0, c.muted),
            }
        }

        let history = term.history_size();
        drop(term);
        let view = Rect::new(0.0, top, self.window.0, self.window.1 - top);
        self.scroll.fit(view, view.h + history as f32 * ch);
        if !self.scroll.dragging() {
            self.scroll.offset = (history as i32 - offset) as f32 * ch;
        }
        if history > 0 && (offset > 0 || self.pointer.0 > self.window.0 - 24.0) {
            self.scroll.draw(p);
        }
    }

    fn paint_strip(&mut self, p: &mut Sheet) {
        let c = theme();
        let w = self.window.0;
        round_rect(p, 0.0, 0.0, w, STRIP, 0.0, c.sidebar);
        let each = ((w - 48.0) / self.tabs.len() as f32).min(210.0);
        for (i, tab) in self.tabs.iter().enumerate() {
            let r = Rect::new((6.0 + i as f32 * each).round(), 4.0, (each - 4.0).round(), STRIP - 8.0);
            let close = Rect::new(r.right() - 25.0, r.y + 4.0, 20.0, 20.0);
            let act = Hot::Act(Act::CloseTab(tab.id));
            let hover = self.hover == Some(Hot::Tab(i)) || self.hover.as_ref() == Some(&act);
            if i == self.tab || hover {
                r.fill(p, 8.0, if i == self.tab { c.raised } else { mix(c.sidebar, c.raised, 0.6) });
            }
            let ink = if i == self.tab { c.text } else { c.muted };
            self.text.draw(p, &self.text.fit(&tab.title, 12.5, r.w - 42.0), r.x + 12.0, r.mid().1, 12.5, ink);
            self.hot.push((r, Hot::Tab(i)));
            if i == self.tab || hover {
                if self.hover.as_ref() == Some(&act) {
                    close.fill(p, 6.0, c.hover);
                }
                icon(p, "close", close.mid().0, close.mid().1, 13.0, c.muted);
                self.hot.push((close, act));
            } else if tab.bell {
                liten_draw::circle(p, close.mid().0, close.mid().1, 4.0, c.accent);
            }
        }
        let plus = Rect::new(8.0 + each * self.tabs.len() as f32, 4.0, 28.0, 28.0);
        liten_win::widgets::icon_button(p, plus, "plus", true, false, self.hover == Some(Hot::Act(Act::NewTab)));
        self.hot.push((plus, Hot::Act(Act::NewTab)));
    }

    /// Where the find box is; None while it is closed.
    fn find_box(&self) -> Option<Rect> {
        self.find.as_ref().map(|_| Rect::new((self.window.0 - 316.0).max(8.0), self.top() + 8.0, 300.0f32.min(self.window.0 - 16.0), 34.0))
    }
}

impl liten_win::App for Terminal {
    type Message = (usize, Event);

    fn draw(&mut self, p: &mut Sheet) {
        self.window = (p.width(), p.height());
        self.fit();
        self.hot.clear();
        if self.tabs.is_empty() {
            return;
        }
        let mut backdrop = numbered(257, self.tabs[self.tab].term.lock().colors());
        backdrop[3] = (255.0 * self.opacity) as u8;
        round_rect(p, 0.0, 0.0, self.window.0, self.window.1, 0.0, backdrop);
        self.paint_grid(p);
        if self.tabs.len() > 1 {
            self.paint_strip(p);
        }
        if let (Some(r), Some(field)) = (self.find_box(), self.find.as_mut()) {
            liten_draw::shadow(p, r.x, r.y, r.w, r.h, 9.0, 12.0);
            r.fill(p, 9.0, theme().solid);
            field.draw_boxed(p, &self.text, r, 13.0, "Find. Enter goes up, Shift+Enter down", true);
        }
        if let Some(menu) = &self.menu {
            menu.draw(p, &self.text);
        }
        if let Some(dialog) = &mut self.dialog {
            dialog.draw(p, &self.text);
        }
    }

    fn key(&mut self, key: &KeyEvent, mods: Modifiers) {
        self.mods = mods;
        if self.tabs.is_empty() {
            return;
        }
        if let Some(mut dialog) = self.dialog.take() {
            match dialog.key(key, mods) {
                Answer::Open(_) => self.dialog = Some(dialog),
                Answer::Cancelled => {}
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
        let sym = key.keysym;
        if matches!(sym, Keysym::Control_L | Keysym::Control_R) {
            self.link = self.link_at(self.pointer.0, self.pointer.1);
            return;
        }
        if mods.ctrl {
            match sym {
                Keysym::plus | Keysym::equal | Keysym::KP_Add => return self.zoom(self.px + 1.0),
                Keysym::minus | Keysym::KP_Subtract => return self.zoom(self.px - 1.0),
                Keysym::_0 | Keysym::KP_0 => return self.zoom(self.usual),
                Keysym::Tab => return self.step(1),
                Keysym::ISO_Left_Tab => return self.step(-1),
                Keysym::Page_Up if self.tabs.len() > 1 => return self.step(-1),
                Keysym::Page_Down if self.tabs.len() > 1 => return self.step(1),
                _ => {}
            }
        }
        if mods.ctrl && mods.shift {
            let act = match sym {
                Keysym::C | Keysym::c => Some(Act::Copy),
                Keysym::V | Keysym::v => Some(Act::Paste),
                Keysym::A | Keysym::a => Some(Act::SelectAll),
                Keysym::F | Keysym::f => Some(Act::Find),
                Keysym::K | Keysym::k => Some(Act::Clear),
                Keysym::T | Keysym::t => Some(Act::NewTab),
                Keysym::N | Keysym::n => Some(Act::NewWindow),
                Keysym::W | Keysym::w => Some(Act::CloseTab(self.tabs[self.tab].id)),
                _ => None,
            };
            if let Some(act) = act {
                return self.act(act);
            }
        }
        if let Some(field) = &mut self.find {
            match field.key(key, mods) {
                Edit::Changed => self.look(),
                Edit::Submit => self.seek(if mods.shift { Direction::Right } else { Direction::Left }),
                Edit::Cancel => {
                    self.find = None;
                    self.search = None;
                }
                _ => match sym {
                    Keysym::Up => self.seek(Direction::Left),
                    Keysym::Down => self.seek(Direction::Right),
                    _ => {}
                },
            }
            return;
        }
        let mode = self.tabs[self.tab].mode();
        if mods.shift && !mods.ctrl && !mods.alt {
            let movement = match sym {
                Keysym::Page_Up => Some(Move::PageUp),
                Keysym::Page_Down => Some(Move::PageDown),
                Keysym::Home => Some(Move::Top),
                Keysym::End => Some(Move::Bottom),
                Keysym::Insert => return self.paste(liten_win::paste_primary()),
                _ => None,
            };
            if let Some(movement) = movement.filter(|_| !mode.contains(TermMode::ALT_SCREEN)) {
                return self.scroll_by(movement);
            }
        }
        let bytes = keys::encode(sym, key.utf8.as_deref(), mods, mode);
        if bytes.is_empty() {
            return;
        }
        if self.tabs[self.tab].over {
            // The program has ended; Enter or Escape closes what it left behind.
            if matches!(bytes[..], [b'\r'] | [0x1b] | [0x03] | [0x04]) {
                self.close_tab(self.tab);
            }
            return;
        }
        let mut term = self.tabs[self.tab].term.lock();
        term.selection = None;
        term.scroll_display(Move::Bottom);
        drop(term);
        self.send(bytes);
    }

    fn pointer(&mut self, event: Pointer, mods: Modifiers) -> bool {
        self.mods = mods;
        if self.tabs.is_empty() {
            return false;
        }
        if let Some(mut dialog) = self.dialog.take() {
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
                Answer::Cancelled => {}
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
        let mode = self.tabs[self.tab].mode();
        // Shift keeps the mouse for ourselves, as in other terminals.
        let report = |t: &Self, what: Mouse, x: f32, y: f32| {
            if mods.shift || y < t.top() {
                return false;
            }
            let (column, line) = t.seen_cell(x, y);
            keys::mouse(what, column, line, mods, mode).map(|bytes| t.send(bytes)).is_some()
        };
        match event {
            Pointer::Scroll { x, y, dy, .. } => {
                if mods.ctrl {
                    self.zoom(self.px - dy.signum());
                    return true;
                }
                self.wheel += dy;
                let lines = (self.wheel / self.cell.1).trunc();
                self.wheel -= lines * self.cell.1;
                let up = lines < 0.0;
                let count = lines.abs() as usize;
                if mode.intersects(TermMode::MOUSE_MODE) && !mods.shift {
                    // Programs count notches, of about three lines each.
                    for _ in 0..count.div_ceil(3) {
                        report(self, if up { Mouse::WheelUp } else { Mouse::WheelDown }, x, y);
                    }
                    return false;
                }
                if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !mods.shift {
                    // Full-screen programs without mouse support get arrow keys instead.
                    let key = keys::encode(if up { Keysym::Up } else { Keysym::Down }, None, Modifiers::default(), mode);
                    self.send(key.repeat(count));
                    return false;
                }
                self.scroll_by(Move::Delta(-lines as i32));
                true
            }
            Pointer::Press { x, y, button, clicks } => {
                if let Some((_, hot)) = self.hot.iter().rev().find(|(r, _)| r.has(x, y)).cloned() {
                    match (hot, button) {
                        (Hot::Tab(i), Button::Left) => self.show(i),
                        (Hot::Tab(i), Button::Middle) => self.act(Act::CloseTab(self.tabs[i].id)),
                        (Hot::Act(act), Button::Left) => self.act(act),
                        _ => {}
                    }
                    return true;
                }
                if let (Some(r), Some(field)) = (self.find_box().filter(|r| r.has(x, y)), self.find.as_mut()) {
                    field.press(&self.text, r, 13.0, x, clicks, mods.shift);
                    return true;
                }
                if y < self.top() {
                    return false;
                }
                if button == Button::Left && self.scroll.press(x, y) {
                    return true;
                }
                if mods.ctrl && button == Button::Left {
                    if let Some((link, ..)) = self.link_at(x, y) {
                        self.act(Act::OpenLink(link));
                        return true;
                    }
                }
                if report(self, Mouse::Press(button), x, y) {
                    self.reported = Some(self.seen_cell(x, y));
                    return false;
                }
                match button {
                    Button::Left => {
                        // One click selects characters, two a word, three the line.
                        let kind = match clicks % 3 {
                            1 if mods.alt => SelectionType::Block,
                            1 => SelectionType::Simple,
                            2 => SelectionType::Semantic,
                            _ => SelectionType::Lines,
                        };
                        let (point, side) = self.point(x, y);
                        let mut term = self.tabs[self.tab].term.lock();
                        match term.selection.as_mut() {
                            Some(selection) if mods.shift => selection.update(point, side),
                            _ => term.selection = Some(Selection::new(kind, point, side)),
                        }
                        drop(term);
                        self.selecting = true;
                    }
                    Button::Middle => self.paste(liten_win::paste_primary()),
                    Button::Right => self.open_menu(x, y),
                    _ => return false,
                }
                true
            }
            Pointer::Move { x, y, held } => {
                let before = (self.pointer.0 > self.window.0 - 24.0, self.hover.clone(), self.link.clone());
                self.pointer = (x, y);
                if held && self.scroll.drag(y) {
                    let term = self.tabs[self.tab].term.clone();
                    let mut term = term.lock();
                    let want = term.history_size() as i32 - (self.scroll.offset / self.cell.1).round() as i32;
                    let now = term.grid().display_offset() as i32;
                    term.scroll_display(Move::Delta(want - now));
                    return true;
                }
                if self.selecting {
                    // Dragging past an edge scrolls.
                    if y < self.top() + PAD {
                        self.scroll_by(Move::Delta(1));
                    } else if y > self.window.1 - PAD {
                        self.scroll_by(Move::Delta(-1));
                    }
                    let (point, side) = self.point(x, y);
                    if let Some(selection) = self.tabs[self.tab].term.lock().selection.as_mut() {
                        selection.update(point, side);
                    }
                    return true;
                }
                self.hover = self.hot.iter().rev().find(|(r, _)| r.has(x, y)).map(|(_, h)| h.clone());
                self.link = if mods.ctrl { self.link_at(x, y) } else { None };
                // Only once for each cell that is entered.
                let cell = self.seen_cell(x, y);
                if self.reported != Some(cell) && report(self, Mouse::Move(held), x, y) {
                    self.reported = Some(cell);
                }
                before != (x > self.window.0 - 24.0, self.hover.clone(), self.link.clone())
            }
            Pointer::Release { x, y, button } => {
                if self.scroll.release() {
                    return true;
                }
                if std::mem::take(&mut self.selecting) && button == Button::Left {
                    if let Some(text) = self.selected() {
                        liten_win::select(&text);
                    }
                    return true;
                }
                report(self, Mouse::Release(button), x, y);
                false
            }
            Pointer::Leave => {
                self.pointer = (-1.0, -1.0);
                self.hover = None;
                self.link = None;
                true
            }
        }
    }

    fn message(&mut self, (id, event): (usize, Event)) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        let size = window_size(self.size, self.cell);
        let tab = &mut self.tabs[i];
        let reply = |text: String| tab.pty.notify(text.into_bytes());
        match event {
            Event::Title(title) => tab.title = title,
            Event::ResetTitle => tab.title = "Terminal".into(),
            Event::PtyWrite(text) => reply(text),
            Event::ColorRequest(i, format) => {
                let [r, g, b, _] = numbered(i.min(268), tab.term.lock().colors());
                reply(format(Rgb { r, g, b }));
            }
            Event::TextAreaSizeRequest(format) => reply(format(size)),
            // Programs may set the clipboard but not read it, which could leak passwords.
            Event::ClipboardStore(ClipboardType::Clipboard, text) => liten_win::copy(&text),
            Event::ClipboardStore(ClipboardType::Selection, text) => liten_win::select(&text),
            Event::Bell => tab.bell = i != self.tab,
            Event::ChildExit(code) => {
                // A command that failed or was over at once has something to say.
                if self.single && (code != 0 || self.started.elapsed() < Duration::from_secs(3)) {
                    tab.over = true;
                    tab.title = if code == 0 { "Finished. Enter closes".into() } else { format!("Ended with code {code}. Enter closes") };
                }
            }
            Event::Exit if !tab.over => self.close_tab(i),
            _ => {}
        }
    }

    fn title(&self) -> String {
        self.tabs.get(self.tab).map_or("Terminal".into(), |t| t.title.clone())
    }

    fn cursor(&self) -> CursorIcon {
        let (x, y) = self.pointer;
        if self.link.is_some() {
            CursorIcon::Pointer
        } else if self.menu.is_some() || self.dialog.is_some() || self.hover.is_some() || y < self.top() || (x > self.window.0 - 14.0 && self.scroll.offset > 0.0) {
            CursorIcon::Default
        } else {
            CursorIcon::Text
        }
    }

    fn focus(&mut self, focused: bool) {
        self.focused = focused;
        if let Some(tab) = self.tabs.get(self.tab).filter(|t| t.mode().contains(TermMode::FOCUS_IN_OUT)) {
            tab.pty.notify(if focused { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
        }
    }

    fn settings(&mut self, config: &liten_draw::config::Config) {
        self.opacity = config.number("term_opacity").clamp(0.3, 1.0);
        let px = config.number("term_size");
        if px != self.usual {
            self.usual = px;
            self.zoom(px);
        }
    }

    fn finished(&self) -> bool {
        self.closed
    }

    fn can_close(&mut self) -> bool {
        let busy: Vec<String> = self.tabs.iter().filter_map(Tab::busy).collect();
        let what = match &busy[..] {
            [] => return true,
            [one] => format!("“{one}” is still running and will be stopped."),
            many => format!("{} programs are still running and will be stopped.", many.len()),
        };
        self.dialog = Some(Dialog::new("Close this window?", what, Act::CloseWindow, "Close", Style::Danger));
        false
    }
}

impl Terminal {
    /// Like `act`, but without asking again.
    fn confirmed(&mut self, act: Act) {
        match act {
            Act::CloseTab(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.close_tab(i);
                }
            }
            act => self.act(act),
        }
    }
}

const USAGE: &str = "Usage: liten-term [FOLDER] [-e COMMAND [ARGUMENTS...]]";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (mut dir, mut command) = (None, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(println!("{USAGE}")),
            "-e" | "--" => command = Some(args.by_ref().collect::<Vec<_>>()).filter(|c| !c.is_empty()),
            path if std::path::Path::new(path).is_dir() => dir = Some(PathBuf::from(path)),
            other => return Err(format!("{other}: no such folder\n{USAGE}").into()),
        }
    }
    let config = liten_win::settings();
    let (sender, events) = channel();
    let px = config.number("term_size");
    let size = Size { cols: 80, rows: 24 };
    let single = command.is_some();
    let first = Tab::open(0, size, (8.0, 19.0), &sender, dir, command)?;
    let mut terminal = Terminal {
        tabs: vec![first],
        tab: 0,
        next: 1,
        sender,
        mono: Text::mono()?,
        text: Text::load()?,
        px,
        usual: px,
        cell: (8.0, 19.0),
        size,
        window: (820.0, 520.0),
        opacity: config.number("term_opacity").clamp(0.3, 1.0),
        focused: true,
        pointer: (-1.0, -1.0),
        mods: Modifiers::default(),
        link: None,
        selecting: false,
        reported: None,
        wheel: 0.0,
        scroll: Scroll::default(),
        menu: None,
        dialog: None,
        find: None,
        search: None,
        hot: Vec::new(),
        hover: None,
        started: Instant::now(),
        single,
        closed: false,
    };
    terminal.measure();
    liten_win::run("liten-term", (820, 520), terminal, events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_found_without_their_surroundings() {
        let find = |text: &str, at: usize| {
            let chars: Vec<char> = text.chars().collect();
            url_at(&chars, at).map(|(a, b)| chars[a..b].iter().collect::<String>())
        };
        assert_eq!(find("see https://a.example/x?y=1. Then", 10).as_deref(), Some("https://a.example/x?y=1"));
        assert_eq!(find("(https://a.example/w_(b))", 12).as_deref(), Some("https://a.example/w_(b)"));
        assert_eq!(find("see https://a.example now", 1), None);
        assert_eq!(find("no address here", 4), None);
        assert_eq!(find("x", 9), None);
    }
}
