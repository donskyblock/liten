//! Layout, drawing and the pointer.

use liten_draw::{alpha, border, clear, icon, image_in, mix, round_rect, shadow, theme, Weight};
use liten_win::widgets::{button, icon_button, toggle};

use crate::{places::Place, *};

/// Icon sizes for the icon view.
pub const ZOOMS: [f32; 5] = [44.0, 60.0, 84.0, 116.0, 168.0];
pub const APP_ROW: f32 = 34.0;
const SIDE: f32 = 184.0;
const BAR: f32 = 50.0;
const TABS: f32 = 36.0;
const HEAD: f32 = 30.0;
const STATUS: f32 = 30.0;
const ROW: f32 = 32.0;
const PX: f32 = 12.5;

/// The columns of the list view that fit: (sort, title, x offset from the right, width).
fn columns(w: f32) -> Vec<(Sort, &'static str, f32, f32)> {
    let all = [(Sort::Modified, "Modified", 140.0), (Sort::Size, "Size", 84.0), (Sort::Kind, "Type", 110.0)];
    let count = if w > 620.0 { 3 } else if w > 420.0 { 2 } else { 1 };
    let mut right = 16.0;
    all[..count]
        .iter()
        .map(|&(sort, title, width)| {
            right += width;
            (sort, title, right, width)
        })
        .collect()
}

impl Files {
    fn side(&self) -> f32 {
        if self.size.0 < 560.0 { 0.0 } else { SIDE }
    }

    fn tabs_height(&self) -> f32 {
        if self.tabs.len() > 1 { TABS } else { 0.0 }
    }

    fn banner(&self) -> f32 {
        if self.in_trash() { 44.0 } else { 0.0 }
    }

    /// Where the items go.
    pub fn body(&self) -> Rect {
        let top = BAR + self.tabs_height() + self.banner() + if self.list_view { HEAD } else { 0.0 };
        Rect::new(self.side(), top, self.size.0 - self.side(), (self.size.1 - top - STATUS).max(1.0))
    }

    fn cell(&self) -> (f32, f32) {
        let icon = ZOOMS[self.zoom];
        (icon.max(64.0) + 44.0, icon + 58.0)
    }

    pub fn columns(&self) -> usize {
        if self.list_view { 1 } else { ((self.body().w - 20.0) / self.cell().0).max(1.0) as usize }
    }

    /// The place of item `i` within the scrolled content.
    pub fn item_rect(&self, i: usize) -> Rect {
        let body = self.body();
        if self.list_view {
            return Rect::new(8.0, 4.0 + i as f32 * ROW, body.w - 20.0, ROW);
        }
        let (columns, (w, h)) = (self.columns(), self.cell());
        // Share out what is left over so the grid fills the width.
        let w = w.max((body.w - 20.0) / columns as f32);
        Rect::new(6.0 + (i % columns) as f32 * w, 8.0 + (i / columns) as f32 * h, w, h)
    }

    fn on_screen(&self, i: usize) -> Rect {
        let (r, body) = (self.item_rect(i), self.body());
        Rect::new(r.x + body.x, r.y + body.y - self.tab().scroll.offset, r.w, r.h)
    }

    /// The part of a cell that reacts to clicks, so that there is empty space to start a
    /// selection from.
    fn target(&self, i: usize) -> Rect {
        let r = self.on_screen(i);
        if self.list_view { r } else { Rect::new(r.x + 4.0, r.y + 2.0, r.w - 8.0, r.h - 4.0) }
    }

    pub fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        let (body, n) = (self.body(), self.tab().len());
        if n == 0 || !body.has(x, y) {
            return None;
        }
        // Go straight to the row, then check the few items in it.
        let columns = self.columns();
        let first = ((y - body.y + self.tab().scroll.offset - 4.0) / self.item_rect(0).h).max(0.0) as usize * columns;
        (first.saturating_sub(columns)..(first + columns).min(n)).find(|&i| self.target(i).has(x, y))
    }

    pub fn hot_at(&self, x: f32, y: f32) -> Option<Hot> {
        self.hot.iter().rev().find(|(r, _)| r.has(x, y)).map(|(_, h)| h.clone())
    }

    fn is_hot(&self, act: &Act) -> bool {
        matches!(&self.hover, Some(Hot::Act(a)) if a == act)
    }

    fn tool(&mut self, p: &mut Sheet, r: Rect, name: &str, act: Act, enabled: bool, active: bool) {
        icon_button(p, r, name, enabled, active, self.is_hot(&act));
        if enabled {
            self.hot.push((r, Hot::Act(act)));
        }
    }

    pub fn paint(&mut self, p: &mut Sheet) {
        let c = theme();
        self.size = (p.width(), p.height());
        self.hot.clear();
        clear(p, c.window);

        let body = self.body();
        let n = self.tab().len();
        let content = if n == 0 { 0.0 } else { self.item_rect(n - 1).bottom() + 12.0 };
        self.tab_mut().scroll.fit(body, content);
        self.paint_items(p);
        self.paint_field_for_rename(p);
        self.tab().scroll.draw(p);

        if self.list_view {
            self.paint_head(p);
        }
        if self.in_trash() {
            self.paint_banner(p);
        }
        self.paint_tabs(p);
        self.paint_bar(p);
        self.paint_status(p);
        if self.side() > 0.0 {
            self.paint_side(p);
        }
        self.paint_jobs(p);
        self.paint_carry(p);

        let Files { overlay, text, mono, .. } = self;
        match overlay {
            Overlay::None => {}
            Overlay::Menu(menu) => menu.draw(p, text),
            Overlay::Dialog(dialog) => dialog.draw(p, text),
            Overlay::Details(d) => paint_details(p, text, d),
            Overlay::OpenWith(o) => paint_open_with(p, text, o),
            Overlay::Preview(path, content) => paint_preview(p, text, mono, path, content),
        }
        if let Some(toast) = &self.toast {
            toast.draw(p, &self.text, self.side() + (self.size.0 - self.side()) / 2.0, self.size.1 - STATUS - 12.0);
        }
    }

    fn paint_items(&mut self, p: &mut Sheet) {
        let c = theme();
        let body = self.body();
        let n = self.tab().len();
        let t = &self.text;
        if n == 0 {
            let tab = self.tab();
            let (name, message) = match &tab.error {
                Some(err) => ("warning", err.as_str()),
                None if !tab.query.is_empty() && self.search_busy => ("search", "Searching…"),
                None if !tab.query.is_empty() => ("search", "Nothing found"),
                None if self.in_trash() => ("trash", "The Trash is empty"),
                None => ("folder", "This folder is empty"),
            };
            let (x, y) = body.mid();
            icon(p, name, x, y - 24.0, 52.0, alpha(c.muted, 120));
            t.centre(p, message, x, y + 22.0, 14.0, c.muted, Weight::Regular);
            return;
        }
        let (columns_n, height) = (self.columns(), self.item_rect(0).h);
        let first = ((self.tab().scroll.offset / height) as usize).saturating_sub(1) * columns_n;
        let last = (first + ((body.h / height) as usize + 4) * columns_n).min(n);
        let cut = self.clip.as_ref().filter(|c| c.1).map(|c| c.0.clone()).unwrap_or_default();
        let deep = !self.tab().query.is_empty();
        for i in first..last {
            let r = self.on_screen(i);
            let Some(e) = self.tab().get(i).cloned() else { continue };
            let picked = self.tab().picked.contains(&i);
            let hover = self.over == Some(i) && self.drag == Drag::None;
            let dropping = self.drop.as_ref() == Some(&e.path);
            let fade = e.hidden || cut.contains(&e.path);
            let ink = if fade { c.muted } else { c.text };
            let renaming = self.renaming.as_ref().is_some_and(|x| x.0 == e.path);
            let box_ = self.target(i);
            if dropping {
                box_.fill(p, 10.0, mix(c.window, c.accent, 0.4));
            } else if picked {
                box_.fill(p, if self.list_view { 7.0 } else { 12.0 }, c.selected());
            } else if hover {
                box_.fill(p, if self.list_view { 7.0 } else { 12.0 }, mix(c.window, c.raised, 0.75));
            }
            if self.tab().cursor == Some(i) && !picked {
                box_.outline(p, if self.list_view { 7.0 } else { 12.0 }, 1.0, alpha(c.accent, 120));
            }
            let size = if self.list_view { 22.0 } else { ZOOMS[self.zoom] };
            let (ix, iy) = if self.list_view { (r.x + 10.0, r.y + (r.h - size) / 2.0) } else { (r.x + (r.w - size) / 2.0, r.y + 10.0) };
            match self.thumbs.get(&e.path, e.modified, size as u32) {
                Some(thumb) => {
                    image_in(p, thumb, ix.round(), iy.round(), size, size, if fade { 0.45 } else { 1.0 });
                    if !self.list_view {
                        let (w, h) = (thumb.width() as f32, thumb.height() as f32);
                        border(p, ix.round() + (size - w) / 2.0, iy.round() + (size - h) / 2.0, w, h, 1.0, 1.0, c.border);
                    }
                }
                None => kinds::draw_icon(p, &self.text, &e.path, &e.name, e.kind, ix, iy, size, fade),
            }
            if e.link {
                let s = if self.list_view { 11.0 } else { 18.0 };
                round_rect(p, ix + size - s, iy + size - s, s, s, s * 0.3, c.raised);
                icon(p, "link", ix + size - s / 2.0, iy + size - s / 2.0, s * 0.75, c.text);
            }
            let t = &self.text;
            let place = || {
                let below = e.path.parent().and_then(|d| d.strip_prefix(&self.tab().dir).ok()).unwrap_or(Path::new(""));
                Some(below.display().to_string()).filter(|s| deep && !s.is_empty())
            };
            if self.list_view {
                let mid = r.mid().1;
                let shown = columns(body.w);
                let left = r.x + 42.0;
                let room = r.right() - shown.last().map_or(0.0, |s| s.2) - left - 8.0;
                if !renaming {
                    let name = t.fit(&e.name, 13.0, room);
                    t.draw(p, &name, left, mid, 13.0, ink);
                    let used = t.width(&name, 13.0) + 12.0;
                    if let Some(place) = place().filter(|_| room - used > 60.0) {
                        t.draw(p, &t.fit(&place, 11.5, room - used), left + used, mid, 11.5, c.muted);
                    }
                }
                for (sort, _, offset, w) in shown {
                    let text = match sort {
                        Sort::Size if e.dir => "—".to_string(),
                        Sort::Size => human(e.size),
                        Sort::Kind => e.kind.label().to_string(),
                        _ => when(e.modified),
                    };
                    t.draw(p, &t.fit(&text, 12.0, w - 8.0), r.right() - offset + 8.0, mid, 12.0, c.muted);
                }
            } else if !renaming {
                let lines = t.wrap(&e.name, PX, r.w - 16.0, 2);
                for (n, line) in lines.iter().enumerate() {
                    t.centre(p, line, r.mid().0, r.y + size + 24.0 + n as f32 * 16.0, PX, ink, Weight::Regular);
                }
                if let Some(place) = place().filter(|_| lines.len() == 1) {
                    t.centre(p, &t.fit(&place, 11.0, r.w - 16.0), r.mid().0, r.y + size + 40.0, 11.0, c.muted, Weight::Regular);
                }
            }
        }
        if let Drag::Band { from, at, .. } = &self.drag {
            let offset = self.tab().scroll.offset;
            let band = Rect::span((from.0, from.1 - offset), (at.0, at.1 - offset));
            band.fill(p, 4.0, alpha(c.accent, 40));
            band.outline(p, 4.0, 1.0, alpha(c.accent, 170));
        }
    }

    fn paint_field_for_rename(&mut self, p: &mut Sheet) {
        let Some(path) = self.renaming.as_ref().map(|r| r.0.clone()) else { return };
        let Some(i) = self.tab().iter().position(|e| e.path == path) else {
            // It was moved or deleted by something else.
            self.renaming = None;
            return;
        };
        let r = self.on_screen(i);
        let at = if self.list_view {
            Rect::new(r.x + 32.0, r.y + 1.0, (r.w * 0.6).max(200.0).min(r.w - 40.0), r.h - 2.0)
        } else {
            let wanted = self.text.width(&self.renaming.as_ref().map(|r| r.1.text()).unwrap_or_default(), 13.0) + 32.0;
            let w = wanted.clamp(r.w, 300.0);
            Rect::new((r.mid().0 - w / 2.0).clamp(self.body().x + 4.0, (self.size.0 - w - 4.0).max(self.body().x + 4.0)), r.y + ZOOMS[self.zoom] + 12.0, w, 30.0)
        };
        let Files { renaming, text, .. } = self;
        if let Some((_, field, slot)) = renaming {
            *slot = at;
            field.draw_boxed(p, text, at, 13.0, "", true);
        }
    }

    fn paint_head(&mut self, p: &mut Sheet) {
        let c = theme();
        let body = self.body();
        let y = body.y - HEAD;
        round_rect(p, body.x, y, body.w, HEAD, 0.0, c.window);
        round_rect(p, body.x, y + HEAD - 1.0, body.w, 1.0, 0.0, c.border);
        let right = body.right() - 12.0;
        let mut heads = vec![(Sort::Name, "Name", body.x + 42.0, 200.0)];
        heads.extend(columns(body.w).into_iter().map(|(s, title, offset, w)| (s, title, right - offset, w)));
        for (sort, title, x, w) in heads {
            let on = self.order.by == sort;
            let act = Act::SortBy(sort);
            if self.is_hot(&act) {
                round_rect(p, x, y + 3.0, w, HEAD - 6.0, 6.0, c.raised);
            }
            let ink = if on { c.text } else { c.muted };
            self.text.draw(p, title, x + 8.0, y + HEAD / 2.0, 12.0, ink);
            if on {
                icon(p, if self.order.reverse { "down" } else { "up" }, x + 20.0 + self.text.width(title, 12.0), y + HEAD / 2.0, 12.0, c.accent);
            }
            self.hot.push((Rect::new(x, y, w, HEAD), Hot::Act(act)));
        }
    }

    fn paint_banner(&mut self, p: &mut Sheet) {
        let c = theme();
        let r = Rect::new(self.side(), BAR + self.tabs_height(), self.size.0 - self.side(), 44.0);
        r.fill(p, 0.0, c.window);
        r.inset(6.0).fill(p, 10.0, c.raised);
        self.text.draw(p, &self.text.fit("Items stay here until you empty the Trash", 12.5, r.w - 270.0), r.x + 20.0, r.mid().1, 12.5, c.muted);
        for (i, (label, act, style)) in [("Empty Trash", Act::EmptyTrash, Style::Danger), ("Restore", Act::Restore, Style::Primary)].into_iter().enumerate() {
            if act == Act::Restore && self.tab().picked.is_empty() {
                continue;
            }
            let b = Rect::new(r.right() - 122.0 - i as f32 * 100.0, r.y + 9.0, if i == 0 { 110.0 } else { 92.0 }, 26.0);
            button(p, &self.text, b, label, style, self.is_hot(&act));
            self.hot.push((b, Hot::Act(act)));
        }
    }

    fn paint_tabs(&mut self, p: &mut Sheet) {
        if self.tabs.len() < 2 {
            return;
        }
        let c = theme();
        let (x, w) = (self.side(), self.size.0 - self.side());
        round_rect(p, x, BAR, w, TABS, 0.0, c.window);
        let each = ((w - 48.0) / self.tabs.len() as f32).min(200.0);
        for i in 0..self.tabs.len() {
            let r = Rect::new(x + 8.0 + i as f32 * each, BAR + 3.0, each - 4.0, TABS - 6.0);
            let (on, hover) = (i == self.tab, matches!(self.hover, Some(Hot::Tab(n)) if n == i) || self.is_hot(&Act::CloseTab(i)));
            let target = matches!(self.drag, Drag::Carry { .. }) && r.has(self.pointer.0, self.pointer.1);
            r.fill(p, 8.0, if target { c.accent } else if on { c.raised } else if hover { mix(c.window, c.raised, 0.6) } else { c.window });
            let name = if self.tabs[i].dir == trash_dir() { "Trash".into() } else { name_of(&self.tabs[i].dir) };
            self.text.draw(p, &self.text.fit(&name, PX, r.w - 44.0), r.x + 12.0, r.mid().1, PX, if on { c.text } else { c.muted });
            self.hot.push((r, Hot::Tab(i)));
            let close = Rect::new(r.right() - 26.0, r.y + 5.0, 20.0, 20.0);
            if on || hover {
                if self.is_hot(&Act::CloseTab(i)) {
                    close.fill(p, 6.0, c.hover);
                }
                icon(p, "close", close.mid().0, close.mid().1, 13.0, c.muted);
                self.hot.push((close, Hot::Act(Act::CloseTab(i))));
            }
        }
        let plus = Rect::new(x + 10.0 + each * self.tabs.len() as f32, BAR + 4.0, 28.0, 28.0);
        self.tool(p, plus, "plus", Act::NewTab, true, false);
    }

    fn paint_bar(&mut self, p: &mut Sheet) {
        let c = theme();
        let (x, w) = (self.side(), self.size.0 - self.side());
        round_rect(p, x, 0.0, w, BAR, 0.0, c.window);
        if self.tabs.len() < 2 {
            round_rect(p, x, BAR - 1.0, w, 1.0, 0.0, c.border);
        }
        let slot = |n: f32| Rect::new(n, 9.0, 32.0, 32.0);
        let (back, forward) = (!self.tab().back.is_empty(), !self.tab().forward.is_empty());
        self.tool(p, slot(x + 8.0), "left", Act::Back, back, false);
        self.tool(p, slot(x + 42.0), "right", Act::Forward, forward, false);
        let up = self.tab().dir.parent().is_some();
        self.tool(p, slot(x + 76.0), "arrow-up", Act::Up, up, false);
        let end = self.size.0 - 8.0;
        let menu = slot(end - 32.0);
        icon_button(p, menu, "menu", true, false, self.hover == Some(Hot::ViewMenu));
        self.hot.push((menu, Hot::ViewMenu));
        let list = self.list_view;
        self.tool(p, slot(end - 66.0), if list { "grid" } else { "list" }, Act::ListView(!list), true, false);
        let searching = self.searching.is_some();
        self.tool(p, slot(end - 100.0), "search", Act::Search, true, searching);

        let r = Rect::new(x + 116.0, 9.0, end - 110.0 - x - 116.0, 32.0);
        self.field_rect = r;
        if self.path_box.is_some() || searching {
            let Files { path_box, searching, text, .. } = self;
            let (field, hint) = match (path_box, searching) {
                (Some(field), _) => (field, "Type a location, Tab completes it"),
                (_, Some(field)) => (field, "Search this folder and below"),
                _ => return,
            };
            field.draw_boxed(p, text, r, 13.5, hint, true);
            self.hot.push((r, Hot::Field));
            return;
        }
        r.fill(p, 8.0, mix(c.window, c.raised, 0.7));
        self.hot.push((r, Hot::PathBox));
        // The path as buttons, shortened from the left until it fits.
        let dir = self.tab().dir.clone();
        let mut parts: Vec<(String, PathBuf)> = Vec::new();
        for a in dir.ancestors() {
            if a == home() {
                parts.push(("Home".into(), a.into()));
                break;
            }
            if a == trash_dir() {
                parts.push(("Trash".into(), a.into()));
                break;
            }
            parts.push((if a == Path::new("/") { "Computer".into() } else { name_of(a) }, a.into()));
        }
        let mut room = r.w - 24.0;
        let fits = parts
            .iter()
            .take_while(|(name, _)| {
                room -= self.text.width(name, 13.0).min(180.0) + 28.0;
                room > 0.0
            })
            .count()
            .max(1);
        let mut at = r.x + 6.0;
        if fits < parts.len() {
            let act = Act::Go(parts[fits].1.clone());
            let b = Rect::new(at, r.y + 3.0, 24.0, 26.0);
            self.text.centre(p, "…", b.mid().0, b.mid().1, 13.0, c.muted, Weight::Regular);
            self.hot.push((b, Hot::Act(act)));
            at += 26.0;
        }
        for (i, (name, path)) in parts.into_iter().take(fits).enumerate().collect::<Vec<_>>().into_iter().rev() {
            let label = self.text.fit(&name, 13.0, 180.0f32.min(r.w - 40.0));
            let b = Rect::new(at, r.y + 3.0, self.text.width(&label, 13.0) + 14.0, 26.0);
            let act = Act::Go(path.clone());
            if self.is_hot(&act) || self.drop.as_ref() == Some(&path) {
                b.fill(p, 6.0, c.hover);
            }
            if i == 0 {
                self.text.bold(p, &label, b.x + 7.0, b.mid().1, 13.0, c.text);
            } else {
                self.text.draw(p, &label, b.x + 7.0, b.mid().1, 13.0, c.muted);
                icon(p, "right", b.right() + 6.0, b.mid().1, 11.0, alpha(c.muted, 150));
                self.hot.push((b, Hot::Act(act)));
            }
            at = b.right() + 13.0;
        }
    }

    fn paint_status(&mut self, p: &mut Sheet) {
        let c = theme();
        let (x, y, w) = (self.side(), self.size.1 - STATUS, self.size.0 - self.side());
        round_rect(p, x, y, w, STATUS, 0.0, c.window);
        round_rect(p, x, y, w, 1.0, 0.0, c.border);
        let tab = self.tab();
        let n = tab.picked.len();
        let left = if n > 0 {
            let size: u64 = tab.picked.iter().filter_map(|&i| tab.get(i)).filter(|e| !e.dir).map(|e| e.size).sum();
            let size = if size > 0 { format!(" ({})", human(size)) } else { String::new() };
            format!("{n} of {} selected{size}", tab.len())
        } else {
            let busy = if self.search_busy { ", still searching…" } else { "" };
            format!("{} item{}{busy}", tab.len(), if tab.len() == 1 { "" } else { "s" })
        };
        self.text.draw(p, &left, x + 16.0, y + STATUS / 2.0, 12.0, c.muted);
        if let Some((free, _)) = self.space {
            let text = format!("{} free", human(free));
            if w > 380.0 {
                self.text.right(p, &text, self.size.0 - 16.0, y + STATUS / 2.0, 12.0, c.muted);
            }
        }
    }

    fn paint_side(&mut self, p: &mut Sheet) {
        let c = theme();
        round_rect(p, 0.0, 0.0, SIDE, self.size.1, 0.0, c.sidebar);
        let total: f32 = self.rows.iter().map(|r| if matches!(r, Row::Heading(_)) { 34.0 } else { 34.0 }).sum();
        self.side_scroll.fit(Rect::new(0.0, 0.0, SIDE, self.size.1), total + 20.0);
        let mut y = 10.0 - self.side_scroll.offset;
        for i in 0..self.rows.len() {
            match self.rows[i].clone() {
                Row::Heading(text) => self.text.bold(p, text, 18.0, y + 20.0, 11.0, c.muted),
                Row::Place(place) => self.paint_place(p, i, &place, y),
            }
            y += 34.0;
        }
        self.side_scroll.draw(p);
    }

    fn paint_place(&mut self, p: &mut Sheet, i: usize, place: &Place, y: f32) {
        let c = theme();
        let r = Rect::new(8.0, y + 1.0, SIDE - 16.0, 32.0);
        let here = matches!(&place.target, Target::Dir(d) if *d == self.tab().dir);
        let target = matches!((&place.target, &self.drop), (Target::Dir(d), Some(to)) if d == to);
        let hover = self.hover == Some(Hot::Place(i));
        if target {
            r.fill(p, 8.0, mix(c.sidebar, c.accent, 0.5));
        } else if here {
            r.fill(p, 8.0, mix(c.sidebar, c.accent, if c.light { 0.2 } else { 0.26 }));
        } else if hover {
            r.fill(p, 8.0, c.raised);
        }
        let asleep = matches!(place.target, Target::Device(_));
        icon(p, place.icon, r.x + 19.0, r.mid().1, 17.0, if here { c.accent } else { c.muted });
        let room = r.w - 48.0 - if place.device.is_some() { 24.0 } else { 0.0 };
        self.text.draw(p, &self.text.fit(&place.label, 13.0, room), r.x + 38.0, r.mid().1, 13.0, if asleep { c.muted } else { c.text });
        self.hot.push((r, Hot::Place(i)));
        if let Some(device) = &place.device {
            let act = Act::Eject(device.clone());
            let b = Rect::new(r.right() - 28.0, r.y + 4.0, 24.0, 24.0);
            if self.is_hot(&act) {
                b.fill(p, 6.0, c.hover);
            }
            icon(p, "eject", b.mid().0, b.mid().1, 14.0, c.muted);
            self.hot.push((b, Hot::Act(act)));
        }
    }

    fn paint_jobs(&mut self, p: &mut Sheet) {
        let c = theme();
        let mut y = self.size.1 - STATUS - 10.0;
        for i in 0..self.jobs.len() {
            let job = &self.jobs[i];
            // Quick ones finish before anybody could read this.
            if job.started.elapsed() < Duration::from_millis(400) {
                continue;
            }
            let r = Rect::new(self.size.0 - 306.0, y - 58.0, 290.0, 56.0);
            y -= 66.0;
            shadow(p, r.x, r.y, r.w, r.h, 12.0, 14.0);
            r.fill(p, 12.0, alpha(c.solid, 255));
            r.outline(p, 12.0, 1.0, c.border);
            let t = &self.text;
            let done = job.progress.fraction();
            let amount = done.map_or(String::new(), |f| format!("{:.0}%", f * 100.0));
            t.draw(p, &t.fit(&job.title, PX, 190.0), r.x + 14.0, r.y + 19.0, PX, c.text);
            t.right(p, &amount, r.right() - 42.0, r.y + 19.0, 12.0, c.muted);
            round_rect(p, r.x + 14.0, r.y + 37.0, r.w - 56.0, 6.0, 3.0, c.hover);
            match done {
                Some(f) => round_rect(p, r.x + 14.0, r.y + 37.0, (r.w - 56.0) * f.max(0.02), 6.0, 3.0, c.accent),
                None => {
                    // No idea how long: a bar that travels.
                    let f = (job.started.elapsed().as_secs_f32() * 0.8).fract();
                    round_rect(p, r.x + 14.0 + (r.w - 56.0) * 0.75 * f, r.y + 37.0, (r.w - 56.0) * 0.25, 6.0, 3.0, c.accent);
                }
            }
            let close = Rect::new(r.right() - 34.0, r.y + 16.0, 24.0, 24.0);
            let hot = Hot::CancelJob(job.id);
            if self.hover.as_ref() == Some(&hot) {
                close.fill(p, 6.0, c.hover);
            }
            icon(p, "close", close.mid().0, close.mid().1, 14.0, c.muted);
            self.hot.push((close, hot));
        }
    }

    fn paint_carry(&self, p: &mut Sheet) {
        let Drag::Carry { at } = self.drag else { return };
        let c = theme();
        let n = self.tab().picked.len();
        let first = self.tab().picked.first().and_then(|&i| self.tab().get(i));
        let what = match (n, first) {
            (1, Some(e)) => e.name.clone(),
            _ => format!("{n} items"),
        };
        let text = match &self.drop {
            Some(to) if *to == trash_dir() => format!("Move {what} to Trash"),
            Some(to) => format!("{} {what} to {}", if self.mods.ctrl { "Copy" } else { "Move" }, name_of(to)),
            None => what,
        };
        let text = self.text.fit(&text, PX, 320.0);
        let r = Rect::new((at.0 + 14.0).min(self.size.0 - self.text.width(&text, PX) - 32.0), at.1 + 12.0, self.text.width(&text, PX) + 26.0, 30.0);
        shadow(p, r.x, r.y, r.w, r.h, 10.0, 12.0);
        r.fill(p, 10.0, if self.drop.is_some() { c.accent } else { c.raised });
        self.text.draw(p, &text, r.x + 13.0, r.mid().1, PX, if self.drop.is_some() { c.ink } else { c.text });
    }

    // ---- pointer ----

    fn overlay_pointer(&mut self, event: Pointer) -> bool {
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::Menu(mut menu) => {
                let dirty = match event {
                    Pointer::Move { x, y, .. } => menu.moved(x, y),
                    Pointer::Press { x, y, button, .. } => match menu.press(x, y) {
                        Picked::Open(d) => d,
                        Picked::Action(act) => {
                            self.act(act);
                            return true;
                        }
                        Picked::Closed => {
                            // A right click elsewhere opens a new menu straight away.
                            if button == Button::Right {
                                self.pointed(event, self.mods);
                            }
                            return true;
                        }
                    },
                    _ => false,
                };
                self.overlay = Overlay::Menu(menu);
                dirty
            }
            Overlay::Dialog(mut dialog) => {
                let dirty = match event {
                    Pointer::Move { x, y, held } => dialog.moved(&self.text, x, y, held),
                    Pointer::Press { x, y, clicks, .. } => match dialog.press(&self.text, x, y, clicks) {
                        Answer::Open(d) => d,
                        Answer::Cancelled => return true,
                        Answer::Given(ask, text) => {
                            self.answer(ask, text);
                            return true;
                        }
                    },
                    _ => false,
                };
                self.overlay = Overlay::Dialog(dialog);
                dirty
            }
            Overlay::Details(mut d) => {
                if let Pointer::Press { x, y, .. } = event {
                    let switch = Rect::new(d.card.x, d.card.bottom() - 104.0, d.card.w, 40.0);
                    if !d.card.has(x, y) || Rect::new(d.card.right() - 116.0, d.card.bottom() - 54.0, 96.0, 34.0).has(x, y) {
                        self.overlay = Overlay::Details(d);
                        self.close_overlay();
                        return true;
                    }
                    if let Some(on) = d.executable.filter(|_| switch.has(x, y)) {
                        match ops::set_executable(&d.path, !on) {
                            Ok(()) => {
                                d.executable = Some(!on);
                                use std::os::unix::fs::PermissionsExt;
                                let mode = d.path.metadata().map(|m| ops::mode_text(m.permissions().mode())).unwrap_or_default();
                                d.rows.iter_mut().filter(|r| r.0 == "Permissions").for_each(|r| r.1 = mode.clone());
                            }
                            Err(err) => self.fail(err.to_string()),
                        }
                    }
                }
                self.overlay = Overlay::Details(d);
                true
            }
            Overlay::OpenWith(mut o) => {
                match event {
                    Pointer::Scroll { dy, .. } => {
                        o.scroll.by(dy);
                    }
                    Pointer::Move { x, y, held } => {
                        if held && o.scroll.drag(y) {
                        } else if let Some((_, i)) = o.rows.iter().find(|(r, _)| r.has(x, y)) {
                            o.at = *i;
                        }
                    }
                    Pointer::Release { .. } => {
                        o.scroll.release();
                    }
                    Pointer::Press { x, y, .. } => {
                        if o.scroll.press(x, y) {
                        } else if let Some((_, i)) = o.rows.iter().find(|(r, _)| r.has(x, y)) {
                            o.at = *i;
                            self.open_with(o);
                            return true;
                        } else if Rect::new(o.card.x, o.card.bottom() - 48.0, o.card.w, 48.0).has(x, y) {
                            o.always = !o.always;
                        } else if !o.card.has(x, y) {
                            return true;
                        }
                    }
                    Pointer::Leave => {}
                }
                self.overlay = Overlay::OpenWith(o);
                true
            }
            Overlay::Preview(path, content) => {
                if !matches!(event, Pointer::Press { .. }) {
                    self.overlay = Overlay::Preview(path, content);
                    return false;
                }
                true
            }
            Overlay::None => false,
        }
    }

    pub fn pointed(&mut self, event: Pointer, mods: Modifiers) -> bool {
        if !matches!(self.overlay, Overlay::None) {
            return self.overlay_pointer(event);
        }
        match event {
            Pointer::Leave => {
                self.pointer = (-1.0, -1.0);
                self.hover = None;
                self.over = None;
                true
            }
            Pointer::Scroll { x, y, dy, .. } => {
                if mods.ctrl && !self.list_view && self.body().has(x, y) {
                    self.zoom(if dy > 0.0 { -1 } else { 1 });
                    return true;
                }
                if x < self.side() {
                    return self.side_scroll.by(dy);
                }
                let moved = self.tab_mut().scroll.by(dy);
                self.over = self.item_at(x, y);
                if let Drag::Band { at, .. } = &mut self.drag {
                    at.1 += dy;
                }
                moved
            }
            Pointer::Move { x, y, held } => self.moved(x, y, held),
            Pointer::Release { button: Button::Left, .. } => self.released(mods),
            Pointer::Release { .. } => false,
            Pointer::Press { x, y, button, clicks } => {
                self.pointer = (x, y);
                self.pressed(x, y, button, clicks, mods);
                true
            }
        }
    }

    fn moved(&mut self, x: f32, y: f32, held: bool) -> bool {
        self.pointer = (x, y);
        if held && (self.tab_mut().scroll.drag(y) || self.side_scroll.drag(y)) {
            return true;
        }
        let sealed = self.in_trash();
        match &mut self.drag {
            Drag::Item { from, .. } if held && (from.0 - x).abs() + (from.1 - y).abs() > 7.0 && !sealed => {
                self.drag = Drag::Carry { at: (x, y) };
                self.drop = self.drop_target();
                return true;
            }
            Drag::Carry { at } => {
                *at = (x, y);
                self.drop = self.drop_target();
                self.edge_scroll(y);
                return true;
            }
            Drag::Band { .. } => {
                self.edge_scroll(y);
                let (body, offset) = (self.body(), self.tab().scroll.offset);
                let Drag::Band { from, at, kept } = &mut self.drag else { return false };
                *at = (x.clamp(body.x, body.right()), y.clamp(body.y, body.bottom()) + offset);
                let (band, kept) = (Rect::span(*from, *at), kept.clone());
                let hit = (0..self.tab().len()).filter(|&i| {
                    let r = self.target(i);
                    Rect::new(r.x, r.y + offset, r.w, r.h).meets(&band)
                });
                let picked = hit.chain(kept).collect();
                self.tab_mut().picked = picked;
                return true;
            }
            Drag::Text if held => {
                let rect = self.field_rect;
                let Files { text, renaming, path_box, searching, .. } = self;
                if let Some((_, field, r)) = renaming {
                    field.drag(text, *r, 13.0, x);
                } else if let Some(field) = path_box.as_mut().or(searching.as_mut()) {
                    field.drag(text, rect, 13.5, x);
                }
                return true;
            }
            _ => {}
        }
        let hover = self.hot_at(x, y);
        let over = if hover.is_none() { self.item_at(x, y) } else { None };
        let changed = hover != self.hover || over != self.over;
        self.hover = hover;
        self.over = over;
        changed
    }

    fn edge_scroll(&mut self, y: f32) {
        let body = self.body();
        if y < body.y + 20.0 {
            self.tab_mut().scroll.by(-14.0);
        } else if y > body.bottom() - 20.0 {
            self.tab_mut().scroll.by(14.0);
        }
    }

    fn released(&mut self, mods: Modifiers) -> bool {
        let scrolled = self.tab_mut().scroll.release() | self.side_scroll.release();
        let target = self.drop.take();
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Item { at, narrow: true, .. } => self.tab_mut().land(at, false, false),
            Drag::Carry { .. } => {
                if let Some(dir) = target {
                    self.drop_here(dir, mods.ctrl);
                }
            }
            Drag::None => return scrolled,
            _ => {}
        }
        true
    }

    fn pressed(&mut self, x: f32, y: f32, button: Button, clicks: u8, mods: Modifiers) {
        match button {
            Button::Back => return self.history(false),
            Button::Forward => return self.history(true),
            _ => {}
        }
        if let Some((_, field, r)) = self.renaming.as_mut() {
            if r.has(x, y) {
                field.press(&self.text, *r, 13.0, x, clicks, mods.shift);
                self.drag = Drag::Text;
                return;
            }
            self.finish_rename();
        }
        let hot = self.hot_at(x, y);
        if self.path_box.is_some() && hot != Some(Hot::Field) {
            self.path_box = None;
        }
        match (hot, button) {
            (Some(Hot::Field), Button::Left) => {
                let r = self.field_rect;
                if let Some(field) = self.path_box.as_mut().or(self.searching.as_mut()) {
                    field.press(&self.text, r, 13.5, x, clicks, mods.shift);
                    self.drag = Drag::Text;
                }
                return;
            }
            (Some(Hot::Act(act)), Button::Left) => return self.act(act),
            (Some(Hot::Act(Act::Go(dir))), Button::Middle) => return self.new_tab(dir, false),
            (Some(Hot::Tab(i)), Button::Left) => return self.switch(i),
            (Some(Hot::Tab(i)), Button::Middle) => return self.act(Act::CloseTab(i)),
            (Some(Hot::CancelJob(id)), Button::Left) => {
                if let Some(job) = self.jobs.iter().find(|j| j.id == id) {
                    job.progress.cancel.store(true, Relaxed);
                }
                return;
            }
            (Some(Hot::ViewMenu), Button::Left) => {
                let items = self.view_menu();
                return self.open_menu(items, x, 44.0);
            }
            (Some(Hot::PathBox), Button::Left) => {
                self.path_box = Some(Field::new(&self.tab().dir.display().to_string()));
                return;
            }
            (Some(Hot::Place(i)), _) => {
                let Some(Row::Place(place)) = self.rows.get(i).cloned() else { return };
                return match (place.target, button) {
                    (Target::Dir(dir), Button::Left) => {
                        if dir == trash_dir() {
                            let _ = fs::create_dir_all(&dir);
                        }
                        self.go(dir)
                    }
                    (Target::Dir(dir), Button::Middle) => self.new_tab(dir, false),
                    (Target::Device(device), Button::Left) => self.act(Act::Mount(device)),
                    (Target::Dir(dir), _) => {
                        let mut items = vec![Item::new(Act::Go(dir.clone()), "external", "Open", ""), Item::new(Act::GoTab(dir.clone()), "tab", "Open in new tab", "")];
                        if dir == trash_dir() {
                            items.push(Item::new(Act::EmptyTrash, "trash", "Empty Trash", "").danger());
                        }
                        if place.bookmark {
                            items.push(Item::new(Act::Bookmark(dir), "close", "Remove from sidebar", ""));
                        }
                        if let Some(device) = place.device {
                            items.push(Item::new(Act::Eject(device), "eject", "Unmount", ""));
                        }
                        self.open_menu(items, x, y)
                    }
                    _ => {}
                };
            }
            (Some(_), _) => return,
            _ => {}
        }
        if !self.body().has(x, y) {
            return;
        }
        let hit = self.item_at(x, y);
        match button {
            Button::Left => {
                if self.tab_mut().scroll.press(x, y) {
                    return;
                }
                match hit {
                    Some(i) if clicks == 2 && !mods.ctrl && !mods.shift => {
                        self.tab_mut().land(i, false, false);
                        self.open_selected();
                    }
                    Some(i) => {
                        // Pressing a selected item may start a drag, so wait before narrowing.
                        let narrow = self.tab().picked.contains(&i) && !mods.ctrl && !mods.shift;
                        if !narrow {
                            self.tab_mut().land(i, mods.ctrl, mods.shift);
                        }
                        self.drag = Drag::Item { from: (x, y), at: i, narrow };
                    }
                    None => {
                        let kept: Vec<usize> = if mods.ctrl || mods.shift { self.tab().picked.iter().copied().collect() } else { Vec::new() };
                        if kept.is_empty() {
                            self.tab_mut().clear();
                        }
                        let at = (x, y + self.tab().scroll.offset);
                        self.drag = Drag::Band { from: at, at, kept };
                    }
                }
            }
            Button::Right => {
                let items = match hit {
                    Some(i) => {
                        if !self.tab().picked.contains(&i) {
                            self.tab_mut().land(i, false, false);
                        }
                        self.item_menu()
                    }
                    None => {
                        self.tab_mut().clear();
                        self.folder_menu()
                    }
                };
                self.open_menu(items, x, y);
            }
            Button::Middle => {
                if let Some(path) = hit.and_then(|i| self.tab().get(i)).filter(|e| e.dir).map(|e| e.path.clone()) {
                    self.new_tab(path, false);
                }
            }
            _ => {}
        }
    }
}

fn card(p: &mut Sheet, w: f32, h: f32) -> Rect {
    let c = theme();
    let (pw, ph) = (p.width(), p.height());
    round_rect(p, 0.0, 0.0, pw, ph, 0.0, [0, 0, 0, 110]);
    let (w, h) = (w.min(pw - 24.0), h.min(ph - 24.0));
    let r = Rect::new(((pw - w) / 2.0).round(), ((ph - h) / 2.0).round(), w, h);
    shadow(p, r.x, r.y, r.w, r.h, 16.0, 26.0);
    r.fill(p, 16.0, alpha(c.solid, 255));
    r.outline(p, 16.0, 1.0, c.border);
    r
}

fn paint_details(p: &mut Sheet, t: &Text, d: &mut Details) {
    let c = theme();
    let extra = if d.executable.is_some() { 48.0 } else { 0.0 };
    let r = card(p, 440.0, 160.0 + d.rows.len() as f32 * 26.0 + extra);
    d.card = r;
    let name = if d.many > 1 { format!("{} items", d.many) } else { name_of(&d.path) };
    let kind = if d.path.is_dir() { Kind::Folder } else { Kind::of(&name) };
    kinds::draw_icon(p, t, &d.path, &name, kind, r.x + 18.0, r.y + 16.0, 56.0, false);
    for (i, line) in t.wrap(&name, 15.0, r.w - 110.0, 2).iter().enumerate() {
        t.bold(p, line, r.x + 88.0, r.y + 36.0 + i as f32 * 20.0, 15.0, c.text);
    }
    for (i, (label, value)) in d.rows.iter().enumerate() {
        let y = r.y + 98.0 + i as f32 * 26.0;
        t.right(p, label, r.x + 104.0, y, 12.5, c.muted);
        t.draw(p, &t.fit(value, 13.0, r.w - 140.0), r.x + 118.0, y, 13.0, c.text);
    }
    if let Some(on) = d.executable {
        t.draw(p, "Allow running as a program", r.x + 24.0, r.bottom() - 84.0, 13.0, c.text);
        toggle(p, r.right() - 64.0, r.bottom() - 95.0, on);
    }
    button(p, t, Rect::new(r.right() - 116.0, r.bottom() - 54.0, 96.0, 34.0), "Close", Style::Normal, false);
}

fn paint_open_with(p: &mut Sheet, t: &Text, o: &mut OpenWith) {
    let c = theme();
    let r = card(p, 420.0, 460.0);
    o.card = r;
    t.bold(p, &t.fit(&format!("Open “{}” with", name_of(&o.files[0])), 15.0, r.w - 40.0), r.x + 20.0, r.y + 28.0, 15.0, c.text);
    o.field.draw_boxed(p, t, Rect::new(r.x + 16.0, r.y + 48.0, r.w - 32.0, 36.0), 13.5, "Search programs", true);
    let area = Rect::new(r.x + 8.0, r.y + 94.0, r.w - 16.0, r.h - 146.0);
    let list = o.list();
    o.scroll.fit(area, list.len() as f32 * APP_ROW);
    o.rows.clear();
    for (n, &i) in list.iter().enumerate() {
        let row = Rect::new(area.x + 6.0, area.y + n as f32 * APP_ROW - o.scroll.offset, area.w - 20.0, APP_ROW);
        // Whole rows only, as there is nothing to hide half a row behind.
        if row.y < area.y - 1.0 || row.bottom() > area.bottom() + 1.0 {
            continue;
        }
        if n == o.at {
            row.fill(p, 8.0, c.selected());
        }
        t.draw(p, &t.fit(&o.apps[i].name, 13.0, row.w - 130.0), row.x + 14.0, row.mid().1, 13.0, c.text);
        if i < o.fit {
            t.right(p, "Recommended", row.right() - 12.0, row.mid().1, 11.5, c.muted);
        }
        o.rows.push((row, n));
    }
    o.scroll.draw(p);
    let ext = kinds::extension(&name_of(&o.files[0]));
    let label = if ext.is_empty() { "Always use for this kind".into() } else { format!("Always use for .{ext} files") };
    t.draw(p, &label, r.x + 24.0, r.bottom() - 26.0, 13.0, c.text);
    toggle(p, r.right() - 64.0, r.bottom() - 37.0, o.always);
}

fn paint_preview(p: &mut Sheet, t: &Text, mono: &Text, path: &Path, content: &Content) {
    let c = theme();
    let (pw, ph) = (p.width(), p.height());
    let r = card(p, pw * 0.86, ph * 0.9);
    let name = name_of(path);
    t.bold(p, &t.fit(&name, 14.0, r.w - 220.0), r.x + 20.0, r.y + 24.0, 14.0, c.text);
    t.right(p, "Space closes, Enter opens", r.right() - 20.0, r.y + 24.0, 11.5, c.muted);
    let area = Rect::new(r.x + 16.0, r.y + 46.0, r.w - 32.0, r.h - 62.0);
    match content {
        Content::Loading => t.centre(p, "Loading…", area.mid().0, area.mid().1, 14.0, c.muted, Weight::Regular),
        Content::Image(img) => {
            let scale = (area.w / img.width() as f32).min(area.h / img.height() as f32).min(1.0);
            let (w, h) = ((img.width() as f32 * scale).round(), (img.height() as f32 * scale).round());
            image_in(p, img, (area.mid().0 - w / 2.0).round(), (area.mid().1 - h / 2.0).round(), w, h, 1.0);
        }
        Content::Text(lines) => {
            area.fill(p, 10.0, c.window);
            let (px, step) = (12.5, 18.0);
            for (i, line) in lines.iter().take(((area.h - 20.0) / step) as usize).enumerate() {
                mono.paint(p, line, area.x + 14.0, area.y + 18.0 + i as f32 * step, px, c.text, Weight::Regular, (area.x, area.right() - 10.0));
            }
        }
        Content::Nothing => {
            let kind = if path.is_dir() { Kind::Folder } else { Kind::of(&name) };
            kinds::draw_icon(p, t, path, &name, kind, area.mid().0 - 64.0, area.mid().1 - 100.0, 128.0, false);
            let size = path.metadata().map(|m| human(m.len())).unwrap_or_default();
            t.centre(p, &format!("{} · {size}", kind.label()), area.mid().0, area.mid().1 + 56.0, 14.0, c.muted, Weight::Regular);
        }
    }
}
