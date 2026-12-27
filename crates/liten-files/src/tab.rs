//! One open folder: its listing, sorting, filtering and selection.

use std::{
    cmp::Ordering,
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use liten_win::widgets::Scroll;

use crate::{kinds::Kind, ops::name_of};

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    pub modified: SystemTime,
    pub kind: Kind,
    pub hidden: bool,
}

impl Entry {
    pub fn read(path: PathBuf) -> Option<Entry> {
        let own = path.symlink_metadata().ok()?;
        let link = own.is_symlink();
        // A link shows as what it points to; a broken one shows as itself.
        let meta = if link { fs::metadata(&path).unwrap_or(own) } else { own };
        let name = name_of(&path);
        Some(Entry {
            kind: if meta.is_dir() { Kind::Folder } else { Kind::of(&name) },
            dir: meta.is_dir(),
            link,
            size: meta.len(),
            modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            hidden: name.starts_with('.') || name.ends_with('~'),
            name,
            path,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Name,
    Size,
    Kind,
    Modified,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Order {
    pub by: Sort,
    pub reverse: bool,
    pub hidden: bool,
}

/// Compares names ignoring case, with runs of digits compared as numbers: "file 2" < "file 10".
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
        let mut digits = String::new();
        while let Some(c) = it.next_if(char::is_ascii_digit) {
            if c != '0' || !digits.is_empty() {
                digits.push(c);
            }
        }
        digits
    };
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (x, y) = (number(&mut a), number(&mut b));
                // Without leading zeros, a longer number is a bigger one.
                let order = x.len().cmp(&y.len()).then(x.cmp(&y));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order.is_ne() {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

pub struct Tab {
    pub dir: PathBuf,
    /// Everything in the folder, then anything a search found below it.
    all: Vec<Entry>,
    own: usize,
    shown: Vec<usize>,
    pub query: String,
    pub picked: BTreeSet<usize>,
    /// Where the keyboard is, and where a range selection started.
    pub cursor: Option<usize>,
    pub anchor: usize,
    pub scroll: Scroll,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    pub error: Option<String>,
}

impl Tab {
    pub fn new(dir: PathBuf) -> Self {
        Tab {
            dir,
            all: Vec::new(),
            own: 0,
            shown: Vec::new(),
            query: String::new(),
            picked: BTreeSet::new(),
            cursor: None,
            anchor: 0,
            scroll: Scroll::default(),
            back: Vec::new(),
            forward: Vec::new(),
            error: None,
        }
    }

    pub fn len(&self) -> usize {
        self.shown.len()
    }

    pub fn get(&self, i: usize) -> Option<&Entry> {
        self.shown.get(i).map(|&n| &self.all[n])
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.shown.iter().map(|&n| &self.all[n])
    }

    /// Reads the folder again, keeping the selection where the items still exist.
    pub fn reload(&mut self, order: Order) {
        // Before the listing is taken apart: these look items up in it.
        let picked = self.selected();
        let cursor = self.cursor.and_then(|i| self.get(i)).map(|e| e.path.clone());
        let found = self.all.split_off(self.own.min(self.all.len()));
        self.error = None;
        self.all = match read(&self.dir) {
            Ok(list) => list,
            Err(err) => {
                self.error = Some(match err.kind() {
                    io::ErrorKind::PermissionDenied => "You do not have permission to open this folder".into(),
                    io::ErrorKind::NotFound => "This folder no longer exists".into(),
                    _ => err.to_string(),
                });
                Vec::new()
            }
        };
        self.own = self.all.len();
        self.all.extend(found.into_iter().filter(|e| crate::ops::exists(&e.path)));
        self.arrange(order);
        self.pick(&picked);
        self.cursor = cursor.and_then(|c| self.iter().position(|e| e.path == c)).or(self.cursor);
    }

    /// Filters and sorts what has been read.
    pub fn arrange(&mut self, order: Order) {
        let words: Vec<String> = self.query.to_lowercase().split_whitespace().map(String::from).collect();
        let all = &self.all;
        self.shown = (0..all.len())
            .filter(|&i| {
                let name = if words.is_empty() { String::new() } else { all[i].name.to_lowercase() };
                (order.hidden || !all[i].hidden) && words.iter().all(|w| name.contains(w))
            })
            .collect();
        self.shown.sort_by(|&a, &b| {
            let (a, b) = (&all[a], &all[b]);
            let by = match order.by {
                Sort::Name => Ordering::Equal,
                Sort::Size => a.size.cmp(&b.size),
                Sort::Kind => a.kind.label().cmp(b.kind.label()).then_with(|| crate::kinds::extension(&a.name).cmp(&crate::kinds::extension(&b.name))),
                Sort::Modified => a.modified.cmp(&b.modified),
            };
            let by = by.then_with(|| natural(&a.name, &b.name));
            // Folders stay on top whichever way the rest is sorted.
            b.dir.cmp(&a.dir).then(if order.reverse { by.reverse() } else { by })
        });
        self.picked.retain(|&i| i < self.shown.len());
        self.cursor = self.cursor.filter(|&i| i < self.shown.len());
        self.anchor = self.anchor.min(self.shown.len().saturating_sub(1));
    }

    /// Changes the search text. Results from deeper folders belong to the old text, so they go.
    pub fn search(&mut self, query: &str, order: Order) {
        self.query = query.into();
        self.all.truncate(self.own);
        self.clear();
        self.scroll.offset = 0.0;
        self.arrange(order);
    }

    pub fn add_found(&mut self, found: Vec<Entry>, order: Order) {
        let picked = self.selected();
        self.all.extend(found);
        self.arrange(order);
        self.pick(&picked);
    }

    pub fn clear(&mut self) {
        self.picked.clear();
        self.cursor = None;
        self.anchor = 0;
    }

    /// Selects exactly these paths. Ones that are not listed are skipped.
    pub fn pick(&mut self, paths: &[PathBuf]) {
        let wanted: std::collections::HashSet<&PathBuf> = paths.iter().collect();
        self.picked = if wanted.is_empty() { BTreeSet::new() } else { (0..self.len()).filter(|&i| wanted.contains(&self.all[self.shown[i]].path)).collect() };
        if let Some(&first) = self.picked.first() {
            self.cursor = Some(first);
            self.anchor = first;
        }
    }

    pub fn selected(&self) -> Vec<PathBuf> {
        self.picked.iter().filter_map(|&i| self.get(i)).map(|e| e.path.clone()).collect()
    }

    /// A click or arrow key landing on `i`.
    pub fn land(&mut self, i: usize, ctrl: bool, shift: bool) {
        if shift {
            let (a, b) = (self.anchor.min(i), self.anchor.max(i));
            if !ctrl {
                self.picked.clear();
            }
            self.picked.extend(a..=b);
        } else {
            if !ctrl {
                self.picked.clear();
                self.picked.insert(i);
            } else if !self.picked.remove(&i) {
                self.picked.insert(i);
            }
            self.anchor = i;
        }
        self.cursor = Some(i);
    }
}

fn read(dir: &Path) -> io::Result<Vec<Entry>> {
    Ok(fs::read_dir(dir)?.flatten().filter_map(|e| Entry::read(e.path())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDER: Order = Order { by: Sort::Name, reverse: false, hidden: false };

    #[test]
    fn sorting_filtering_and_selection() {
        assert_eq!(natural("file 2", "File 10"), Ordering::Less);
        assert_eq!(natural("a007", "a7"), Ordering::Equal);
        assert_eq!(natural("a", "ab"), Ordering::Less);

        let dir = std::env::temp_dir().join(format!("liten-tab-{}", std::process::id()));
        fs::create_dir_all(dir.join("zoo")).unwrap();
        for name in ["b10.txt", "b2.txt", "a.png", ".hidden"] {
            fs::write(dir.join(name), name).unwrap();
        }
        let mut tab = Tab::new(dir.clone());
        tab.reload(ORDER);
        let names = |t: &Tab| t.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&tab), ["zoo", "a.png", "b2.txt", "b10.txt"]);
        tab.land(1, false, false);
        tab.land(3, false, true);
        assert_eq!(tab.picked.len(), 3);
        tab.land(2, true, false);
        assert_eq!(tab.selected(), [dir.join("a.png"), dir.join("b10.txt")]);

        // The selection follows the items when the folder changes underneath.
        fs::remove_file(dir.join("a.png")).unwrap();
        fs::write(dir.join("aa"), "").unwrap();
        tab.reload(ORDER);
        assert_eq!(tab.selected(), [dir.join("b10.txt")]);
        tab.arrange(Order { reverse: true, ..ORDER });
        assert_eq!(names(&tab), ["zoo", "b10.txt", "b2.txt", "aa"]);
        tab.search("B txt", ORDER);
        assert_eq!(names(&tab), ["b2.txt", "b10.txt"]);
        tab.add_found(vec![Entry { name: "deep b.txt".into(), ..tab.get(0).unwrap().clone() }], ORDER);
        assert_eq!(tab.len(), 3);
        tab.search("", ORDER);
        assert_eq!(tab.len(), 4);
        fs::remove_dir_all(dir).unwrap();
    }
}
