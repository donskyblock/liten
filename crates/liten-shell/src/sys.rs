//! System state and controls. Figures come from /proc and /sys; everything else goes through the
//! usual command line tools, on threads of their own so that a slow one never holds up the bar.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use liten_win::Sender;

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default().trim().to_string()
}

fn number(path: impl AsRef<Path>) -> Option<f32> {
    read(path).parse().ok()
}

fn children(dir: &str) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
}

#[derive(PartialEq, Clone, Copy, Default, Debug)]
pub enum Link {
    #[default]
    Down,
    Wired,
    /// Signal strength from 0 to 1.
    Wifi(f32),
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    /// Minutes until empty, or until full while charging.
    pub minutes: Option<u32>,
}

/// What the bar shows all the time. Cheap enough to read every second.
#[derive(PartialEq, Clone, Default)]
pub struct Status {
    pub clock: String,
    pub link: Link,
    pub battery: Option<Battery>,
}

fn battery() -> Option<Battery> {
    children("/sys/class/power_supply").find_map(|dir| {
        if read(dir.join("type")) != "Battery" || read(dir.join("scope")) == "Device" {
            return None;
        }
        let percent = read(dir.join("capacity")).parse().ok()?;
        let charging = matches!(read(dir.join("status")).as_str(), "Charging" | "Full" | "Not charging");
        // Some report energy and power, others charge and current. Both give hours.
        let hours = [("energy", "power_now"), ("charge", "current_now")].iter().find_map(|(what, rate)| {
            let rate = number(dir.join(rate)).filter(|r| *r > 0.0)?;
            let now = number(dir.join(format!("{what}_now")))?;
            let full = number(dir.join(format!("{what}_full")))?;
            Some(if charging { (full - now).max(0.0) / rate } else { now / rate })
        });
        let minutes = hours.map(|h| (h * 60.0) as u32).filter(|m| (1..2880).contains(m));
        Some(Battery { percent, charging, minutes })
    })
}

fn link() -> Link {
    let up: Vec<PathBuf> = children("/sys/class/net").filter(|d| d.join("device").exists() && read(d.join("operstate")) == "up").collect();
    if up.iter().any(|d| !d.join("wireless").exists()) {
        return Link::Wired;
    }
    let Some(name) = up.first().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()) else { return Link::Down };
    let quality = read("/proc/net/wireless").lines().find_map(|l| {
        let rest = l.trim().strip_prefix(&name)?.strip_prefix(':')?;
        rest.split_whitespace().nth(1)?.trim_end_matches('.').parse::<f32>().ok()
    });
    Link::Wifi((quality.unwrap_or(70.0) / 70.0).clamp(0.0, 1.0))
}

pub fn status(style: &str) -> Status {
    let pattern = match style {
        "12h" => "%a %-d %b   %-I:%M %p",
        "seconds" => "%a %-d %b   %H:%M:%S",
        _ => "%a %-d %b   %H:%M",
    };
    Status { clock: chrono::Local::now().format(pattern).to_string(), link: link(), battery: battery() }
}

/// Load figures for the meters. Processor use is the change since the previous sample.
#[derive(Default, Clone, PartialEq)]
pub struct Stats {
    pub cpu: f32,
    pub memory: f32,
    pub disk: f32,
    pub temperature: Option<f32>,
    totals: (u64, u64),
}

/// The processor's own sensor; the first thermal zone is often something else.
fn temperature() -> Option<f32> {
    let chip = children("/sys/class/hwmon").find(|d| matches!(read(d.join("name")).as_str(), "k10temp" | "coretemp" | "zenpower" | "cpu_thermal"));
    let path = chip.map_or_else(|| "/sys/class/thermal/thermal_zone0/temp".into(), |d| d.join("temp1_input"));
    number(path).map(|milli| milli / 1000.0)
}

impl Stats {
    pub fn sample(&mut self) {
        let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
        let fields: Vec<u64> =
            stat.lines().next().unwrap_or("").split_whitespace().skip(1).take(8).filter_map(|v| v.parse().ok()).collect();
        if fields.len() == 8 {
            let total: u64 = fields.iter().sum();
            let idle = fields[3] + fields[4];
            let (dt, di) = (total.saturating_sub(self.totals.0), idle.saturating_sub(self.totals.1));
            if dt > 0 {
                self.cpu = 1.0 - di as f32 / dt as f32;
            }
            self.totals = (total, idle);
        }
        let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let value = |key: &str| meminfo.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse::<f32>().ok());
        if let (Some(total), Some(free)) = (value("MemTotal:"), value("MemAvailable:")) {
            self.memory = 1.0 - free / total.max(1.0);
        }
        if let Ok(fs) = rustix::fs::statvfs("/") {
            self.disk = 1.0 - fs.f_bavail as f32 / fs.f_blocks.max(1) as f32;
        }
        self.temperature = temperature();
    }
}

/// Makes a helper end when the shell does, however that happens.
pub fn tied(command: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    let tie = || rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::TERM)).map_err(Into::into);
    // SAFETY: a single system call, which is allowed between fork and exec.
    unsafe { command.pre_exec(tie) }
}

/// The output of a command, or what it complained about. Gives up after `limit` seconds.
fn output(limit: u32, args: &[&str]) -> Result<String, String> {
    let out = Command::new("timeout").arg(limit.to_string()).args(args).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).output();
    let out = out.map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    Err(said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("It did not answer").trim().trim_start_matches("Error: ").to_string())
}

/// `None` means the tool or the device is not there.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Sound {
    pub volume: Option<f32>,
    pub muted: bool,
    pub mic: Option<f32>,
    pub mic_muted: bool,
}

#[derive(Default, Clone, PartialEq, Debug)]
pub struct Radios {
    pub wifi: Option<bool>,
    pub network: Option<String>,
    pub bluetooth: Option<bool>,
    pub device: Option<String>,
    pub profile: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Network {
    pub name: String,
    pub signal: f32,
    pub secure: bool,
    pub active: bool,
    /// The password is already known.
    pub saved: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Device {
    pub address: String,
    pub name: String,
    pub connected: bool,
    pub paired: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Sink {
    pub id: u32,
    pub name: String,
    pub active: bool,
}

pub enum Reply {
    Sound(Sound),
    /// A key changed the volume or the brightness: icon, level and whether it is off.
    Level(&'static str, f32, bool),
    Brightness(Option<f32>),
    Radios(Radios),
    Networks(Vec<Network>),
    Devices(Vec<Device>),
    Sinks(Vec<Sink>),
    /// A network wants a password.
    Locked(String),
    Failed(String),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Ask {
    Sound,
    Volume(f32),
    VolumeBy(i32),
    Mute,
    Mic(f32),
    MuteMic,
    /// Mute by key, which shows on screen.
    MuteKey,
    MuteMicKey,
    Sinks,
    Use(u32),
    Brightness(Option<f32>),
    BrightnessBy(i32),
    Radios,
    Wifi(bool),
    Networks { scan: bool },
    Join(String, Option<String>),
    Leave(String),
    Bluetooth(bool),
    Devices,
    /// Look for new devices for a while.
    Scan,
    Connect(Device),
    Profile(String),
    /// Something for systemctl: suspend, reboot or poweroff.
    Machine(&'static str),
}

impl Ask {
    /// Sound and brightness have to follow the hand; the rest may take seconds.
    fn quick(&self) -> bool {
        use Ask::*;
        matches!(self, Sound | Volume(_) | VolumeBy(_) | Mute | Mic(_) | MuteMic | MuteKey | MuteMicKey | Sinks | Use(_) | Brightness(_) | BrightnessBy(_))
    }

    /// Whether `next` makes this one pointless, as while a slider is dragged.
    fn replaced_by(&self, next: &Self) -> bool {
        use Ask::*;
        self == next && !matches!(self, VolumeBy(_) | BrightnessBy(_) | Mute | MuteMic | MuteKey | MuteMicKey)
            || matches!((self, next), (Volume(_), Volume(_)) | (Mic(_), Mic(_)) | (Brightness(Some(_)), Brightness(Some(_))))
    }
}

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

/// "Volume: 0.40 [MUTED]"
fn level(text: &str) -> Option<(f32, bool)> {
    Some((text.split_whitespace().nth(1)?.parse().ok()?, text.contains("[MUTED]")))
}

fn sound() -> Sound {
    let get = |what| output(1, &["wpctl", "get-volume", what]).ok().as_deref().and_then(level);
    let (out, mic) = (get(SINK), get(SOURCE));
    Sound {
        volume: out.map(|o| o.0),
        muted: out.is_some_and(|o| o.1),
        mic: mic.map(|m| m.0),
        mic_muted: mic.is_some_and(|m| m.1),
    }
}

/// The section called "Sinks:" in what `wpctl status` prints.
fn sinks(text: &str) -> Vec<Sink> {
    let lines = text.lines().skip_while(|l| !l.trim_end().ends_with("Sinks:")).skip(1);
    lines
        .take_while(|l| !l.trim_end().ends_with(':'))
        .filter_map(|line| {
            let line = line.trim_start_matches(['│', '├', '─', '└', ' ']);
            let active = line.starts_with('*');
            let (id, name) = line.trim_start_matches(['*', ' ']).split_once(". ")?;
            let name = name.split("[vol:").next()?.trim().to_string();
            Some(Sink { id: id.parse().ok()?, name, active })
        })
        .collect()
}

/// Splits a line of `nmcli -t`, where colons inside values are escaped.
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.last_mut().expect("never empty").extend(chars.next()),
            ':' => out.push(String::new()),
            c => out.last_mut().expect("never empty").push(c),
        }
    }
    out
}

fn networks(list: &str, saved: &str) -> Vec<Network> {
    let known: Vec<String> = saved.lines().map(|l| fields(l).swap_remove(0)).collect();
    let mut out: Vec<Network> = Vec::new();
    for line in list.lines() {
        let [used, signal, security, name] = &fields(line)[..] else { continue };
        let found = Network {
            name: name.clone(),
            signal: signal.parse::<f32>().unwrap_or(0.0) / 100.0,
            secure: !security.is_empty() && security != "--",
            active: used == "*",
            saved: known.contains(name),
        };
        // One entry per name, however many stations share it.
        match out.iter_mut().find(|n| n.name == *name) {
            _ if name.is_empty() => {}
            Some(old) => {
                old.signal = old.signal.max(found.signal);
                old.active |= found.active;
            }
            None => out.push(found),
        }
    }
    out.sort_by(|a, b| (b.active, b.saved).cmp(&(a.active, a.saved)).then(b.signal.total_cmp(&a.signal)));
    out
}

/// "Device AA:BB:CC:DD:EE:FF Some name"
fn devices(text: &str) -> Vec<(String, String)> {
    let line = |l: &str| l.strip_prefix("Device ")?.split_once(' ').map(|(a, n)| (a.to_string(), n.trim().to_string()));
    text.lines().filter_map(line).collect()
}

fn paired() -> Vec<Device> {
    let list = |what| devices(&output(2, &["bluetoothctl", "devices", what]).unwrap_or_default());
    let connected = list("Connected");
    let mut out: Vec<Device> = list("Paired")
        .into_iter()
        .map(|(address, name)| Device { connected: connected.iter().any(|c| c.0 == address), paired: true, address, name })
        .collect();
    out.sort_by_key(|d| (!d.connected, d.name.to_lowercase()));
    out
}

/// Known devices, then new ones that say what they are called.
fn nearby() -> Vec<Device> {
    let mut out = paired();
    let all = devices(&output(2, &["bluetoothctl", "devices"]).unwrap_or_default());
    // Without a name the address stands in for it, written with dashes.
    let named = |(address, name): &(String, String)| *name != address.replace(':', "-");
    let new: Vec<_> = all.into_iter().filter(named).filter(|(address, _)| out.iter().all(|d| d.address != *address)).collect();
    out.extend(new.into_iter().map(|(address, name)| Device { address, name, connected: false, paired: false }));
    out
}

fn radios() -> Radios {
    let wifi = output(2, &["nmcli", "-t", "-f", "WIFI-HW,WIFI", "radio"]).ok().and_then(|s| {
        let parts = fields(s.trim());
        // "missing" is a computer without any wireless hardware.
        (parts.first()? != "missing").then(|| parts.get(1).is_some_and(|w| w == "enabled"))
    });
    let active = output(2, &["nmcli", "-t", "-f", "TYPE,NAME", "connection", "show", "--active"]).unwrap_or_default();
    let network = |kind: &str| active.lines().map(fields).find(|f| f[0].contains(kind)).and_then(|f| f.into_iter().nth(1));
    let bluetooth = output(2, &["bluetoothctl", "show"]).ok().filter(|s| s.contains("Powered:")).map(|s| s.contains("Powered: yes"));
    let device = bluetooth.filter(|on| *on).and_then(|_| paired().into_iter().find(|d| d.connected)).map(|d| d.name);
    let profile = output(2, &["powerprofilesctl", "get"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Radios { wifi, network: network("wireless").or_else(|| network("ethernet")), bluetooth, device, profile }
}

fn backlight() -> Option<(PathBuf, f32)> {
    let dir = children("/sys/class/backlight").next()?;
    let max = number(dir.join("max_brightness")).filter(|m| *m > 0.0)?;
    Some((dir, max))
}

pub fn brightness() -> Option<f32> {
    let (dir, max) = backlight()?;
    Some(number(dir.join("brightness"))? / max)
}

/// Asks the login manager, which lets whoever sits at the screen do this without extra rights.
fn set_brightness(value: f32) -> Option<f32> {
    let (dir, max) = backlight()?;
    // Never fully dark: there would be nothing left to turn it up with.
    let value = value.clamp(0.02, 1.0);
    let name = dir.file_name()?.to_string_lossy().into_owned();
    let raw = ((value * max) as u32).max(1).to_string();
    let service = ["org.freedesktop.login1", "/org/freedesktop/login1/session/auto", "org.freedesktop.login1.Session"];
    let asked = output(1, &["busctl", "call", service[0], service[1], service[2], "SetBrightness", "ssu", "backlight", &name, &raw]);
    if asked.is_err() {
        let _ = output(1, &["brightnessctl", "-c", "backlight", "set", &raw]);
    }
    Some(value)
}

/// Does what was asked. Problems come back as an error to show.
fn act(ask: Ask, replies: &Sender<Reply>) -> Result<(), String> {
    let percent = |v: f32| format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round());
    let send = |reply| {
        let _ = replies.send(reply);
    };
    let now_sound = |shown: bool| {
        let sound = sound();
        if shown {
            let icon = if sound.muted { "volume-off" } else { "volume" };
            send(Reply::Level(icon, sound.volume.unwrap_or(0.0), sound.muted));
        }
        send(Reply::Sound(sound));
    };
    match ask {
        Ask::Sound => now_sound(false),
        Ask::Volume(v) => {
            output(1, &["wpctl", "set-volume", SINK, &percent(v)])?;
            if v > 0.0 {
                output(1, &["wpctl", "set-mute", SINK, "0"])?;
            }
        }
        Ask::VolumeBy(by) => {
            let step = format!("{}%{}", by.abs(), if by > 0 { '+' } else { '-' });
            output(1, &["wpctl", "set-volume", "-l", "1", SINK, &step])?;
            if by > 0 {
                output(1, &["wpctl", "set-mute", SINK, "0"])?;
            }
            now_sound(true);
        }
        Ask::Mute | Ask::MuteKey => {
            output(1, &["wpctl", "set-mute", SINK, "toggle"])?;
            now_sound(ask == Ask::MuteKey);
        }
        Ask::Mic(v) => {
            output(1, &["wpctl", "set-volume", SOURCE, &percent(v)])?;
        }
        Ask::MuteMic | Ask::MuteMicKey => {
            output(1, &["wpctl", "set-mute", SOURCE, "toggle"])?;
            let sound = sound();
            if ask == Ask::MuteMicKey {
                send(Reply::Level(if sound.mic_muted { "mic-off" } else { "mic" }, sound.mic.unwrap_or(0.0), sound.mic_muted));
            }
            send(Reply::Sound(sound));
        }
        Ask::Sinks => send(Reply::Sinks(sinks(&output(1, &["wpctl", "status"])?))),
        Ask::Use(id) => {
            output(1, &["wpctl", "set-default", &id.to_string()])?;
            send(Reply::Sinks(sinks(&output(1, &["wpctl", "status"])?)));
            now_sound(false);
        }
        Ask::Brightness(None) => send(Reply::Brightness(brightness())),
        Ask::Brightness(Some(v)) => {
            set_brightness(v);
        }
        Ask::BrightnessBy(by) => {
            let value = set_brightness(brightness().unwrap_or(1.0) + by as f32 / 100.0);
            if let Some(value) = value {
                send(Reply::Level("sun", value, false));
            }
            send(Reply::Brightness(value));
        }
        Ask::Radios => send(Reply::Radios(radios())),
        Ask::Wifi(on) => {
            output(5, &["nmcli", "radio", "wifi", if on { "on" } else { "off" }])?;
            send(Reply::Radios(radios()));
        }
        Ask::Networks { scan } => {
            let list = |scan: bool| {
                let rescan = if scan { "yes" } else { "no" };
                output(15, &["nmcli", "-t", "-f", "IN-USE,SIGNAL,SECURITY,SSID", "device", "wifi", "list", "--rescan", rescan])
            };
            let saved = output(2, &["nmcli", "-t", "-f", "NAME", "connection", "show"]).unwrap_or_default();
            // What is already known shows at once; the scan takes a few seconds.
            send(Reply::Networks(networks(&list(false)?, &saved)));
            if scan {
                send(Reply::Networks(networks(&list(true)?, &saved)));
            }
        }
        Ask::Join(name, password) => {
            let mut args = vec!["nmcli", "device", "wifi", "connect", &name];
            if let Some(password) = &password {
                args.extend(["password", password]);
            }
            match output(40, &args) {
                Err(err) if err.contains("ecrets were required") || err.contains("password") => send(Reply::Locked(name)),
                other => {
                    other?;
                }
            }
            send(Reply::Radios(radios()));
            return act(Ask::Networks { scan: false }, replies);
        }
        Ask::Leave(name) => {
            output(10, &["nmcli", "connection", "down", "id", &name])?;
            send(Reply::Radios(radios()));
            return act(Ask::Networks { scan: false }, replies);
        }
        Ask::Bluetooth(on) => {
            // A radio switched off by a key or in flight mode does not power up until unblocked.
            if on {
                let _ = output(2, &["rfkill", "unblock", "bluetooth"]);
            }
            output(5, &["bluetoothctl", "power", if on { "on" } else { "off" }])?;
            send(Reply::Radios(radios()));
            send(Reply::Devices(paired()));
        }
        Ask::Devices => send(Reply::Devices(paired())),
        Ask::Scan => {
            // Finding nothing new is not worth a message.
            let _ = output(12, &["bluetoothctl", "--timeout", "9", "scan", "on"]);
            send(Reply::Devices(nearby()));
        }
        Ask::Connect(device) => {
            let address = device.address.as_str();
            let done = match (device.paired, device.connected) {
                (_, true) => output(10, &["bluetoothctl", "disconnect", address]),
                (true, _) => output(20, &["bluetoothctl", "connect", address]),
                _ => output(30, &["bluetoothctl", "pair", address]).and_then(|_| {
                    let _ = output(5, &["bluetoothctl", "trust", address]);
                    output(20, &["bluetoothctl", "connect", address])
                }),
            };
            send(Reply::Devices(paired()));
            send(Reply::Radios(radios()));
            done.map_err(|err| match err {
                // What BlueZ says for a device that is off or out of reach.
                e if ["timeout", "refused", "host-down", "not available"].iter().any(|w| e.contains(w)) => format!("{} did not answer. Is it on and nearby?", device.name),
                e => e.replace("org.bluez.Error.", ""),
            })?;
        }
        Ask::Profile(name) => {
            output(2, &["powerprofilesctl", "set", &name])?;
            send(Reply::Radios(radios()));
        }
        Ask::Machine(what) => {
            output(20, &["systemctl", what])?;
        }
    }
    Ok(())
}

pub struct System {
    quick: mpsc::Sender<Ask>,
    slow: mpsc::Sender<Ask>,
}

impl System {
    pub fn start(replies: Sender<Reply>) -> Self {
        let worker = |replies: Sender<Reply>| {
            let (sender, asked) = mpsc::channel::<Ask>();
            std::thread::spawn(move || {
                while let Ok(first) = asked.recv() {
                    let mut waiting = vec![first];
                    waiting.extend(asked.try_iter());
                    for i in 0..waiting.len() {
                        if waiting[i + 1..].iter().any(|later| waiting[i].replaced_by(later)) {
                            continue;
                        }
                        if let Err(err) = act(waiting[i].clone(), &replies) {
                            let _ = replies.send(Reply::Failed(err));
                        }
                    }
                }
            });
            sender
        };
        let system = Self { quick: worker(replies.clone()), slow: worker(replies) };
        system.watch_sound();
        system
    }

    pub fn ask(&self, ask: Ask) {
        let _ = if ask.quick() { self.quick.send(ask) } else { self.slow.send(ask) };
    }

    /// Follows volume changes made elsewhere, such as in a player or on a headset.
    fn watch_sound(&self) {
        let sender = self.quick.clone();
        std::thread::spawn(move || loop {
            if sender.send(Ask::Sound).is_err() {
                return;
            }
            let mut command = Command::new("pactl");
            command.arg("subscribe").env("LC_ALL", "C").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            let child = tied(&mut command).spawn();
            let Ok(mut child) = child else {
                std::thread::sleep(Duration::from_secs(5));
                continue;
            };
            for line in child.stdout.take().into_iter().flat_map(|out| BufReader::new(out).lines()).map_while(Result::ok) {
                // Streams come and go with every notification sound; only the devices matter.
                if [" on sink #", " on source #", " on server"].iter().any(|w| line.contains(w)) && sender.send(Ask::Sound).is_err() {
                    let _ = child.kill();
                    return;
                }
            }
            let _ = child.wait();
            std::thread::sleep(Duration::from_secs(5));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_tools_print() {
        assert_eq!(level("Volume: 0.54 [MUTED]\n"), Some((0.54, true)));
        let status = "Audio\n ├─ Devices:\n │      54. Camera   [alsa]\n │  \n ├─ Sinks:\n │      78. K66 Digital Stereo (IEC958)         [vol: 0.40]\n │  *  212. My. Headset      [vol: 0.54 MUTED]\n │  \n ├─ Sources:\n │      79. Mic [vol: 1.00]\n";
        let found = sinks(status);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1], Sink { id: 212, name: "My. Headset".into(), active: true });

        let list = networks(" :40:WPA2:Home\\: upstairs\n*:80:WPA2:Home\\: upstairs\n :90::Cafe\n :99:WPA2:\n", "Home\\: upstairs\nWired\n");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], Network { name: "Home: upstairs".into(), signal: 0.8, secure: true, active: true, saved: true });
        assert!(!list[1].secure);

        assert_eq!(devices("Device AA:BB Big Speaker\nnoise"), [("AA:BB".to_string(), "Big Speaker".to_string())]);
    }

    #[test]
    fn slider_steps_collapse_but_key_presses_do_not() {
        assert!(Ask::Volume(0.1).replaced_by(&Ask::Volume(0.2)));
        assert!(Ask::Sound.replaced_by(&Ask::Sound));
        assert!(!Ask::VolumeBy(5).replaced_by(&Ask::VolumeBy(5)));
        assert!(!Ask::MuteKey.replaced_by(&Ask::MuteKey));
    }
}
