//! One open file: its text, how it is stored on disk and how it is laid out on screen.

use std::{
    fs, io,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

use liten_win::widgets::Scroll;
use unicode_width::UnicodeWidthChar;

use crate::{
    buffer::{indentation, Buffer, Pos},
    syntax::{self, Kind, Language, State},
};

const TAB: usize = 4;

pub struct Doc {
    pub path: Option<PathBuf>,
    pub text: Buffer,
    pub language: &'static Language,
    /// One step of indentation.
    pub unit: String,
    pub crlf: bool,
    bom: bool,
    time: Option<SystemTime>,
    /// The version on disk that the user chose to ignore.
    pub ignored: Option<SystemTime>,
    pub wrap: bool,
    pub scroll: Scroll,
    /// Sideways scrolling in cells, without wrapping.
    pub side: usize,
    /// The column that moving up and down tries to keep.
    pub goal: Option<usize>,
    /// What is open at the start of each line, as far as it is known.
    states: Vec<State>,
    /// The first row of each line, plus the total. Empty without wrapping.
    tops: Vec<usize>,
    laid: (u64, usize, bool),
}

/// How many cells a character takes up when it starts at `cell`.
pub fn width(c: char, cell: usize) -> usize {
    match c {
        '\t' => TAB - cell % TAB,
        ' '..='~' => 1,
        c => c.width().unwrap_or(1),
    }
}

/// Where the rows of a wrapped line start, as (character, cell). The first is always (0, 0).
fn breaks(line: &str, columns: usize) -> Vec<(usize, usize)> {
    let mut rows = vec![(0, 0)];
    if line.len() <= columns && !line.contains('\t') {
        return rows;
    }
    let (mut cell, mut start, mut space, mut inked) = (0, 0, None, false);
    for (i, c) in line.chars().enumerate() {
        let w = width(c, cell);
        if cell + w - start > columns && i > 0 {
            // After the last space if there was one, or else in the middle of the word.
            let at: (usize, usize) = space.take().unwrap_or((i, cell));
            rows.push(at);
            start = at.1;
        }
        cell += w;
        // Breaking after the indentation would leave a row with nothing in it.
        if c.is_whitespace() || c == '-' {
            space = Some((i + 1, cell)).filter(|_| inked);
        } else {
            inked = true;
        }
    }
    rows
}

impl Doc {
    pub fn new() -> Self {
        Self::with(None, "")
    }

    fn with(path: Option<PathBuf>, raw: &str) -> Self {
        let bom = raw.starts_with('\u{feff}');
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        // Only when every line ends that way, or saving would change the others.
        let crlf = raw.contains("\r\n") && raw.matches('\n').count() == raw.matches("\r\n").count();
        let text = if crlf { Buffer::new(&raw.replace("\r\n", "\n")) } else { Buffer::new(raw) };
        let language = syntax::of(path.as_deref(), &text.lines[0]);
        Self {
            unit: indentation(&text.lines),
            time: path.as_deref().and_then(modified),
            language,
            path,
            crlf,
            bom,
            ignored: None,
            wrap: language.prose(),
            text,
            scroll: Scroll::default(),
            side: 0,
            goal: None,
            states: Vec::new(),
            tops: Vec::new(),
            laid: (u64::MAX, 0, false),
        }
    }

    /// Opens a file, or starts a new one with that name.
    pub fn open(path: &Path) -> Result<Self, String> {
        let name = path.file_name().map_or(path.display().to_string(), |n| n.to_string_lossy().into_owned());
        if path.is_dir() {
            return Err(format!("{name} is a folder"));
        }
        if path.metadata().is_ok_and(|m| m.len() > 64 << 20) {
            return Err(format!("{name} is too big to edit"));
        }
        let path = std::path::absolute(path).unwrap_or(path.into());
        match fs::read(&path) {
            // Refuse rather than risk overwriting something that is not text.
            Ok(bytes) if bytes.contains(&0) => Err(format!("{name} is not a text file")),
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => Ok(Self::with(Some(path), &text)),
                Err(_) => Err(format!("{name} is not UTF-8 text")),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::with(Some(path), "")),
            Err(err) => Err(format!("Cannot open {name}: {err}")),
        }
    }

    pub fn name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_name()).map_or("Untitled".into(), |n| n.to_string_lossy().into_owned())
    }

    /// A new tab nobody has typed in.
    pub fn blank(&self) -> bool {
        self.path.is_none() && !self.text.changed()
    }

    pub fn save(&mut self) -> io::Result<()> {
        let path = self.path.clone().ok_or(io::ErrorKind::InvalidInput)?;
        let mut text = self.text.text();
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        if self.bom {
            text.insert(0, '\u{feff}');
        }
        write(&path, text.as_bytes())?;
        self.time = modified(&path);
        self.ignored = None;
        self.text.mark_saved();
        self.language = syntax::of(Some(&path), &self.text.lines[0]);
        self.states.clear();
        Ok(())
    }

    /// Whether something else wrote the file since we last read or saved it.
    pub fn stale(&self) -> bool {
        let now = self.path.as_deref().and_then(modified);
        now.is_some() && now != self.time && now != self.ignored
    }

    pub fn ignore(&mut self) {
        self.ignored = self.path.as_deref().and_then(modified);
    }

    /// Reads the file again, keeping the place. It can be undone like any edit.
    pub fn reload(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else { return Ok(()) };
        let fresh = Self::open(&path)?;
        let (cursor, end) = (self.text.cursor, self.text.end());
        self.text.replace((0, 0), end, &fresh.text.text());
        self.text.settle(cursor, cursor);
        self.text.mark_saved();
        (self.time, self.crlf, self.bom) = (fresh.time, fresh.crlf, fresh.bom);
        Ok(())
    }

    /// Works out where lines wrap. Call before using any of the functions below.
    pub fn lay(&mut self, columns: usize) {
        if !self.wrap {
            self.tops.clear();
            self.laid = (u64::MAX, 0, false);
            return;
        }
        let key = (self.text.version, columns, true);
        if self.laid == key {
            return;
        }
        self.laid = key;
        self.tops.clear();
        let mut row = 0;
        for line in &self.text.lines {
            self.tops.push(row);
            row += breaks(line, columns).len();
        }
        self.tops.push(row);
    }

    pub fn rows(&self) -> usize {
        self.tops.last().copied().unwrap_or(self.text.lines.len())
    }

    /// The rows of a line as (character, cell).
    pub fn row_starts(&self, line: usize) -> Vec<(usize, usize)> {
        if self.wrap { breaks(&self.text.lines[line], self.laid.1) } else { vec![(0, 0)] }
    }

    pub fn first_row(&self, line: usize) -> usize {
        self.tops.get(line).copied().unwrap_or(line)
    }

    pub fn line_at(&self, row: usize) -> usize {
        if self.tops.is_empty() {
            return row.min(self.text.lines.len() - 1);
        }
        (self.tops.partition_point(|&t| t <= row).max(1) - 1).min(self.text.lines.len() - 1)
    }

    /// The row and cell of a position.
    pub fn place(&self, (l, c): Pos) -> (usize, usize) {
        let starts = self.row_starts(l);
        let k = starts.iter().rposition(|s| s.0 <= c).unwrap_or(0);
        let mut cell = 0;
        for ch in self.text.lines[l].chars().take(c) {
            cell += width(ch, cell);
        }
        (self.first_row(l) + k, cell - starts[k].1)
    }

    /// The position nearest to `cell` (which may be fractional) in a row.
    pub fn position(&self, row: usize, cell: f32) -> Pos {
        let l = self.line_at(row);
        let starts = self.row_starts(l);
        let k = row.saturating_sub(self.first_row(l)).min(starts.len() - 1);
        let (from, base) = starts[k];
        let last = starts.get(k + 1).map(|s| s.0 - 1);
        let mut at = base;
        let mut column = from;
        for ch in self.text.lines[l].chars().skip(from) {
            let w = width(ch, at);
            if cell < (at - base) as f32 + w as f32 / 2.0 || Some(column) == last {
                break;
            }
            at += w;
            column += 1;
        }
        (l, column)
    }

    /// Moves the cursor up or down by rows, returning to the same column after short lines.
    pub fn step(&mut self, by: isize, extend: bool) {
        let (row, cell) = self.place(self.text.cursor);
        let goal = *self.goal.get_or_insert(cell);
        let to = row.saturating_add_signed(by);
        let pos = if by < 0 && row == 0 {
            (0, 0)
        } else if to >= self.rows() && row + 1 >= self.rows() {
            self.text.end()
        } else {
            self.position(to.min(self.rows() - 1), goal as f32)
        };
        self.text.go(pos, extend);
    }

    /// The colours of a line's characters.
    pub fn kinds(&mut self, line: usize) -> Vec<Kind> {
        let touched = std::mem::replace(&mut self.text.touched, usize::MAX);
        // The state at the start of the touched line itself is still right.
        self.states.truncate(touched.saturating_add(1));
        if self.states.is_empty() {
            self.states.push(State::Open);
        }
        while self.states.len() <= line {
            let i = self.states.len() - 1;
            let next = self.language.line(&self.text.lines[i], self.states[i]).1;
            self.states.push(next);
        }
        self.language.line(&self.text.lines[line], self.states[line]).0
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

/// Replaces a file in one step, so that a crash or a full disk cannot leave half of it.
fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    // Follow links, or the link would be replaced by a file.
    let path = path.canonicalize().unwrap_or(path.into());
    let old = path.metadata().ok();
    let me = own_uid();
    // A new file would lose the owner and the other names, so write into the old one then.
    let simple = old.as_ref().is_none_or(|m| m.nlink() == 1 && Some(m.uid()) == me && m.is_file());
    if simple {
        let folder = path.parent().unwrap_or(Path::new("."));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let temporary = folder.join(format!(".{name}.{}.tmp", std::process::id()));
        let done = (|| {
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
            file.write_all(data)?;
            if let Some(old) = &old {
                file.set_permissions(fs::Permissions::from_mode(old.mode() & 0o7777))?;
            }
            file.sync_all()?;
            fs::rename(&temporary, &path)
        })();
        match done {
            Ok(()) => return Ok(()),
            Err(err) => {
                let _ = fs::remove_file(&temporary);
                // The folder may be closed to us although the file is not.
                if err.kind() != io::ErrorKind::PermissionDenied || old.is_none() {
                    return Err(err);
                }
            }
        }
    }
    fs::write(&path, data)
}

/// Our user id, read from the owner of our own process folder.
fn own_uid() -> Option<u32> {
    fs::metadata("/proc/self").ok().map(|m| m.uid())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_and_positions_agree() {
        let mut d = Doc::with(None, "aaa bbb ccc\n\tx日本\n\nabcdefghijkl");
        d.wrap = true;
        d.lay(8);
        assert_eq!(d.row_starts(0), [(0, 0), (8, 8)]);
        assert_eq!(d.row_starts(3), [(0, 0), (8, 8)]);
        for l in 0..d.text.lines.len() {
            for c in 0..=d.text.length(l) {
                let (row, cell) = d.place((l, c));
                assert_eq!(d.position(row, cell as f32), (l, c));
            }
        }
        assert_eq!(d.place((1, 1)), (2, 4));
        d.text.go((0, 10), false);
        d.step(1, false);
        assert_eq!(d.text.cursor, (1, 1));
        d.step(3, false);
        assert_eq!(d.goal, Some(2));
        assert_eq!(d.text.cursor, (3, 2));
    }

    #[test]
    fn saving_keeps_what_the_file_was_like() {
        let dir = std::env::temp_dir().join(format!("liten-edit-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, link) = (dir.join("a.sh"), dir.join("link"));
        fs::write(&file, "\u{feff}one\r\ntwo\r\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let mut d = Doc::open(&link).unwrap();
        d.text.go((1, 3), false);
        d.text.insert("!");
        d.save().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "\u{feff}one\r\ntwo!\r\n");
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o750);
        assert!(link.is_symlink() && !d.text.changed() && !d.stale());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);

        // Another program writes to it.
        fs::write(&file, "new").unwrap();
        fs::File::open(&file).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        assert!(d.stale());
        d.reload().unwrap();
        assert_eq!((d.text.text().as_str(), d.stale(), d.text.changed()), ("new", false, false));
        fs::write(&file, b"a\0b").unwrap();
        assert!(Doc::open(&file).is_err());
        assert!(Doc::open(&dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn colours_follow_edits_further_up() {
        let mut d = Doc::with(Some("a.c".into()), "int a;\nint b;\nint c;");
        assert_eq!(d.kinds(2)[0], Kind::Keyword);
        d.text.go((0, 0), false);
        d.text.insert("/*");
        assert_eq!(d.kinds(2)[0], Kind::Comment);
        d.text.step_back();
        assert_eq!(d.kinds(2)[0], Kind::Keyword);
    }
}
