//! Asks the system whether a password is right, through PAM like every other lock screen.
//!
//! The library is opened when it is needed, so that building Liten takes no extra packages.

use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::Path,
    ptr,
};

/// Text that is wiped from memory when it is no longer needed.
pub struct Secret(String);

/// Enough for any password, so that growing never leaves copies behind.
const ROOM: usize = 1024;

impl Default for Secret {
    fn default() -> Self {
        Self(String::with_capacity(ROOM))
    }
}

impl Secret {
    pub fn push(&mut self, text: &str) {
        if self.0.len() + text.len() <= ROOM {
            self.0.push_str(text);
        }
    }

    pub fn pop(&mut self) {
        self.0.pop();
    }

    pub fn text(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: zeros are valid UTF-8, and all of it was allocated by the string. Volatile, so
        // that the compiler does not leave it out for being useless.
        unsafe {
            let at = self.0.as_mut_vec().as_mut_ptr();
            (0..self.0.capacity()).for_each(|i| ptr::write_volatile(at.add(i), 0));
        }
    }
}

/// Other programs of this user must not read a password out of our memory.
pub fn keep_to_ourselves() {
    // SAFETY: this only changes a flag of our own process.
    #[cfg(not(debug_assertions))]
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
    }
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    Yes,
    /// With what the system had to say about it, if anything.
    No(Option<String>),
    /// It could not be checked at all.
    Broken(String),
}

const SUCCESS: c_int = 0;
const CONVERSATION_ERROR: c_int = 19;
const REFRESH: c_int = 0x10;
/// Wrong password, too few rights to read it, unknown user, too many attempts, no permission.
const REFUSED: [c_int; 5] = [7, 8, 10, 11, 6];

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}

type Converse = extern "C" fn(c_int, *const *const Message, *mut *mut Response, *mut c_void) -> c_int;

#[repr(C)]
struct Conversation {
    converse: Converse,
    data: *mut c_void,
}

/// What we bring to the conversation, and what was said.
struct Talk<'a> {
    user: &'a str,
    password: &'a Secret,
    heard: Vec<String>,
}

/// A copy that PAM will free.
///
/// # Safety
/// None beyond running out of memory, which gives a null pointer.
unsafe fn copy(text: &str) -> *mut c_char {
    let out = libc::malloc(text.len() + 1) as *mut u8;
    if !out.is_null() {
        ptr::copy_nonoverlapping(text.as_ptr(), out, text.len());
        *out.add(text.len()) = 0;
    }
    out as *mut c_char
}

extern "C" fn converse(count: c_int, messages: *const *const Message, responses: *mut *mut Response, data: *mut c_void) -> c_int {
    if count <= 0 || messages.is_null() || responses.is_null() || data.is_null() {
        return CONVERSATION_ERROR;
    }
    // SAFETY: PAM passes back our own pointer, and `count` messages as Linux lays them out.
    unsafe {
        let talk = &mut *(data as *mut Talk);
        let answers = libc::calloc(count as usize, std::mem::size_of::<Response>()) as *mut Response;
        if answers.is_null() {
            return CONVERSATION_ERROR;
        }
        for i in 0..count as usize {
            let message = &**messages.add(i);
            match message.style {
                1 => (*answers.add(i)).text = copy(talk.password.text()),
                2 => (*answers.add(i)).text = copy(talk.user),
                _ if !message.text.is_null() => {
                    let text = CStr::from_ptr(message.text).to_string_lossy().trim().to_string();
                    if !text.is_empty() {
                        talk.heard.push(text);
                    }
                }
                _ => {}
            }
        }
        *responses = answers;
    }
    SUCCESS
}

type Start = unsafe extern "C" fn(*const c_char, *const c_char, *const Conversation, *mut *mut c_void) -> c_int;
#[cfg(debug_assertions)]
type StartIn = unsafe extern "C" fn(*const c_char, *const c_char, *const Conversation, *const c_char, *mut *mut c_void) -> c_int;
type Step = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type Describe = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;

/// Our own rules when they are installed, or those of a program that does the same.
fn service() -> &'static str {
    ["liten-lock", "swaylock"].into_iter().find(|s| ["/etc/pam.d", "/usr/lib/pam.d"].iter().any(|d| Path::new(d).join(s).exists())).unwrap_or("login")
}

/// A function of the library.
///
/// # Safety
/// `T` must be the type that the function really has.
unsafe fn function<T: Copy>(library: *mut c_void, name: &CStr) -> Result<T, String> {
    assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
    let found = libc::dlsym(library, name.as_ptr());
    if found.is_null() {
        return Err(format!("PAM has no {}", name.to_string_lossy()));
    }
    Ok(std::mem::transmute_copy(&found))
}

/// Takes as long as the system likes, which is a few seconds after a wrong password.
pub fn check(user: &str, password: &Secret) -> Answer {
    ask(user, password).unwrap_or_else(Answer::Broken)
}

fn ask(user: &str, password: &Secret) -> Result<Answer, String> {
    let login = CString::new(user).map_err(|_| "unusable login name")?;
    let service = CString::new(service()).map_err(|_| "unusable service name")?;
    let mut talk = Talk { user, password, heard: Vec::new() };
    let conversation = Conversation { converse, data: ptr::addr_of_mut!(talk) as *mut c_void };
    let mut handle: *mut c_void = ptr::null_mut();
    // SAFETY: the types above are those of Linux-PAM, and what they point to outlives `pam_end`.
    let (result, reason) = unsafe {
        let library = libc::dlopen(c"libpam.so.0".as_ptr(), libc::RTLD_NOW);
        if library.is_null() {
            return Err("libpam.so.0 is missing".into());
        }
        let start: Start = function(library, c"pam_start")?;
        let authenticate: Step = function(library, c"pam_authenticate")?;
        let refresh: Step = function(library, c"pam_setcred")?;
        let end: Step = function(library, c"pam_end")?;
        let describe: Describe = function(library, c"pam_strerror")?;
        // Tests bring their own rules, and never try the real account.
        #[cfg(debug_assertions)]
        let started = match std::env::var("LITEN_PAM_DIR").ok().and_then(|d| CString::new(d).ok()) {
            Some(dir) => {
                let start: StartIn = function(library, c"pam_start_confdir")?;
                start(service.as_ptr(), login.as_ptr(), &conversation, dir.as_ptr(), &mut handle)
            }
            None => start(service.as_ptr(), login.as_ptr(), &conversation, &mut handle),
        };
        #[cfg(not(debug_assertions))]
        let started = start(service.as_ptr(), login.as_ptr(), &conversation, &mut handle);
        if started != SUCCESS || handle.is_null() {
            return Err(format!("PAM did not start ({started})"));
        }
        let result = authenticate(handle, 0);
        if result == SUCCESS {
            // Renews tickets such as those of Kerberos. The answer does not matter.
            refresh(handle, REFRESH);
        }
        let reason = describe(handle, result);
        let reason = if reason.is_null() { String::new() } else { CStr::from_ptr(reason).to_string_lossy().into_owned() };
        end(handle, result);
        (result, reason)
    };
    match result {
        SUCCESS => Ok(Answer::Yes),
        r if REFUSED.contains(&r) => Ok(Answer::No(talk.heard.pop())),
        _ => Err(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With rules of our own, so that no real account is tried.
    fn with_rules(rules: &str, password: &str) -> Answer {
        let dir = std::env::temp_dir().join(format!("liten-pam-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for service in ["liten-lock", "swaylock", "login", "other"] {
            std::fs::write(dir.join(service), rules).unwrap();
        }
        std::env::set_var("LITEN_PAM_DIR", &dir);
        let mut secret = Secret::default();
        secret.push(password);
        let answer = check("nobody-real", &secret);
        std::fs::remove_dir_all(dir).unwrap();
        answer
    }

    #[test]
    fn asks_the_system() {
        if !Path::new("/usr/lib64/security/pam_exec.so").exists() {
            return;
        }
        assert_eq!(with_rules("auth required pam_permit.so\n", ""), Answer::Yes);
        assert_eq!(with_rules("auth required pam_deny.so\n", "x"), Answer::No(None));
        // Hands the password to a program, which shows that it arrives in one piece.
        let compare = "auth required pam_exec.so quiet expose_authtok /usr/bin/grep -qx s3cret\n";
        assert_eq!(with_rules(compare, "s3cret"), Answer::Yes);
        assert_ne!(with_rules(compare, "s3cre"), Answer::Yes);
        assert!(matches!(with_rules("auth required no-such-module.so\n", "x"), Answer::Broken(_) | Answer::No(_)));
    }

    #[test]
    fn long_input_is_cut_and_not_moved() {
        let mut s = Secret::default();
        let at = s.text().as_ptr();
        (0..2000).for_each(|_| s.push("é"));
        assert!(s.text().len() <= ROOM && s.text().as_ptr() == at);
        s.pop();
        assert!(s.text().ends_with('é'));
    }
}
