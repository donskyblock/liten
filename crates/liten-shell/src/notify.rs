//! The freedesktop notification service, so other programs can reach the desktop.

use std::{
    collections::HashMap,
    path::Path,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use liten_win::Sender;
use resvg::tiny_skia::{IntSize, Pixmap};
use zbus::{
    blocking::{connection, Connection},
    interface,
    zvariant::Value,
};

use crate::apps;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

#[derive(Clone)]
pub struct Note {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub icon: Option<Pixmap>,
    /// Drawn from our own set when there is no picture.
    pub symbol: &'static str,
    /// What the program calls each button, and what the button says.
    pub actions: Vec<(String, String)>,
    pub critical: bool,
    /// How long to show it; `None` stays until dismissed.
    pub lasts: Option<Duration>,
    /// Shown once and not kept in the list.
    pub transient: bool,
    pub time: String,
    /// Not for the eyes of whoever walks past the lock screen.
    pub private: bool,
    /// Came over D-Bus, so its sender wants to hear what happens to it.
    pub foreign: bool,
}

impl Note {
    /// One of our own.
    pub fn new(id: u32, symbol: &'static str, summary: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            id,
            app: "Liten".into(),
            summary: summary.into(),
            body: body.into(),
            icon: None,
            symbol,
            actions: Vec::new(),
            critical: false,
            lasts: Some(Duration::from_secs(6)),
            transient: false,
            time: now(),
            private: false,
            foreign: false,
        }
    }
}

pub enum Event {
    Show(Box<Note>),
    Close(u32),
}

fn now() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

/// Removes tags such as <b> and turns entities back into the characters they stand for.
fn plain(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out += &rest[..at];
        let tail = &rest[at..];
        // A lone "<" is just that.
        let tag = tail[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/').then(|| tail.find('>')).flatten();
        match tag {
            Some(end) => {
                if tail.starts_with("<br") {
                    out.push('\n');
                }
                rest = &tail[end + 1..];
            }
            None => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out += rest;
    for (entity, c) in [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&#39;", "'"), ("&#x27;", "'"), ("&amp;", "&")] {
        out = out.replace(entity, c);
    }
    out.trim().chars().take(limit).collect()
}

/// Raw picture data: width, height, bytes per row, alpha, bits, channels and the pixels.
fn picture(value: &Value<'_>) -> Option<Pixmap> {
    let Value::Structure(s) = value else { return None };
    let [Value::I32(w), Value::I32(h), Value::I32(stride), Value::Bool(_), Value::I32(8), Value::I32(channels), Value::Array(data)] = s.fields() else {
        return None;
    };
    let (w, h, stride, channels) = (usize::try_from(*w).ok()?, usize::try_from(*h).ok()?, usize::try_from(*stride).ok()?, *channels as usize);
    if w == 0 || h == 0 || w > 1024 || h > 1024 || !matches!(channels, 3 | 4) || stride < w * channels {
        return None;
    }
    let bytes: Vec<u8> = data.iter().filter_map(|b| if let Value::U8(b) = b { Some(*b) } else { None }).collect();
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for px in bytes.get(y * stride..y * stride + w * channels)?.chunks_exact(channels) {
            let a = px.get(3).copied().unwrap_or(255);
            rgba.extend(px[..3].iter().map(|c| (*c as u16 * a as u16 / 255) as u8));
            rgba.push(a);
        }
    }
    liten_draw::shrink(&Pixmap::from_vec(rgba, IntSize::from_wh(w as u32, h as u32)?)?, 96)
}

fn icon(app_icon: &str, hints: &HashMap<String, Value<'_>>) -> Option<Pixmap> {
    let text = |key: &str| match hints.get(key) {
        Some(Value::Str(s)) => Some(s.to_string()),
        _ => None,
    };
    ["image-data", "image_data", "icon_data"].iter().find_map(|k| hints.get(*k)).and_then(picture).or_else(|| {
        let names = [text("image-path"), text("image_path"), Some(app_icon.to_string()), text("desktop-entry")];
        names.into_iter().flatten().filter(|n| !n.is_empty()).find_map(|n| match n.strip_prefix("file://") {
            Some(path) => apps::open_icon(Path::new(path)),
            None => apps::load_icon(&n),
        })
    })
}

/// Whether a notification may say something that is nobody else's business: messages, mail,
/// calls, money, passwords, and whatever web sites come up with.
fn private(app: &str, categories: &str, category: &str, words: &str) -> bool {
    const KINDS: [&str; 5] = ["im", "email", "call", "x-kde.im", "presence"];
    const GROUPS: [&str; 10] = ["InstantMessaging", "Chat", "IRCClient", "Email", "ContactManagement", "Telephony", "VideoConference", "Finance", "WebBrowser", "PasswordManager"];
    const APPS: [&str; 44] = [
        "signal", "telegram", "discord", "vesktop", "webcord", "element", "fluffychat", "nheko", "whatsapp", "zapzap", "slack", "teams", "skype", "zoom", "thunderbird", "betterbird",
        "geary", "evolution", "kmail", "mail", "messenger", "messages", "chatty", "dino", "pidgin", "firefox", "librewolf", "zen", "chrome", "chromium", "brave", "vivaldi", "opera", "edge",
        "keepass", "keepassxc", "bitwarden", "1password", "authenticator", "kde connect", "kdeconnect", "gsconnect", "bank", "wallet",
    ];
    const WORDS: [&str; 9] = ["password", "passcode", "passphrase", "otp", "2fa", "one-time", "verification", "authentication", "pin"];
    let (app, words) = (app.to_lowercase(), words.to_lowercase());
    let of = |text: &str, find: &str| {
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        text.match_indices(find).any(|(at, _)| edge(text[..at].chars().next_back()) && edge(text[at + find.len()..].chars().next()))
    };
    // "Your code is 481 516" and the like.
    let digits = words.chars().filter(char::is_ascii_digit).count();
    KINDS.iter().any(|k| category.split('.').next() == Some(k) || category.starts_with(k) && k.contains('.'))
        || categories.split(';').any(|c| GROUPS.contains(&c))
        || APPS.iter().any(|a| of(&app, a))
        || WORDS.iter().any(|w| of(&words, w))
        || of(&words, "code") && digits >= 4
}

struct Server {
    sender: Sender<Event>,
    next: AtomicU32,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app: String,
        replaces: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, Value<'_>>,
        timeout: i32,
    ) -> u32 {
        let id = if replaces != 0 { replaces } else { self.next.fetch_add(1, Ordering::Relaxed) };
        let critical = matches!(hints.get("urgency"), Some(Value::U8(2)));
        let lasts = match timeout {
            0 => None,
            _ if critical => None,
            t if t > 0 => Some(Duration::from_millis(t as u64).clamp(Duration::from_secs(2), Duration::from_secs(30))),
            _ => Some(Duration::from_secs(6)),
        };
        let text = |key: &str| match hints.get(key) {
            Some(Value::Str(s)) => s.to_string(),
            _ => String::new(),
        };
        let entry = text("desktop-entry");
        let private = private(&format!("{app} {entry} {app_icon}"), &apps::categories(&entry), &text("category"), &format!("{summary} {body}"));
        let note = Note {
            private,
            id,
            app: plain(&app, 60),
            summary: plain(&summary, 200),
            body: plain(&body, 600),
            icon: icon(&app_icon, &hints),
            symbol: if critical { "warning" } else { "bell" },
            actions: actions.chunks_exact(2).take(4).map(|a| (a[0].clone(), plain(&a[1], 40))).collect(),
            critical,
            lasts,
            transient: matches!(hints.get("transient"), Some(Value::Bool(true))),
            time: now(),
            foreign: true,
        };
        let _ = self.sender.send(Event::Show(Box::new(note)));
        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.sender.send(Event::Close(id));
    }

    fn get_capabilities(&self) -> Vec<&str> {
        vec!["body", "actions", "icon-static", "persistence"]
    }

    fn get_server_information(&self) -> (&str, &str, &str, &str) {
        ("Liten", "Liten", env!("CARGO_PKG_VERSION"), "1.2")
    }
}

/// Why a notification went away, as the specification numbers it.
#[derive(Clone, Copy)]
pub enum Reason {
    Expired = 1,
    Dismissed = 2,
    Asked = 3,
}

/// The name on the bus, held for as long as this lives.
pub struct Service(Connection);

impl Service {
    pub fn closed(&self, id: u32, reason: Reason) {
        let _ = self.0.emit_signal(None::<&str>, PATH, NAME, "NotificationClosed", &(id, reason as u32));
    }

    pub fn invoked(&self, id: u32, action: &str) {
        let _ = self.0.emit_signal(None::<&str>, PATH, NAME, "ActionInvoked", &(id, action));
    }
}

/// Fails quietly when another desktop already owns the name, as when nested.
pub fn serve(sender: Sender<Event>) -> Option<Service> {
    // Our own notes are numbered from the top, far from these.
    let result = connection::Builder::session()
        .and_then(|b| b.name(NAME))
        .and_then(|b| b.serve_at(PATH, Server { sender, next: AtomicU32::new(1) }))
        .and_then(|b| b.build());
    result.map(Service).map_err(|err| eprintln!("liten-shell: notifications unavailable: {err}")).ok()
}

#[cfg(test)]
mod tests {
    use super::{plain, private};

    #[test]
    fn private_things_are_recognised() {
        let app = |name: &str| private(name, "", "", "Hello");
        assert!(app("Signal") && app("org.telegram.desktop") && app("Mozilla Firefox") && app("KDE Connect") && app("Proton Mail"));
        assert!(!app("Steam") && !app("Software Updates") && !app("notify-send") && !app("Citizen"));
        assert!(private("x", "", "im.received", "") && private("x", "", "email.arrived", ""));
        assert!(!private("x", "", "transfer.complete", "") && !private("x", "", "image", ""));
        assert!(private("x", "Network;Email;", "", "") && !private("x", "Game;", "", ""));
        let says = |text: &str| private("x", "", "", text);
        assert!(says("Your code is 481 516") && says("New password saved") && says("OTP: 1"));
        assert!(!says("Visual Studio Code was updated") && !says("Download finished") && !says("Spinning up"));
    }

    #[test]
    fn markup_becomes_plain_text() {
        assert_eq!(plain("<b>Hi</b> &amp; <a href=\"x\">bye</a><br/>1 < 2 &lt;3", 100), "Hi & bye\n1 < 2 <3");
        assert_eq!(plain("a <3 b", 100), "a <3 b");
        assert_eq!(plain("éèà", 2), "éè");
    }
}
