#!/bin/sh
# Add the emulator to this user's applications menu.
set -eu
cd "$(dirname "$0")"
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin
install -Dm755 mindset "$bin/mindset"
install -Dm644 mindset.png "$data/icons/hicolor/256x256/apps/mindset.png"
mkdir -p "$data/applications"
sed "s|^Exec=.*|Exec=\"$bin/mindset\"|" mindset.desktop > "$data/applications/mindset.desktop"
echo "Installed $bin/mindset and its menu entry."
