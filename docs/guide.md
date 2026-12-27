# Guide to Liten

What everything does, which files it reads and how it works together with other programs. For what
Liten is and how to install it, see the [README](../README.md).

[The desktop](#the-desktop) · [Keys](#keys) · [Programs](#programs) · [Files it reads](#files-it-reads) · [Live wallpapers](#live-wallpapers) · [Lock screen](#the-lock-screen) · [Login screen](#the-login-screen) · [Other programs](#working-with-other-programs) · [HDR](#hdr)

## The desktop

- **Launcher** (Mod+Space, or tap Super): programs, open windows, files, settings and commands. It
  also does sums (`12*(3+4)`), runs commands (`>htop`) and searches the web. Right-click a program
  to keep it in the dock.
- **Dock:** click to open or bring forward, again to go through a program's windows, middle-click
  for a new window, right-click for its windows and options. Drag to rearrange; drag upwards to
  remove. It can hide by itself, and its background can be switched off so that only the icons
  are left (right-click between the icons, or Settings, Dock).
- **Controls** (Mod+A): Wi-Fi networks, Bluetooth devices, sound outputs, volume, microphone,
  brightness, what is playing, night light, dark mode, do not disturb, power mode and meters.
  Scrolling over the icons in the bar changes the volume.
- **Notifications** (Mod+N): with buttons and pictures, kept in a list next to a calendar.
- **Clipboard** (Mod+V): the last 60 pieces of text you copied. Kept in memory only, never what a
  password manager marks as secret, and can be turned off.
- **Windows:** drag to an edge or corner to snap, or to the top to maximise. Mod+Tab switches,
  Mod+W shows everything, Mod+T tiles. Five workspaces.
- **Displays:** as many as the graphics card has room for, each with its own resolution, refresh
  rate, scale (125% and such included), rotation, adaptive sync and HDR. Settings, Displays has
  them in a picture to drag around. A change that could leave you with a black screen is undone
  after 15 seconds unless you confirm it. Windows come back when a display is plugged in again.
- **Tray, desktop clock, system monitor**, screenshots of the screen, an area or a window.
- **Lock screen** (Mod+L): your wallpaper with the date, the time and what is new. Any key brings up
  your picture and the password. It can have a wallpaper of its own (Settings, Lock & sleep, or
  right-click a picture in Files). Notifications that look private, such as chats, mail, web sites
  and codes, are only counted.
- **Sleep timer:** locks the screen after 10 minutes and sleeps after 30, unless something fills
  the screen or plays a film. **Caffeine**, below the notifications and in the controls, pauses it.
  Switching the timer off in Settings also puts Caffeine away.
- **Screen sharing** for Discord, OBS, browsers and video calls. A window asks which display or
  window they may see. While something is shared the bar says so in red, and a click there ends it.
- **Other programs match:** when Liten is dark, so are browsers, GTK and Qt programs, and the web
  sites that ask. They get the nearest accent colour and the window buttons on the same side too.

## Keys

`Mod` is Super in a login session and Alt in a window. **Mod+/ shows the whole list.**

| Keys | What they do |
|---|---|
| Mod+Space, Mod+Enter, Mod+E, Mod+, | Launcher, Terminal, Files, Settings |
| Mod+A, Mod+N, Mod+V | Controls, notifications, clipboard |
| Mod+Tab, Mod+W, Mod+D | Switch windows, see them all, show the desktop |
| Mod+Q, Mod+M, Mod+F, Mod+Shift+F | Close, minimise, maximise, full screen |
| Mod+arrow | Snap to a half; again for a quarter |
| Mod+Shift+arrow | Take the window to the display on that side |
| Mod+T, Mod+C | Tiling on or off, centre the window |
| Mod+1 to 5, with Shift | Go to a workspace, take the window there |
| Print, Shift+Print, Alt+Print | Screenshot of the screen, an area, the window |
| Mod+L, Mod+Shift+E | Lock, log out |

Mod+drag moves a window from anywhere and Mod+right-drag resizes it. Mod+wheel or a three-finger
swipe goes through the workspaces.

## Programs

- **Files** (`liten-files`): tabs, icons and list, thumbnails, preview, search below the current
  folder, bookmarks, disks, undo for everything including delete, several files at once, renaming
  many files, archives, drag and drop, and a trash that puts things back. Ctrl+L types a path, F4
  opens a terminal here, F2 renames.
- **Terminal** (`liten-term`): tabs, search (Ctrl+Shift+F), clickable links, 10,000 lines back.
  Ctrl+Shift+C and V copy and paste, Ctrl+plus and minus change the size.
- **Editor** (`liten-edit`): tabs, colours for common languages, find and replace, undo.
- **Image Viewer** (`liten-view`), **Calculator** (`liten-calc`), **Settings** (`liten-settings`).

## Files it reads

Everything is in `~/.config/liten` and takes effect as soon as it is saved.

| File | What is in it |
|---|---|
| `config` | The settings, `key = value`. Settings writes it |
| `keys` | Your shortcuts: `Mod+b = spawn firefox`, or `Mod+q = none` to turn one off |
| `displays` | How each display is set up. Delete it to start over |
| `dock` | Programs in the dock, one desktop id per line |
| `autostart` | Commands to run at login, one per line |
| `open-with` | Which program opens what, as chosen in Files |
| `wallpaper.png` or `.jpg` | Your own wallpaper |

Programs that put a wallpaper of their own on the desktop just work, see [Live wallpapers](#live-wallpapers).
`LITEN_NO_WALLPAPER=1` leaves the background empty for ones that do not.

## Live wallpapers

[Wallpaper Engine for Linux](https://github.com/donskyblock/WallpaperEngine-Linux) stays a program of
its own, and what it applies becomes the wallpaper of Liten:

- It is behind the windows, the dock and the bar, and right-clicking it opens the menu of the desktop.
- The accent colour follows it, and so do the overview, the lock screen and the login screen.
- Settings, Appearance lists your library next to the wallpapers that come with Liten, and has a
  button that opens the app. Files can apply videos and projects with a right-click.
- Choosing another wallpaper in Liten stops it. Behind a full-screen window it runs at one picture a
  second, to leave the graphics card to the game.
- The lock screen can have a live wallpaper of its own, which only runs while the screen is locked.

Images, videos and native projects are played by the app itself. Scene and Web wallpapers from the
Workshop also need [linux-wallpaperengine](https://github.com/Almamu/linux-wallpaperengine).
`wpectl env` tells what the app thinks of the session: it should say `layer-shell`.

Other programs that use layer-shell for a wallpaper, such as `swaybg` or `mpvpaper`, are shown too.

## The lock screen

- **Passwords** are checked by PAM, by the rules in `/etc/pam.d/liten-lock`, which `install.sh`
  writes. Without that file it uses those of `swaylock` or `login`.
- **Your picture** is `~/.face`, or the one you chose in GNOME or KDE.
- If the lock screen crashes the screen stays locked and it starts again. After two crashes
  `swaylock` takes its place. `LITEN_LOCKER` names another program to use instead.

## The login screen

`./install.sh --greeter` replaces the login screen of the system with one that looks like the lock
screen. It takes effect at the next restart, and `./install.sh --no-greeter` puts the old one back.

- It lists everybody with an account, with their picture. "Not listed?" asks for a username.
- The buttons at the bottom choose the desktop, the keyboard layout, and sleep, restart or power off.
  The last two need a second press. What each user chose is remembered.
- Everything can be reached with Tab, the arrows and Enter. Escape goes back.
- Questions besides the password, such as a code from your phone, are asked one after the other.
- It has the wallpaper, colours, clock and picture of whoever logs in. A live wallpaper stands still.
  For this every session leaves a copy in `/var/lib/liten/greeter`, **which all users of the computer
  can see**. Nothing else is in there.

[greetd](https://git.sr.ht/~kennylevinsen/greetd) checks the password, by the rules in
`/usr/lib/pam.d/greetd`, which also unlock the keyring, and starts the session. If the login screen can
not start, a plain one in text takes its place. The log is
`/var/lib/greetd/.local/state/liten/greeter.log`.

This is the newest part of Liten and has mostly been tested in a window, so know your way back: log in on
a text console with Ctrl+Alt+F3 and run `./install.sh --no-greeter`.

GNOME needs its own login screen to lock the screen. If you use GNOME a lot, keep GDM.

`liten-comp --nested --greeter` shows it in a window, where nobody can log in.

## Working with other programs

- **Screen sharing** goes through `xdg-desktop-portal-wlr`, the only program besides our own picker
  that the compositor shows the screen to. `~/.config/xdg-desktop-portal-wlr/config` takes the place
  of our settings for it, if you have one.
  - Browsers ask twice for a window, for a preview and for the real thing. Enter is enough the second time.
  - Programs that remember a display, such as OBS, get it back next time without asking. With
    `XDPW_PERSIST_MODE=none` in the environment of the session they have to ask each time.
  - Displays and windows are shared with every pixel they have, also when they are scaled. What the
    other side sees is up to the program: Discord makes streams smaller without Nitro, for example.
  - While the screen is locked, viewers see the last picture from before.
- **Passwords:** programs keep them in the keyring of your system (`oo7` on Fedora, or
  `gnome-keyring`), which Liten starts. The login screen unlocks it with your password. If you log in
  automatically or with a fingerprint, it asks for it when a program needs one.
- **Dark mode** is handed on through `gsettings` and the desktop portal. How it was before comes back
  when you log out, for your other desktops. Programs for X11 with GTK 3 stay as they were.
  - **LibreWolf** is dark itself, but always tells web sites "light" so that you can not be
    recognised by it. To change only that, set these in `about:config`:
    `privacy.resistFingerprinting` = `false`, `privacy.fingerprintingProtection` = `true`,
    `privacy.fingerprintingProtection.overrides` = `+AllTargets,-CSSPrefersColorScheme`. This guards
    against tracking a little less than before.
- Programs that ask for a screenshot or a colour from the screen get to it after you allow it, and
  players that ask for it keep the screen on.
- All this only works in a login session, not in a window. `systemctl --user status
  liten-session.target xdg-desktop-portal` tells what is wrong if it does not.

## HDR

With HDR on, everything is put together in 16 bits per colour and sent as BT.2020 PQ in 10 bits.
Ordinary windows keep their colours, at the brightness set in Settings. Films and games that use
`wp_color_management_v1` keep their highlights, squeezed gently if the display can not reach them.
On a display without HDR the same films are converted down.

This needs a display that announces HDR and a driver with the `HDR_OUTPUT_METADATA` property. ICC
profiles are not supported.
