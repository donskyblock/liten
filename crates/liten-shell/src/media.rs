//! What is playing, from any player that speaks MPRIS: browsers, music and video players.

use std::{collections::HashMap, path::Path, sync::mpsc, time::Duration};

use liten_win::Sender;
use resvg::tiny_skia::Pixmap;
use zbus::{
    blocking::{connection, fdo::DBusProxy, Connection},
    zvariant::{OwnedValue, Value},
};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PATH: &str = "/org/mpris/MediaPlayer2";

#[derive(Clone, Default)]
pub struct Track {
    pub player: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub art: Option<Pixmap>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ask {
    Poll,
    /// The method to call, and whether it came from a key and so should show on screen.
    Do(&'static str, bool),
}

/// What is on, and whether to show it on screen.
pub struct Reply(pub Option<Track>, pub bool);

struct Watcher {
    conn: Connection,
    /// Whoever played last, so that "play" after "pause" goes to the same program.
    last: String,
    art: (String, Option<Pixmap>),
}

fn text(value: Option<&Value<'_>>) -> String {
    match value {
        Some(Value::Str(s)) => s.chars().take(200).collect(),
        Some(Value::Array(list)) => list.iter().filter_map(|v| if let Value::Str(s) = v { Some(s.as_str()) } else { None }).collect::<Vec<_>>().join(", "),
        Some(Value::Value(inner)) => text(Some(inner)),
        _ => String::new(),
    }
}

impl Watcher {
    fn properties(&self, name: &str) -> Option<HashMap<String, OwnedValue>> {
        let reply = self.conn.call_method(Some(name), PATH, Some("org.freedesktop.DBus.Properties"), "GetAll", &(PLAYER,)).ok()?;
        reply.body().deserialize().ok()
    }

    /// The player to talk to: one that is playing, else the one that last did, else any.
    fn find(&mut self) -> Option<(String, HashMap<String, OwnedValue>)> {
        let names = DBusProxy::new(&self.conn).ok()?.list_names().ok()?;
        let mut players: Vec<_> = names
            .iter()
            .filter(|n| n.starts_with(PREFIX))
            .take(12)
            .filter_map(|n| Some((n.to_string(), self.properties(n)?)))
            .collect();
        let playing = |p: &HashMap<String, OwnedValue>| text(p.get("PlaybackStatus").map(|v| &**v)) == "Playing";
        let at = players.iter().position(|(_, p)| playing(p)).or_else(|| players.iter().position(|(n, _)| *n == self.last)).unwrap_or(0);
        if players.is_empty() {
            return None;
        }
        let found = players.swap_remove(at);
        self.last = found.0.clone();
        Some(found)
    }

    fn track(&mut self) -> Option<Track> {
        let (name, properties) = self.find()?;
        let status = text(properties.get("PlaybackStatus").map(|v| &**v));
        let mut meta: HashMap<String, String> = HashMap::new();
        if let Some(Value::Dict(dict)) = properties.get("Metadata").map(|v| &**v) {
            for (k, v) in dict.iter() {
                if let Value::Str(k) = k {
                    meta.insert(k.to_string(), text(Some(v)));
                }
            }
        }
        let get = |key: &str| meta.get(key).cloned().unwrap_or_default();
        let title = Some(get("xesam:title")).filter(|t| !t.is_empty());
        if title.is_none() && status != "Playing" {
            return None;
        }
        // Only pictures already on this computer: fetching others would tell someone what plays.
        let art = get("mpris:artUrl");
        if art != self.art.0 {
            let path = art.strip_prefix("file://").map(|p| p.replace("%20", " "));
            self.art = (art, path.and_then(|p| liten_draw::wallpaper::load_image(Path::new(&p), 160)));
        }
        let short = name.trim_start_matches(PREFIX).split('.').next().unwrap_or("").to_string();
        let mut letters = short.chars();
        let player = letters.next().map(|c| c.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default();
        Some(Track { title: title.unwrap_or_else(|| player.clone()), artist: get("xesam:artist"), playing: status == "Playing", art: self.art.1.clone(), player })
    }
}

/// `None` without a session bus.
pub fn serve(replies: Sender<Reply>) -> Option<mpsc::Sender<Ask>> {
    let conn = connection::Builder::session().and_then(|b| b.method_timeout(Duration::from_millis(700)).build()).ok()?;
    let (sender, asked) = mpsc::channel();
    std::thread::spawn(move || {
        let mut watcher = Watcher { conn, last: String::new(), art: Default::default() };
        for ask in asked {
            let mut shown = false;
            if let Ask::Do(method, by_key) = ask {
                shown = by_key;
                if let Some((name, _)) = watcher.find() {
                    let _ = watcher.conn.call_method(Some(name.as_str()), PATH, Some(PLAYER), method, &());
                    // Players take a moment to say what they changed to.
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
            if replies.send(Reply(watcher.track(), shown)).is_err() {
                return;
            }
        }
    });
    Some(sender)
}
