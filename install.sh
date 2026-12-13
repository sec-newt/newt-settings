#!/bin/sh
# Builds newt-settings and installs it for the current user (no root needed):
#   ~/.local/bin/newt-settings
#   ~/.local/share/applications/io.github.secnewt.Settings.desktop  (so app launchers find it)
# Run it again after `git pull` to update. `./install.sh uninstall` removes both.
set -eu
cd "$(dirname "$0")"
bin="$HOME/.local/bin/newt-settings"
desktop="${XDG_DATA_HOME:-$HOME/.local/share}/applications/io.github.secnewt.Settings.desktop"

if [ "${1:-}" = uninstall ]; then
    rm -f "$bin" "$desktop"
    echo "Removed $bin and $desktop"
    exit 0
fi

# -j2 keeps memory use down on small machines; drop it for a faster build.
cargo build --release -j2
install -Dm755 target/release/newt-settings "$bin"
mkdir -p "$(dirname "$desktop")"
# The full path, so launchers find it even when ~/.local/bin isn't on their PATH.
sed "s|^Exec=newt-settings|Exec=$bin|" data/io.github.secnewt.Settings.desktop > "$desktop"
echo "Installed $bin"
echo "Installed $desktop"
