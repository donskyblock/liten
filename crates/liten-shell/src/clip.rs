//! Remembers text that was copied, in memory only. Password managers mark what they copy as
//! sensitive, and that is never kept.

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};

use liten_win::Sender;

pub const LIMIT: usize = 60;

/// Decodes one line of base64, ignoring anything that is not part of it.
fn decode(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut have) = (0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        bits = bits << 6 | value as u32;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

pub struct Watch(Child);

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Reports every new piece of text until the result is dropped.
pub fn watch(copied: Sender<String>) -> Option<Watch> {
    // One line for each copy, whatever is in it. Very large ones are not worth keeping.
    let script = r#"[ "$CLIPBOARD_STATE" = sensitive ] || { head -c 200000 | base64 -w0; echo; }"#;
    let mut command = Command::new("wl-paste");
    command.args(["--type", "text", "--watch", "sh", "-c", script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = crate::sys::tied(&mut command)
        .spawn()
        .map_err(|err| eprintln!("liten-shell: no clipboard history, cannot run wl-paste: {err}"))
        .ok()?;
    let out = child.stdout.take()?;
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let text = String::from_utf8_lossy(&decode(&line)).into_owned();
            if !text.trim().is_empty() && copied.send(text).is_err() {
                return;
            }
        }
    });
    Some(Watch(child))
}

/// Puts `text` at the front, without repeating it.
pub fn remember(list: &mut Vec<String>, text: String) {
    list.retain(|t| *t != text);
    list.insert(0, text);
    list.truncate(LIMIT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64() {
        assert_eq!(decode("aGVsbG8="), b"hello");
        assert_eq!(decode("aGVsbG8h"), b"hello!");
        assert_eq!(String::from_utf8(decode("w6nDqAo=")).unwrap(), "éè\n");
        assert!(decode("").is_empty());
    }

    #[test]
    fn copying_again_moves_to_the_front() {
        let mut list = vec!["a".to_string(), "b".into()];
        remember(&mut list, "b".into());
        assert_eq!(list, ["b", "a"]);
    }
}
