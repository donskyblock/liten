//! Who can log in, which desktops there are for them, and what everybody chose last time.

use std::{collections::BTreeMap, path::PathBuf, process::Command};

use liten_draw::{
    config,
    greeter::{self, Look},
    lock::User,
};
use tiny_skia::Pixmap;

/// Somebody with an account.
pub struct Person {
    pub user: User,
    pub look: Look,
    pub face: Option<Pixmap>,
}

/// Everybody the computer has an account for that is a person.
pub fn people() -> Vec<Person> {
    let list = Command::new("getent").arg("passwd").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let list = list.or_else(|_| std::fs::read_to_string("/etc/passwd")).unwrap_or_default();
    let rules = std::fs::read_to_string("/etc/login.defs").unwrap_or_default();
    let known = |(user, uid): (User, u32)| {
        let look = greeter::look_of(&user.login, uid);
        Person { face: greeter::face(&look), look, user }
    };
    accounts(&list, &rules).into_iter().map(known).collect()
}

fn accounts(list: &str, rules: &str) -> Vec<(User, u32)> {
    let rule = |key: &str, usual: u32| {
        let mut lines = rules.lines().filter_map(|l| l.trim().split_once(char::is_whitespace));
        lines.find(|l| l.0 == key).and_then(|l| l.1.trim().parse().ok()).unwrap_or(usual)
    };
    let range = rule("UID_MIN", 1000)..=rule("UID_MAX", 60000);
    let mut found: Vec<(User, u32)> = list
        .lines()
        .filter_map(|line| {
            let uid = line.split(':').nth(2)?.parse().ok()?;
            let shell = line.rsplit(':').next()?.rsplit('/').next()?;
            (range.contains(&uid) && !["nologin", "false"].contains(&shell)).then_some((User::parse(line)?, uid))
        })
        .collect();
    found.sort_by_key(|f| f.1);
    found.dedup_by_key(|f| f.1);
    found
}

/// A desktop to log in to.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub name: String,
    run: String,
    desktops: String,
    x11: bool,
}

impl Session {
    fn parse(id: &str, text: &str, x11: bool) -> Option<Self> {
        let mut section = "";
        let mut keys = BTreeMap::new();
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line;
            } else if let (Some((key, value)), "[Desktop Entry]") = (line.split_once('='), section) {
                keys.entry(key.trim()).or_insert(value.trim());
            }
        }
        let get = |key: &str| keys.get(key).copied().filter(|v| !v.is_empty());
        if get("Hidden") == Some("true") || get("NoDisplay") == Some("true") || get("TryExec").is_some_and(|t| find(t).is_none()) {
            return None;
        }
        // Things like %U, for files that are being opened.
        let run: Vec<&str> = get("Exec")?.split_whitespace().filter(|w| !(w.len() == 2 && w.starts_with('%'))).collect();
        let name = get("Name").unwrap_or(id);
        Some(Self {
            id: id.into(),
            name: if x11 && !["X11", "Xorg"].iter().any(|x| name.contains(x)) { format!("{name} (X11)") } else { name.into() },
            run: run.join(" "),
            desktops: get("DesktopNames").unwrap_or("").trim_end_matches(';').replace(';', ":"),
            x11,
        })
    }

    /// What greetd has to run. A shell reads it.
    pub fn command(&self) -> String {
        if self.x11 { format!("startx /usr/bin/env {}", self.run) } else { self.run.clone() }
    }

    pub fn env(&self) -> Vec<String> {
        let mut env = vec![
            format!("XDG_SESSION_TYPE={}", if self.x11 { "x11" } else { "wayland" }),
            format!("XDG_SESSION_DESKTOP={}", self.id),
            format!("DESKTOP_SESSION={}", self.id),
        ];
        if !self.desktops.is_empty() {
            env.push(format!("XDG_CURRENT_DESKTOP={}", self.desktops));
        }
        env
    }
}

fn find(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&paths).map(|dir| dir.join(program)).find(|p| p.is_file())
}

pub fn sessions() -> Vec<Session> {
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut found: BTreeMap<(bool, String), Option<Session>> = BTreeMap::new();
    for (x11, kind) in [(false, "wayland-sessions"), (true, "xsessions")] {
        if x11 && find("startx").is_none() {
            continue;
        }
        for dir in dirs.split(':') {
            for file in std::fs::read_dir(PathBuf::from(dir).join(kind)).into_iter().flatten().flatten().map(|e| e.path()) {
                let Some(id) = file.file_stem().and_then(|s| s.to_str()).filter(|_| file.extension().is_some_and(|e| e == "desktop")) else { continue };
                // What comes first counts, also when it says that there is nothing.
                found.entry((x11, id.into())).or_insert_with(|| Session::parse(id, &std::fs::read_to_string(&file).ok()?, x11));
            }
        }
    }
    let mut list: Vec<Session> = found.into_values().flatten().collect();
    list.sort_by_key(|s| (s.id != "liten", s.x11, s.name.to_lowercase()));
    list
}

/// What was chosen before.
#[derive(Default)]
pub struct Memory(BTreeMap<String, String>);

impl Memory {
    fn file() -> PathBuf {
        config::state_dir().join("greeter")
    }

    pub fn load() -> Self {
        Self::parse(&std::fs::read_to_string(Self::file()).unwrap_or_default())
    }

    fn parse(text: &str) -> Self {
        Self(text.lines().filter_map(|l| l.split_once(" = ")).map(|(k, v)| (k.into(), v.into())).collect())
    }

    /// Who was here last.
    pub fn last(&self) -> Option<&str> {
        self.0.get("last").map(String::as_str)
    }

    /// The session somebody used last, or anybody.
    pub fn session(&self, login: &str) -> Option<&str> {
        self.0.get(&format!("session of {login}")).or_else(|| self.0.get("session")).map(String::as_str)
    }

    pub fn keep(&mut self, login: &str, session: &str) -> std::io::Result<()> {
        for (key, value) in [("last".into(), login), ("session".into(), session), (format!("session of {login}"), session)] {
            self.0.insert(key, value.replace('\n', " "));
        }
        let text: String = self.0.iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
        config::write_atomic(&Self::file(), &text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_can_log_in() {
        let list = "root:x:0:0:root:/root:/bin/bash\nbob:x:1001:1001::/home/bob:/bin/zsh\nanna:x:1000:1000:Anna B,,,:/home/anna:/bin/bash\n\
                    ftp:x:1002:1002::/srv:/usr/sbin/nologin\nnobody:x:65534:65534::/:/sbin/nologin\n";
        let names: Vec<_> = accounts(list, "UID_MIN\t\t 1000\nUID_MAX 60000").into_iter().map(|a| a.0.name).collect();
        assert_eq!(names, ["Anna B", "bob"]);
        assert!(accounts(list, "UID_MIN 2000").is_empty());
    }

    #[test]
    fn reads_sessions() {
        let gnome = "[Desktop Entry]\nName=GNOME\nName[de]=X\nExec=gnome-session --wayland %U\nDesktopNames=GNOME;Classic;\n[Desktop Action x]\nExec=no\n";
        let s = Session::parse("gnome", gnome, false).unwrap();
        assert_eq!((s.name.as_str(), s.command().as_str()), ("GNOME", "gnome-session --wayland"));
        assert!(s.env().contains(&"XDG_CURRENT_DESKTOP=GNOME:Classic".to_string()));
        let old = Session::parse("gnome", gnome, true).unwrap();
        assert_eq!((old.name.as_str(), old.command().as_str()), ("GNOME (X11)", "startx /usr/bin/env gnome-session --wayland"));
        assert_eq!(Session::parse("x", &gnome.replace("Name=", "Hidden=true\nName="), false), None);
        assert_eq!(Session::parse("x", &gnome.replace("Name=", "TryExec=/no/such\nName="), false), None);
        assert_eq!(Session::parse("x", "[Desktop Entry]\nName=Nothing to run", false), None);
    }

    #[test]
    fn remembers_what_everybody_chose() {
        let memory = Memory::parse("last = anna\nsession = liten\nsession of bob = gnome\n");
        assert_eq!((memory.last(), memory.session("bob"), memory.session("anna")), (Some("anna"), Some("gnome"), Some("liten")));
    }
}
