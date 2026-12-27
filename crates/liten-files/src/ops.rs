//! Everything that changes files. Two rules hold throughout: nothing is ever overwritten, and an
//! original is only removed once its copy is complete.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, fs::{FileTypeExt, PermissionsExt}},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Arc,
    },
};

use liten_draw::config;

pub fn trash_dir() -> PathBuf {
    config::data_home().join("Trash/files")
}

fn info_dir() -> PathBuf {
    config::data_home().join("Trash/info")
}

pub fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Splits "a.tar.gz" into "a" and ".tar.gz". Folders and dotfiles keep their whole name.
pub fn stem(name: &str, dir: bool) -> (&str, &str) {
    if dir {
        return (name, "");
    }
    let lower = name.to_lowercase();
    for double in [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst"] {
        if lower.ends_with(double) && name.len() > double.len() && name.is_char_boundary(name.len() - double.len()) {
            return name.split_at(name.len() - double.len());
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// A path in `dir` that does not exist yet: "a.txt", then "a 2.txt" and so on.
pub fn free_name(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let mut path = dir.join(name);
    let (start, end) = stem(name, is_dir);
    let mut n = 2;
    while exists(&path) {
        path = dir.join(format!("{start} {n}{end}"));
        n += 1;
    }
    path
}

/// Shared between a running job and the window that shows its progress.
#[derive(Default)]
pub struct Progress {
    pub total: AtomicU64,
    pub done: AtomicU64,
    pub cancel: AtomicBool,
}

impl Progress {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Relaxed) { Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")) } else { Ok(()) }
    }
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Relaxed);
        (total > 0).then(|| (self.done.load(Relaxed) as f32 / total as f32).min(1.0))
    }
}

/// How to take something back.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// (where it is now, where it was)
    Moved(Vec<(PathBuf, PathBuf)>),
    /// Goes to the trash.
    Created(Vec<PathBuf>),
    /// Paths inside the trash.
    Trashed(Vec<PathBuf>),
}

#[derive(Clone, Debug)]
pub enum Op {
    Copy(Vec<PathBuf>, PathBuf),
    Move(Vec<PathBuf>, PathBuf),
    /// Exact renames, as for undo and bulk rename.
    Rename(Vec<(PathBuf, PathBuf)>),
    Trash(Vec<PathBuf>),
    Restore(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    EmptyTrash,
    Compress(Vec<PathBuf>, PathBuf),
    Extract(PathBuf, PathBuf),
}

impl Op {
    pub fn title(&self) -> String {
        let n = |v: &Vec<PathBuf>| match v.as_slice() {
            [one] => format!("“{}”", name_of(one)),
            many => format!("{} items", many.len()),
        };
        match self {
            Op::Copy(v, _) => format!("Copying {}", n(v)),
            Op::Move(v, _) => format!("Moving {}", n(v)),
            Op::Rename(_) => "Renaming".into(),
            Op::Trash(v) => format!("Moving {} to Trash", n(v)),
            Op::Restore(v) => format!("Restoring {}", n(v)),
            Op::Delete(v) => format!("Deleting {}", n(v)),
            Op::EmptyTrash => "Emptying Trash".into(),
            Op::Compress(v, _) => format!("Compressing {}", n(v)),
            Op::Extract(a, _) => format!("Extracting “{}”", name_of(a)),
        }
    }
}

pub fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned())
}

/// What a finished job did.
pub struct Outcome {
    pub undo: Option<Undo>,
    /// To select once the folder is listed again.
    pub made: Vec<PathBuf>,
    pub error: Option<String>,
}

pub fn size_of(path: &Path, stop: &AtomicBool) -> (u64, u64) {
    let Ok(meta) = path.symlink_metadata() else { return (0, 0) };
    if !meta.is_dir() {
        return (meta.len(), 1);
    }
    let mut sum = (0, 0);
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        if stop.load(Relaxed) {
            break;
        }
        let (size, files) = size_of(&entry.path(), stop);
        sum = (sum.0 + size, sum.1 + files);
    }
    sum
}

fn copy_file(from: &Path, to: &Path, meta: &fs::Metadata, progress: &Progress) -> io::Result<()> {
    let mut source = File::open(from)?;
    // create_new refuses to touch a file that appeared in the meantime.
    let mut target = OpenOptions::new().write(true).create_new(true).open(to)?;
    loop {
        progress.check()?;
        // std turns this into copy_file_range, so btrfs and XFS share the blocks.
        let n = io::copy(&mut (&mut source).take(16 << 20), &mut target)?;
        if n == 0 {
            break;
        }
        progress.done.fetch_add(n, Relaxed);
    }
    target.set_permissions(meta.permissions())?;
    if let Ok(time) = meta.modified() {
        let _ = target.set_modified(time);
    }
    Ok(())
}

/// Copies a file, link or whole folder to a path that must not exist.
fn copy_tree(from: &Path, to: &Path, progress: &Progress) -> io::Result<()> {
    progress.check()?;
    let meta = from.symlink_metadata()?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        return std::os::unix::fs::symlink(fs::read_link(from)?, to);
    }
    if kind.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()), progress)?;
        }
        // Last, because a read-only folder could not be filled.
        fs::set_permissions(to, meta.permissions())?;
        if let (Ok(time), Ok(dir)) = (meta.modified(), File::open(to)) {
            let _ = dir.set_modified(time);
        }
        return Ok(());
    }
    if kind.is_fifo() || kind.is_socket() || kind.is_block_device() || kind.is_char_device() {
        return Err(io::Error::other(format!("“{}” is not a regular file", name_of(from))));
    }
    copy_file(from, to, &meta, progress)
}

fn remove(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
}

/// Renames without ever replacing the target.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Some file systems (NTFS, network shares) do not know the flag.
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS | rustix::io::Errno::NOTSUP) => {
            if exists(to) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        other => Ok(other?),
    }
}

/// Moves to a path that must not exist, copying if it is on another disk.
fn relocate(from: &Path, to: &Path, progress: &Progress) -> io::Result<()> {
    match rename(from, to) {
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
            if let Err(err) = copy_tree(from, to, progress) {
                discard(to, &err);
                return Err(err);
            }
            remove(from)
        }
        other => other,
    }
}

/// Clears up a half-made copy, unless the failure was that something else already lived there.
fn discard(made: &Path, err: &io::Error) {
    if err.kind() != io::ErrorKind::AlreadyExists {
        let _ = remove(made);
    }
}

pub fn encode(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~!$&'()*+,;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

pub fn decode(text: &str) -> PathBuf {
    let bytes = text.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(bytes.len()), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| bytes.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out))
}

/// Paths from a `file://` list, as other file managers put on the clipboard.
pub fn from_uris(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("file://"))
        // A host name may come before the path.
        .filter_map(|l| l.find('/').map(|i| decode(&l[i..])))
        .collect()
}

/// Puts one item in the freedesktop trash. Returns its new place, or `None` if another program
/// did the work because the item is on a different disk.
fn trash(path: &Path) -> io::Result<Option<PathBuf>> {
    let path = std::path::absolute(path)?;
    let (files, infos) = (trash_dir(), info_dir());
    fs::create_dir_all(&files)?;
    fs::create_dir_all(&infos)?;
    if files.starts_with(&path) {
        return Err(io::Error::other("the Trash cannot be moved into itself"));
    }
    let name = name_of(&path);
    let (start, end) = stem(&name, path.is_dir());
    let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    for n in 1.. {
        let candidate = if n == 1 { name.clone() } else { format!("{start} {n}{end}") };
        let info = infos.join(format!("{candidate}.trashinfo"));
        // Creating the info file first reserves the name, as the specification asks.
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&info) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        };
        write!(file, "[Trash Info]\nPath={}\nDeletionDate={date}\n", encode(&path))?;
        let to = files.join(&candidate);
        match rename(&path, &to) {
            Ok(()) => return Ok(Some(to)),
            Err(err) => {
                let _ = fs::remove_file(&info);
                if err.kind() == io::ErrorKind::AlreadyExists {
                    continue;
                }
                if err.kind() == io::ErrorKind::CrossesDevices {
                    let done = Command::new("gio").args(["trash", "--"]).arg(&path).stderr(Stdio::null()).status()?;
                    return if done.success() { Ok(None) } else { Err(io::Error::other("this disk has no Trash")) };
                }
                return Err(err);
            }
        }
    }
    unreachable!("some name is always free")
}

fn info_of(trashed: &Path) -> PathBuf {
    info_dir().join(format!("{}.trashinfo", name_of(trashed)))
}

/// Where a trashed item came from, and when it was deleted.
pub fn origin(trashed: &Path) -> Option<(PathBuf, String)> {
    let text = fs::read_to_string(info_of(trashed)).ok()?;
    let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key));
    Some((decode(value("Path=")?), value("DeletionDate=").unwrap_or("").replace('T', " ")))
}

fn restore(trashed: &Path, progress: &Progress) -> io::Result<PathBuf> {
    let (from, _) = origin(trashed).ok_or_else(|| io::Error::other(format!("nobody knows where “{}” came from", name_of(trashed))))?;
    let parent = from.parent().ok_or_else(|| io::Error::other("no such folder"))?;
    fs::create_dir_all(parent)?;
    let to = free_name(parent, &name_of(&from), trashed.is_dir());
    relocate(trashed, &to, progress)?;
    let _ = fs::remove_file(info_of(trashed));
    Ok(to)
}

/// Deletes for good. Also tidies up the note about an item that was in the trash.
fn delete(path: &Path) -> io::Result<()> {
    remove(path)?;
    if path.parent() == Some(&trash_dir()) {
        let _ = fs::remove_file(info_of(path));
    }
    Ok(())
}

fn tool(command: &mut Command, progress: &Progress) -> io::Result<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound { io::Error::other(format!("{program} is not installed")) } else { err }
    })?;
    // Drained on the side, so a chatty tool cannot fill the pipe and hang.
    let errors = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = e.read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        })
    });
    let status = loop {
        if progress.check().is_err() {
            let _ = child.kill();
            let _ = child.wait();
            progress.check()?;
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    };
    if status.success() {
        return Ok(());
    }
    let text = errors.and_then(|e| e.join().ok()).unwrap_or_default();
    Err(io::Error::other(text.lines().next().filter(|l| !l.is_empty()).unwrap_or(&format!("{program} failed")).to_string()))
}

pub fn is_archive(name: &str) -> bool {
    let name = name.to_lowercase();
    [".zip", ".tar", ".tgz", ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".txz", ".7z", ".rar", ".jar"].iter().any(|e| name.ends_with(e))
}

fn extract(archive: &Path, dir: &Path, progress: &Progress) -> io::Result<PathBuf> {
    let name = name_of(archive);
    let to = free_name(dir, stem(&name, false).0, true);
    fs::create_dir(&to)?;
    let lower = name.to_lowercase();
    let result = if lower.ends_with(".zip") || lower.ends_with(".jar") {
        tool(Command::new("unzip").args(["-q", "-n"]).arg(archive).arg("-d").arg(&to), progress)
    } else if lower.ends_with(".7z") || lower.ends_with(".rar") {
        let mut out = std::ffi::OsString::from("-o");
        out.push(&to);
        tool(Command::new("7z").args(["x", "-aos", "-y"]).arg(out).arg("--").arg(archive), progress)
    } else {
        tool(Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(&to), progress)
    };
    if let Err(err) = result {
        let _ = fs::remove_dir_all(&to);
        return Err(err);
    }
    // An archive that holds one folder does not need another around it.
    let inside: Vec<PathBuf> = fs::read_dir(&to)?.flatten().map(|e| e.path()).collect();
    if let [only] = inside.as_slice() {
        if only.is_dir() {
            let wanted = free_name(dir, &name_of(only), true);
            // The wrapper may have the very name we want, so step around it.
            if rename(only, &wanted).is_ok() {
                let _ = fs::remove_dir(&to);
                return Ok(wanted);
            }
        }
    }
    Ok(to)
}

fn compress(items: &[PathBuf], archive: &Path, progress: &Progress) -> io::Result<()> {
    let dir = items.first().and_then(|p| p.parent()).ok_or_else(|| io::Error::other("nothing to compress"))?;
    // "./" keeps a name that starts with a dash from being read as an option.
    let names = items.iter().filter_map(|p| p.file_name()).map(|n| Path::new(".").join(n));
    let result = if archive.extension().is_some_and(|e| e == "zip") {
        tool(Command::new("zip").current_dir(dir).args(["-q", "-r", "-y"]).arg(archive).args(names), progress)
    } else {
        tool(Command::new("tar").current_dir(dir).arg("-caf").arg(archive).args(names), progress)
    };
    result.inspect_err(|_| {
        let _ = fs::remove_file(archive);
    })
}

/// Runs an operation to the end, or to the first error. Whatever was done before an error can
/// still be undone.
pub fn run(op: Op, progress: &Arc<Progress>) -> Outcome {
    let mut made: Vec<PathBuf> = Vec::new();
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut undoable = true;
    let p = &**progress;
    // Compared by real location, so that a link cannot hide the loop.
    let into_itself = |from: &Path, dir: &Path| {
        !from.is_symlink() && matches!((from.canonicalize(), dir.canonicalize()), (Ok(from), Ok(dir)) if from.is_dir() && dir.starts_with(&from))
    };
    let result: io::Result<()> = (|| {
        match &op {
            Op::Copy(items, dir) | Op::Move(items, dir) => {
                let moving = matches!(op, Op::Move(..));
                let sizes: u64 = items.iter().map(|i| size_of(i, &p.cancel).0).sum();
                p.total.store(sizes.max(1), Relaxed);
                for from in items {
                    p.check()?;
                    if into_itself(from, dir) {
                        return Err(io::Error::other(format!("“{}” cannot go inside itself", name_of(from))));
                    }
                    if moving && from.parent() == Some(dir) {
                        continue;
                    }
                    let to = free_name(dir, &name_of(from), from.is_dir());
                    if moving {
                        relocate(from, &to, p)?;
                        moved.push((to.clone(), from.clone()));
                    } else if let Err(err) = copy_tree(from, &to, p) {
                        discard(&to, &err);
                        return Err(err);
                    }
                    made.push(to);
                }
            }
            Op::Rename(pairs) => {
                for (from, to) in pairs {
                    if let Some(parent) = to.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    relocate(from, to, p)?;
                    moved.push((to.clone(), from.clone()));
                    made.push(to.clone());
                }
            }
            Op::Trash(items) => {
                for item in items {
                    p.check()?;
                    match trash(item)? {
                        Some(to) => made.push(to),
                        None => undoable = false,
                    }
                }
            }
            Op::Restore(items) => {
                for item in items {
                    made.push(restore(item, p)?);
                }
            }
            Op::Delete(items) => {
                p.total.store(items.len() as u64, Relaxed);
                for item in items {
                    p.check()?;
                    delete(item)?;
                    p.done.fetch_add(1, Relaxed);
                }
            }
            Op::EmptyTrash => {
                for entry in fs::read_dir(trash_dir())?.flatten() {
                    p.check()?;
                    delete(&entry.path())?;
                }
            }
            Op::Compress(items, archive) => {
                compress(items, archive, p)?;
                made.push(archive.clone());
            }
            Op::Extract(archive, dir) => made.push(extract(archive, dir, p)?),
        }
        Ok(())
    })();
    let undo = match &op {
        _ if made.is_empty() || !undoable => None,
        Op::Copy(..) | Op::Compress(..) | Op::Extract(..) => Some(Undo::Created(made.clone())),
        Op::Move(..) | Op::Rename(_) => Some(Undo::Moved(moved)),
        Op::Trash(_) => Some(Undo::Trashed(made.clone())),
        _ => None,
    };
    let error = result.err().map(|err| if p.cancel.load(Relaxed) { "Cancelled".to_string() } else { err.to_string() });
    Outcome { undo, made, error }
}

impl Undo {
    pub fn op(self) -> Op {
        match self {
            Undo::Moved(pairs) => Op::Rename(pairs.into_iter().rev().collect()),
            Undo::Created(paths) => Op::Trash(paths),
            Undo::Trashed(paths) => Op::Restore(paths),
        }
    }
}

/// "rw-r--r--"
pub fn mode_text(mode: u32) -> String {
    "rwxrwxrwx".chars().enumerate().map(|(i, c)| if mode & (0o400 >> i) != 0 { c } else { '-' }).collect()
}

pub fn set_executable(path: &Path, on: bool) -> io::Result<()> {
    let mode = fs::metadata(path)?.permissions().mode();
    // Whoever may read it may run it.
    let mode = if on { mode | ((mode & 0o444) >> 2) } else { mode & !0o111 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder with its own trash. The environment is shared, so tests take turns.
    fn sandbox(f: impl FnOnce(&Path)) {
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        static N: AtomicU64 = AtomicU64::new(0);
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("liten-ops-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
        fs::create_dir_all(&dir).unwrap();
        std::env::set_var("XDG_DATA_HOME", dir.join("data"));
        f(&dir);
        fs::remove_dir_all(&dir).unwrap();
    }

    fn go(op: Op) -> Outcome {
        run(op, &Arc::default())
    }

    fn read(path: impl AsRef<Path>) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn copies_never_overwrite_and_keep_the_extension() {
        sandbox(|d| {
            fs::write(d.join("a.txt"), "one").unwrap();
            fs::create_dir(d.join("to")).unwrap();
            fs::write(d.join("to/a.txt"), "precious").unwrap();
            let out = go(Op::Copy(vec![d.join("a.txt")], d.join("to")));
            assert!(out.error.is_none());
            assert_eq!(read(d.join("to/a.txt")), "precious");
            assert_eq!(read(d.join("to/a 2.txt")), "one");
            assert_eq!(free_name(d, "x.tar.gz", false), d.join("x.tar.gz"));
            assert_eq!(stem("x.tar.gz", false), ("x", ".tar.gz"));
            assert_eq!(stem(".bashrc", false), (".bashrc", ""));
            assert_eq!(rename(&d.join("a.txt"), &d.join("to/a.txt")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        });
    }

    #[test]
    fn folders_copy_with_links_and_permissions() {
        sandbox(|d| {
            fs::create_dir_all(d.join("src/deep")).unwrap();
            fs::write(d.join("src/deep/run.sh"), "hi").unwrap();
            fs::set_permissions(d.join("src/deep/run.sh"), fs::Permissions::from_mode(0o750)).unwrap();
            std::os::unix::fs::symlink("missing", d.join("src/link")).unwrap();
            fs::create_dir(d.join("to")).unwrap();
            assert!(go(Op::Copy(vec![d.join("src")], d.join("to"))).error.is_none());
            assert_eq!(fs::metadata(d.join("to/src/deep/run.sh")).unwrap().permissions().mode() & 0o777, 0o750);
            assert_eq!(fs::read_link(d.join("to/src/link")).unwrap(), Path::new("missing"));
            // Into itself must fail and leave the original alone.
            let out = go(Op::Move(vec![d.join("src")], d.join("src/deep")));
            assert!(out.error.is_some());
            assert_eq!(read(d.join("src/deep/run.sh")), "hi");
        });
    }

    #[test]
    fn cancelling_a_copy_leaves_nothing_behind() {
        sandbox(|d| {
            fs::create_dir_all(d.join("src")).unwrap();
            fs::write(d.join("src/a"), "x").unwrap();
            fs::create_dir(d.join("to")).unwrap();
            let progress = Arc::new(Progress::default());
            progress.cancel.store(true, Relaxed);
            let out = run(Op::Copy(vec![d.join("src")], d.join("to")), &progress);
            assert_eq!(out.error.as_deref(), Some("Cancelled"));
            assert_eq!(fs::read_dir(d.join("to")).unwrap().count(), 0);
            assert_eq!(read(d.join("src/a")), "x");
        });
    }

    #[test]
    fn trash_and_moves_can_be_undone() {
        sandbox(|d| {
            let odd = d.join("50% off & més.txt");
            fs::write(&odd, "keep").unwrap();
            let out = go(Op::Trash(vec![odd.clone()]));
            assert!(out.error.is_none() && !odd.exists());
            assert_eq!(origin(&out.made[0]).unwrap().0, odd);
            // Something new took the old name: restoring must not replace it.
            fs::write(&odd, "newer").unwrap();
            let back = go(out.undo.unwrap().op());
            assert_eq!(read(&odd), "newer");
            assert_eq!(read(&back.made[0]), "keep");
            assert_eq!(fs::read_dir(info_dir()).unwrap().count(), 0);

            fs::create_dir(d.join("to")).unwrap();
            let out = go(Op::Move(vec![odd.clone()], d.join("to")));
            assert!(!odd.exists());
            assert!(go(out.undo.unwrap().op()).error.is_none());
            assert_eq!(read(&odd), "newer");
        });
    }

    #[test]
    fn deleting_a_link_keeps_what_it_points_to() {
        sandbox(|d| {
            fs::create_dir(d.join("real")).unwrap();
            fs::write(d.join("real/a"), "x").unwrap();
            std::os::unix::fs::symlink(d.join("real"), d.join("link")).unwrap();
            assert!(go(Op::Delete(vec![d.join("link")])).error.is_none());
            assert!(!exists(&d.join("link")));
            assert_eq!(read(d.join("real/a")), "x");
        });
    }

    #[test]
    fn archives_round_trip() {
        sandbox(|d| {
            fs::create_dir(d.join("in")).unwrap();
            fs::write(d.join("in/-x.txt"), "dash").unwrap();
            for name in ["a.zip", "a.tar.gz"] {
                let out = go(Op::Compress(vec![d.join("in/-x.txt")], d.join(name)));
                assert!(out.error.is_none(), "{:?}", out.error);
                let out = go(Op::Extract(d.join(name), d.to_path_buf()));
                assert!(out.error.is_none(), "{:?}", out.error);
                assert_eq!(read(out.made[0].join("-x.txt")), "dash");
            }
            fs::write(d.join("bad.zip"), "junk").unwrap();
            let before = fs::read_dir(d).unwrap().count();
            assert!(go(Op::Extract(d.join("bad.zip"), d.to_path_buf())).error.is_some());
            assert_eq!(fs::read_dir(d).unwrap().count(), before);
        });
    }

    #[test]
    fn uris_round_trip() {
        let path = Path::new("/tmp/a b/ü%.txt");
        assert_eq!(from_uris(&format!("copy\nfile://{}\n", encode(path))), [path]);
        assert_eq!(from_uris("file://host/x"), [Path::new("/x")]);
        assert_eq!(mode_text(0o644), "rw-r--r--");
    }
}
