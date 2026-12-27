//! Talking to greetd, which checks passwords and starts sessions. Requests and answers are JSON
//! with their length in front. Each attempt to log in has a thread, as the answer to a password
//! takes a while.

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc,
    thread::JoinHandle,
};

use liten_lock::pam::Secret;
use serde_json::{json, Value};

/// What greetd has to say.
#[derive(Debug, PartialEq)]
pub enum Said {
    /// A question, and whether the answer is a secret.
    Ask(String, bool),
    /// Something to know, and whether it is bad.
    Tell(String, bool),
    /// This is really them. Waits for which session to start.
    Ready,
    No(String),
    Broken(String),
    /// The session starts as soon as we are gone.
    Started,
}

enum Order {
    Answer(Secret),
    Start { command: String, env: Vec<String> },
}

pub struct Attempt {
    /// It waits for an answer.
    pub asked: bool,
    /// It did not work out.
    pub over: bool,
    orders: Option<mpsc::Sender<Order>>,
    thread: Option<JoinHandle<()>>,
}

impl Attempt {
    /// Begins to log in, once `before` is over: greetd does one thing at a time.
    pub fn new(login: &str, before: Option<Attempt>, say: impl Fn(Said) + Send + 'static) -> Self {
        let (orders, inbox) = mpsc::channel();
        let login = login.to_string();
        let before = before.and_then(Attempt::end);
        let thread = std::thread::spawn(move || {
            if let Some(before) = before {
                let _ = before.join();
            }
            if let Err(err) = log_in(&login, &inbox, &say) {
                say(Said::Broken(err.to_string()));
            }
        });
        Self { asked: false, over: false, orders: Some(orders), thread: Some(thread) }
    }

    /// Lets go of greetd as soon as it answers.
    pub fn quit(&mut self) {
        self.orders = None;
        (self.asked, self.over) = (false, true);
    }

    fn end(mut self) -> Option<JoinHandle<()>> {
        self.quit();
        self.thread.take()
    }

    pub fn answer(&mut self, answer: Secret) {
        self.asked = false;
        self.order(Order::Answer(answer));
    }

    pub fn start(&self, command: String, env: Vec<String>) {
        self.order(Order::Start { command, env });
    }

    fn order(&self, order: Order) {
        if let Some(orders) = &self.orders {
            let _ = orders.send(order);
        }
    }
}

fn log_in(login: &str, orders: &mpsc::Receiver<Order>, say: &dyn Fn(Said)) -> std::io::Result<()> {
    let socket = std::env::var_os("GREETD_SOCK").ok_or_else(|| std::io::Error::other("greetd is not running"))?;
    let mut greetd = UnixStream::connect(socket)?;
    let cancel = json!({ "type": "cancel_session" });
    // Whatever a login screen before us was doing.
    ask(&mut greetd, &cancel)?;
    let mut said = ask(&mut greetd, &json!({ "type": "create_session", "username": login }))?;
    loop {
        said = match understand(&said) {
            Said::Tell(text, bad) => {
                say(Said::Tell(text, bad));
                send(&mut greetd, br#"{"type":"post_auth_message_response"}"#)?
            }
            question @ (Said::Ask(..) | Said::Ready) => {
                let ready = question == Said::Ready;
                say(question);
                match orders.recv() {
                    Ok(Order::Answer(secret)) if !ready => send(&mut greetd, &answer(&secret).0)?,
                    Ok(Order::Start { command, env }) if ready => {
                        let said = ask(&mut greetd, &json!({ "type": "start_session", "cmd": [command], "env": env }))?;
                        say(if said["type"] == "success" { Said::Started } else { understand(&said) });
                        return Ok(());
                    }
                    // Not wanted any more.
                    _ => return ask(&mut greetd, &cancel).map(|_| ()),
                }
            }
            over => {
                say(over);
                // One that failed would be in the way of the next.
                return ask(&mut greetd, &cancel).map(|_| ());
            }
        }
    }
}

fn understand(said: &Value) -> Said {
    let text = |key: &str| said[key].as_str().unwrap_or_default().trim().to_string();
    match (text("type").as_str(), text("auth_message_type").as_str(), text("error_type").as_str()) {
        ("success", ..) => Said::Ready,
        ("auth_message", kind @ ("visible" | "secret"), _) => Said::Ask(text("auth_message"), kind == "secret"),
        ("auth_message", kind, _) => Said::Tell(text("auth_message"), kind == "error"),
        ("error", _, "auth_error") => Said::No(text("description")),
        ("error", ..) => Said::Broken(text("description")),
        _ => Said::Broken("greetd said something strange".into()),
    }
}

/// Bytes with a password in them, which does not stay in memory.
struct Wiped(Vec<u8>);

impl Drop for Wiped {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // SAFETY: a plain write to a byte of ours, volatile so that it is not left out.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

fn answer(secret: &Secret) -> Wiped {
    let text = secret.text();
    // Six bytes are the most one can become, so this never grows and leaves a copy behind.
    let mut out = Wiped(Vec::with_capacity(text.len() * 6 + 80));
    out.0.extend_from_slice(br#"{"type":"post_auth_message_response","response":"#);
    // Writing to memory does not fail.
    let _ = serde_json::to_writer(&mut out.0, text);
    out.0.push(b'}');
    out
}

fn ask(greetd: &mut UnixStream, request: &Value) -> std::io::Result<Value> {
    send(greetd, request.to_string().as_bytes())
}

fn send(greetd: &mut UnixStream, request: &[u8]) -> std::io::Result<Value> {
    greetd.write_all(&(request.len() as u32).to_ne_bytes())?;
    greetd.write_all(request)?;
    let mut length = [0; 4];
    greetd.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length > 1 << 20 {
        return Err(std::io::Error::other("greetd said something strange"));
    }
    let mut answer = vec![0; length];
    greetd.read_exact(&mut answer)?;
    Ok(serde_json::from_slice(&answer)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_greetd() {
        let said = |text: &str| understand(&serde_json::from_str(text).unwrap());
        assert_eq!(said(r#"{"type":"success"}"#), Said::Ready);
        assert_eq!(said(r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#), Said::Ask("Password:".into(), true));
        assert_eq!(said(r#"{"type":"auth_message","auth_message_type":"info","auth_message":"Swipe"}"#), Said::Tell("Swipe".into(), false));
        assert_eq!(said(r#"{"type":"error","error_type":"auth_error","description":"AUTH_ERR"}"#), Said::No("AUTH_ERR".into()));
        assert!(matches!(said("[]"), Said::Broken(_)));
    }

    #[test]
    fn passwords_survive_the_quoting() {
        let mut secret = Secret::default();
        secret.push("a\"\\\u{1}ü");
        let bytes = answer(&secret);
        assert!(bytes.0.capacity() >= bytes.0.len());
        let back: Value = serde_json::from_slice(&bytes.0).unwrap();
        assert_eq!(back["response"], "a\"\\\u{1}ü");
    }
}
