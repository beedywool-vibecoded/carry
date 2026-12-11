#!/bin/sh
# Installs Carry for this user only, everything under $HOME (Steam Deck's system is read-only):
#   ~/.local/bin/carryd                     the service
#   ~/.local/bin/carry                      the app (the AppImage)
#   ~/.config/systemd/user/carryd.service   started at login, also in Game Mode
#   ~/.config/autostart/carry-tray.desktop  the tray icon at login (desktop sessions)
#   ~/.local/share/applications/…           "Carry" in the app menu
#   Steam's shortcuts.vdf                   "Carry" in Game Mode (a non-Steam game, --window)
#
#   sh install.sh [--appimage FILE] [--carryd FILE]   install or update
#   sh install.sh --uninstall                          remove (your settings stay in ~/.local/share/carry)
#
# Without options it uses the files next to this script (a release download: Carry_*.AppImage and
# carryd-x86_64), else the build output in target/.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
bin="$HOME/.local/bin"
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
autostart="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/512x512/apps"

say() { printf '%s\n' "$*"; }
fail() { printf 'Carry: %s\n' "$*" >&2; exit 1; }
first() { for f in "$@"; do [ -f "$f" ] && { printf '%s' "$f"; return; }; done; }

# Steam's shortcuts (docs/options.md §10). Steam rewrites shortcuts.vdf when it exits: only
# touched while Steam isn't running, else the person is told how to add Carry.
steam_users() { ls -d "$HOME"/.local/share/Steam/userdata/[0-9]*/config "$HOME"/.steam/steam/userdata/[0-9]*/config 2>/dev/null | head -n 1; }
steam_shortcut() {
    [ -n "$(steam_users)" ] || return 0
    helper=$(first "$here/packaging/steam_shortcut.py" "$here/steam_shortcut.py")
    if [ -z "$helper" ] || ! command -v python3 >/dev/null 2>&1; then
        return 0
    fi
    if pgrep -x steam >/dev/null 2>&1; then
        [ "$1" = add ] && say "For Game Mode: in Steam, Add a Non-Steam Game, pick Carry, and set its launch options to --window."
        return 0
    fi
    if [ "$1" = add ]; then
        python3 "$helper" add "$bin/carry" "$icons/casa.mignon.carry.png" >/dev/null &&
            say "Carry is in Steam's library too, for Game Mode."
    else
        python3 "$helper" remove >/dev/null || true
    fi
}

if [ "${1:-}" = "--uninstall" ]; then
    systemctl --user disable --now carryd 2>/dev/null || true
    pkill -x carry 2>/dev/null || true
    rm -f "$bin/carryd" "$bin/carry" "$units/carryd.service" "$autostart/carry-tray.desktop" \
        "$apps/casa.mignon.carry.desktop" "$icons/casa.mignon.carry.png"
    systemctl --user daemon-reload 2>/dev/null || true
    steam_shortcut remove
    say "Carry is removed. Your settings stay in ~/.local/share/carry."
    exit 0
fi

appimage=""
carryd=""
while [ $# -gt 0 ]; do
    case "$1" in
        --appimage) appimage="$2"; shift 2 ;;
        --carryd) carryd="$2"; shift 2 ;;
        *) fail "unknown option $1" ;;
    esac
done

[ -n "$carryd" ] || carryd=$(first "$here/carryd-x86_64" "$here/carryd" "$here/target/release/carryd")
[ -n "$appimage" ] || appimage=$(first "$here"/Carry_*.AppImage "$here"/target/release/bundle/appimage/Carry_*.AppImage)
[ -n "$carryd" ] || fail "carryd not found. Give it with --carryd FILE."

mkdir -p "$bin" "$units" "$autostart" "$apps" "$icons"

# a running carryd keeps its file busy: stop it, replace, start again
systemctl --user stop carryd 2>/dev/null || true
install -m 755 "$carryd" "$bin/carryd"

unit="$here/carryd.service"
if [ -f "$unit" ]; then
    install -m 644 "$unit" "$units/carryd.service"
else
    # a release download without the unit file next to it
    cat > "$units/carryd.service" <<'UNIT'
[Unit]
Description=Carry: keeps game saves the same on every device

[Service]
Type=simple
ExecStart=%h/.local/bin/carryd
Restart=on-failure
RestartSec=5
Nice=10
IOSchedulingClass=idle

[Install]
WantedBy=default.target
UNIT
fi
systemctl --user daemon-reload
systemctl --user enable --now carryd

if [ -n "$appimage" ]; then
    pkill -x carry 2>/dev/null || true
    install -m 755 "$appimage" "$bin/carry"
    icon="$here/app/icons/icon.png"
    [ -f "$icon" ] && install -m 644 "$icon" "$icons/casa.mignon.carry.png"
    cat > "$autostart/carry-tray.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Carry
Comment=Keeps your folders the same on every device
Exec="$bin/carry" --tray
Icon=casa.mignon.carry
Terminal=false
NoDisplay=true
X-GNOME-Autostart-enabled=true
DESKTOP
    cat > "$apps/casa.mignon.carry.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Carry
Comment=Keeps your folders the same on every device
Exec="$bin/carry"
Icon=casa.mignon.carry
Terminal=false
Categories=Utility;
DESKTOP
    steam_shortcut add
    say "Carry is installed. Open it from the app menu."
else
    say "Carry's service is installed. No AppImage found: give it with --appimage FILE."
fi
