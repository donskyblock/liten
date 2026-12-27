//! What programs ask the desktop for over D-Bus: screenshots and colours through the desktop
//! portal, which has asked the user by then, and to keep the screen on while something plays.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use liten_win::Sender;
use zbus::{
    blocking::{connection, fdo::DBusProxy, Connection},
    fdo,
    interface,
    message::Header,
    zvariant::{ObjectPath, OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.impl.portal.desktop.liten";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SAVER: &str = "org.freedesktop.ScreenSaver";
/// Programs disagree on which of these it is.
const SAVER_PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];

/// Picking an area takes a while, but not forever.
const PATIENCE: Duration = Duration::from_secs(120);

pub enum Request {
    /// A screenshot for a program: the line for the compositor, and where the answer goes.
    Shot(String, mpsc::Sender<String>),
    /// Whether anything wants the screen to stay on.
    Hold(bool),
    Lock,
}

type Results = HashMap<String, OwnedValue>;

/// As the portal numbers them: it worked, or it did not.
const DONE: u32 = 0;
const FAILED: u32 = 2;

struct Shots {
    sender: Sender<Request>,
}

impl Shots {
    /// Has the compositor do it and waits for the answer.
    fn ask(&self, line: String) -> Option<String> {
        let (answer, wait) = mpsc::channel();
        self.sender.send(Request::Shot(line, answer)).ok()?;
        wait.recv_timeout(PATIENCE).ok().filter(|a| !a.is_empty())
    }
}

fn answer(name: &str, value: Option<Value<'_>>) -> (u32, Results) {
    match value.and_then(|v| v.try_to_owned().ok()) {
        Some(value) => (DONE, HashMap::from([(name.to_string(), value)])),
        None => (FAILED, HashMap::new()),
    }
}

/// `255 128 0` as three numbers from 0 to 1.
fn colour(text: &str) -> Option<(f64, f64, f64)> {
    let mut parts = text.split(' ').map(|p| p.parse::<u8>().ok().map(|c| f64::from(c) / 255.0));
    Some((parts.next()??, parts.next()??, parts.next()??))
}

#[interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Shots {
    fn screenshot(&self, _handle: ObjectPath<'_>, _app: &str, _parent: &str, options: HashMap<String, Value<'_>>) -> (u32, Results) {
        let interactive = matches!(options.get("interactive"), Some(Value::Bool(true)));
        // Private to the user, and gone after logging out.
        let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else { return answer("uri", None) };
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let path = std::path::Path::new(&dir).join(format!("liten-screenshot-{time}.png"));
        let line = format!("portal-shot {} {}", if interactive { "area" } else { "all" }, path.display());
        answer("uri", self.ask(line).map(|path| Value::from(format!("file://{path}"))))
    }

    fn pick_color(&self, _handle: ObjectPath<'_>, _app: &str, _parent: &str, _options: HashMap<String, Value<'_>>) -> (u32, Results) {
        answer("color", self.ask("portal-shot".into()).as_deref().and_then(colour).map(Value::from))
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

/// Who wants the screen to stay on: the number they got, and their name on the bus.
#[derive(Clone, Default)]
struct Holds(Arc<Mutex<Vec<(u32, String)>>>);

impl Holds {
    /// Changes the list and tells the compositor if that makes a difference.
    fn change(&self, sender: &Sender<Request>, change: impl FnOnce(&mut Vec<(u32, String)>)) {
        let Ok(mut list) = self.0.lock() else { return };
        let before = !list.is_empty();
        change(&mut list);
        if before == list.is_empty() {
            let _ = sender.send(Request::Hold(!before));
        }
    }
}

#[derive(Clone)]
struct Saver {
    sender: Sender<Request>,
    holds: Holds,
    next: Arc<AtomicU32>,
    locked: Arc<AtomicBool>,
}

#[interface(name = "org.freedesktop.ScreenSaver")]
impl Saver {
    fn inhibit(&self, #[zbus(header)] header: Header<'_>, _app: &str, _reason: &str) -> fdo::Result<u32> {
        let who = header.sender().ok_or_else(|| fdo::Error::Failed("who is asking?".into()))?.to_string();
        let cookie = self.next.fetch_add(1, Ordering::Relaxed);
        self.holds.change(&self.sender, |list| list.push((cookie, who)));
        Ok(cookie)
    }

    fn un_inhibit(&self, #[zbus(header)] header: Header<'_>, cookie: u32) {
        let who = header.sender().map(|s| s.to_string()).unwrap_or_default();
        self.holds.change(&self.sender, |list| list.retain(|(c, w)| *c != cookie || *w != who));
    }

    fn lock(&self) {
        let _ = self.sender.send(Request::Lock);
    }

    fn get_active(&self) -> bool {
        self.locked.load(Ordering::Relaxed)
    }
}

/// The names on the bus, held for as long as this lives.
pub struct Service {
    _portal: Option<Connection>,
    saver: Option<Connection>,
    locked: Arc<AtomicBool>,
}

impl Service {
    pub fn locked(&self, on: bool) {
        self.locked.store(on, Ordering::Relaxed);
        for path in SAVER_PATHS {
            if let Some(bus) = &self.saver {
                let _ = bus.emit_signal(None::<&str>, path, SAVER, "ActiveChanged", &(on,));
            }
        }
    }
}

/// Programs that crash do not take back what they asked for.
fn watch(bus: &Connection, saver: Saver) -> zbus::Result<()> {
    let gone = DBusProxy::new(bus)?.receive_name_owner_changed()?;
    std::thread::spawn(move || {
        for change in gone {
            let Ok(args) = change.args() else { continue };
            if args.new_owner().is_none() {
                saver.holds.change(&saver.sender, |list| list.retain(|(_, who)| who != args.name().as_str()));
            }
        }
    });
    Ok(())
}

/// Each is missing if another desktop already owns the name, as when nested.
pub fn serve(sender: Sender<Request>) -> Service {
    let locked = Arc::new(AtomicBool::new(false));
    // Apart, as a question to the user keeps the first one busy.
    let portal = connection::Builder::session()
        .and_then(|b| b.name(PORTAL))
        .and_then(|b| b.serve_at(PORTAL_PATH, Shots { sender: sender.clone() }))
        .and_then(|b| b.build());
    let saver = Saver { sender, holds: Holds::default(), next: Arc::new(AtomicU32::new(1)), locked: locked.clone() };
    let bus = connection::Builder::session()
        .and_then(|b| b.name(SAVER))
        .and_then(|b| b.serve_at(SAVER_PATHS[0], saver.clone()))
        .and_then(|b| b.serve_at(SAVER_PATHS[1], saver.clone()))
        .and_then(|b| b.build())
        .and_then(|bus| watch(&bus, saver).map(|_| bus));
    let complain = |what: &str, err: zbus::Error| eprintln!("liten-shell: {what} unavailable: {err}");
    Service {
        _portal: portal.map_err(|err| complain("screenshots for other programs", err)).ok(),
        saver: bus.map_err(|err| complain("keeping the screen on for others", err)).ok(),
        locked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_between_nothing_and_one() {
        assert_eq!(colour("255 0 51"), Some((1.0, 0.0, 0.2)));
        assert_eq!(colour("255 0"), None);
        assert_eq!(colour(""), None);
    }

    #[test]
    fn only_the_first_and_the_last_hold_matter() {
        let (sender, _keep) = liten_win::channel();
        let holds = Holds::default();
        holds.change(&sender, |l| l.push((1, "a".into())));
        holds.change(&sender, |l| l.push((2, "b".into())));
        holds.change(&sender, |l| l.retain(|(_, who)| who != "a"));
        assert_eq!(*holds.0.lock().unwrap(), [(2, "b".to_string())]);
    }
}
