//! Enough of a lexer to colour common languages. It works a line at a time and carries over
//! whether a comment or string is still open.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Plain,
    Keyword,
    Type,
    Text,
    Number,
    Comment,
    Call,
    Key,
    Added,
    Removed,
}

/// What is still open at the end of a line: nothing, a block comment, or the string with
/// this number in the language's list.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum State {
    #[default]
    Open,
    Comment,
    Within(u8),
}

pub struct Language {
    pub name: &'static str,
    files: &'static [&'static str],
    /// What starts a comment that ends with the line.
    pub comment: &'static str,
    block: Option<(&'static str, &'static str)>,
    /// Quotes around strings; the first `multi` of them may go on over several lines.
    quotes: &'static [&'static str],
    multi: usize,
    words: &'static str,
}

const C_WORDS: &str = "auto break case char const continue default do double else enum extern float for goto if inline int long register restrict return short signed sizeof static struct switch typedef union unsigned void volatile while bool true false nullptr class namespace template typename public private protected virtual override final new delete this using try catch throw constexpr noexcept operator friend explicit mutable static_cast dynamic_cast concept requires co_await co_return co_yield import module NULL";
const JS_WORDS: &str = "async await break case catch class const continue debugger default delete do else enum export extends false finally for from function get if implements import in instanceof interface let new null of private protected public readonly return set static super switch this throw true try type typeof undefined var void while with yield as namespace declare abstract string number boolean any unknown never keyof";
const RUST_WORDS: &str = "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while union bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize";
const PY_WORDS: &str = "False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield match case self int str float bool list dict set tuple print";
const SH_WORDS: &str = "if then else elif fi for while until do done case esac in function return local export readonly declare unset shift break continue exit set source alias eval exec trap select time echo cd test true false";
const SQL_WORDS: &str = "select from where insert into values update set delete create table drop alter add index view join left right inner outer full on group by order having limit offset union all distinct as and or not null is in like between exists case when then else end primary key foreign references default unique check begin commit rollback with returning asc desc integer text varchar boolean timestamp SELECT FROM WHERE INSERT INTO VALUES UPDATE SET DELETE CREATE TABLE DROP ALTER ADD INDEX VIEW JOIN LEFT RIGHT INNER OUTER FULL ON GROUP BY ORDER HAVING LIMIT OFFSET UNION ALL DISTINCT AS AND OR NOT NULL IS IN LIKE BETWEEN EXISTS CASE WHEN THEN ELSE END PRIMARY KEY FOREIGN REFERENCES DEFAULT UNIQUE CHECK BEGIN COMMIT ROLLBACK WITH RETURNING ASC DESC INTEGER TEXT VARCHAR BOOLEAN TIMESTAMP";
const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));

const fn lang(name: &'static str, files: &'static [&'static str], comment: &'static str, block: Option<(&'static str, &'static str)>, quotes: &'static [&'static str], multi: usize, words: &'static str) -> Language {
    Language { name, files, comment, block, quotes, multi, words }
}

pub static PLAIN: Language = lang("Plain text", &["txt", "text", "log"], "", None, &[], 0, "");

static LANGUAGES: &[Language] = &[
    lang("Rust", &["rs"], "//", C_BLOCK, &["\""], 1, RUST_WORDS),
    lang("C", &["c", "h"], "//", C_BLOCK, &["\"", "'"], 0, C_WORDS),
    lang("C++", &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "ino"], "//", C_BLOCK, &["\"", "'"], 0, C_WORDS),
    lang("JavaScript", &["js", "jsx", "mjs", "cjs"], "//", C_BLOCK, &["`", "\"", "'"], 1, JS_WORDS),
    lang("TypeScript", &["ts", "tsx", "mts"], "//", C_BLOCK, &["`", "\"", "'"], 1, JS_WORDS),
    lang("Python", &["py", "pyi", "pyw", "SConstruct"], "#", None, &["\"\"\"", "'''", "\"", "'"], 2, PY_WORDS),
    lang("Shell", &["sh", "bash", "zsh", "fish", ".bashrc", ".zshrc", ".profile", ".bash_profile", "PKGBUILD"], "#", None, &["\"", "'", "`"], 2, SH_WORDS),
    lang("Go", &["go"], "//", C_BLOCK, &["`", "\"", "'"], 1, "break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var true false nil iota bool byte error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 any make len cap append panic recover"),
    lang("Java", &["java"], "//", C_BLOCK, &["\"\"\"", "\"", "'"], 1, "abstract assert boolean break byte case catch char class const continue default do double else enum extends final finally float for if implements import instanceof int interface long native new null package private protected public record return sealed short static super switch synchronized this throw throws transient true false try var void volatile while yield"),
    lang("Kotlin", &["kt", "kts"], "//", C_BLOCK, &["\"\"\"", "\"", "'"], 1, "as break class continue do else false for fun if in interface is null object package return super this throw true try typealias val var when while by catch constructor finally import init abstract companion data enum inline internal lateinit open override private protected public sealed suspend"),
    lang("C#", &["cs"], "//", C_BLOCK, &["\"", "'"], 0, "abstract as async await base bool break byte case catch char class const continue decimal default delegate do double else enum event false finally float for foreach get if in int interface internal is lock long namespace new null object out override private protected public readonly record ref return sealed set short static string struct switch this throw true try typeof uint ulong using var virtual void while yield"),
    lang("Swift", &["swift"], "//", C_BLOCK, &["\"\"\"", "\""], 1, "actor as async await break case catch class continue default defer do else enum extension false fileprivate final for func guard if import in init inout internal is lazy let mutating nil open override private protocol public repeat return self Self static struct super switch throw throws true try typealias var weak where while"),
    lang("Zig", &["zig"], "//", None, &["\"", "'"], 0, "align and anyerror anytype asm async await break callconv catch comptime const continue defer else enum errdefer error export extern false fn for if inline null or orelse packed pub resume return struct suspend switch test true try undefined union unreachable usingnamespace var void volatile while bool usize u8 u16 u32 u64 i8 i16 i32 i64 f32 f64"),
    lang("Lua", &["lua"], "--", Some(("--[[", "]]")), &["\"", "'"], 0, "and break do else elseif end false for function goto if in local nil not or repeat return then true until while self"),
    lang("Ruby", &["rb", "Rakefile", "Gemfile"], "#", Some(("=begin", "=end")), &["\"", "'"], 2, "alias and begin break case class def defined? do else elsif end ensure false for if in module next nil not or redo require rescue retry return self super then true undef unless until when while yield attr_reader attr_accessor puts"),
    lang("PHP", &["php"], "//", C_BLOCK, &["\"", "'"], 2, "abstract and array as break case catch class clone const continue declare default do echo else elseif extends final finally fn for foreach function global if implements include instanceof interface match namespace new null or private protected public readonly require return static switch throw trait true false try use var while yield"),
    lang("SQL", &["sql"], "--", C_BLOCK, &["'", "\""], 1, SQL_WORDS),
    lang("CSS", &["css", "scss", "less"], "", C_BLOCK, &["\"", "'"], 0, "important media import keyframes supports font-face from to auto none inherit initial unset block inline flex grid absolute relative fixed sticky solid"),
    lang("HTML", &["html", "htm", "xml", "svg", "xhtml", "ui", "plist"], "", Some(("<!--", "-->")), &["\""], 1, ""),
    lang("JSON", &["json", "jsonc", "json5", "lock.json"], "//", C_BLOCK, &["\""], 0, "true false null"),
    lang("TOML", &["toml", "Cargo.lock"], "#", None, &["\"\"\"", "'''", "\"", "'"], 2, "true false"),
    lang("YAML", &["yaml", "yml"], "#", None, &["\"", "'"], 0, "true false null yes no on off"),
    lang("Settings", &["ini", "conf", "cfg", "config", "desktop", "service", "properties", "env", ".gitconfig", ".gitignore", ".editorconfig"], "#", None, &["\""], 0, "true false yes no on off"),
    lang("Makefile", &["Makefile", "makefile", "mk", "GNUmakefile"], "#", None, &["\"", "'"], 0, "include ifeq ifneq ifdef ifndef else endif define endef export override"),
    lang("Dockerfile", &["Dockerfile", "Containerfile"], "#", None, &["\"", "'"], 0, "FROM RUN CMD LABEL EXPOSE ENV ADD COPY ENTRYPOINT VOLUME USER WORKDIR ARG ONBUILD HEALTHCHECK SHELL AS"),
    lang("CMake", &["cmake", "CMakeLists.txt"], "#", None, &["\""], 1, "if else elseif endif foreach endforeach function endfunction macro endmacro set project add_executable add_library target_link_libraries find_package include ON OFF"),
    lang("Haskell", &["hs"], "--", Some(("{-", "-}")), &["\""], 0, "case class data default deriving do else foreign if import in infix infixl infixr instance let module newtype of then type where qualified as hiding"),
    lang("Nix", &["nix"], "#", C_BLOCK, &["''", "\""], 2, "assert else if in inherit let or rec then with true false null import"),
    lang("Markdown", &["md", "markdown", "mkd"], "", Some(("<!--", "-->")), &["```", "`"], 1, ""),
    lang("Diff", &["diff", "patch"], "", None, &[], 0, ""),
];

/// Decides from the name, or from a `#!` line for scripts without an extension.
pub fn of(path: Option<&Path>, first: &str) -> &'static Language {
    let name = path.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e).to_lowercase();
    let by = |key: &str| LANGUAGES.iter().find(|l| l.files.contains(&key));
    // A file called just "go" is more likely a program than a Go source.
    let special = name.contains(|c: char| c == '.' || c.is_uppercase()) || name == "makefile";
    if let Some(found) = by(&name).filter(|_| special).or_else(|| by(&ext).filter(|_| !ext.is_empty())) {
        return found;
    }
    if first.starts_with("#!") {
        let key = ["python", "node", "ruby", "lua", "sh"].into_iter().find(|k| first.contains(k));
        return key.and_then(|k| by(match k { "python" => "py", "node" => "js", "ruby" => "rb", k => k })).unwrap_or(&PLAIN);
    }
    &PLAIN
}

impl Language {
    pub fn prose(&self) -> bool {
        matches!(self.name, "Plain text" | "Markdown")
    }

    /// The kind of every character of a line, and what is left open after it.
    pub fn line(&self, text: &str, mut state: State) -> (Vec<Kind>, State) {
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        let mut out = vec![Kind::Plain; n];
        if self.name == "Plain text" {
            return (out, State::Open);
        }
        if self.name == "Diff" {
            let kind = match chars.first() {
                Some('+') => Kind::Added,
                Some('-') => Kind::Removed,
                Some('@') => Kind::Keyword,
                Some(' ') | None => Kind::Plain,
                _ => Kind::Comment,
            };
            return (vec![kind; n], State::Open);
        }
        let at = |i: usize, what: &str| !what.is_empty() && what.chars().enumerate().all(|(k, c)| chars.get(i + k) == Some(&c));
        let size = |what: &str| what.chars().count();
        // The first place from `i` where `end` is, or None if it is not on this line.
        let until = |i: usize, end: &str, escapes: bool| {
            let mut i = i;
            while i < n {
                if escapes && chars[i] == '\\' {
                    i += 2;
                } else if at(i, end) {
                    return Some(i + size(end));
                } else {
                    i += 1;
                }
            }
            None
        };
        let markup = matches!(self.name, "HTML");
        let settings = matches!(self.name, "TOML" | "YAML" | "Settings" | "CSS");
        let indent = chars.iter().take_while(|c| c.is_whitespace()).count();
        if state == State::Open {
            if self.name == "Markdown" {
                match chars.get(indent) {
                    Some('#') => return (vec![Kind::Keyword; n], state),
                    Some('>') => return (vec![Kind::Comment; n], state),
                    Some('-' | '*' | '+') if chars.get(indent + 1) == Some(&' ') => out[indent] = Kind::Number,
                    _ => {}
                }
            }
            if self.name == "Settings" && matches!(chars.get(indent), Some(';')) {
                return (vec![Kind::Comment; n], state);
            }
            if settings && matches!(chars.get(indent), Some('[')) && self.name != "CSS" && self.name != "YAML" {
                return (vec![Kind::Type; n], state);
            }
            if matches!(self.name, "C" | "C++" | "C#") && chars.get(indent) == Some(&'#') {
                let end = until(indent, "//", false).map_or(n, |e| e - 2);
                out[indent..end].fill(Kind::Call);
                out[end..].fill(Kind::Comment);
                return (out, state);
            }
        }
        let mut i = 0;
        while i < n {
            let from = i;
            match state {
                State::Comment => {
                    let end = self.block.and_then(|(_, close)| until(i, close, false));
                    i = end.unwrap_or(n);
                    out[from..i].fill(Kind::Comment);
                    if end.is_none() {
                        return (out, State::Comment);
                    }
                    state = State::Open;
                    continue;
                }
                State::Within(q) => {
                    let end = until(i, self.quotes[q as usize], self.name != "Markdown");
                    i = end.unwrap_or(n);
                    out[from..i].fill(Kind::Text);
                    if end.is_none() {
                        return (out, if (q as usize) < self.multi { state } else { State::Open });
                    }
                    state = State::Open;
                    continue;
                }
                State::Open => {}
            }
            let c = chars[i];
            if let Some((open, _)) = self.block.filter(|(open, _)| at(i, open)) {
                out[i..i + size(open)].fill(Kind::Comment);
                i += size(open);
                state = State::Comment;
                // An unfinished one at the very end of the line still counts.
                if i >= n {
                    return (out, state);
                }
                continue;
            }
            // In shells and settings, # only starts a comment after a space.
            if at(i, self.comment) && (self.comment != "#" || i == 0 || chars[i - 1].is_whitespace()) {
                out[i..].fill(Kind::Comment);
                return (out, State::Open);
            }
            // Rust's 'a is a lifetime, but '"' must not open a string.
            if self.name == "Rust" && c == '\'' {
                let end = if chars.get(i + 1) == Some(&'\\') { (i + 3..n.min(i + 12)).find(|&k| chars[k] == '\'') } else { (chars.get(i + 2) == Some(&'\'')).then_some(i + 2) };
                match end {
                    Some(end) => {
                        out[i..=end].fill(Kind::Text);
                        i = end + 1;
                    }
                    None => {
                        i += 1;
                        while i < n && (chars[i].is_alphanumeric() || chars[i] == '_') {
                            i += 1;
                        }
                        out[from..i].fill(Kind::Type);
                    }
                }
                continue;
            }
            if let Some(q) = self.quotes.iter().position(|q| at(i, q)) {
                let long = size(self.quotes[q]);
                out[i..i + long].fill(Kind::Text);
                i += long;
                state = State::Within(q as u8);
                if i >= n {
                    return (out, if q < self.multi { state } else { State::Open });
                }
                continue;
            }
            if markup && c == '<' {
                i += 1;
                while i < n && !chars[i].is_whitespace() && chars[i] != '>' {
                    i += 1;
                }
                out[from..i].fill(Kind::Keyword);
                continue;
            }
            if c.is_ascii_digit() && self.name != "Markdown" {
                while i < n && (chars[i].is_alphanumeric() || chars[i] == '_' || (chars[i] == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit))) {
                    i += 1;
                }
                out[from..i].fill(Kind::Number);
                continue;
            }
            if c.is_alphabetic() || c == '_' || c == '$' || c == '@' {
                i += 1;
                let dash = settings || markup;
                while i < n && (chars[i].is_alphanumeric() || chars[i] == '_' || (dash && matches!(chars[i], '-' | '.'))) {
                    i += 1;
                }
                let name: String = chars[from..i].iter().collect();
                let next = chars[i..].iter().find(|c| !c.is_whitespace());
                let key = settings && matches!(next, Some('=' | ':')) && chars[..from].iter().all(|c| c.is_whitespace() || *c == '-');
                out[from..i].fill(if key {
                    Kind::Key
                } else if self.words.split(' ').any(|w| w == name) {
                    Kind::Keyword
                } else if markup {
                    if chars.get(i) == Some(&'=') { Kind::Key } else { Kind::Plain }
                } else if self.name == "Markdown" {
                    Kind::Plain
                } else if matches!(c, '$' | '@') {
                    Kind::Key
                } else if chars.get(i) == Some(&'(') || (self.name == "Rust" && chars.get(i) == Some(&'!') && chars.get(i + 1) != Some(&'=')) {
                    Kind::Call
                } else if c.is_uppercase() && !settings {
                    Kind::Type
                } else {
                    Kind::Plain
                });
                continue;
            }
            i += 1;
        }
        // Names in JSON objects look different from values.
        if self.name == "JSON" {
            let mut i = 0;
            while i < n {
                let end = (i..n).find(|&k| out[k] != out[i]).unwrap_or(n);
                if out[i] == Kind::Text && chars[end..].iter().find(|c| !c.is_whitespace()) == Some(&':') {
                    out[i..end].fill(Kind::Key);
                }
                i = end;
            }
        }
        let open = match state {
            State::Within(q) if q as usize >= self.multi => State::Open,
            s => s,
        };
        (out, open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One letter per character, to compare with the source.
    fn show(file: &str, text: &str) -> String {
        let language = of(Some(Path::new(file)), "");
        let mut state = State::Open;
        let lines: Vec<String> = text
            .split('\n')
            .map(|line| {
                let (kinds, next) = language.line(line, state);
                state = next;
                kinds.iter().map(|k| match k { Kind::Plain => '.', Kind::Keyword => 'k', Kind::Type => 'T', Kind::Text => 's', Kind::Number => 'n', Kind::Comment => 'c', Kind::Call => 'f', Kind::Key => 'y', Kind::Added => '+', Kind::Removed => '-' }).collect()
            })
            .collect();
        lines.join("\n")
    }

    #[test]
    fn languages_are_coloured() {
        assert_eq!(show("a.rs", "let x = f(\"a\\\"b\", 'c', &'a 12); // hi"), "kkk.....f.ssssss..sss...TT.nn...ccccc".replace("...TT", "...TT"));
        assert_eq!(show("a.rs", "a /* b\nc */ d"), "..cccc\ncccc..");
        assert_eq!(show("a.py", "x = \"\"\"a\nb\"\"\" # c"), "....ssss\nssss.ccc");
        assert_eq!(show("a.c", "#include <a>\nint x = \"open"), "ffffffffffff\nkkk.....sssss");
        assert_eq!(show("a.json", "{\"a\": \"b\", \"c\": true}"), ".yyy..sss..yyy..kkkk.");
        assert_eq!(show("a.toml", "[x]\nkey = \"v\" # c"), "TTT\nyyy...sss.ccc");
        assert_eq!(show("a.diff", "+a\n-b\n c"), "++\n--\n..");
        assert_eq!(show("a.sh", "echo a#b $X"), "kkkk.....yy");
        assert_eq!(show("a.md", "# T\na `b` c"), "kkk\n..sss..");
    }

    #[test]
    fn languages_are_recognised() {
        let name = |p: &str, first: &str| of(Some(Path::new(p)), first).name;
        assert_eq!(name("/x/Makefile", ""), "Makefile");
        assert_eq!(name("/x/CMakeLists.txt", ""), "CMake");
        assert_eq!(name("/x/run", "#!/usr/bin/env python3"), "Python");
        assert_eq!(name("/x/run", "#!/bin/bash"), "Shell");
        assert_eq!(name("/x/rs", ""), "Plain text");
        assert_eq!(of(None, "").name, "Plain text");
    }
}
