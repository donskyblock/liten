//! The sidebar: user folders, bookmarks shared with GTK programs, and disks.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use liten_draw::config::{self, home};

use crate::ops::{decode, encode, trash_dir};

#[derive(Clone, PartialEq, Debug)]
pub enum Target {
    Dir(PathBuf),
    /// A disk that is not mounted yet.
    Device(String),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    pub label: String,
    pub icon: &'static str,
    pub target: Target,
    /// Set for disks that can be unmounted.
    pub device: Option<String>,
    pub bookmark: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Row {
    Heading(&'static str),
    Place(Place),
}

/// (label, icon, path) for the standard folders, wherever the user keeps them.
pub fn user_dirs() -> Vec<(String, &'static str, PathBuf)> {
    let text = fs::read_to_string(config::dir().with_file_name("user-dirs.dirs")).unwrap_or_default();
    let kinds = [
        ("DESKTOP", "Desktop", "desktop"),
        ("DOCUMENTS", "Documents", "document"),
        ("DOWNLOAD", "Downloads", "download"),
        ("MUSIC", "Music", "music"),
        ("PICTURES", "Pictures", "image"),
        ("VIDEOS", "Videos", "video"),
    ];
    let mut out: Vec<(String, &'static str, PathBuf)> = Vec::new();
    for (key, default, icon) in kinds {
        let custom = text.lines().find_map(|l| l.strip_prefix(&format!("XDG_{key}_DIR=")));
        let path = custom
            .map(|v| v.trim_matches('"'))
            .map(|v| v.strip_prefix("$HOME").map_or_else(|| PathBuf::from(v), |rest| home().join(rest.trim_start_matches('/'))))
            .unwrap_or_else(|| home().join(default));
        // An unwanted folder is often pointed at the home folder itself.
        if path.is_dir() && path != home() {
            out.push((crate::ops::name_of(&path), icon, path));
        }
    }
    out
}

fn bookmarks_file() -> PathBuf {
    config::dir().with_file_name("gtk-3.0").join("bookmarks")
}

fn bookmarks() -> Vec<(String, PathBuf)> {
    fs::read_to_string(bookmarks_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("file://")?;
            let (uri, label) = rest.split_once(' ').unwrap_or((rest, ""));
            let path = decode(uri);
            let label = if label.is_empty() { crate::ops::name_of(&path) } else { label.to_string() };
            Some((label, path))
        })
        .collect()
}

pub fn is_bookmarked(path: &Path) -> bool {
    bookmarks().iter().any(|b| b.1 == path)
}

/// Adds or removes a bookmark, leaving other lines (such as network addresses) as they were.
pub fn toggle_bookmark(path: &Path) -> std::io::Result<()> {
    let old = fs::read_to_string(bookmarks_file()).unwrap_or_default();
    let uri = format!("file://{}", encode(path));
    let same = |l: &str| l.split(' ').next().and_then(|u| u.strip_prefix("file://")).is_some_and(|u| decode(u) == path);
    let had = old.lines().any(same);
    let mut text: String = old.lines().filter(|l| !same(l)).map(|l| format!("{l}\n")).collect();
    if !had {
        text += &format!("{uri}\n");
    }
    config::write_atomic(&bookmarks_file(), &text)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Disk {
    device: String,
    label: String,
    mount: Option<PathBuf>,
    removable: bool,
}

/// Pulls KEY="value" pairs out of a line of `lsblk -P`.
fn pair<'a>(line: &'a str, key: &str) -> &'a str {
    let start = format!("{key}=\"");
    let from = if line.starts_with(&start) { Some(start.len()) } else { line.find(&format!(" {start}")).map(|i| i + start.len() + 1) };
    from.and_then(|i| line[i..].split('"').next()).unwrap_or("")
}

fn parse_disks(text: &str) -> Vec<Disk> {
    text.lines()
        .filter_map(|l| {
            let (fs, mount) = (pair(l, "FSTYPE"), pair(l, "MOUNTPOINT"));
            let system = matches!(mount, "/" | "/home" | "[SWAP]" | "/var" | "/usr") || mount.starts_with("/boot");
            if fs.is_empty() || matches!(fs, "swap" | "crypto_LUKS" | "LVM2_member" | "linux_raid_member" | "squashfs") || system {
                return None;
            }
            // Boot and recovery partitions are of no interest.
            let kind = pair(l, "PARTTYPENAME");
            if ["EFI", "reserved", "recovery", "BIOS"].iter().any(|k| kind.contains(k)) || pair(l, "TYPE") == "loop" {
                return None;
            }
            let label = Some(pair(l, "LABEL")).filter(|l| !l.is_empty()).map_or_else(|| format!("{} disk", pair(l, "SIZE")), String::from);
            Some(Disk {
                device: pair(l, "PATH").into(),
                label,
                mount: Some(PathBuf::from(mount)).filter(|_| !mount.is_empty()),
                removable: pair(l, "RM") == "1" || pair(l, "HOTPLUG") == "1",
            })
        })
        .collect()
}

pub fn disks() -> Vec<Disk> {
    let out = Command::new("lsblk").args(["-P", "-o", "PATH,LABEL,SIZE,FSTYPE,MOUNTPOINT,RM,HOTPLUG,TYPE,PARTTYPENAME"]).output();
    out.map(|o| parse_disks(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

/// Mounts or unmounts through udisks. Returns where a disk ended up.
pub fn mount(device: &str, on: bool) -> Result<Option<PathBuf>, String> {
    let out = Command::new("udisksctl")
        .args([if on { "mount" } else { "unmount" }, "--no-user-interaction", "-b", device])
        .output()
        .map_err(|_| "udisksctl is not installed".to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    if out.status.success() {
        return Ok(text.split_once(" at ").map(|(_, p)| PathBuf::from(p.trim().trim_end_matches('.'))));
    }
    let error = String::from_utf8_lossy(&out.stderr);
    let short = error.lines().next().unwrap_or("").rsplit(": ").next().unwrap_or("").to_string();
    Err(if short.is_empty() { "the disk did not respond".into() } else { short })
}

pub fn rows(disks: &[Disk]) -> Vec<Row> {
    let place = |label: &str, icon, path: PathBuf| Place { label: label.into(), icon, target: Target::Dir(path), device: None, bookmark: false };
    let mut out = vec![Row::Place(place("Home", "home", home()))];
    let known = user_dirs();
    out.extend(known.iter().map(|(label, icon, path)| Row::Place(place(label, icon, path.clone()))));
    out.push(Row::Place(place("Trash", "trash", trash_dir())));
    let marks: Vec<_> = bookmarks().into_iter().filter(|(_, p)| !known.iter().any(|k| k.2 == *p)).collect();
    if !marks.is_empty() {
        out.push(Row::Heading("Bookmarks"));
        out.extend(marks.into_iter().map(|(label, path)| Row::Place(Place { bookmark: true, ..place(&label, "star", path) })));
    }
    out.push(Row::Heading("Devices"));
    out.push(Row::Place(place("Computer", "computer", "/".into())));
    out.extend(disks.iter().map(|d| {
        Row::Place(Place {
            label: d.label.clone(),
            icon: "drive",
            target: d.mount.clone().map_or_else(|| Target::Device(d.device.clone()), Target::Dir),
            device: d.mount.as_ref().filter(|m| d.removable || m.starts_with("/run/media") || m.starts_with("/media")).map(|_| d.device.clone()),
            bookmark: false,
        })
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_interesting_disks_are_listed() {
        let text = r#"PATH="/dev/sda1" LABEL="" SIZE="600M" FSTYPE="vfat" MOUNTPOINT="/boot/efi" RM="0" HOTPLUG="0" TYPE="part" PARTTYPENAME="EFI System"
PATH="/dev/sda2" LABEL="fedora" SIZE="1T" FSTYPE="btrfs" MOUNTPOINT="/home" RM="0" HOTPLUG="0" TYPE="part" PARTTYPENAME="Linux filesystem"
PATH="/dev/sdb1" LABEL="MY STICK" SIZE="32G" FSTYPE="exfat" MOUNTPOINT="" RM="1" HOTPLUG="1" TYPE="part" PARTTYPENAME="Microsoft basic data"
PATH="/dev/sdc1" LABEL="" SIZE="2T" FSTYPE="ntfs" MOUNTPOINT="/mnt/data" RM="0" HOTPLUG="0" TYPE="part" PARTTYPENAME="Microsoft basic data""#;
        let disks = parse_disks(text);
        assert_eq!(disks.iter().map(|d| d.label.as_str()).collect::<Vec<_>>(), ["MY STICK", "2T disk"]);
        assert_eq!(disks[0].mount, None);
        assert!(disks[0].removable);
        assert_eq!(disks[1].mount, Some("/mnt/data".into()));
    }
}
