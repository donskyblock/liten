//! The lock screen. At first only the wallpaper with a clock and what is new; any key brings up
//! the password.
//!
//! The compositor keeps the screen locked until this program says otherwise, also when it
//! crashes, so nothing here has to defend the desktop. What it must never do is to say that it is
//! `open` for any other reason than that the system said yes.

use std::time::{Duration, Instant};

use liten_draw::{
    config::Config,
    lock::{self, Behind, Notices},
    Sheet, Text,
};
use liten_lock::{
    back::{Back, Source},
    look::{Hit, Look, Slide},
    pam::{self, Answer, Secret},
    stage::{self, Act, CursorIcon, KeyEvent, Keysym, Modifiers},
};
use liten_win::{channel, Sender};

/// How long the password stays on show with nobody typing.
const PATIENCE: Duration = Duration::from_secs(30);

/// News from other threads.
enum News {
    /// The wallpaper has been read.
    Source(Source),
    Answer(Answer),
}

struct Lock {
    look: Look,
    config: Config,
    source: Option<Source>,
    typed: Instant,
    news: Sender<News>,
    /// The right password was given.
    open: bool,
}

/// The user's colours on a dark theme, which is the one that suits white text.
fn dark(config: &Config) -> Config {
    let same = ["accent", "wallpaper", "wallpaper_file"].map(|k| format!("{k} = {}\n", config.get(k)));
    Config::parse(&format!("theme = dark\n{}", same.concat()))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    pam::keep_to_ourselves();
    let config = Config::load();
    liten_draw::apply(&dark(&config));
    let (news, inbox) = channel();
    // Large photos take a moment. Better to stay on the desktop for that long than to flash an
    // empty screen, but a slow disk should not keep the screen open either.
    let behind = Behind::of(&config);
    let (pictures, picture) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let source = std::panic::catch_unwind(|| Source::open(&behind, 3840)).unwrap_or(Source::Plain);
        let _ = pictures.send(source);
    });
    let source = picture.recv_timeout(Duration::from_millis(500)).ok();
    if source.is_none() {
        let late = news.clone();
        std::thread::spawn(move || picture.recv().map(|source| late.send(News::Source(source))));
    }
    let user = lock::user();
    let face = std::panic::catch_unwind(|| lock::face(&user.login)).ok().flatten();
    let animated = config.on("animations");
    let look = Look::new(Text::load()?, user, face, animated);
    stage::run(Lock { look, config, source, typed: Instant::now(), news, open: false }, animated, inbox)
}

impl Lock {
    fn answered(&mut self, answer: Answer) {
        self.look.checking = None;
        self.look.password = Secret::default();
        self.look.reveal = false;
        self.typed = Instant::now();
        let message = match answer {
            Answer::Yes => {
                self.open = true;
                return;
            }
            Answer::No(said) => said.unwrap_or_else(|| "That password did not work".into()),
            Answer::Broken(why) => {
                eprintln!("liten-lock: could not check the password: {why}");
                format!("The password could not be checked: {why}")
            }
        };
        self.look.refuse(message);
    }

    fn submit(&mut self) {
        if self.look.checking.is_some() || self.open {
            return;
        }
        let password = self.look.hand_in();
        let (user, news) = (self.look.user.login.clone(), self.news.clone());
        std::thread::spawn(move || {
            let answer = std::panic::catch_unwind(|| pam::check(&user, &password));
            drop(password);
            let _ = news.send(News::Answer(answer.unwrap_or_else(|_| Answer::Broken("the check failed".into()))));
        });
    }
}

impl Act for Lock {
    type News = News;

    fn hear(&mut self, news: News) {
        match news {
            News::Source(source) => self.source = Some(source),
            News::Answer(answer) => self.answered(answer),
        }
    }

    fn key(&mut self, key: &KeyEvent, held: &Modifiers, repeat: bool) {
        self.typed = Instant::now();
        if self.look.checking.is_some() {
            return;
        }
        let up = self.look.raised;
        match key.keysym {
            Keysym::Escape if self.look.password.is_empty() => self.look.raise(false),
            // The key that woke the screen up must not hand in an empty password as well.
            Keysym::Return | Keysym::KP_Enter if up && !repeat => self.submit(),
            _ => self.look.typed(key, held),
        }
        if !up && !repeat && key.keysym != Keysym::Escape {
            self.look.raise(true);
        }
    }

    fn caps(&mut self, on: bool) {
        self.look.caps = on;
    }

    fn point(&mut self, at: Option<(f32, f32)>) -> bool {
        let hit = at.and_then(|(x, y)| self.look.hit(x, y));
        std::mem::replace(&mut self.look.hover, hit) != hit
    }

    fn press(&mut self, at: Option<(f32, f32)>) -> bool {
        self.typed = Instant::now();
        let hit = at.and_then(|(x, y)| self.look.hit(x, y));
        match hit {
            Some(Hit::Submit) => self.submit(),
            Some(Hit::Reveal) => self.look.reveal = !self.look.reveal,
            Some(Hit::Sleep) => {
                self.look.raise(false);
                if let Err(err) = std::process::Command::new("systemctl").arg("suspend").spawn() {
                    eprintln!("liten-lock: could not sleep: {err}");
                }
            }
            None => self.look.raise(true),
        }
        hit.is_some()
    }

    fn cursor(&self) -> Option<CursorIcon> {
        // Nothing to point at while only the clock shows.
        self.look.raised.then_some(if self.look.hover.is_some() { CursorIcon::Pointer } else { CursorIcon::Default })
    }

    fn tick(&mut self) -> bool {
        let mut changed = self.look.tell_time(self.config.get("clock") == "12h");
        if let Some(dir) = lock::notices_dir() {
            changed |= self.look.notices(Notices::load(&dir), &dir);
        }
        if self.look.raised && self.look.checking.is_none() && self.typed.elapsed() > PATIENCE {
            self.look.raise(false);
            changed = true;
        }
        changed
    }

    fn behind(&mut self) -> Option<Source> {
        self.source.take()
    }

    fn behind_on(&self, port: &str) -> Option<Source> {
        let still = liten_draw::live::still(Some(port)).filter(|_| self.config.get("lock_wallpaper") == "desktop")?;
        Some(Source::open(&Behind::Picture(still), 3840))
    }

    fn slide(&self) -> Slide {
        self.look.slide
    }

    fn moving(&self) -> bool {
        self.look.moving()
    }

    fn draw(&mut self, p: &mut Sheet, back: Option<&Back>, slide: f32) {
        self.look.draw(p, back, slide);
    }

    fn open(&self) -> bool {
        self.open
    }
}
