<div align="center">

<img src="docs/liten.svg" alt="Liten icon" width="112">

# Liten

**A small Wayland desktop that looks after itself.**

A compositor, a shell, a lock screen, a login screen and six programs,<br>
written in Rust to look and work alike.

![Version 1.0 beta](https://img.shields.io/badge/version-1.0%20beta-f9a8d4)
![Rust](https://img.shields.io/badge/Rust-2021-DEA584?logo=rust&logoColor=black)
![Wayland](https://img.shields.io/badge/Wayland-native-FFBC00?logo=wayland&logoColor=black)
![Fedora](https://img.shields.io/badge/Fedora-tested-51A2DA?logo=fedora&logoColor=white)
[![Licence: GPL-3.0-or-later](https://img.shields.io/badge/licence-GPL--3.0--or--later-blue)](LICENSE)

[Features](#-features) · [Installation](#-installation) · [Quick start](#-quick-start) · [Wallpaper Engine](#-wallpaper-engine) · [Compatibility](#-compatibility) · [Guide](docs/guide.md) · [Contributing](#-contributing)

<img src="docs/desktop.png" alt="The desktop with Settings, Files and the Calculator" width="860">

</div>

---

> [!NOTE]
> This is the beta of 1.0, the first release. It runs as an everyday desktop on
> the computer it is made on, and has not seen many others. Keep another desktop installed.
> [What is new](CHANGELOG.md) lists what is in it.

## ✨ Features

| | |
| --- | --- |
| 🚀 **Launcher** | Programs, windows, files, settings, sums and commands from one box. |
| 🪟 **Windows** | Snapping, tiling, five workspaces, an overview, and shortcuts you can change. |
| 🖥️ **Displays** | Any number, each with its own scale, refresh rate, rotation, adaptive sync and [HDR](docs/guide.md#hdr). |
| 🎨 **Looks** | Dark, light or black, with an accent colour out of the wallpaper. Browsers, GTK and Qt programs follow. |
| 🌌 **Live wallpapers** | What [Wallpaper Engine for Linux](https://github.com/donskyblock/WallpaperEngine-Linux) applies is simply the wallpaper. |
| 🔒 **Lock screen** | Clock, harmless notifications and your picture. A sleep timer, and Caffeine to pause it. |
| 👋 **Login screen** | Looks the same, with users, desktops, keyboard layouts and power buttons. |
| 📺 **Screen sharing** | For Discord, OBS and browsers, at full resolution, with a window that asks first. |
| 🎛️ **Controls** | Wi-Fi, Bluetooth, sound, brightness, media, night light, notifications and clipboard history. |
| 📁 **Programs** | Files, Terminal, Editor, Image Viewer, Calculator and Settings. |

<div align="center">
<img src="docs/login.png" alt="The login screen" width="640">
</div>

## 📦 Installation

On Fedora:

```sh
git clone https://github.com/donskyblock/liten.git
cd liten
./install.sh --deps      # packages, then build and install
```

Run it as yourself: it asks for your password when it needs it. It installs to `/usr/local`, or to
`PREFIX`. After an update of the source, `./install.sh` alone is enough.

| Command | What it does |
| --- | --- |
| `./install.sh --greeter` | Also uses [Liten's login screen](docs/guide.md#the-login-screen), from the next restart on |
| `./install.sh --no-greeter` | Goes back to the login screen from before |
| `./install.sh --remove` | Takes everything away, except your settings |

On other distributions, install the packages that `install.sh` names under `--deps` by hand, then run
`./install.sh`.

## 🚀 Quick start

1. Try it in a window of the desktop you have now: `liten-comp`.
2. Log out and choose **Liten** on the login screen, usually behind a gear.
3. Press **Mod+Space** for the launcher and **Mod+/** for all shortcuts. `Mod` is Super, or Alt in a window.

| Keys | |
| --- | --- |
| Mod+Space, Mod+Enter, Mod+E | Launcher, Terminal, Files |
| Mod+A, Mod+N, Mod+V | Controls, notifications, clipboard |
| Mod+Tab, Mod+W, Mod+arrow | Switch windows, see them all, snap |
| Print, Mod+L, Mod+Shift+E | Screenshot, lock, log out |

If something goes wrong, Mod+Shift+E logs out, Ctrl+Alt+F3 is a text console, and the log is
`~/.local/state/liten/session.log`.

## 🌌 Wallpaper Engine

Install [Wallpaper Engine for Linux](https://github.com/donskyblock/WallpaperEngine-Linux) and use it as
anywhere else. There is nothing to set up: what you apply there goes behind the windows, colours the
desktop and shows up on the lock screen. Your library is in Settings, Appearance as well.

```sh
wpectl set "$HOME/Videos/loop.mp4" -o DP-1
```

[How it fits together](docs/guide.md#live-wallpapers)

## 💻 Compatibility

| | |
| --- | --- |
| **Distribution** | Made and tested on Fedora. Others should work, with their own names for the packages. |
| **Graphics** | Anything with KMS and GBM. One graphics card drives the displays. |
| **X11 programs** | Through `xwayland-satellite`. |
| **Screen sharing** | Through `xdg-desktop-portal-wlr`. |
| **Passwords** | `oo7` or `gnome-keyring`, unlocked when you log in. |
| **Login screen** | Liten's own on `greetd`, or GDM, or any other that starts Wayland sessions. |

Not there yet: displays on a second graphics card, mirroring, touch screens, a window that asks for the
administrator password (use `sudo` in the terminal), Bluetooth devices that ask for a code, and
pictures in the clipboard history.

## 🤝 Contributing

Bug reports, tests on other computers, fixes and better documentation are welcome.

- [Report a bug or propose a change](https://github.com/donskyblock/liten/issues).
- [Read the contribution guide](CONTRIBUTING.md) for how to build and test it, and where things are.

## 💜 Attributions

| Who | Contribution |
| --- | --- |
| [Smithay](https://github.com/Smithay/smithay) | What the compositor is built on. It grew out of the `smallvil` example (MIT, see [the licence](THIRD_PARTY_SMITHAY_LICENSE)). |
| [Wallpaper Engine for Linux](https://github.com/donskyblock/WallpaperEngine-Linux) | The live wallpapers. A program of its own, no code of it is in here. |
| [greetd](https://git.sr.ht/~kennylevinsen/greetd) | Checks passwords for the login screen. |
| COSMIC and GNOME | How they set up displays and HDR was read to learn from. No code was taken. |

## 📄 Licence

Liten is licensed under [GPL-3.0-or-later](LICENSE). See [NOTICE](NOTICE) for copyright information.
