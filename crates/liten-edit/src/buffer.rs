//! The text being edited: lines, cursor, selection and history. Nothing here draws.

use liten_win::widgets::{jump, word_at};

/// Line and character (not byte) position.
pub type Pos = (usize, usize);

struct Change {
    at: Pos,
    old: String,
    new: String,
    before: (Pos, Pos),
    after: (Pos, Pos),
    /// Undone together with the change before it.
    joined: bool,
    typing: bool,
}

#[derive(Default)]
pub struct Buffer {
    pub lines: Vec<String>,
    pub cursor: Pos,
    /// The other end of the selection; equal to the cursor when nothing is selected.
    pub anchor: Pos,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// How many changes the file on disk has.
    saved: Option<usize>,
    /// Counts edits, for whatever is worked out from the text.
    pub version: u64,
    /// The first line that changed since this was last taken.
    pub touched: usize,
    join: bool,
}

pub fn byte(line: &str, column: usize) -> usize {
    if line.is_ascii() {
        return column.min(line.len());
    }
    line.char_indices().nth(column).map_or(line.len(), |(i, _)| i)
}

fn count(line: &str) -> usize {
    if line.is_ascii() { line.len() } else { line.chars().count() }
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        Self { lines: text.split('\n').map(String::from).collect(), saved: Some(0), ..Self::default() }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn length(&self, line: usize) -> usize {
        count(&self.lines[line])
    }

    pub fn end(&self) -> Pos {
        (self.lines.len() - 1, self.length(self.lines.len() - 1))
    }

    pub fn clamp(&self, (l, c): Pos) -> Pos {
        let l = l.min(self.lines.len() - 1);
        (l, c.min(self.length(l)))
    }

    pub fn changed(&self) -> bool {
        self.saved != Some(self.undo.len())
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.undo.len());
    }

    pub fn selection(&self) -> (Pos, Pos) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    pub fn picked(&self) -> bool {
        self.cursor != self.anchor
    }

    pub fn slice(&self, from: Pos, to: Pos) -> String {
        let part = |l: usize, a: usize, b: usize| {
            let line = &self.lines[l];
            &line[byte(line, a)..byte(line, b)]
        };
        if from.0 == to.0 {
            return part(from.0, from.1, to.1).to_string();
        }
        let mut out = part(from.0, from.1, usize::MAX).to_string();
        for line in &self.lines[from.0 + 1..to.0] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(part(to.0, 0, to.1));
        out
    }

    pub fn selected(&self) -> String {
        let (from, to) = self.selection();
        self.slice(from, to)
    }

    /// Swaps the text between two positions without recording it. Returns where the new text ends.
    fn swap(&mut self, from: Pos, to: Pos, text: &str) -> Pos {
        let tail = {
            let last = &self.lines[to.0];
            last[byte(last, to.1)..].to_string()
        };
        let keep = byte(&self.lines[from.0], from.1);
        self.lines[from.0].truncate(keep);
        let mut parts = text.split('\n');
        self.lines[from.0].push_str(parts.next().unwrap_or(""));
        let added: Vec<String> = parts.map(String::from).collect();
        let end = from.0 + added.len();
        self.lines.splice(from.0 + 1..=to.0, added);
        let end = (end, self.length(end));
        self.lines[end.0].push_str(&tail);
        self.version += 1;
        self.touched = self.touched.min(from.0);
        end
    }

    /// Swaps the text between two positions, puts the cursor after it and remembers all that.
    pub fn replace(&mut self, from: Pos, to: Pos, text: &str) {
        self.change(from, to, text, false);
    }

    fn change(&mut self, from: Pos, to: Pos, text: &str, typing: bool) {
        if from == to && text.is_empty() {
            return;
        }
        let old = self.slice(from, to);
        let before = (self.cursor, self.anchor);
        let end = self.swap(from, to, text);
        self.cursor = end;
        self.anchor = end;
        self.redo.clear();
        if self.saved.is_some_and(|s| s > self.undo.len()) {
            self.saved = None;
        }
        // Letters typed one after another are undone a word at a time.
        let fresh = self.saved != Some(self.undo.len());
        if let Some(last) = self.undo.last_mut().filter(|l| typing && fresh && l.typing && !self.join) {
            let follows = old.is_empty() && last.old.is_empty() && last.after.0 == from && !text.contains('\n');
            let new_word = last.new.ends_with(char::is_whitespace) && !text.starts_with(char::is_whitespace);
            if follows && !new_word {
                last.new.push_str(text);
                last.after = (end, end);
                return;
            }
            // The same for holding Backspace.
            if text.is_empty() && last.new.is_empty() && to == last.at && old != "\n" {
                last.old.insert_str(0, &old);
                last.at = from;
                last.after = (end, end);
                return;
            }
        }
        self.undo.push(Change { at: from, old, new: text.into(), before, after: (end, end), joined: self.join, typing });
        if self.undo.len() > 5000 {
            self.undo.drain(..1000);
            self.saved = self.saved.and_then(|s| s.checked_sub(1000));
        }
    }

    /// Runs several edits that are undone as one.
    pub fn together(&mut self, edits: impl FnOnce(&mut Self)) {
        let before = self.undo.len();
        edits(self);
        for change in self.undo.iter_mut().skip(before + 1) {
            change.joined = true;
        }
        for change in self.undo.iter_mut().skip(before) {
            change.typing = false;
        }
    }

    /// Records where the selection ends up after a group of edits, so that redo restores it.
    pub fn settle(&mut self, cursor: Pos, anchor: Pos) {
        self.cursor = self.clamp(cursor);
        self.anchor = self.clamp(anchor);
        if let Some(last) = self.undo.last_mut() {
            last.after = (self.cursor, self.anchor);
        }
    }

    pub fn step_back(&mut self) -> bool {
        let mut any = false;
        while let Some(change) = self.undo.pop() {
            let end = after(change.at, &change.new);
            self.swap(change.at, end, &change.old);
            (self.cursor, self.anchor) = change.before;
            let more = change.joined;
            self.redo.push(change);
            any = true;
            if !more {
                break;
            }
        }
        any
    }

    pub fn step_forward(&mut self) -> bool {
        let mut any = false;
        while let Some(change) = self.redo.pop() {
            let end = after(change.at, &change.old);
            self.swap(change.at, end, &change.new);
            (self.cursor, self.anchor) = change.after;
            self.undo.push(change);
            any = true;
            if !self.redo.last().is_some_and(|c| c.joined) {
                break;
            }
        }
        any
    }

    /// Replaces the selection.
    pub fn insert(&mut self, text: &str) {
        let (from, to) = self.selection();
        self.change(from, to, text, from == to && text.chars().count() == 1 && text != "\n");
    }

    /// Starts a new line with the same indentation, and one more after an opening bracket.
    pub fn newline(&mut self, unit: &str) {
        let (from, _) = self.selection();
        let line = &self.lines[from.0];
        let before = &line[..byte(line, from.1)];
        let mut indent: String = before.chars().take_while(|c| c.is_whitespace()).collect();
        let next = line[byte(line, from.1)..].chars().next();
        let opens = before.trim_end().ends_with(['{', '[', '(', ':']) && !before.trim().is_empty();
        let deeper = opens && !(before.trim_end().ends_with(':') && next.is_some());
        if deeper && matches!(next, Some('}' | ']' | ')')) {
            // The closing bracket goes on a line of its own.
            let inner = format!("\n{indent}{unit}");
            self.insert(&format!("{inner}\n{indent}"));
            let at = (from.0 + 1, count(&inner) - 1);
            self.settle(at, at);
            return;
        }
        if deeper {
            indent.push_str(unit);
        }
        self.insert(&format!("\n{indent}"));
    }

    pub fn delete(&mut self, forward: bool, word: bool) {
        if self.picked() {
            return self.insert("");
        }
        let at = self.cursor;
        let to = self.moved(at, forward, word);
        self.change(at.min(to), at.max(to), "", true);
    }

    /// The position one character or word away.
    pub fn moved(&self, (l, c): Pos, forward: bool, word: bool) -> Pos {
        if forward {
            if c >= self.length(l) {
                return if l + 1 < self.lines.len() { (l + 1, 0) } else { (l, c) };
            }
        } else if c == 0 {
            return if l > 0 { (l - 1, self.length(l - 1)) } else { (l, c) };
        }
        if word {
            let chars: Vec<char> = self.lines[l].chars().collect();
            return (l, jump(&chars, c, forward));
        }
        (l, if forward { c + 1 } else { c - 1 })
    }

    pub fn go(&mut self, to: Pos, extend: bool) {
        self.cursor = self.clamp(to);
        if !extend {
            self.anchor = self.cursor;
        }
    }

    pub fn word(&self, (l, c): Pos) -> (Pos, Pos) {
        let chars: Vec<char> = self.lines[l].chars().collect();
        let (a, b) = word_at(&chars, c);
        ((l, a), (l, b))
    }

    /// The lines touched by the selection. One that only just reaches into a line leaves it out.
    pub fn span(&self) -> (usize, usize) {
        let (from, to) = self.selection();
        (from.0, if to.1 == 0 && to.0 > from.0 { to.0 - 1 } else { to.0 })
    }

    /// Edits the start of each selected line with `edit`, which says how many characters to
    /// remove at which column and what to put there.
    fn each_line(&mut self, edit: impl Fn(&str) -> Option<(usize, usize, String)>) {
        let (cursor, anchor) = (self.cursor, self.anchor);
        let (first, last) = self.span();
        let mut moves = Vec::new();
        self.together(|b| {
            for l in first..=last {
                if let Some((at, remove, add)) = edit(&b.lines[l]) {
                    b.change((l, at), (l, at + remove), &add, false);
                    moves.push((l, at, remove, count(&add)));
                }
            }
        });
        let shift = |(l, c): Pos| match moves.iter().find(|m| m.0 == l) {
            Some(&(_, at, remove, add)) if c > at || (c == at && remove == 0 && c > 0) => (l, (c.max(at + remove) - remove + add).max(at)),
            _ => (l, c),
        };
        self.settle(shift(cursor), shift(anchor));
    }

    pub fn indent(&mut self, unit: &str) {
        self.each_line(|line| (!line.is_empty()).then(|| (0, 0, unit.to_string())));
    }

    pub fn unindent(&mut self, width: usize) {
        self.each_line(|line| {
            let n = if line.starts_with('\t') { 1 } else { line.chars().take(width).take_while(|c| *c == ' ').count() };
            (n > 0).then(|| (0, n, String::new()))
        });
    }

    /// Comments the selected lines out, or back in when all of them are.
    pub fn comment(&mut self, mark: &str) {
        let (first, last) = self.span();
        let lines: Vec<&String> = self.lines[first..=last].iter().filter(|l| !l.trim().is_empty()).collect();
        let all = !lines.is_empty() && lines.iter().all(|l| l.trim_start().starts_with(mark));
        let depth = lines.iter().map(|l| l.chars().take_while(|c| c.is_whitespace()).count()).min().unwrap_or(0);
        let (mark, size) = (mark.to_string(), count(mark));
        self.each_line(move |line| {
            if line.trim().is_empty() {
                return None;
            }
            if all {
                let at = line.chars().take_while(|c| c.is_whitespace()).count();
                let space = line.trim_start()[mark.len()..].starts_with(' ') as usize;
                return Some((at, size + space, String::new()));
            }
            Some((depth, 0, format!("{mark} ")))
        });
    }

    pub fn duplicate(&mut self) {
        let (cursor, anchor) = (self.cursor, self.anchor);
        if self.picked() && self.cursor.0 == self.anchor.0 {
            let (_, to) = self.selection();
            let text = self.selected();
            self.replace(to, to, &text);
            let end = self.cursor;
            return self.settle(end, to);
        }
        let (first, last) = self.span();
        let text = format!("\n{}", self.lines[first..=last].join("\n"));
        let end = (last, self.length(last));
        self.replace(end, end, &text);
        let down = last - first + 1;
        self.settle((cursor.0 + down, cursor.1), (anchor.0 + down, anchor.1));
    }

    pub fn delete_lines(&mut self) {
        let (first, last) = self.span();
        let column = self.cursor.1;
        if last + 1 < self.lines.len() {
            self.replace((first, 0), (last + 1, 0), "");
        } else if first > 0 {
            self.replace((first - 1, self.length(first - 1)), (last, self.length(last)), "");
        } else {
            self.replace((0, 0), (last, self.length(last)), "");
        }
        let at = (first, column);
        self.settle(at, at);
    }

    pub fn move_lines(&mut self, down: bool) {
        let (cursor, anchor) = (self.cursor, self.anchor);
        let (first, last) = self.span();
        if (down && last + 1 >= self.lines.len()) || (!down && first == 0) {
            return;
        }
        let block = self.lines[first..=last].join("\n");
        let (top, bottom, text) = if down {
            (first, last + 1, format!("{}\n{block}", self.lines[last + 1]))
        } else {
            (first - 1, last, format!("{block}\n{}", self.lines[first - 1]))
        };
        self.replace((top, 0), (bottom, self.length(bottom)), &text);
        let shift = |(l, c): Pos| (if down { l + 1 } else { l - 1 }, c);
        self.settle(shift(cursor), shift(anchor));
    }

    /// The bracket belonging to the one next to the cursor.
    pub fn partner(&self) -> Option<(Pos, Pos)> {
        let (l, c) = self.cursor;
        let chars: Vec<char> = self.lines[l].chars().collect();
        let (at, open) = [c.checked_sub(1), Some(c)].into_iter().flatten().find_map(|i| {
            let c = *chars.get(i)?;
            "([{".contains(c).then_some((i, true)).or(")]}".contains(c).then_some((i, false)))
        })?;
        let same = chars[at];
        let other = "()[]{}".chars().nth("()[]{}".find(same)? ^ 1)?;
        let mut depth = 0;
        let mut check = |ch: char| {
            depth += (ch == same) as i32 - (ch == other) as i32;
            depth == 0
        };
        // Not worth searching a huge file for on every key press.
        if open {
            for line in l..self.lines.len().min(l + 2000) {
                for (i, ch) in self.lines[line].chars().enumerate().skip(if line == l { at } else { 0 }) {
                    if check(ch) {
                        return Some(((l, at), (line, i)));
                    }
                }
            }
        } else {
            for line in (l.saturating_sub(2000)..=l).rev() {
                let chars: Vec<char> = self.lines[line].chars().collect();
                let end = if line == l { at + 1 } else { chars.len() };
                for i in (0..end).rev() {
                    if check(chars[i]) {
                        return Some(((l, at), (line, i)));
                    }
                }
            }
        }
        None
    }

    /// Every place `needle` is found, within single lines.
    pub fn find(&self, needle: &str, exact: bool) -> Vec<(Pos, Pos)> {
        let fold = |c: char| if exact { c } else { c.to_lowercase().next().unwrap_or(c) };
        let needle: Vec<char> = needle.chars().map(fold).collect();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut chars = Vec::new();
        for (l, line) in self.lines.iter().enumerate() {
            chars.clear();
            chars.extend(line.chars().map(fold));
            let mut at = 0;
            while at + needle.len() <= chars.len() {
                if chars[at..at + needle.len()] == needle[..] {
                    found.push(((l, at), (l, at + needle.len())));
                    at += needle.len();
                } else {
                    at += 1;
                }
            }
        }
        found
    }
}

/// Where `text` ends if it starts at `at`.
fn after(at: Pos, text: &str) -> Pos {
    match text.rfind('\n') {
        Some(i) => (at.0 + text.matches('\n').count(), count(&text[i + 1..])),
        None => (at.0, at.1 + count(text)),
    }
}

/// What one step of indentation looks like in this text: a tab or some spaces.
pub fn indentation(lines: &[String]) -> String {
    let mut spaces = [0usize; 9];
    let mut last = 0;
    let mut tabs = 0usize;
    for line in lines.iter().take(2000).filter(|l| !l.trim().is_empty()) {
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let n = line.len() - line.trim_start_matches(' ').len();
        if n > last && n - last <= 8 {
            spaces[n - last] += 1;
        }
        last = n;
    }
    let best = (2..=8).max_by_key(|&n| (spaces[n], n == 4)).unwrap_or(4);
    if tabs > spaces.iter().sum::<usize>() { "\t".into() } else { " ".repeat(if spaces[best] > 0 { best } else { 4 }) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(b: &mut Buffer, text: &str) {
        text.chars().for_each(|c| b.insert(&c.to_string()));
    }

    #[test]
    fn typing_is_undone_by_the_word() {
        let mut b = Buffer::new("");
        typed(&mut b, "héllo big world");
        assert!(b.changed());
        b.step_back();
        assert_eq!(b.text(), "héllo big ");
        b.step_back();
        b.step_back();
        assert_eq!(b.text(), "");
        assert!(!b.changed());
        while b.step_forward() {}
        assert_eq!((b.text().as_str(), b.cursor), ("héllo big world", (0, 15)));
        b.mark_saved();
        typed(&mut b, "s");
        assert!(b.changed());
        b.step_back();
        assert!(!b.changed());
    }

    #[test]
    fn history_survives_a_random_session() {
        // A cheap generator, so that a failure can be repeated.
        let mut seed = 7u32;
        let mut roll = move |n: usize| {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        let start = "fn main() {\n    let añadir = 1;\n\n\tprintln!(\"→ x\");\n}\n";
        let mut b = Buffer::new(start);
        let mut seen = vec![start.to_string()];
        for _ in 0..600 {
            let at = b.clamp((roll(b.lines.len()), roll(20)));
            b.go(at, roll(3) == 0);
            let before = b.version;
            match roll(11) {
                0 => b.newline("    "),
                1 => b.delete(roll(2) == 0, roll(2) == 0),
                2 => b.indent("  "),
                3 => b.unindent(4),
                4 => b.comment("//"),
                5 => b.duplicate(),
                6 => b.delete_lines(),
                7 => b.move_lines(roll(2) == 0),
                8 => b.insert("ü\nlong\n→"),
                _ => b.insert("ab"),
            }
            assert_eq!((b.cursor, b.anchor), (b.clamp(b.cursor), b.clamp(b.anchor)));
            if b.version != before {
                seen.push(b.text());
            }
        }
        let end = b.text();
        while b.step_back() {
            assert!(seen.contains(&b.text()));
        }
        assert_eq!(b.text(), start);
        while b.step_forward() {}
        assert_eq!(b.text(), end);
    }

    #[test]
    fn lines_are_moved_commented_and_indented() {
        let mut b = Buffer::new("a\n  b\nc");
        b.go((0, 0), false);
        b.go((1, 3), true);
        b.comment("//");
        assert_eq!(b.text(), "// a\n//   b\nc");
        b.comment("//");
        assert_eq!(b.text(), "a\n  b\nc");
        b.move_lines(true);
        assert_eq!(b.text(), "c\na\n  b");
        b.indent("\t");
        assert_eq!(b.text(), "c\n\ta\n\t  b");
        b.unindent(4);
        assert_eq!(b.text(), "c\na\n  b");
        b.go((0, 0), false);
        b.delete_lines();
        assert_eq!(b.text(), "a\n  b");
    }

    #[test]
    fn new_lines_keep_and_deepen_the_indentation() {
        let mut b = Buffer::new("  if x {}");
        b.go((0, 8), false);
        b.newline("  ");
        assert_eq!((b.text().as_str(), b.cursor), ("  if x {\n    \n  }", (1, 4)));
        let mut b = Buffer::new("\tplain");
        b.go((0, 6), false);
        b.newline("\t");
        assert_eq!(b.text(), "\tplain\n\t");
    }

    #[test]
    fn brackets_searches_and_indentation() {
        let mut b = Buffer::new("f(a[1], (b)\n) Ab aB");
        b.go((0, 1), false);
        assert_eq!(b.partner(), Some(((0, 1), (1, 0))));
        b.go((1, 1), false);
        assert_eq!(b.partner(), Some(((1, 0), (0, 1))));
        assert_eq!(b.find("ab", false).len(), 2);
        assert_eq!(b.find("Ab", true), [((1, 2), (1, 4))]);
        let lines = |t: &str| t.split('\n').map(String::from).collect::<Vec<_>>();
        assert_eq!(indentation(&lines("a\n  b\n    c\n  d")), "  ");
        assert_eq!(indentation(&lines("a\n\tb\n\tc")), "\t");
        assert_eq!(indentation(&lines("a")), "    ");
    }
}
