#!/bin/sh
# Build and install Liten. Run as your normal user; only the copy step uses sudo.
#   ./install.sh                build and install
#   ./install.sh --deps         install the Fedora packages it needs first
#   ./install.sh --greeter      also use Liten's login screen, instead of the one there is now
#   ./install.sh --no-greeter   go back to the login screen from before
#   ./install.sh --remove       uninstall
set -eu
cd "$(dirname "$0")"
prefix=${PREFIX:-/usr/local}
bins="liten-comp liten-shell liten-term liten-files liten-settings liten-edit liten-view liten-calc liten-lock liten-greet liten-share"
share="$prefix/share"
etc=${ETC:-/etc}
var=${VAR:-/var}
portal="$share/xdg-desktop-portal"
target="$prefix/lib/systemd/user/liten-session.target"
# How xdg-desktop-portal-wlr asks what to share. It looks for the name of the desktop.
picker="$etc/xdg/xdg-desktop-portal-wlr/Liten"
# The dark look of GTK 3, which has none that programs can be told to use unless this is there.
dark="$share/themes/Adwaita-dark/gtk-3.0/gtk.css"
# The login screen. greetd runs it, checks passwords and starts sessions.
greetd="$etc/greetd/config.toml"
manager="$etc/systemd/system/display-manager.service"
folder="$etc/tmpfiles.d/liten-greeter.conf"
# Which login screen there was before.
before="$var/lib/liten/login-screen-before"

if [ "$(id -u)" = 0 ]; then
    echo "Run this as yourself, not as root. It asks for your password when it needs it." >&2
    exit 1
fi

# The project used to be spelt "liton". Two copies would only be confusing.
remove_old_spelling() {
    for b in comp shell term files settings edit view calc session; do
        if [ -e "$prefix/bin/liton-$b" ]; then sudo rm -f "$prefix/bin/liton-$b"; fi
    done
    if [ -e "$share/wayland-sessions/liton.desktop" ]; then sudo rm -f "$share/wayland-sessions/liton.desktop"; fi
}

index_applications() {
    if command -v update-desktop-database >/dev/null; then sudo update-desktop-database -q "$share/applications" || true; fi
}

# So that systemd knows about a target that is new or gone.
reload_units() {
    systemctl --user daemon-reload 2>/dev/null || true
}

our_greeter() {
    [ -e "$greetd" ] && grep -q liten-greeter "$greetd"
}

# Nothing changes until the computer restarts: whoever is logged in stays logged in.
use_greeter() {
    if [ ! -x "$prefix/bin/liten-greet" ] || [ ! -x "$prefix/bin/liten-greeter" ]; then
        echo "Install Liten itself first, with ./install.sh" >&2
        exit 1
    fi
    if [ ! -e "$greetd" ]; then
        if command -v dnf >/dev/null; then sudo dnf install -y greetd; fi
        if [ ! -e "$greetd" ]; then
            echo "Liten's login screen needs greetd. Install it and try again." >&2
            exit 1
        fi
    fi
    now=
    if [ -L "$manager" ]; then now=$(basename "$(readlink "$manager")"); fi
    if ! our_greeter; then sudo cp -p "$greetd" "$greetd.before-liten"; fi
    sed "s|@bin@|$prefix/bin|" session/greeter/config.toml | sudo install -Dm644 /dev/stdin "$greetd"
    sudo install -Dm644 session/greeter/tmpfiles.conf "$folder"
    if [ "$etc" = /etc ]; then sudo systemd-tmpfiles --create "$folder"; else sudo install -dm1777 "$var/lib/liten/greeter"; fi
    if [ "$now" != greetd.service ]; then
        echo "$now" | sudo install -Dm644 /dev/stdin "$before"
        if [ -n "$now" ]; then sudo systemctl disable "$now"; fi
        sudo systemctl enable greetd.service
    fi
    # So that it looks like home the first time as well.
    "$prefix/bin/liten-greet" --share || true
}

old_greeter() {
    if ! our_greeter; then return 0; fi
    then=
    if [ -e "$before" ]; then then=$(cat "$before"); fi
    if [ -e "$greetd.before-liten" ]; then sudo mv -f "$greetd.before-liten" "$greetd"; else sudo rm -f "$greetd"; fi
    # Without a note greetd was there before us and stays.
    if [ -e "$before" ]; then
        sudo systemctl disable greetd.service
        if [ -n "$then" ]; then sudo systemctl enable "$then"; fi
    fi
    sudo rm -f "$folder"
    sudo rm -rf "$var/lib/liten"
}

case "${1:-}" in
--greeter)
    use_greeter
    echo
    echo "Liten's login screen is there from the next restart on."
    echo "To go back: ./install.sh --no-greeter. Should it ever not start, Ctrl+Alt+F3 is a text console."
    exit 0
    ;;
--no-greeter)
    if ! our_greeter; then
        echo "Liten's login screen is not in use."
        exit 0
    fi
    old_greeter
    echo "The login screen from before is back from the next restart on."
    exit 0
    ;;
--remove)
    # First of all, or there would be no way to log in.
    old_greeter
    for b in $bins liten-session liten-greeter; do sudo rm -f "$prefix/bin/$b"; done
    for f in session/applications/*; do sudo rm -f "$share/applications/$(basename "$f")"; done
    for f in assets/*.svg; do sudo rm -f "$share/icons/hicolor/scalable/apps/liten-$(basename "$f")"; done
    sudo rm -f "$share/wayland-sessions/liten.desktop" "$etc/pam.d/liten-lock" "$target" "$picker" \
        "$portal/liten-portals.conf" "$portal/portals/liten.portal"
    if cmp -s session/theme/gtk.css "$dark"; then sudo rm -f "$dark"; fi
    reload_units
    index_applications
    remove_old_spelling
    echo "Liten removed. Your settings in ~/.config/liten were kept."
    exit 0
    ;;
--deps)
    # To build it
    sudo dnf install -y rust cargo gcc pkgconf-pkg-config wayland-devel libxkbcommon-devel \
        mesa-libEGL-devel mesa-libgbm-devel libdrm-devel systemd-devel \
        libinput-devel libseat-devel
    # To run it
    sudo dnf install -y adwaita-sans-fonts adwaita-mono-fonts google-noto-color-emoji-fonts \
        adwaita-cursor-theme wl-clipboard swaylock dbus-tools dbus-daemon xdg-utils glib2
    # Screen sharing, dark mode for other programs, and a place for them to keep passwords
    sudo dnf install -y xdg-desktop-portal xdg-desktop-portal-gtk pipewire wireplumber dconf gsettings-desktop-schemas
    # Without the menus it suggests: Liten asks what to share in a window of its own.
    sudo dnf install -y --setopt=install_weak_deps=False xdg-desktop-portal-wlr
    if ! rpm -q gnome-keyring >/dev/null; then sudo dnf install -y oo7-daemon oo7-portal pam_oo7 gcr3; fi
    # What the controls, Files and X11 programs use. Liten runs without them, with less in it.
    for p in wireplumber pulseaudio-utils NetworkManager NetworkManager-wifi bluez udisks2 \
        zip unzip 7zip xwayland-satellite brightnessctl; do
        sudo dnf install -y "$p" || echo "Skipped $p."
    done
    command -v powerprofilesctl >/dev/null || sudo dnf install -y power-profiles-daemon ||
        sudo dnf install -y tuned-ppd || echo "No power mode button without powerprofilesctl."
    ;;
"") ;;
*)
    echo "Usage: ./install.sh [--deps | --greeter | --no-greeter | --remove]" >&2
    exit 1
    ;;
esac

cargo build --release --locked
for b in $bins; do sudo install -Dm755 "target/release/$b" "$prefix/bin/$b"; done
sudo install -Dm755 session/liten-session "$prefix/bin/liten-session"
sudo install -Dm755 session/liten-greeter "$prefix/bin/liten-greeter"
# Which rules the lock screen checks passwords by: those of the system, whatever they are called.
if [ ! -e "$etc/pam.d/liten-lock" ]; then
    rules=login
    for r in password-auth common-auth system-auth; do
        if [ -e "/etc/pam.d/$r" ]; then rules=$r; break; fi
    done
    printf 'auth include %s\n' "$rules" | sudo install -Dm644 /dev/stdin "$etc/pam.d/liten-lock"
fi
sudo install -Dm644 session/liten.desktop "$share/wayland-sessions/liten.desktop"
for f in session/applications/*; do sudo install -Dm644 "$f" "$share/applications/$(basename "$f")"; done
for f in assets/*.svg; do
    sudo install -Dm644 "$f" "$share/icons/hicolor/scalable/apps/liten-$(basename "$f")"
done
# What other programs find us by: see the comments in these files.
sudo install -Dm644 session/systemd/liten-session.target "$target"
sudo install -Dm644 session/portal/liten-portals.conf "$portal/liten-portals.conf"
sudo install -Dm644 session/portal/liten.portal "$portal/portals/liten.portal"
sed "s|@bin@|$prefix/bin|" session/portal/screencast.conf | sudo install -Dm644 /dev/stdin "$picker"
if [ ! -e /usr/share/themes/Adwaita-dark/gtk-3.0 ]; then sudo install -Dm644 session/theme/gtk.css "$dark"; fi
reload_units
index_applications
remove_old_spelling
echo
missing=
[ -e /usr/libexec/xdg-desktop-portal-wlr ] || [ -e /usr/lib/xdg-desktop-portal-wlr ] || missing="$missing screen sharing,"
[ -e /usr/share/dbus-1/services/org.freedesktop.secrets.service ] || [ -e /usr/lib/systemd/user/dbus-org.freedesktop.secrets.service ] || missing="$missing a keyring,"
if [ -n "$missing" ]; then echo "Not there yet:${missing%,}. Get it with: ./install.sh --deps"; fi
echo "Installed. Try it in a window first with: liten-comp"
echo "Then log out and choose Liten from the gear menu on the login screen."
if ! our_greeter; then echo "Liten has a login screen of its own as well: ./install.sh --greeter"; fi
