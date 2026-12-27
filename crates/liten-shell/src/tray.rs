//! System tray: the StatusNotifierItem protocol (KDE style) with its DBusMenu menus.
//! All D-Bus traffic to other programs happens on one thread, so a hung app cannot freeze us.

use std::{
    collections::HashMap,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

use resvg::tiny_skia::{IntSize, Pixmap};
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::{
    blocking::{connection, Connection},
    interface,
    message::Header,
    object_server::SignalEmitter,
    zvariant::{OwnedValue, Value},
};

const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";

/// (bus name, object path) of every registered item.
type Items = Arc<Mutex<Vec<(String, String)>>>;

#[derive(Clone)]
pub struct Icon {
    pub key: String,
    pub title: String,
    pub icon: Option<Pixmap>,
}

#[derive(Clone)]
pub struct Entry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub depth: usize,
}

pub enum Event {
    Icons(Vec<Icon>),
    /// The menu for the item with this key.
    Menu(String, Vec<Entry>),
}

pub enum Command {
    Activate(String),
    OpenMenu(String),
    Click(String, i32),
}

struct Watcher(Items);

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        // Items pass either a bus name or, more often, just their object path.
        let item = if service.starts_with('/') {
            let Some(sender) = header.sender() else { return };
            (sender.to_string(), service)
        } else {
            (service, "/StatusNotifierItem".to_string())
        };
        let key = format!("{}{}", item.0, item.1);
        if let Ok(mut items) = self.0.lock() {
            if !items.contains(&item) && items.len() < 24 {
                items.push(item);
            }
        }
        let _ = Self::status_notifier_item_registered(&emitter, &key).await;
    }

    fn register_status_notifier_host(&self, _service: String) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.0.lock().map(|i| i.iter().map(|(n, p)| format!("{n}{p}")).collect()).unwrap_or_default()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(emitter: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;
}

fn text(props: &HashMap<String, OwnedValue>, key: &str) -> String {
    match props.get(key).map(|v| &**v) {
        Some(Value::Str(s)) => s.chars().take(200).collect(),
        _ => String::new(),
    }
}

/// The largest sensible size from `IconPixmap`, which is ARGB in network byte order.
fn pixmap(value: &Value<'_>) -> Option<Pixmap> {
    let Value::Array(images) = value else { return None };
    let mut best: Option<(i32, i32, Vec<u8>)> = None;
    for image in images.iter() {
        let Value::Structure(s) = image else { continue };
        let [Value::I32(w), Value::I32(h), Value::Array(data)] = s.fields() else { continue };
        if *w <= 0 || *h <= 0 || *w > 256 || *h > 256 || best.as_ref().is_some_and(|b| b.0 >= *w) {
            continue;
        }
        let bytes: Vec<u8> = data.iter().filter_map(|b| match b { Value::U8(b) => Some(*b), _ => None }).collect();
        if bytes.len() == (*w * *h * 4) as usize {
            best = Some((*w, *h, bytes));
        }
    }
    let (w, h, argb) = best?;
    let rgba: Vec<u8> = argb
        .chunks_exact(4)
        .flat_map(|p| {
            let a = p[0] as u16;
            [(p[1] as u16 * a / 255) as u8, (p[2] as u16 * a / 255) as u8, (p[3] as u16 * a / 255) as u8, p[0]]
        })
        .collect();
    Pixmap::from_vec(rgba, IntSize::from_wh(w as u32, h as u32)?)
}

fn properties(conn: &Connection, name: &str, path: &str) -> zbus::Result<HashMap<String, OwnedValue>> {
    let reply = conn.call_method(Some(name), path, Some("org.freedesktop.DBus.Properties"), "GetAll", &(ITEM,))?;
    reply.body().deserialize()
}

fn flatten(node: &Value<'_>, depth: usize, out: &mut Vec<Entry>) {
    let node = match node {
        Value::Value(inner) => inner,
        other => other,
    };
    let Value::Structure(s) = node else { return };
    let [Value::I32(id), Value::Dict(props), Value::Array(children)] = s.fields() else { return };
    let get = |key: &str| {
        props.iter().find_map(|(k, v)| match (k, v) {
            (Value::Str(k), Value::Value(v)) if k.as_str() == key => Some((**v).try_clone().ok()?),
            _ => None,
        })
    };
    if matches!(get("visible"), Some(Value::Bool(false))) || out.len() >= 18 {
        return;
    }
    if let Some(Value::Str(label)) = get("label") {
        // Underscores mark keyboard mnemonics.
        out.push(Entry {
            id: *id,
            label: label.as_str().replace('_', "").chars().take(60).collect(),
            enabled: !matches!(get("enabled"), Some(Value::Bool(false))),
            depth,
        });
    }
    if depth < 2 {
        for child in children.iter() {
            flatten(child, depth + 1, out);
        }
    }
}

fn menu(conn: &Connection, name: &str, path: &str) -> Option<Vec<Entry>> {
    let props = properties(conn, name, path).ok()?;
    let Some(Value::ObjectPath(menu)) = props.get("Menu").map(|v| &**v) else { return None };
    // Some programs only fill the menu in when told it is about to open.
    let _ = conn.call_method(Some(name), menu.as_str(), Some(MENU), "AboutToShow", &(0i32,));
    let reply = conn
        .call_method(Some(name), menu.as_str(), Some(MENU), "GetLayout", &(0i32, -1i32, Vec::<&str>::new()))
        .ok()?;
    let (_, root): (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>)) = reply.body().deserialize().ok()?;
    let mut entries = Vec::new();
    for child in &root.2 {
        flatten(child, 0, &mut entries);
    }
    Some(entries)
}

fn split(items: &Items, key: &str) -> Option<(String, String)> {
    items.lock().ok()?.iter().find(|(n, p)| format!("{n}{p}") == key).cloned()
}

fn worker(conn: Connection, items: Items, commands: mpsc::Receiver<Command>, events: Sender<Event>, load: fn(&str) -> Option<Pixmap>) {
    let mut last = String::new();
    loop {
        match commands.recv_timeout(Duration::from_millis(1500)) {
            Ok(Command::Activate(key)) => {
                if let Some((name, path)) = split(&items, &key) {
                    // Menu-only indicators have no Activate; show their menu instead.
                    if conn.call_method(Some(name.as_str()), path.as_str(), Some(ITEM), "Activate", &(0i32, 0i32)).is_err() {
                        if let Some(entries) = menu(&conn, &name, &path) {
                            let _ = events.send(Event::Menu(key, entries));
                        }
                    }
                }
            }
            Ok(Command::OpenMenu(key)) => {
                if let Some((name, path)) = split(&items, &key) {
                    match menu(&conn, &name, &path) {
                        Some(entries) => {
                            let _ = events.send(Event::Menu(key, entries));
                        }
                        None => {
                            let _ = conn.call_method(Some(name.as_str()), path.as_str(), Some(ITEM), "ContextMenu", &(0i32, 0i32));
                        }
                    }
                }
            }
            Ok(Command::Click(key, id)) => {
                if let Some((name, path)) = split(&items, &key) {
                    if let Ok(props) = properties(&conn, &name, &path) {
                        if let Some(Value::ObjectPath(menu)) = props.get("Menu").map(|v| &**v) {
                            let body = (id, "clicked", Value::I32(0), 0u32);
                            let _ = conn.call_method(Some(name.as_str()), menu.as_str(), Some(MENU), "Event", &body);
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }

        let current = items.lock().map(|i| i.clone()).unwrap_or_default();
        let mut icons = Vec::new();
        let mut summary = String::new();
        for (name, path) in current {
            let Ok(props) = properties(&conn, &name, &path) else {
                // The program has gone away.
                if let Ok(mut items) = items.lock() {
                    items.retain(|i| i != &(name.clone(), path.clone()));
                }
                continue;
            };
            if text(&props, "Status") == "Passive" {
                continue;
            }
            let icon_name = text(&props, "IconName");
            let raw = props.get("IconPixmap").and_then(|v| pixmap(v));
            let title = Some(text(&props, "Title")).filter(|t| !t.is_empty()).unwrap_or_else(|| text(&props, "Id"));
            let key = format!("{name}{path}");
            summary += &format!("{key}|{icon_name}|{title}|{};", raw.as_ref().map_or(0, |p| p.data().iter().map(|&b| b as u64).sum()));
            let icon = raw.or_else(|| if icon_name.is_empty() { None } else { load(&icon_name) });
            icons.push(Icon { key, title, icon });
        }
        if summary != last {
            last = summary;
            if events.send(Event::Icons(icons)).is_err() {
                return;
            }
        }
    }
}

/// Starts the watcher. `None` when there is no bus or another desktop already runs a tray.
pub fn serve(events: Sender<Event>, load: fn(&str) -> Option<Pixmap>) -> Option<mpsc::Sender<Command>> {
    let items = Items::default();
    let conn = connection::Builder::session()
        .and_then(|b| b.name("org.kde.StatusNotifierWatcher"))
        .and_then(|b| b.serve_at("/StatusNotifierWatcher", Watcher(items.clone())))
        .and_then(|b| b.method_timeout(Duration::from_secs(1)).build())
        .map_err(|err| eprintln!("liten-shell: tray unavailable: {err}"))
        .ok()?;
    let (sender, commands) = mpsc::channel();
    std::thread::spawn(move || worker(conn, items, commands, events, load));
    Some(sender)
}
