//! The login screen. It looks like the lock screen, and also asks who it is, which desktop to
//! start and which keyboard this is, and can turn the computer off. greetd checks the passwords
//! and starts the session; `liten-comp --greeter` is what we run in.

mod talk;
mod who;

use std::{
    process::Command,
    time::{Duration, Instant},
};

use liten_draw::{
    alpha,
    config::{layout_name, Config, OPTIONS},
    greeter, icon,
    lock::User,
    theme, Sheet, Text, Weight,
};
use liten_lock::{
    back::{Back, Source},
    look::{faded, Hit, Look, Slide, WHITE},
    pam::{self, Secret},
    stage::{self, Act, CursorIcon, KeyEvent, Keysym, Modifiers},
};
use liten_win::{channel, Rect, Sender};
use talk::{Attempt, Said};
use who::{Memory, Person, Session};

/// How long it waits for somebody who does nothing.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long a button that turns things off waits for the second click.
const SURE: Duration = Duration::from_secs(5);
const ROW: f32 = 68.0;

enum News {
    /// A wallpaper has been read, for the person it was meant for.
    Source(Option<usize>, Source),
    /// What greetd says about an attempt.
    Said(u32, Said),
    /// The computer would not sleep or turn off.
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    People,
    /// The name of somebody who is not on the list.
    Name,
    Password,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Power {
    Sleep,
    Restart,
    Off,
}

/// What can be clicked, besides the password.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Go {
    Person(usize),
    /// More people than there is room for.
    More,
    Unlisted,
    People,
    Sessions,
    Session(usize),
    Layouts,
    Layout(usize),
    Power(Power),
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Sessions,
    Layouts,
}

struct Greeter {
    look: Look,
    /// The settings of whoever is chosen.
    config: Config,
    people: Vec<Person>,
    chosen: Option<usize>,
    sessions: Vec<Session>,
    session: usize,
    /// Somebody picked this one just now, so it stays whoever logs in.
    session_picked: bool,
    layout: String,
    layout_picked: bool,
    memory: Memory,
    page: Page,
    /// The first person on show.
    first: usize,
    menu: Option<Menu>,
    /// Where the keyboard is, when that is not the password.
    focus: Option<Go>,
    over: Option<Go>,
    hits: Vec<(Rect, Go)>,
    sure: Option<(Power, Instant)>,
    attempt: Option<Attempt>,
    /// Counts attempts, as an old one may still have something to say.
    number: u32,
    /// Given before anybody asked for it.
    early: Option<Secret>,
    /// Whether this attempt got an answer from the user.
    answered: bool,
    /// What the system said about the attempt so far.
    warning: Option<String>,
    source: Option<Source>,
    /// The session is on its way, and there is nothing left to choose.
    starting: bool,
    typed: Instant,
    news: Sender<News>,
    open: bool,
}

/// The colours of somebody on a dark theme, which is the one that suits white text.
fn dress(config: &Config) {
    let same = ["accent", "wallpaper", "wallpaper_file"].map(|k| format!("{k} = {}\n", config.get(k)));
    liten_draw::apply(&Config::parse(&format!("theme = dark\n{}", same.concat())));
}

fn nobody() -> User {
    User { login: String::new(), name: "Who is logging in?".into() }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // For install.sh: has the login screen look like the desktop of whoever runs this.
    if std::env::args().nth(1).as_deref() == Some("--share") {
        return Ok(greeter::share(&Config::load())?);
    }
    pam::keep_to_ourselves();
    let people = who::people();
    let sessions = who::sessions();
    let memory = Memory::load();
    let (news, inbox) = channel();
    let mut look = Look::new(Text::load()?, nobody(), None, true);
    look.hint = "Press any key to log in";
    // There is a button of our own for that.
    look.can_sleep = false;
    let last = people.iter().position(|p| Some(p.user.login.as_str()) == memory.last()).or((!people.is_empty()).then_some(0));
    let mut greeter = Greeter {
        look,
        config: Config::parse(""),
        chosen: None,
        sessions,
        session: 0,
        session_picked: false,
        layout: String::new(),
        layout_picked: false,
        memory,
        page: Page::People,
        first: 0,
        menu: None,
        focus: None,
        over: None,
        hits: Vec::new(),
        sure: None,
        attempt: None,
        number: 0,
        early: None,
        answered: false,
        warning: None,
        source: Some(Source::Plain),
        starting: false,
        typed: Instant::now(),
        news,
        open: false,
        people,
    };
    match last {
        Some(last) => {
            greeter.become_like(last);
            // Read right away: better a moment later than with a flash of something else.
            greeter.source = Some(open(&greeter.people[last].look));
        }
        None => dress(&greeter.config),
    }
    greeter.go_home();
    let animated = greeter.config.on("animations");
    stage::run(greeter, animated, inbox)
}

fn open(look: &greeter::Look) -> Source {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Source::open(&greeter::behind(look), 2560))).unwrap_or(Source::Plain)
}

impl Greeter {
    /// Takes on the looks and habits of somebody.
    fn become_like(&mut self, who: usize) {
        let person = &self.people[who];
        self.config = person.look.config.clone();
        dress(&self.config);
        self.look.animated = self.config.on("animations");
        self.look.clock.clear();
        if !self.layout_picked {
            self.layout = person.look.config.get("layout").into();
        }
        self.pick_session(&person.user.login.clone());
        if let Err(err) = greeter::wear(&self.people[who].look, &self.layout) {
            eprintln!("liten-greet: could not keep the settings: {err}");
        }
        if self.chosen != Some(who) {
            self.chosen = Some(who);
            let (look, news) = (self.people[who].look.clone(), self.news.clone());
            std::thread::spawn(move || news.send(News::Source(Some(who), open(&look))));
        }
    }

    /// The desktop somebody had last, unless another one was picked.
    fn pick_session(&mut self, login: &str) {
        if !self.session_picked {
            let last = self.memory.session(login);
            self.session = self.sessions.iter().position(|s| Some(s.id.as_str()) == last).unwrap_or(0);
        }
    }

    /// Where it all begins: the list of people, or the only one there is.
    fn go_home(&mut self) {
        self.give_up();
        self.first = 0;
        match self.people.len() {
            0 => self.ask_name(),
            1 => self.choose(0, false),
            _ => {
                self.page = Page::People;
                self.focus = Some(Go::Person(self.chosen.unwrap_or(0)));
            }
        }
    }

    fn ask_name(&mut self) {
        self.give_up();
        self.page = Page::Name;
        self.look.user = nobody();
        self.look.face = None;
        self.look.prompt = "Username".into();
        self.look.hidden = false;
    }

    fn choose(&mut self, who: usize, begin: bool) {
        self.give_up();
        self.become_like(who);
        self.look.user = self.people[who].user.clone();
        self.look.face = self.people[who].face.clone();
        self.ask_password(begin);
    }

    fn ask_password(&mut self, begin: bool) {
        self.page = Page::Password;
        self.look.prompt = "Password".into();
        self.look.hidden = true;
        if begin {
            self.begin();
        }
    }

    /// Forgets everything about the attempt.
    fn give_up(&mut self) {
        // Stays around for the next one to wait for, but nobody listens to it any more.
        self.number += 1;
        if let Some(attempt) = &mut self.attempt {
            attempt.quit();
        }
        self.early = None;
        self.answered = false;
        self.warning = None;
        self.focus = None;
        self.menu = None;
        let look = &mut self.look;
        (look.password, look.checking, look.message, look.say, look.reveal) = (Secret::default(), None, None, None, false);
    }

    fn begin(&mut self) {
        self.number += 1;
        self.answered = false;
        self.warning = None;
        let (number, news) = (self.number, self.news.clone());
        let before = self.attempt.take();
        self.attempt = Some(Attempt::new(&self.look.user.login, before, move |said| {
            let _ = news.send(News::Said(number, said));
        }));
    }

    fn waiting(&self) -> bool {
        self.attempt.as_ref().is_some_and(|a| a.asked)
    }

    fn submit(&mut self) {
        if self.look.checking.is_some() {
            return;
        }
        if self.page == Page::Name {
            let login = self.look.password.text().trim().to_string();
            if login.is_empty() {
                return;
            }
            // It may be somebody we know after all.
            if let Some(who) = self.people.iter().position(|p| p.user.login == login) {
                return self.choose(who, true);
            }
            self.give_up();
            self.pick_session(&login);
            self.look.user = User { name: login.clone(), login };
            return self.ask_password(true);
        }
        let answer = self.look.hand_in();
        self.look.say = None;
        if self.waiting() {
            self.answer(answer);
        } else {
            self.early = Some(answer);
            if self.attempt.as_ref().is_none_or(|a| a.over) {
                self.begin();
            }
        }
    }

    fn answer(&mut self, answer: Secret) {
        self.answered = true;
        if let Some(attempt) = &mut self.attempt {
            attempt.answer(answer);
        }
    }

    fn said(&mut self, said: Said) {
        self.typed = Instant::now();
        if let Some(attempt) = &mut self.attempt {
            attempt.asked = matches!(said, Said::Ask(..));
            attempt.over = matches!(said, Said::No(_) | Said::Broken(_));
        }
        match said {
            Said::Ask(prompt, hidden) => {
                let early = self.early.take();
                // Only a secret was ever typed early.
                if let Some(early) = early.filter(|_| hidden) {
                    return self.answer(early);
                }
                let look = &mut self.look;
                if look.checking.take().is_some() || !hidden {
                    // Those were the dots of the last answer, or a password about to be shown.
                    look.password = Secret::default();
                }
                look.reveal = false;
                look.hidden = hidden;
                let prompt = prompt.trim().trim_end_matches([':', ' ']);
                look.prompt = if prompt.is_empty() { "Password".into() } else { prompt.into() };
            }
            Said::Tell(text, bad) => {
                if bad {
                    self.warning = Some(text);
                } else if !text.is_empty() {
                    self.look.say = Some(text);
                }
            }
            Said::Ready => self.start(),
            Said::Started => self.open = true,
            Said::No(why) => {
                let tried = self.answered && !self.starting;
                self.starting = false;
                self.look.refuse(self.warning.take().unwrap_or_else(|| explain(&why)));
                self.look.hidden = true;
                self.look.prompt = "Password".into();
                self.look.reveal = false;
                self.early = None;
                // Without anybody having done anything this would go on forever.
                if tried {
                    self.begin();
                }
            }
            Said::Broken(why) => {
                eprintln!("liten-greet: {why}");
                self.starting = false;
                self.early = None;
                self.look.refuse(self.warning.take().unwrap_or_else(|| format!("Logging in does not work: {why}")));
            }
        }
    }

    /// The system said yes.
    fn start(&mut self) {
        let Some(session) = self.sessions.get(self.session).cloned() else {
            self.give_up();
            return self.look.refuse("There is no desktop to log in to".into());
        };
        // Everything looks like this again next time.
        let login = self.look.user.login.clone();
        let mut kept = self.memory.keep(&login, &session.id);
        if let Some(person) = self.people.iter().find(|p| p.user.login == login) {
            kept = kept.and(greeter::wear_displays(&person.look));
        }
        if let Err(err) = kept {
            eprintln!("liten-greet: could not remember who logged in: {err}");
        }
        self.look.checking.get_or_insert_with(Instant::now);
        self.starting = true;
        if let Some(attempt) = &self.attempt {
            attempt.start(session.command(), session.env());
        }
    }

    fn raise(&mut self) {
        if !self.look.raised {
            self.look.raise(true);
            if self.page == Page::Password && self.attempt.as_ref().is_none_or(|a| a.over) {
                self.begin();
            }
        }
    }

    fn lower(&mut self) {
        self.look.raise(false);
        self.go_home();
    }

    fn act(&mut self, go: Go) {
        let menu = self.menu.take();
        let sure = self.sure.take();
        match go {
            Go::Person(who) => self.choose(who, true),
            Go::More => {
                let rows = self.hits.iter().filter(|h| matches!(h.1, Go::Person(_))).count().max(1);
                self.first = if self.first + rows < self.people.len() { self.first + rows } else { 0 };
                self.focus = Some(Go::Person(self.first));
            }
            Go::Unlisted => self.ask_name(),
            Go::People => self.go_home(),
            Go::Sessions => self.menu = (menu != Some(Menu::Sessions)).then_some(Menu::Sessions),
            Go::Layouts => self.menu = (menu != Some(Menu::Layouts)).then_some(Menu::Layouts),
            Go::Session(n) => {
                (self.session, self.session_picked) = (n, true);
                self.focus = None;
            }
            Go::Layout(n) => {
                self.layout = layouts()[n].into();
                self.layout_picked = true;
                self.focus = None;
                let same = greeter::look_of("", 0);
                let look = self.chosen.map_or(&same, |who| &self.people[who].look);
                if let Err(err) = greeter::wear(look, &self.layout) {
                    self.look.message = Some(format!("The keyboard could not be changed: {err}"));
                }
            }
            Go::Power(power) => {
                if power == Power::Sleep || sure.is_some_and(|s| s.0 == power && s.1.elapsed() < SURE) {
                    self.power(power);
                } else {
                    self.sure = Some((power, Instant::now()));
                }
            }
        }
        if self.menu.is_some() {
            self.focus = Some(match go {
                Go::Sessions => Go::Session(self.session),
                _ => Go::Layout(layouts().iter().position(|l| *l == self.layout).unwrap_or(0)),
            });
        }
        // On the list there is always somebody to press Enter for.
        if self.page == Page::People && self.focus.is_none() {
            self.focus = Some(Go::Person(self.chosen.unwrap_or(0)));
        }
    }

    fn power(&mut self, power: Power) {
        // In a window on somebody's desktop, for a look at it.
        if std::env::var_os("LITEN_NESTED").is_some() {
            self.look.message = Some("That only works on the real login screen".into());
            return;
        }
        let what = match power {
            Power::Sleep => "suspend",
            Power::Restart => "reboot",
            Power::Off => "poweroff",
        };
        if power == Power::Sleep {
            self.lower();
        }
        let news = self.news.clone();
        std::thread::spawn(move || {
            let why = match Command::new("systemctl").args(["--no-ask-password", what]).output() {
                Ok(done) if done.status.success() => return,
                Ok(done) => String::from_utf8_lossy(&done.stderr).trim().to_string(),
                Err(err) => err.to_string(),
            };
            let _ = news.send(News::Failed(why));
        });
    }

    /// Goes to the next thing there is to press, or the one before.
    fn step(&mut self, back: bool) {
        // The password is one of them, except where there is none.
        let mut all: Vec<Option<Go>> = self.hits.iter().map(|h| Some(h.1)).collect();
        if self.menu.is_none() && self.page != Page::People {
            all.insert(0, None);
        }
        if all.is_empty() {
            return;
        }
        let n = all.len();
        let next = match all.iter().position(|a| *a == self.focus) {
            Some(at) => (at + if back { n - 1 } else { 1 }) % n,
            None => 0,
        };
        self.focus = all[next];
    }

    /// Up and down in a list.
    fn walk(&mut self, up: bool) {
        let by = |at: usize, count: usize| if up { at.saturating_sub(1) } else { (at + 1).min(count.saturating_sub(1)) };
        self.focus = Some(match self.focus {
            Some(Go::Person(at)) => Go::Person(by(at, self.people.len())),
            Some(Go::Session(at)) => Go::Session(by(at, self.sessions.len())),
            Some(Go::Layout(at)) => Go::Layout(by(at, layouts().len())),
            _ => return self.step(up),
        });
    }

    fn hit(&self, at: Option<(f32, f32)>) -> Option<Go> {
        let (x, y) = at.filter(|_| self.look.raised)?;
        // What is on top was drawn last.
        self.hits.iter().rev().find(|(r, _)| r.has(x, y)).map(|h| h.1)
    }

    // How it looks

    fn hot(&self, go: Go) -> bool {
        self.over == Some(go) || self.focus == Some(go)
    }

    /// Something to press, brighter when it is about to be.
    fn button(&mut self, p: &mut Sheet, r: Rect, round: f32, go: Go, plain: bool, opacity: f32) {
        let hot = self.hot(go);
        if hot || !plain {
            r.fill(p, round, faded(alpha(WHITE, if hot { 70 } else { 36 }), opacity));
        }
        if self.focus == Some(go) {
            r.outline(p, round, 1.5, faded(alpha(WHITE, 190), opacity));
        }
        self.hits.push((r, go));
    }

    fn link(&mut self, p: &mut Sheet, label: &str, (x, y): (f32, f32), go: Go, opacity: f32) {
        let wide = self.look.text.width(label, 13.0) + 32.0;
        self.button(p, Rect::new(x - wide / 2.0, y - 16.0, wide, 32.0), 16.0, go, true, opacity);
        self.look.line(p, label, x, y, 13.0, faded(WHITE, 0.85), Weight::Regular, opacity);
    }

    fn draw_people(&mut self, p: &mut Sheet, opacity: f32, dy: f32) {
        let (w, h) = (p.width(), p.height());
        self.look.draw_top(p, opacity);
        let rows = (((h - 260.0) / ROW) as usize).clamp(1, self.people.len());
        if let Some(Go::Person(at)) = self.focus {
            self.first = self.first.clamp((at + 1).saturating_sub(rows), at);
        }
        self.first = self.first.min(self.people.len() - 1);
        let shown = rows.min(self.people.len() - self.first);
        let wide = 340.0f32.min(w - 48.0);
        let x = w / 2.0 - wide / 2.0;
        let mut y = (h * 0.46 - rows as f32 * ROW / 2.0).max(70.0) + dy;
        for who in self.first..self.first + shown {
            let r = Rect::new(x, y, wide, ROW - 8.0);
            self.button(p, r, 18.0, Go::Person(who), false, opacity);
            let person = &self.people[who];
            self.look.portrait(p, &person.user.name, person.face.as_ref(), (r.x + 34.0, r.mid().1), 20.0, opacity);
            let text = &self.look.text;
            text.bold(p, &text.fit(&person.user.name, 15.0, wide - 84.0), r.x + 68.0, r.mid().1, 15.0, faded(WHITE, opacity));
            y += ROW;
        }
        y += 14.0;
        if rows < self.people.len() {
            self.link(p, "Show more", (w / 2.0, y), Go::More, opacity);
            y += 38.0;
        }
        self.link(p, "Not listed?", (w / 2.0, y), Go::Unlisted, opacity);
        if let Some(message) = &self.look.message {
            self.look.line(p, message, w / 2.0, y + 36.0, 13.0, WHITE, Weight::Regular, opacity);
        }
    }

    /// The desktop and the keyboard on the left, and what turns the computer off on the right.
    fn draw_corners(&mut self, p: &mut Sheet, back: Option<&Back>, opacity: f32) {
        let (w, h) = (p.width(), p.height());
        let y = h - 66.0;
        let round = [(Power::Off, "power", "Power off"), (Power::Restart, "restart", "Restart"), (Power::Sleep, "moon", "Sleep")];
        let mut x = w - 24.0;
        let mut label = None;
        for (power, symbol, name) in round {
            x -= 42.0;
            let r = Rect::new(x, y, 42.0, 42.0);
            let sure = self.sure.is_some_and(|s| s.0 == power);
            if sure {
                r.fill(p, 21.0, faded(theme().danger, opacity));
            }
            if sure {
                label = Some(format!("{name}? Press again"));
            } else if self.hot(Go::Power(power)) && label.is_none() {
                label = Some(name.to_string());
            }
            self.button(p, r, 21.0, Go::Power(power), false, opacity);
            icon(p, symbol, r.mid().0, r.mid().1, 19.0, faded(WHITE, opacity));
            x -= 10.0;
        }
        if let Some(label) = label {
            self.look.text.right(p, &label, w - 26.0, y - 16.0, 13.0, faded(WHITE, opacity));
        }

        // On a narrow display only the pictures are left.
        let room = (x - 24.0 - 10.0) / 2.0;
        let mut x = 24.0;
        let session = self.sessions.get(self.session).filter(|_| self.sessions.len() > 1).map(|s| s.name.clone());
        let pills = [(session, "window", Go::Sessions, Menu::Sessions), (Some(layout_name(&self.layout).to_string()), "keyboard", Go::Layouts, Menu::Layouts)];
        let mut anchor = None;
        for (name, symbol, go, menu) in pills {
            let Some(name) = name else { continue };
            let name = if room > 110.0 { self.look.text.fit(&name, 13.0, room - 62.0) } else { String::new() };
            let wide = if name.is_empty() { 42.0 } else { self.look.text.width(&name, 13.0) + 62.0 };
            let r = Rect::new(x, y, wide, 42.0);
            self.button(p, r, 21.0, go, false, opacity);
            icon(p, symbol, x + 21.0, r.mid().1, 17.0, faded(WHITE, opacity));
            if !name.is_empty() {
                self.look.text.draw(p, &name, x + 38.0, r.mid().1, 13.0, faded(WHITE, opacity));
            }
            if self.menu == Some(menu) {
                anchor = Some((menu, x));
            }
            x += wide + 10.0;
        }
        if let Some((menu, x)) = anchor {
            self.draw_menu(p, back, menu, x, y - 10.0, opacity);
        }
    }

    fn draw_menu(&mut self, p: &mut Sheet, back: Option<&Back>, menu: Menu, x: f32, bottom: f32, opacity: f32) {
        let rows: Vec<(String, Go, bool)> = match menu {
            Menu::Sessions => self.sessions.iter().enumerate().map(|(i, s)| (s.name.clone(), Go::Session(i), i == self.session)).collect(),
            Menu::Layouts => layouts().iter().enumerate().map(|(i, l)| (layout_name(l).into(), Go::Layout(i), *l == self.layout)).collect(),
        };
        // Everything fits, if need be closer together.
        let tall = ((bottom - 60.0) / rows.len() as f32).clamp(18.0, 36.0);
        let wide = rows.iter().map(|r| self.look.text.width(&r.0, 13.5)).fold(150.0, f32::max) + 64.0;
        let all = Rect::new(x.min(p.width() - wide - 12.0).max(12.0), bottom - tall * rows.len() as f32 - 12.0, wide, tall * rows.len() as f32 + 12.0);
        self.look.sheet(p, back, all, 18.0, opacity);
        all.fill(p, 18.0, faded([20, 21, 29, 150], opacity));
        // Nothing else can be pressed while it is there.
        self.hits.clear();
        for (i, (name, go, on)) in rows.into_iter().enumerate() {
            let r = Rect::new(all.x + 6.0, all.y + 6.0 + i as f32 * tall, wide - 12.0, tall);
            self.button(p, r, 12.0f32.min(tall / 2.0), go, true, opacity);
            self.look.text.draw(p, &name, r.x + 14.0, r.mid().1, 13.5, faded(WHITE, opacity));
            if on {
                icon(p, "check", r.right() - 18.0, r.mid().1, 15.0, faded(WHITE, opacity));
            }
        }
    }
}

fn layouts() -> &'static [&'static str] {
    OPTIONS.iter().find(|o| o.0 == "layout").map_or(&[], |o| o.3)
}

/// What PAM means, for people.
fn explain(why: &str) -> String {
    let has = |words: &[&str]| words.iter().any(|w| why.contains(w));
    if has(&["ACCT_EXPIRED"]) {
        "This account has expired".into()
    } else if has(&["NEW_AUTHTOK_REQD", "AUTHTOK_EXPIRED"]) {
        "The password has expired. Change it in a text console first".into()
    } else if has(&["MAXTRIES"]) {
        "Too many wrong passwords. Try again later".into()
    } else if has(&["PERM_DENIED"]) {
        "This account may not log in".into()
    } else {
        "That password did not work".into()
    }
}

impl Act for Greeter {
    type News = News;

    fn hear(&mut self, news: News) {
        match news {
            News::Source(who, source) if who == self.chosen => self.source = Some(source),
            News::Said(number, said) if number == self.number => self.said(said),
            News::Failed(why) => self.look.message = Some(format!("That did not work: {why}")),
            _ => {}
        }
    }

    fn key(&mut self, key: &KeyEvent, held: &Modifiers, repeat: bool) {
        self.typed = Instant::now();
        if self.starting {
            return;
        }
        let enter = matches!(key.keysym, Keysym::Return | Keysym::KP_Enter);
        if !self.look.raised {
            // The first letter of a password counts, and otherwise it is just a key.
            if key.keysym != Keysym::Escape && !repeat {
                if self.page == Page::Password && !enter {
                    self.look.typed(key, held);
                }
                self.raise();
            }
            return;
        }
        let shift = held.shift;
        match key.keysym {
            Keysym::Escape if self.menu.is_some() => (self.menu, self.focus) = (None, None),
            Keysym::Escape if self.sure.is_some() => self.sure = None,
            // Also gets out of a password that takes forever to check.
            Keysym::Escape if self.look.password.is_empty() || self.look.checking.is_some() => {
                if self.page != Page::People && self.people.len() > 1 { self.go_home() } else { self.lower() }
            }
            Keysym::Tab | Keysym::ISO_Left_Tab => self.step(shift || key.keysym == Keysym::ISO_Left_Tab),
            Keysym::Up | Keysym::Down => self.walk(key.keysym == Keysym::Up),
            Keysym::Left | Keysym::Right if self.focus.is_some() => self.step(key.keysym == Keysym::Left),
            Keysym::Return | Keysym::KP_Enter | Keysym::space if self.focus.is_some() => {
                if let Some(go) = self.focus.filter(|_| !repeat) {
                    self.act(go);
                }
            }
            _ if enter => {
                if !repeat {
                    self.submit();
                }
            }
            _ if self.page == Page::People || self.look.checking.is_some() || self.menu.is_some() => {}
            _ => {
                self.focus = None;
                self.look.typed(key, held);
            }
        }
        if self.page == Page::People && self.focus.is_none() {
            self.focus = Some(Go::Person(self.chosen.unwrap_or(0)));
        }
    }

    fn caps(&mut self, on: bool) {
        self.look.caps = on;
    }

    fn point(&mut self, at: Option<(f32, f32)>) -> bool {
        let over = self.hit(at);
        let hit = at.filter(|_| over.is_none() && self.menu.is_none()).and_then(|(x, y)| self.look.hit(x, y));
        let changed = self.over != over || self.look.hover != hit;
        (self.over, self.look.hover) = (over, hit);
        changed
    }

    fn press(&mut self, at: Option<(f32, f32)>) -> bool {
        self.typed = Instant::now();
        if self.starting {
            return true;
        }
        if !self.look.raised {
            self.raise();
            return false;
        }
        if let Some(go) = self.hit(at) {
            self.act(go);
            return true;
        }
        if self.menu.take().is_some() || self.sure.take().is_some() {
            self.focus = None;
            return true;
        }
        match at.and_then(|(x, y)| self.look.hit(x, y)) {
            Some(Hit::Submit) => self.submit(),
            Some(Hit::Reveal) => self.look.reveal = !self.look.reveal,
            _ => return false,
        }
        true
    }

    fn cursor(&self) -> Option<CursorIcon> {
        let over = self.over.is_some() || self.look.hover.is_some();
        self.look.raised.then_some(if over { CursorIcon::Pointer } else { CursorIcon::Default })
    }

    fn tick(&mut self) -> bool {
        let mut changed = self.look.tell_time(self.config.get("clock") == "12h");
        if self.sure.is_some_and(|s| s.1.elapsed() > SURE) {
            self.sure = None;
            changed = true;
        }
        if self.look.raised && self.look.checking.is_none() && self.typed.elapsed() > PATIENCE {
            self.lower();
            changed = true;
        }
        changed
    }

    fn behind(&mut self) -> Option<Source> {
        self.source.take()
    }

    fn slide(&self) -> Slide {
        self.look.slide
    }

    fn moving(&self) -> bool {
        self.look.moving()
    }

    fn draw(&mut self, p: &mut Sheet, back: Option<&Back>, t: f32) {
        self.hits.clear();
        self.look.hits.clear();
        if t < 1.0 {
            self.look.draw_clock(p, back, 1.0 - t, -36.0 * t);
        }
        if t > 0.0 {
            let dy = 28.0 * (1.0 - t);
            if self.page == Page::People {
                self.draw_people(p, t, dy);
            } else {
                let y = self.look.draw_login(p, t, dy, back.is_none());
                let (label, go) = match (self.page, self.people.len()) {
                    (Page::Password, 1) if self.people[0].user == self.look.user => ("Not listed?", Go::Unlisted),
                    (_, 0) => ("Not listed?", Go::Unlisted),
                    _ => ("Choose another user", Go::People),
                };
                if !(self.page == Page::Name && self.people.is_empty()) {
                    let label = if go == Go::People && self.people.len() == 1 { "Back" } else { label };
                    self.link(p, label, (p.width() / 2.0, y + 22.0), go, t);
                }
            }
            self.draw_corners(p, back, t);
        }
        self.look.draw_battery(p);
    }

    fn open(&self) -> bool {
        self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_wrong_in_words() {
        assert_eq!(explain("acct_mgmt: ACCT_EXPIRED"), "This account has expired");
        assert_eq!(explain("pam_authenticate: AUTH_ERR"), "That password did not work");
    }
}
